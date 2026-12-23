use super::*;
use markview_interaction::{Point, ViewInput};
use markview_layout::{image::ImageInfo, scene::LinkTarget};
use winit::keyboard::{Key, ModifiersState, NamedKey};

fn note_app(source: &str) -> App<Proxy> {
	let (mut app, _events) = app();
	let reader = picture_reader(
		source,
		760.0,
		ImageInfo {
			size: Some((64, 64)),
			..Default::default()
		},
	);
	app.readers.session.accept(reader, app.viewport(), None);
	hover_note(&mut app);
	app
}

pub(super) fn reference_point(app: &App<Proxy>) -> Point {
	let anchor = app
		.readers
		.session
		.display
		.snapshot
		.blocks
		.iter()
		.find_map(|block| {
			block.links().find_map(|(link, mut rect)| {
				if !matches!(link.target, LinkTarget::FootnoteDefinition(_)) {
					return None;
				}
				rect.y += block.y;
				Some(app.view_geometry().window_rect(rect))
			})
		})
		.unwrap();
	Point::new(anchor.x + anchor.w / 2.0, anchor.y + anchor.h / 2.0)
}

pub(super) fn hover_note(app: &mut App<Proxy>) {
	let point = reference_point(app);
	app.interaction.pointer.move_to((point.x, point.y));
	let now = Instant::now();
	app.hover_preview(now);
	finish_footnote(app, now);
	assert!(app.preview.floating().is_some());
}

fn click(app: &mut App<Proxy>, point: Point) {
	app.interaction.pointer.move_to((point.x, point.y));
	app.pointer_pressed();
	app.pointer_released();
}
fn content_point(app: &App<Proxy>) -> Point {
	let body = app.preview.floating().unwrap().body();
	Point::new(body.x + body.w / 2.0, body.y + 5.0)
}

fn render_popup_scene(
	renderer: &mut crate::render::Renderer,
	scene: &crate::render::DocumentScene<'_>,
) -> anyhow::Result<image::RgbaImage> {
	let view = crate::render::View {
		width: 1200,
		height: 800,
		scale: 1.0,
		scroll: 0.0,
		left: 0.0,
		top: 0.0,
		bottom: 0.0,
		theme: crate::render::Theme::Light,
		horizontal: &Default::default(),
		selection: None,
		revision: 0,
		right: 0.0,
		hovered_link: None,
		held_overflow: None,
	};
	crate::test_support::render_goldens::capture_scenes(
		renderer,
		&LayoutSnapshot::default(),
		&view,
		&[],
		std::slice::from_ref(scene),
	)
}

#[test]
fn a_fitted_preview_keeps_its_final_wide_formula_clear_of_the_scrollbar()
-> anyhow::Result<()> {
	use crate::render::{Renderer, Theme};

	let app = note_app(
		"Read[^n].\n\n[^n]:\n\n    $$\n    \\rule{40em}{1em}\n    $$\n",
	);
	let floating = app.preview.floating().unwrap();
	let document = floating.view();
	assert_eq!(document.max_scroll(), 0.0);
	assert_eq!(floating.snapshot.math_errors, 0);
	assert!(
		floating
			.snapshot
			.blocks
			.iter()
			.any(|block| !block.layout.overflow.is_empty())
	);
	let mut scene = floating.scene(floating.body(), Theme::Light);
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	renderer.set_stylesheet(app.preferences.values.stylesheet.clone());
	let interactive = render_popup_scene(&mut renderer, &scene)?;
	scene.interaction = None;
	let static_scene = render_popup_scene(&mut renderer, &scene)?;
	assert!(
		static_scene.pixels().any(|pixel| pixel[0] < 90),
		"visible formula stroke"
	);
	assert!(
		static_scene
			.pixels()
			.zip(interactive.pixels())
			.all(|(plain, active)| plain[0] >= 90 || plain == active),
		"the sticky bar must leave the formula stroke visible"
	);
	Ok(())
}

#[test]
fn the_painted_footnote_thumb_remains_draggable_during_theme_reflow()
-> anyhow::Result<()> {
	use crate::render::{Renderer, Theme};
	use markview_layout::style::Stylesheet;
	use std::sync::Arc;

	let mut app = note_app(
		"Read[^n].\n\n[^n]:\n\n    $$\n    \\rule{40em}{60em}\n    $$\n",
	);
	let original = app.preview.floating().unwrap().snapshot.presentation_key;
	let mut stylesheet = (*app.preferences.values.stylesheet).clone();
	stylesheet.merge(&Stylesheet::parse(
		"format_version=4\nversion=1\n[[rule]]\nwhen=['scrollbar']\nthumb='#FF00FF'\nthumb_hover='#FF00FF'\noverflow_thickness=32",
	)?);
	app.preferences.values.stylesheet = Arc::new(stylesheet);
	app.refresh_open_preview();
	let floating = app.preview.floating().expect("old note remains displayed");
	assert_eq!(floating.snapshot.presentation_key, original);
	let body = floating.body();
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	renderer.set_stylesheet(app.preferences.values.stylesheet.clone());
	let frame =
		render_popup_scene(&mut renderer, &floating.scene(body, Theme::Light))?;
	let view = floating.view();
	let (block, overflow) = floating
		.snapshot
		.blocks
		.iter()
		.enumerate()
		.find_map(|(block, placed)| {
			(!placed.layout.overflow.is_empty()).then_some((block, 0))
		})
		.expect("wide footnote");
	let thumb = view.window_rect(
		view.context
			.overflow_bar(
				block,
				overflow,
				markview_layout::scene::ScrollbarMetrics::OVERFLOW,
			)
			.unwrap()
			.thumb,
	);
	let x = (thumb.x + thumb.w / 2.0).ceil() as u32;
	let y = (body.y.ceil() as u32..(body.y + body.h).floor() as u32)
		.find(|&y| frame.get_pixel(x, y).0 == [255, 0, 255, 255])
		.expect("the sticky thumb is visible");
	let point = Point::new(x as f32 + 0.5, y as f32 + 0.5);
	assert!(app.preview_input(ViewInput::Press {
		point,
		modifiers: Default::default(),
		at: Instant::now(),
	}));
	app.preview_input(ViewInput::Move(Point::new(point.x + 40.0, point.y)));
	let floating = app.preview.floating().unwrap();
	assert!(
		floating.state.held_overflow().is_some(),
		"the painted thumb must capture a press"
	);
	assert!(floating.horizontal.values().any(|offset| *offset > 0.0));
	Ok(())
}

#[test]
fn an_open_preview_repaints_a_thinner_thumb_within_the_same_gutter()
-> anyhow::Result<()> {
	use crate::render::{Renderer, Theme};
	use markview_layout::style::Stylesheet;
	use std::sync::Arc;

	let app = note_app(
		"Read[^n].\n\n[^n]:\n\n    $$\n    \\rule{40em}{60em}\n    $$\n",
	);
	let floating = app.preview.floating().unwrap();
	let body = floating.body();
	let scene = floating.scene(body, Theme::Light);
	let current = scene.interaction.unwrap().overflow_metrics.thickness;
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	for thickness in [current, 4.0] {
		let stylesheet = Stylesheet::parse(&format!(
			"format_version=4\nversion=1\n[[rule]]\nwhen=['scrollbar']\nthumb='#FF00FF'\noverflow_thickness={thickness}",
		))?;
		renderer.set_stylesheet(Arc::new(stylesheet));
		let frame = render_popup_scene(&mut renderer, &scene)?;
		let rows = frame
			.rows()
			.filter(|row| {
				row.clone().any(|pixel| pixel.0 == [255, 0, 255, 255])
			})
			.count();
		assert_eq!(
			rows, thickness as usize,
			"the displayed preview uses the paint-only edit"
		);
	}
	Ok(())
}

#[test]
fn a_fractional_preview_only_paints_draggable_scrollbars() -> anyhow::Result<()>
{
	use crate::render::{Renderer, Theme};
	use markview_layout::style::Stylesheet;
	use std::sync::Arc;

	let app = note_app(
		"Read[^n].\n\n[^n]:\n\n    $$\n    \\rule{40em}{60em}\n    $$\n",
	);
	let note = &app.preview.floating().unwrap().snapshot;
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	renderer.set_stylesheet(Arc::new(Stylesheet::parse(
		"format_version=4\nversion=1\n[[rule]]\nwhen=['scrollbar']\nthumb='#FF00FF'\nthumb_hover='#FF00FF'",
	)?));
	let mut cases = Vec::new();
	for height in [7.75, 8.0, 15.75, 16.0, 80.55] {
		let mut view =
			super::super::super::document_view::FloatingDocument::picker(
				note.clone(),
				crate::layout::Rect {
					x: 40.0,
					y: 40.0,
					w: note.width,
					h: height,
				},
				Default::default(),
			);
		view.scroll.jump_to(100.0);
		assert_eq!(view.body().h, height);
		assert!(
			view.snapshot
				.blocks
				.iter()
				.any(|block| !block.layout.overflow.is_empty())
		);
		let body = view.body();
		let scene = view.scene(body, Theme::Light);
		let frame = render_popup_scene(&mut renderer, &scene)?;
		let thumb = (body.y as u32..(body.y + height).floor() as u32)
			.flat_map(|y| {
				(body.x as u32..(body.x + body.w) as u32).map(move |x| (x, y))
			})
			.find(|&(x, y)| frame.get_pixel(x, y).0 == [255, 0, 255, 255]);
		let Some((x, y)) = thumb else { continue };
		let point = Point::new(x as f32 + 0.5, y as f32 + 0.5);
		view.input(ViewInput::Press {
			point,
			modifiers: Default::default(),
			at: Instant::now(),
		});
		view.input(ViewInput::Move(Point::new(point.x + 40.0, point.y)));
		cases.push((
			height,
			view.state.held_overflow().is_some()
				&& view.horizontal.values().any(|offset| *offset > 0.0),
		));
	}
	assert!(
		cases.contains(&(16.0, true)),
		"regular preview control: {cases:?}"
	);
	assert!(
		cases.iter().all(|&(_, dragged)| dragged),
		"visible thumbs: {cases:?}"
	);
	Ok(())
}

#[test]
fn popup_cursor_and_hover_survive_frame_refreshes_over_background_content() {
	use markview_interaction::Cursor;
	use winit::cursor::CursorIcon;
	let source = format!(
		"Main[^n]. {}\n\n[^n]: Note prose with a [popup link](https://popup.test).\n",
		"[Background link](https://background.test) background prose. "
			.repeat(100)
	);
	let mut app = note_app(&source);
	for (popup, background, expected) in [
		(Cursor::Text, Cursor::Pointer, CursorIcon::Text),
		(Cursor::Pointer, Cursor::Text, CursorIcon::Pointer),
		(Cursor::Default, Cursor::Pointer, CursorIcon::Default),
	] {
		let floating = app.preview.floating().unwrap();
		let rect = floating.rect;
		let point = (rect.y.ceil() as i32..(rect.y + rect.h) as i32)
			.step_by(2)
			.find_map(|y| {
				(rect.x.ceil() as i32..(rect.x + rect.w) as i32)
					.step_by(2)
					.map(|x| Point::new(x as f32, y as f32))
					.find(|point| {
						floating.view().hover(*point, false).cursor == popup
							&& app
								.document_interaction()
								.hover(*point, false, true)
								.cursor
								== background
					})
			})
			.expect(
				"the popup and background must offer contrasting cursor targets",
			);
		let background_hover =
			app.document_interaction().hover(point, false, true);
		app.interaction
			.pointer
			.set_hover(background_hover.link, background_hover.image_title);
		app.pointer_moved(winit::dpi::PhysicalPosition::new(
			point.x as f64,
			point.y as f64,
		));
		for frame in 0..3 {
			app.advance_animations(Instant::now(), Duration::from_millis(16));
			assert_eq!(app.refresh_hover(), expected, "frame {frame}");
			assert_eq!(
				app.preview.floating().unwrap().state.hover.cursor,
				popup
			);
			assert!(app.interaction.pointer.hover().is_none());
			assert!(app.interaction.pointer.hover_image().is_none());
			assert!(app.interaction.pointer.hover_control().is_none());
		}
	}
	let point = reference_point(&app);
	app.pointer_moved(winit::dpi::PhysicalPosition::new(
		point.x as f64,
		point.y as f64,
	));
	assert_eq!(app.refresh_hover(), CursorIcon::Pointer);
	assert!(app.interaction.pointer.hover().is_some());
}

#[test]
fn captured_popup_keeps_cursor_ownership_outside_its_bounds() {
	use winit::cursor::CursorIcon;
	let source = format!("Main[^n].\n\n[^n]: {}\n", "Long note. ".repeat(300));
	let mut app = note_app(&source);
	let bar = app.preview.floating().unwrap().scrollbar().unwrap();
	let point = Point::new(bar.thumb.x + 2.0, bar.thumb.y + 2.0);
	app.interaction.pointer.move_to((point.x, point.y));
	app.pointer_pressed();
	assert!(app.preview_captured());
	assert_eq!(app.refresh_hover(), CursorIcon::Default);
	let point = reference_point(&app);
	app.pointer_moved(winit::dpi::PhysicalPosition::new(
		point.x as f64,
		point.y as f64,
	));
	assert!(
		app.document_interaction()
			.hover(point, false, true)
			.link
			.is_some()
	);
	app.advance_animations(Instant::now(), Duration::from_millis(16));
	assert_eq!(app.refresh_hover(), CursorIcon::Default);
	assert!(app.interaction.pointer.hover().is_none());
	app.pointer_released();
	assert!(!app.preview_captured());
	assert_eq!(app.refresh_hover(), CursorIcon::Pointer);
}

#[test]
fn focused_popup_select_all_copies_only_the_note_and_escape_closes_it() {
	let mut app = note_app("Main prose[^n].\n\n[^n]: Note **content**.\n");
	let main_selection = app
		.readers
		.session
		.display
		.snapshot
		.select_all(app.readers.session.accepted_revision);
	app.interaction.selection = main_selection;
	let point = content_point(&app);
	click(&mut app, point);
	app.interaction
		.pointer
		.set_modifiers(ModifiersState::CONTROL);
	assert!(app.preview_key(&Key::Character("a".into())));
	assert_eq!(app.selected_text().as_deref(), Some("Note content."));
	assert_eq!(app.interaction.selection, main_selection);
	app.interaction.pointer.move_to((700.0, 400.0));
	assert!(!app.hover_preview(Instant::now()));
	assert!(app.preview.open().is_some());
	assert!(app.preview_key(&Key::Named(NamedKey::Escape)));
	assert!(app.preview.open().is_none());
	assert!(app.selected_text().unwrap().contains("Main prose"));
}

#[test]
fn outside_click_closes_popup_and_unfocused_hover_still_dismisses() {
	let mut app = note_app("Main[^n].\n\n[^n]: Short note.\n");
	app.interaction.pointer.move_to((700.0, 400.0));
	assert!(app.hover_preview(Instant::now()));
	assert!(app.preview.open().is_none());
	let mut app = note_app("Main[^n].\n\n[^n]: Short note.\n");
	let point = content_point(&app);
	click(&mut app, point);
	click(&mut app, Point::new(700.0, 400.0));
	assert!(app.preview.open().is_none());
}

#[test]
fn scrollbar_drag_and_keyboard_scrolling_leave_the_main_page_in_place() {
	let source = format!(
		"Main[^n].\n\n[^n]: {}\n",
		"A long note with words to wrap. ".repeat(200)
	);
	let mut app = note_app(&source);
	let floating = app.preview.floating().unwrap();
	let bar = floating.scrollbar().unwrap();
	assert_eq!(bar.track.y, floating.rect.y);
	assert_eq!(bar.track.h, floating.rect.h);
	assert_eq!(bar.track.x + bar.track.w, floating.rect.x + floating.rect.w);
	let page = app.readers.session.scrolling.offset;
	let point = Point::new(bar.thumb.x + bar.thumb.w / 2.0, bar.thumb.y + 2.0);
	app.interaction.pointer.move_to((point.x, point.y));
	app.pointer_pressed();
	assert!(app.preview_captured());
	app.preview_input(ViewInput::Move(Point::new(900.0, 900.0)));
	assert!(app.preview.floating().unwrap().scroll.offset() > 100.0);
	app.interaction.pointer.move_to((900.0, 900.0));
	app.pointer_released();
	assert!(!app.preview_captured());
	assert!(app.preview_key(&Key::Named(NamedKey::Home)));
	assert!(app.control_scroll_animating());
	app.advance_animations(
		Instant::now() + Duration::from_secs(1),
		Duration::ZERO,
	);
	assert_eq!(app.preview.floating().unwrap().scroll.offset(), 0.0);
	assert!(app.preview_key(&Key::Named(NamedKey::End)));
	app.advance_animations(
		Instant::now() + Duration::from_secs(1),
		Duration::ZERO,
	);
	assert!(app.preview.floating().unwrap().scroll.offset() > 100.0);
	assert_eq!(app.readers.session.scrolling.offset, page);
	assert!(app.interaction.selection.is_none());
}

#[test]
fn popup_images_use_the_existing_viewer_and_original_resource_identity() {
	let mut app = note_app("Main[^n].\n\n[^n]: ![Picture](picture.png)\n");
	let floating = app.preview.floating().unwrap();
	let (source, mut rect) = floating
		.snapshot
		.blocks
		.iter()
		.find_map(|block| {
			block.draws().find_map(|(_, draw, _)| match draw {
				Draw::Image { src, rect, .. } => {
					let mut rect = rect;
					rect.y += block.y;
					Some((src.to_owned(), rect))
				}
				_ => None,
			})
		})
		.unwrap();
	rect = floating.view().context.viewport.window_rect(rect);
	let body = floating.body();
	click(
		&mut app,
		Point::new(
			body.x + rect.x + rect.w / 2.0,
			body.y + rect.y + rect.h / 2.0,
		),
	);
	assert!(app.preview.open().is_none());
	assert_eq!(app.interaction.overlays.viewer().unwrap().src(), source);
}

#[test]
fn footnote_links_navigate_in_the_source_document_without_nested_previews() {
	let mut app = note_app(
		"Main[^one].\n\n[^one]: First note refers to [^two].\n\n[^two]: Second note.\n",
	);
	let floating = app.preview.floating().unwrap();
	let link = floating
		.snapshot
		.blocks
		.iter()
		.find_map(|block| {
			block.links().find_map(|(link, mut rect)| {
				if !matches!(link.target, LinkTarget::FootnoteDefinition(_)) {
					return None;
				}
				rect.y += block.y;
				Some(rect)
			})
		})
		.unwrap();
	let body = floating.body();
	let point = Point::new(
		body.x + link.x + link.w / 2.0,
		body.y + link.y + link.h / 2.0,
	);
	let original_target = app.preview.open().unwrap().target;
	app.interaction.pointer.move_to((point.x, point.y));
	app.preview_input(ViewInput::Move(point));
	app.hover_preview(Instant::now());
	app.preview_tick(Instant::now() + SHOW_DELAY);
	assert_eq!(app.preview.open().unwrap().target, original_target);
	click(&mut app, point);
	assert!(app.preview.open().is_none());
	assert!(matches!(
		app.readers
			.session
			.pending_anchor
			.as_ref()
			.map(|p| &p.target),
		Some(markview_document::AnchorId::FootnoteDefinition(_))
	));
}

#[test]
fn horizontal_input_over_popup_cannot_pan_the_page_below_it() {
	let source = format!(
		"Main[^n].\n\n[^n]: Code:\n\n    ```text\n    {}\n    ```\n",
		"wide ".repeat(150)
	);
	let mut app = note_app(&source);
	let floating = app.preview.floating().unwrap();
	let (block, overflow, rect) = floating
		.snapshot
		.blocks
		.iter()
		.enumerate()
		.find_map(|(index, block)| {
			block.layout.overflow.iter().enumerate().next().map(
				|(overflow, _)| {
					let mut rect = block.overflow_rect(overflow).unwrap();
					rect.y += block.y;
					(index, overflow, rect)
				},
			)
		})
		.unwrap();
	let body = floating.body();
	app.interaction
		.pointer
		.move_to((body.x + rect.x + 5.0, body.y + rect.y + 5.0));
	assert!(app.horizontal_by(100.0));
	assert_eq!(
		app.preview
			.floating()
			.unwrap()
			.horizontal
			.get(&(block, overflow)),
		Some(&100.0)
	);
	assert!(app.readers.session.display.horizontal.is_empty());
}

#[test]
fn interactive_popup_renders_selection_and_a_visible_scrollbar()
-> anyhow::Result<()> {
	let source = format!(
		"# Hover previews\n\nRead the supporting note[^n].\n\n{}\n\n[^n]: A **formatted** note with a [link](https://example.test).\n\n    - Select and copy text inside this popup.\n    - Scroll to read the rest of the note.\n\n    {}\n",
		"The page keeps its place while you read the note.\n\n".repeat(20),
		"Further explanation stays inside the floating document. ".repeat(40)
	);
	let (mut app, events) = app();
	let directory = crate::test_support::TestDir::new();
	let path = directory.path().join("hover-previews.md");
	std::fs::write(&path, source)?;
	load(&mut app, &events, path);
	hover_note(&mut app);
	let point = content_point(&app);
	click(&mut app, point);
	let floating = app
		.preview
		.open
		.as_mut()
		.unwrap()
		.floating
		.as_mut()
		.unwrap();
	floating.input(ViewInput::SelectAll);
	assert!(floating.scrollbar().is_some());
	let overlay = app.overlay();
	let scene = app
		.preview
		.scene(&app.readers, crate::render::Theme::Light)
		.unwrap();
	assert!(scene.interaction.unwrap().selection.is_some());
	let geometry = app.view_geometry();
	let frame = crate::render::View {
		width: geometry.width as u32,
		height: geometry.height as u32,
		scale: 1.0,
		left: geometry.left,
		top: geometry.top,
		bottom: geometry.bottom,
		scroll: geometry.scroll,
		theme: crate::render::Theme::Light,
		horizontal: &app.readers.session.display.horizontal,
		selection: None,
		revision: 0,
		right: 0.0,
		hovered_link: None,
		held_overflow: None,
	};
	let mut renderer = pollster::block_on(crate::render::Renderer::new(None))?;
	renderer.set_stylesheet(app.options().stylesheet);
	let texture = renderer.offscreen(frame.width, frame.height);
	let target = texture.create_view(&Default::default());
	renderer.render_document_scenes(
		&app.readers.session.display.snapshot,
		&frame,
		&overlay,
		std::slice::from_ref(&scene),
		&target,
	)?;
	let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
		.join("artifacts/preview");
	std::fs::create_dir_all(&directory)?;
	renderer.save_png(
		&texture,
		&directory.join("footnote-hover-interactive.png"),
	)?;
	let selected = renderer.read_pixels(&texture)?;
	let bar = app.preview.floating().unwrap().scrollbar().unwrap();
	let (_, thumb) = bar.bars();
	let pixel =
		((thumb.y as u32 + 3) * frame.width + thumb.x as u32 + 2) as usize * 4;
	let surface = app.preview.floating().unwrap().rect;
	let background =
		((surface.y as u32 + 2) * frame.width + surface.x as u32 + 2) as usize
			* 4;
	assert_ne!(
		&selected.rgba[pixel..pixel + 4],
		&selected.rgba[background..background + 4]
	);
	use markview_layout::style::{ColorField, Condition};
	let track_color = app
		.preferences
		.values
		.stylesheet
		.color(Condition::Scrollbar, ColorField::Track)
		.map(|c| (c * 255.0).round() as u8);
	let thumb_color = app
		.preferences
		.values
		.stylesheet
		.color(Condition::Scrollbar, ColorField::Thumb)
		.map(|c| (c * 255.0).round() as u8);
	let right = (surface.x + surface.w).floor() as u32 - 1;
	for (y, expected) in [
		(surface.y.ceil() as u32, thumb_color),
		((surface.y + surface.h).floor() as u32 - 1, track_color),
	] {
		let index = ((y * frame.width + right) * 4) as usize;
		assert_eq!(
			&selected.rgba[index..index + 4],
			&expected,
			"the track must fill the popup edge through both ends"
		);
	}
	Ok(())
}

#[test]
fn trackpad_streams_stay_on_the_popup_even_after_it_closes() {
	use crate::app::gestures::Inertia;
	use markview_platform::event::TouchPhase;
	let source =
		format!("Main[^n].\n\n[^n]: {}\n", "A long note. ".repeat(300));
	let mut app = note_app(&source);
	let point = content_point(&app);
	app.interaction.pointer.move_to((point.x, point.y));
	let page = app.readers.session.scrolling.offset;
	app.trackpad_scroll(0.0, -80.0, TouchPhase::Started, Inertia::Native);
	app.trackpad_scroll(0.0, -80.0, TouchPhase::Moved, Inertia::Native);
	assert!(app.preview.floating().unwrap().scroll.offset() >= 80.0);
	assert_eq!(app.readers.session.scrolling.offset, page);
	app.dismiss_preview();
	app.trackpad_scroll(0.0, -80.0, TouchPhase::Moved, Inertia::Native);
	app.trackpad_scroll(0.0, 0.0, TouchPhase::Ended, Inertia::Native);
	assert_eq!(app.readers.session.scrolling.offset, page);
}

#[test]
fn scrolling_refreshes_the_link_under_a_stationary_pointer() {
	let source = format!(
		"Main[^n].\n\n[^n]: [Link](https://example.test). {}\n",
		"More note text. ".repeat(300)
	);
	let mut app = note_app(&source);
	let floating = app.preview.floating().unwrap();
	let rect = floating
		.snapshot
		.blocks
		.iter()
		.find_map(|block| {
			block.links().find_map(|(link, mut rect)| {
				if !matches!(link.target, LinkTarget::Url(_)) {
					return None;
				}
				rect.y += block.y;
				Some(rect)
			})
		})
		.unwrap();
	let body = floating.body();
	let point = Point::new(
		body.x + rect.x + rect.w / 2.0,
		body.y + rect.y + rect.h / 2.0,
	);
	app.interaction.pointer.move_to((point.x, point.y));
	app.preview_input(ViewInput::Move(point));
	assert!(app.preview.floating().unwrap().state.hover.link.is_some());
	assert_eq!(app.refresh_hover(), winit::cursor::CursorIcon::Pointer);
	app.scroll_wheel(100.0, markview_interaction::WheelMode::Direct);
	assert!(app.preview.floating().unwrap().state.hover.link.is_none());
	assert_ne!(app.refresh_hover(), winit::cursor::CursorIcon::Pointer);
}

#[test]
fn popup_wheel_motion_uses_the_shared_frame_clock_and_dies_on_dismissal() {
	use markview_interaction::WheelMode;
	let source =
		format!("Main[^n].\n\n[^n]: {}\n", "A long note. ".repeat(300));
	for mode in [WheelMode::Detent, WheelMode::Packet] {
		let mut app = note_app(&source);
		let point = content_point(&app);
		app.interaction.pointer.move_to((point.x, point.y));
		let page = app.readers.session.scrolling.offset;
		let start = Instant::now();
		app.scroll_wheel(120.0, mode);
		assert_eq!(app.preview.floating().unwrap().scroll.offset(), 0.0);
		assert!(app.control_scroll_animating());
		assert!(app.advance_animations(
			start + Duration::from_millis(40),
			Duration::ZERO
		));
		let offset = app.preview.floating().unwrap().scroll.offset();
		assert!(offset > 0.0 && offset < 120.0);
		assert_eq!(app.readers.session.scrolling.offset, page);
		assert!(app.dismiss_preview());
		assert!(!app.control_scroll_animating());
		app.advance_animations(start + Duration::from_secs(2), Duration::ZERO);
		assert!(app.preview.open().is_none());
		assert_eq!(app.readers.session.scrolling.offset, page);
	}
}

#[test]
fn grabbing_the_popup_scrollbar_stops_its_wheel_animation_immediately() {
	let source =
		format!("Main[^n].\n\n[^n]: {}\n", "A long note. ".repeat(300));
	let mut app = note_app(&source);
	let point = content_point(&app);
	app.interaction.pointer.move_to((point.x, point.y));
	let start = Instant::now();
	app.scroll_wheel(120.0, markview_interaction::WheelMode::Detent);
	app.advance_animations(start + Duration::from_millis(40), Duration::ZERO);
	let bar = app.preview.floating().unwrap().scrollbar().unwrap();
	let point = Point::new(bar.thumb.x + bar.thumb.w / 2.0, bar.thumb.y + 2.0);
	app.interaction.pointer.move_to((point.x, point.y));
	app.pointer_pressed();
	assert!(app.preview_captured());
	assert!(!app.control_scroll_animating());
	let offset = app.preview.floating().unwrap().scroll.offset();
	app.advance_animations(start + Duration::from_secs(2), Duration::ZERO);
	assert_eq!(app.preview.floating().unwrap().scroll.offset(), offset);
}

#[test]
fn pressing_a_popup_link_stops_motion_and_preserves_its_activation() {
	use markview_interaction::WheelMode;
	let source = format!(
		"Main[^n].\n\n# Destination\n\n[^n]: A paragraph before the link.\n\n    Another paragraph before the link.\n\n    [Jump](#destination).\n\n    {}\n",
		"More note text. ".repeat(300)
	);
	let mut observations = Vec::new();
	for mode in [WheelMode::Direct, WheelMode::Detent, WheelMode::Packet] {
		let mut app = note_app(&source);
		let point = content_point(&app);
		let start = Instant::now();
		let delta = if mode == WheelMode::Direct {
			40.0
		} else {
			120.0
		};
		assert!(app.preview.scroll(
			(point.x, point.y),
			app.animations.scrolls.wheel(delta, start, mode)
		));
		// Press at a comparable offset while both animations still have travel.
		let elapsed = if mode == WheelMode::Packet { 12 } else { 40 };
		app.advance_animations(
			start + Duration::from_millis(elapsed),
			Duration::ZERO,
		);
		let floating = app.preview.floating().unwrap();
		assert_eq!(floating.scroll.animating(), mode != WheelMode::Direct);
		let before = floating.scroll.offset();
		let rect = floating
			.snapshot
			.blocks
			.iter()
			.find_map(|block| {
				block.links().find_map(|(link, mut rect)| {
					if !matches!(link.target, LinkTarget::Url(url) if url.as_ref() == "#destination")
					{
						return None;
					}
					rect.y += block.y;
					Some(rect)
				})
			})
			.unwrap();
		if mode != WheelMode::Direct {
			assert!(
				120.0 - before > rect.h,
				"unfinished travel must exceed the link height"
			);
		}
		let mut visible = rect;
		visible.y -= before;
		let rect = floating.view().window_rect(visible);
		let point = Point::new(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
		assert!(floating.body().contains(point.x, point.y));
		assert_eq!(
			floating.view().link(point),
			Some(LinkTarget::Url("#destination".into()))
		);
		app.interaction.pointer.move_to((point.x, point.y));
		app.pointer_pressed();
		assert!(app.preview_captured());
		app.advance_animations(
			start + Duration::from_millis(300),
			Duration::ZERO,
		);
		assert!(
			app.preview_captured(),
			"the held click must remain captured"
		);
		let after = app.preview.floating().unwrap().scroll.offset();
		app.pointer_released();
		let activated = matches!(app.readers.session.jump_origin.as_ref(), Some((markview_document::AnchorId::Fragment(anchor), _)) if anchor == "destination");
		println!(
			"{mode:?}: offset {before:.3} -> {after:.3}, activated={activated}"
		);
		observations.push((mode, before, after, activated));
	}
	for (mode, before, after, activated) in observations {
		assert_eq!(
			before, after,
			"{mode:?}: pressing popup content must stop its motion"
		);
		assert!(
			activated,
			"{mode:?}: a stationary click must activate its link"
		);
	}
}
