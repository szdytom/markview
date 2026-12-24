use markview_layout::{
	fonts::FontConfig,
	layout::{Draw, LayoutEngine, LayoutOptions, LayoutSnapshot},
	math::MathBox,
	style::Stylesheet,
};
use std::{path::Path, sync::Arc};

fn options(width: f32) -> LayoutOptions {
	let sheet = (*Stylesheet::bundled(false)).clone();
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
fn resizing_reuses_intrinsic_boxes_and_aligns_tags_at_the_column_edge() {
	let mut engine = LayoutEngine::new();
	let doc = markview_commonmark::parse(r"$$x\tag{A}$$");
	let mut previous: Option<Vec<Part>> = None;
	for width in [600., 820., 320., 600.] {
		let current = parts(&engine.layout(&doc, &options(width)));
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
	let snapshot = LayoutEngine::new().layout(&doc, &options(700.));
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
			let snapshot = LayoutEngine::new().layout(&doc, &options(width));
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
	let plain_doc = markview_commonmark::parse(
		r"$$\frac{a}{b}=c$$

Inline $x^2+1$.",
	);
	let tagged_doc = markview_commonmark::parse(
		r"$$y\tag{B}$$

$$\frac{a}{b}=c$$

Inline $x^2+1$.",
	);
	let mut engine = LayoutEngine::new();
	let plain = engine.layout(&plain_doc, &options(500.));
	let tagged = engine.layout(&tagged_doc, &options(500.));
	let a = parts(&plain);
	let b = parts(&tagged);
	assert_eq!(a.len(), 2);
	assert_eq!(b.len(), 4);
	near(a[0].x + a[0].math.width * 0.5, 250.);
	for (untagged, tagged) in a.iter().zip(&b[2..]) {
		assert_eq!((untagged.x, untagged.y), (tagged.x, tagged.y));
		assert_eq!(untagged.math.display.items, tagged.math.display.items);
	}
}

#[test]
fn dimensions_are_limited_in_pixels() {
	let doc = markview_commonmark::parse(r"$$x\kern{100000em}\tag{A}$$");
	let snapshot = LayoutEngine::new().layout(&doc, &options(500.));
	assert_eq!(snapshot.math_errors, 1);
}

#[test]
fn table_probes_measure_the_intrinsic_tag_column() {
	let doc = markview_commonmark::parse(
		r"| Formula | Value |
| --- | --- |
| $$x\tag{A}$$ | 1 |",
	);
	let snapshot = LayoutEngine::new().layout(&doc, &options(600.));
	let draws = parts(&snapshot);
	let [body, tag] = draws.as_slice() else {
		panic!()
	};
	assert!(body.right() < tag.x && tag.right() < 600.);
	assert!(snapshot.blocks[0].layout.overflow.is_empty());
}

#[test]
fn given_formula_centers_body_and_aligns_tag_across_widths() {
	let doc = markview_commonmark::parse(
		r"$$
\int_{-\infty}^{\infty} f(x)\,dx = 2\pi i\sum_{k=1}^{n}\operatorname{Res}(f,z_k). \tag{1}
$$",
	);
	let mut engine = LayoutEngine::new();
	for width in [820., 600., 360.] {
		let snapshot = engine.layout(&doc, &options(width));
		let draws = parts(&snapshot);
		let [body, tag] = draws.as_slice() else {
			panic!()
		};
		assert_eq!(tag.text(), "(1)");
		near(body.x + body.math.width * 0.5, width * 0.5);
		near(tag.right(), width);
		near(body.baseline('f'), tag.baseline('1'));
	}
	for width in [320., 160.] {
		let snapshot = engine.layout(&doc, &options(width));
		let draws = parts(&snapshot);
		let [body, tag] = draws.as_slice() else {
			panic!()
		};
		assert_eq!(tag.text(), "(1)");
		near(body.baseline('f'), tag.baseline('1'));
		assert!(body.right() + body.math.size <= tag.x + 0.001);
		let overflow = &snapshot.flattened().blocks[0].layout.overflow;
		if width == 320. {
			near(tag.right(), width);
			assert!(overflow.is_empty());
		} else {
			assert!(tag.right() > width + 0.001);
			assert_eq!(overflow.len(), 1);
			near(overflow[0].rect.x + overflow[0].content_width, tag.right());
		}
	}
}
