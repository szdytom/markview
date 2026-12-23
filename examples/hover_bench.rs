//! Replay pointer motion through a laid-out document, excluding window events.
use markview_interaction::{DocumentInteraction, Point};
use markview_layout::{
	layout::{LayoutEngine, LayoutOptions},
	scene::Viewport,
};
use std::{hint::black_box, time::Instant};

fn main() -> std::io::Result<()> {
	let mut engine = LayoutEngine::new();
	let horizontal = Default::default();
	for path in std::env::args().skip(1) {
		let document =
			markview_commonmark::parse(std::fs::read_to_string(&path)?);
		let snapshot = engine.layout(&document, &LayoutOptions::default());
		let query = |i: usize| {
			let viewport = Viewport {
				width: 960.,
				height: 720.,
				right: 0.,
				top: 24.,
				left: 48.,
				bottom: 24.,
				scroll: (snapshot.height - 672.).max(0.) * (i / 64) as f32
					/ 63.,
			};
			let context = DocumentInteraction {
				snapshot: &snapshot,
				viewport,
				horizontal: &horizontal,
				revision: snapshot.revision.get(),
			};
			let point =
				Point::new((i * 37 % 960) as f32, 24. + (i * 53 % 672) as f32);
			context.hover(black_box(point), false, true)
		};
		let mut digest = std::hash::DefaultHasher::new();
		for i in 0..4096 {
			std::hash::Hash::hash(&format!("{:?}", query(i)), &mut digest);
		}
		for round in 0..7 {
			let start = Instant::now();
			for i in 0..4096 {
				black_box(query(i));
			}
			let ns = start.elapsed().as_nanos() as f64 / 4096.;
			println!(
				"{path},{},{:016x},{round},{ns:.2}",
				snapshot.blocks.len(),
				std::hash::Hasher::finish(&digest)
			);
		}
	}
	Ok(())
}
