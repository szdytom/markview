//! Stylesheet cascading and resolved semantic appearance.
#[cfg(test)]
mod proptests;

mod media;
mod numbering;
mod parse;
mod source;
mod types;
use crate::{
	document::TextStyle,
	scene::{Paint, SCROLLBAR_GUTTER, ScrollbarMetrics},
};
use anyhow::{Result, bail};
pub use media::{Media, MediaContext};
pub use numbering::NumberingPattern;
use serde::Deserialize;
pub use source::StylesheetSource;
use std::{
	collections::BTreeMap,
	ops::{Deref, DerefMut},
	sync::{Arc, LazyLock, OnceLock},
};
pub use types::{
	BorderCollapse, CaptionSource, CjkType, Color, ColorField, Condition,
	ConditionSet, Decoration, Font, FontArchive, FontDefType, FontDefinition,
	FontFamily, FontFile, FontSource, LinkKind, MAX_CHAIN, MarkerShape,
	MarkerShapes, MermaidStyle, Padding, PageEdgeStyle, PageStyle, Rule,
	SYNTHETIC_ITALIC_ANGLE_DEG, SvgStyle, TagAlign, TextAlign, TextEdge,
	TextMetric, Variant, chain_of, chain_push, chain_set, parse_paper_size,
};
use types::{CHAIN_BITS, CHAIN_MASK};

/// The supported MVSS file format version.
pub const FORMAT_VERSION: i64 = 4;

/// The inline conditions this style activates, in application order.
pub fn text_conditions(
	style: &TextStyle,
	linked: bool,
) -> impl Iterator<Item = Condition> {
	ordered_conditions(style, linked, None)
}

/// The inline conditions plus the optional target kind, in cascade order.
fn ordered_conditions(
	style: &TextStyle,
	linked: bool,
	link_kind: Option<LinkKind>,
) -> impl Iterator<Item = Condition> {
	use self::Condition as C;
	[
		style.italic.then_some(C::Em),
		style.bold.then_some(C::Strong),
		linked.then_some(C::Link),
		link_kind.map(LinkKind::condition),
		style.strike.then_some(C::Del),
		style.superscript.then_some(C::Sup),
		style.subscript.then_some(C::Sub),
		style.code.then_some(C::Code),
		style.mark.then_some(C::Mark),
	]
	.into_iter()
	.flatten()
}

/// A supported stylesheet destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StyleTarget {
	Ui,
	Pdf,
}
impl StyleTarget {
	pub fn as_str(self) -> &'static str {
		match self {
			Self::Ui => "ui",
			Self::Pdf => "pdf",
		}
	}
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
	pub name: Option<String>,
	pub description: Option<String>,
	pub author: Option<String>,
}
/// Media-independent stylesheet metadata, fonts and drawing configuration.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StylesheetProperties {
	/// Version of the theme represented by this stylesheet.
	pub version: u64,
	pub targets: Vec<StyleTarget>,
	pub fontdefs: BTreeMap<String, FontDefinition>,
	fontdef_variants: BTreeMap<(String, Option<FontDefType>), FontDefinition>,
	/// Downloadable families in declaration order, each id declared once. A
	/// higher layer replaces a whole entry rather than merging into it.
	pub font_families: Vec<FontFamily>,
	cjk_type: CjkType,
	pub meta: Metadata,
	/// Paper, margins and page furniture for the PDF export.
	pub page: PageStyle,
	/// How generic SVG font requests resolve to configured family candidates.
	pub svg: SvgStyle,
	/// How Mermaid diagrams are drawn. Like the page, it holds no cascade: a
	/// merged stylesheet overlays it field by field.
	pub mermaid: MermaidStyle,
}

/// A stylesheet resolved for one media environment, ready for rendering.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stylesheet {
	properties: Arc<StylesheetProperties>,
	/// Rules keyed by the canonical condition set they require.
	pub rules: BTreeMap<ConditionSet, Rule>,
	/// Rule keys grouped by condition, most specific first.
	rule_index: Vec<Vec<ConditionSet>>,
	media: MediaContext,
	source: Option<Arc<StylesheetSource>>,
}
impl StylesheetProperties {
	fn overlay(&mut self, higher: &Self) {
		for (key, def) in &higher.fontdef_variants {
			self.fontdef_variants.insert(key.clone(), def.clone());
		}
		self.resolve_fontdefs();
		for family in &higher.font_families {
			match self.font_families.iter_mut().find(|o| o.id == family.id) {
				Some(existing) => *existing = family.clone(),
				None => self.font_families.push(family.clone()),
			}
		}
		self.page.overlay(&higher.page);
		self.svg.overlay(&higher.svg);
		self.mermaid.overlay(&higher.mermaid);
	}
	fn resolve_fontdefs(&mut self) {
		let mut resolved = BTreeMap::new();
		for ((id, ty), def) in &self.fontdef_variants {
			if ty.is_none() {
				resolved.insert(id.clone(), def.clone());
			}
		}
		if self.cjk_type != CjkType::None {
			let selected = match self.cjk_type {
				CjkType::Sc => FontDefType::Sc,
				CjkType::Tc => FontDefType::Tc,
				CjkType::Jp => FontDefType::Jp,
				CjkType::None => unreachable!(),
			};
			for ((id, ty), def) in &self.fontdef_variants {
				if *ty == Some(selected) {
					resolved.insert(id.clone(), def.clone());
				}
			}
		}
		self.fontdefs = resolved;
	}
}
impl Deref for Stylesheet {
	type Target = StylesheetProperties;
	fn deref(&self) -> &Self::Target {
		&self.properties
	}
}
impl DerefMut for Stylesheet {
	fn deref_mut(&mut self) -> &mut Self::Target {
		Arc::make_mut(&mut self.properties)
	}
}
impl Stylesheet {
	/// Parse declarations and resolve them for the native reader environment.
	pub fn parse(source: &str) -> Result<Self> {
		Ok(Arc::new(StylesheetSource::parse(source)?)
			.resolve(MediaContext::default()))
	}
	pub fn media(&self) -> MediaContext {
		self.media
	}
	/// Parsed declarations shared by every media variant of this stylesheet.
	pub fn source(&self) -> Arc<StylesheetSource> {
		self.source
			.clone()
			.unwrap_or_else(|| Arc::new(StylesheetSource::from_resolved(self)))
	}
	/// Resolve a new environment without copying the previous rule table.
	/// Runtime font and page overrides remain in effect.
	pub fn for_media(&self, media: MediaContext) -> Self {
		if self.media == media
			|| self.source.as_ref().is_none_or(|source| !source.has_media)
		{
			let mut sheet = self.clone();
			sheet.media = media;
			return sheet;
		}
		let mut sheet = self.source().resolve(media);
		sheet.properties = self.properties.clone();
		sheet
	}
	/// Returns whether the resolved rules changed.
	pub fn set_media(&mut self, media: MediaContext) -> bool {
		if self.media == media {
			return false;
		}
		self.media = media;
		let Some(source) = &self.source else {
			return false;
		};
		if !source.has_media {
			return false;
		}
		let rules = source.resolve_rules(media);
		if self.rules == rules {
			return false;
		}
		self.rules = rules;
		self.reindex();
		true
	}
	/// Rebuild the lookup index after the rule table changes.
	fn reindex(&mut self) {
		let mut index = vec![Vec::new(); Condition::COUNT];
		for key in self.rules.keys() {
			for condition in key.iter() {
				index[condition as usize].push(*key);
			}
		}
		for keys in &mut index {
			keys.sort_by(|a, b| b.len().cmp(&a.len()).then(b.cmp(a)));
		}
		self.rule_index = index;
	}
	/// The rule declared for exactly this condition, without fallbacks.
	pub fn rule(&self, condition: Condition) -> &Rule {
		static EMPTY: OnceLock<Rule> = OnceLock::new();
		self.rules
			.get(&ConditionSet::of(condition))
			.unwrap_or_else(|| EMPTY.get_or_init(Rule::default))
	}
	/// The rule stack that owns one element's box: the rules that name the
	/// element or a specialization of it, are satisfied by `chain`, and are
	/// listed oldest first. Container geometry and backgrounds do not inherit,
	/// so a rule for an ancestor block is not part of a child's box.
	pub fn element_rule(&self, chain: u128, condition: Condition) -> Rule {
		let mut out = Rule::default();
		self.for_each_element_key(chain, condition, |key| {
			out.overlay(&self.rules[key]);
		});
		out
	}
	/// Visit the rule keys that own an element's box, in application order.
	/// Allocation-free: this runs once per box on every rendered frame.
	fn for_each_element_key(
		&self,
		chain: u128,
		condition: Condition,
		mut visit: impl FnMut(&ConditionSet),
	) {
		let path = condition.element_path();
		let mut slots = [Condition::Body; MAX_CHAIN];
		let mut count = 0;
		let mut remaining = chain;
		while remaining != 0 {
			let id = (remaining & CHAIN_MASK) as usize;
			remaining >>= CHAIN_BITS;
			if let Some((c, _)) =
				id.checked_sub(1).and_then(|i| Condition::ALL.get(i))
				&& count < MAX_CHAIN
			{
				slots[count] = *c;
				count += 1;
			}
		}
		// `slots` is newest first, so walk it backwards to apply oldest first.
		let mut set = ConditionSet::EMPTY;
		for c in slots[..count].iter().rev() {
			set = set.with(*c);
			let Some(keys) = self.rule_index.get(*c as usize) else {
				continue;
			};
			// `rule_index[c]` is most specific first; a rule joins here only
			// when `c` is its most recent condition.
			for key in keys.iter().rev() {
				if key.contains(*c)
					&& key.is_subset_of(set)
					&& key.intersects(path)
				{
					visit(key);
				}
			}
		}
	}
	/// Resolve one color field for an element box, matching the same rules as
	/// its geometry.
	fn resolve_scoped(
		&self,
		chain: u128,
		condition: Condition,
		field: ColorField,
	) -> [f32; 4] {
		let mut color = None;
		self.for_each_element_key(chain, condition, |key| {
			if let Some(value) = self.rules[key].color(field) {
				color = Some(value);
			}
		});
		if condition == Condition::Preview
			&& field == ColorField::Background
			&& color.is_none()
		{
			return self.color(Condition::Body, field);
		}
		if condition == Condition::Preview
			&& field == ColorField::BorderColor
			&& color.is_none()
		{
			return self.color(Condition::Panel, field);
		}
		color.unwrap_or(Color(0)).rgba()
	}
	/// Resolve one color field for an ordered chain: the most recently applied
	/// rule that declares the field wins. `inline_only` keeps a text run's
	/// background from crossing into its containers' declarations.
	fn resolve(&self, chain: u128, field: ColorField) -> [f32; 4] {
		self.resolve_filtered(chain, field, false)
	}
	/// A text run's own background: compound rules may still match through the
	/// ancestry, but a bare container or body background does not paint it.
	fn resolve_inline_background(&self, chain: u128) -> [f32; 4] {
		self.resolve_filtered(chain, ColorField::Background, true)
	}
	fn resolve_filtered(
		&self,
		chain: u128,
		field: ColorField,
		inline_only: bool,
	) -> [f32; 4] {
		let set = chain_set(chain);
		let mut remaining = chain;
		while remaining != 0 {
			let id = (remaining & CHAIN_MASK) as usize;
			remaining >>= CHAIN_BITS;
			let Some(condition) =
				id.checked_sub(1).and_then(|i| Condition::ALL.get(i))
			else {
				continue;
			};
			let Some(keys) = self.rule_index.get(condition.0 as usize) else {
				continue;
			};
			for key in keys {
				if (!inline_only || key.has_inline())
					&& key.is_subset_of(set)
					&& let Some(color) = self.rules[key].color(field)
				{
					return color.rgba();
				}
			}
		}
		match field {
			ColorField::Color => self
				.rule(Condition::Body)
				.color
				.unwrap_or(Color(0x262b30ff))
				.rgba(),
			// Only the bare root gets the window's fallback background; a
			// cascaded run without a background stays transparent.
			ColorField::Background
				if !inline_only && set == ConditionSet::of(Condition::Body) =>
			{
				self.rule(Condition::Body)
					.background
					.unwrap_or(Color(0xfafaf8ff))
					.rgba()
			}
			_ => Color(0).rgba(),
		}
	}
	/// Thickness of the reader's vertical scrollbar.
	pub fn scrollbar_metrics(&self) -> ScrollbarMetrics {
		let rule = self.rule(Condition::Scrollbar);
		ScrollbarMetrics {
			thickness: rule
				.thickness
				.unwrap_or(ScrollbarMetrics::DOCUMENT.thickness),
		}
	}
	/// Thickness of a wide block's horizontal scrollbar.
	pub fn overflow_scrollbar_metrics(&self) -> ScrollbarMetrics {
		let rule = self.rule(Condition::Scrollbar);
		ScrollbarMetrics {
			thickness: rule
				.overflow_thickness
				.unwrap_or(ScrollbarMetrics::OVERFLOW.thickness),
		}
	}
	/// Space an overflowing block reserves below its content for its
	/// horizontal scrollbar.
	pub fn scrollbar_gutter(&self) -> f32 {
		let gutter = self
			.rule(Condition::Scrollbar)
			.gutter
			.unwrap_or(SCROLLBAR_GUTTER);
		if self.media.is_pdf() {
			gutter
		} else {
			self.overflow_scrollbar_metrics().overflow_band(gutter)
		}
	}
	/// Extra indent the theme adds to a list, in base-size units. Ordered lists
	/// use the `enum` condition, so a theme can inset the two kinds independently.
	pub fn list_indent(&self, ordered: bool) -> f32 {
		let condition = if ordered {
			Condition::Enum
		} else {
			Condition::List
		};
		self.rule(condition).indent.unwrap_or(0.0).max(0.0)
	}
	/// Where a marker sits inside the column reserved for it. Bullets go
	/// through `marker` and task checkboxes through `task_marker`, and an
	/// ordered number through `enum`.
	pub fn marker_align(&self, task: bool) -> TextAlign {
		let condition = if task {
			Condition::TaskMarker
		} else {
			Condition::Marker
		};
		self.rule(condition).align.unwrap_or(TextAlign::Left)
	}
	/// Where an ordered number sits in its column. `enum` owns the number's
	/// place, so it can differ from the bullets around it; without an `enum`
	/// alignment the number follows the shared `marker` one.
	pub fn enum_align(&self) -> TextAlign {
		self.rule(Condition::Enum)
			.align
			.or(self.rule(Condition::Marker).align)
			.unwrap_or(TextAlign::Left)
	}
	/// The bullet graphics, in nesting order and cycled by depth. Ordered
	/// numbers ignore them.
	pub fn marker_shapes(&self) -> &[MarkerShape] {
		static DEFAULT: [MarkerShape; 1] = [MarkerShape::Disc];
		match &self.rule(Condition::Marker).shape {
			Some(shapes) if !shapes.cycle().is_empty() => shapes.cycle(),
			_ => &DEFAULT,
		}
	}
	/// How an ordered list writes its numbers.
	pub fn enum_numbering(&self) -> &NumberingPattern {
		static DEFAULT: LazyLock<NumberingPattern> = LazyLock::new(|| {
			numbering::DEFAULT_NUMBERING
				.parse()
				.expect("the default numbering pattern is valid")
		});
		self.rule(Condition::Enum)
			.numbering
			.as_ref()
			.unwrap_or(&DEFAULT)
	}
	pub fn merge(&mut self, higher: &Self) {
		let mut source = (*self.source()).clone();
		source.properties = self.properties.clone();
		let mut higher_source = (*higher.source()).clone();
		higher_source.properties = higher.properties.clone();
		source.merge(&higher_source);
		let source = Arc::new(source);
		self.properties = source.properties.clone();
		if source.has_media {
			self.rules = source.resolve_rules(self.media);
		} else {
			for (conditions, rule) in &higher.rules {
				self.rules.entry(*conditions).or_default().overlay(rule);
			}
		}
		self.source = Some(source);
		self.reindex();
	}
	pub(super) fn resolve_fontdefs(&mut self) {
		Arc::make_mut(&mut self.properties).resolve_fontdefs();
	}
	/// Which CJK convention this stylesheet resolved its `[cjk]` font
	/// definitions with, and so which one judges its punctuation.
	pub fn cjk_type(&self) -> CjkType {
		self.cjk_type
	}
	/// Paper, margins and page furniture for the PDF export.
	pub fn page(&self) -> &PageStyle {
		&self.page
	}
	pub fn set_cjk_type(&mut self, cjk_type: CjkType) {
		self.cjk_type = cjk_type;
		self.resolve_fontdefs();
	}
	pub fn has_fontdef_variant(&self, id: &str) -> bool {
		self.fontdef_variants
			.keys()
			.any(|(candidate, _)| candidate == id)
	}
	/// The downloadable family this id names, when any layer declared one.
	pub fn font_family(&self, id: &str) -> Option<&FontFamily> {
		self.font_families.iter().find(|family| family.id == id)
	}
	pub fn apply_font_overrides(
		&mut self,
		overrides: &[(String, String)],
	) -> Result<()> {
		for (id, name) in overrides {
			let Some(def) = self.fontdefs.get_mut(id) else {
				// A variant-scoped definition resolves only while a CJK
				// variant is in force, so an override for one waits unread
				// rather than failing the whole set. An id no layer declares
				// stays an error: nothing would ever apply it.
				if self.has_fontdef_variant(id) {
					continue;
				}
				bail!("fontdef override: unknown id {id:?}");
			};
			if name.trim().is_empty() {
				bail!("fontdef override {id:?}: empty font name");
			}
			def.lookfor = vec![name.clone()];
		}
		Ok(())
	}
	/// Selectable reader themes. `builtin` is always implicit and never listed.
	pub const READER_THEMES: &[&str] = &[
		"light",
		"dark",
		"celadon",
		"blueprint",
		"rosewood",
		"8-bit",
		"qibaishi",
		"mondrian",
		"vangogh",
	];

	pub const PDF_THEMES: &[&str] =
		&["print", "monochrome", "qibaishi", "vangogh", "mondrian"];

	/// Focused overlays for both the reader and exports.
	pub const UTILITY_STYLES: &[&str] = &[
		"underlined-links",
		"hide-code-language",
		"caption-from-title",
		"right-align-list-numbers",
		"italic-emphasis",
		"booktabs",
		"right-align-equation-numbers",
	];

	/// Bundled IDs with shared themes listed once and tools after themes.
	pub fn bundled_ids() -> impl Iterator<Item = &'static str> {
		Self::READER_THEMES
			.iter()
			.copied()
			.chain(
				Self::PDF_THEMES
					.iter()
					.copied()
					.filter(|id| !Self::READER_THEMES.contains(id)),
			)
			.chain(Self::UTILITY_STYLES.iter().copied())
	}

	/// Shared declarations beneath every reader and export stylesheet.
	pub fn builtin() -> Arc<Self> {
		static BASE: OnceLock<Arc<Stylesheet>> = OnceLock::new();
		BASE.get_or_init(|| {
			Arc::new(
				StylesheetSource::builtin().resolve(MediaContext::default()),
			)
		})
		.clone()
	}
	/// Named rules resolved for the native reader environment.
	pub fn named_rules(id: &str) -> Option<Arc<Self>> {
		let entry = source::named(id)?;
		Some(
			entry
				.resolved
				.get_or_init(|| {
					Arc::new(entry.source.resolve(MediaContext::default()))
				})
				.clone(),
		)
	}

	pub fn bundled_rules(dark: bool) -> Arc<Self> {
		Self::named_rules(if dark { "dark" } else { "light" }).unwrap()
	}

	/// Paper defaults over the shared fallback, independent of reader themes.
	pub fn bundled_print() -> Arc<Self> {
		static PRINT: OnceLock<Arc<Stylesheet>> = OnceLock::new();
		PRINT
			.get_or_init(|| {
				let mut sheet = (*Self::builtin()).clone();
				let rules = Self::named_rules("print").unwrap();
				sheet.merge(&rules);
				sheet.meta = rules.meta.clone();
				sheet.targets = rules.targets.clone();
				let (width, height) = sheet.page.paper_mm().unwrap();
				sheet.set_media(
					MediaContext::native(StyleTarget::Pdf)
						.with_size(width, height),
				);
				Arc::new(sheet)
			})
			.clone()
	}

	pub fn bundled(dark: bool) -> Arc<Self> {
		static LIGHT: OnceLock<Arc<Stylesheet>> = OnceLock::new();
		static DARK: OnceLock<Arc<Stylesheet>> = OnceLock::new();
		let cache = if dark { &DARK } else { &LIGHT };
		cache
			.get_or_init(|| {
				let mut sheet = (*Self::builtin()).clone();
				let rules = Self::bundled_rules(dark);
				sheet.merge(&rules);
				sheet.meta = rules.meta.clone();
				sheet.targets = rules.targets.clone();
				// Tests select the same CJK fallback as the reader's defaults.
				#[cfg(test)]
				sheet.set_cjk_type(CjkType::Sc);
				Arc::new(sheet)
			})
			.clone()
	}
	pub fn paint(&self, paint: Paint) -> [f32; 4] {
		use ColorField as C;
		use Condition as K;
		let (condition, field) = match paint {
			Paint::Cascade(chain, field) => {
				return if field == C::Background {
					self.resolve_inline_background(chain)
				} else {
					self.resolve(chain, field)
				};
			}
			Paint::Scoped(chain, condition, field) => {
				return self.resolve_scoped(chain, condition, field);
			}
			Paint::Styled(condition, field) => {
				return self.resolve(condition.chain(), field);
			}
			Paint::Color(color) => return color.rgba(),
			Paint::Text => (K::Body, C::Color),
			Paint::Background => (K::Body, C::Background),
			Paint::Muted => (K::Ui, C::Muted),
			Paint::Accent => (K::Ui, C::Accent),
			Paint::Border => (K::Ui, C::BorderColor),
			Paint::Panel => (K::Button, C::Background),
			Paint::Glass => (K::Panel, C::Background),
			Paint::Scrim => (K::Ui, C::Scrim),
			Paint::Shadow => (K::Ui, C::Shadow),
			Paint::Error => (K::Ui, C::Error),
		};
		self.resolve(condition.chain(), field)
	}
	pub fn color(&self, condition: Condition, field: ColorField) -> [f32; 4] {
		self.resolve(condition.chain(), field)
	}
	/// The families this sheet's `[mermaid] font_family` names, in order. A
	/// name is a font definition id resolved through its `lookfor` list,
	/// exactly as a rule's `font` is, or a literal family name. A definition
	/// that is declared but not selected contributes nothing.
	pub fn mermaid_font_families(&self) -> Vec<&str> {
		let mut out = Vec::new();
		let Some(names) = &self.mermaid.font_family else {
			return out;
		};
		for name in names {
			match self.fontdefs.get(name) {
				Some(def) => out.extend(def.lookfor.iter().map(String::as_str)),
				None if self.has_fontdef_variant(name) => {}
				None => out.push(name.as_str()),
			}
		}
		out
	}
	/// The family candidates configured for SVG generic names, resolving
	/// `fontdef` ids just like `[mermaid].font_family`.
	pub fn svg_generic_font_families(&self) -> Vec<(String, Vec<String>)> {
		self.svg
			.generic_font_family
			.iter()
			.map(|(generic, names)| {
				let families = names
					.iter()
					.flat_map(|name| match self.fontdefs.get(name) {
						Some(def) => def.lookfor.clone(),
						None if self.has_fontdef_variant(name) => Vec::new(),
						None => vec![name.clone()],
					})
					.collect();
				(generic.clone(), families)
			})
			.collect()
	}
	/// The families this sheet draws Han text with: the body text's own CJK
	/// candidates, resolved through their definitions. A diagram falls back
	/// to these for a cluster the theme's own list cannot draw, so its Han
	/// text comes from the face the reader selected rather than from whatever
	/// the system would pick.
	pub fn cjk_families(&self) -> Vec<&str> {
		let selected = match self.cjk_type {
			CjkType::None => return Vec::new(),
			CjkType::Sc => FontDefType::Sc,
			CjkType::Tc => FontDefType::Tc,
			CjkType::Jp => FontDefType::Jp,
		};
		let Some(fonts) = &self.rule(Condition::Body).font else {
			return Vec::new();
		};
		let mut out: Vec<&str> = Vec::new();
		for font in fonts {
			// Only a candidate the sheet declares for this convention carries
			// Han text; a family named literally is the reader's own business.
			if !self
				.fontdef_variants
				.contains_key(&(font.family.clone(), Some(selected)))
			{
				continue;
			}
			let Some(def) = self.fontdefs.get(&font.family) else {
				continue;
			};
			for name in &def.lookfor {
				if !out.contains(&name.as_str()) {
					out.push(name);
				}
			}
		}
		out
	}
	/// Diagram paper follows the document unless explicitly overridden.
	pub fn diagram_background(&self) -> Option<Color> {
		self.mermaid.background.or_else(|| {
			self.rule(if self.media.is_pdf() {
				Condition::Page
			} else {
				Condition::Body
			})
			.background
		})
	}
	/// Identity of the diagram theme this sheet resolves to: the `[mermaid]`
	/// table together with its resolved paper, the font definitions its
	/// `font_family` names and the Han faces its diagrams fall back to. Two
	/// sheets with the same key draw every diagram identically, so a reader
	/// can tell a redraw from a repeat.
	pub fn diagram_key(&self) -> u64 {
		crate::document::fingerprint(&(
			format!("{:?}", self.mermaid),
			self.diagram_background(),
			self.mermaid_font_families(),
			self.svg_generic_font_families(),
			self.cjk_families(),
		))
	}
	/// Colors are resolved by the renderer; only geometry-affecting declarations invalidate layout.
	pub fn layout_key(&self) -> u64 {
		let overflow_hit_band = if self.media.is_pdf() {
			SCROLLBAR_GUTTER
		} else {
			self.overflow_scrollbar_metrics()
				.overflow_band(SCROLLBAR_GUTTER)
		};
		let mut s = format!(
			"{:?}:{:?}:{:?}:{}",
			self.cjk_type,
			self.scrollbar_gutter(),
			overflow_hit_band,
			self.media.is_pdf(),
		);
		if self.has_child_rules() {
			s.push_str("child-positions");
		}
		// Include the default text face even when no rule declares a font.
		let defaults = TextAppearance::default();
		let families = defaults
			.font
			.iter()
			.chain(
				self.rules
					.values()
					.flat_map(|rule| rule.font.iter().flatten()),
			)
			.map(|font| &font.family)
			.collect::<std::collections::BTreeSet<_>>();
		for family in families {
			if let Some(def) = self.fontdefs.get(family) {
				s.push_str(&format!("{def:?}"));
			} else if self.has_fontdef_variant(family) {
				s.push_str(&format!("unselected:{family:?}"));
			}
		}
		for (conditions, rule) in &self.rules {
			if !rule.layout_relevant() {
				continue;
			}
			s.push_str(&conditions.display());
			s.push_str(&format!(
				"{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}",
				rule.source,
				rule.align,
				rule.show,
				rule.font,
				rule.weight,
				rule.size,
				rule.decoration,
				rule.line_height,
				rule.space_before,
				rule.space_after,
				rule.indent,
				rule.padding,
				rule.border_width,
			));
			s.push_str(&format!(
				"{:?}{:?}{:?}{:?}",
				rule.radius, rule.gutter, rule.shape, rule.numbering
			));
			s.push_str(&format!(
				"{:?}{:?}{:?}{:?}",
				rule.wrap,
				rule.border_collapse,
				rule.marker_width,
				rule.tag_align
			));
			s.push_str(&format!(
				"{:?}{:?}{:?}{:?}{:?}",
				rule.top_edge,
				rule.bottom_edge,
				rule.background_top_edge,
				rule.background_bottom_edge,
				rule.baseline
			));
			s.push_str(&format!(
				"{:?}{:?}{:?}{:?}{:?}{:?}{:?}",
				rule.border_edges,
				rule.corner_radii,
				rule.heading_marker,
				rule.letter_spacing,
				rule.orphans,
				rule.widows,
				rule.keep_together
			));
			s.push_str(&format!(
				"{:?}{:?}{:?}",
				rule.justify, rule.tracking_min, rule.tracking_max
			));
		}
		crate::document::fingerprint(&s)
	}
	/// Overlay the appearance fields a rule declares.
	fn apply(&self, out: &mut TextAppearance, rule: &Rule) {
		if let Some(v) = &rule.font {
			out.font = v.clone();
		}
		if let Some(v) = rule.weight {
			out.weight = v;
		}
		if let Some(v) = rule.size {
			out.size = v;
		}
		if let Some(v) = rule.top_edge {
			out.top_edge = v;
		}
		if let Some(v) = rule.bottom_edge {
			out.bottom_edge = v;
		}
		if let Some(v) = rule.background_top_edge {
			out.background_top_edge = v;
		}
		if let Some(v) = rule.background_bottom_edge {
			out.background_bottom_edge = v;
		}
		if let Some(v) = rule.baseline {
			out.baseline = v;
		}
		if let Some(v) = rule.line_height {
			out.line_height = v;
		}
		if let Some(v) = rule.letter_spacing {
			out.letter_spacing = v;
		}
		if let Some(v) = &rule.decoration {
			out.decoration = v.clone();
		}
	}
	/// Enter one more condition, applying every rule that completes with it.
	fn enter(
		&self,
		parent: &TextAppearance,
		condition: Condition,
	) -> TextAppearance {
		let mut out = parent.clone();
		out.chain = chain_push(parent.chain, condition);
		let set = chain_set(out.chain);
		if let Some(keys) = self.rule_index.get(condition as usize) {
			// Least specific first, so the most specific declaration wins.
			for key in keys.iter().rev() {
				if key.is_subset_of(set) {
					self.apply(&mut out, &self.rules[key]);
				}
			}
		}
		if !matches!(out.paint, Paint::Color(_)) {
			out.paint = Paint::Cascade(out.chain, ColorField::Color);
		}
		out.background =
			Some(Paint::Cascade(out.chain, ColorField::Background));
		out
	}
	pub fn text(
		&self,
		parent: &TextAppearance,
		condition: Condition,
	) -> TextAppearance {
		self.enter(parent, condition)
	}
	/// The appearance a formula uses for characters its KaTeX face lacks, in
	/// the context `parent` describes. The caller supplies the formula's
	/// absolute size, so `[math]`'s multiplier is not kept here.
	pub fn math_fallback(&self, parent: &TextAppearance) -> TextAppearance {
		let mut math = self.text(parent, Condition::Math);
		math.size = 1.;
		math
	}
	pub(crate) fn tag_align(&self, chain: u128) -> TagAlign {
		let mut align = TagAlign::Compact;
		self.for_each_element_key(chain, Condition::Math, |key| {
			if let Some(value) = self.rules[key].tag_align {
				align = value;
			}
		});
		align
	}

	pub fn has_child_rules(&self) -> bool {
		[Condition::FirstChild, Condition::LastChild]
			.into_iter()
			.any(|c| !self.rule_index[c as usize].is_empty())
	}

	/// Enter the position of a direct child without retaining its parent's position.
	pub fn child(
		&self,
		parent: &TextAppearance,
		index: usize,
		count: usize,
	) -> TextAppearance {
		if !self.has_child_rules() {
			return parent.clone();
		}
		let mut out = parent.clone();
		let mut chain = parent.chain;
		out.chain = 0;
		let mut shift = 0;
		while chain != 0 {
			let id = (chain & CHAIN_MASK) as usize;
			let condition = Condition::ALL[id - 1].0;
			if !matches!(
				condition,
				Condition::FirstChild | Condition::LastChild
			) {
				out.chain |= (id as u128) << shift;
				shift += CHAIN_BITS;
			}
			chain >>= CHAIN_BITS;
		}
		if index == 0 {
			out = self.enter(&out, Condition::FirstChild);
		}
		if index + 1 == count {
			out = self.enter(&out, Condition::LastChild);
		}
		out
	}
	pub fn inline(
		&self,
		parent: &TextAppearance,
		s: &TextStyle,
	) -> TextAppearance {
		self.inline_run(parent, s, false, false, false)
	}

	/// Resolves an inline run with layout-only conditions.
	pub fn inline_run(
		&self,
		parent: &TextAppearance,
		s: &TextStyle,
		math_error: bool,
		footnote_ref: bool,
		linked: bool,
	) -> TextAppearance {
		self.inline_appearance(
			parent,
			s,
			math_error,
			footnote_ref,
			linked,
			None,
		)
	}

	/// Resolves an inline link together with its target kind.
	pub fn inline_run_link(
		&self,
		parent: &TextAppearance,
		s: &TextStyle,
		math_error: bool,
		footnote_ref: bool,
		link_kind: Option<LinkKind>,
	) -> TextAppearance {
		self.inline_appearance(
			parent,
			s,
			math_error,
			footnote_ref,
			link_kind.is_some(),
			link_kind,
		)
	}

	fn inline_appearance(
		&self,
		parent: &TextAppearance,
		s: &TextStyle,
		math_error: bool,
		footnote_ref: bool,
		linked: bool,
		link_kind: Option<LinkKind>,
	) -> TextAppearance {
		let mut out = parent.clone();
		out.size = 1.;
		out.background = None;
		if math_error {
			out = self.enter(&out, Condition::Math);
		}
		for condition in ordered_conditions(s, linked, link_kind) {
			out = self.enter(&out, condition);
		}
		if footnote_ref {
			out = self.enter(&out, Condition::FootnoteRef);
		}
		if math_error {
			out = self.enter(&out, Condition::Error);
		}
		if let Some(color) = s.color {
			out.paint = Paint::Color(color);
		}
		out
	}
}
#[derive(Clone, Debug, PartialEq)]
pub struct TextAppearance {
	pub letter_spacing: f32,
	pub font: Vec<Font>,
	pub weight: u16,
	pub size: f32,
	pub top_edge: TextEdge,
	pub bottom_edge: TextEdge,
	pub background_top_edge: TextEdge,
	pub background_bottom_edge: TextEdge,
	pub baseline: f32,
	pub line_height: f32,
	pub paint: Paint,
	pub background: Option<Paint>,
	pub decoration: Vec<Decoration>,
	/// Conditions entered so far, oldest first, packed seven bits each.
	pub chain: u128,
}
impl Default for TextAppearance {
	fn default() -> Self {
		Self {
			letter_spacing: 0.0,
			font: vec![Font {
				family: "serif".into(),
				variant: Variant::Normal,
				weight: None,
				min_weight: None,
				synthetic_italic: false,
				synthetic_bold: false,
			}],
			weight: 400,
			size: 1.,
			top_edge: TextEdge::Metric(TextMetric::CapHeight),
			bottom_edge: TextEdge::Metric(TextMetric::Baseline),
			background_top_edge: TextEdge::Metric(TextMetric::Ascender),
			background_bottom_edge: TextEdge::Metric(TextMetric::Descender),
			baseline: 0.,
			line_height: 1.65,
			paint: Paint::Styled(Condition::Body, ColorField::Color),
			background: None,
			decoration: vec![],
			chain: chain_of(&[Condition::Body]),
		}
	}
}
impl TextAppearance {
	/// Include inherited child rules after their selector leaves the chain.
	pub(crate) fn key(&self) -> u64 {
		let edge = |edge| match edge {
			TextEdge::Metric(metric) => (0, metric as u32),
			TextEdge::Em(value) => (1, value.to_bits()),
		};
		crate::document::fingerprint(&(
			(
				self.chain,
				&self.font,
				self.weight,
				self.paint,
				self.background,
			),
			[
				self.letter_spacing,
				self.size,
				self.baseline,
				self.line_height,
			]
			.map(f32::to_bits),
			[
				self.top_edge,
				self.bottom_edge,
				self.background_top_edge,
				self.background_bottom_edge,
			]
			.map(edge),
			self.decoration.iter().map(|d| *d as u8).collect::<Vec<_>>(),
		))
	}
}
#[cfg(test)]
mod tests;
