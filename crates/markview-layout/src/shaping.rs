//! Shared font shaping for document text, labels and renderer fallbacks.
mod measure;
mod metrics;
use crate::fonts::FontConfig;
use crate::style::{Condition, Font, Stylesheet, TextAppearance, Variant};
use crate::{
	decoration,
	document::TextStyle,
	scene::{Draw, GlyphPosition, Paint},
};
use anyhow::Result;
use log::warn;
mod storage;
use parley::{
	FontContext, FontStyle, FontWeight, LayoutContext, StyleProperty,
};
use std::{
	collections::{HashMap, HashSet},
	ops::Range,
	sync::Arc,
};
pub(crate) use storage::{GlyphStorage, ShapedText};
use unicode_segmentation::UnicodeSegmentation;
#[derive(Clone)]
struct Face {
	family: String,
	source_id: parley::fontique::SourceId,
	font: parley::FontData,
	style: FontStyle,
	weight: u16,
	/// The family has no italic of its own, so the renderer shears this face.
	synthetic_italic: bool,
	synthetic_bold: bool,
	/// The candidate's font definition names the Emoji face.
	emoji: bool,
}

#[derive(Default)]
struct FontSet {
	faces: Vec<Face>,
	/// Scanned faces follow the configured stack and are selected per cluster.
	configured_face_count: usize,
	choices: HashMap<String, Option<usize>>,
	diagnostic_key: u64,
	diagnostic_fonts: Vec<Font>,
	diagnostic_weight: u16,
	/// The style the stack's first candidate asks for, which the collection
	/// scan prefers when the configured faces all miss.
	wanted_style: FontStyle,
}
type FaceChoice = Option<(usize, usize)>;
type FaceChoices = Vec<(Range<usize>, FaceChoice, (bool, bool))>;
/// A measured paragraph layout, owned by the scope that measured it so it can
/// paint a paragraph that stays on one line without shaping it again.
pub(crate) struct MeasuredLayout {
	layout: parley::Layout<usize>,
	appearances: Vec<TextAppearance>,
	choices: FaceChoices,
	base: TextAppearance,
}
impl FontSet {
	fn choose(&mut self, text: &str) -> Option<usize> {
		if let Some(choice) = self.choices.get(text) {
			return *choice;
		}
		let choice = self.select(text);
		// Bound retained text even for documents containing unique joining words.
		// Cache misses (including unsupported clusters) preserve the same scan.
		if text.len() <= 128 && self.choices.len() < 4096 {
			self.choices.insert(text.to_owned(), choice);
		}
		choice
	}
	/// The first face covering `text`, taking the group the cluster asks for
	/// first and the other one only as a fallback, so a missing Emoji face
	/// never costs a glyph.
	fn select(&self, text: &str) -> Option<usize> {
		let group = |emoji: bool| {
			self.faces[..self.configured_face_count]
				.iter()
				.position(|face| face.emoji == emoji && covers(face, text))
		};
		if prefers_emoji(text) {
			group(true).or_else(|| group(false))
		} else {
			group(false).or_else(|| group(true))
		}
	}
}
/// Whether `face` maps every character of `text`, ignoring the ones that only
/// modulate a neighbor.
fn covers(face: &Face, text: &str) -> bool {
	swash::FontRef::from_index(face.font.data.data(), face.font.index as usize)
		.is_some_and(|font| maps_all(font, text))
}

/// Whether `font` maps every character of `text`, ignoring the ones that only
/// modulate a neighbor.
fn maps_all(font: swash::FontRef, text: &str) -> bool {
	let charmap = font.charmap();
	text.chars().all(|c| {
		c.is_control()
			|| matches!(c as u32,0x200c..=0x200f|0xfe00..=0xfe0f|0xe0100..=0xe01ef)
			|| charmap.map(c) != 0
	})
}

/// A hashable stand-in for a style, which itself carries an `f32` angle.
fn style_tag(style: FontStyle) -> u8 {
	match style {
		FontStyle::Normal => 0,
		FontStyle::Italic => 1,
		FontStyle::Oblique(_) => 2,
	}
}
/// Whether a grapheme cluster asks for emoji presentation.
///
/// Unicode gives every Emoji character a default presentation, and a variation
/// selector may override it. A keycap or flag carries no `Emoji_Presentation`
/// character of its own, so the selector decides on its own.
fn prefers_emoji(cluster: &str) -> bool {
	// U+FE0E VARIATION SELECTOR-15 asks for the text presentation.
	if cluster.contains('\u{fe0e}') {
		return false;
	}
	// U+FE0F VARIATION SELECTOR-16 asks for the emoji presentation.
	cluster.contains('\u{fe0f}') || cluster.chars().any(is_emoji_presentation)
}
fn is_emoji_presentation(c: char) -> bool {
	use icu_properties::{CodePointSetDataBorrowed, props::EmojiPresentation};
	CodePointSetDataBorrowed::new::<EmojiPresentation>().contains(c)
}

#[derive(Clone)]
pub(crate) struct Span {
	/// Spans are sorted, non-overlapping byte ranges; gaps inherit the base style.
	pub(crate) range: Range<usize>,
	pub(crate) style: TextStyle,
	pub(crate) link: Option<crate::document::Link>,
	/// Set when a math run fell back to literal text.
	pub(crate) math_error: bool,
	/// Layout derives this from a footnote reference node, not from `style`.
	pub(crate) footnote_ref: bool,
}
#[derive(Clone, Debug)]
pub(crate) struct ClusterMetrics {
	pub(crate) range: Range<usize>,
	pub(crate) width: f32,
	pub(crate) glyph_count: usize,
	/// Which sides face Latin across a mixed CJK and Latin gap, which
	/// [`crate::microtype::space_mixed_scripts`] fills in.
	pub(crate) mixed: (bool, bool),
}
#[derive(Clone)]
pub(crate) struct Cluster {
	pub(crate) metrics: ClusterMetrics,
	pub(crate) rtl: bool,
	pub(crate) ascent: f32,
	pub(crate) descent: f32,
	/// Background extents, independent of layout edges and possibly signed.
	pub(crate) background: (f32, f32),
	pub(crate) baseline_shift: f32,
	pub(crate) glyphs: Range<usize>,
}
/// Per-worker contextual shaping for code blocks laid out on one thread.
#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
#[derive(Default)]
struct LineWorkers {
	threads: usize,
	pool: Option<rayon::ThreadPool>,
	workers: Vec<std::sync::Mutex<Option<TextShaper>>>,
}
/// Reusable shaping context for UI labels and document text.
pub struct TextShaper {
	/// Built on first use. Discovering system fonts is the expensive part of
	/// construction, and the first overlay or laid-out block is the first place
	/// fonts are needed, so an unused shaper should not trigger the scan.
	fonts: Option<FontContext>,
	/// Which faces the shaper may use, replaced through [`Self::set_fonts`].
	font_config: FontConfig,
	context: LayoutContext<usize>,
	/// Scratch storage retains capacity, but releases font references after shaping.
	layout: parley::Layout<usize>,
	pub stylesheet: Arc<Stylesheet>,
	pub appearance: TextAppearance,
	faces: HashMap<Vec<Font>, HashMap<u16, usize>>,
	font_sets: Vec<FontSet>,
	// Retained across reflows and stylesheet resets; no document text is stored.
	warned_fallbacks: HashSet<u64>,
	/// Faces found by scanning the whole collection for a cluster the
	/// configured stacks miss, keyed by the wanted style, weight and cluster
	/// text. Coverage belongs to the collection, so every font set shares one
	/// memo.
	fallbacks: HashMap<(u8, u16), HashMap<String, Option<Face>>>,
	bounds: HashMap<metrics::BoundsKey, Option<metrics::GlyphBounds>>,
	/// One advance shared by adjacent paragraphs in the same text style.
	hyphen: Option<(TextAppearance, u32, f32)>,
	#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
	line_workers: LineWorkers,
}
impl Default for TextShaper {
	fn default() -> Self {
		Self::new()
	}
}
/// The pinned faces unit tests shape with.
///
/// The bundled stylesheet names these families in its `lookfor` lists, so
/// registering them under their own names is enough. They are subsets
/// regenerated by `scripts/generate_test_fonts.py`; see that script for why
/// the tests must not use system fonts.
#[cfg(test)]
fn test_fonts() -> FontContext {
	fn collection() -> parley::fontique::Collection {
		let mut collection = parley::fontique::Collection::new(
			parley::fontique::CollectionOptions {
				system_fonts: false,
				..Default::default()
			},
		);
		for data in [
			include_bytes!("../tests/fonts/NotoSerif-Regular-subset.otf")
				.as_slice(),
			include_bytes!("../tests/fonts/NotoSerif-Bold-subset.otf")
				.as_slice(),
			include_bytes!("../tests/fonts/NotoSerif-Italic-subset.otf")
				.as_slice(),
			include_bytes!("../tests/fonts/NotoSans-Regular-subset.otf")
				.as_slice(),
			include_bytes!("../tests/fonts/NotoSans-Bold-subset.otf")
				.as_slice(),
			include_bytes!("../tests/fonts/NotoSans-Italic-subset.otf")
				.as_slice(),
			include_bytes!("../tests/fonts/NotoSansMono-Regular-subset.otf")
				.as_slice(),
			include_bytes!("../tests/fonts/NotoSansMono-Bold-subset.otf")
				.as_slice(),
			include_bytes!("../tests/fonts/NotoSerifCJKsc-Regular-subset.otf")
				.as_slice(),
			include_bytes!("../tests/fonts/NotoSerifCJKsc-Bold-subset.otf")
				.as_slice(),
			include_bytes!("../tests/fonts/NotoSansCJKsc-Regular-subset.otf")
				.as_slice(),
			include_bytes!("../tests/fonts/NotoSansCJKsc-Medium-subset.otf")
				.as_slice(),
			include_bytes!("../tests/fonts/NotoSansCJKsc-Bold-subset.otf")
				.as_slice(),
			include_bytes!(
				"../tests/fonts/NotoSansMonoCJKsc-Regular-subset.otf"
			)
			.as_slice(),
			include_bytes!("../tests/fonts/NotoSansMonoCJKsc-Bold-subset.otf")
				.as_slice(),
			include_bytes!("../tests/fonts/NotoColorEmoji-subset.ttf")
				.as_slice(),
		] {
			collection.register_fonts(
				parley::fontique::Blob::new(Arc::new(data)),
				None,
			);
		}
		// With no `[cjk]` definition the stylesheet intentionally leaves CJK to
		// the shaper's fallback, which the platform would otherwise supply.
		// Point that fallback at the pinned faces so the path stays testable.
		let cjk: Vec<_> = ["Noto Serif CJK SC", "Noto Sans CJK SC"]
			.into_iter()
			.filter_map(|family| {
				collection.family_by_name(family).map(|info| info.id())
			})
			.collect();
		collection.set_fallbacks(
			parley::fontique::Script::from_bytes(*b"Hani"),
			cjk.into_iter(),
		);
		collection
	}
	// Parsing the faces once keeps a test that builds many engines cheap.
	static COLLECTION: std::sync::OnceLock<parley::fontique::Collection> =
		std::sync::OnceLock::new();
	FontContext {
		collection: COLLECTION.get_or_init(collection).clone(),
		source_cache: parley::fontique::SourceCache::default(),
	}
}

/// The font context a shaper builds when it first needs fonts.
///
/// Unit tests always shape with the pinned faces, whatever configuration the
/// caller asked for, so their geometry never depends on the host.
#[cfg(test)]
fn default_fonts(_config: &FontConfig) -> FontContext {
	test_fonts()
}
#[cfg(not(test))]
fn default_fonts(config: &FontConfig) -> FontContext {
	crate::fonts::context(config)
}
impl TextShaper {
	/// Shares the UI font collection and layout context with an input field.
	pub(crate) fn input_driver<'a>(
		&'a mut self,
		editor: &'a mut parley::editing::PlainEditor<usize>,
	) -> parley::editing::PlainEditorDriver<'a, usize> {
		let appearance = self
			.stylesheet
			.text(&TextAppearance::default(), Condition::Ui);
		let index = self.resolve_fonts(&appearance);
		let families: Vec<_> = self.font_sets[index]
			.faces
			.iter()
			.take(self.font_sets[index].configured_face_count)
			.map(|face| {
				parley::FontFamilyName::Named(face.family.clone().into())
			})
			.collect();
		for property in [
			StyleProperty::FontFamily(parley::FontFamily::List(
				families.into(),
			)),
			StyleProperty::FontSize(13.0 * appearance.size),
			StyleProperty::FontWeight(FontWeight::new(
				appearance.weight as f32,
			)),
		] {
			let key = std::mem::discriminant(&property);
			if editor.get_styles().inner().get(&key) != Some(&property) {
				editor.edit_styles().insert(property);
			}
		}
		let config = self.font_config.clone();
		let fonts = self.fonts.get_or_insert_with(|| default_fonts(&config));
		editor.driver(fonts, &mut self.context)
	}
	pub fn new() -> Self {
		Self::with_fonts(FontConfig::default())
	}

	/// A shaper limited to the faces `config` names, for a caller that must
	/// not depend on the host's installed fonts.
	pub fn with_fonts(config: FontConfig) -> Self {
		let stylesheet = Stylesheet::bundled(false);
		let appearance =
			stylesheet.text(&TextAppearance::default(), Condition::Body);
		Self {
			fonts: None,
			font_config: config,
			context: LayoutContext::new(),
			layout: parley::Layout::new(),
			stylesheet,
			appearance,
			faces: HashMap::new(),
			font_sets: Vec::new(),
			warned_fallbacks: HashSet::new(),
			fallbacks: HashMap::new(),
			bounds: HashMap::new(),
			hyphen: None,
			#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
			line_workers: LineWorkers::default(),
		}
	}

	/// Shares loaded font blobs while retaining independent shaping scratch.
	#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
	pub(crate) fn fork(&mut self) -> Self {
		let mut fork = Self::with_fonts(self.font_config.clone());
		let fonts = self
			.fonts
			.get_or_insert_with(|| default_fonts(&fork.font_config));
		fonts.source_cache.make_shared();
		fork.fonts = Some(fonts.clone());
		fork.set_stylesheet(self.stylesheet.clone());
		fork
	}

	/// Selects threads for independent code lines; one keeps shaping serial.
	#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
	pub(crate) fn set_line_threads(&mut self, threads: usize) {
		let threads = threads.max(1);
		if self.line_workers.threads != threads {
			self.line_workers = LineWorkers {
				threads,
				..Default::default()
			};
		}
	}

	/// Shapes independent lines with one plain span over each line's bytes.
	pub(crate) fn shape_independent(
		&mut self,
		lines: &[&str],
		span: &Span,
		size: f32,
	) -> Vec<ShapedText> {
		let spans = |line: &str| {
			let mut spans = [span.clone()];
			spans[0].range = 0..line.len();
			spans
		};
		#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
		if self.line_workers.threads > 1 && lines.len() >= 8 {
			let mut line_workers = std::mem::take(&mut self.line_workers);
			let shaped = self.shape_lines_parallel(
				&mut line_workers,
				lines,
				&spans,
				size,
			);
			self.line_workers = line_workers;
			return shaped;
		}
		lines
			.iter()
			.map(|line| self.shape(line, &spans(line), size, false))
			.collect()
	}

	#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
	fn shape_lines_parallel(
		&mut self,
		state: &mut LineWorkers,
		lines: &[&str],
		spans: &(impl Fn(&str) -> [Span; 1] + Sync),
		size: f32,
	) -> Vec<ShapedText> {
		if state.pool.is_none() {
			match rayon::ThreadPoolBuilder::new()
				.num_threads(state.threads)
				.thread_name(|i| format!("markview-shape-{i}"))
				.stack_size(8 * 1024 * 1024)
				.build()
			{
				Ok(pool) => state.pool = Some(pool),
				Err(error) => {
					log::warn!(
						"Code shaping workers unavailable: {error}; continuing serially"
					);
					return lines
						.iter()
						.map(|line| self.shape(line, &spans(line), size, false))
						.collect();
				}
			}
		}
		if state.workers.len() != state.threads {
			state.workers = (0..state.threads)
				.map(|_| std::sync::Mutex::new(None))
				.collect();
		}
		for slot in &state.workers {
			let mut guard = slot.lock().unwrap();
			let current = guard.as_ref().is_some_and(|worker| {
				Arc::ptr_eq(&worker.stylesheet, &self.stylesheet)
					&& worker.font_config == self.font_config
					&& worker.appearance == self.appearance
			});
			if !current {
				let mut worker = self.fork();
				worker.appearance = self.appearance.clone();
				*guard = Some(worker);
			}
		}
		let pool = state.pool.as_ref().unwrap();
		pool.install(|| {
			use rayon::prelude::*;
			lines
				.par_iter()
				.map(|line| {
					let index = pool.current_thread_index().unwrap();
					let mut slot = state.workers[index].lock().unwrap();
					let worker = slot.as_mut().unwrap();
					worker.shape(line, &spans(line), size, false)
				})
				.collect()
		})
	}

	/// Replaces the font sources, dropping every face resolved from the old
	/// ones. The collection itself is shared per configuration, so two shapers
	/// that ask for the same faces scan the disk once.
	pub fn set_fonts(&mut self, config: &FontConfig) {
		if self.font_config != *config {
			self.font_config = config.clone();
			self.fonts = None;
			self.faces.clear();
			self.font_sets.clear();
			self.hyphen = None;
			self.fallbacks.clear();
			self.bounds.clear();
		}
	}

	/// The font sources used to shape text, including their content revision.
	pub fn font_config(&self) -> &FontConfig {
		&self.font_config
	}

	/// Builds the configured font collection now.
	///
	/// The first shaper that needs fonts builds it. Starting that work early,
	/// on a thread that runs while the renderer initializes, keeps the
	/// discovery scan off the first frame's critical path.
	pub fn warm_fonts(config: &FontConfig) {
		let _ = default_fonts(config);
	}

	/// The font context, built on first use. Test helpers swap its collection.
	#[cfg(test)]
	pub(crate) fn font_context(&mut self) -> &mut FontContext {
		let config = self.font_config.clone();
		self.fonts.get_or_insert_with(|| default_fonts(&config))
	}

	pub fn set_stylesheet(&mut self, stylesheet: Arc<Stylesheet>) {
		self.faces.clear();
		self.font_sets.clear();
		self.hyphen = None;
		self.appearance =
			stylesheet.text(&TextAppearance::default(), Condition::Body);
		self.stylesheet = stylesheet;
	}
	pub fn validate_stylesheet(
		&mut self,
		_stylesheet: &Stylesheet,
	) -> Result<()> {
		// An unavailable lookfor list is an ignored fallback, not an invalid
		// stylesheet. choose_font skips it and continues with later candidates.
		Ok(())
	}
	#[cfg(test)]
	fn choose_font(
		&mut self,
		text: &str,
		appearance: &TextAppearance,
	) -> Option<Face> {
		let index = self.resolve_fonts(appearance);
		match self.font_sets[index].choose(text) {
			Some(i) => Some(self.font_sets[index].faces[i].clone()),
			None => self
				.collection_fallback(index, text)
				.map(|i| self.font_sets[index].faces[i].clone()),
		}
	}
	fn resolve_fonts(&mut self, appearance: &TextAppearance) -> usize {
		if let Some(index) = self
			.faces
			.get(appearance.font.as_slice())
			.and_then(|weights| weights.get(&appearance.weight))
		{
			return *index;
		}
		let key = (&appearance.font, appearance.weight);
		let index = self.font_sets.len();
		// The first appearance builds the configured collection; later
		// shapers with the same configuration only clone it.
		let config = self.font_config.clone();
		let fonts = self.fonts.get_or_insert_with(|| default_fonts(&config));
		let mut faces = Vec::new();
		for candidate in &appearance.font {
			let style = match candidate.variant {
				Variant::Normal => FontStyle::Normal,
				Variant::Italic => FontStyle::Italic,
				Variant::Oblique => FontStyle::Oblique(None),
			};
			let weight = candidate.resolved_weight(appearance.weight);
			let def = self.stylesheet.fontdefs.get(&candidate.family);
			let families: Vec<_> = if let Some(def) = def {
				def.lookfor
					.iter()
					.find_map(|name| {
						let generic = match name.as_str() {
							"serif" => Some(parley::GenericFamily::Serif),
							"sans-serif" => {
								Some(parley::GenericFamily::SansSerif)
							}
							"monospace" => {
								Some(parley::GenericFamily::Monospace)
							}
							_ => None,
						};
						if let Some(generic) = generic {
							let ids: Vec<_> = fonts
								.collection
								.generic_families(generic)
								.collect();
							ids.into_iter()
								.find_map(|id| fonts.collection.family(id))
						} else {
							fonts.collection.family_by_name(name)
						}
					})
					.into_iter()
					.collect()
			} else {
				// Partial stylesheets used by low-level callers may omit the
				// fontdef table entirely. A declared-but-unselected variant,
				// however, is intentionally unavailable.
				if self.stylesheet.has_fontdef_variant(&candidate.family) {
					Vec::new()
				} else {
					fonts
						.collection
						.family_by_name(&candidate.family)
						.into_iter()
						.collect()
				}
			};
			for family in families {
				let Some(info) = family.match_font(
					Default::default(),
					style,
					FontWeight::new(weight as f32),
					false,
				) else {
					continue;
				};
				let Some(synthetic) =
					matching_synthetic_style(info, candidate, style)
				else {
					continue;
				};
				// Keep the family's closest match without asking `parley` to
				// synthesize bold; variable faces use their available range.
				let requested_weight = weight;
				let weight = info
					.axes()
					.iter()
					.find(|axis| axis.tag.to_be_bytes() == *b"wght")
					.map_or(info.weight().value() as u16, |axis| {
						(weight as f32).clamp(axis.min, axis.max) as u16
					});
				if let Some(data) = info.load(Some(&mut fonts.source_cache)) {
					faces.push(Face {
						family: family.name().into(),
						source_id: info.source().id(),
						font: parley::FontData::new(data, info.index()),
						style: if synthetic
							|| (matches!(info.style(), FontStyle::Oblique(_))
								&& candidate.variant == Variant::Oblique)
						{
							info.style()
						} else {
							style
						},
						weight,
						synthetic_italic: synthetic,
						synthetic_bold: candidate.synthetic_bold
							&& requested_weight >= 600
							&& weight < 600,
						emoji: def.is_some_and(|def| def.emoji),
					});
				}
			}
		}
		self.faces
			.entry(appearance.font.clone())
			.or_default()
			.insert(appearance.weight, index);
		self.font_sets.push(FontSet {
			configured_face_count: faces.len(),
			diagnostic_key: crate::document::fingerprint(&key),
			diagnostic_fonts: appearance.font.clone(),
			diagnostic_weight: appearance.weight,
			wanted_style: appearance
				.font
				.first()
				.map(|candidate| match candidate.variant {
					Variant::Normal => FontStyle::Normal,
					Variant::Italic => FontStyle::Italic,
					Variant::Oblique => FontStyle::Oblique(None),
				})
				.unwrap_or(FontStyle::Normal),
			faces,
			..Default::default()
		});
		index
	}
	/// A face for a cluster the configured stacks all miss, from scanning the
	/// whole collection's character maps. The platform's per-script fallback
	/// knows no family for the Common script — most symbol blocks — so a rare
	/// symbol would otherwise draw `.notdef` whatever fonts are installed.
	fn collection_fallback(&mut self, set: usize, text: &str) -> Option<usize> {
		let fonts = &self.font_sets[set];
		let key = (style_tag(fonts.wanted_style), fonts.diagnostic_weight);
		let found = if let Some(found) = self
			.fallbacks
			.get(&key)
			.and_then(|choices| choices.get(text))
		{
			found.clone()
		} else {
			let found = self.scan_collection(
				fonts.wanted_style,
				FontWeight::new(fonts.diagnostic_weight as f32),
				text,
			);
			// Bound retained keys across every style and weight.
			if text.len() <= 128
				&& self.fallbacks.values().map(HashMap::len).sum::<usize>()
					< 4096
			{
				self.fallbacks
					.entry(key)
					.or_default()
					.insert(text.to_owned(), found.clone());
			}
			found
		};
		let found = found?;
		let set = &mut self.font_sets[set];
		let index = set.faces[set.configured_face_count..]
			.iter()
			.position(|face| {
				face.source_id == found.source_id
					&& face.font.index == found.font.index
			})
			.map(|i| set.configured_face_count + i)
			.unwrap_or_else(|| {
				let index = set.faces.len();
				set.faces.push(found);
				index
			});
		// Replace a cached miss even when the choice cache has reached its limit.
		if text.len() <= 128
			&& (set.choices.len() < 4096 || set.choices.contains_key(text))
		{
			set.choices.insert(text.to_owned(), Some(index));
		}
		Some(index)
	}

	/// Scans every family's character maps for a face covering `text`, stops
	/// at the closest style and weight, and never picks a placeholder that
	/// maps all code points to pictures of its own.
	fn scan_collection(
		&mut self,
		wanted_style: FontStyle,
		wanted_weight: FontWeight,
		text: &str,
	) -> Option<Face> {
		let config = self.font_config.clone();
		let fonts = self.fonts.get_or_insert_with(|| default_fonts(&config));
		let names: Vec<String> =
			fonts.collection.family_names().map(str::to_owned).collect();
		let mut best: Option<((u8, u16), Face)> = None;
		for name in names {
			if name.eq_ignore_ascii_case("LastResort") {
				continue;
			}
			let Some(id) = fonts.collection.family_id(&name) else {
				continue;
			};
			let Some(family) = fonts.collection.family(id) else {
				continue;
			};
			for info in family.fonts() {
				let Some(data) = info.load(Some(&mut fonts.source_cache))
				else {
					continue;
				};
				let Some(font) = swash::FontRef::from_index(
					data.data(),
					info.index() as usize,
				) else {
					continue;
				};
				if !maps_all(font, text) {
					continue;
				}
				let style = info.style();
				// An upright face standing in for a slanted run is sheared by
				// the renderer, so it ranks just behind a real match; a
				// slanted face for upright text ranks last.
				let style_gap = if style == wanted_style {
					0
				} else if style == FontStyle::Normal
					&& wanted_style != FontStyle::Normal
				{
					1
				} else {
					2
				};
				let gap = info.weight().value() - wanted_weight.value();
				let score = (style_gap, gap.abs() as u16);
				if best
					.as_ref()
					.is_none_or(|(best_score, _)| score < *best_score)
				{
					best = Some((
						score,
						Face {
							family: family.name().into(),
							source_id: info.source().id(),
							font: parley::FontData::new(data, info.index()),
							style,
							weight: info.weight().value() as u16,
							// The scan is not a stylesheet author, so it opts
							// every upright stand-in into the shear.
							synthetic_italic: style_gap == 1,
							synthetic_bold: false,
							// Not declared by a fontdef, so no emoji slot.
							emoji: false,
						},
					));
				}
				if score == (0, 0) {
					return best.map(|(_, face)| face);
				}
			}
		}
		best.map(|(_, face)| face)
	}

	fn fallback_warning(&mut self, fonts: usize, text: &str) -> Option<String> {
		const LIMIT: usize = 64;
		// Inline images/math use an object replacement character for layout,
		// not a visible glyph. Do not report it as a missing user font.
		if text.chars().all(|c| c == '\u{fffc}' || c.is_control()) {
			return None;
		}
		let set = &self.font_sets[fonts];
		if self.warned_fallbacks.len() >= LIMIT
			|| !self.warned_fallbacks.insert(set.diagnostic_key)
		{
			return None;
		}
		let codes = text
			.chars()
			.take(8)
			.map(|c| format!("U+{:04X}", c as u32))
			.collect::<Vec<_>>()
			.join(" ");
		let resolved = set
			.faces
			.iter()
			.take(set.configured_face_count)
			.map(|f| format!("{:?} (weight {})", f.family, f.weight))
			.collect::<Vec<_>>()
			.join(", ");
		let requested = set
			.diagnostic_fonts
			.iter()
			.map(|f| {
				format!(
					"{:?} ({:?}, weight {})",
					f.family,
					f.variant,
					f.resolved_weight(set.diagnostic_weight)
				)
			})
			.collect::<Vec<_>>()
			.join(", ");
		Some(format!(
			"no face covers [{codes}]: the configured stack and the whole collection were scanned. Requested: [{}]. Available faces: [{}]. Install a font covering these code points, or point the font stack at one that does.{}",
			requested,
			resolved,
			if self.warned_fallbacks.len() == LIMIT {
				" Further font fallback warnings suppressed for this text shaper."
			} else {
				" Repeated warnings for this candidate set are suppressed."
			}
		))
	}
	fn build_layout(
		&mut self,
		text: &str,
		spans: &[Span],
		size: f32,
		base: &TextAppearance,
	) -> (parley::Layout<usize>, Vec<TextAppearance>, FaceChoices) {
		let appearances: Vec<_> = spans
			.iter()
			.map(|span| {
				self.stylesheet.inline_run_link(
					base,
					&span.style,
					span.math_error,
					span.footnote_ref,
					span.link.as_ref().map(|link| {
						crate::style::LinkKind::classify(link.as_str())
					}),
				)
			})
			.collect();
		let (base_fonts, span_fonts) =
			crate::profile::span(crate::profile::Stage::FontResolve, || {
				let base_fonts = self.resolve_fonts(base);
				let span_fonts: Vec<_> = appearances
					.iter()
					.map(|appearance| self.resolve_fonts(appearance))
					.collect();
				(base_fonts, span_fonts)
			});
		let mut choices: Vec<(Range<usize>, FaceChoice, (bool, bool))> =
			Vec::new();
		crate::profile::span(crate::profile::Stage::FontChoose, || {
			debug_assert!(
				spans.windows(2).all(|s| s[0].range.end <= s[1].range.start)
			);
			let mut span_index = 0;
			let mut parts: Vec<(usize, &str, Option<usize>)> = Vec::new();
			// Resolve whole joining-script words together; elsewhere resolve grapheme clusters.
			// All ranges are subsequently shaped in one paragraph, preserving bidi and context.
			for (start, word) in text.split_word_bound_indices() {
				let joining = word.chars().any(
					|c| matches!(c as u32,0x600..=0x1cff|0xa800..=0xabff|0x11000..=0x11fff),
				);
				parts.clear();
				for (offset, cluster) in word.grapheme_indices(true) {
					let pos = start + offset;
					while span_index < spans.len()
						&& spans[span_index].range.end <= pos
					{
						span_index += 1;
					}
					let span = spans
						.get(span_index)
						.filter(|s| s.range.start <= pos)
						.map(|_| span_index);
					if joining
						&& let Some((previous, part, previous_span)) =
							parts.last_mut()
						&& *previous_span == span
					{
						*part = &word[*previous..offset + cluster.len()];
					} else {
						parts.push((offset, cluster, span));
					}
				}
				for &(offset, part, span) in &parts {
					let pos = start + offset;
					let fonts =
						span.map(|i| span_fonts[i]).unwrap_or(base_fonts);
					let face = match self.font_sets[fonts].choose(part) {
						Some(index) => Some((fonts, index)),
						None => self
							.collection_fallback(fonts, part)
							.map(|index| (fonts, index)),
					};
					if face.is_none()
						&& let Some(warning) =
							self.fallback_warning(fonts, part)
					{
						warn!("{warning}");
					}
					let identity = |choice: FaceChoice| {
						choice.map(|(set, index)| {
							let f = &self.font_sets[set].faces[index];
							(
								&f.family,
								f.style,
								f.weight,
								f.synthetic_italic,
								f.synthetic_bold,
							)
						})
					};
					let synthetic =
						face.map_or((false, false), |(set, index)| {
							let f = &self.font_sets[set].faces[index];
							(f.synthetic_italic, f.synthetic_bold)
						});
					if let Some((range, previous, _)) = choices.last_mut()
						&& range.end == pos
						&& identity(face) == identity(*previous)
					{
						range.end = pos + part.len();
						continue;
					}
					choices.push((pos..pos + part.len(), face, synthetic));
				}
			}
		});
		let config = self.font_config.clone();
		let fonts = self.fonts.get_or_insert_with(|| default_fonts(&config));
		// Uncovered text still needs a face for `.notdef`; without one,
		// Parley aborts shaping the paragraph, including covered text.
		let fallback = self.font_sets[base_fonts]
			.faces
			.first()
			.map(|face| face.family.clone())
			.or_else(|| {
				fonts.collection.family_names().next().map(str::to_owned)
			})
			.unwrap_or_else(|| "sans-serif".into());
		let mut builder = self.context.ranged_builder(fonts, text, 1.0, false);
		builder.push_default(StyleProperty::FontSize(size));
		builder.push_default(StyleProperty::LetterSpacing(
			size * self.appearance.letter_spacing,
		));
		builder.push_default(StyleProperty::FontFamily(
			parley::FontFamilyName::Named(fallback.into()).into(),
		));
		builder.push_default(StyleProperty::FontWeight(FontWeight::NORMAL));
		builder.push_default(StyleProperty::FontStyle(FontStyle::Normal));
		builder.push_default(StyleProperty::Brush(usize::MAX));
		for (range, face, _) in &choices {
			if let Some((set, index)) = face {
				let face = &self.font_sets[*set].faces[*index];
				builder.push(
					StyleProperty::FontFamily(
						parley::FontFamilyName::Named(
							face.family.as_str().into(),
						)
						.into(),
					),
					range.clone(),
				);
				builder
					.push(StyleProperty::FontStyle(face.style), range.clone());
				builder.push(
					StyleProperty::FontWeight(FontWeight::new(
						face.weight as f32,
					)),
					range.clone(),
				);
			}
		}
		for (i, span) in spans.iter().enumerate() {
			builder.push(
				StyleProperty::LetterSpacing(
					size * appearances[i].size * appearances[i].letter_spacing,
				),
				span.range.clone(),
			);
			builder.push(StyleProperty::Brush(i), span.range.clone());
			builder.push(
				StyleProperty::FontSize(size * appearances[i].size),
				span.range.clone(),
			);
		}
		let mut layout = std::mem::take(&mut self.layout);
		crate::profile::span(crate::profile::Stage::ShapeBuild, || {
			builder.build_into(&mut layout, text);
		});
		// `parley`'s default height ceiling is `f32::MAX`; an overflowing
		// line height repeatedly yields without consuming the next cluster.
		// Shaping imposes no height limit.
		let mut breaker = layout.break_lines();
		breaker.state_mut().set_line_max_height(f32::INFINITY);
		breaker.break_remaining(f32::MAX);
		(layout, appearances, choices)
	}

	pub(crate) fn shape(
		&mut self,
		text: &str,
		spans: &[Span],
		size: f32,
		_sans: bool,
	) -> ShapedText {
		if text.is_empty() {
			return ShapedText::default();
		}
		let base = self.appearance.clone();
		let (layout, appearances, choices) =
			self.build_layout(text, spans, size, &base);
		self.finish_measured(
			text,
			spans,
			size,
			MeasuredLayout {
				layout,
				appearances,
				choices,
				base,
			},
		)
	}

	/// Returns a measured layout to the shaper's scratch storage when unused.
	pub(crate) fn discard_measured(&mut self, mut measured: MeasuredLayout) {
		measured.layout.clear();
		self.layout = measured.layout;
	}

	#[cfg_attr(
		any(),
		markview::allow_complexity(
			reason = "Keep coordinated ink-bound and glyph passes with ligature merging and RTL reordering; shared cluster indices determine selection and decoration geometry."
		)
	)]
	pub(crate) fn finish_measured(
		&mut self,
		text: &str,
		spans: &[Span],
		size: f32,
		measured: MeasuredLayout,
	) -> ShapedText {
		let MeasuredLayout {
			mut layout,
			appearances,
			choices,
			base,
		} = measured;
		let base = &base;
		let mut glyph_styles = crate::scene::GlyphStyles::default();
		let has_synthetic = choices
			.iter()
			.any(|(_, _, synthetic)| synthetic.0 || synthetic.1);
		// A cluster keeps the choice its first byte resolved to, which is the
		// face the shaper used for the whole cluster. Documents without a
		// synthetic candidate skip the lookup entirely.
		let synthetic_at = |pos: usize| {
			if !has_synthetic {
				return (false, false);
			}
			choices
				.binary_search_by(|(range, _, _)| {
					if range.end <= pos {
						std::cmp::Ordering::Less
					} else if range.start > pos {
						std::cmp::Ordering::Greater
					} else {
						std::cmp::Ordering::Equal
					}
				})
				.map_or((false, false), |i| choices[i].2)
		};
		let mut clusters: Vec<Cluster> = Vec::new();
		let mut glyph_storage = GlyphStorage::default();
		let needs_bounds = base.uses_bounds()
			|| appearances.iter().any(TextAppearance::uses_bounds);
		let mut inked_styles = HashSet::new();
		let mut bound_styles = Vec::new();
		if needs_bounds {
			for line in layout.lines() {
				for run in line.runs() {
					let coords: Arc<[i16]> = run
						.normalized_coords()
						.iter()
						.map(|c| c.to_bits())
						.collect();
					for c in run.visual_clusters() {
						if metrics::blank(&text[c.text_range()]) {
							continue;
						}
						let index = c.style().brush;
						for g in c.glyphs() {
							if appearances
								.get(index)
								.unwrap_or(base)
								.uses_bounds()
								&& self
									.glyph_bounds(
										run.font(),
										&coords,
										g.id as u16,
									)
									.is_some()
							{
								inked_styles.insert(index);
							}
						}
					}
				}
			}
		}
		for line in layout.lines() {
			for run in line.runs() {
				let coords: Arc<[i16]> = run
					.normalized_coords()
					.iter()
					.map(|c| c.to_bits())
					.collect();
				let run_start = clusters.len();
				// Logical order puts a ligature's glyph before its continuations.
				let mut inked: Option<usize> = None;
				for c in run.clusters() {
					let range = c.text_range();
					// A ligature is one glyph for several characters: `parley`
					// hands the glyph to one cluster and leaves the rest as
					// zero-glyph continuations carrying only their share of the
					// advance. Fold them into that cluster, so one cluster
					// spans the whole ligature with its full advance; a reader
					// otherwise sees selection ink over half of it and a gap
					// over the rest.
					if c.is_ligature_continuation() {
						if let Some(start) = inked {
							let start = &mut clusters[start];
							start.range.start =
								start.range.start.min(range.start);
							start.range.end = start.range.end.max(range.end);
							start.width += c.advance();
						}
						continue;
					}
					let (synthetic_italic, synthetic_bold) =
						synthetic_at(range.start);
					let mut x = 0.0;
					let glyph_start = glyph_storage.len();
					let mut bounds: Option<(f32, f32)> = None;
					let blank =
						needs_bounds && metrics::blank(&text[range.clone()]);
					let index = c.style().brush;
					let appearance = appearances.get(index).unwrap_or(base);
					let style = spans.get(index).map(|s| &s.style);
					let shift = run.font_size() * appearance.baseline
						- if style.is_some_and(|s| s.superscript) {
							size * 0.35
						} else if style.is_some_and(|s| s.subscript) {
							-size * 0.15
						} else {
							0.
						};
					let glyph_style = glyph_styles.get(
						run.font(),
						&coords,
						run.font_size(),
						(synthetic_italic, synthetic_bold),
						appearance.paint,
					);
					glyph_storage.extend(
						glyph_style,
						c.glyphs().map(|g| {
							if !blank
								&& appearance.uses_bounds()
								&& let Some((lo, hi)) = self.glyph_bounds(
									run.font(),
									&coords,
									g.id as u16,
								) {
								let lo = lo * run.font_size() - g.y;
								let hi = hi * run.font_size() - g.y;
								bounds =
									Some(bounds.map_or((lo, hi), |(a, b)| {
										(a.min(lo), b.max(hi))
									}));
							}
							let glyph = GlyphPosition {
								id: g.id as u16,
								x: x + g.x,
								y: g.y + shift,
							};
							x += g.advance;
							glyph
						}),
					);
					inked = Some(clusters.len());
					let metrics = run.font_metrics();
					let bounds = bounds.unwrap_or(
						if inked_styles.contains(&index) && blank {
							(f32::INFINITY, f32::NEG_INFINITY)
						} else {
							(-metrics.descent, metrics.ascent)
						},
					);
					let edge = |edge: crate::style::TextEdge, top| {
						edge.position(metrics, run.font_size(), bounds, top)
					};
					clusters.push(Cluster {
						rtl: c.is_rtl(),
						metrics: ClusterMetrics {
							range,
							width: c.advance(),
							mixed: (false, false),
							glyph_count: glyph_storage.len() - glyph_start,
						},
						ascent: (edge(appearance.top_edge, true) - shift)
							.max(0.),
						descent: (shift - edge(appearance.bottom_edge, false))
							.max(0.),
						background: (
							edge(appearance.background_top_edge, true) - shift,
							shift
								- edge(
									appearance.background_bottom_edge,
									false,
								),
						),
						baseline_shift: shift,
						glyphs: glyph_start..glyph_storage.len(),
					});
					if needs_bounds {
						bound_styles.push(index);
					}
				}
				if run.is_rtl() {
					clusters[run_start..].reverse();
					if needs_bounds {
						bound_styles[run_start..].reverse();
					}
				}
			}
		}
		if needs_bounds {
			// Empty bounds contribute no edges; resolve the fragment before
			// backgrounds reach the scene, including its leading/trailing spaces.
			let mut backgrounds: HashMap<usize, (f32, f32)> = HashMap::new();
			for (c, &index) in clusters.iter().zip(&bound_styles) {
				backgrounds
					.entry(index)
					.and_modify(|b| {
						b.0 = b.0.max(c.background.0);
						b.1 = b.1.max(c.background.1);
					})
					.or_insert(c.background);
			}
			for (c, index) in clusters.iter_mut().zip(bound_styles) {
				c.background = backgrounds[&index];
			}
		}
		layout.clear();
		self.layout = layout;
		ShapedText {
			clusters,
			glyphs: glyph_storage,
		}
	}

	/// A reader-chrome label. The appearance comes from `paint`'s condition,
	/// which is always a UI condition for chrome.
	pub fn label(
		&mut self,
		text: &str,
		size: f32,
		x: f32,
		baseline: f32,
		paint: Paint,
	) -> Vec<Draw> {
		self.label_measured(text, size, x, baseline, paint).0
	}

	/// A chrome label whose visible glyph bounds are centred on `center_y`.
	pub fn centered_label(
		&mut self,
		text: &str,
		size: f32,
		x: f32,
		center_y: f32,
		paint: Paint,
	) -> Vec<Draw> {
		let mut draws = self.label(text, size, x, 0.0, paint);
		self.center_draws(&mut draws, center_y);
		draws
	}

	/// Center a shaped label's visible glyph bounds on `center_y`.
	pub(crate) fn center_draws(&mut self, draws: &mut [Draw], center_y: f32) {
		let mut bounds: Option<(f32, f32)> = None;
		for draw in draws.iter() {
			if let Draw::Glyph(g) = draw
				&& let Some((lo, hi)) =
					self.glyph_bounds(&g.font, &g.coords, g.id)
			{
				let top = g.y - hi * g.size;
				let bottom = g.y - lo * g.size;
				bounds = Some(bounds.map_or((top, bottom), |(a, b)| {
					(a.min(top), b.max(bottom))
				}));
			}
		}
		let offset = center_y - bounds.map_or(0.0, |(a, b)| (a + b) / 2.0);
		for draw in draws {
			draw.translate(0.0, offset);
		}
	}

	/// A label together with the advance width it occupies, so a caller that
	/// needs both does not shape the text twice.
	pub fn label_measured(
		&mut self,
		text: &str,
		size: f32,
		x: f32,
		baseline: f32,
		paint: Paint,
	) -> (Vec<Draw>, f32) {
		let (draws, _, width) =
			self.label_runs_measured(text, size, x, baseline, paint);
		(draws, width)
	}

	/// The same label, with the byte range of `text` behind each glyph draw, so
	/// a caller that embeds the characters can name them.
	pub fn label_runs_measured(
		&mut self,
		text: &str,
		size: f32,
		x: f32,
		baseline: f32,
		paint: Paint,
	) -> (Vec<Draw>, Vec<Range<usize>>, f32) {
		let old = self.appearance.clone();
		let condition = match paint {
			Paint::Styled(c, _) => c,
			Paint::Scoped(_, c, _) => c,
			_ => Condition::Ui,
		};
		let parent = if condition.ui() {
			self.stylesheet
				.text(&TextAppearance::default(), Condition::Ui)
		} else {
			old
		};
		let appearance = self.stylesheet.text(&parent, condition);
		let paint = if matches!(
			paint,
			Paint::Styled(_, crate::style::ColorField::Color)
		) {
			appearance.paint
		} else {
			paint
		};
		let background = (!condition.ui()).then_some(Paint::Styled(
			condition,
			crate::style::ColorField::Background,
		));
		self.label_runs(text, size, x, baseline, &appearance, paint, background)
	}

	/// Shapes one character a formula cannot draw with its KaTeX face, such as
	/// CJK or emoji, in the formula's own `[math]` appearance.
	pub fn math_fallback(
		&mut self,
		text: &str,
		size: f32,
		x: f32,
		baseline: f32,
		appearance: &TextAppearance,
	) -> (Vec<Draw>, Vec<Range<usize>>, f32) {
		self.label_runs(text, size, x, baseline, appearance, Paint::Text, None)
	}

	/// Shape a label with an appearance that the caller already resolved, so a
	/// text element keeps its own typography instead of the UI default.
	#[expect(
		clippy::too_many_arguments,
		reason = "Label text, geometry, appearance and paints are independent inputs"
	)]
	pub fn label_with(
		&mut self,
		text: &str,
		size: f32,
		x: f32,
		baseline: f32,
		appearance: &TextAppearance,
		paint: Paint,
		background: Option<Paint>,
	) -> (Vec<Draw>, f32) {
		let (draws, _, width) = self
			.label_runs(text, size, x, baseline, appearance, paint, background);
		(draws, width)
	}

	/// The same label, with the byte range of `text` each glyph draw came from.
	/// A PDF export needs that mapping to name the characters it embeds; the
	/// returned ranges are parallel to the `Draw::Glyph` items in order.
	#[expect(
		clippy::too_many_arguments,
		reason = "Label text, geometry, appearance and paints are independent inputs"
	)]
	pub fn label_runs(
		&mut self,
		text: &str,
		size: f32,
		x: f32,
		baseline: f32,
		appearance: &TextAppearance,
		paint: Paint,
		background: Option<Paint>,
	) -> (Vec<Draw>, Vec<Range<usize>>, f32) {
		let old = self.appearance.clone();
		self.appearance = appearance.clone();
		let decoration = appearance.decoration.clone();
		let clusters = self.shape(text, &[], size * appearance.size, true);
		self.appearance = old;
		let mut draws = Vec::new();
		let mut ranges = Vec::new();
		let mut cursor = x;
		if let Some(background) = background
			&& !clusters.is_empty()
		{
			let width = clusters.iter().map(|c| c.width).sum();
			let ascent = clusters
				.iter()
				.map(|c| c.background.0)
				.fold(f32::NEG_INFINITY, f32::max);
			let descent = clusters
				.iter()
				.map(|c| c.background.1)
				.fold(f32::NEG_INFINITY, f32::max);
			draws.push(Draw::Rect(
				crate::scene::Rect {
					x,
					y: baseline - ascent,
					w: width,
					h: (ascent + descent).max(0.),
				},
				background,
			));
		}
		let shift = clusters.first().map_or(0., |c| c.baseline_shift);
		let actual_size = size * appearance.size;
		let has_underline = decoration
			.contains(&crate::style::Decoration::Underline)
			|| decoration.contains(&crate::style::Decoration::DashedUnderline);
		let mut styles = crate::scene::GlyphStyles::default();
		let mut ink = Vec::new();
		for c in &clusters {
			let skips = has_underline
				&& !decoration::continuous_ink(
					text.get(c.metrics.range.clone()).unwrap_or(""),
				);
			for mut g in clusters.glyphs.iter(c.glyphs.clone()) {
				if skips
					&& let Some(rect) =
						decoration::glyph_ink(self, &g, cursor, baseline)
				{
					ink.push(rect);
				}
				g.x += cursor;
				g.y += baseline;
				styles.repaint(&mut g, paint);
				draws.push(Draw::Glyph(g));
				ranges.push(c.metrics.range.clone());
			}
			cursor += c.metrics.width;
		}
		for d in decoration {
			if d == crate::style::Decoration::Strike {
				draws.push(Draw::Rect(
					crate::scene::Rect {
						x,
						y: baseline + shift - actual_size * 0.3,
						w: cursor - x,
						h: 1.,
					},
					paint,
				));
				continue;
			}
			let (y, h) =
				decoration::underline_band(actual_size, baseline, shift);
			let spans = markview_geometry::skip_ink(
				x..cursor,
				y..y + h,
				ink.iter().copied(),
				decoration::skip_ink_gap(actual_size),
			);
			if d == crate::style::Decoration::DashedUnderline {
				for span in spans {
					for (left, width) in crate::dash::segments(
						span.start,
						span.end - span.start,
						x,
					) {
						draws.push(Draw::Rect(
							crate::scene::Rect {
								x: left,
								y,
								w: width,
								h,
							},
							paint,
						));
					}
				}
			} else {
				for span in spans {
					draws.push(Draw::Rect(
						crate::scene::Rect {
							x: span.start,
							y,
							w: span.end - span.start,
							h,
						},
						paint,
					));
				}
			}
		}
		(draws, ranges, cursor - x)
	}

	/// Advance width of a UI label at `size`.
	pub fn text_width(&mut self, text: &str, size: f32) -> f32 {
		if text.is_empty() {
			return 0.;
		}
		let base = self.appearance.clone();
		let (mut layout, _, _) =
			self.build_layout(text, &[], size * base.size, &base);
		// Keep `shape`'s ligature grouping and visual summation order.
		let mut advances = Vec::new();
		for line in layout.lines() {
			for run in line.runs() {
				let start = advances.len();
				for c in run.clusters() {
					if c.is_ligature_continuation() {
						*advances.last_mut().unwrap() += c.advance();
					} else {
						advances.push(c.advance());
					}
				}
				if run.is_rtl() {
					advances[start..].reverse();
				}
			}
		}
		layout.clear();
		self.layout = layout;
		advances.into_iter().sum()
	}

	/// Shorten `text` to `max` width, keeping its start and end like a browser.
	pub fn fit(&mut self, text: &str, size: f32, max: f32) -> String {
		if self.text_width(text, size) <= max {
			return text.to_string();
		}
		let chars: Vec<&str> = text.graphemes(true).collect();
		let mut tail = 16.min(chars.len() / 3);
		while tail > 0
			&& self.text_width(
				&format!("…{}", chars[chars.len() - tail..].concat()),
				size,
			) > max
		{
			tail -= 1;
		}
		if self.text_width("…", size) > max {
			return String::new();
		}
		let build = |head: usize| {
			let mut out = chars[..head].concat();
			out.push('…');
			out.push_str(&chars[chars.len() - tail..].concat());
			out
		};
		let (mut lo, mut hi) = (0, chars.len() - tail);
		while lo < hi {
			let mid = (lo + hi).div_ceil(2);
			if self.text_width(&build(mid), size) <= max {
				lo = mid;
			} else {
				hi = mid - 1;
			}
		}
		build(lo)
	}

	/// A right-aligned label, trimmed to `max` width.
	pub fn right_label(
		&mut self,
		text: &str,
		size: f32,
		max: f32,
		right: f32,
		baseline: f32,
		paint: Paint,
	) -> Vec<Draw> {
		let text = self.fit(text, size, max);
		let width = self.text_width(&text, size);
		self.label(&text, size, (right - width).max(0.0), baseline, paint)
	}
}

#[cfg(test)]
mod stylesheet_tests;

fn matching_synthetic_style(
	info: &parley::fontique::FontInfo,
	candidate: &Font,
	style: FontStyle,
) -> Option<bool> {
	let axis = |tag: &[u8; 4], value: f32| {
		info.axes().iter().any(|a| {
			a.tag.to_be_bytes() == *tag && a.min <= value && value <= a.max
		})
	};
	let exact_style = info.style() == style
		|| (candidate.variant == Variant::Oblique
			&& matches!(info.style(), FontStyle::Oblique(_)))
		|| match candidate.variant {
			Variant::Italic => axis(b"ital", 1.),
			Variant::Oblique => axis(b"slnt", -14.),
			Variant::Normal => axis(b"ital", 0.) || axis(b"slnt", 0.),
		};
	// A candidate may shear an upright face when the family
	// has no italic or oblique of its own.
	let synthetic = !exact_style
		&& candidate.synthetic_italic
		&& info.style() == FontStyle::Normal;
	if !exact_style && !synthetic {
		return None;
	}
	Some(synthetic)
}

#[cfg(test)]
mod cache_tests;
#[cfg(test)]
mod measured_tests;
