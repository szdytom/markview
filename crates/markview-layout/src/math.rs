use crate::{limits::Limits, shaping::TextShaper, style::TextAppearance};
use ratex_parser::{Mode, ParseNode, parse_node::ArrayTag};
use ratex_types::{DisplayList, MathStyle};
use std::{collections::HashMap, sync::Arc};

#[derive(Debug)]
pub struct MathBox {
	pub width: f32,
	pub ascent: f32,
	pub descent: f32,
	pub size: f32,
	pub display: DisplayList,
	/// The resolved `[math]` appearance for a missing KaTeX face.
	pub appearance: Arc<TextAppearance>,
}

/// Resolve a display character in a bundled KaTeX face. Both painters
/// delegate missing faces and missing glyphs to the document shaper.
pub fn katex_glyph(font: &str, code: u32, bytes: &[u8]) -> Option<u16> {
	let face = swash::FontRef::from_index(bytes, 0)?;
	let ch = ratex_font::katex_ttf_glyph_char(
		ratex_font::FontId::parse(font)?,
		code,
	);
	let id = face.charmap().map(ch);
	(id != 0).then_some(id)
}

/// A display reserves the full column only when it has detached tags.
#[derive(Clone)]
pub(crate) struct Formula {
	pub body: Arc<MathBox>,
	pub column: Option<Arc<TagColumn>>,
}

pub(crate) struct TagColumn {
	pub tags: Vec<(Arc<MathBox>, f32)>,
	pub minimum: f32,
	pub ascent: f32,
	pub descent: f32,
}

impl Formula {
	pub fn minimum_width(&self) -> f32 {
		self.column.as_ref().map_or(self.body.width, |c| c.minimum)
	}

	fn from_layout(
		layout: ratex_layout::DisplayLayout,
		size: f32,
		appearance: Arc<TextAppearance>,
	) -> Result<Self, String> {
		layout.validate()?;
		let convert = |part: &ratex_layout::LayoutBox| {
			let mut display = ratex_layout::to_display_list(part);
			display.items.shrink_to_fit();
			let width = display.width as f32 * size;
			let ascent = display.height as f32 * size;
			let descent = display.depth as f32 * size;
			check_dimensions(width, ascent, descent)?;
			Ok::<_, String>(Arc::new(MathBox {
				width,
				ascent,
				descent,
				size,
				display,
				appearance: appearance.clone(),
			}))
		};
		let body = convert(&layout.body)?;
		if layout.tags.is_empty() {
			return Ok(Self { body, column: None });
		}
		let mut tags = Vec::with_capacity(layout.tags.len());
		let (mut width, mut ascent, mut descent) =
			(0f32, body.ascent, body.descent);
		for tag in layout.tags {
			let math = convert(&tag.layout)?;
			let baseline = tag.baseline as f32 * size;
			width = width.max(math.width);
			ascent = ascent.max(math.ascent - baseline);
			descent = descent.max(math.descent + baseline);
			tags.push((math, baseline));
		}
		let minimum = body.width + layout.tag_gap as f32 * size + width;
		check_dimensions(minimum, ascent, descent)?;
		Ok(Self {
			body,
			column: Some(Arc::new(TagColumn {
				tags,
				minimum,
				ascent,
				descent,
			})),
		})
	}
}

fn check_dimensions(
	width: f32,
	ascent: f32,
	descent: f32,
) -> Result<(), String> {
	if [width, ascent, descent]
		.into_iter()
		.all(|x| (0.0..1e6).contains(&x))
	{
		Ok(())
	} else {
		Err("Formula has invalid dimensions".into())
	}
}

type CacheKey = (String, bool, u32, u64, usize);

/// RaTeX 0.1.16 represents both automatic numbers and user tags as
/// `Explicit`. Only generated numbers consist of locationless math glyphs.
/// A numeric `\tag{1}` has a text-mode digit and must keep its literal value.
fn automatic(nodes: &[ParseNode]) -> bool {
	let [left, digits @ .., right] = nodes else {
		return false;
	};
	left.symbol_text() == Some("(")
		&& right.symbol_text() == Some(")")
		&& !digits.is_empty()
		&& digits.iter().all(|node| matches!(node,
			ParseNode::MathOrd { text, loc: None, .. } if matches!(text.as_bytes(), [b'0'..=b'9'])
		))
}

/// Formatting groups preserve the enclosing equation context.
pub(crate) fn groups(node: &mut ParseNode) -> [&mut [ParseNode]; 3] {
	use std::slice::from_mut;
	fn optional(node: &mut Option<Box<ParseNode>>) -> &mut [ParseNode] {
		node.as_deref_mut().map(from_mut).unwrap_or_default()
	}
	use ParseNode::*;
	match node {
		OrdGroup { body, .. }
		| Styling { body, .. }
		| Sizing { body, .. }
		| Color { body, .. }
		| Text { body, .. }
		| LeftRight { body, .. }
		| MClass { body, .. }
		| Href { body, .. }
		| HBox { body, .. }
		| Pmb { body, .. }
		| Phantom { body, .. }
		| Op {
			body: Some(body), ..
		}
		| OperatorName { body, .. }
		| Html { body, .. } => [body, &mut [], &mut []],
		SupSub { base, sup, sub, .. } => {
			[optional(base), optional(sup), optional(sub)]
		}
		GenFrac { numer, denom, .. } => {
			[from_mut(numer), from_mut(denom), &mut []]
		}
		Sqrt { body, index, .. }
		| XArrow {
			body, below: index, ..
		} => [from_mut(body), optional(index), &mut []],
		Accent { base: body, .. }
		| AccentUnder { base: body, .. }
		| HorizBrace { base: body, .. }
		| Overline { body, .. }
		| Underline { body, .. }
		| VPhantom { body, .. }
		| Enclose { body, .. }
		| Font { body, .. }
		| RaiseBox { body, .. }
		| Smash { body, .. }
		| VCenter { body, .. }
		| Lap { body, .. } => [from_mut(body), &mut [], &mut []],
		_ => [&mut [], &mut [], &mut []],
	}
}

/// RaTeX extracts only trailing row directives from the last cell.
fn row_directive(
	nodes: &mut [ParseNode],
	directive: &mut Option<ArrayTag>,
) -> Result<(), &'static str> {
	for node in nodes {
		match node {
			ParseNode::NoNumber { .. } => {
				directive.get_or_insert(ArrayTag::Auto(false));
			}
			ParseNode::Tag { tag, body, .. } if body.is_empty() => {
				if matches!(directive, Some(ArrayTag::Explicit(_))) {
					return Err(r"Multiple \tag in a row");
				}
				*directive = Some(ArrayTag::Explicit(std::mem::take(tag)));
				*node = ParseNode::NoNumber {
					mode: Mode::Math,
					loc: None,
				};
			}
			_ => {
				for body in groups(node) {
					row_directive(body, directive)?;
				}
			}
		}
	}
	Ok(())
}

/// Visit the same rows for document analysis and for drawing. Explicit tags
/// and suppressed rows occupy a row but do not advance the document counter.
pub(crate) fn equation_rows(
	ast: &mut [ParseNode],
	array_size: &mut impl FnMut(usize),
	visit: &mut impl FnMut(&mut Vec<ParseNode>),
) -> Result<(), &'static str> {
	for node in ast {
		match node {
			ParseNode::Array { body, tags, .. } => {
				let rows = body.len();
				array_size(rows);
				for (i, cells) in body.iter_mut().enumerate() {
					let current = tags.as_mut().map(|tags| &mut tags[i]);
					let mut directive = None;
					row_directive(cells, &mut directive)?;
					if matches!(&current, Some(ArrayTag::Explicit(nodes)) if !automatic(nodes))
					{
						if matches!(directive, Some(ArrayTag::Explicit(_))) {
							return Err(r"Multiple \tag in a row");
						}
						continue;
					}
					if let Some(directive) = directive {
						// Starred environments may have no tag vector yet.
						tags.get_or_insert_with(|| {
							vec![ArrayTag::Auto(false); rows]
						})[i] = directive;
					} else if let Some(ArrayTag::Explicit(nodes)) = current {
						visit(nodes);
					}
				}
			}
			_ => {
				for body in groups(node) {
					equation_rows(body, array_size, visit)?
				}
			}
		}
	}
	Ok(())
}

/// Group nonterminal directives so RaTeX leaves them in the cell for
/// `row_directive`, just as it does for earlier cells.
pub(crate) fn parse(source: &str) -> ratex_parser::ParseResult<Vec<ParseNode>> {
	ratex_parser::parse(source).or_else(|error| {
		if !error.message.contains("must appear at the end of the row")
			&& !error.message.contains(r"both \tag and \nonumber")
		{
			return Err(error);
		}
		let grouped = markview_document::equations::group_directives(source);
		ratex_parser::parse(&grouped)
	})
}

fn numbered(latex: &str, mut counter: usize) -> Result<Vec<ParseNode>, String> {
	let mut ast = parse(latex).map_err(|error| error.to_string())?;
	equation_rows(&mut ast, &mut |_| {}, &mut |nodes| {
		counter += 1;
		nodes.clear();
		nodes.extend(format!("({counter})").chars().map(|c| {
			ParseNode::MathOrd {
				mode: Mode::Math,
				text: c.to_string(),
				loc: None,
			}
		}));
	})?;
	Ok(ast)
}

#[derive(Default)]
pub struct MathEngine {
	appearances: Vec<(u64, Arc<TextAppearance>)>,
	style_key: Option<u64>,
	cache: HashMap<CacheKey, Result<Formula, String>>,
	limits: Limits,
	/// Formula bytes laid out since `set_limits`, which resets per pass.
	used: usize,
}

impl MathEngine {
	/// Applies the pass budgets. A new pass starts with a fresh allowance, so
	/// a resize can still lay out formulas the previous pass refused.
	pub fn set_limits(&mut self, limits: Limits) {
		self.limits = limits;
		self.used = 0;
	}

	fn shared_appearance(
		&mut self,
		appearance: &TextAppearance,
	) -> Arc<TextAppearance> {
		let key = appearance.key();
		if let Some((_, shared)) = self
			.appearances
			.iter()
			.find(|(id, shared)| *id == key && shared.as_ref() == appearance)
		{
			return shared.clone();
		}
		if self.appearances.len() >= 256 {
			self.appearances.clear();
		}
		let shared = Arc::new(appearance.clone());
		self.appearances.push((key, shared.clone()));
		shared
	}

	pub fn layout(
		&mut self,
		latex: &str,
		display: bool,
		size: f32,
		appearance: &TextAppearance,
	) -> Result<Arc<MathBox>, String> {
		let mut shaper = None;
		self.layout_numbered(latex, display, size, appearance, 0, |ch| {
			shaper
				.get_or_insert_with(TextShaper::new)
				.math_metrics(ch, size, appearance)
		})
		.map(|formula| formula.body)
	}

	/// Font sources and stylesheet definitions affect fallback measurements.
	pub(crate) fn set_style_key(&mut self, key: u64) {
		if self.style_key != Some(key) {
			self.cache.clear();
			self.style_key = Some(key);
		}
	}

	pub(crate) fn layout_numbered(
		&mut self,
		latex: &str,
		display: bool,
		size: f32,
		appearance: &TextAppearance,
		start: usize,
		measure: impl FnMut(char) -> Option<ratex_layout::FallbackGlyphMetrics>,
	) -> Result<Formula, String> {
		let key = (
			latex.to_string(),
			display,
			size.to_bits(),
			appearance.key(),
			start,
		);
		if let Some(value) = self.cache.get(&key) {
			return value.clone();
		}
		// Bound caches and hostile/accidentally enormous AI-generated formulas.
		if self.cache.len() >= 256 {
			self.cache.clear();
			self.appearances.clear();
		}
		let over_budget =
			self.used.saturating_add(latex.len()) > self.limits.math_bytes;
		let over_limit =
			over_budget || latex.len() > self.limits.math_formula_bytes;
		let result = if latex.len() > self.limits.math_formula_bytes {
			Err("Formula exceeds the size budget".into())
		} else if over_budget {
			Err("Document formula budget exceeded".into())
		} else {
			let shared_appearance = self.shared_appearance(appearance);
			std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
				let ast = numbered(latex, start)?;
				let opts = ratex_layout::LayoutOptions {
					style: if display {
						MathStyle::Display
					} else {
						MathStyle::Text
					},
					..Default::default()
				};
				// TODO(RaTeX): `\char"2211` borrows Size2 metrics before
				// consulting the host even though Main lacks the glyph.
				let layout = if display {
					ratex_layout::layout_display_with_fallback_provider(
						&ast, &opts, measure,
					)
				} else {
					ratex_layout::DisplayLayout {
						body: ratex_layout::layout_with_fallback_provider(
							&ast, &opts, measure,
						),
						tags: Vec::new(),
						tag_gap: 0.,
					}
				};
				Formula::from_layout(layout, size, shared_appearance)
			}))
			.unwrap_or_else(|_| Err("Formula could not be laid out".into()))
		};
		match &result {
			Ok(_) => {
				self.used = self.used.saturating_add(latex.len());
				self.cache.insert(key, result.clone());
			}
			// A pass budget must not stick in the cache: the next pass gets a
			// fresh allowance.
			Err(_) if over_limit => {}
			Err(_) => {
				self.cache.insert(key, result.clone());
			}
		}
		result
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn katex_missing_glyphs_fall_back_without_losing_math_alphabet_mappings() {
		let main =
			ratex_katex_fonts::ttf_bytes("KaTeX_Main-Regular.ttf").unwrap();
		assert_eq!(katex_glyph("Main-Regular", '①' as u32, &main), None);
		let bold = ratex_katex_fonts::ttf_bytes("KaTeX_Main-Bold.ttf").unwrap();
		let glyph = katex_glyph("Main-Bold", 'A' as u32, &bold).unwrap();
		assert_eq!(katex_glyph("Main-Bold", '𝐀' as u32, &bold), Some(glyph));
	}

	#[test]
	fn bitmap_only_emoji_keep_ratex_vertical_estimates() {
		let mut engine = MathEngine::default();
		let formula = engine
			.layout("😀", true, 18., &TextAppearance::default())
			.unwrap();
		let ast = ratex_parser::parse("😀").unwrap();
		let expected = ratex_layout::layout(
			&ast,
			&ratex_layout::LayoutOptions::default()
				.with_style(MathStyle::Display),
		);
		assert!(formula.ascent > 0.);
		assert_eq!(formula.display.height, expected.height);
	}

	#[test]
	fn equation_tags_accept_text_with_embedded_math() {
		let mut engine = MathEngine::default();
		let appearance = TextAppearance::default();
		let plain = engine
			.layout_numbered("x", true, 18.0, &appearance, 0, |_| None)
			.unwrap();
		let tagged = engine
			.layout_numbered(
				r"x\tag{Result $x^2$}",
				true,
				18.0,
				&appearance,
				0,
				|_| None,
			)
			.unwrap();
		let column = tagged.column.unwrap();
		assert_eq!(column.tags.len(), 1);
		assert_eq!(tagged.body.width, plain.body.width);
		assert!(column.minimum > tagged.body.width);
		assert!(
			engine
				.layout_numbered(
					r"x\tag{x^2}",
					true,
					18.0,
					&appearance,
					0,
					|_| None,
				)
				.is_err()
		);
	}

	#[test]
	fn baseline_and_errors() {
		let mut e = MathEngine::default();
		let m = e
			.layout(
				r"\frac{x_1}{\sqrt{y}}",
				false,
				18.0,
				&TextAppearance::default(),
			)
			.unwrap();
		assert!(m.width > 0.0 && m.ascent > 0.0 && m.descent > 0.0);
		assert!(!m.display.items.is_empty());
		assert!(
			e.layout(r"\frac{", false, 18.0, &TextAppearance::default())
				.is_err()
		);
		assert!(Arc::ptr_eq(
			&m,
			&e.layout(
				r"\frac{x_1}{\sqrt{y}}",
				false,
				18.0,
				&TextAppearance::default()
			)
			.unwrap()
		));
	}
	#[test]
	fn large_formulas_fit_the_default_budget() {
		let mut e = MathEngine::default();
		let latex =
			format!(r"\frac{{x_1}}{{\sqrt{{y}}}}{}", " + z".repeat(2_500));
		assert!(latex.len() > 10_000);
		assert!(
			e.layout(&latex, false, 18.0, &TextAppearance::default())
				.is_ok()
		);
	}
	#[test]
	fn formula_budgets_reject_without_sticking_in_the_cache() {
		let mut e = MathEngine::default();
		e.set_limits(Limits {
			math_formula_bytes: 2,
			..Default::default()
		});
		assert!(
			e.layout("xxxx", false, 18.0, &TextAppearance::default())
				.is_err()
		);
		e.set_limits(Limits {
			math_bytes: 0,
			..Default::default()
		});
		assert!(
			e.layout("x", false, 18.0, &TextAppearance::default())
				.is_err()
		);
		assert!(e.appearances.is_empty());
		// A new pass gets a fresh allowance, so a resize can still succeed.
		e.set_limits(Limits::default());
		assert!(
			e.layout("x", false, 18.0, &TextAppearance::default())
				.is_ok()
		);
		assert!(
			e.layout("xxxx", false, 18.0, &TextAppearance::default())
				.is_ok()
		);
	}
	/// An oversized `\\char` literal must return an error.
	#[test]
	fn overlong_char_literal_is_an_error_not_a_crash() {
		let mut e = MathEngine::default();
		assert!(
			e.layout(
				r"\char9999999999999999999",
				false,
				18.0,
				&TextAppearance::default()
			)
			.is_err()
		);
		assert!(
			e.layout(
				r#"\char"FFFFFFFFFFFFFFFF"#,
				false,
				18.0,
				&TextAppearance::default()
			)
			.is_err()
		);
	}
	#[test]
	fn formulas_share_equal_appearance_and_seal_commands() {
		let mut engine = MathEngine::default();
		let appearance = TextAppearance::default();
		let x = engine.layout("x", false, 16., &appearance).unwrap();
		let y = engine.layout("y", false, 16., &appearance).unwrap();
		assert!(Arc::ptr_eq(&x.appearance, &y.appearance));
		assert_eq!(x.display.items.len(), x.display.items.capacity());
		let changed = TextAppearance {
			weight: 700,
			..appearance
		};
		let z = engine.layout("z", false, 16., &changed).unwrap();
		assert!(!Arc::ptr_eq(&x.appearance, &z.appearance));
		assert_eq!(x.appearance.weight, 400);
	}
	#[test]
	fn appearance_pool_is_bounded_and_old_formulas_remain_valid() {
		let mut engine = MathEngine::default();
		let first = engine
			.layout("x", false, 16., &TextAppearance::default())
			.unwrap();
		let weak = Arc::downgrade(&first.appearance);
		for weight in 1..=600 {
			let appearance = TextAppearance {
				weight,
				..Default::default()
			};
			engine.shared_appearance(&appearance);
			assert!(engine.appearances.len() <= 256);
		}
		assert_eq!(first.appearance.weight, 400);
		drop(engine);
		assert!(weak.upgrade().is_some());
		drop(first);
		assert!(weak.upgrade().is_none());
	}

	#[test]
	fn sharing_keeps_distinct_float_bits_and_compares_hash_matches() {
		let mut engine = MathEngine::default();
		let appearance = TextAppearance::default();
		let first = engine.shared_appearance(&appearance);
		let changed = TextAppearance {
			letter_spacing: -0.,
			..appearance.clone()
		};
		let other = engine.shared_appearance(&changed);
		assert_eq!(other.letter_spacing.to_bits(), (-0_f32).to_bits());
		assert!(!Arc::ptr_eq(&first, &other));
		let changed = TextAppearance {
			weight: 700,
			..appearance
		};
		engine.appearances = vec![(changed.key(), first.clone())];
		assert_eq!(engine.shared_appearance(&changed).weight, 700);
		assert_eq!(first.weight, 400);
	}
}
