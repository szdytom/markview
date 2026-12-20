use markview_layout::{
	fonts::FontConfig,
	layout::{LayoutEngine, LayoutOptions},
};
use std::sync::Arc;

fn options() -> LayoutOptions {
	LayoutOptions {
		width: 320.,
		fonts: FontConfig::from_faces(
			0x6c617a79,
			vec![parley::fontique::Blob::new(Arc::new(
				include_bytes!("fonts/NotoSerif-Regular-subset.otf").as_slice(),
			))],
		),
		..Default::default()
	}
}
#[test]
fn clipped_search_preserves_order_and_inclusive_row_edges() {
	let cases = [
		format!("intro\n\n~~~\n{}~~~\n", "hello\tworld\n".repeat(140)),
		"hello 世界 **bold** a\u{301} שלום ![icon](image) $x$ ".repeat(30),
		format!(
			"<details open>\n<summary>title</summary>\n\n{}\n</details>",
			"body ".repeat(150)
		),
		format!("~~~\n{}\n~~~", "overflow ".repeat(500)),
	];
	let mut engine = LayoutEngine::new();
	for source in cases {
		let doc = markview_commonmark::parse(source);
		let snapshot = engine.layout(&doc, &options());
		let horizontal = [((0, 0), 18.), ((1, 0), 9.)].into();
		let collect = |visible| {
			let mut result = Vec::new();
			snapshot.visit_search_clusters(
				&horizontal,
				visible,
				|id, field, range, rect| {
					result.push((id, field, range, rect));
				},
			);
			result
		};
		let all = collect(f32::NEG_INFINITY..f32::INFINITY);
		assert!(!all.is_empty());
		for (_, _, _, r) in all.iter().step_by(71) {
			let bottom = r.y + r.h;
			for visible in [
				r.y..r.y,
				bottom..bottom,
				bottom.next_up()..bottom + 73.,
				r.y - 50.5..r.y.next_down(),
			] {
				let expected: Vec<_> = all
					.iter()
					.filter(|(_, _, _, rect)| {
						rect.y + rect.h >= visible.start
							&& rect.y <= visible.end
					})
					.cloned()
					.collect();
				assert_eq!(collect(visible), expected);
			}
		}
	}
}
