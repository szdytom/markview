use markview_layout::{
	background::Direct,
	fonts::FontConfig,
	layout::{Draw, LayoutEngine, LayoutOptions, Paint},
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
fn deferred_code_highlighting_matches_full_settled_layout() {
	let mut source = String::new();
	for i in 0..100 {
		source.push_str(&format!(
			"Paragraph {i} stays plain and occupies the opening viewport.\n\n"
		));
	}
	source.push_str("```rust\nfn late() -> i32 { 42 }\n```\n");
	let document = markview_commonmark::parse(source);
	let options = options();
	let mut engine = LayoutEngine::new();
	let mut snapshot = engine.layout(&document, &options);
	if engine.wait_highlights() {
		snapshot = engine.layout(&document, &options);
	}
	let colors: std::collections::BTreeSet<_> = snapshot
		.blocks
		.last()
		.unwrap()
		.layout
		.draws
		.iter()
		.filter_map(|draw| match draw {
			Draw::Glyph(glyph) => match glyph.paint {
				Paint::Color(color) => Some(color.0),
				_ => None,
			},
			_ => None,
		})
		.collect();
	assert!(
		colors.len() > 1,
		"the late code block never received syntax colors: {colors:?}"
	);
	let settled = engine.layout(&document, &options);
	assert_eq!(settled.height, snapshot.height);
	assert_eq!(settled.reused, document.blocks().len());
}

#[test]
fn shrinking_budget_drops_stale_colors_before_layout() {
	let document =
		markview_commonmark::parse("```rust\nlet sample = 42;\n```\n");
	let mut options = options();
	let fresh =
		|| LayoutEngine::with_executor(Arc::new(Direct), Arc::new(|| {}));
	let paints = |engine: &mut LayoutEngine, options: &LayoutOptions| {
		let snapshot = engine.layout(&document, options);
		snapshot
			.blocks
			.iter()
			.flat_map(|block| {
				block.draws().filter_map(|(_, draw, _)| match draw {
					Draw::Glyph(g) => Some(g.paint),
					_ => None,
				})
			})
			.collect::<Vec<_>>()
	};
	let mut engine = fresh();
	let before = paints(&mut engine, &options);
	options.limits.highlight_bytes = 0;
	let expected = paints(&mut fresh(), &options);
	assert_ne!(before, expected);
	assert_eq!(paints(&mut engine, &options), expected);
}

#[test]
fn prefix_does_not_run_synchronous_work_beyond_its_last_block() {
	use std::sync::atomic::{AtomicUsize, Ordering};
	let source =
		"A full paragraph.\n\n".repeat(100) + "```rust\nfn sample() {}\n```\n";
	let document = markview_commonmark::parse(source);
	let options = options();
	let calls = Arc::new(AtomicUsize::new(0));
	let counter = calls.clone();
	let mut engine = LayoutEngine::with_executor(
		Arc::new(Direct),
		Arc::new(move || {
			counter.fetch_add(1, Ordering::Relaxed);
		}),
	);
	let prefix = engine
		.layout_prefix_cancellable(
			&document,
			&options,
			&Default::default(),
			200.,
			|| false,
		)
		.unwrap();
	assert!(prefix.blocks.len() < document.blocks().len());
	assert_eq!(calls.load(Ordering::Relaxed), 0);
	let full = engine.layout(&document, &options);
	assert_eq!(calls.load(Ordering::Relaxed), 1);
	assert_eq!(full.blocks.len(), document.blocks().len());
}

#[test]
fn nested_code_uses_the_first_owner_and_shares_its_highlight_budget() {
	use std::sync::atomic::{AtomicUsize, Ordering};
	let source = "Intro.\n\n> ```rust\n> let x = 42;\n> ```\n\n\
		```rust\nlet x = 42;\n```\n\n```rust\nlet y = 17;\n```\n";
	let document = markview_commonmark::parse(source);
	let mut options = options();
	options.limits.highlight_bytes = "let x = 42;\n".len();
	for threads in [1, 4] {
		let calls = Arc::new(AtomicUsize::new(0));
		let counter = calls.clone();
		let mut engine = LayoutEngine::with_executor(
			Arc::new(Direct),
			Arc::new(move || {
				counter.fetch_add(1, Ordering::Relaxed);
			}),
		);
		engine.set_parallelism(threads).unwrap();
		for _ in 0..2 {
			let snapshot = engine.layout(&document, &options);
			let colors = |index: usize| {
				snapshot.blocks[index]
					.draws()
					.filter_map(|(_, draw, _)| {
						if let Draw::Glyph(g) = draw
							&& let Paint::Color(color) = g.paint
						{
							Some(color)
						} else {
							None
						}
					})
					.collect::<Vec<_>>()
			};
			assert!(!colors(1).is_empty());
			assert_eq!(colors(1), colors(2));
			assert!(colors(3).is_empty());
			assert_eq!(calls.load(Ordering::Relaxed), 1);
		}
	}
}
