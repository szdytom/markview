use markview_layout::{
	fonts::FontConfig,
	layout::{LayoutEngine, LayoutOptions},
	scene::Rect,
};
use std::sync::Arc;

fn options() -> LayoutOptions {
	LayoutOptions {
		width: 400.,
		fonts: FontConfig::from_faces(
			0x74657874,
			[include_bytes!("fonts/NotoSerif-Regular-subset.otf").as_slice()]
				.into_iter()
				.map(|data| parley::fontique::Blob::new(Arc::new(data)))
				.collect(),
		),
		..Default::default()
	}
}

#[test]
fn contains_text_matches_a_full_scan_at_block_edges() {
	let source = "First paragraph.\n\nSecond paragraph.\n\nThird paragraph.";
	let snapshot = LayoutEngine::new()
		.layout(&markview_commonmark::parse(source), &options());
	let expected: Vec<Rect> = snapshot
		.blocks
		.iter()
		.flat_map(|block| {
			block.clusters().map(move |(_, _, mut rect)| {
				rect.y += block.y;
				rect
			})
		})
		.collect();
	assert!(snapshot.blocks.len() >= 3);
	assert!(!expected.is_empty());

	let xs: Vec<f32> = expected
		.iter()
		.flat_map(|rect| {
			[rect.x - 0.5, rect.x + rect.w * 0.5, rect.x + rect.w + 0.5]
		})
		.collect();
	let mut ys = Vec::new();
	for block in &snapshot.blocks {
		ys.extend([
			block.y - 0.5,
			block.y,
			block.y + 0.5,
			block.y + block.height() * 0.5,
			block.y + block.height() - 0.5,
			block.y + block.height(),
			block.y + block.height() + 0.5,
		]);
	}
	let horizontal = Default::default();
	let (mut hits, mut misses) = (0, 0);
	for &y in &ys {
		for &x in &xs {
			let hit = expected.iter().any(|rect| rect.contains(x, y));
			assert_eq!(
				snapshot.contains_text(x, y, &horizontal),
				hit,
				"x={x}, y={y}"
			);
			if hit {
				hits += 1;
			} else {
				misses += 1;
			}
		}
	}
	assert!(hits > 0 && misses > 0, "hits={hits}, misses={misses}");
}
