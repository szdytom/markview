//! Sample evenly spaced viewports, with pixel verification outside the timer.
use markview_layout::layout::{LayoutEngine, LayoutOptions};
use markview_render::{Renderer, View};
use sha2::{Digest, Sha256};
use std::time::Instant;

fn main() -> anyhow::Result<()> {
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	let texture = renderer.offscreen(960, 720);
	let target = texture.create_view(&Default::default());
	let mut engine = LayoutEngine::new();
	let options = LayoutOptions::default();
	renderer.set_stylesheet(options.stylesheet.clone());
	let mut view = View {
		selection: None,
		right: 0.0,
		hovered_link: None,
		held_overflow: None,
		revision: 0,
		width: 960,
		height: 720,
		scale: 1.,
		scroll: 0.,
		left: 48.,
		top: 24.,
		bottom: 24.,
		theme: Default::default(),
		horizontal: &Default::default(),
	};
	for path in std::env::args().skip(1) {
		let document =
			markview_commonmark::parse(std::fs::read_to_string(&path)?);
		let mut snapshot = engine.layout(&document, &options);
		if engine.wait_highlights() {
			snapshot = engine.layout(&document, &options);
		}
		for i in 0..=16 {
			view.scroll = (snapshot.height - 672.).max(0.) * i as f32 / 16.;
			let start = Instant::now();
			let submission = renderer.render(&snapshot, &view, &[], &target)?;
			let submit = start.elapsed().as_secs_f64() * 1000.;
			renderer.wait(Some(submission))?;
			let total = start.elapsed().as_secs_f64() * 1000.;
			let hash = Sha256::digest(renderer.read_pixels(&texture)?.rgba);
			let hash =
				hash.iter().map(|b| format!("{b:02x}")).collect::<String>();
			println!("{path},{i},{hash},{submit:.5},{total:.5}");
		}
	}
	Ok(())
}
