use super::*;
use markview_layout::{image::ImageDimensions, scene::Rect};

#[test]
fn viewer_fits_without_upscaling_and_zoom_keeps_the_pointer_spot() {
	let window = (1200., 800.);
	// A tall picture fits the window; a native-size cap keeps small pictures
	// from upscaling past the pixels the rasterizer produced.
	let mut viewer = Viewer {
		src: "mermaid:x".into(),
		placement: ImagePlacement::default(),
		size: Some(SourceSize::Bitmap((1000, 4000))),
		scale: 2.,
		zoom: 1.,
		pan: (0., 0.),
		grab: None,
		pressed_at: None,
		dragged: false,
	};
	let rect = viewer.rect(window);
	// The window fit (0.188) is below the native cap (0.5), so the picture
	// fills the window's content height and stays sharp.
	assert!((rect.h - 752.).abs() < 0.5, "{rect:?}");
	assert_eq!(rect.w, rect.h / 4., "the aspect survives fitting");
	for size in [(1, 1000), (4000, 1)] {
		viewer.size = Some(SourceSize::Bitmap(size));
		let rect = viewer.rect(window);
		assert!(
			rect.w <= window.0 - VIEWER_MARGIN
				&& rect.h <= window.1 - VIEWER_MARGIN,
			"thin images fit too: {rect:?}"
		);
		assert!(rect.w >= 1. && rect.h >= 1.);
	}
	// A small picture stays at its native logical size rather than blurring.
	viewer.size = Some(SourceSize::Bitmap((300, 200)));
	let rect = viewer.rect(window);
	assert!((rect.w - 150.).abs() < 0.5, "{rect:?}");

	// Zooming about a point keeps that point over the same picture spot.
	// The picture is wider than the window, so both axes can pan and the
	// invariant holds on both.
	viewer.size = Some(SourceSize::Bitmap((4000, 1000)));
	viewer.scale = 1.;
	let spot = (300., 400.);
	let before = viewer.rect(window);
	let covered = (
		(spot.0 - before.x) / before.w,
		(spot.1 - before.y) / before.h,
	);
	viewer.zoom_at(2., spot, window);
	let after = viewer.rect(window);
	let now = ((spot.0 - after.x) / after.w, (spot.1 - after.y) / after.h);
	assert!((covered.0 - now.0).abs() < 0.01);
	assert!((covered.1 - now.1).abs() < 0.01);
	assert_eq!(after.w, before.w * 2.);

	// A pan cannot push the picture out of the window, and a picture smaller
	// than the window stays centred.
	viewer.pan_by((10_000., 10_000.), window);
	let rect = viewer.rect(window);
	assert!(rect.x + rect.w > 0. && rect.x < window.0);
	viewer.zoom = 1.;
	viewer.size = Some(SourceSize::Bitmap((300, 200)));
	viewer.pan_by((10_000., 10_000.), window);
	assert_eq!(viewer.pan, (0., 0.));

	// A press that never moved is a click, not a pan.
	assert!(!viewer.finish_press());
	viewer.begin_press((4., 4.));
	assert!(viewer.finish_press());
	viewer.begin_press((4., 4.));
	viewer.move_pointer((10., 4.), window);
	viewer.move_pointer((4., 4.), window);
	assert!(!viewer.finish_press());
}

#[test]
fn pinch_clamps_after_combining_zoom_and_midpoint_pan() {
	let window = (1200., 800.);
	let mut viewer = Viewer::new(
		"picture".into(),
		ImagePlacement::default(),
		Some(SourceSize::Bitmap((400, 400))),
		1.,
	);
	viewer.zoom = 4.;
	viewer.pan = (150., 0.);
	viewer.pinch(0.8, (600., 400.), (-100., 0.), window);
	assert_eq!(viewer.pan, (20., 0.));
	assert_eq!(viewer.rect(window).x, -20.);
}

#[test]
fn an_svg_uses_logical_dimensions_at_every_display_scale() {
	let window = (1200., 800.);
	let placement = ImagePlacement {
		rect: Rect {
			w: 300.,
			h: 180.,
			..Default::default()
		},
		dimensions: ImageDimensions {
			width: Some(300),
			height: None,
		},
	};
	let mut viewer = Viewer::new("picture.svg".into(), placement, None, 2.);
	let displayed = |viewer: &Viewer| {
		let rect = viewer.rect(window);
		(rect.w, rect.h)
	};
	assert_eq!(displayed(&viewer), (300., 180.));

	viewer.refresh(Some(SourceSize::Svg((400, 200))), 2., window);
	assert_eq!(displayed(&viewer), (300., 150.));

	viewer.refresh(Some(SourceSize::Svg((400, 200))), 1.25, window);
	assert_eq!(displayed(&viewer), (300., 150.));

	viewer.refresh(Some(SourceSize::Svg((400, 300))), 1.25, window);
	assert_eq!(displayed(&viewer), (300., 225.));
}
