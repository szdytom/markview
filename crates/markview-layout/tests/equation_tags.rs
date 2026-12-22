use markview_layout::{
	fonts::FontConfig,
	layout::{Draw, LayoutEngine, LayoutOptions, LayoutSnapshot},
	math::MathBox,
	style::Stylesheet,
};
use std::{path::Path, sync::Arc};

fn options(rules: &str, width: f32) -> LayoutOptions {
	let mut sheet = (*Stylesheet::bundled(false)).clone();
	sheet.merge(
		&Stylesheet::parse(&format!("format_version=4\nversion=1\n{rules}"))
			.unwrap(),
	);
	LayoutOptions {
		width,
		stylesheet: Arc::new(sheet),
		fonts: FontConfig {
			ignore_system_fonts: true,
			directories: vec![
				Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts"),
			],
			..Default::default()
		},
		..Default::default()
	}
}

const RIGHT: &str = "[[rule]]\nwhen=['math']\ntag_align='right'";

struct Part {
	x: f32,
	y: f32,
	math: Arc<MathBox>,
}

impl Part {
	fn right(&self) -> f32 {
		self.x + self.math.width
	}
	fn glyphs(&self) -> impl Iterator<Item = (char, f32)> + '_ {
		self.math
			.display
			.items
			.iter()
			.filter_map(|item| match item {
				ratex_types::DisplayItem::GlyphPath {
					char_code, y, ..
				} => Some((
					char::from_u32(*char_code)?,
					self.y + *y as f32 * self.math.size,
				)),
				_ => None,
			})
	}
	fn text(&self) -> String {
		self.glyphs().map(|(c, _)| c).collect()
	}
	fn baseline(&self, c: char) -> f32 {
		self.glyphs().find(|(ch, _)| *ch == c).unwrap().1
	}
}

fn parts(snapshot: &LayoutSnapshot) -> Vec<Part> {
	assert_eq!(snapshot.math_errors, 0);
	snapshot
		.flattened()
		.blocks
		.iter()
		.flat_map(|b| b.layout.draws.iter())
		.filter_map(|draw| match draw {
			Draw::Math { math, x, y, .. } => Some(Part { math, x, y }),
			_ => None,
		})
		.collect()
}

fn near(a: f32, b: f32) {
	assert!((a - b).abs() < 0.001, "{a} vs {b}");
}

#[test]
fn resizing_reuses_intrinsic_boxes_and_switching_styles_restores_compact() {
	let mut engine = LayoutEngine::new();
	let doc = markview_commonmark::parse(r"$$x\tag{A}$$");
	for rules in ["", "[[rule]]\nwhen=['math']\ntag_align='compact'"] {
		let compact = parts(&engine.layout(&doc, &options(rules, 600.)));
		assert_eq!(compact.len(), 1);
		assert_eq!(compact[0].text(), "x(A)");
		let mut previous: Option<Vec<Part>> = None;
		for width in [600., 820., 320., 600.] {
			let current = parts(&engine.layout(&doc, &options(RIGHT, width)));
			let [body, tag] = current.as_slice() else {
				panic!()
			};
			assert_eq!(body.text(), "x");
			assert_eq!(tag.text(), "(A)");
			near(body.x + body.math.width * 0.5, width * 0.5);
			near(tag.right(), width);
			near(body.baseline('x'), tag.baseline('A'));
			if let Some(prev) = previous {
				for (a, b) in current.iter().zip(prev) {
					assert!(Arc::ptr_eq(&a.math, &b.math));
				}
			}
			previous = Some(current);
		}
	}
}

#[test]
fn align_keeps_row_baselines_and_document_references() {
	let doc = markview_commonmark::parse(
		r"See $\eqref{a}$ and $\ref{c}$.

$$\begin{equation}x\label{a}\end{equation}$$

$$\begin{align}
a&=1\label{b}\\
b&=2\tag{B}\label{c}\\
d&=3\notag
\end{align}$$",
	);
	let snapshot = LayoutEngine::new().layout(&doc, &options(RIGHT, 700.));
	let draws = parts(&snapshot);
	let [first, second, eq, n1, align, n2, manual] = draws.as_slice() else {
		panic!()
	};
	assert_eq!(
		[first, second, n1, n2, manual].map(Part::text),
		["(1)", "B", "(1)", "(2)", "(B)"]
	);
	for body in [eq, align] {
		near(body.x + body.math.width * 0.5, 350.);
	}
	for tag in [n1, n2, manual] {
		near(tag.right(), 700.);
	}
	near(align.baseline('a'), n2.baseline('2'));
	near(align.baseline('b'), manual.baseline('B'));
	let (link, _) = snapshot.blocks[0].links().next().unwrap();
	assert!(
		snapshot
			.anchor_y(link.url.strip_prefix('#').unwrap())
			.is_some()
	);
}

#[test]
fn nested_and_overflowing_displays_move_as_a_unit() {
	for source in [r"- $$x\tag*{A}$$", r"$$x\tag{abcdefghij}$$"] {
		let doc = markview_commonmark::parse(source);
		for width in [400., 150., 90., 40.] {
			let snapshot =
				LayoutEngine::new().layout(&doc, &options(RIGHT, width));
			let draws = parts(&snapshot);
			let [body, tag] = draws.as_slice() else {
				panic!()
			};
			assert!(body.right() + body.math.size <= tag.x + 0.001);
			let flat = snapshot.flattened();
			let overflow = &flat.blocks[0].layout.overflow;
			if tag.right() > width + 0.001 {
				assert_eq!(overflow.len(), 1);
				near(
					overflow[0].rect.x + overflow[0].content_width,
					tag.right(),
				);
				assert!(overflow[0].commands.len() >= 2);
			} else {
				near(tag.right(), width);
				assert!(overflow.is_empty());
			}
		}
	}
}

#[test]
fn untagged_and_inline_formulas_keep_the_same_geometry() {
	let doc = markview_commonmark::parse(
		r"$$\frac{a}{b}=c$$

Inline $x^2+1$.",
	);
	let mut engine = LayoutEngine::new();
	let plain = engine.layout(&doc, &options("", 500.));
	let styled = engine.layout(&doc, &options(RIGHT, 500.));
	assert_eq!(plain.height, styled.height);
	let a = parts(&plain);
	let b = parts(&styled);
	assert_eq!(a.len(), b.len());
	for (a, b) in a.iter().zip(b) {
		assert_eq!((a.x, a.y), (b.x, b.y));
		assert_eq!(a.math.display.items, b.math.display.items);
	}
}

#[test]
fn dimensions_are_limited_in_pixels() {
	let doc = markview_commonmark::parse(r"$$x\kern{100000em}\tag{A}$$");
	for rules in ["", RIGHT] {
		let snapshot = LayoutEngine::new().layout(&doc, &options(rules, 500.));
		assert_eq!(snapshot.math_errors, 1);
	}
}

#[test]
fn table_probes_measure_the_intrinsic_tag_column() {
	let doc = markview_commonmark::parse(
		r"| Formula | Value |
| --- | --- |
| $$x\tag{A}$$ | 1 |",
	);
	let snapshot = LayoutEngine::new().layout(&doc, &options(RIGHT, 600.));
	let draws = parts(&snapshot);
	let [body, tag] = draws.as_slice() else {
		panic!()
	};
	assert!(body.right() < tag.x && tag.right() < 600.);
	assert!(snapshot.blocks[0].layout.overflow.is_empty());
}

#[test]
fn scoped_alignment_only_detaches_tags_in_matching_blocks() {
	let doc = markview_commonmark::parse(
		r"$$x\tag{A}$$

> $$y\tag{B}$$",
	);
	let opts = options(
		"[[rule]]\nwhen=['blockquote','math']\ntag_align='right'",
		400.,
	);
	let snapshot = LayoutEngine::new().layout(&doc, &opts);
	let draws = parts(&snapshot);
	let text: Vec<_> = draws.iter().map(Part::text).collect();
	assert_eq!(text, ["x(A)", "y", "(B)"]);
}
