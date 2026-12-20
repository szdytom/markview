use markview_layout::{
	fonts::FontConfig,
	layout::{LayoutEngine, LayoutOptions},
	scene::Draw,
};
use std::collections::HashMap;

fn options() -> LayoutOptions {
	LayoutOptions {
		fonts: FontConfig {
			ignore_system_fonts: true,
			directories: vec![
				std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
					.join("tests/fonts"),
			],
			..Default::default()
		},
		..Default::default()
	}
}

#[test]
fn packed_image_hits_keep_the_original_block_and_command_offsets() {
	let source = "First.\n\nBefore ![alt](x.png \"title\") after.\n\nLast.";
	let snapshot = LayoutEngine::new()
		.layout(&markview_commonmark::parse(source), &options());
	let block = &snapshot.blocks[1];
	let rect = block
		.draws()
		.find_map(|(i, d, _)| match d {
			Draw::Image { rect, .. } => block.rect(i, rect),
			_ => None,
		})
		.unwrap();
	let x = rect.x + rect.w * 0.5;
	let y = block.y + rect.y + rect.h * 0.5;
	assert_eq!(
		snapshot.image_title_at(x, y, &HashMap::new()),
		Some("title")
	);
}

#[test]
fn image_commands_are_empty_for_blocks_without_images() {
	let source = "First.\n\nSecond with [link](https://example.com).\n\nLast.";
	let snapshot = LayoutEngine::new()
		.layout(&markview_commonmark::parse(source), &options());
	for block in &snapshot.blocks {
		assert!(block.draw_commands().next().is_some());
		assert!(block.image_commands().next().is_none());
	}
	assert!(snapshot.image_title_at(0., 0., &HashMap::new()).is_none());
}
