//! Mermaid diagrams, rendered to SVG on the image workers.

use super::fonts::DiagramFonts;
use anyhow::{Result, anyhow, bail};
use markview_layout::style::{Color, Stylesheet};
use merman::{
	MermaidEngine, OperationControl, ParseOptions, RenderRequest, Renderer,
	SourcePresentationConfig, SvgEnvironment, SvgRequest,
	svg::{RenderResourcePolicy, ResourceLimitId, SvgPipeline},
};
use serde_json::{Value, json};
use std::{
	collections::{HashMap, VecDeque},
	hash::Hash,
	sync::{Arc, Mutex, OnceLock},
};

/// Count cap for the SVGs shared by documents and themes.
const CACHE_CAPACITY: usize = 32;

/// Maximum semantic model items (nodes, edges and subgraphs in a flowchart).
pub(super) const MAX_GRAPH_ELEMENTS: usize = 512;

/// Source and label limits checked before parsing.
pub(super) const MAX_SOURCE_BYTES: usize = 8 * 1024;
pub(super) const MAX_LABEL_NESTING: usize = 64;

/// A stylesheet's resolved Mermaid configuration and canvas color.
#[derive(Clone)]
pub(super) struct DiagramTheme {
	config: Value,
	background: Color,
	font_family: String,
	generic_font_families: Vec<(String, Vec<String>)>,
	fonts: Option<Arc<DiagramFonts>>,
	fingerprint: u64,
}

impl DiagramTheme {
	pub(super) fn fingerprint(&self) -> u64 {
		self.fingerprint
	}

	/// The font list used to lay out and rasterize a diagram.
	pub(super) fn font_family(&self) -> &str {
		&self.font_family
	}

	pub(super) fn generic_font_families(&self) -> &[(String, Vec<String>)] {
		&self.generic_font_families
	}

	pub(super) fn with_fonts(&self, fonts: Arc<DiagramFonts>) -> Self {
		Self {
			fonts: Some(fonts),
			..self.clone()
		}
	}
}

/// Converts the MVSS preset and overrides to Mermaid site configuration.
pub(super) fn resolve(sheet: &Stylesheet) -> DiagramTheme {
	let style = &sheet.mermaid;
	let preset = style.preset().trim().to_ascii_lowercase();
	let background = style.background.unwrap_or(Color(if preset == "dark" {
		0x333333ff
	} else {
		0xffffffff
	}));
	let (preset, mut vars) = match preset.as_str() {
		"modern" => ("base", modern_palette()),
		"mermaid" => ("default", serde_json::Map::new()),
		name => (name, serde_json::Map::new()),
	};
	let font_family = font_families(sheet);
	vars.insert("fontFamily".into(), json!(font_family));
	vars.insert("background".into(), json!(hex(background)));

	macro_rules! set_colors {
		($($field:ident => [$($key:literal),+]),* $(,)?) => {
			$(if let Some(color) = style.$field {
				$(vars.insert($key.into(), json!(hex(color)));)+
			})*
		};
	}
	set_colors!(
		primary_color => ["primaryColor", "mainBkg", "nodeBkg"],
		primary_text_color => ["primaryTextColor", "nodeTextColor"],
		primary_border_color => ["primaryBorderColor", "nodeBorder"],
		line_color => ["lineColor", "defaultLinkColor"],
		secondary_color => ["secondaryColor"],
		tertiary_color => ["tertiaryColor"],
		edge_label_background => ["edgeLabelBackground"],
		cluster_background => ["clusterBkg"],
		cluster_border => ["clusterBorder"],
		sequence_actor_fill => ["actorBkg"],
		sequence_actor_border => ["actorBorder"],
		sequence_actor_line => ["actorLineColor"],
		sequence_note_fill => ["noteBkgColor"],
		sequence_note_border => ["noteBorderColor"],
		sequence_activation_fill => ["activationBkgColor"],
		sequence_activation_border => ["activationBorderColor"],
		text_color => ["textColor"],
		git_commit_label_color => ["commitLabelColor"],
		git_commit_label_background => ["commitLabelBackground"],
		git_tag_label_color => ["tagLabelColor"],
		git_tag_label_background => ["tagLabelBackground"],
		git_tag_label_border => ["tagLabelBorder"],
		pie_title_text_color => ["pieTitleTextColor"],
		pie_section_text_color => ["pieSectionTextColor"],
		pie_legend_text_color => ["pieLegendTextColor"],
		pie_stroke_color => ["pieStrokeColor"],
		pie_outer_stroke_color => ["pieOuterStrokeColor"],
	);
	macro_rules! set_palette {
		($($field:ident => $prefix:literal, $start:literal);* $(;)?) => {
			$(if let Some(colors) = style.$field {
				for (index, color) in ($start..).zip(colors) {
					vars.insert(format!("{}{index}", $prefix), json!(hex(color)));
				}
			})*
		};
	}
	set_palette!(
		git_colors => "git", 0;
		git_inv_colors => "gitInv", 0;
		git_branch_label_colors => "gitBranchLabel", 0;
		pie_colors => "pie", 1;
	);
	for (key, size) in [
		("fontSize", style.font_size),
		("pieTitleTextSize", style.pie_title_text_size),
		("pieSectionTextSize", style.pie_section_text_size),
		("pieLegendTextSize", style.pie_legend_text_size),
		("pieStrokeWidth", style.pie_stroke_width),
		("pieOuterStrokeWidth", style.pie_outer_stroke_width),
	] {
		if let Some(size) = size {
			vars.insert(key.into(), json!(format!("{size}px")));
		}
	}
	if let Some(opacity) = style.pie_opacity {
		vars.insert("pieOpacity".into(), json!(opacity));
	}

	// Class and ER use the top-level `fontFamily` for layout probes.
	let config = json!({
		"theme": preset,
		// Neo's actor shadows become bitmaps in `krilla-svg`.
		"look": "classic",
		"fontFamily": font_family,
		"themeVariables": vars,
	});
	let generic_font_families = sheet.svg_generic_font_families();
	DiagramTheme {
		fingerprint: crate::document::fingerprint(&(
			&config,
			background,
			&generic_font_families,
		)),
		config,
		background,
		font_family,
		generic_font_families,
		fonts: None,
	}
}

fn modern_palette() -> serde_json::Map<String, Value> {
	[
		("fontSize", "14px"),
		("primaryColor", "#f8fafc"),
		("primaryTextColor", "#0f172a"),
		("primaryBorderColor", "#94a3b8"),
		("secondaryColor", "#e2e8f0"),
		("tertiaryColor", "#ffffff"),
		("textColor", "#0f172a"),
		("lineColor", "#64748b"),
		("edgeLabelBackground", "#ffffff"),
		("clusterBkg", "#f1f5f9"),
		("clusterBorder", "#cbd5e1"),
		("actorBkg", "#f8fafc"),
		("actorBorder", "#94a3b8"),
		("actorLineColor", "#64748b"),
		("noteBkgColor", "#fff7ed"),
		("noteBorderColor", "#fdba74"),
		("activationBkgColor", "#e2e8f0"),
		("activationBorderColor", "#94a3b8"),
	]
	.into_iter()
	.map(|(key, value)| (key.into(), json!(value)))
	.collect()
}

/// The candidates loaded for the diagram's layout and SVG text.
pub(super) fn candidate_families(sheet: &Stylesheet) -> Vec<String> {
	let configured = sheet.mermaid_font_families();
	if !configured.is_empty() {
		return configured.into_iter().map(str::to_owned).collect();
	}
	let defaults =
		if sheet.mermaid.preset().trim().eq_ignore_ascii_case("modern") {
			"Inter, ui-sans-serif, system-ui, -apple-system, Segoe UI"
		} else {
			"trebuchet ms, verdana, arial"
		};
	defaults
		.split(", ")
		.chain([
			"DejaVu Sans",
			"Liberation Sans",
			"sans-serif",
			"Noto Color Emoji",
			"Apple Color Emoji",
			"Segoe UI Emoji",
		])
		.map(str::to_owned)
		.collect()
}

fn font_families(sheet: &Stylesheet) -> String {
	candidate_families(sheet)
		.into_iter()
		.map(|family| quote(&family))
		.collect::<Vec<_>>()
		.join(", ")
}

/// CSS spelling of a family name in the list shared by Merman and SVG.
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
	fn insert(&mut self, key: K, value: V) {
		if self.entries.insert(key.clone(), value).is_none() {
			self.order.push_back(key);
		}
		if self.order.len() > CACHE_CAPACITY
			&& let Some(oldest) = self.order.pop_front()
		{
			self.entries.remove(&oldest);
		}
	}
}

/// Rendered SVGs by theme, font set and source.
type SvgCache = Bounded<(u64, Option<u64>, String), Arc<str>>;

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

	let resources = RenderResourcePolicy::interactive()
		.with_limit(ResourceLimitId::MaxModelItems, MAX_GRAPH_ELEMENTS)
		.expect("a positive model item limit");
	let mut environment =
		SvgEnvironment::deterministic().with_resource_policy(resources);
	if let Some(fonts) = &theme.fonts {
		environment = environment.with_text_measurement_policy(
			fonts.text_measurement_policy(&theme.font_family),
		);
	}
	let [r, g, b, a] = theme.background.0.to_be_bytes();
	let request = SvgRequest::default()
		.with_environment(environment)
		.with_pipeline(SvgPipeline::resvg_safe())
		.with_background(merman::theme::Color::rgba(r, g, b, a));
	Renderer::new()
		.with_presentation_engine(MermaidEngine::new().with_site_config(
			SourcePresentationConfig::from_value(theme.config.clone()),
		))
		.with_parse_options(ParseOptions::strict())
		.render_svg_data(RenderRequest::svg(
			code,
			OperationControl::new(),
			request,
		))
		.map_err(|e| anyhow!("Mermaid: {e}"))?
		.ok_or_else(|| anyhow!("Mermaid: no diagram detected"))
}

/// The SVG for a diagram source under one theme, rendering it on first use.
/// The render runs outside the lock, so independent diagrams do not serialize
/// on the cache.
pub(super) fn svg(code: &str, theme: &DiagramTheme) -> Result<Arc<str>> {
	let key = (
		theme.fingerprint(),
		theme.fonts.as_ref().map(|fonts| fonts.key()),
		code.to_owned(),
	);
	if let Some(svg) =
		markview_layout::sync::cache(svg_cache(), "Mermaid SVG cache")
			.entries
			.get(&key)
	{
		return Ok(svg.clone());
	}
	let svg: Arc<str> = render_bounded(code, theme)?.into();
	let mut cache =
		markview_layout::sync::cache(svg_cache(), "Mermaid SVG cache");
	if let Some(existing) = cache.entries.get(&key) {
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
				"format_version=3\nversion=1\n[mermaid]\n{table}"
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

	#[test]
	fn renders_each_source_once() {
		let code = "graph TD\n X[one]-->Y[two]\n";
		let theme = default_theme();
		let first = svg(code, &theme).unwrap();
		assert!(first.contains("<svg"));
		assert!(Arc::ptr_eq(&first, &svg(code, &theme).unwrap()));
	}

	#[test]
	fn svg_cache_keeps_each_theme() {
		let code = "graph TD\n Reuse[keep]-->Parsed[once]\n";
		let light = svg(code, &default_theme()).unwrap();
		let dark_svg = svg(code, &dark()).unwrap();
		// The two themes really do draw differently, and both stay cached.
		assert_ne!(light, dark_svg);
		assert!(Arc::ptr_eq(&dark_svg, &svg(code, &dark()).unwrap()));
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
			"format_version=3\nversion=1\n\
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
			"format_version=3\nversion=1\n\
			 [[fontdef]]\nid='serif[cjk]'\ntype='TC'\nlookfor=['Songti TC']\n\
			 [mermaid]\nfont_family=['serif[cjk]', 'monospace']",
		)
		.unwrap();
		assert_eq!(resolve(&sheet).font_family, "monospace");
	}

	#[test]
	fn host_font_widths_change_the_cjk_label_layout() {
		let theme = theme("font_family=['Noto Sans Mono CJK SC']");
		let fonts = DiagramFonts::get(
			&crate::test_support::fonts(),
			&["Noto Sans CJK SC".into()],
		);
		let code =
			"flowchart LR\nA[\"iiiiiiiiiiiiiiiiiiii 中文\"] --> B[\"字体\"]\n";
		let measure_width = |theme| {
			let markup = svg(code, theme).unwrap();
			resvg::usvg::Tree::from_str(&markup, &Default::default())
				.unwrap()
				.size()
				.width()
		};
		let estimated = measure_width(&theme);
		let measured = measure_width(&theme.with_fonts(fonts));
		assert!(measured > estimated, "{measured} <= {estimated}");
	}

	#[test]
	fn malformed_source_is_an_error() {
		assert!(svg("flowchart LR\n--> B\n", &default_theme()).is_err());
	}

	#[test]
	fn model_budget_accepts_the_limit_and_rejects_one_more() {
		// The chain uses 511 items. Each isolated node adds one item.
		let mut code = String::from("flowchart TD\n");
		for i in 0..MAX_GRAPH_ELEMENTS / 2 - 1 {
			code.push_str(&format!("N{i}-->N{}\n", i + 1));
		}
		let theme = default_theme();
		code.push_str("First\n");
		assert!(svg(&code, &theme).is_ok());
		code.push_str("Second\n");
		let error = svg(&code, &theme).unwrap_err().to_string();
		assert!(error.contains("max_model_items"), "{error}");
	}
}
