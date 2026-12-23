mod asynchronous;
mod folder;
mod golden;
mod handoff;
mod images;
mod interaction_tests;
mod links;
mod pictures;
mod profile;
mod sizes;
mod touch;
use super::*;
use crate::{
	app::{Event, SendEvent},
	cli::{LaunchOptions, Mode},
	settings::PreviewDelay,
};
use std::{path::PathBuf, sync::mpsc};

const SHOW_DELAY: Duration = Duration::from_millis(PreviewDelay::Medium as u64);

/// Captures the app's events so a test can feed layout results back.
#[derive(Clone)]
struct Proxy(mpsc::Sender<Event>);
impl SendEvent for Proxy {
	fn try_send(&self, event: Event) -> bool {
		self.0.send(event).is_ok()
	}
}

fn app() -> (App<Proxy>, mpsc::Receiver<Event>) {
	app_with_offline(true)
}

fn app_with_offline(offline: bool) -> (App<Proxy>, mpsc::Receiver<Event>) {
	let (tx, events) = mpsc::channel();
	let mut app = App::new(
		LaunchOptions {
			mode: Mode::Smoke,
			offline,
			width: 800,
			height: 600,
			options: crate::test_support::options(),
			..Default::default()
		},
		Proxy(tx),
	);
	app.preferences.values = Default::default();
	(app, events)
}

/// Opens a file and runs its layout results through the session.
fn load(app: &mut App<Proxy>, events: &mpsc::Receiver<Event>, path: PathBuf) {
	app.open(path);
	settle(app, events);
}
fn settle(app: &mut App<Proxy>, events: &mpsc::Receiver<Event>) {
	let deadline = Instant::now() + Duration::from_secs(10);
	while app.readers.session.layout_pending {
		let event = events
			.recv_timeout(deadline.saturating_duration_since(Instant::now()))
			.expect("the document did not render");
		accept_ready(app, event);
	}
}

fn accept_ready(app: &mut App<Proxy>, event: Event) {
	let Event::Ready(update) = event else {
		return;
	};
	if update.version == app.readers.session.version
		&& Some(&update.path) == app.readers.session.path.as_ref()
		&& let Some(result) = update.result
	{
		let reader = result.unwrap();
		let viewport = app.viewport();
		if app.readers.session.can_display(&reader, viewport) {
			app.readers.session.accept(reader, viewport, update.counts);
			app.readers.session.displayed_version = update.version;
			app.apply_anchor();
		}
	}
}

fn finish_footnote(app: &mut App<Proxy>, now: Instant) {
	app.preview_tick(now + PREPARE_DELAY);
	settle_preview(app, now, |_| true);
}

fn settle_preview(
	app: &mut App<Proxy>,
	now: Instant,
	ready: impl Fn(&Floating) -> bool,
) {
	let deadline = Instant::now() + Duration::from_secs(10);
	loop {
		assert!(Instant::now() < deadline, "the preview did not settle");
		app.preview_tick(now + SHOW_DELAY);
		if !app.preview.tracking()
			|| (app.preview.pending.as_ref().is_some_and(|p| p.presented)
				&& app.preview.floating().is_some_and(&ready))
		{
			return;
		}
		let completion = app
			.preview
			.worker
			.wait(deadline.saturating_duration_since(Instant::now()))
			.expect("the preview did not reach the expected state");
		app.preview.accept(completion);
	}
}

fn card(tab: u64) -> Open {
	Open {
		target: Target::Tab(tab),
		path: None,
		origins: navigation::Origins::default(),
		floating: None,
		card: Card {
			title: vec!["notes.md".into()],
			detail: "/tmp/notes.md".into(),
			body: true,
		},
	}
}

#[test]
fn an_open_preview_suppresses_tooltips_for_the_controls_behind_it() {
	let (mut app, _) = app();
	let now = Instant::now();
	let layout = app.ui_layout();
	let button = layout.buttons.iter().find(|b| b.icon.is_some()).unwrap();
	app.interaction.pointer.move_to((
		button.rect.x + button.rect.w / 2.,
		button.rect.y + button.rect.h / 2.,
	));
	app.update_tooltip(&layout, now);
	assert!(app.interaction.overlays.tooltip.hint.deadline().is_some());
	app.preview.show(card(7));
	app.update_tooltip(&layout, now + Duration::from_secs(1));
	assert!(app.interaction.overlays.tooltip.hint.visible().is_none());
	assert!(app.interaction.overlays.tooltip.hint.deadline().is_none());
}

fn picture_reader(
	source: &str,
	width: f32,
	info: markview_layout::image::ImageInfo,
) -> crate::worker::ReaderSnapshot {
	use markview_layout::image::{ImageSnapshot, ImageSource, ResourceRef};
	let document = crate::loaded::LoadedDocument::markdown(
		std::sync::Arc::new(markview_commonmark::parse(source)),
	);
	let mut images = ImageSnapshot::default();
	images.keys.insert(
		ImageSource::Resource(ResourceRef::document("picture.png")),
		"picture".into(),
	);
	images.entries.insert("picture".into(), info);
	let options = crate::layout::LayoutOptions {
		width,
		..crate::test_support::options()
	};
	crate::worker::ReaderSnapshot {
		layout: crate::layout::LayoutEngine::new()
			.layout_with_images(&document, &options, &images),
		document,
		blocked_images: Default::default(),
		content_version: 1,
		complete: true,
		parse_complete: true,
		remote_deferred: 0,
	}
}

#[test]
fn a_held_hover_opens_only_after_the_delay() {
	let mut preview = Preview::default();
	let now = Instant::now();
	assert!(!preview.tracking());
	assert_eq!(preview.due(now + SHOW_DELAY), None);

	assert!(!preview.hover(Some(Target::Tab(7)), now, SHOW_DELAY));
	assert!(preview.tracking());
	assert_eq!(preview.deadline(), Some(now + SHOW_DELAY));
	assert_eq!(preview.due(now), None);
	assert_eq!(
		preview.due(now + SHOW_DELAY - Duration::from_millis(1)),
		None
	);
	assert_eq!(preview.due(now + SHOW_DELAY), Some(Target::Tab(7)));

	preview.show(card(7));
	assert_eq!(preview.due(now + Duration::from_secs(1)), None);
	assert_eq!(preview.deadline(), None);
	assert_eq!(preview.open().map(|open| open.target), Some(Target::Tab(7)));
}

#[test]
fn crossing_targets_restarts_the_delay_and_clears_the_old_card() {
	let mut preview = Preview::default();
	let now = Instant::now();
	preview.hover(Some(Target::Tab(1)), now, SHOW_DELAY);
	preview.show(card(1));
	assert!(preview.open().is_some());

	// Moving to another target closes the card at once and holds the new delay.
	assert!(preview.hover(
		Some(Target::Tab(2)),
		now + Duration::from_millis(20),
		SHOW_DELAY
	));
	assert!(preview.open().is_none());
	let due = now + Duration::from_millis(20) + SHOW_DELAY;
	assert_eq!(preview.due(due - Duration::from_millis(1)), None);
	assert_eq!(preview.due(due), Some(Target::Tab(2)));

	// Motion inside the same target keeps the deadline even if the delay changes.
	preview.hover(
		Some(Target::Tab(2)),
		now + Duration::from_millis(60),
		Duration::ZERO,
	);
	assert_eq!(preview.deadline(), Some(due));
	preview.hover(Some(Target::Tab(3)), due, Duration::ZERO);
	assert_eq!(preview.due(due), Some(Target::Tab(3)));
}

#[test]
fn leaving_every_target_forgets_the_hover() {
	let mut preview = Preview::default();
	let now = Instant::now();
	preview.hover(Some(Target::Tab(3)), now, SHOW_DELAY);
	assert!(!preview.hover(None, now + Duration::from_millis(10), SHOW_DELAY));
	assert!(!preview.tracking());
	assert_eq!(preview.deadline(), None);

	preview.hover(Some(Target::Tab(3)), now, SHOW_DELAY);
	preview.show(card(3));
	assert!(preview.hover(None, now + Duration::from_millis(20), SHOW_DELAY));
	assert!(preview.open().is_none());
	assert!(!preview.tracking());
}

#[test]
fn the_chrome_body_rect_belongs_to_the_open_card() {
	let mut preview = Preview::default();
	let rect = Rect {
		x: 10.0,
		y: 40.0,
		w: 240.0,
		h: 150.0,
	};
	preview.set_body(Some(rect));
	assert_eq!(preview.body(), None);
	preview.hover(Some(Target::Tab(1)), Instant::now(), SHOW_DELAY);
	preview.show(card(1));
	assert_eq!(preview.body(), None);
	preview.set_body(Some(rect));
	assert_eq!(preview.body(), Some(rect));
	preview.dismiss();
	assert_eq!(preview.body(), None);
}

/// The application-level flow: a hovering pointer arms the delay, the tick
/// opens the card, and motion away closes it.
#[test]
fn a_resting_pointer_opens_the_card_after_the_delay() {
	let (mut app, _events) = app();
	let second = std::path::PathBuf::from("/tmp/second.md");
	app.readers
		.open(std::path::PathBuf::from("/tmp/first.md"), Instant::now());
	app.readers.open(second.clone(), Instant::now());
	let layout = app.tab_layout();
	let cursor = (layout.rects[0].x + 20.0, 20.0);
	app.interaction.pointer.move_to(cursor);
	let now = Instant::now();

	assert!(!app.hover_preview(now));
	assert!(app.preview.open().is_none());
	app.preview_tick(now + Duration::from_millis(50));
	assert!(app.preview.open().is_none());

	app.preview_tick(now + SHOW_DELAY);
	let open = app.preview.open().expect("the card did not open");
	assert_eq!(open.target, Target::Tab(app.readers.entries()[0].id));
	assert_eq!(open.card.title, ["first.md"]);
	assert!(open.card.detail.ends_with("first.md"));
	assert!(!open.card.body, "an unrendered tab must not reserve a body");

	// The chrome paints a card, and the preview never opens inside a panel.
	let draws = app.overlay();
	assert!(draws.iter().any(|draw| matches!(
		draw,
		crate::layout::Draw::Box {
			condition: markview_layout::style::Condition::TabPreview,
			radius: 0.0,
			..
		}
	)));
	app.interaction.panel = crate::state::PanelPage::Tabs;
	app.preview_tick(now + Duration::from_secs(1));
	assert!(app.preview.open().is_none());
	app.interaction.panel = crate::state::PanelPage::Closed;

	// Opening again and moving off the strip closes the card at once.
	app.interaction.pointer.move_to(cursor);
	app.hover_preview(now + Duration::from_secs(2));
	let at = now + Duration::from_secs(2) + SHOW_DELAY;
	app.preview_tick(at);
	assert!(app.preview.open().is_some());
	app.interaction.pointer.move_to((400.0, 300.0));
	assert!(app.hover_preview(at + Duration::from_millis(1)));
	assert!(app.preview.open().is_none());
}

/// The active page is already on screen, so its card only names it; another
/// tab's rendered page still gets a body.
#[test]
fn the_active_tab_opens_a_text_only_card() {
	use std::fs;

	let (mut app, events) = app();
	let dir = crate::test_support::TestDir::new();
	let first = dir.path().join("first.md");
	let second = dir.path().join("second.md");
	fs::write(&first, "# First\n\nReading paragraph.\n").unwrap();
	fs::write(&second, "# Second\n\nReading paragraph.\n").unwrap();
	load(&mut app, &events, first);
	load(&mut app, &events, second);
	assert!(!app.readers.session.display.snapshot.blocks.is_empty());
	assert!(
		!app.readers.entries()[0]
			.session
			.display
			.snapshot
			.blocks
			.is_empty()
	);

	// Hovering a tab inside a slot the open slide has not filled yet would
	// miss it, so read the strip at rest.
	app.tab_strip.stop_animation();
	let layout = app.tab_layout();
	let now = Instant::now();
	app.interaction
		.pointer
		.move_to((layout.rects[1].x + 5.0, 20.0));
	app.hover_preview(now);
	app.preview_tick(now + SHOW_DELAY);
	let open = app
		.preview
		.open()
		.expect("the active tab's card did not open");
	assert_eq!(open.target, Target::Tab(app.readers.entries()[1].id));
	assert!(!open.card.body, "the active tab must not render a body");
	assert_eq!(open.card.title, ["second.md"]);
	assert!(open.card.detail.ends_with("second.md"));
	app.overlay();
	assert_eq!(app.preview.body(), None);

	// The inactive tab still previews its rendered page.
	app.interaction
		.pointer
		.move_to((layout.rects[0].x + 5.0, 20.0));
	app.hover_preview(now + Duration::from_secs(1));
	app.preview_tick(now + Duration::from_secs(1) + SHOW_DELAY);
	let open = app
		.preview
		.open()
		.expect("the inactive tab's card did not open");
	assert_eq!(open.target, Target::Tab(app.readers.entries()[0].id));
	assert!(open.card.body);

	// Making that tab active ends the card describing it as a preview.
	app.select_tab(0);
	assert!(app.preview.open().is_none());
}

#[test]
fn an_idle_tab_keeps_its_page_preview_after_releasing_its_document() {
	let (mut app, events) = app();
	for kind in [
		PreviewKind::Footnote,
		PreviewKind::Folder,
		PreviewKind::Link,
	] {
		app.preferences
			.values
			.set_preview_size(kind, PreviewSize::Off);
	}
	let dir = crate::test_support::TestDir::new();
	let first = dir.path().join("first.md");
	let second = dir.path().join("second.md");
	std::fs::write(&first, "Reading paragraph.\n\n".repeat(300)).unwrap();
	std::fs::write(&second, "# Second\n").unwrap();
	load(&mut app, &events, first);
	let block = 80;
	app.readers.session.scrolling.offset =
		app.readers.session.display.snapshot.blocks[block].y + 5.0;
	app.readers
		.session
		.display
		.horizontal
		.insert((block, 0), 24.0);
	let original = app.readers.session.display.snapshot.clone();
	let scroll = app.readers.session.scrolling.offset;
	load(&mut app, &events, second);
	let layout = app.tab_layout();
	app.interaction
		.pointer
		.move_to((layout.rects[0].x + 5.0, 20.0));
	let now = Instant::now();
	app.hover_preview(now);
	app.preview_tick(now + SHOW_DELAY);
	assert!(app.preview.open().unwrap().card.body);

	// Releasing an idle tab must preserve both an open card and later hovers.
	for elapsed in [Duration::from_secs(21), Duration::from_secs(86_400)] {
		let at = now + elapsed;
		app.readers.release_inactive(at);
		let session = &app.readers.entries()[0].session;
		assert!(session.document.is_none());
		assert!(session.display.snapshot.blocks.is_empty());
		assert!(app.readers.session.document.is_some());
		app.overlay();
		let scene = app.preview.scene(&app.readers, Theme::Light).unwrap();
		assert_eq!(scene.scroll, scroll);
		assert_eq!(scene.snapshot.width, original.width);
		assert!(scene.snapshot.blocks.len() < original.blocks.len());
		let first = original.blocks.partition_point(|b| {
			b.y + b.height() < (scroll - app.viewport()).max(0.)
		});
		assert_eq!(scene.snapshot.blocks[0].id, original.blocks[first].id);
		assert_eq!(scene.horizontal.get(&(block - first, 0)), Some(&24.0));
		app.dismiss_preview();
		app.hover_preview(at);
		app.preview_tick(at + SHOW_DELAY);
		assert!(app.preview.open().unwrap().card.body);
	}

	// Activating the tab still reloads its full document at the saved position.
	app.select_tab(0);
	assert!(app.preview.open().is_none());
	assert!(app.readers.session.layout_pending);
	assert_eq!(app.readers.session.scrolling.offset, scroll);
	assert!(app.readers.entries()[0].preview.is_none());
	assert!(app.readers.session.display.cached_slice.is_some());
	let cached = &app.readers.session.display.snapshot;
	let local = cached
		.blocks
		.iter()
		.position(|b| b.id == original.blocks[block].id)
		.unwrap();
	assert!(std::sync::Arc::ptr_eq(
		&cached.blocks[local].layout,
		&original.blocks[block].layout
	));
	let counts = app.readers.session.counts;
	app.scroll_by(30.0);
	settle(&mut app, &events);
	assert!(app.readers.session.display.cached_slice.is_none());
	assert!(app.readers.session.saved_reading.is_none());
	assert!(
		(app.readers.session.scrolling.offset - scroll - 30.0).abs() < 0.01
	);
	assert_eq!(app.readers.session.counts, counts);
}

#[test]
fn scrolling_beyond_the_slice_and_switching_again_preserves_the_new_position() {
	let (mut app, events) = app();
	let dir = crate::test_support::TestDir::new();
	let first = dir.path().join("first.md");
	let second = dir.path().join("second.md");
	std::fs::write(&first, "Repeated paragraph.\n\n".repeat(300)).unwrap();
	std::fs::write(&second, "# Second\n").unwrap();
	load(&mut app, &events, first);
	app.readers.session.scrolling.offset =
		app.readers.session.display.snapshot.blocks[80].y;
	load(&mut app, &events, second);
	app.readers
		.release_inactive(Instant::now() + Duration::from_secs(21));
	app.select_tab(0);
	assert!(app.readers.session.display.cached_slice.is_some());
	app.scroll_by(app.viewport() * 4.0);
	let expected = app.readers.session.scrolling.offset;
	app.select_tab(1);
	assert!(app.readers.entries()[0].preview.is_none());
	app.select_tab(0);
	settle(&mut app, &events);
	assert!((app.readers.session.scrolling.offset - expected).abs() < 0.01);
}

#[test]
fn a_slice_tracks_repeated_blocks_when_an_earlier_image_changes_height() {
	use markview_layout::image::{
		ImageInfo, ImageSnapshot, ImageSource, ResourceRef,
	};
	let source = format!(
		"![Image](picture.png)\n\n{}",
		"Repeated paragraph.\n\n".repeat(300)
	);
	let layout = |height| {
		let document = crate::loaded::LoadedDocument::markdown(
			std::sync::Arc::new(markview_commonmark::parse(source.as_str())),
		);
		let mut images = ImageSnapshot::default();
		images.keys.insert(
			ImageSource::Resource(ResourceRef::document("picture.png")),
			"picture".into(),
		);
		images.entries.insert(
			"picture".into(),
			ImageInfo {
				size: Some((100, height)),
				..Default::default()
			},
		);
		crate::worker::ReaderSnapshot {
			layout: crate::layout::LayoutEngine::new().layout_with_images(
				&document,
				&crate::test_support::options(),
				&images,
			),
			document,
			blocked_images: Default::default(),
			content_version: 1,
			complete: true,
			parse_complete: true,
			remote_deferred: 0,
		}
	};
	let mut session = ReaderSession::default();
	session.accept(layout(100), 200., None);
	session.scrolling.offset = session.display.snapshot.blocks[80].y + 5.;
	let page = Page::capture(&session).unwrap();
	session.release_heavy();
	page.restore(&mut session);
	session.scroll_by(30., 200.);
	let rebuilt = layout(300);
	let expected = rebuilt.layout.blocks[80].y + 35.;
	assert!(session.can_display(&rebuilt, 200.));
	session.accept(rebuilt, 200., None);
	assert!((session.scrolling.offset - expected).abs() < 0.01);
}

#[test]
fn cached_image_loading_state_does_not_move_the_reading_position() {
	use markview_layout::image::ImageInfo;
	let source = format!(
		"# Heading\n\n![Image](picture.png)\n\n{}",
		"Following paragraph.\n\n".repeat(40)
	);
	for width in [371.42856, 760.] {
		for local in [1., 100.] {
			let mut session = ReaderSession::default();
			session.accept(
				picture_reader(
					&source,
					width,
					ImageInfo {
						loading: true,
						size: Some((512, 512)),
						..Default::default()
					},
				),
				200.,
				None,
			);
			let scroll = session.display.snapshot.blocks[1].y + local;
			session.scrolling.offset = scroll;
			let page = Page::capture(&session).unwrap();
			// Return before geometry is released, with no saved position to mask a shift.
			page.restore(&mut session);
			assert!(session.display.cached_slice.is_some());
			assert!(session.saved_reading.is_none());
			let ready = picture_reader(
				&source,
				width,
				ImageInfo {
					version: 1,
					size: Some((512, 512)),
					..Default::default()
				},
			);
			assert!(session.can_display(&ready, 200.));
			session.accept(ready, 200., None);
			assert!(
				(session.scrolling.offset - scroll).abs() < 0.01,
				"width={width}, local={local}: {scroll} -> {}",
				session.scrolling.offset
			);
		}
	}
}

#[test]
fn a_slice_follows_text_below_a_picture_resized_inside_one_block() {
	use markview_layout::image::{
		ImageInfo, ImageSnapshot, ImageSource, ResourceRef,
	};
	let lines = (0..30)
		.map(|i| format!("Target paragraph {i} below the picture."))
		.collect::<Vec<_>>()
		.join("\n>\n> ");
	let source = format!(
		"{}> ![Image](picture.png)\n>\n> {lines}\n\n{}",
		"Filler paragraph.\n\n".repeat(60),
		"Trailing paragraph.\n\n".repeat(20)
	);
	let layout = |height| {
		let document = crate::loaded::LoadedDocument::markdown(
			std::sync::Arc::new(markview_commonmark::parse(source.as_str())),
		);
		let mut images = ImageSnapshot::default();
		images.keys.insert(
			ImageSource::Resource(ResourceRef::document("picture.png")),
			"picture".into(),
		);
		images.entries.insert(
			"picture".into(),
			ImageInfo {
				loading: false,
				size: Some((100, height)),
				..Default::default()
			},
		);
		crate::worker::ReaderSnapshot {
			layout: crate::layout::LayoutEngine::new().layout_with_images(
				&document,
				&crate::test_support::options(),
				&images,
			),
			document,
			blocked_images: Default::default(),
			content_version: 1,
			complete: true,
			parse_complete: true,
			remote_deferred: 0,
		}
	};
	let mut session = ReaderSession::default();
	session.accept(layout(100), 200., None);
	let index = session
		.display
		.snapshot
		.blocks
		.iter()
		.position(|b| {
			b.layout
				.draws
				.iter()
				.any(|d| matches!(d, Draw::Image { .. }))
		})
		.unwrap();
	let block = &session.display.snapshot.blocks[index];
	let (node, cluster, rect) = block
		.clusters()
		.filter(|(node, _, _)| block.layout.text[*node].search_field.is_some())
		.max_by(|(_, _, a), (_, _, b)| a.y.total_cmp(&b.y))
		.unwrap();
	let scroll = block.y + rect.y;
	let start = cluster.range.start;
	assert!(
		scroll - block.y > 300.,
		"the picture sits above the anchored window"
	);
	session.scrolling.offset = scroll;
	let page = Page::capture(&session).unwrap();
	session.release_heavy();
	page.restore(&mut session);
	// A tab restored without a reading position relies on the cached slice.
	session.saved_reading = None;
	let rebuilt = layout(500);
	let after = &rebuilt.layout.blocks[index];
	let next = after.layout.text[node]
		.clusters
		.iter()
		.find(|c| c.range.start == start)
		.unwrap();
	let expected = after.y + after.rect(next.command, next.rect).unwrap().y;
	assert!(expected > scroll + 10., "the picture pushed the text down");
	assert!(session.can_display(&rebuilt, 200.));
	session.accept(rebuilt, 200., None);
	assert!((session.scrolling.offset - expected).abs() < 0.01);
}

#[test]
fn an_inactive_tab_pins_only_its_visible_image_pixels() {
	use markview_layout::image::{ImageInfo, ImageSnapshot, Pixels};
	use std::sync::Arc;

	let (mut app, _events) = app();
	let now = Instant::now();
	app.readers.open("/tmp/images.md".into(), now);
	let document = Arc::new(markview_commonmark::parse(format!(
		"![Visible](visible.png)\n\n{}![Offscreen](offscreen.png)\n",
		"Reading paragraph.\n\n".repeat(100),
	)));
	let mut images = ImageSnapshot {
		generation: 42,
		..Default::default()
	};
	let pixels = Arc::new(Pixels {
		width: 1,
		height: 1,
		rgba: Arc::from([0, 0, 0, 255]),
	});
	for alias in ["visible.png", "offscreen.png"] {
		images.keys.insert(
			markview_layout::image::ImageSource::Resource(
				markview_layout::image::ResourceRef::document(alias),
			),
			alias.into(),
		);
		images.entries.insert(
			alias.into(),
			ImageInfo {
				loading: false,
				version: 7,
				size: Some((1, 1)),
				error: None,
				svg: false,
			},
		);
		images.pixels.insert(alias.into(), 7, pixels.clone());
	}
	app.readers.session.display.snapshot = crate::layout::LayoutEngine::new()
		.layout_with_images(
			&document,
			&crate::test_support::options(),
			&images,
		);
	app.readers.session.document =
		Some(crate::loaded::LoadedDocument::markdown(document));
	app.readers.open("/tmp/second.md".into(), now);
	images.pixels.replace(Default::default());
	app.readers.release_inactive(now + Duration::from_secs(21));

	let page = app.readers.entries()[0].preview.as_ref().unwrap();
	assert_eq!(page.snapshot.images.generation, 42);
	assert_eq!(page.snapshot.images.entries.len(), 1);
	assert!(page.snapshot.images.entries.contains_key("visible.png"));
	assert!(Arc::ptr_eq(
		&page.snapshot.images.pixels.get("visible.png", 7).unwrap(),
		&pixels
	));
	assert!(
		page.snapshot
			.images
			.pixels
			.get("offscreen.png", 7)
			.is_none()
	);
	assert_eq!(Arc::strong_count(&pixels), 2);
}

#[test]
fn a_centered_picture_keeps_its_block_and_pixels_in_the_tab_preview() {
	use markview_layout::image::{ImageInfo, ImageSnapshot, Pixels};
	use std::sync::Arc;

	let document = Arc::new(markview_commonmark::parse("![](picture.png)"));
	let mut images = ImageSnapshot::default();
	images.keys.insert(
		markview_layout::image::ImageSource::Resource(
			markview_layout::image::ResourceRef::document("picture.png"),
		),
		"picture.png".into(),
	);
	images.entries.insert(
		"picture.png".into(),
		ImageInfo {
			loading: false,
			version: 1,
			size: Some((100, 140)),
			error: None,
			svg: false,
		},
	);
	images.pixels.insert(
		"picture.png".into(),
		1,
		Arc::new(Pixels {
			width: 1,
			height: 1,
			rgba: Arc::from([0, 0, 0, 255]),
		}),
	);
	let options = crate::layout::LayoutOptions {
		width: 400.0,
		viewport_height: 1000.0,
		..crate::test_support::options()
	};
	let snapshot = crate::layout::LayoutEngine::new()
		.layout_with_images(&document, &options, &images);
	assert!(snapshot.centered);

	let (mut app, _events) = app();
	let now = Instant::now();
	app.readers.open("/tmp/picture.md".into(), now);
	app.readers.session.display.snapshot = snapshot;
	app.readers.session.document =
		Some(crate::loaded::LoadedDocument::markdown(document));
	app.readers.open("/tmp/second.md".into(), now);
	app.readers.release_inactive(now + Duration::from_secs(21));

	let page = app.readers.entries()[0].preview.as_ref().unwrap();
	assert_eq!(page.snapshot.blocks.len(), 1);
	assert!(page.snapshot.images.pixels.get("picture.png", 1).is_some());
	assert!(!page.snapshot.images.decoded().is_empty());
}

#[test]
fn an_offscreen_pending_image_does_not_hold_back_a_restored_tab() {
	use markview_layout::image::{
		ImageInfo, ImageSnapshot, ImageSource, ResourceRef,
	};
	// Both pictures share one long quote block; only the first is visible.
	let source = format!(
		"> ![First](first.png)\n>\n{}> ![Second](second.png)\n",
		"> Paragraph.\n>\n".repeat(100)
	);
	let document = crate::loaded::LoadedDocument::markdown(
		std::sync::Arc::new(markview_commonmark::parse(source.as_str())),
	);
	let mut images = ImageSnapshot::default();
	for name in ["first.png", "second.png"] {
		images.keys.insert(
			ImageSource::Resource(ResourceRef::document(name)),
			name.into(),
		);
		images.entries.insert(
			name.into(),
			ImageInfo {
				loading: false,
				size: Some((10, 10)),
				..Default::default()
			},
		);
	}
	let reader = |images: &ImageSnapshot| crate::worker::ReaderSnapshot {
		layout: crate::layout::LayoutEngine::new().layout_with_images(
			&document,
			&crate::test_support::options(),
			images,
		),
		document: document.clone(),
		blocked_images: Default::default(),
		content_version: 1,
		complete: true,
		parse_complete: true,
		remote_deferred: 0,
	};
	let mut session = ReaderSession::default();
	session.accept(reader(&images), 200., None);
	session.scrolling.offset = 0.;
	let page = Page::capture(&session).unwrap();
	assert!(page.snapshot.images.entries.contains_key("first.png"));
	assert!(!page.snapshot.images.entries.contains_key("second.png"));
	// The tab returns before its full geometry is released.
	page.restore(&mut session);
	let mut pending = images.clone();
	pending.entries.insert(
		"second.png".into(),
		ImageInfo {
			loading: true,
			size: None,
			..Default::default()
		},
	);
	assert!(session.can_display(&reader(&pending), 200.));
	pending.entries.insert(
		"first.png".into(),
		ImageInfo {
			loading: true,
			size: None,
			..Default::default()
		},
	);
	assert!(!session.can_display(&reader(&pending), 200.));
}

#[test]
fn a_horizontally_offscreen_pending_image_does_not_hold_back_a_restored_tab() {
	use markview_layout::image::{
		ImageInfo, ImageSnapshot, ImageSource, ResourceRef,
	};
	let headers = vec!["ColumnLabel"; 20].join(" | ");
	let cells = (0..20)
		.map(|i| format!("![Image](image-{i}.png)"))
		.collect::<Vec<_>>()
		.join(" | ");
	let document = crate::loaded::LoadedDocument::markdown(
		std::sync::Arc::new(markview_commonmark::parse(format!(
			"# Images\n\n| {headers} |\n| {} |\n| {cells} |\n",
			vec!["---"; 20].join(" | ")
		))),
	);
	let mut images = ImageSnapshot::default();
	for i in 0..20 {
		let name = format!("image-{i}.png");
		images.keys.insert(
			ImageSource::Resource(ResourceRef::document(&name)),
			name.clone(),
		);
		images.entries.insert(
			name,
			ImageInfo {
				loading: false,
				size: Some((10, 10)),
				..Default::default()
			},
		);
	}
	let reader = |images: &ImageSnapshot| crate::worker::ReaderSnapshot {
		layout: crate::layout::LayoutEngine::new().layout_with_images(
			&document,
			&crate::test_support::options(),
			images,
		),
		document: document.clone(),
		blocked_images: Default::default(),
		content_version: 1,
		complete: true,
		parse_complete: true,
		remote_deferred: 0,
	};
	let mut session = ReaderSession::default();
	session.accept(reader(&images), 200., None);
	let table = session
		.display
		.snapshot
		.blocks
		.iter()
		.position(|b| !b.layout.overflow.is_empty())
		.unwrap();
	session.scrolling.offset = session.display.snapshot.blocks[table].y;
	let page = Page::capture(&session).unwrap();
	assert!(page.snapshot.images.entries.contains_key("image-0.png"));
	assert!(!page.snapshot.images.entries.contains_key("image-19.png"));
	// The tab returns before its full geometry is released.
	page.restore(&mut session);
	let mut pending = images.clone();
	pending.entries.insert(
		"image-19.png".into(),
		ImageInfo {
			loading: true,
			size: None,
			..Default::default()
		},
	);
	assert!(session.can_display(&reader(&pending), 200.));
	pending.entries.insert(
		"image-0.png".into(),
		ImageInfo {
			loading: true,
			size: None,
			..Default::default()
		},
	);
	assert!(!session.can_display(&reader(&pending), 200.));
}

#[test]
fn a_revived_tab_keeps_its_pinned_range_and_reading_position() {
	use markview_layout::image::{
		ImageInfo, ImageSnapshot, ImageSource, ResourceRef,
	};
	let source = format!(
		"{}![Image](picture.png)\n\n{}",
		"Paragraph.\n\n".repeat(100),
		"Tail.\n\n".repeat(100)
	);
	let document = crate::loaded::LoadedDocument::markdown(
		std::sync::Arc::new(markview_commonmark::parse(source.as_str())),
	);
	let mut images = ImageSnapshot::default();
	images.keys.insert(
		ImageSource::Resource(ResourceRef::document("picture.png")),
		"picture".into(),
	);
	images.entries.insert(
		"picture".into(),
		ImageInfo {
			loading: false,
			size: Some((100, 100)),
			..Default::default()
		},
	);
	let snapshot = crate::layout::LayoutEngine::new().layout_with_images(
		&document,
		&crate::test_support::options(),
		&images,
	);
	let reader = crate::worker::ReaderSnapshot {
		layout: snapshot,
		document,
		blocked_images: Default::default(),
		content_version: 1,
		complete: true,
		parse_complete: true,
		remote_deferred: 0,
	};
	let mut session = ReaderSession::default();
	session.accept(reader, 200., None);
	let image = session
		.display
		.snapshot
		.blocks
		.iter()
		.position(|b| {
			b.layout
				.draws
				.iter()
				.any(|draw| matches!(draw, Draw::Image { .. }))
		})
		.unwrap();
	session.scrolling.offset = session.display.snapshot.blocks[image].y;
	let page = Page::capture(&session).unwrap();
	let pinned = page.slice.range.clone();
	// The tab returns before its full geometry is released.
	page.restore(&mut session);
	let cached = session.display.cached_slice.as_ref().unwrap();
	assert_eq!(cached.range, pinned);
	assert!(pinned.end < session.display.snapshot.height);
	assert!(!cached.covers(
		session.display.snapshot.height - 200.,
		200.,
		session.display.snapshot.height
	));
	// Releasing the geometry still names the source text, not a pixel offset.
	session.release_heavy();
	assert!(session.saved_reading.is_some());
}

#[test]
fn discarding_a_cached_page_keeps_the_semantic_reading_position() {
	use markview_layout::image::{
		ImageInfo, ImageSnapshot, ImageSource, ResourceRef,
	};
	let source = format!(
		"{}![Image](picture.png)\n\nUNIQUE TARGET paragraph.\n\n{}",
		"Filler paragraph long enough to wrap on a narrow page.\n\n".repeat(80),
		"Tail.\n\n".repeat(20)
	);
	let layout = |width: f32| {
		let document = crate::loaded::LoadedDocument::markdown(
			std::sync::Arc::new(markview_commonmark::parse(source.as_str())),
		);
		let mut images = ImageSnapshot::default();
		images.keys.insert(
			ImageSource::Resource(ResourceRef::document("picture.png")),
			"picture".into(),
		);
		images.entries.insert(
			"picture".into(),
			ImageInfo {
				loading: false,
				size: Some((100, 100)),
				..Default::default()
			},
		);
		let options = crate::layout::LayoutOptions {
			width,
			..crate::test_support::options()
		};
		crate::worker::ReaderSnapshot {
			layout: crate::layout::LayoutEngine::new()
				.layout_with_images(&document, &options, &images),
			document,
			blocked_images: Default::default(),
			content_version: 1,
			complete: true,
			parse_complete: true,
			remote_deferred: 0,
		}
	};
	let mut session = ReaderSession::default();
	session.accept(layout(800.), 200., None);
	let target = session
		.display
		.snapshot
		.blocks
		.iter()
		.position(|b| {
			b.layout
				.text
				.iter()
				.any(|n| n.text.contains("UNIQUE TARGET"))
		})
		.unwrap();
	session.scrolling.offset = session.display.snapshot.blocks[target].y + 5.;
	let page = Page::capture(&session).unwrap();
	// The tab returns before its geometry is released, keeping its document.
	page.restore(&mut session);
	assert!(session.display.cached_slice.is_some());
	session.discard_cached_page();
	assert!(session.saved_reading.is_some());
	session.accept(layout(400.), 200., None);
	let index = session
		.display
		.snapshot
		.blocks
		.partition_point(|b| b.y <= session.scrolling.offset)
		.saturating_sub(1);
	assert!(
		session.display.snapshot.blocks[index]
			.layout
			.text
			.iter()
			.any(|n| n.text.contains("UNIQUE TARGET"))
	);
}

#[test]
fn discarding_a_cached_page_waits_for_a_fragment_anchor() {
	use markview_layout::image::ImageInfo;
	let source = format!(
		"# Target\n\n{}![Image](picture.png)\n\n{}",
		"Filler paragraph with enough words to wrap across a narrow reading column.\n\n".repeat(80),
		"Trailing paragraph keeps the complete document beyond the initial prefix.\n\n".repeat(400),
	);
	let reader = |width| {
		picture_reader(
			&source,
			width,
			ImageInfo {
				size: Some((100, 100)),
				..Default::default()
			},
		)
	};
	for released in [false, true] {
		let mut session = ReaderSession::default();
		session.accept(reader(800.), 200., None);
		session.scrolling.offset = session.display.snapshot.blocks[81].y + 1.;
		let page = Page::capture(&session).unwrap();
		if released {
			session.release_heavy();
		}
		page.restore(&mut session);
		// A queued link replaces the old reading position before activation.
		session.saved_reading = None;
		let anchor = markview_document::AnchorId::Fragment("target".into());
		session.pending_anchor = Some(crate::state::PendingAnchor {
			target: anchor.clone(),
			revision: None,
		});
		session.discard_cached_page();
		assert!(!session.snapshot_complete);
		assert!(session.resolve_anchor(200.).is_none());
		let complete = reader(400.);
		let expected = complete.layout.anchor_target_y(&anchor).unwrap();
		let mut prefix = complete.clone();
		let end = prefix
			.layout
			.blocks
			.partition_point(|b| b.y < session.scrolling.offset + 200.);
		assert!(
			end < 81,
			"the first prefix must precede the old reading position"
		);
		prefix.layout.blocks.truncate(end);
		let last = prefix.layout.blocks.last().unwrap();
		prefix.layout.height = last.y + last.height();
		prefix.complete = false;
		assert!(session.can_display(&prefix, 200.));
		session.accept(prefix, 200., None);
		assert_eq!(session.resolve_anchor(200.), Some(Ok(())));
		assert!((session.scrolling.offset - expected).abs() < 0.01);
		session.accept(complete, 200., None);
		assert!(
			(session.scrolling.offset - expected).abs() < 0.01,
			"released={released}: target={expected}, actual={}",
			session.scrolling.offset
		);
		assert!(session.saved_reading.is_none());
	}
}

#[test]
fn overflowing_table_previews_pin_only_images_in_the_scrolled_clip() {
	use markview_layout::image::{ImageInfo, ImageSnapshot, Pixels};
	use std::sync::Arc;

	let headers = (0..20).map(|_| "Column").collect::<Vec<_>>().join(" | ");
	let cells = (0..20)
		.map(|i| format!("![Image](image-{i}.png)"))
		.collect::<Vec<_>>()
		.join(" | ");
	let document = Arc::new(markview_commonmark::parse(format!(
		"# Images\n\n{}| {headers} |\n| {} |\n| {cells} |\n\n{}",
		"Filler paragraph.\n\n".repeat(80),
		vec!["---"; 20].join(" | "),
		"Tail paragraph.\n\n".repeat(40)
	)));
	let mut images = ImageSnapshot::default();
	for i in 0..20 {
		let alias = format!("image-{i}.png");
		images.keys.insert(
			markview_layout::image::ImageSource::Resource(
				markview_layout::image::ResourceRef::document(alias.clone()),
			),
			alias.clone(),
		);
		images.entries.insert(
			alias.clone(),
			ImageInfo {
				loading: false,
				version: 1,
				size: Some((100, 100)),
				error: None,
				svg: false,
			},
		);
		images.pixels.insert(
			alias,
			1,
			Arc::new(Pixels {
				width: 1,
				height: 1,
				rgba: Arc::from([0, 0, 0, 255]),
			}),
		);
	}
	let options = crate::layout::LayoutOptions {
		width: 760.0,
		..crate::test_support::options()
	};
	let snapshot = crate::layout::LayoutEngine::new()
		.layout_with_images(&document, &options, &images);
	let (table_index, table) = snapshot
		.blocks
		.iter()
		.enumerate()
		.find(|(_, block)| !block.layout.overflow.is_empty())
		.unwrap();
	let overflow = &table.layout.overflow[0];
	assert!(overflow.content_width > overflow.rect.w * 2.0);
	for offset in [0.0, overflow.content_width - overflow.rect.w] {
		let (mut app, _events) = app();
		let now = Instant::now();
		app.readers.open("/tmp/table.md".into(), now);
		let reader = crate::worker::ReaderSnapshot {
			layout: snapshot.clone(),
			document: crate::loaded::LoadedDocument::markdown(document.clone()),
			blocked_images: Default::default(),
			content_version: 1,
			complete: true,
			parse_complete: true,
			remote_deferred: 0,
		};
		app.readers.session.accept(reader.clone(), 200., None);
		app.readers.session.scrolling.offset = table.y;
		app.readers
			.session
			.display
			.horizontal
			.insert((table_index, 0), offset);
		app.readers.open("/tmp/second.md".into(), now);
		app.readers.release_inactive(now + Duration::from_secs(21));
		let page = app.readers.entries()[0].preview.as_ref().unwrap();
		let retained = page.snapshot.images.decoded();
		let left = overflow.rect.x + offset;
		let right = left + overflow.rect.w;
		let visible: HashSet<_> = table
			.layout
			.draws
			.iter()
			.filter_map(|draw| match draw {
				Draw::Image { src, rect, .. }
					if rect.x < right && rect.x + rect.w > left =>
				{
					Some(src)
				}
				_ => None,
			})
			.collect();
		assert_eq!(retained.keys().cloned().collect::<HashSet<_>>(), visible);
		assert_eq!(page.snapshot.images.entries.len(), retained.len());
		assert_eq!(retained.contains_key("image-0.png"), offset == 0.0);
		assert_eq!(retained.contains_key("image-19.png"), offset != 0.0);

		// Restoring the slice and then the full layout keeps the table's offset.
		assert!(page.slice.first > 0);
		assert!(app.readers.select(0, now));
		let session = &mut app.readers.session;
		let first = session.display.cached_slice.as_ref().unwrap().first;
		assert_eq!(session.display.viewport, 200.);
		assert_eq!(
			session.display.horizontal[&(table_index - first, 0)],
			offset
		);
		assert!(session.can_display(&reader, 200.));
		session.accept(reader, 200., None);
		assert!(session.display.cached_slice.is_none());
		assert_eq!(session.display.horizontal[&(table_index, 0)], offset);
		assert!((session.scrolling.offset - table.y).abs() < 0.01);
	}
}

#[test]
fn ineffective_tab_scrolling_keeps_the_preview_and_hover_deadline() {
	for (tabs, at_end, delta) in [
		(2, false, -200.0),
		(2, false, 200.0),
		(30, false, -200.0),
		(30, true, 200.0),
		(30, false, 0.0),
	] {
		let (mut app, _events) = app();
		let now = Instant::now();
		for index in 0..tabs {
			app.readers.open(
				PathBuf::from(format!("/tmp/scroll-tab-{index}.md")),
				now,
			);
		}
		let layout = app.tab_layout();
		app.tab_strip.scroll.set_max(layout.max_scroll);
		let offset = if at_end { layout.max_scroll } else { 0.0 };
		app.tab_strip.scroll.jump_to(offset);
		app.interaction
			.pointer
			.move_to((layout.viewport.x + 20.0, 20.0));
		app.hover_preview(now);
		let deadline = app.preview.deadline().expect("hover is armed");
		assert!(app.scroll_tabs(app.animations.scrolls.wheel(
			delta,
			Instant::now(),
			markview_interaction::WheelMode::Detent
		)));
		assert_eq!(app.preview.deadline(), Some(deadline));

		app.preview_tick(deadline);
		let target = app.preview.open().expect("the card did not open").target;
		for _ in 0..3 {
			assert!(app.scroll_tabs(app.animations.scrolls.wheel(
				delta,
				Instant::now(),
				markview_interaction::WheelMode::Detent
			)));
			assert_eq!(app.tab_strip.scroll.offset(), offset);
			assert!(!app.tab_strip.scroll.animating());
			assert_eq!(
				app.preview.open().map(|open| open.target),
				Some(target)
			);
			assert_eq!(app.preview.deadline(), None);
		}
	}
}

#[test]
fn a_preview_follows_its_scrolling_tab_while_the_pointer_stays_inside() {
	fn rect(app: &mut App<Proxy>) -> Rect {
		app.overlay()
			.into_iter()
			.find_map(|draw| match draw {
				Draw::Box {
					rect,
					condition: markview_layout::style::Condition::TabPreview,
					..
				} => Some(rect),
				_ => None,
			})
			.expect("the preview is painted")
	}

	for direction in [-1.0, 1.0] {
		let (mut app, _events) = app();
		let now = Instant::now();
		for index in 0..30 {
			app.readers.open(
				PathBuf::from(format!("/tmp/scroll-tab-{index}.md")),
				now,
			);
		}
		let layout = app.tab_layout();
		app.tab_strip.scroll.set_max(layout.max_scroll);
		app.tab_strip.scroll.jump_to(layout.max_scroll / 2.0);
		let layout = app.tab_layout();
		let middle = layout.viewport.x + layout.viewport.w / 2.0;
		let (index, _) = layout
			.rects
			.iter()
			.enumerate()
			.min_by(|(_, a), (_, b)| {
				let distance = |r: &Rect| (r.x + r.w / 2.0 - middle).abs();
				distance(a).total_cmp(&distance(b))
			})
			.unwrap();
		let tab = layout.rects[index];
		app.interaction.pointer.move_to((tab.x + tab.w / 2.0, 20.0));
		app.hover_preview(now);
		app.preview_tick(now + SHOW_DELAY);
		let target = Target::Tab(app.readers.entries()[index].id);
		let serial = app.preview.serial;
		let before = rect(&mut app);
		assert!(app.scroll_tabs(app.animations.scrolls.wheel(
			direction * tab.w / 4.0,
			Instant::now(),
			markview_interaction::WheelMode::Detent
		)));
		assert_eq!(app.preview.open().map(|open| open.target), Some(target));

		let now = Instant::now();
		let mut previous = before.x;
		for millis in [16, 32, 64, 1000] {
			app.advance_control_scroll(now + Duration::from_millis(millis));
			assert_eq!(app.target_at_cursor(), Some(target));
			assert_eq!(
				app.preview.open().map(|open| open.target),
				Some(target)
			);
			assert_eq!(app.preview.serial, serial, "the card stays open");
			let shown = rect(&mut app);
			let travel = app.tab_strip.scroll.offset() - layout.scroll;
			assert!((shown.x - before.x + travel).abs() < 0.01);
			assert!((shown.x - previous) * direction < 0.0);
			previous = shown.x;
		}
		assert!(!app.tab_strip.scroll.animating());
		app.interaction.pointer.move_to((tab.x, super::TOP + 20.0));
		assert!(app.hover_preview(now + Duration::from_secs(2)));
		assert!(app.preview.open().is_none());
	}
}

/// The hover follows the tab that arrives without waiting for pointer motion.
#[test]
fn scrolling_the_tab_strip_rearms_the_hover() {
	let (mut app, _events) = app();
	let now = Instant::now();
	for index in 0..30 {
		app.readers
			.open(PathBuf::from(format!("/tmp/scroll-tab-{index}.md")), now);
	}
	let layout = app.tab_layout();
	assert!(layout.max_scroll > 0.0);
	app.interaction
		.pointer
		.move_to((layout.rects[0].x + 5.0, 20.0));
	app.hover_preview(now);
	app.preview_tick(now + SHOW_DELAY);
	let before = app.preview.open().expect("the card did not open").target;

	assert!(app.scroll_tabs(app.animations.scrolls.wheel(
		200.0,
		Instant::now(),
		markview_interaction::WheelMode::Detent
	)));
	assert_eq!(app.preview.open().map(|open| open.target), Some(before));
	app.advance_control_scroll(Instant::now() + Duration::from_secs(1));
	assert!(!app.control_scroll_animating());
	let target = app
		.target_at_cursor()
		.expect("a tab rests under the pointer");
	assert_ne!(target, before, "the strip scrolled to another tab");
	assert!(app.preview.open().is_none());
	assert!(
		app.preview.deadline().is_some(),
		"the strip must re-arm the hover without motion"
	);
	app.preview_tick(Instant::now() + Duration::from_secs(2));
	assert_eq!(app.preview.open().map(|open| open.target), Some(target));
}

/// Losing focus dismisses the card, and a strip still easing must not arm it
/// again in the inactive window.
#[test]
fn scrolling_does_not_reopen_the_card_in_an_unfocused_window() {
	let (mut app, _events) = app();
	let now = Instant::now();
	for index in 0..30 {
		app.readers
			.open(PathBuf::from(format!("/tmp/unfocused-tab-{index}.md")), now);
	}
	let layout = app.tab_layout();
	app.interaction
		.pointer
		.move_to((layout.rects[0].x + 5.0, 20.0));
	app.hover_preview(now);
	app.preview_tick(now + SHOW_DELAY);
	assert!(app.preview.open().is_some());

	app.scroll_tabs(app.animations.scrolls.wheel(
		200.0,
		Instant::now(),
		markview_interaction::WheelMode::Detent,
	));
	app.frame.focused = false;
	app.dismiss_preview();
	app.advance_control_scroll(Instant::now() + Duration::from_secs(1));
	assert!(!app.preview.tracking());
	app.preview_tick(Instant::now() + Duration::from_secs(2));
	assert!(app.preview.open().is_none());
}

#[test]
fn oversized_geometry_uses_the_slow_path_without_pinning_a_preview() {
	use std::sync::Arc;
	let (mut app, _events) = app();
	let now = Instant::now();
	app.readers.open("/tmp/large.md".into(), now);
	let document = crate::loaded::LoadedDocument::markdown(Arc::new(
		markview_commonmark::parse("Code."),
	));
	let mut layout = crate::layout::LayoutEngine::new()
		.layout(&document, &crate::test_support::options());
	Arc::make_mut(&mut layout.blocks[0].layout)
		.draws
		.reserve(CACHE_BUDGET / std::mem::size_of::<Draw>() + 1);
	let weak = Arc::downgrade(&layout.blocks[0].layout);
	app.readers.session.document = Some(document);
	app.readers.session.display.snapshot = layout;
	app.readers.open("/tmp/other.md".into(), now);
	assert!(app.readers.entries()[0].preview.is_none());
	assert!(
		app.readers.entries()[0]
			.session
			.display
			.snapshot
			.blocks
			.is_empty()
	);
	assert!(weak.upgrade().is_none());
	app.readers.select(0, now);
	assert!(app.readers.session.display.snapshot.blocks.is_empty());
}

#[test]
fn cache_budget_evicts_the_oldest_preview_and_its_pixels() {
	use markview_layout::image::{
		ImageInfo, ImageSnapshot, ImageSource, Pixels, ResourceRef,
	};
	use std::sync::Arc;
	let (mut app, _events) = app();
	let now = Instant::now();
	let mut first = None;
	for i in 0..12 {
		app.readers.open(
			format!("/tmp/picture-{i}.md").into(),
			now + Duration::from_secs(i),
		);
		let document = crate::loaded::LoadedDocument::markdown(Arc::new(
			markview_commonmark::parse("![Picture](picture.png)"),
		));
		let pixels = Arc::new(Pixels {
			width: 1024,
			height: 1536,
			rgba: vec![0; 1024 * 1536 * 4].into(),
		});
		if i == 0 {
			first = Some(Arc::downgrade(&pixels));
		}
		let mut images = ImageSnapshot::default();
		images.keys.insert(
			ImageSource::Resource(ResourceRef::document("picture.png")),
			"picture.png".into(),
		);
		images.entries.insert(
			"picture.png".into(),
			ImageInfo {
				size: Some((1024, 1536)),
				..Default::default()
			},
		);
		images.pixels.insert("picture.png".into(), 0, pixels);
		app.readers.session.display.snapshot =
			crate::layout::LayoutEngine::new().layout_with_images(
				&document,
				&crate::test_support::options(),
				&images,
			);
		app.readers.session.document = Some(document);
	}
	assert!(app.readers.entries()[0].preview.is_none());
	assert!(first.unwrap().upgrade().is_none());
	assert!(
		app.readers
			.entries()
			.iter()
			.filter_map(|t| t.preview.as_ref())
			.map(Page::bytes)
			.sum::<usize>()
			<= CACHE_BUDGET
	);
	assert!(app.readers.entries()[10].preview.is_some());
}

#[test]
fn changed_content_and_geometry_discard_the_resume_snapshot() {
	let (mut app, events) = app();
	let dir = crate::test_support::TestDir::new();
	let first = dir.path().join("first.md");
	let second = dir.path().join("second.md");
	std::fs::write(&first, "Paragraph.\n\n".repeat(200)).unwrap();
	std::fs::write(&second, "Other.").unwrap();
	load(&mut app, &events, first.clone());
	load(&mut app, &events, second);
	app.readers
		.release_inactive(Instant::now() + Duration::from_secs(21));
	std::fs::write(&first, "Changed content.\n\n".repeat(200)).unwrap();
	app.select_tab(0);
	assert!(app.readers.session.display.cached_slice.is_none());
	settle(&mut app, &events);
	assert!(
		app.readers
			.session
			.display
			.snapshot
			.full_reading_text()
			.contains("Changed content")
	);
	assert_eq!(
		app.readers.session.counts_content_id,
		Some(app.readers.session.accepted_content_id)
	);
	app.select_tab(1);
	settle(&mut app, &events);
	app.readers
		.release_inactive(Instant::now() + Duration::from_secs(21));
	app.preferences.values.font_size += 2.;
	app.select_tab(0);
	assert!(app.readers.session.display.cached_slice.is_none());
}

#[test]
fn footnotes_share_delayed_cards_and_render_only_the_note() -> anyhow::Result<()>
{
	render_footnote_preview(false)
}

#[test]
fn footnote_preview_styles_its_surface_and_content_without_styling_the_page()
-> anyhow::Result<()> {
	render_footnote_preview(true)
}

fn render_footnote_preview(styled: bool) -> anyhow::Result<()> {
	let (mut app, events) = app();
	if styled {
		let mut stylesheet = (*app.preferences.values.stylesheet).clone();
		stylesheet.merge(&markview_layout::style::Stylesheet::parse("format_version=4\nversion=1\n[[rule]]\nwhen=['preview']\nbackground='#fff8e7'\nborder_color='#b99852'\nborder_width=2\nradius=8\npadding=0.75\n[[rule]]\nwhen=['preview','p']\ncolor='#483c27'\nline_height=1.5")?);
		app.preferences.values.stylesheet = std::sync::Arc::new(stylesheet);
		app.ui
			.set_stylesheet(app.preferences.values.stylesheet.clone());
	}
	let dir = crate::test_support::TestDir::new();
	let path = dir.path().join("footnotes.md");
	std::fs::write(&path, "Surrounding prose[^note].\n\n[^note]: A **formatted** note with $x^2$.\n\n    - A list item\n").unwrap();
	load(&mut app, &events, path);
	let snapshot = &app.readers.session.display.snapshot;
	let anchor = snapshot
		.blocks
		.iter()
		.find_map(|block| {
			block.links().find_map(|(link, mut rect)| {
				if !matches!(
					link.target,
					markview_layout::scene::LinkTarget::FootnoteDefinition(_)
				) {
					return None;
				}
				rect.y += block.y;
				Some(app.view_geometry().window_rect(rect))
			})
		})
		.unwrap();
	app.interaction
		.pointer
		.move_to((anchor.x + anchor.w / 2.0, anchor.y + anchor.h / 2.0));
	let now = Instant::now();
	app.hover_preview(now);
	assert!(app.preview.open().is_none());
	finish_footnote(&mut app, now);
	let floating = app.preview.floating().expect("footnote preview");
	assert!(
		(floating.anchor.x - anchor.x).abs() < 0.001
			&& (floating.anchor.y - anchor.y).abs() < 0.001
	);
	assert!(floating.rect.intersect(anchor).is_none());
	assert_eq!(floating.snapshot.blocks.len(), 1);
	let text: String = floating
		.snapshot
		.blocks
		.iter()
		.flat_map(|block| block.layout.text.iter())
		.map(|node| node.text.as_str())
		.collect();
	assert!(
		text.contains("formatted") && text.contains("A list item"),
		"{text}"
	);
	assert!(!text.contains("Surrounding prose"));
	assert!(
		floating.snapshot.width < app.readers.session.display.snapshot.width
	);
	let rect = floating.rect;
	assert_eq!(
		floating.snapshot.content_id,
		app.readers.session.document.as_ref().unwrap().content_key()
	);
	assert_ne!(
		floating.snapshot.presentation_key,
		app.readers.session.display.snapshot.presentation_key
	);
	if styled {
		assert_eq!(floating.padding, [app.options().font_size * 0.75; 4]);
	}
	for (dx, dy) in [(0.2, 0.2), (0.8, 0.8), (0.5, 0.5)] {
		app.dismiss_preview();
		app.interaction
			.pointer
			.move_to((anchor.x + anchor.w * dx, anchor.y + anchor.h * dy));
		app.hover_preview(now);
		finish_footnote(&mut app, now);
		assert_eq!(
			app.preview.floating().unwrap().rect,
			rect,
			"placement must be independent of the hovered point within the reference"
		);
	}
	let overlay = app.overlay();
	let scene = app
		.preview
		.scene(&app.readers, crate::render::Theme::Light)
		.unwrap();
	assert!(scene.rect.w > 0.0 && scene.rect.h > 0.0);
	let mut renderer = pollster::block_on(crate::render::Renderer::new(None))?;
	renderer.set_stylesheet(app.options().stylesheet);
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
	let target = renderer.offscreen(frame.width, frame.height);
	let target_view = target.create_view(&Default::default());
	renderer.render_with_preview(
		&app.readers.session.display.snapshot,
		&frame,
		&overlay,
		None,
		&target_view,
	)?;
	let before = renderer.read_pixels(&target)?;
	renderer.render_with_preview(
		&app.readers.session.display.snapshot,
		&frame,
		&overlay,
		Some(&scene),
		&target_view,
	)?;
	let after = renderer.read_pixels(&target)?;
	let mut changed = 0;
	for y in 0..frame.height {
		for x in 0..frame.width {
			let i = ((y * frame.width + x) * 4) as usize;
			if before.rgba[i..i + 4] != after.rgba[i..i + 4] {
				assert!(scene.rect.contains(x as f32 + 0.5, y as f32 + 0.5));
				changed += 1;
			}
		}
	}
	assert!(
		changed > 100,
		"the rendered footnote must contain visible ink"
	);
	let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
		.join("artifacts/preview");
	std::fs::create_dir_all(&directory)?;
	let name = if styled {
		"footnote-hover-styled.png"
	} else {
		"footnote-hover.png"
	};
	renderer.save_png(&target, &directory.join(name))?;
	if styled {
		let body = scene.rect;
		let pixel = |x: u32, y: u32| {
			let i = ((y * after.width + x) * 4) as usize;
			&after.rgba[i..i + 4]
		};
		let expected = markview_layout::style::Color(0xfff8e7ff)
			.rgba()
			.map(|channel| (channel * 255.0).round() as u8);
		assert_eq!(
			pixel((rect.x + 4.0) as u32, (rect.y + rect.h / 2.0) as u32),
			expected
		);
		assert_eq!(
			pixel(
				(body.x + body.w - 3.0) as u32,
				(body.y + body.h - 3.0) as u32
			),
			expected
		);
		assert_ne!(pixel(100, 300), expected);
	}

	app.interaction
		.pointer
		.move_to((rect.x + rect.w / 2.0, rect.y + rect.h / 2.0));
	assert!(!app.hover_preview(now + SHOW_DELAY));
	assert!(app.preview.open().is_some());
	app.readers.session.scrolling.offset += 50.0;
	app.refresh_hover();
	assert!(
		app.preview.open().is_none(),
		"scrolling invalidates the anchor"
	);
	Ok(())
}

#[test]
fn shared_floating_scenes_scroll_and_consume_wheel_at_their_limits() {
	let (mut app, _events) = app();
	let source = "A long paragraph in a reusable hover scene.\n\n".repeat(40);
	let document = markview_commonmark::parse(source.as_str());
	let options = crate::layout::LayoutOptions {
		width: 420.0,
		..crate::test_support::options()
	};
	let snapshot =
		crate::layout::LayoutEngine::new().layout(&document, &options);
	let mut preview = Preview::default();
	preview.show_scene(
		Target::Tab(999),
		Rect {
			x: 300.0,
			y: 250.0,
			w: 10.0,
			h: 18.0,
		},
		Rect {
			x: 0.0,
			y: 40.0,
			w: 800.0,
			h: 500.0,
		},
		snapshot,
		document.revision(),
		FrameStyle {
			padding: [10.0; 4],
			..Default::default()
		},
	);
	let rect = preview.floating().unwrap().rect;
	preview.set_body(Some(Rect {
		x: rect.x + 10.0,
		y: rect.y + 10.0,
		w: rect.w - 20.0,
		h: rect.h - 20.0,
	}));
	let point = (rect.x + 20.0, rect.y + 20.0);
	let direct = |delta| {
		app.animations.scrolls.wheel(
			delta,
			Instant::now(),
			markview_interaction::WheelMode::Direct,
		)
	};
	assert!(preview.scroll(point, direct(100.0)));
	assert_eq!(
		preview
			.scene(&app.readers, crate::render::Theme::Light)
			.unwrap()
			.scroll,
		100.0
	);
	assert!(preview.scroll(point, direct(f32::MAX)));
	let bottom = preview.floating().unwrap().scroll.offset();
	assert!(bottom > 100.0);
	assert!(preview.scroll(point, direct(100.0)));
	assert_eq!(preview.floating().unwrap().scroll.offset(), bottom);
	assert!(!preview.scroll((rect.x - 1.0, rect.y), direct(100.0)));
	assert!(preview.scroll(point, direct(-f32::MAX)));
	assert_eq!(preview.floating().unwrap().scroll.offset(), 0.0);
	app.preview = preview;
	app.interaction.pointer.move_to(point);
	let page_scroll = app.readers.session.scrolling.offset;
	app.scroll_wheel(100.0, markview_interaction::WheelMode::Direct);
	assert_eq!(app.preview.floating().unwrap().scroll.offset(), 100.0);
	assert_eq!(app.readers.session.scrolling.offset, page_scroll);
	app.pointer_pressed();
	assert!(app.preview.floating().unwrap().focused());
	assert_eq!(app.readers.session.scrolling.offset, page_scroll);
	assert!(
		app.interaction.pointer.drag().is_none(),
		"a popup press must not select the page underneath"
	);
}

#[test]
fn floating_scene_width_fits_content_up_to_the_maximum() {
	let options = crate::layout::LayoutOptions {
		width: 420.0,
		..crate::test_support::options()
	};
	let mut widths = Vec::new();
	for content in [
		"Tiny.",
		"A **formatted** note with $x^2$.",
		&"A longer footnote that needs several lines of text. ".repeat(20),
	] {
		let document = markview_commonmark::parse(format!(
			"Text[^note].\n\n[^note]: {content}\n"
		));
		let note = document
			.blocks()
			.iter()
			.find(|b| {
				matches!(
					b.kind(),
					markview_document::BlockKind::Footnote { .. }
				)
			})
			.unwrap();
		let document =
			markview_document::DocumentBuilder::new(document.revision())
				.finish(vec![note.clone()]);
		let scene = layout_scene(
			&document,
			&document.blocks()[0],
			&options,
			&Default::default(),
		);
		assert!(scene.width <= options.width);
		for block in &scene.blocks {
			for (node, cluster, rect) in block.clusters() {
				if block.layout.text[node].text[cluster.range.clone()]
					.trim()
					.is_empty()
				{
					continue;
				}
				assert!(
					scene.width == options.width
						|| rect.x + rect.w <= scene.width + 1.0,
					"the cropped viewport must contain its content: {content:?}, width {}, rect {rect:?}",
					scene.width
				);
			}
		}
		widths.push(scene.width);
	}
	assert!(widths[0] < widths[1] && widths[1] < widths[2], "{widths:?}");
	assert!(
		widths[0] < 120.0,
		"short notes must shrink to fit: {widths:?}"
	);
	assert!(
		widths[2] > 380.0,
		"long notes should use the available measure: {widths:?}"
	);

	let document = markview_commonmark::parse(
		"A note that is longer than a narrow viewport allows.",
	);
	let narrow = crate::layout::LayoutOptions {
		width: 140.0,
		..options
	};
	assert!(
		layout_scene(
			&document,
			&document.blocks()[0],
			&narrow,
			&Default::default()
		)
		.width
			<= 140.0
	);
}

fn preview_footnote(definition: &str) -> markview_document::Document {
	let parsed = markview_commonmark::parse(format!(
		"Reference[^note].\n\n{definition}"
	));
	let notes = parsed
		.blocks()
		.iter()
		.filter(|block| {
			matches!(
				block.kind(),
				markview_document::BlockKind::Footnote { .. }
			)
		})
		.cloned()
		.collect();
	markview_document::DocumentBuilder::new(parsed.revision()).finish(notes)
}

#[test]
fn floating_scene_height_trims_nested_trailing_spacing() {
	let document =
		preview_footnote("[^note]: A paragraph.\n\n    - A list item\n");
	let options = crate::layout::LayoutOptions {
		width: 420.0,
		..crate::test_support::options()
	};
	let scene = layout_scene(
		&document,
		&document.blocks()[0],
		&options,
		&Default::default(),
	);
	let full = crate::layout::LayoutEngine::new().layout(&document, &options);
	let last_line = scene
		.blocks
		.iter()
		.flat_map(|block| {
			block
				.clusters()
				.map(move |(_, _, rect)| block.y + rect.y + rect.h)
		})
		.fold(0.0_f32, f32::max);
	assert!((scene.height - last_line).abs() < 1.0);
	assert!(
		full.height - scene.height > options.font_size,
		"the stacked paragraph, list and footnote spacing must stay outside the popup"
	);
	let positions = |snapshot: &LayoutSnapshot| {
		snapshot
			.blocks
			.iter()
			.flat_map(|block| {
				block.clusters().map(move |(_, _, rect)| (block.y, rect))
			})
			.collect::<Vec<_>>()
	};
	assert_eq!(
		positions(&scene),
		positions(&full),
		"trimming must preserve content spacing"
	);
}

#[test]
fn floating_scene_height_preserves_code_block_padding() {
	let document = preview_footnote(
		"[^note]:\n\n    ```rust\n    let answer = 42;\n    ```\n",
	);
	let options = crate::test_support::options();
	let scene = layout_scene(
		&document,
		&document.blocks()[0],
		&options,
		&Default::default(),
	);
	let code_bottom = scene
		.blocks
		.iter()
		.flat_map(|block| {
			block.draw_commands().filter_map(move |(command, [_, dy])| {
				match block.other_draw(command)? {
					Draw::Box {
						rect,
						condition: markview_layout::style::Condition::CodeBlock,
						..
					} => Some(block.y + dy + rect.y + rect.h),
					_ => None,
				}
			})
		})
		.max_by(f32::total_cmp)
		.expect("the footnote has a code block");
	assert!(scene.height >= code_bottom);
	assert!(scene.height - code_bottom < 1.0);
}

#[test]
fn cropping_floating_scenes_preserves_the_original_layout() {
	let options = crate::layout::LayoutOptions {
		width: 420.0,
		..crate::test_support::options()
	};
	for definition in [
		"[^note]: A **formatted** note with $x^2$.\n\n    - A list item\n",
		"[^note]: A paragraph with enough words to wrap over several lines while preserving the line breaks computed at the maximum width.\n",
		"[^note]:\n\n    ```rust\n    let answer = 42;\n    ```\n",
	] {
		let document = preview_footnote(definition);
		let original =
			crate::layout::LayoutEngine::new().layout(&document, &options);
		let cropped = layout_scene(
			&document,
			&document.blocks()[0],
			&options,
			&Default::default(),
		);
		let positions = |scene: &LayoutSnapshot| {
			scene
				.blocks
				.iter()
				.flat_map(|block| {
					block.clusters().map(move |(_, cluster, rect)| {
						(block.y, cluster.range, rect)
					})
				})
				.collect::<Vec<_>>()
		};
		assert_eq!(positions(&cropped), positions(&original));
		for block in &cropped.blocks {
			for (command, _) in block.draw_commands() {
				if let Some(draw @ Draw::Box { rect, .. }) =
					block.other_draw(command)
					&& draw_bottom(draw, &options.stylesheet).is_some()
					&& let Some(rect) = block.rect(command, *rect)
				{
					assert!(
						rect.x + rect.w <= cropped.width + 0.01,
						"visible borders must not be cropped"
					);
				}
			}
		}
	}
}

#[test]
fn a_new_surface_wakes_and_animates_without_an_application_field_or_hook() {
	use markview_interaction::{ScrollSurface, WheelMode};
	let (mut app, events) = app();
	let start = Instant::now();
	let mut surface = ScrollSurface::default();
	surface.set_max(500.0);
	surface.apply(app.animations.scrolls.wheel(
		120.0,
		start,
		WheelMode::Detent,
	));
	assert!(
		events
			.try_iter()
			.any(|event| matches!(event, Event::Redraw))
	);
	assert_eq!(surface.offset(), 0.0);
	assert!(
		app.advance_animations(
			start + Duration::from_millis(40),
			Duration::ZERO
		)
	);
	assert!(surface.offset() > 0.0 && surface.offset() < 120.0);
	assert!(
		!app.advance_animations(start + Duration::from_secs(2), Duration::ZERO)
	);
	assert_eq!(surface.offset(), 120.0);
}
