use markview_layout::{
	fonts::FontConfig,
	layout::{LayoutEngine, LayoutOptions},
	scene::Draw,
};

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
fn culling_preserves_visible_commands_and_absolute_indices() {
	let source = format!(
		"> A quote\n>\n> ```text\n{}> ```\n>\n> End.",
		"> This is one of many lines.\n".repeat(160)
	);
	let snapshot = LayoutEngine::new()
		.layout(&markview_commonmark::parse(source), &options());
	let block = &snapshot.blocks[0];
	let commands: Vec<_> = block.draw_commands().collect();
	assert_eq!(
		commands,
		block.draws().map(|(i, _, p)| (i, p)).collect::<Vec<_>>()
	);
	assert!(block.image_commands().next().is_none());
	for scroll in [0., 513.25, block.height() * 0.5, block.height() - 100.] {
		let visible = |lo: f32, hi: f32, size: f32, offset: f32| {
			let y = offset - scroll;
			!(hi + y + size < 0. || lo + y - size * 2. > 100.)
		};
		let kept: Vec<_> = block
			.draws_filtered(visible)
			.map(|(i, _, p)| (i, p))
			.collect();
		assert!(kept.len() < commands.len());
		let mut actual = kept.into_iter().peekable();
		for &(i, p) in &commands {
			if actual.next_if_eq(&(i, p)).is_none() {
				let Draw::Glyph(g) = block.draw(i) else {
					panic!("lost non-glyph {i}")
				};
				assert!(!visible(g.y, g.y, g.size, p[1]));
			}
		}
		assert_eq!(actual.next(), None);
	}
}
