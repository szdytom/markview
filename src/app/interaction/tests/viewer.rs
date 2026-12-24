use super::*;
use crate::app::frame::Caption;
use crate::app::modal::Message;
use crate::layout::{Draw, Rect};
use markview_layout::image::{ImageInfo, ImageSnapshot, Pixels};
use markview_platform::event::{Ime, MouseScrollDelta, TouchPhase};
use winit::keyboard::{Key, NamedKey};

fn event(app: &mut App<StubProxy>, event: WindowEvent) {
	app.handle_window_event(&StubLoop, WindowId::from_raw(0), event);
}

fn button(app: &mut App<StubProxy>, button: MouseButton, state: ElementState) {
	event(
		app,
		WindowEvent::MouseInput {
			device_id: DeviceId::from_raw(0),
			button,
			state,
		},
	);
}

fn move_to(app: &mut App<StubProxy>, at: (f32, f32)) {
	event(
		app,
		WindowEvent::CursorMoved {
			device_id: DeviceId::from_raw(0),
			position: PhysicalPosition::new(f64::from(at.0), f64::from(at.1)),
		},
	);
}

fn touch(app: &mut App<StubProxy>, id: u64, phase: TouchPhase, at: (f32, f32)) {
	event(
		app,
		WindowEvent::Touch(markview_platform::event::Touch {
			device_id: DeviceId::from_raw(0),
			id,
			phase,
			force: None,
			location: PhysicalPosition::new(f64::from(at.0), f64::from(at.1)),
		}),
	);
}

fn trackpad_pinch(app: &mut App<StubProxy>, phase: TouchPhase, delta: f64) {
	event(
		app,
		WindowEvent::PinchGesture {
			device_id: DeviceId::from_raw(0),
			delta,
			phase,
		},
	);
}

fn image_reader(source: &str, src: &str, loaded: bool) -> App<StubProxy> {
	image_reader_like(source, src, loaded, false, (400, 400), (400, 400))
}

fn image_reader_like(
	source: &str,
	src: &str,
	loaded: bool,
	svg: bool,
	intrinsic: (u32, u32),
	raster: (u32, u32),
) -> App<StubProxy> {
	let (mut app, document) = reader(source, 760.);
	let mut images = ImageSnapshot::default();
	let mut specs = Vec::new();
	for block in document.blocks() {
		block.images(&mut specs);
	}
	for spec in specs {
		images.keys.insert(spec.source.clone(), src.into());
	}
	if loaded {
		images.entries.insert(
			src.into(),
			ImageInfo {
				loading: false,
				version: 1,
				size: Some(intrinsic),
				error: None,
				svg,
			},
		);
		images.pixels.insert(
			src.into(),
			1,
			Arc::new(Pixels {
				width: raster.0,
				height: raster.1,
				rgba: vec![255; raster.0 as usize * raster.1 as usize * 4]
					.into(),
			}),
		);
	}
	app.readers.session.display.snapshot = LayoutEngine::new()
		.layout_with_images(&document, &app.options(), &images);
	move_to_image(&mut app, 0);
	app
}

fn move_to_image(app: &mut App<StubProxy>, index: usize) {
	let geometry = app.view_geometry();
	let at = app
		.readers
		.session
		.display
		.snapshot
		.blocks
		.iter()
		.flat_map(|block| {
			block.draws().filter_map(|(_, draw, offset)| match draw {
				Draw::Image { rect, .. } => Some((
					geometry.left + offset[0] + rect.x + rect.w / 2.,
					geometry.top + block.y + offset[1] + rect.y + rect.h / 2.,
				)),
				_ => None,
			})
		})
		.nth(index)
		.expect("an image is laid out");
	move_to(app, at);
}

fn open(app: &mut App<StubProxy>) {
	button(app, MouseButton::Left, ElementState::Pressed);
	button(app, MouseButton::Left, ElementState::Released);
	assert!(
		app.interaction.overlays.viewer_open(),
		"a click opens the viewer"
	);
}

fn viewer_image(app: &mut App<StubProxy>) -> (Rect, u64) {
	let source = app.interaction.overlays.viewer().unwrap().src().to_owned();
	app.overlay()
		.into_iter()
		.find_map(|draw| match draw {
			Draw::Image {
				src, rect, version, ..
			} if src == source => Some((rect, version)),
			_ => None,
		})
		.expect("the viewer image is drawn")
}

#[derive(Default)]
struct CaptionLoop(std::cell::Cell<usize>, std::cell::RefCell<Vec<Caption>>);
impl Loop for CaptionLoop {
	fn exit(&self) {
		self.0.set(self.0.get() + 1);
	}
	fn window_action(
		&self,
		_: Option<&dyn winit::window::Window>,
		caption: Caption,
	) {
		self.1.borrow_mut().push(caption);
		if caption == Caption::Close {
			self.exit();
		}
	}
}

#[test]
fn window_controls_remain_above_the_image_viewer() {
	use crate::settings::WindowBorder;
	for style in [
		WindowBorder::Macos,
		WindowBorder::Windows,
		WindowBorder::Breeze,
	] {
		let mut app = image_reader("![](a.png)", "a.png", false);
		app.frame.border = style;
		open(&mut app);
		let layout = app.frame_layout();
		let actions = CaptionLoop::default();
		let release = |app: &mut App<StubProxy>| {
			app.handle_window_event(
				&actions,
				WindowId::from_raw(0),
				WindowEvent::MouseInput {
					device_id: DeviceId::from_raw(0),
					button: MouseButton::Left,
					state: ElementState::Released,
				},
			);
		};
		let content = (400., 300.);
		for (caption, rect) in layout.captions() {
			let at = (rect.x + rect.w / 2., rect.y + rect.h / 2.);
			if layout.caption_at(at.0, at.1).is_none() {
				continue;
			}
			move_to(&mut app, at);
			assert_eq!(app.frame.hover, Some(caption));
			assert_eq!(
				app.frame_cursor(),
				Some(winit::cursor::CursorIcon::Pointer)
			);
			button(&mut app, MouseButton::Left, ElementState::Pressed);
			assert_eq!(app.frame.pressed, Some(caption));
			assert!(!app.interaction.overlays.viewer().unwrap().grabbing());
			move_to(&mut app, content);
			let before = actions.1.borrow().len();
			release(&mut app);
			assert_eq!(actions.1.borrow().len(), before);
			assert!(app.frame.pressed.is_none());
			assert!(app.interaction.overlays.viewer_open());
			move_to(&mut app, at);
			button(&mut app, MouseButton::Left, ElementState::Pressed);
			release(&mut app);
			assert_eq!(actions.1.borrow().len(), before + 1);
			assert_eq!(actions.1.borrow().last(), Some(&caption));
			assert!(app.interaction.overlays.viewer_open());
		}
		let at = (layout.drag.x + layout.drag.w / 2., 20.);
		move_to(&mut app, at);
		button(&mut app, MouseButton::Left, ElementState::Pressed);
		assert!(!app.interaction.overlays.viewer().unwrap().pressing());
		button(&mut app, MouseButton::Left, ElementState::Released);
		assert!(app.interaction.overlays.viewer_open());
		assert_eq!(actions.0.get(), usize::from(!layout.native_buttons));
	}
}

#[test]
fn caption_taps_do_not_reach_covered_controls_or_activate_after_a_drag() {
	use crate::{app::frame::Caption, settings::WindowBorder};
	use markview_platform::event::Touch;
	for style in [
		WindowBorder::Macos,
		WindowBorder::Windows,
		WindowBorder::Breeze,
	] {
		for viewer in [false, true] {
			let mut app = image_reader("![](a.png)", "a.png", false);
			app.frame.border = style;
			if viewer {
				open(&mut app);
			}
			let exit = CaptionLoop::default();
			let send = |app: &mut App<StubProxy>, phase, at: (f32, f32)| {
				app.handle_window_event(
					&exit,
					WindowId::from_raw(0),
					WindowEvent::Touch(Touch {
						device_id: DeviceId::from_raw(0),
						id: 1,
						phase,
						force: None,
						location: PhysicalPosition::new(
							f64::from(at.0),
							f64::from(at.1),
						),
					}),
				);
			};
			let layout = app.frame_layout();
			if layout.native_buttons {
				continue;
			}
			for (caption, rect) in layout.captions() {
				let at = (rect.x + rect.w / 2., rect.y + rect.h / 2.);
				let before = exit.0.get();
				let before_actions = exit.1.borrow().len();
				send(&mut app, TouchPhase::Started, at);
				assert_eq!(app.frame.pressed, Some(caption));
				send(&mut app, TouchPhase::Cancelled, at);
				assert!(app.frame.pressed.is_none());
				assert_eq!(exit.0.get(), before);
				assert_eq!(exit.1.borrow().len(), before_actions);
				send(&mut app, TouchPhase::Started, at);
				send(&mut app, TouchPhase::Moved, (at.0, at.1 + 40.));
				send(&mut app, TouchPhase::Ended, at);
				assert_eq!(exit.0.get(), before);
				assert_eq!(exit.1.borrow().len(), before_actions);
				send(&mut app, TouchPhase::Started, at);
				send(&mut app, TouchPhase::Ended, at);
				assert_eq!(exit.1.borrow().len(), before_actions + 1);
				assert_eq!(exit.1.borrow().last(), Some(&caption));
				assert_eq!(
					exit.0.get(),
					before + usize::from(caption == Caption::Close)
				);
				assert!(!app.interaction.panel_open());
				assert_eq!(app.interaction.overlays.viewer_open(), viewer);
				assert!(app.frame.pressed.is_none());
			}
		}
	}
}

#[test]
fn touch_window_drags_start_on_contact_and_never_pan_the_reader_or_viewer() {
	if !markview_platform::client_resize() {
		return;
	}
	use crate::settings::WindowBorder;
	use markview_platform::event::Touch;
	use winit::window::ResizeDirection;
	#[derive(Default)]
	struct DragLoop(std::cell::RefCell<Vec<Option<ResizeDirection>>>);
	impl Loop for DragLoop {
		fn exit(&self) {
			panic!("a window drag must not close the app");
		}
		fn window_drag(
			&self,
			_: Option<&dyn winit::window::Window>,
			direction: Option<ResizeDirection>,
		) {
			self.0.borrow_mut().push(direction);
		}
	}
	for style in [
		WindowBorder::Breeze,
		WindowBorder::Windows,
		WindowBorder::Macos,
	] {
		for viewer in [false, true] {
			let mut app = image_reader("![](a.png)", "a.png", false);
			app.frame.border = style;
			if viewer {
				open(&mut app);
			}
			let actions = DragLoop::default();
			let send = |app: &mut App<StubProxy>, id, phase, at: (f32, f32)| {
				app.handle_window_event(
					&actions,
					WindowId::from_raw(0),
					WindowEvent::Touch(Touch {
						device_id: DeviceId::from_raw(0),
						id,
						phase,
						force: None,
						location: PhysicalPosition::new(
							f64::from(at.0),
							f64::from(at.1),
						),
					}),
				);
			};
			let layout = app.frame_layout();
			let offset = app.readers.session.scrolling.offset;
			let tab_scroll = app.tab_strip.scroll.offset();
			for (at, direction) in [
				((layout.drag.x + layout.drag.w / 2.0, 20.0), None),
				((layout.tabs.x + layout.tabs.w / 2.0, 20.0), None),
				((1.0, 1.0), Some(ResizeDirection::NorthWest)),
				(
					(layout.width - 1.0, layout.height - 1.0),
					Some(ResizeDirection::SouthEast),
				),
			] {
				let before = actions.0.borrow().len();
				send(&mut app, 1, TouchPhase::Started, at);
				assert_eq!(actions.0.borrow().len(), before + 1);
				assert_eq!(actions.0.borrow().last(), Some(&direction));
				assert!(app.gestures.suppress_mouse());
				send(&mut app, 1, TouchPhase::Moved, (600.0, 300.0));
				send(&mut app, 2, TouchPhase::Started, (1.0, 1.0));
				assert_eq!(actions.0.borrow().len(), before + 1);
				send(&mut app, 2, TouchPhase::Cancelled, (1.0, 1.0));
				send(&mut app, 1, TouchPhase::Ended, at);
				assert_eq!(app.readers.session.scrolling.offset, offset);
				assert_eq!(app.tab_strip.scroll.offset(), tab_scroll);
				assert_eq!(app.interaction.overlays.viewer_open(), viewer);
				assert!(
					app.interaction
						.overlays
						.viewer()
						.is_none_or(|viewer| viewer.pan() == (0.0, 0.0))
				);
				assert!(app.frame.pressed.is_none());
			}
			let before = actions.0.borrow().len();
			send(&mut app, 1, TouchPhase::Started, (600.0, 300.0));
			send(&mut app, 2, TouchPhase::Started, (1.0, 1.0));
			assert_eq!(actions.0.borrow().len(), before);
			send(&mut app, 2, TouchPhase::Cancelled, (1.0, 1.0));
			send(&mut app, 1, TouchPhase::Cancelled, (600.0, 300.0));
		}
	}
}

#[test]
fn loaded_images_without_selectable_text_open_on_click() {
	let code = "graph TD\nA-->B\n";
	for (source, src) in [
		("![](a.png)".to_owned(), "a.png".to_owned()),
		(
			format!("```mermaid\n{code}```"),
			format!(
				"diagram:mermaid:{:x}",
				crate::document::fingerprint(&code)
			),
		),
	] {
		let mut app = image_reader(&source, &src, true);
		assert!(app.text_at_cursor().is_none());
		open(&mut app);
		assert_eq!(app.interaction.overlays.viewer().unwrap().src(), src);
	}
	let mut app =
		image_reader("[![](a.png)](#target)\n\n# Target", "a.png", true);
	let at = app.interaction.pointer.cursor();
	physical_click(&mut app, at);
	assert!(
		!app.interaction.overlays.viewer_open(),
		"an image link keeps its action"
	);
}

#[test]
fn reopening_an_svg_keeps_its_initial_size() {
	for (source, src) in [
		("![](a.svg)", "a.svg"),
		("```mermaid\ngraph TD\nA-->B\n```", "diagram:mermaid:test"),
	] {
		let mut app =
			image_reader_like(source, src, true, true, (400, 200), (200, 100));
		open(&mut app);
		let (initial, _) = viewer_image(&mut app);
		event(
			&mut app,
			WindowEvent::MouseWheel {
				device_id: DeviceId::from_raw(0),
				delta: MouseScrollDelta::LineDelta(0., 4.),
				phase: TouchPhase::Moved,
			},
		);
		let (zoomed, _) = viewer_image(&mut app);
		assert!(zoomed.w > initial.w);

		let (width, height) =
			markview_layout::image::raster_size(zoomed.w, zoomed.h);
		let images = &mut app.readers.session.display.snapshot.images;
		images.entries.get_mut(src).unwrap().version = 2;
		images.pixels.insert(
			src.into(),
			2,
			Arc::new(Pixels {
				width,
				height,
				rgba: vec![255; width as usize * height as usize * 4].into(),
			}),
		);
		assert_eq!(viewer_image(&mut app), (zoomed, 2));
		app.key_pressed(&Key::Named(NamedKey::Escape));
		open(&mut app);
		assert_eq!(viewer_image(&mut app), (initial, 2), "{src}");
		assert_eq!((initial.w, initial.h), (400., 200.), "{src}");
	}
}

#[test]
fn touch_taps_open_and_close_images_without_taking_image_links() {
	let mut app = image_reader("![](a.png)", "a.png", true);
	let at = app.interaction.pointer.cursor();
	touch(&mut app, 1, TouchPhase::Started, at);
	touch(&mut app, 1, TouchPhase::Ended, at);
	assert!(app.interaction.overlays.viewer_open());
	touch(&mut app, 1, TouchPhase::Started, (600.0, 400.0));
	touch(&mut app, 1, TouchPhase::Ended, (600.0, 400.0));
	assert!(!app.interaction.overlays.viewer_open());

	let mut app =
		image_reader("[![](a.png)](#target)\n\n# Target", "a.png", true);
	let at = app.interaction.pointer.cursor();
	touch(&mut app, 1, TouchPhase::Started, at);
	touch(&mut app, 1, TouchPhase::Ended, at);
	assert!(!app.interaction.overlays.viewer_open());
}

#[test]
fn touch_pinch_zooms_about_its_midpoint_without_closing_on_release() {
	let mut app = image_reader("![](a.png)", "a.png", true);
	open(&mut app);
	let before = viewer_image(&mut app).0;
	touch(&mut app, 1, TouchPhase::Started, (550.0, 400.0));
	touch(&mut app, 2, TouchPhase::Started, (650.0, 400.0));
	touch(&mut app, 2, TouchPhase::Moved, (950.0, 400.0));
	let after = viewer_image(&mut app).0;
	assert!((after.w - before.w * 4.0).abs() < 0.01);
	assert!((after.h - before.h * 4.0).abs() < 0.01);
	let covered =
		((600.0 - before.x) / before.w, (400.0 - before.y) / before.h);
	let now = ((750.0 - after.x) / after.w, (400.0 - after.y) / after.h);
	assert!((covered.0 - now.0).abs() < 0.01);
	assert!((covered.1 - now.1).abs() < 0.01);

	touch(&mut app, 2, TouchPhase::Moved, (750.0, 400.0));
	assert!((viewer_image(&mut app).0.w - before.w * 2.0).abs() < 0.01);
	touch(&mut app, 2, TouchPhase::Ended, (750.0, 400.0));
	touch(&mut app, 1, TouchPhase::Ended, (550.0, 400.0));
	assert!(app.interaction.overlays.viewer_open());
	touch(&mut app, 1, TouchPhase::Started, (600.0, 400.0));
	touch(&mut app, 1, TouchPhase::Ended, (600.0, 400.0));
	assert!(!app.interaction.overlays.viewer_open());
}

#[test]
fn trackpad_pinch_zooms_images_and_mermaid_about_the_pointer() {
	for (source, src, svg) in [
		("![](a.png)", "a.png", false),
		(
			"```mermaid\ngraph TD\nA-->B\n```",
			"diagram:mermaid:test",
			true,
		),
	] {
		let mut app =
			image_reader_like(source, src, true, svg, (1024, 512), (256, 128));
		open(&mut app);
		let before = viewer_image(&mut app).0;
		let (x, y) = (650., 430.);
		move_to(&mut app, (x, y));
		trackpad_pinch(&mut app, TouchPhase::Started, 0.);
		trackpad_pinch(&mut app, TouchPhase::Moved, 1.);
		trackpad_pinch(&mut app, TouchPhase::Moved, 1.);
		let zoomed = viewer_image(&mut app).0;
		assert_eq!((zoomed.w, zoomed.h), (before.w * 4., before.h * 4.));
		assert_eq!(
			(x - zoomed.x, y - zoomed.y),
			((x - before.x) * 4., (y - before.y) * 4.)
		);
		trackpad_pinch(&mut app, TouchPhase::Moved, -0.5);
		assert_eq!(viewer_image(&mut app).0.w, before.w * 2.);
		trackpad_pinch(&mut app, TouchPhase::Ended, -0.5);
		assert_eq!(viewer_image(&mut app).0, before);
	}
}

#[test]
fn windows_pinch_zooms_the_viewer_without_scrolling_the_document() {
	use crate::app::dm::Pinch;
	use markview_platform::dm::{Batch, Status::*, Transform};

	let source = format!("![](a.png)\n\n{}", "Filler.\n\n".repeat(80));
	let mut app = image_reader_like(
		&source,
		"a.png",
		true,
		false,
		(1024, 512),
		(256, 128),
	);
	open(&mut app);
	let before = viewer_image(&mut app).0;
	move_to(&mut app, (650., 430.));
	let mut pinch = Pinch::default();
	for (statuses, zoom, ratio) in [
		(vec![Ready, Disabled, Ready, Running], 2., 2.),
		(vec![Ready], 4., 4.),
		(vec![Running, Ready], 0.25, 1.),
	] {
		let batch = Batch {
			statuses,
			transform: Some(Transform {
				translation: (0., -80.),
				zoom,
			}),
			scale: 2.,
		};
		let event = pinch.update(batch, app.pointer_owns_input()).unwrap();
		assert!(app.viewer_event(&event));
		let rect = viewer_image(&mut app).0;
		assert_eq!(rect.w, before.w * ratio);
		assert_eq!(650. - rect.x, (650. - before.x) * ratio);
		assert_eq!(430. - rect.y, (430. - before.y) * ratio);
		assert_eq!(app.readers.session.scrolling.offset, 0.);
	}
}

#[test]
fn trackpad_pinch_only_zooms_an_open_viewer() {
	let source = format!("![](a.png)\n\n{}", "Filler.\n\n".repeat(80));
	let mut app = image_reader(&source, "a.png", true);
	let layout = app.readers.session.display.snapshot.blocks[0]
		.layout
		.clone();
	trackpad_pinch(&mut app, TouchPhase::Started, 0.);
	trackpad_pinch(&mut app, TouchPhase::Moved, 1.);
	trackpad_pinch(&mut app, TouchPhase::Ended, 0.);
	assert!(!app.interaction.overlays.viewer_open());
	assert_eq!(app.readers.session.scrolling.offset, 0.);
	assert!(Arc::ptr_eq(
		&app.readers.session.display.snapshot.blocks[0].layout,
		&layout
	));

	open(&mut app);
	let before = viewer_image(&mut app).0;
	event(
		&mut app,
		WindowEvent::CursorLeft {
			device_id: DeviceId::from_raw(0),
		},
	);
	trackpad_pinch(&mut app, TouchPhase::Started, 0.);
	trackpad_pinch(&mut app, TouchPhase::Moved, 3.);
	let zoomed = viewer_image(&mut app).0;
	assert_eq!((zoomed.w, zoomed.h), (before.w * 4., before.h * 4.));
	assert_eq!(
		(zoomed.x + zoomed.w / 2., zoomed.y + zoomed.h / 2.),
		(600., 400.)
	);
	trackpad_pinch(&mut app, TouchPhase::Moved, f64::NAN);
	trackpad_pinch(&mut app, TouchPhase::Cancelled, -0.5);
	assert_eq!(viewer_image(&mut app).0, zoomed);
}

#[test]
fn wheel_zoom_ignores_larger_vector_rasters() {
	let mut app = image_reader_like(
		"![](a.png)",
		"a.png",
		true,
		true,
		(400, 200),
		(800, 400),
	);
	open(&mut app);
	let before = viewer_image(&mut app).0;
	assert_eq!((before.w, before.h), (400., 200.));

	let factor = (0.2f32 * 7.).exp();
	event(
		&mut app,
		WindowEvent::MouseWheel {
			device_id: DeviceId::from_raw(0),
			delta: MouseScrollDelta::LineDelta(0., 7.),
			phase: TouchPhase::Moved,
		},
	);
	let zoomed = viewer_image(&mut app).0;
	assert!((zoomed.w - before.w * factor).abs() < 0.01);
	assert!((zoomed.h - before.h * factor).abs() < 0.01);

	// The page asked for a sharper raster after the zoom. It must not feed
	// back into the viewer's fitted size.
	app.readers.session.display.snapshot.images.entries.insert(
		"a.png".into(),
		ImageInfo {
			loading: false,
			version: 2,
			size: Some((400, 200)),
			error: None,
			svg: true,
		},
	);
	app.readers.session.display.snapshot.images.pixels.insert(
		"a.png".into(),
		2,
		Arc::new(Pixels {
			width: 1600,
			height: 800,
			rgba: vec![255; 1600 * 800 * 4].into(),
		}),
	);
	let stable = viewer_image(&mut app).0;
	assert_eq!((stable.w, stable.h), (zoomed.w, zoomed.h));

	event(
		&mut app,
		WindowEvent::MouseWheel {
			device_id: DeviceId::from_raw(0),
			delta: MouseScrollDelta::LineDelta(0., -7.),
			phase: TouchPhase::Moved,
		},
	);
	let restored = viewer_image(&mut app).0;
	assert!((restored.w - before.w).abs() < 0.01);
	assert!((restored.h - before.h).abs() < 0.01);
}

#[test]
fn touch_pinch_ignores_larger_vector_rasters() {
	let mut app = image_reader_like(
		"![](a.png)",
		"a.png",
		true,
		true,
		(400, 200),
		(800, 400),
	);
	open(&mut app);
	let before = viewer_image(&mut app).0;
	assert_eq!((before.w, before.h), (400., 200.));
	touch(&mut app, 1, TouchPhase::Started, (550.0, 400.0));
	touch(&mut app, 2, TouchPhase::Started, (650.0, 400.0));
	touch(&mut app, 2, TouchPhase::Moved, (950.0, 400.0));
	let zoomed = viewer_image(&mut app).0;
	assert!((zoomed.w - before.w * 4.0).abs() < 0.01);
	assert!((zoomed.h - before.h * 4.0).abs() < 0.01);

	app.readers.session.display.snapshot.images.entries.insert(
		"a.png".into(),
		ImageInfo {
			loading: false,
			version: 2,
			size: Some((400, 200)),
			error: None,
			svg: true,
		},
	);
	app.readers.session.display.snapshot.images.pixels.insert(
		"a.png".into(),
		2,
		Arc::new(Pixels {
			width: 3200,
			height: 1600,
			rgba: vec![255; 3200 * 1600 * 4].into(),
		}),
	);
	let stable = viewer_image(&mut app).0;
	assert_eq!((stable.w, stable.h), (zoomed.w, zoomed.h));

	// Pinching back to the opening distance restores the opening size.
	touch(&mut app, 2, TouchPhase::Moved, (650.0, 400.0));
	let restored = viewer_image(&mut app).0;
	assert!((restored.w - before.w).abs() < 0.01);
	assert!((restored.h - before.h).abs() < 0.01);
	touch(&mut app, 2, TouchPhase::Ended, (650.0, 400.0));
	touch(&mut app, 1, TouchPhase::Ended, (550.0, 400.0));
	assert!(app.interaction.overlays.viewer_open());
}

#[test]
fn failed_images_neither_open_nor_keep_the_viewer() {
	let failed = || ImageInfo {
		loading: false,
		version: 1,
		size: Some((400, 400)),
		error: Some("Cannot open image".into()),
		svg: false,
	};
	let mut app = image_reader("![](a.png)", "a.png", false);
	app.readers
		.session
		.display
		.snapshot
		.images
		.entries
		.insert("a.png".into(), failed());
	let at = app.interaction.pointer.cursor();
	physical_click(&mut app, at);
	assert!(!app.interaction.overlays.viewer_open());

	// A failure that lands while the viewer is up closes it.
	let mut app = image_reader("![](a.png)", "a.png", false);
	open(&mut app);
	app.readers
		.session
		.display
		.snapshot
		.images
		.entries
		.insert("a.png".into(), failed());
	move_to(&mut app, (1., 1.));
	assert!(!app.interaction.overlays.viewer_open());
}

#[test]
fn an_image_press_that_drags_or_loses_focus_does_not_open() {
	let mut app = image_reader("![](a.png)", "a.png", true);
	let at = app.interaction.pointer.cursor();
	button(&mut app, MouseButton::Left, ElementState::Pressed);
	move_to(&mut app, (at.0 + 20., at.1));
	move_to(&mut app, at);
	button(&mut app, MouseButton::Left, ElementState::Released);
	assert!(!app.interaction.overlays.viewer_open());
	button(&mut app, MouseButton::Left, ElementState::Pressed);
	event(&mut app, WindowEvent::Focused(false));
	button(&mut app, MouseButton::Left, ElementState::Released);
	assert!(!app.interaction.overlays.viewer_open());
	button(&mut app, MouseButton::Left, ElementState::Pressed);
	app.show_panel(crate::state::PanelPage::Settings(
		crate::state::PanelTab::Generic,
	));
	button(&mut app, MouseButton::Left, ElementState::Released);
	assert!(!app.interaction.overlays.viewer_open());
	app.show_panel(crate::state::PanelPage::Closed);
	open(&mut app);
}

#[test]
fn viewer_captures_search_input_and_middle_clicks() {
	let mut app = image_reader("![](a.png)", "a.png", false);
	let snapshot = app.readers.session.display.snapshot.clone();
	app.readers
		.open(PathBuf::from("/tmp/viewer.md"), Instant::now());
	app.readers.session.display.snapshot = snapshot;
	app.readers.session.search.open = true;
	app.readers
		.session
		.search
		.input
		.set_text(&mut app.ui, "query");
	open(&mut app);
	let rect = app.search_input_rect();
	move_to(&mut app, (rect.x + 10., rect.y + rect.h / 2.));
	button(&mut app, MouseButton::Left, ElementState::Pressed);
	assert!(app.interaction.overlays.viewer().unwrap().grabbing());
	assert_ne!(
		app.interaction.widgets.focus,
		Some(
			crate::state::Command::Chrome(
				crate::state::ChromeCommand::FocusInput(
					crate::state::TextField::Search
				)
			)
			.widget_id()
		)
	);
	event(&mut app, WindowEvent::Ime(Ime::Commit("changed".into())));
	assert_eq!(app.readers.session.search.input.text(), "query");
	let tab = app.tab_layout().rects[0];
	move_to(&mut app, (tab.x + tab.w / 2., tab.y + tab.h / 2.));
	assert!(app.tab_at_cursor().is_some());
	button(&mut app, MouseButton::Middle, ElementState::Pressed);
	assert_eq!(app.readers.entries().len(), 1);
	assert!(app.interaction.overlays.viewer_open());
	let scroll = app.readers.session.scrolling.offset;
	app.dispatch_key(&StubLoop, &Key::Named(NamedKey::PageDown), None, false);
	assert_eq!(app.readers.session.scrolling.offset, scroll);
	assert!(!app.readers.session.scroll_animating());
	app.interaction.overlays.modal.send(Message::Open(
		crate::app::modal::Modal::OpenLocal {
			path: PathBuf::from("/tmp/viewer.bin"),
			dir: PathBuf::from("/tmp"),
			document_dir: None,
		},
	));
	app.dispatch_key(&StubLoop, &Key::Named(NamedKey::Escape), None, false);
	assert!(!app.interaction.overlays.viewer_open());
	assert!(app.readers.session.search.open);
	assert!(
		app.interaction.overlays.modal_open(),
		"Escape only closes the viewer"
	);
}

#[test]
fn viewer_drag_stays_a_drag_after_returning_to_the_press_point() {
	let mut app = image_reader("![](a.png)", "a.png", false);
	open(&mut app);
	let at = app.interaction.pointer.cursor();
	button(&mut app, MouseButton::Left, ElementState::Pressed);
	move_to(&mut app, (at.0 + 20., at.1));
	move_to(&mut app, (at.0 + 1., at.1));
	button(&mut app, MouseButton::Left, ElementState::Released);
	assert!(app.interaction.overlays.viewer_open());
	button(&mut app, MouseButton::Left, ElementState::Pressed);
	button(&mut app, MouseButton::Left, ElementState::Released);
	assert!(
		!app.interaction.overlays.viewer_open(),
		"the next click closes"
	);
}

#[test]
fn viewer_focus_loss_cancels_the_drag_and_ignores_an_orphan_release() {
	let mut app = image_reader("![](a.png)", "a.png", false);
	open(&mut app);
	event(
		&mut app,
		WindowEvent::MouseWheel {
			device_id: DeviceId::from_raw(0),
			delta: MouseScrollDelta::LineDelta(0., 20.),
			phase: TouchPhase::Moved,
		},
	);
	button(&mut app, MouseButton::Left, ElementState::Pressed);
	event(&mut app, WindowEvent::Focused(false));
	let viewer = app.interaction.overlays.viewer().unwrap();
	assert!(!viewer.grabbing() && !viewer.pressing());
	let pan = viewer.pan();
	event(&mut app, WindowEvent::Focused(true));
	move_to(&mut app, (800., 500.));
	assert_eq!(app.interaction.overlays.viewer().unwrap().pan(), pan);
	button(&mut app, MouseButton::Left, ElementState::Released);
	assert!(app.interaction.overlays.viewer_open());
}

#[test]
fn cancelling_touch_gestures_releases_the_viewer_drag() {
	let mut app = image_reader("![](a.png)", "a.png", false);
	open(&mut app);
	touch(&mut app, 1, TouchPhase::Started, (600.0, 400.0));
	touch(&mut app, 1, TouchPhase::Moved, (650.0, 400.0));
	assert!(app.interaction.overlays.viewer().unwrap().grabbing());
	app.cancel_gestures();
	let viewer = app.interaction.overlays.viewer().unwrap();
	assert!(!viewer.grabbing() && !viewer.pressing());
	let pan = viewer.pan();
	touch(&mut app, 1, TouchPhase::Ended, (650.0, 400.0));
	app.gestures.allow_mouse();
	move_to(&mut app, (800.0, 500.0));
	assert_eq!(app.interaction.overlays.viewer().unwrap().pan(), pan);
	assert!(app.interaction.overlays.viewer_open());
}

#[test]
fn decoding_refreshes_the_viewer_dimensions_and_texture_version() {
	for layout in [
		crate::settings::WindowBorder::Macos,
		crate::settings::WindowBorder::Windows,
		crate::settings::WindowBorder::Breeze,
	] {
		let mut app = image_reader("![](a.png)", "a.png", false);
		app.frame.border = layout;
		open(&mut app);
		let (placeholder, _) = viewer_image(&mut app);
		assert_ne!(placeholder.w, placeholder.h);
		app.readers.session.display.snapshot.images.pixels.insert(
			"a.png".into(),
			2,
			Arc::new(Pixels {
				width: 400,
				height: 400,
				rgba: vec![255; 400 * 400 * 4].into(),
			}),
		);
		app.readers.session.display.snapshot.images.entries.insert(
			"a.png".into(),
			ImageInfo {
				loading: false,
				version: 2,
				size: Some((400, 400)),
				error: None,
				svg: false,
			},
		);
		let (rect, version) = viewer_image(&mut app);
		assert_eq!((rect.w, rect.h), (400., 400.));
		assert_eq!(version, 2);
	}
}

#[test]
fn svg_metadata_sets_the_fit_before_the_raster_arrives() {
	let mut app = image_reader("![](a.svg)", "a.svg", false);
	open(&mut app);
	let (placeholder, _) = viewer_image(&mut app);
	app.readers.session.display.snapshot.images.entries.insert(
		"a.svg".into(),
		ImageInfo {
			loading: true,
			version: 1,
			size: Some((400, 200)),
			error: None,
			svg: true,
		},
	);
	let (fit, _) = viewer_image(&mut app);
	assert_ne!(fit, placeholder);
	assert_eq!((fit.w, fit.h), (400., 200.));

	let images = &mut app.readers.session.display.snapshot.images;
	let info = images.entries.get_mut("a.svg").unwrap();
	info.loading = false;
	info.version = 2;
	images.pixels.insert(
		"a.svg".into(),
		2,
		Arc::new(Pixels {
			width: 800,
			height: 400,
			rgba: vec![255; 800 * 400 * 4].into(),
		}),
	);
	assert_eq!(viewer_image(&mut app), (fit, 2));
}

#[test]
fn an_svg_preserves_the_clicked_occurrences_explicit_dimensions() {
	let src = "a.svg";
	let mut app = image_reader_like(
		r#"<img src="a.svg" width="100" height="200">

<img src="a.svg" width="300" height="100">"#,
		src,
		true,
		true,
		(400, 200),
		(800, 400),
	);
	open(&mut app);
	let (first, _) = viewer_image(&mut app);
	assert_eq!((first.w, first.h), (100., 200.));

	app.key_pressed(&Key::Named(NamedKey::Escape));
	move_to_image(&mut app, 1);
	open(&mut app);
	let (second, _) = viewer_image(&mut app);
	assert_eq!((second.w, second.h), (300., 100.));
}

#[test]
fn a_downsampled_page_raster_still_opens_at_the_intrinsic_size() {
	let mut app = image_reader("![](a.png)", "a.png", false);
	open(&mut app);
	app.readers.session.display.snapshot.images.entries.insert(
		"a.png".into(),
		ImageInfo {
			loading: false,
			version: 2,
			size: Some((400, 200)),
			error: None,
			svg: false,
		},
	);
	app.readers.session.display.snapshot.images.pixels.insert(
		"a.png".into(),
		2,
		Arc::new(Pixels {
			width: 100,
			height: 50,
			rgba: vec![255; 100 * 50 * 4].into(),
		}),
	);
	let (rect, version) = viewer_image(&mut app);
	assert_eq!((rect.w, rect.h), (400., 200.));
	assert_eq!(version, 2);
}

#[test]
fn a_touchpad_stream_pans_nothing_while_the_viewer_is_open() {
	let source = format!("![](a.png)\n\n{}", "Filler.\n\n".repeat(80));
	let mut app = image_reader(&source, "a.png", true);
	open(&mut app);
	// A Direct Manipulation stream bypasses the wheel the viewer zooms by,
	// so the pixel surfaces owe it nothing: the page behind the viewer
	// holds still.
	app.trackpad_scroll(0.0, -40.0, TouchPhase::Started, Inertia::Native);
	app.trackpad_scroll(0.0, -60.0, TouchPhase::Moved, Inertia::Native);
	assert_eq!(app.readers.session.scrolling.offset, 0.0);
	// With the viewer gone, the page pans again.
	app.key_pressed(&Key::Named(NamedKey::Escape));
	assert!(!app.interaction.overlays.viewer_open());
	app.trackpad_scroll(0.0, -40.0, TouchPhase::Started, Inertia::Native);
	app.trackpad_scroll(0.0, -60.0, TouchPhase::Moved, Inertia::Native);
	assert!(app.readers.session.scrolling.offset > 0.0);
}
