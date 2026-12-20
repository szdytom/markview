use markview_layout::{
	fonts::FontConfig,
	layout::{LayoutEngine, LayoutOptions},
	paginate::{PageGeometry, paginate},
};
use std::sync::Arc;

const CRASH_BODY_EXACT: &[u8] = b"<table><tr><td rowspan=0><details><summary>broken\n<ta\xfale><tr><td rowspan=0><details><summary>broken";

fn pinned_fonts() -> FontConfig {
	FontConfig::from_faces(
		0x7461626c65,
		vec![parley::fontique::Blob::new(Arc::new(
			include_bytes!("fonts/NotoSerif-Regular-subset.otf").as_slice(),
		))],
	)
}

#[test]
fn webpage_table_with_zero_rowspan_paginates_non_empty_items() {
	let html = String::from_utf8_lossy(CRASH_BODY_EXACT);
	let article = markview_webpage::extract(&html, "https://example.org/")
		.expect("crash page extracts");
	let mut engine = LayoutEngine::new();
	for (step, width) in [760., 80., 180., 760.].into_iter().enumerate() {
		let options = LayoutOptions {
			width,
			force_open: step % 2 == 0,
			fonts: pinned_fonts(),
			..Default::default()
		};
		let snapshot = engine.layout(&article.document, &options).flattened();
		let pagination = paginate(
			&article.document,
			&snapshot,
			&PageGeometry {
				width_pt: 300.,
				height_pt: 120.,
				margin_pt: [10.; 4],
			},
		);
		for (page, items) in pagination.pages.iter().enumerate() {
			for item in items {
				assert!(
					!item.bands.is_empty(),
					"page {page} item has no band: {item:?}"
				);
			}
		}
		for (block, placed) in snapshot.blocks.iter().enumerate() {
			let mut expected = 0;
			for item in pagination
				.pages
				.iter()
				.flatten()
				.filter(|item| item.block == block && !item.repeat_header)
			{
				assert_eq!(item.bands.start, expected, "block {block}");
				expected = item.bands.end;
			}
			assert!(expected > 0 || placed.layout.height <= 0.5);
		}
	}
}
