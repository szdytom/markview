//! Mermaid diagrams, rendered to SVG on the image workers.
//!
//! Parsing a diagram does not depend on how it is drawn, so the two are cached
//! apart: one parse per source, and one SVG per source and theme. Switching
//! themes therefore lays out and renders again, but never parses again.

mod math;

use super::fonts::DiagramFonts;
use anyhow::{Result, anyhow, bail};
use markview_layout::style::{Color, MermaidStyle, Stylesheet};
use pele_rs::{DiagramKind, Limits, Palette, ParsedDiagram, RenderOptions};
use std::{
	borrow::Borrow,
	collections::{HashMap, VecDeque},
	hash::Hash,
	sync::{Arc, Mutex, OnceLock},
};

/// Diagrams kept rendered per process. Diagram source is small, so a count cap
/// bounds the cached SVGs and parsed graphs while a reflow or a reopened file
/// never re-renders. Every theme shares both caps, so alternating two themes
/// through a large document re-renders rather than growing without bound.
const CACHE_CAPACITY: usize = 32;

/// Keep the source and nesting limits at the document boundary. Pele's
/// parser separately caps expanded flowchart edges before layout.
pub(super) const MAX_SOURCE_BYTES: usize = 8 * 1024;
pub(super) const MAX_LABEL_NESTING: usize = 64;
pub(super) const MAX_FLOWCHART_EDGES: usize = 255;
const LIMITS: Limits = Limits {
	source: MAX_SOURCE_BYTES,
	output: 1024 * 1024,
	max_edges: MAX_FLOWCHART_EDGES,
	max_depth: MAX_LABEL_NESTING,
};

#[derive(Clone)]
pub(super) struct DiagramTheme {
	style: MermaidStyle,
	font_family: String,
	generic_font_families: Vec<(String, Vec<String>)>,
	metrics: Option<Arc<DiagramFonts>>,
	fingerprint: u64,
}

impl DiagramTheme {
	pub(super) fn fingerprint(&self) -> u64 {
		self.fingerprint
	}

	pub(super) fn font_family(&self) -> &str {
		&self.font_family
	}

	pub(super) fn generic_font_families(&self) -> &[(String, Vec<String>)] {
		&self.generic_font_families
	}

	pub(super) fn with_metrics(&self, metrics: Arc<DiagramFonts>) -> Self {
		Self {
			metrics: Some(metrics),
			..self.clone()
		}
	}

	fn palette(&self, kind: DiagramKind) -> Palette {
		let style = &self.style;
		let mut palette = match style.preset() {
			"dark" => Palette::dark(),
			"forest" => Palette {
				surface: "#e1edce".into(),
				surface_alt: "#f1f5e8".into(),
				border: "#658550".into(),
				accent: "#4f793b".into(),
				..Palette::light()
			},
			"neutral" => Palette {
				series: [
					"#575757", "#969696", "#727272", "#ababab", "#757575",
					"#bdbdbd", "#434343", "#8a8a8a",
				]
				.map(str::to_owned),
				..Palette::light()
			},
			_ => Palette::light(),
		};
		macro_rules! apply_colors {
			($($field:ident = $value:expr),* $(,)?) => {
				$(if let Some(color) = $value { palette.$field = hex(color); })*
			};
		}
		apply_colors!(
			bg = style.background,
			fg = style.primary_text_color.or(style.text_color),
			line = style.line_color,
			surface = style.primary_color,
			surface_alt = style.cluster_background.or(style.secondary_color),
			border = style.primary_border_color.or(style.cluster_border),
		);
		match kind {
			DiagramKind::Sequence => {
				apply_colors!(
					surface = style.sequence_actor_fill,
					surface_alt = style.sequence_note_fill,
					border = style.sequence_actor_border,
					line = style.line_color.or(style.sequence_actor_line),
				);
			}
			DiagramKind::GitGraph => {
				if let Some(colors) = style.git_colors {
					palette.series = colors.map(hex);
				}
			}
			DiagramKind::Pie => {
				if let Some(colors) = style.pie_colors {
					palette.series = colors.map(hex);
				}
			}
			_ => {}
		}
		palette
	}
}

/// Resolves the SVG font list once for both drawing and measurement.
pub(super) fn resolve(sheet: &Stylesheet) -> DiagramTheme {
	let style = MermaidStyle {
		background: sheet.diagram_background(),
		..sheet.mermaid.clone()
	};
	let font_family = candidate_families(sheet)
		.into_iter()
		.map(|family| quote(&family))
		.collect::<Vec<_>>()
		.join(", ");
	let generic_font_families = sheet.svg_generic_font_families();
	let fingerprint = crate::document::fingerprint(&(
		format!("{style:?}"),
		&font_family,
		&generic_font_families,
	));
	DiagramTheme {
		style,
		font_family,
		generic_font_families,
		metrics: None,
		fingerprint,
	}
}

pub(super) fn candidate_families(sheet: &Stylesheet) -> Vec<String> {
	let configured = sheet.mermaid_font_families();
	if configured.is_empty() {
		vec!["sans-serif".to_owned()]
	} else {
		configured.into_iter().map(str::to_owned).collect()
	}
}

/// A family name as a font list spells it. A name with a space is single
/// quoted; the renderer strips the quotes again for the SVG, where a double
/// quote would end the `font-family` attribute.
fn quote(name: &str) -> String {
	if name.contains(' ') && !name.contains('\'') {
		format!("'{name}'")
	} else {
		name.to_owned()
	}
}

/// The `#RRGGBB` (or `#RRGGBBAA`) spelling the renderer reads. An opaque color
/// stays six digits, which every SVG reader understands.
fn hex(color: Color) -> String {
	if color.0 & 255 == 255 {
		format!("#{:06x}", color.0 >> 8)
	} else {
		format!("#{:08x}", color.0)
	}
}

/// A map that forgets its oldest insertion, so every cache here is bounded by
/// a count rather than by the documents a reader happened to open.
struct Bounded<K, V> {
	entries: HashMap<K, V>,
	order: VecDeque<K>,
}

impl<K, V> Default for Bounded<K, V> {
	fn default() -> Self {
		Self {
			entries: HashMap::new(),
			order: VecDeque::new(),
		}
	}
}

impl<K: Eq + Hash + Clone, V> Bounded<K, V> {
	fn get<Q>(&self, key: &Q) -> Option<&V>
	where
		K: Borrow<Q>,
		Q: Hash + Eq + ?Sized,
	{
		self.entries.get(key)
	}

	fn insert(&mut self, key: K, value: V) {
		if self.entries.insert(key.clone(), value).is_none() {
			self.order.push_back(key);
		}
		while self.order.len() > CACHE_CAPACITY {
			if let Some(oldest) = self.order.pop_front() {
				self.entries.remove(&oldest);
			}
		}
	}
}

/// Parsed diagrams by source, which is what a theme change reuses.
type ParsedCache = Bounded<String, Arc<ParsedDiagram>>;

/// Rendered SVGs by theme, font configuration and source.
type SvgCache = Bounded<(u64, Option<u64>, String), Arc<str>>;

fn parsed_cache() -> &'static Mutex<ParsedCache> {
	static CACHE: OnceLock<Mutex<ParsedCache>> = OnceLock::new();
	CACHE.get_or_init(|| Mutex::new(Bounded::default()))
}

fn svg_cache() -> &'static Mutex<SvgCache> {
	static CACHE: OnceLock<Mutex<SvgCache>> = OnceLock::new();
	CACHE.get_or_init(|| Mutex::new(Bounded::default()))
}

/// Whether `code`'s `{...}` nesting stays inside the normalizer's budget. The
/// scan is over the raw source, so it also catches markup assembled inside a
/// quoted label; `}` is allowed to close more than it opened so a stray one
/// never underflows.
pub(super) fn within_nesting_budget(code: &str) -> bool {
	let mut depth = 0usize;
	let mut deepest = 0usize;
	for byte in code.bytes() {
		match byte {
			b'{' => {
				depth += 1;
				deepest = deepest.max(depth);
			}
			b'}' => depth = depth.saturating_sub(1),
			_ => {}
		}
	}
	deepest <= MAX_LABEL_NESTING
}

/// The parsed diagram for `code`, parsing it on first use.
fn parsed(code: &str) -> Result<Arc<ParsedDiagram>> {
	if let Some(parsed) =
		markview_layout::sync::cache(parsed_cache(), "Mermaid parse cache")
			.get(code)
	{
		return Ok(parsed.clone());
	}
	let parsed = Arc::new(
		pele_rs::parse(
			code,
			&pele_rs::ParseOptions {
				limits: LIMITS,
				config: None,
			},
		)
		.map_err(|error| anyhow!("Mermaid: {error}"))?,
	);
	let mut cache =
		markview_layout::sync::cache(parsed_cache(), "Mermaid parse cache");
	if let Some(existing) = cache.get(code) {
		return Ok(existing.clone());
	}
	cache.insert(code.to_owned(), parsed.clone());
	Ok(parsed)
}

fn render_bounded(code: &str, theme: &DiagramTheme) -> Result<String> {
	if code.len() > MAX_SOURCE_BYTES {
		bail!(
			"Mermaid: diagram source exceeds {} KiB",
			MAX_SOURCE_BYTES / 1024
		);
	}
	if !within_nesting_budget(code) {
		bail!("Mermaid: label markup nests deeper than {MAX_LABEL_NESTING}");
	}
	let parsed = parsed(code)?;
	let palette = theme.palette(parsed.kind());
	let background = palette.bg.clone();
	let options = RenderOptions {
		font_family: Some(theme.font_family.clone()),
		font_size: theme.style.font_size.map(f64::from),
		measurer: theme
			.metrics
			.as_ref()
			.map(|fonts| fonts.pele_measurer(&theme.font_family)),
		palette: Some(palette),
		limits: LIMITS,
		links: false,
		images: false,
		math: Some(Box::new(math::render)),
		..RenderOptions::default()
	};
	let mut svg = parsed
		.render(&options)
		.map_err(|error| anyhow!("Mermaid: {error}"))?
		.svg;
	let end = svg.find('>').expect("Pele writes an SVG root") + 1;
	// `normal` spacing is already the SVG default and triggers usvg warnings.
	let mut root =
		svg[..end].replace("letter-spacing:normal;word-spacing:normal;", "");
	// The palette's paper affects contrasts but Pele does not paint it.
	use std::fmt::Write as _;
	let _ = write!(
		root,
		r#"<rect width="100%" height="100%" fill="{background}"/>"#
	);
	svg.replace_range(..end, &root);
	Ok(svg)
}

/// The SVG for a diagram source under one theme, rendering it on first use.
/// The render runs outside the lock, so independent diagrams do not serialize
/// on the cache.
pub(super) fn svg(code: &str, theme: &DiagramTheme) -> Result<Arc<str>> {
	let key = (
		theme.fingerprint(),
		theme.metrics.as_ref().map(|fonts| fonts.key()),
		code.to_owned(),
	);
	if let Some(svg) =
		markview_layout::sync::cache(svg_cache(), "Mermaid SVG cache").get(&key)
	{
		return Ok(svg.clone());
	}
	let svg: Arc<str> = render_bounded(code, theme)?.into();
	let mut cache =
		markview_layout::sync::cache(svg_cache(), "Mermaid SVG cache");
	if let Some(existing) = cache.get(&key) {
		return Ok(existing.clone());
	}
	cache.insert(key, svg.clone());
	Ok(svg)
}

#[cfg(test)]
mod tests {
	use super::*;

	/// A stylesheet whose `[mermaid]` table is exactly `table`, so a test
	/// resolves the way a theme does, font definitions included.
	fn theme(table: &str) -> DiagramTheme {
		resolve(
			&Stylesheet::parse(&format!(
				"format_version=4\nversion=1\n[mermaid]\n{table}"
			))
			.unwrap(),
		)
	}

	fn default_theme() -> DiagramTheme {
		resolve(&Stylesheet::default())
	}

	fn dark() -> DiagramTheme {
		theme("theme='dark'")
	}

	fn cached_parse(code: &str) -> Arc<ParsedDiagram> {
		parsed_cache()
			.lock()
			.unwrap()
			.get(code)
			.cloned()
			.expect("the parse is cached")
	}

	#[test]
	fn renders_each_source_once() {
		let code = "graph TD\n X[one]-->Y[two]\n";
		let theme = default_theme();
		let first = svg(code, &theme).unwrap();
		assert!(first.contains("<svg"));
		assert!(Arc::ptr_eq(&first, &svg(code, &theme).unwrap()));
	}

	#[test]
	fn a_theme_change_reuses_the_parsed_source() {
		let code = "graph TD\n Reuse[keep]-->Parsed[once]\n";
		let light = svg(code, &default_theme()).unwrap();
		let parsed = cached_parse(code);
		let dark_svg = svg(code, &dark()).unwrap();
		assert!(Arc::ptr_eq(&parsed, &cached_parse(code)));
		// The two themes really do draw differently, and both stay cached.
		assert_ne!(light, dark_svg);
		assert!(dark_svg.contains(r##"height="100%" fill="#1e1e1e""##));
		assert!(Arc::ptr_eq(&dark_svg, &svg(code, &dark()).unwrap()));
	}

	#[test]
	fn diagram_paper_and_edge_labels_follow_the_document() {
		let code = "graph TD\n A--> |label| B\n";
		for (mut sheet, condition) in [
			((*Stylesheet::bundled(false)).clone(), "body"),
			((*Stylesheet::bundled_print()).clone(), "page"),
		] {
			for color in ["#f9fafc", "#fff8e7"] {
				sheet.merge(
					&Stylesheet::parse(&format!(
						"format_version=4\nversion=1\n[[rule]]\nwhen=['{condition}']\nbackground='{color}'"
					))
					.unwrap(),
				);
				let svg = svg(code, &resolve(&sheet)).unwrap();
				assert!(
					svg.contains(&format!(r#"height="100%" fill="{color}""#))
				);
				let label =
					svg.split("class=\"pele-edge-label\"").nth(1).unwrap();
				let patch = label.split("/>").next().unwrap();
				assert!(
					patch.contains(&format!(r#"fill="{color}""#)),
					"{patch}"
				);
			}
		}
	}

	#[test]
	fn a_custom_background_reaches_the_svg() {
		let svg = svg(
			"graph TD\n X[one]-->Y[two]\n",
			&theme("background='#202630'"),
		)
		.unwrap();
		assert!(svg.contains("#202630"), "{svg}");
	}

	#[test]
	fn a_font_family_resolves_font_definitions_like_a_rule() {
		let sheet = Stylesheet::parse(
			"format_version=4\nversion=1\n\
			 [[fontdef]]\nid='reading'\nlookfor=['Noto Serif CJK SC', 'serif']\n\
			 [[fontdef]]\nid='emoji'\nemoji=true\nlookfor=['Noto Color Emoji']\n\
			 [mermaid]\nfont_family=['reading', 'emoji', 'monospace']",
		)
		.unwrap();
		let theme = resolve(&sheet);
		assert_eq!(
			theme.font_family,
			"'Noto Serif CJK SC', serif, 'Noto Color Emoji', monospace"
		);
		// A `fontdef` the sheet declares but did not select resolves to
		// nothing, as it does for a rule.
		let sheet = Stylesheet::parse(
			"format_version=4\nversion=1\n\
			 [[fontdef]]\nid='serif[cjk]'\ntype='TC'\nlookfor=['Songti TC']\n\
			 [mermaid]\nfont_family=['serif[cjk]', 'monospace']",
		)
		.unwrap();
		assert_eq!(resolve(&sheet).font_family, "monospace");
	}

	#[test]
	fn malformed_source_is_an_error() {
		assert!(svg("flowchart LR\n--> B\n", &default_theme()).is_err());
	}

	#[test]
	fn math_renders_in_nodes_edges_and_sequence_labels() {
		for code in [
			r#"flowchart LR
			A["Value $$x_1$$"] -->|"$$\frac{1}{2}$$"| B["$$\sqrt{y}$$"]"#,
			r#"sequenceDiagram
			participant A as Value $$x_1$$
			A->>B: $$\frac{1}{2}$$
			Note over B: $$\sqrt{y}$$"#,
		] {
			let svg = svg(code, &default_theme()).unwrap();
			assert!(svg.matches("class=\"pele-math\"").count() >= 3, "{svg}");
			assert!(!svg.contains("$$"), "{svg}");
			assert!(!svg.contains("foreignObject"), "{svg}");
			assert!(!svg.contains(r"\frac"), "{svg}");
		}
	}

	#[test]
	fn math_pixels_follow_the_label_color_and_keep_authored_colors() {
		for foreground in ["#ff0000", "#ffffff"] {
			let svg = svg(
				r#"flowchart LR
				A["$$x + \textcolor{blue}{y}$$"]"#,
				&theme(&format!(
					"theme='dark'\nprimary_text_color='{foreground}'"
				)),
			)
			.unwrap();
			let tree =
				markview_image::parse_svg(svg.as_bytes(), None, &[]).unwrap();
			let decoded = markview_image::rasterize_svg(&tree, None).unwrap();
			let colors = decoded.pixels.rgba.as_chunks::<4>().0;
			let expected = if foreground == "#ff0000" {
				[255, 0, 0, 255]
			} else {
				[255, 255, 255, 255]
			};
			assert!(
				colors.contains(&expected),
				"missing label color {foreground}"
			);
			assert!(
				colors.contains(&[0, 0, 255, 255]),
				"missing authored blue"
			);
		}
	}

	#[test]
	fn invalid_math_stays_literal_without_hiding_valid_math() {
		let svg = svg(
			r#"flowchart LR
			A["$$\frac{$$ and $$x^2$$"]"#,
			&default_theme(),
		)
		.unwrap();
		assert!(svg.contains(r"$$\frac{$$"), "{svg}");
		assert_eq!(svg.matches("class=\"pele-math\"").count(), 1);
	}

	#[test]
	fn over_budget_math_stays_literal() {
		let latex = r"\begin{array}{:c}\rule{1em}{30000em}\end{array}";
		let svg = svg(
			&format!("flowchart LR\nA[\"$${latex}$$\"]"),
			&default_theme(),
		)
		.unwrap();
		assert!(!svg.contains("class=\"pele-math\""), "{svg}");
		assert!(svg.contains(&format!("$${latex}$$")), "{svg}");
	}

	#[test]
	fn a_subgraph_keeps_its_left_to_right_direction() {
		let fixture = include_str!("../../tests/fixtures/diagrams/subgraph.md");
		let lf = fixture.replace("\r\n", "\n");
		let crlf = lf.replace('\n', "\r\n");
		for (ending, markdown) in [("LF", lf), ("CRLF", crlf)] {
			let doc = markview_commonmark::parse(markdown);
			let mut images = Vec::new();
			for block in doc.blocks() {
				block.images(&mut images);
			}
			let [image] = images.as_slice() else {
				panic!("expected one image with {ending} line endings");
			};
			let diagram = image.source.diagram().expect("expected a diagram");
			let svg = svg(&diagram.source, &default_theme()).unwrap();
			let centers = ['A', 'B', 'C', 'D', 'E', 'F'].map(|id| {
				let marker = format!(r#"data-id="{id}" transform="translate("#);
				let transform = svg.split_once(&marker).unwrap().1;
				let (x, y) = transform
					.split_once(')')
					.unwrap()
					.0
					.split_once(',')
					.unwrap();
				(x.parse::<f64>().unwrap(), y.parse::<f64>().unwrap())
			});
			for [a, b] in centers.array_windows() {
				assert!(a.0 < b.0 && a.1 == b.1, "{ending}: {centers:?}");
			}
		}
	}

	#[test]
	fn over_budget_graph_is_rejected_before_layout() {
		// The chain stays under the byte cap but exceeds the edge limit.
		let mut code = String::from("flowchart TD\n");
		for i in 0..(MAX_FLOWCHART_EDGES + 1) {
			code.push_str(&format!("N{i}-->N{}\n", i + 1));
		}
		let error = format!("{:#}", svg(&code, &default_theme()).unwrap_err());
		assert!(error.contains("edges"), "{error}");
	}
}
