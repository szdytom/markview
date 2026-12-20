//! Replay a freshly parsed document, then repeat its layout on the same engine.
use markview_layout::{
	background::Direct,
	fonts::FontConfig,
	layout::{LayoutEngine, LayoutOptions},
	scene::{Draw, LayoutSnapshot},
};
use std::{
	hash::{DefaultHasher, Hash, Hasher},
	hint::black_box,
	sync::Arc,
	time::Instant,
};

fn digest(snapshot: &LayoutSnapshot) -> u64 {
	let mut h = DefaultHasher::new();
	(
		snapshot.width.to_bits(),
		snapshot.height.to_bits(),
		snapshot.degraded,
		snapshot.math_errors,
	)
		.hash(&mut h);
	for block in &snapshot.blocks {
		[block.y, block.height()].map(f32::to_bits).hash(&mut h);
		for (i, draw, offset) in block.draws() {
			(i, offset.map(f32::to_bits), std::mem::discriminant(&draw))
				.hash(&mut h);
			if let Draw::Glyph(g) = draw {
				(
					g.id,
					g.font.index,
					&g.coords,
					g.synthetic_bold,
					g.synthetic_italic,
					g.paint,
					[g.x, g.y, g.size].map(f32::to_bits),
				)
					.hash(&mut h);
			}
		}
		for node in &block.layout.text {
			node.text.hash(&mut h);
			for c in &node.clusters {
				let r = c.rect;
				(
					c.range,
					c.rtl,
					c.atomic,
					c.command,
					[r.x, r.y, r.w, r.h, c.mixed_spacing.0, c.mixed_spacing.1]
						.map(f32::to_bits),
				)
					.hash(&mut h);
			}
		}
	}
	h.finish()
}

fn main() -> anyhow::Result<()> {
	let mut args = std::env::args().skip(1);
	let threads: usize = args.next().expect("thread count").parse()?;
	let options = LayoutOptions {
		fonts: FontConfig {
			ignore_system_fonts: true,
			directories: vec!["crates/markview-layout/tests/fonts".into()],
			..Default::default()
		},
		..Default::default()
	};
	for path in args {
		let source = std::fs::read_to_string(&path)?;
		let mut engine =
			LayoutEngine::with_executor(Arc::new(Direct), Arc::new(|| {}));
		assert_eq!(engine.set_parallelism(threads)?, threads);
		engine.set_parallel_start(1098.);
		let start = Instant::now();
		let doc = markview_commonmark::parse(source);
		let parse = start.elapsed();
		let start = Instant::now();
		let mut first = None;
		let snapshot = engine
			.layout_progressive(&doc, &options, &Default::default(), |prefix| {
				if prefix.height >= 1098. && first.is_none() {
					first = Some(start.elapsed());
				}
				true
			})
			.unwrap();
		let full = start.elapsed();
		let start = Instant::now();
		let mut repeated = engine.layout(&doc, &options);
		for _ in 1..10 {
			repeated = black_box(engine.layout(&doc, &options));
		}
		let cached = start.elapsed() / 10;
		let hash = digest(&snapshot);
		assert_eq!(hash, digest(&repeated), "{path}");
		let rss =
			std::fs::read_to_string("/proc/self/status").unwrap_or_default();
		let high = rss
			.lines()
			.find_map(|s| s.strip_prefix("VmHWM:"))
			.and_then(|s| s.split_whitespace().next())
			.unwrap_or("");
		println!(
			"{path},{threads},{},{},{},{},{high},{hash:016x}",
			parse.as_nanos(),
			first.unwrap_or(full).as_nanos(),
			full.as_nanos(),
			cached.as_nanos()
		);
	}
	Ok(())
}
