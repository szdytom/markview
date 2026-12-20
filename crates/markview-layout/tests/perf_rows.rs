use markview_layout::{
	fonts::FontConfig,
	layout::{LayoutEngine, LayoutOptions},
	scene::LayoutSnapshot,
};
use std::{collections::HashMap, sync::Arc};

fn options() -> LayoutOptions {
	LayoutOptions {
		width: 640.0,
		fonts: FontConfig::from_faces(
			0x706572665f726f77,
			[
				include_bytes!("fonts/NotoSans-Regular-subset.otf").as_slice(),
				include_bytes!("fonts/NotoSans-Bold-subset.otf").as_slice(),
				include_bytes!("fonts/NotoSerif-Regular-subset.otf").as_slice(),
				include_bytes!("fonts/NotoSerif-Bold-subset.otf").as_slice(),
				include_bytes!("fonts/NotoSansMono-Regular-subset.otf")
					.as_slice(),
			]
			.into_iter()
			.map(|data| parley::fontique::Blob::new(Arc::new(data)))
			.collect(),
		),
		..Default::default()
	}
}

fn snapshot(source: &str) -> LayoutSnapshot {
	LayoutEngine::new().layout(&markview_commonmark::parse(source), &options())
}

#[test]
fn text_point_queries_match_laid_out_cluster_rects() {
	let horizontal = HashMap::new();
	let source = format!(
		"{}\n\n{}\n",
		"This paragraph has several wrapped lines to exercise packed rows. "
			.repeat(80),
		"A second paragraph adds more packed rows for point queries. "
			.repeat(80)
	);
	let snapshot = snapshot(&source);
	assert!(
		snapshot
			.blocks
			.iter()
			.all(|block| block.layout.overflow.is_empty())
	);
	let mut rects = Vec::new();
	for block in &snapshot.blocks {
		for (_, _cluster, mut rect) in block.clusters() {
			rect.y += block.y;
			rects.push(rect);
		}
	}
	let mut hits = 0usize;
	let mut misses = 0usize;
	for i in 0..4096 {
		let x = (i * 37 % 960) as f32 - 48.;
		let y = (i * 53 % 672) as f32
			+ (snapshot.height - 672.).max(0.) * (i / 64) as f32 / 63.;
		let expected = rects.iter().any(|rect| rect.contains(x, y));
		if expected {
			hits += 1;
		} else {
			misses += 1;
		}
		assert_eq!(
			snapshot.contains_text(x, y, &horizontal),
			expected,
			"{x}, {y}"
		);
	}
	assert!(hits > 0, "expected at least one text hit");
	assert!(misses > 0, "expected at least one text miss");
}
