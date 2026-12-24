//! What a selection copies, what a press past an edge asks the loop to do, and
//! how an arriving update carries a selection into a new layout.
//!
//! `InteractionState` owns the selection machine and `state/tests.rs` drives
//! it directly. These tests cover the parts that only exist here: the reading
//! text a copy takes, the auto-scroll tick a drag in the margin arms, and the
//! order in which an update rebases a selection before it is accepted.
use super::*;
use crate::app::Event;
use crate::app::SendEvent;
use crate::app::gestures::Inertia;
use crate::app::window::Loop;
use crate::layout::{LayoutEngine, LayoutOptions, LayoutSnapshot};
use crate::state::{
	ChromeCommand, DocumentCommand, ExportCommand, SearchCommand,
	SettingsCommand,
};
use crate::state::{Drag, Grain, HoveredLink, Point};
use crate::worker::{ReaderSnapshot, Update};
use markview_layout::scene::LinkId;
use markview_layout::text::{Affinity, TextSelection};
use markview_platform::event::{
	DeviceId, ElementState, MouseButton, Touch, TouchPhase, WindowEvent,
};
use std::path::PathBuf;
use std::sync::Arc;
use winit::dpi::PhysicalPosition;
use winit::keyboard::ModifiersState;
use winit::window::WindowId;

mod folder;
mod viewer;

const SOURCE: &str = "First paragraph.\n\nSecond paragraph.";

#[derive(Clone)]
struct StubProxy;
impl SendEvent for StubProxy {
	fn try_send(&self, _event: Event) -> bool {
		true
	}
}

#[test]
fn enabling_a_surviving_independent_window_registers_it_for_later_launches() {
	use crate::app::single_instance::{Start, start};
	use std::sync::mpsc;
	use std::time::Duration;

	#[derive(Clone)]
	struct Proxy(mpsc::Sender<Option<PathBuf>>);
	impl SendEvent for Proxy {
		fn try_send(&self, event: Event) -> bool {
			if let Event::Activate(path, _) = event {
				self.0.send(path).is_ok()
			} else {
				true
			}
		}
	}
	let dir = crate::test_support::TestDir::new();
	let lock = dir.path().join("instance.lock");
	let Start::Primary(primary) = start(&lock, false, None, false).unwrap()
	else {
		panic!()
	};
	let (original_tx, original_rx) = mpsc::channel();
	let listener = primary.listen(move |event| {
		let Event::Activate(path, _) = event else {
			panic!()
		};
		original_tx.send(path).is_ok()
	});
	assert!(matches!(
		start(&lock, false, None, false).unwrap(),
		Start::Independent
	));
	let (tx, rx) = mpsc::channel();
	let mut app = App::new(
		crate::cli::LaunchOptions {
			mode: Mode::Smoke,
			options: crate::test_support::options(),
			..Default::default()
		},
		Proxy(tx),
	);
	app.instance_path = Some(lock.clone());
	let started = Instant::now();
	app.action(Command::Settings(SettingsCommand::SingleInstance));
	assert!(started.elapsed() < Duration::from_secs(1));
	assert!(app.preferences.values.single_instance);
	assert!(!app.instance.as_ref().unwrap().owns_session);
	assert!(matches!(
		original_rx.try_recv(),
		Err(mpsc::TryRecvError::Empty)
	));
	app.action(Command::Settings(SettingsCommand::SingleInstance));
	drop(listener);
	app.action(Command::Settings(SettingsCommand::SingleInstance));
	assert!(app.preferences.values.single_instance);
	assert!(app.instance.is_some());
	let path = dir.path().join("second.md");
	assert!(matches!(
		start(&lock, true, Some(path.clone()), false).unwrap(),
		Start::Forwarded(_)
	));
	assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), Some(path));
}

/// A loop that does nothing, for the timers and handlers that only ask
/// whether to stop.
struct StubLoop;
impl Loop for StubLoop {
	fn exit(&self) {}
}

#[test]
fn follow_system_uses_desktop_updates_and_releases_explicit_styles() {
	if !markview_platform::portal_theme() {
		return;
	}
	use crate::render::Theme;
	use markview_layout::style::{ColorField, Condition, Stylesheet};

	let mut app = App::new(
		crate::cli::LaunchOptions {
			mode: Mode::Smoke,
			theme: Some(Theme::Light),
			overrides: vec![Setting::Theme],
			options: crate::test_support::options(),
			..Default::default()
		},
		StubProxy,
	);
	app.args.mode = Mode::Window;
	let background = |app: &App<StubProxy>| {
		app.preferences
			.values
			.stylesheet
			.color(Condition::Body, ColorField::Background)
	};
	let light = Stylesheet::bundled(false)
		.color(Condition::Body, ColorField::Background);
	let dark = Stylesheet::bundled(true)
		.color(Condition::Body, ColorField::Background);

	app.handle_user_event(&StubLoop, Event::SystemThemeChanged(Theme::Dark));
	assert_eq!(background(&app), light);
	app.action(Command::Settings(SettingsCommand::SystemTheme));
	assert_eq!(app.preferences.values.style, None);
	assert_eq!(app.preferences.values.theme, Theme::Dark);
	assert_eq!(background(&app), dark);
	assert!(app.args.theme.is_none());
	assert!(!app.args.overrides.contains(&Setting::Theme));

	app.handle_user_event(&StubLoop, Event::SystemThemeChanged(Theme::Light));
	assert_eq!(background(&app), light);
	app.preferences.style_entries = crate::stylesheet::catalog(None, None);
	let index = app
		.preferences
		.style_entries
		.iter()
		.position(|entry| entry.id == "light")
		.unwrap();
	app.action(Command::Settings(SettingsCommand::StyleToggle(index)));
	app.handle_user_event(&StubLoop, Event::SystemThemeChanged(Theme::Dark));
	assert_eq!(background(&app), light);
	app.action(Command::Settings(SettingsCommand::SystemTheme));
	assert_eq!(background(&app), dark);
	app.action(Command::Settings(SettingsCommand::Reset));
	assert_eq!(background(&app), dark);
}

#[test]
#[ignore = "requires a desktop settings portal on the session bus"]
fn follow_system_reads_the_live_desktop_portal() {
	if !markview_platform::portal_theme() {
		return;
	}
	use crate::render::Theme;
	use std::sync::mpsc;

	let services = crate::services::Services::new(1);
	let cancel = services.handle.cancel.clone();
	let (send, recv) = mpsc::channel();
	services.handle.submit(async move {
		tokio::select! {
			_ = cancel.cancelled() => {},
			result = markview_platform::watch_theme(|theme| {
				send.send(super::super::reader_theme(theme)).unwrap();
			}) => result.unwrap(),
		}
	});
	let theme = recv.recv_timeout(Duration::from_secs(5)).unwrap();
	eprintln!("Desktop portal appearance: {theme:?}");
	let (mut app, _) = reader(SOURCE, 760.0);
	app.handle_user_event(&StubLoop, Event::SystemThemeChanged(theme));
	app.action(Command::Settings(SettingsCommand::SystemTheme));
	assert_eq!(app.preferences.values.theme, theme);
	assert_eq!(
		app.preferences
			.values
			.stylesheet
			.paint(crate::layout::Paint::Background),
		markview_layout::style::Stylesheet::bundled(theme == Theme::Dark)
			.paint(crate::layout::Paint::Background),
	);
}

fn position(
	snapshot: &LayoutSnapshot,
	block: usize,
	offset: usize,
) -> SemanticPosition {
	snapshot
		.semantic_at(block, 0, offset, Affinity::Before)
		.unwrap()
}

fn selection(
	anchor: SemanticPosition,
	focus: SemanticPosition,
) -> TextSelection {
	TextSelection { anchor, focus }
}

/// A settled reader: `source` is the accepted document at revision 1, laid out
/// at `width`, and the reader is showing that layout. The document is returned
/// so a test can lay it out again at another width.
fn reader(
	source: &str,
	width: f32,
) -> (App<StubProxy>, Arc<crate::loaded::LoadedDocument>) {
	reader_with_dialect(source, width, markview_commonmark::Dialect::default())
}

fn reader_with_dialect(
	source: &str,
	width: f32,
	dialect: markview_commonmark::Dialect,
) -> (App<StubProxy>, Arc<crate::loaded::LoadedDocument>) {
	let mut app = App::new(
		crate::cli::LaunchOptions {
			mode: Mode::Smoke,
			options: crate::test_support::options(),
			..Default::default()
		},
		StubProxy,
	);
	app.ui = crate::test_support::shaper();
	app.preferences.values = crate::settings::ReaderSettings::default();
	let document = crate::loaded::LoadedDocument::markdown(Arc::new(
		markview_commonmark::parse_with(source, dialect),
	));
	let options = LayoutOptions {
		width,
		..app.options()
	};
	let snapshot = LayoutEngine::new().layout(&document, &options);
	let session = &mut app.readers.session;
	session.document = Some(document.clone());
	// Equal ids mean equal reading positions, which is what lets an update
	// rebase a selection instead of clearing it.
	session.accepted_content_id = document.document().content_key().get();
	session.display.snapshot = snapshot;
	session.content_version = 1;
	session.accepted_revision = 1;
	session.parse_complete = true;
	session.snapshot_complete = true;
	session.requested_options = Some(options);
	(app, document)
}

#[test]
fn changing_the_dialect_marks_the_open_document_as_new_content() {
	let (mut app, document) = reader("one\ntwo\n\nthree\n", 760.0);
	let before = app.readers.session.content_version;
	app.readers.session.search.document = Some(document);
	app.readers.session.search.dirty = false;
	// Only the dialect changes what a parse reads; a layout-only setting
	// reflows the same document instead.
	app.setting_changed(Some(crate::settings::Setting::CodeblockWrap));
	assert_eq!(app.readers.session.content_version, before);
	assert!(app.readers.session.parse_complete);
	app.setting_changed(Some(crate::settings::Setting::Dialect));
	assert!(app.readers.session.content_version > before);
	// A parse started for the old dialect must not satisfy a search opened
	// while its replacement is still in flight.
	assert!(!app.readers.session.parse_complete);
	assert!(app.readers.session.search.document.is_none());
	assert!(app.readers.session.search.matches.is_empty());
	assert!(app.readers.session.search.dirty);
}

#[test]
fn changing_the_codeblock_theme_reflows_with_the_new_override_without_reparsing()
 {
	let (mut app, _) = reader("```rust\nfn main() {}\n```\n", 760.0);
	app.readers.session.path = Some(PathBuf::from("/tmp/theme.md"));
	let before = app.readers.session.content_version;
	for theme in [Some("Nord"), Some("none"), None] {
		app.action(Command::Settings(SettingsCommand::CodeblockTheme(theme)));
		assert_eq!(
			app.preferences.values.codeblock_theme_override.as_deref(),
			theme
		);
		let options = app
			.readers
			.session
			.requested_options
			.as_ref()
			.expect("a theme change asks for a relayout");
		assert_eq!(options.codeblock_theme_override.as_deref(), theme);
		assert_eq!(app.readers.session.content_version, before);
	}
}

#[test]
fn applying_a_dialect_change_from_disk_invalidates_search_too() {
	let (mut app, document) = reader("==marked==\n", 760.0);
	app.preferences.values.markdown_flavor =
		crate::settings::MarkdownFlavor::Gfm;
	app.readers.session.search.document = Some(document);
	app.readers.session.search.dirty = false;
	let before = app.readers.session.content_version;
	app.apply_saved_settings();
	assert!(app.readers.session.content_version > before);
	assert!(!app.readers.session.parse_complete);
	assert!(app.readers.session.search.document.is_none());
	assert!(app.readers.session.search.matches.is_empty());
	assert!(app.readers.session.search.dirty);
}

#[test]
fn reading_viewport_meets_chrome_and_scrollbar_edges() {
	let (mut app, _) = reader(&"Body line.\n\n".repeat(100), 760.0);
	for notice in [false, true] {
		for search in [false, true] {
			app.readers.session.remote_deferred = usize::from(notice);
			app.readers.session.search.open = search;
			let geometry = app.view_geometry();
			let clip = geometry.clip();
			app.show_document_scrollbar(Instant::now());
			let bar = app.document_scrollbar().unwrap();
			assert_eq!(clip.y, super::super::chrome::content_top(notice));
			assert_eq!(
				clip.y + clip.h,
				800.0 - super::super::search::bottom(search)
			);
			assert_eq!((bar.track.y, bar.track.h), (clip.y, clip.h));
			assert_eq!(app.viewport(), clip.h);
			assert_eq!(
				geometry.document_point(geometry.left, clip.y).1,
				geometry.scroll
			);
		}
	}
}

#[test]
fn document_scrollbar_represents_content_and_drags_through_the_blank_tail() {
	for paragraphs in [1, 15, 100] {
		let (mut app, _) = reader(&"Body line.\n\n".repeat(paragraphs), 760.0);
		app.show_document_scrollbar(Instant::now());
		let viewport = app.viewport();
		let snapshot = &app.readers.session.display.snapshot;
		let content = snapshot.height;
		let max = snapshot.scroll_limit(viewport);
		let Some(bar) = app.document_scrollbar() else {
			assert_eq!(max, 0.0);
			continue;
		};
		assert_eq!(bar.max_scroll(), max);
		assert!(
			(bar.thumb.h / bar.track.h - (viewport / content).min(1.0)).abs()
				< 0.0001
		);
		let grab = bar.thumb.h * 0.25;
		let x = bar.track.x + bar.track.w / 2.0;
		app.interaction.pointer.move_to((x, bar.thumb.y + grab));
		assert!(app.begin_scrollbar_drag());
		let normal_end = (content - viewport).max(0.0);
		for target in
			[normal_end, (normal_end + max) / 2.0, max, max * 0.95, 0.0]
		{
			app.interaction.pointer.move_to((
				x,
				bar.track.y + bar.track.h * target / content + grab,
			));
			app.drag_scrollbar();
			assert!(
				(app.readers.session.scrolling.offset - target).abs() < 0.01
			);
			let moved = app.document_scrollbar().unwrap();
			assert!(
				(moved.thumb.y - bar.track.y - bar.track.h * target / content)
					.abs()
					< 0.001
			);
			assert!(
				(moved.thumb.h / bar.track.h
					- viewport.min(content - target) / content)
					.abs()
					< 0.0001
			);
			app.drag_scrollbar();
			assert!(
				(app.readers.session.scrolling.offset - target).abs() < 0.01
			);
		}
	}
}

#[test]
fn document_scrollbar_hugs_the_right_edge_and_keeps_its_width_while_dragging() {
	use markview_layout::style::Stylesheet;
	let (mut app, _) = reader(&"Body line.\n\n".repeat(100), 760.0);
	app.preferences.values.stylesheet = Arc::new(
		Stylesheet::parse(
			"format_version=4\nversion=1\n[[rule]]\nwhen=['scrollbar']\nthickness=6.0",
		)
		.unwrap(),
	);
	let width = app.dimensions().0;
	app.show_document_scrollbar(Instant::now());
	let bar = app.document_scrollbar().unwrap();
	let (track, thumb) = bar.bars();
	let rect = |r: crate::layout::Rect| (r.x, r.y, r.w, r.h);
	assert_eq!(track.w, 6.0);
	assert_eq!(track.x + track.w, width);
	assert_eq!(rect(bar.track), rect(track));
	// Hovering no longer thickens the bar.
	app.interaction
		.pointer
		.move_to((thumb.x + thumb.w / 2.0, thumb.y + 10.0));
	assert_eq!(rect(bar.bars().0), rect(track));
	assert_eq!(rect(bar.bars().1), rect(thumb));
	assert!(
		app.frame_layout()
			.resize_at(track.x, thumb.y + 10.0)
			.is_none()
	);
	assert!(!bar.hit(track.x - 1.0, thumb.y + 10.0));
	assert!(!bar.hit(track.x + track.w + 1.0, thumb.y + 10.0));
	assert!(app.begin_scrollbar_drag());
	let (x, y) = app.interaction.pointer.cursor();
	app.interaction.pointer.move_to((x, y + 100.0));
	app.drag_scrollbar();
	assert!(app.readers.session.scrolling.offset > 0.0);
	let (dragged_track, dragged_thumb) =
		app.document_scrollbar().unwrap().bars();
	assert_eq!(rect(dragged_track), rect(track));
	assert_eq!((dragged_thumb.x, dragged_thumb.w), (thumb.x, thumb.w));
}

#[test]
fn pointer_motion_reveals_the_document_scrollbar_only_over_the_reader() {
	let (mut app, _) = reader(&"Body line.\n\n".repeat(100), 760.0);
	assert!(app.document_scrollbar().is_none());
	// Motion in the toolbar leaves it hidden.
	app.pointer_moved(PhysicalPosition::new(500.0, 10.0));
	assert!(app.document_scrollbar().is_none());
	// Motion in the reading area reveals it.
	app.pointer_moved(PhysicalPosition::new(500.0, 400.0));
	assert!(app.document_scrollbar().is_some());
	// Moving back to the toolbar starts the same fade rather than cutting
	// the bar off instantly.
	app.pointer_moved(PhysicalPosition::new(500.0, 10.0));
	let until = app.scrollbar_reveal.linger_until().unwrap();
	let half = until + super::super::viewport::SCROLLBAR_FADE / 2;
	app.scrollbar_tick(half);
	assert!(app.document_scrollbar().is_some());
	let opacity = app.scrollbar_opacity_at(half);
	assert!(opacity > 0.0 && opacity < 1.0);
	app.scrollbar_tick(until + super::super::viewport::SCROLLBAR_FADE);
	assert!(app.document_scrollbar().is_none());
	// Without further motion it fades out when its linger expires.
	app.pointer_moved(PhysicalPosition::new(500.0, 400.0));
	let until = app.scrollbar_reveal.linger_until().unwrap();
	app.scrollbar_tick(until + super::super::viewport::SCROLLBAR_FADE / 2);
	assert!(app.document_scrollbar().is_some());
	app.scrollbar_tick(until + super::super::viewport::SCROLLBAR_FADE);
	assert!(app.document_scrollbar().is_none());
}

#[test]
fn pointer_motion_restores_a_faded_document_scrollbar() {
	let (mut app, _) = reader(&"Body line.\n\n".repeat(100), 760.0);
	app.show_document_scrollbar(Instant::now());
	let until = app.scrollbar_reveal.linger_until().unwrap();
	let halfway = until + super::super::viewport::SCROLLBAR_FADE / 2;
	app.scrollbar_tick(halfway);
	assert!(app.scrollbar_opacity_at(halfway) < 1.0);
	app.pointer_moved(PhysicalPosition::new(500.0, 400.0));
	assert_eq!(app.scrollbar_opacity(), 1.0);
}

#[test]
fn wheel_scrolling_restores_the_document_scrollbar_without_pointer_motion() {
	use super::super::viewport::{SCROLLBAR_FADE, SCROLLBAR_LINGER};
	use markview_platform::event::MouseScrollDelta;

	for delta in [
		MouseScrollDelta::LineDelta(0.0, -1.0),
		MouseScrollDelta::LineDelta(0.0, 1.0),
		MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, -40.0)),
		MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, 40.0)),
	] {
		let (mut app, _) = reader(&"Body line.\n\n".repeat(100), 760.0);
		app.pointer_moved(PhysicalPosition::new(500.0, 400.0));
		let cursor = app.interaction.pointer.cursor();
		let until = app.scrollbar_reveal.linger_until().unwrap();
		app.scrollbar_tick(until + SCROLLBAR_FADE);
		assert!(app.document_scrollbar().is_none());

		for fade in [SCROLLBAR_FADE / 2, SCROLLBAR_FADE] {
			app.handle_window_event(
				&StubLoop,
				WindowId::from_raw(0),
				WindowEvent::MouseWheel {
					device_id: DeviceId::from_raw(0),
					delta,
					phase: TouchPhase::Moved,
				},
			);
			assert_eq!(app.interaction.pointer.cursor(), cursor);
			assert!(app.document_scrollbar().is_some(), "{delta:?}");
			assert_eq!(app.scrollbar_opacity(), 1.0);
			let until = app.scrollbar_reveal.linger_until().unwrap();
			assert!(until > Instant::now());
			assert!(until <= Instant::now() + SCROLLBAR_LINGER);
			app.scrollbar_tick(until + fade);
			assert_eq!(
				app.document_scrollbar().is_none(),
				fade == SCROLLBAR_FADE
			);
		}
	}
}

#[test]
fn overflow_thumb_hover_repaints_without_thickening() {
	let long = "x".repeat(400);
	let (mut app, _) = reader(
		&format!("```text\n{long}\n```\n\n```text\n{long}\n```\n"),
		240.0,
	);
	let blocks: Vec<_> = app
		.readers
		.session
		.display
		.snapshot
		.blocks
		.iter()
		.enumerate()
		.filter(|(_, block)| !block.layout.overflow.is_empty())
		.map(|(index, _)| index)
		.take(2)
		.collect();
	assert_eq!(blocks.len(), 2, "both long lines overflow");
	let first = app.overflow_scrollbar(blocks[0], 0).unwrap();
	let second = app.overflow_scrollbar(blocks[1], 0).unwrap();
	let empty = (first.track.x + first.track.w - 1.0, first.thumb.y + 1.0);
	let first_thumb = (first.thumb.x + 1.0, first.thumb.y + 1.0);
	let second_thumb = (second.thumb.x + 1.0, second.thumb.y + 1.0);
	assert!(first.on_thumb(first_thumb.0, first_thumb.1));
	assert!(!first.on_thumb(empty.0, empty.1));
	assert!(second.on_thumb(second_thumb.0, second_thumb.1));
	assert!(
		app.overflow_scrollbar_at(second_thumb.0, second_thumb.1)
			.is_some()
	);
	app.interaction.pointer.move_to(empty);
	assert!(app.pointer_move_repaints(first_thumb, false));
	app.interaction.pointer.move_to(first_thumb);
	assert!(app.pointer_move_repaints(empty, false));
	app.interaction.pointer.move_to(second_thumb);
	assert!(app.pointer_move_repaints(first_thumb, false));
}

#[test]
fn tall_overflows_can_be_dragged_before_their_bottom_is_visible() {
	let cell = "UnbreakableIdentifier".repeat(8);
	let table = format!(
		"| Column | Second |\n| --- | --- |\n{}",
		format!("| {cell} | {cell} |\n").repeat(60)
	);
	let code = format!("```text\n{}```", format!("{cell}\n").repeat(60));
	let formula = format!(
		"$$\n\\begin{{aligned}}\n{}x\n\\end{{aligned}}\n$$",
		format!("{}x \\\\\n", "x+".repeat(30)).repeat(45)
	);
	for (kind, source) in [("table", table), ("code", code), ("math", formula)]
	{
		let (mut app, _) = reader(&source, 240.0);
		let viewport = app.view_geometry();
		let bottom = viewport.height - viewport.bottom;
		let snapshot = &app.readers.session.display.snapshot;
		assert_eq!(snapshot.math_errors, 0, "{kind}");
		let (block, placed) = snapshot
			.blocks
			.iter()
			.enumerate()
			.find(|(_, block)| !block.layout.overflow.is_empty())
			.unwrap_or_else(|| panic!("{kind} must overflow"));
		let content = placed.overflow_rect(0).unwrap();
		let end = placed.y + content.y + content.h;
		assert!(end > app.viewport() + 40.0, "{kind} must be tall");
		let pinned = app.overflow_scrollbar(block, 0).unwrap();
		assert_eq!(pinned.track.y + pinned.track.h, bottom, "{kind}");
		let y = pinned.track.y + pinned.track.h / 2.0;
		app.interaction.pointer.move_to((pinned.thumb.x + 1.0, y));
		assert!(app.begin_scrollbar_drag(), "{kind}");
		app.interaction
			.pointer
			.move_to((pinned.track.x + pinned.track.w, y));
		app.drag_scrollbar();
		assert_eq!(
			app.readers.session.display.horizontal[&(block, 0)],
			pinned.max_scroll(),
			"{kind}"
		);
		assert_eq!(app.readers.session.scrolling.offset, 0.0, "{kind}");
		assert!(
			app.overflow_scrollbar_at(pinned.thumb.x, bottom + 1.0)
				.is_none()
		);

		app.readers.session.scrolling.offset = end - app.viewport() + 40.0;
		let in_gutter = app.overflow_scrollbar(block, 0).unwrap();
		assert!((in_gutter.track.y - (bottom - 40.0)).abs() < 0.01, "{kind}");
		assert!(in_gutter.thumb.x > pinned.thumb.x, "{kind}");
		assert!(app.overflow_scrollbar_at(pinned.thumb.x, y).is_none());
	}
}

fn linked_table_with_a_sticky_scrollbar()
-> (App<StubProxy>, (f32, f32), (f32, f32)) {
	let row =
		format!("| [Jump](#destination) | {} |\n", "unbreakable".repeat(9));
	let source = format!(
		"| Link | Value |\n| --- | --- |\n{}\n## Destination\n\nTail.\n",
		row.repeat(55)
	);
	let (mut app, _) = reader(&source, 240.0);
	let bar = app.overflow_scrollbar(0, 0).unwrap();
	let y = bar.thumb.y + bar.thumb.h / 2.0;
	let placed = &app.readers.session.display.snapshot.blocks[0];
	let links: Vec<_> = placed.links().map(|(_, rect)| rect).collect();
	let link = links[links.len() / 2];
	let x = bar.track.x - placed.overflow_rect(0).unwrap().x
		+ link.x
		+ link.w / 2.0;
	app.readers.session.scrolling.offset =
		placed.y + link.y + link.h / 2.0 + app.view_geometry().top - y;
	assert!(app.overflow_scrollbar_at(x, y).unwrap().2.on_thumb(x, y));
	let link_under = |x, y| {
		app.document_interaction()
			.link(markview_interaction::Point::new(x, y))
			== Some("#destination")
	};
	assert!(link_under(x, y));
	let exposed_y = (200..y as i32 - 12)
		.map(|row| row as f32)
		.find(|&row| link_under(x, row))
		.unwrap();
	(app, (x, y), (x, exposed_y))
}

#[test]
fn the_pinned_scrollbar_stops_above_find() {
	let (mut app, _, _) = linked_table_with_a_sticky_scrollbar();
	app.readers.session.path = Some(PathBuf::from("wide-table.md"));
	app.open_search();
	assert!(app.readers.session.search.open);
	let bar = app.overflow_scrollbar(0, 0).unwrap();
	let bottom = app.dimensions().1 - crate::app::search::HEIGHT;
	assert_eq!(bar.track.y + bar.track.h, bottom);
	let x = bar.thumb.x + bar.thumb.w / 2.0;
	for (y, hits) in
		[(bottom - 0.5, true), (bottom, false), (bottom + 0.5, false)]
	{
		app.interaction.pointer.move_to((x, y));
		app.pointer_pressed();
		let captured = app.interaction.pointer.scrollbar().is_some();
		app.pointer_released();
		assert_eq!(captured, hits, "pointer y={y}, Find begins at {bottom}");
	}
}

#[test]
fn direct_touch_does_not_activate_a_link_under_the_sticky_scrollbar() {
	let (mut app, covered, exposed) = linked_table_with_a_sticky_scrollbar();
	let start = app.readers.session.scrolling.offset;
	send_reader_touch(&mut app, 1, TouchPhase::Started, covered);
	let covered_hold = app.gestures.preview_deadline();
	send_reader_touch(&mut app, 1, TouchPhase::Ended, covered);
	let covered_jump = app.readers.session.jump_origin.take();
	app.readers.session.scrolling.offset = start;
	send_reader_touch(&mut app, 2, TouchPhase::Started, exposed);
	send_reader_touch(&mut app, 2, TouchPhase::Ended, exposed);
	assert!(app.readers.session.jump_origin.is_some(), "exposed link");
	assert_eq!((covered_jump, covered_hold), (None, None), "covered link");
}

fn send_reader_touch(
	app: &mut App<StubProxy>,
	id: u64,
	phase: TouchPhase,
	(x, y): (f32, f32),
) {
	app.handle_touch(Touch {
		device_id: DeviceId::from_raw(0),
		id,
		phase,
		force: None,
		location: PhysicalPosition::new(f64::from(x), f64::from(y)),
	});
}

#[test]
fn touch_hold_cancels_if_the_sticky_scrollbar_moves_over_the_link() {
	for open_find in [false, true] {
		let (mut app, (x, y), _) = linked_table_with_a_sticky_scrollbar();
		let inset_delta = super::super::search::bottom(true) - app.bottom();
		let point = (x, y - inset_delta);
		app.readers.session.scrolling.offset += inset_delta;
		app.readers.session.path = Some(PathBuf::from("wide-table.md"));
		let key = |app: &App<StubProxy>| {
			let context = app.document_interaction();
			let link = context
				.link_ref(markview_interaction::Point::new(point.0, point.1))
				.unwrap();
			(context.revision, link.block, link.id)
		};
		let original_link = key(&app);
		assert!(app.overflow_scrollbar_at(point.0, point.1).is_none());
		send_reader_touch(&mut app, 1, TouchPhase::Started, point);
		let due = app
			.gestures
			.preview_deadline()
			.expect("exposed link arms a hold");
		if open_find {
			app.open_search();
			assert!(app.overflow_scrollbar_at(point.0, point.1).is_some());
			assert_eq!(app.gestures.preview_deadline(), Some(due));
			assert_eq!(key(&app), original_link);
		}
		let start = Instant::now();
		app.preview_tick(due);
		while app.preview.tracking()
			&& app.preview.floating().is_none()
			&& start.elapsed() < Duration::from_secs(2)
		{
			std::thread::sleep(Duration::from_millis(1));
			app.preview_tick(due + start.elapsed());
		}
		assert_eq!(
			app.preview.floating().is_some(),
			!open_find,
			"Find open: {open_find}"
		);
	}
}

#[test]
fn middle_click_does_not_activate_a_link_under_the_sticky_scrollbar() {
	let (mut app, covered, exposed) = linked_table_with_a_sticky_scrollbar();
	let middle_press = |app: &mut App<StubProxy>, point| {
		app.interaction.pointer.move_to(point);
		app.handle_window_event(
			&StubLoop,
			WindowId::from_raw(0),
			WindowEvent::MouseInput {
				device_id: DeviceId::from_raw(0),
				button: MouseButton::Middle,
				state: ElementState::Pressed,
			},
		);
		app.readers.session.jump_origin.take()
	};
	let covered_jump = middle_press(&mut app, covered);
	assert!(middle_press(&mut app, exposed).is_some(), "exposed link");
	assert_eq!(covered_jump, None, "covered link");
}

#[test]
fn reloading_a_scrollbar_theme_leaves_the_following_link_clickable() {
	use markview_interaction::Point;
	use markview_layout::style::Stylesheet;

	let (mut app, _) = reader(
		"$$\n\\rule{40em}{2em}\n$$\n\n[Following](https://example.test)\n",
		240.0,
	);
	let snapshot = &app.readers.session.display.snapshot;
	assert_eq!(snapshot.math_errors, 0);
	let overflow = snapshot.blocks[0].overflow_rect(0).unwrap();
	let grid_end = snapshot.blocks[0].y + overflow.y + overflow.h;
	let (mut link, _) = snapshot.blocks[1]
		.links()
		.next()
		.map(|(link, rect)| (rect, link))
		.unwrap();
	link.y += snapshot.blocks[1].y;
	let distance = link.y - grid_end;
	assert!((8.0..61.0).contains(&distance));
	let link = app.view_geometry().window_rect(link);
	let point = Point::new(link.x + link.w / 2.0, link.y + 1.0);
	let span =
		|app: &App<StubProxy>| app.document_interaction().snapshot.blocks[1].y;
	let before = span(&app);
	assert!(app.link_target_at(point.x, point.y).is_some());
	let sheet = Stylesheet::parse(
		"format_version=4\nversion=1\n[[rule]]\nwhen=['scrollbar']\noverflow_thickness=64",
	).unwrap();
	app.preferences.values.stylesheet = Arc::new(sheet);
	assert_eq!(span(&app), before);
	assert!(app.document_interaction().link_ref(point).is_some());
	assert!(app.link_target_at(point.x, point.y).is_some());
	assert!(app.overflow_scrollbar_at(point.x, point.y).is_none());
}

#[test]
fn a_touch_swipe_on_a_pinned_gutter_pans_the_wide_block() {
	use markview_interaction::Point;
	use markview_layout::style::Stylesheet;

	let row = format!("| Label | {} |\n", "Unbreakable".repeat(40));
	let source = format!(
		"# Contents target\n\n| Label | Value |\n| --- | --- |\n{}",
		row.repeat(40)
	);
	let (mut app, document) = reader(&source, 360.0);
	let stylesheet = Arc::new(Stylesheet::parse(
		"format_version=4\nversion=1\n[[rule]]\nwhen=['scrollbar']\ngutter=180\noverflow_thickness=8",
	).unwrap());
	app.preferences.values.stylesheet = stylesheet.clone();
	app.readers.session.display.snapshot = LayoutEngine::new().layout(
		&document,
		&LayoutOptions {
			width: 360.0,
			stylesheet,
			..app.options()
		},
	);
	let index = app.readers.session.display.snapshot.blocks.len() - 1;
	let block = &app.readers.session.display.snapshot.blocks[index];
	let overflow = block.overflow_rect(0).expect("the table overflows");
	let content_end = block.y + overflow.y + overflow.h;
	app.readers.session.scrolling.offset = content_end - app.viewport() + 40.0;
	let bar = app.overflow_scrollbar(index, 0).unwrap();
	let thumb = bar.bars().1;
	let x = thumb.x + thumb.w / 2.0;
	let point = (x, thumb.y + thumb.h / 2.0);
	assert!(app.view_geometry().clip().contains(point.0, point.1));
	assert!(app.overflow_scrollbar_at(point.0, point.1).is_some());
	assert!(
		app.document_interaction()
			.overflow_at(Point::new(point.0, point.1))
			.is_none()
	);
	let content_bottom =
		app.view_geometry().top + content_end - app.view_geometry().scroll;
	for (id, y) in [(1, content_bottom - 5.0), (2, point.1)] {
		app.readers.session.display.horizontal.remove(&(index, 0));
		send_reader_touch(&mut app, id, TouchPhase::Started, (x, y));
		send_reader_touch(&mut app, id, TouchPhase::Moved, (x - 100.0, y));
		send_reader_touch(&mut app, id, TouchPhase::Ended, (x - 100.0, y));
		let offset = app
			.readers
			.session
			.display
			.horizontal
			.get(&(index, 0))
			.copied()
			.unwrap_or_default();
		assert!(
			offset > 0.0 && !app.interaction.overlays.outline.open(),
			"touch {id}, horizontal offset {offset}, outline open {}",
			app.interaction.overlays.outline.open()
		);
	}
}

#[test]
fn a_large_gutter_keeps_the_sticky_bar_visible_in_a_short_viewport() {
	use markview_interaction::{DocumentInteraction, Horizontal, Point};
	use markview_layout::{scene::Viewport, style::Stylesheet};

	let stylesheet = Arc::new(Stylesheet::parse(
		"format_version=4\nversion=1\n[[rule]]\nwhen=['scrollbar']\noverflow_thickness=6\ngutter=180",
	).unwrap());
	let line = format!("{}\n", "identifier_".repeat(60));
	let source = format!("```text\n{}```\n", line.repeat(40));
	let (app, document) = reader(&source, 240.0);
	let snapshot = LayoutEngine::new().layout(
		&document,
		&LayoutOptions {
			width: 240.0,
			stylesheet: stylesheet.clone(),
			..app.options()
		},
	);
	let viewport = Viewport {
		width: 300.0,
		height: 96.0,
		right: 0.0,
		left: 20.0,
		top: 16.0,
		bottom: 8.0,
		scroll: 130.0,
	};
	let context = DocumentInteraction {
		snapshot: &snapshot,
		viewport,
		horizontal: &Horizontal::new(),
		revision: 1,
	};
	let metrics = stylesheet.overflow_scrollbar_metrics();
	let bar = context.overflow_bar(0, 0, metrics).unwrap();
	let painted = bar.bars().0;
	let mid = Point::new(painted.x + painted.w / 2.0, viewport.top + 36.0);
	let mid_hit = context.overflow_bar_at(mid, metrics).is_some();
	assert!(
		painted.intersect(viewport.clip()).is_some() && !mid_hit,
		"painted {painted:?}, mid-viewport hit {mid_hit}"
	);
	let thumb = bar.bars().1;
	let pin = Point::new(thumb.x + thumb.w / 2.0, thumb.y + thumb.h / 2.0);
	assert!(context.overflow_bar_at(pin, metrics).is_some());

	let end = DocumentInteraction {
		viewport: Viewport {
			scroll: snapshot.scroll_limit(viewport.clip().h),
			..viewport
		},
		..context
	};
	let placed = &snapshot.blocks[0];
	let last_y = placed.clusters().last().unwrap().2.y;
	let (_, _, mut last_line) = placed
		.clusters()
		.find(|(_, _, rect)| rect.y == last_y)
		.unwrap();
	last_line.y += placed.y;
	let clip = end.viewport.clip();
	let thumb = end.overflow_bar(0, 0, metrics).unwrap().bars().1;
	assert!(
		clip.intersect(end.viewport.window_rect(last_line))
			.is_some()
			&& clip.intersect(thumb) == Some(thumb),
		"End must expose both the last code line and its scrollbar: {clip:?}, {thumb:?}"
	);
}

#[test]
fn a_tall_final_formula_can_scroll_to_its_horizontal_scrollbar_gutter() {
	use crate::layout::Draw;

	let (mut app, _) = reader("$$\n\\rule{40em}{60em}\n$$\n", 240.0);
	let viewport = app.view_geometry();
	let snapshot = &app.readers.session.display.snapshot;
	assert_eq!(snapshot.math_errors, 0);
	let block = &snapshot.blocks[0];
	let overflow = block.overflow_rect(0).unwrap();
	assert!(overflow.h > viewport.clip().h);
	let cap = snapshot.scroll_limit(viewport.clip().h);
	let (ink_x, ink_y, ink_width, ink_height) = block
		.draws()
		.find_map(|(_, draw, [dx, dy])| match draw {
			Draw::Math { x, y, math, .. } => Some((
				x + dx,
				block.y + y + dy,
				math.width,
				math.ascent + math.descent,
			)),
			_ => None,
		})
		.expect("a display rule paints a full rectangle");
	app.readers.session.scrolling.offset = cap;
	let viewport = app.view_geometry();
	let ink_rect = crate::layout::Rect {
		x: ink_x,
		y: ink_y,
		w: ink_width,
		h: ink_height,
	};
	let ink = viewport.window_rect(ink_rect);
	let painted = app.overflow_scrollbar(0, 0).unwrap().bars().0;
	assert!(
		painted.intersect(ink).is_none()
			&& painted.intersect(viewport.clip()) == Some(painted),
		"at maximum vertical scroll the rule and track must both be visible: {ink:?}, {painted:?}"
	);

	let snapshot = &app.readers.session.display.snapshot;
	let metrics = app
		.preferences
		.values
		.stylesheet
		.overflow_scrollbar_metrics();
	for height in [7.0, 8.0, 16.0] {
		let tiny = markview_layout::scene::Viewport {
			bottom: viewport.height - viewport.top - height,
			scroll: snapshot.scroll_limit(height),
			..viewport
		};
		let ink = tiny.window_rect(ink_rect);
		let edge = (ink.x + 20.0, ink.y + ink.h - 0.25);
		let painted = snapshot.blocks[0]
			.overflow_scrollbar(0, tiny, 0.0, metrics, true)
			.unwrap()
			.bars()
			.0;
		assert!(
			tiny.clip().contains(edge.0, edge.1)
				&& !painted.contains(edge.0, edge.1),
			"the bottom ink must be uncovered at {height}px: {ink:?}, {painted:?}"
		);
	}
}

#[test]
fn an_extra_thick_sticky_scrollbar_leaves_content_visible() {
	use markview_interaction::{DocumentInteraction, Horizontal, Point};
	use markview_layout::{scene::Viewport, style::Stylesheet};

	let line = format!("{}\n", "wide_line_".repeat(60));
	let source = format!(
		"{}\n```\n{}```\n",
		"Preamble.\n\n".repeat(3),
		line.repeat(30)
	);
	let (app, doc) = reader(&source, 240.0);
	let mut observations = Vec::new();
	for (thickness, height, inset) in [
		(8, 120.0, 30.0),
		(100, 120.0, 30.0),
		(80, 72.0, 12.0),
		(80, 72.0, -4.0),
	] {
		let stylesheet = Arc::new(Stylesheet::parse(&format!(
			"format_version=4\nversion=1\n[[rule]]\nwhen=['scrollbar']\noverflow_thickness={thickness}",
		)).unwrap());
		let snapshot = LayoutEngine::new().layout(
			&doc,
			&LayoutOptions {
				width: 240.0,
				stylesheet: stylesheet.clone(),
				..app.options()
			},
		);
		let index = snapshot.blocks.len() - 1;
		let block = &snapshot.blocks[index];
		let content_top = block.y + block.overflow_rect(0).unwrap().y;
		let scroll = content_top - inset;
		assert!(scroll >= 0.0);
		let viewport = Viewport {
			width: 300.0,
			height: height + 24.0,
			right: 0.0,
			left: 20.0,
			top: 16.0,
			bottom: 8.0,
			scroll,
		};
		let context = DocumentInteraction {
			snapshot: &snapshot,
			viewport,
			horizontal: &Horizontal::new(),
			revision: 1,
		};
		let metrics = stylesheet.overflow_scrollbar_metrics();
		let bar = context.overflow_bar(index, 0, metrics).unwrap();
		let painted = bar.bars().1;
		let thumb = Point::new(
			painted.x + painted.w / 2.0,
			painted.y + painted.h / 2.0,
		);
		let visible = painted.intersect(viewport.clip());
		let draggable = context.overflow_bar_at(thumb, metrics).is_some();
		observations.push((height, visible.map(|rect| rect.h), draggable));
	}
	assert!(
		observations
			.iter()
			.all(|&(height, h, draggable)| h.is_some_and(|h| h < height)
				&& draggable),
		"the thumb must remain reachable without covering the viewport: {observations:?}"
	);
}

#[test]
fn scrollbar_visibility_keeps_the_window_edge_cursor_current() {
	// Only the Linux frame resizes through the client area, so only it hands
	// the edge back as a cursor.
	if !markview_platform::client_resize() {
		return;
	}
	let (mut app, _) = reader(&"Body line.\n\n".repeat(100), 760.0);
	let width = app.dimensions().0;
	let point = (f64::from(width - 4.0), 400.0);
	app.pointer_moved(PhysicalPosition::new(point.0, point.1));
	assert!(app.document_scrollbar().is_some());
	assert_ne!(
		app.frame_cursor(),
		Some(winit::cursor::CursorIcon::EwResize),
		"the visible bar owns the edge"
	);
	let until = app.scrollbar_reveal.linger_until().unwrap();
	app.scrollbar_tick(until + super::super::viewport::SCROLLBAR_FADE);
	assert!(app.document_scrollbar().is_none());
	assert_eq!(
		app.frame_cursor(),
		Some(winit::cursor::CursorIcon::EwResize),
		"the hidden bar gives the edge back"
	);
}

#[test]
fn leaving_a_folder_sidebar_repaints_its_hover() {
	use crate::app::folder::Tree;
	let dir = crate::test_support::TestDir::new();
	for i in 0..40 {
		std::fs::write(dir.path().join(format!("note-{i:02}.md")), SOURCE)
			.unwrap();
	}
	let (mut app, _) = reader(SOURCE, 1000.0);
	app.folder.tree = Some(Tree::read(dir.path().into()).unwrap());
	app.set_folder_open(true);
	app.advance_drawers(Instant::now() + std::time::Duration::from_secs(1));
	app.folder.show_scrollbar(Instant::now());
	let (_, thumb) = app.folder_bar().unwrap().bars();
	let hover = (thumb.x + thumb.w / 2.0, thumb.y + thumb.h / 2.0);
	app.interaction.pointer.move_to(hover);
	assert!(
		app.buttons().iter().all(|b| {
			!b.widget()
				.hit_rect()
				.is_some_and(|r| r.contains(hover.0, hover.1))
		}),
		"the scrollbar is not a widget"
	);
	assert!(app.pointer_over_drawer(hover));

	// Neither end is a button, so only the drawer leaving the pointer can ask
	// for the frame that drops the scrollbar's hover paint.
	let reading = (600.0, 400.0);
	app.interaction.pointer.move_to(reading);
	assert!(!app.pointer_over_drawer(reading));
	assert!(app.pointer_move_repaints(hover, false));
	app.interaction.pointer.move_to(hover);
	assert!(app.pointer_move_repaints(reading, false));
}

#[test]
fn folder_scrollbar_hugs_the_right_edge_and_fades_apart_from_the_reader_bar() {
	use crate::app::folder::Tree;
	let dir = crate::test_support::TestDir::new();
	for i in 0..40 {
		std::fs::write(dir.path().join(format!("note-{i:02}.md")), SOURCE)
			.unwrap();
	}
	let (mut app, _) = reader(&"Body line.\n\n".repeat(100), 1000.0);
	app.folder.tree = Some(Tree::read(dir.path().into()).unwrap());
	app.set_folder_open(true);
	app.advance_drawers(Instant::now() + std::time::Duration::from_secs(1));
	let drawer = app.folder_rect();
	let inside = (drawer.x + drawer.w / 2.0, drawer.y + drawer.h / 2.0);
	app.pointer_moved(PhysicalPosition::new(
		f64::from(inside.0),
		f64::from(inside.1),
	));
	assert!(
		app.document_scrollbar().is_none(),
		"motion over the folder does not reveal the reader bar"
	);
	let bar = app.folder_bar().expect("the tree overflows");
	let (track, thumb) = bar.bars();
	assert_eq!(track.x + track.w, drawer.x + drawer.w);
	app.interaction
		.pointer
		.move_to((thumb.x + thumb.w / 2.0, thumb.y + thumb.h / 2.0));
	assert_eq!(app.sidebar_edge(), None);
	assert!(!app.begin_sidebar_resize());
	app.pointer_pressed();
	assert!(app.interaction.panels.sidebar().drag().is_none());
	assert!(app.folder.grab.is_some());
	app.folder.grab = None;
	let start = Instant::now();
	app.folder.show_scrollbar(start);
	let linger = start + super::super::viewport::SCROLLBAR_LINGER;
	assert_eq!(app.folder.scrollbar_opacity_at(linger), 1.0);
	app.folder_scrollbar_tick(linger);
	let halfway = linger + super::super::viewport::SCROLLBAR_FADE / 2;
	assert!(app.folder.scrollbar_opacity_at(halfway) > 0.0);
	assert!(app.folder.scrollbar_opacity_at(halfway) < 1.0);
	app.folder_scrollbar_tick(halfway);
	assert!(app.folder_bar().is_some());
	app.folder_scrollbar_tick(linger + super::super::viewport::SCROLLBAR_FADE);
	assert!(app.folder_bar().is_none());
	app.scroll_folder(100.0);
	assert!(app.folder_bar().is_some());
	let reading = (f64::from(drawer.x + drawer.w + 100.0), 400.0);
	app.pointer_moved(PhysicalPosition::new(reading.0, reading.1));
	assert!(app.document_scrollbar().is_some());
}

#[test]
fn a_wide_document_scrollbar_repaints_from_its_whole_track() {
	use markview_layout::style::Stylesheet;
	let (mut app, _) = reader(&"Body line.\n\n".repeat(100), 760.0);
	app.preferences.values.stylesheet = Arc::new(
		Stylesheet::parse(
			"format_version=4\nversion=1\n[[rule]]\nwhen=['scrollbar']\nthickness=30.0",
		)
		.unwrap(),
	);
	let width = app.dimensions().0;
	app.show_document_scrollbar(Instant::now());
	let (track, _) = app.document_scrollbar().unwrap().bars();
	assert_eq!(track.x + track.w, width);
	let hover = (track.x + 1.0, track.y + 10.0);
	let reading = (500.0, 400.0);
	assert!(
		hover.0 < width - 16.0,
		"the track reaches past the old edge"
	);

	app.interaction.pointer.move_to(reading);
	assert!(app.pointer_move_repaints(hover, false));
	app.interaction.pointer.move_to(hover);
	assert!(app.pointer_move_repaints(reading, false));
}

/// The footer names the open document while the reader is idle, and the label
/// carries the whole path, so a press copies it even where the band had to
/// trim it to fit. A hover hint, a timed status and an empty session each take
/// the slot back.
#[test]
fn an_idle_footer_names_the_document_and_offers_its_whole_path() {
	let (mut app, _) = reader("Body line.\n", 900.0);
	let path = PathBuf::from("/Users/reader/Documents/markview/notes.md");
	app.readers.session.path = Some(path.clone());
	let (_, height, _) = app.dimensions();
	let path_button = |app: &mut App<StubProxy>| {
		app.buttons().into_iter().find(|button| {
			button.action == Command::Document(DocumentCommand::CopyPath)
		})
	};

	assert!(
		path_button(&mut app).is_none(),
		"the footer path is off by default"
	);
	app.action(Command::Document(DocumentCommand::CopyPath));
	assert!(
		app.status.message().is_empty(),
		"the disabled path copies nothing"
	);
	app.preferences.values.footer_path = true;
	let found =
		path_button(&mut app).expect("an idle footer with a document names it");
	// The label carries the whole path, so a copy never depends on what fit.
	assert_eq!(found.label, &*path.to_string_lossy());
	assert_eq!(found.rect.y, height - super::super::BOTTOM);

	// A hover hint and a timed status each take the slot back.
	app.interaction.pointer.set_hover(
		Some(HoveredLink {
			url: "https://example.com".into(),
			target: markview_layout::scene::LinkTarget::Url(
				"https://example.com".into(),
			),
			block: markview_document::BlockId::new(1).unwrap(),
			id: LinkId::Inline(
				markview_document::LinkOccurrenceId::new(1).unwrap(),
			),
		}),
		None,
	);
	assert!(path_button(&mut app).is_none());
	app.interaction.pointer.clear_hover();
	app.status.set("Copied selection", false, 3);
	assert!(path_button(&mut app).is_none());

	// A session with no document shows nothing, so there is nothing to copy.
	app.status.clear();
	app.readers.session.path = None;
	assert!(path_button(&mut app).is_none());
	app.action(Command::Document(DocumentCommand::CopyPath));
	assert!(app.status.message().is_empty());

	app.readers.session.path = Some(path);
	app.action(Command::Document(DocumentCommand::CopyPath));
	assert!(!app.status.message().is_empty());

	// A web page is named by its URL; its session path is synthetic.
	app.status.clear();
	let url = "https://example.org/blog/post";
	app.readers.session.path = Some(crate::app::web_page::web_path(url));
	app.readers.session.security =
		crate::security::Security::web(url.to_owned());
	let found = path_button(&mut app).expect("a web page names its URL");
	assert_eq!(&*found.label, url);
}

#[test]
fn scrolled_content_paints_to_both_viewport_edges() -> anyhow::Result<()> {
	use crate::render::{Renderer, Theme, View};
	let (mut app, _) =
		reader(&format!("```\n{}\n```", "body\n".repeat(100)), 760.0);
	app.readers.session.scrolling.offset = 100.0;
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	for theme in [Theme::Light, Theme::Dark] {
		for (notice, search) in [(false, false), (true, true)] {
			app.readers.session.remote_deferred = usize::from(notice);
			app.readers.session.search.open = search;
			let geometry = app.view_geometry();
			for scale in [1.0, 1.25, 2.0] {
				let view = View {
					width: (geometry.width * scale) as u32,
					height: (geometry.height * scale) as u32,
					scale,
					left: geometry.left,
					top: geometry.top,
					bottom: geometry.bottom,
					scroll: geometry.scroll,
					theme,
					horizontal: &app.readers.session.display.horizontal,
					selection: None,
					revision: 1,
					right: 0.0,
					hovered_link: None,
					held_overflow: None,
				};
				let target = renderer.offscreen(view.width, view.height);
				let submission = renderer.render(
					&app.readers.session.display.snapshot,
					&view,
					&[],
					&target.create_view(&Default::default()),
				)?;
				renderer.wait(Some(submission))?;
				let pixels = renderer.read_pixels(&target)?;
				let pixel = |x: u32, y: u32| {
					let i = ((y * view.width + x) * 4) as usize;
					&pixels.rgba[i..i + 4]
				};
				let x = ((geometry.left + 4.0) * scale) as u32;
				let top = (app.content_top() * scale).ceil() as u32;
				let bottom =
					((geometry.height - app.bottom()) * scale).floor() as u32;
				let background = pixel(x, (top + bottom) / 2);
				assert_ne!(background, pixel(0, top));
				for y in [top, top + 1, bottom - 2, bottom - 1] {
					assert_eq!(
						pixel(x, y),
						background,
						"gap at {y}, scale {scale}, {theme:?}"
					);
				}
				let above = (app.content_top() * scale).floor() as u32 - 1;
				for y in [above, bottom] {
					assert_eq!(
						pixel(x, y),
						pixel(0, y),
						"content escaped the clip at {y}"
					);
				}
			}
		}
	}
	Ok(())
}

/// An update the reader will accept: same path, same version, complete.
fn update(
	path: PathBuf,
	document: Arc<crate::loaded::LoadedDocument>,
	layout: LayoutSnapshot,
	content_version: u64,
) -> Event {
	Event::Ready(Box::new(Update {
		version: 1,
		path,
		result: Some(Ok(ReaderSnapshot {
			blocked_images: Default::default(),
			document,
			layout,
			content_version,
			complete: true,
			parse_complete: true,
			remote_deferred: 0,
		})),
		requested: Instant::now(),
		read_ms: 0.0,
		parse_ms: 0.0,
		layout_ms: 0.0,
		counts: None,
	}))
}

#[test]
fn disclosure_toggles_keep_geometry_and_survive_an_old_worker_publication() {
	let (mut app, document) = reader(
		"<details>\n<summary>Summary</summary>\n\n```\nabcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz\n```\n\nHidden words.\n\n</details>\n\nFollowing paragraph.",
		240.0,
	);
	let path = PathBuf::from("/tmp/markview-retained-flow-test.md");
	app.readers.session.path = Some(path.clone());
	app.readers.session.version = 1;
	let stale = app.readers.session.display.snapshot.clone();
	let geometry = stale.blocks[0].layout.clone();
	let id = document.blocks()[0].id();
	app.toggle_details(id);
	assert_eq!(app.readers.session.version, 1);
	assert!(Arc::ptr_eq(
		&geometry,
		&app.readers.session.display.snapshot.blocks[0].layout
	));
	assert!(app.readers.session.display.snapshot.height > stale.height);
	app.interaction.selection =
		app.readers.session.display.snapshot.select_all(1);
	let selected = app.selected_text().unwrap();
	assert!(selected.contains("Hidden words."));
	app.readers.session.display.horizontal.insert((0, 0), 10.0);
	app.toggle_details(id);
	assert!(!app.selected_text().unwrap().contains("Hidden words."));
	app.toggle_details(id);
	assert_eq!(app.selected_text().unwrap(), selected);
	assert_eq!(
		app.readers.session.display.horizontal.get(&(0, 0)),
		Some(&10.0)
	);
	app.handle_user_event(&StubLoop, update(path, document, stale, 1));
	assert!(app.selected_text().unwrap().contains("Hidden words."));
	assert!(Arc::ptr_eq(
		&geometry,
		&app.readers.session.display.snapshot.blocks[0].layout
	));
	assert_eq!(app.readers.session.details_open.get(&id), Some(&true));
}

#[test]
fn a_copy_takes_the_reading_text_and_a_stale_selection_takes_nothing() {
	let (mut app, _) = reader(SOURCE, 760.0);
	assert_eq!(app.selected_text(), None, "nothing is selected yet");

	app.interaction.selection = Some(selection(
		position(&app.readers.session.display.snapshot, 0, 0),
		position(&app.readers.session.display.snapshot, 0, 16),
	));
	assert_eq!(app.selected_text().as_deref(), Some("First paragraph."));

	// An empty selection names a position but covers no character.
	app.interaction.selection = Some(selection(
		position(&app.readers.session.display.snapshot, 0, 5),
		position(&app.readers.session.display.snapshot, 0, 5),
	));
	assert_eq!(app.selected_text(), None);

	// The layout rejects a selection tagged with a revision it never produced,
	// so a stale one copies nothing rather than the wrong reading text.
	app.interaction.selection = Some(selection(
		SemanticPosition {
			revision: markview_document::DocumentRevision::fresh(),
			..position(&app.readers.session.display.snapshot, 0, 0)
		},
		SemanticPosition {
			revision: markview_document::DocumentRevision::fresh(),
			..position(&app.readers.session.display.snapshot, 0, 16)
		},
	));
	assert_eq!(app.selected_text(), None);

	// A selection that spans blocks joins them with the separator.
	let whole = app.readers.session.display.snapshot.select_all(1).unwrap();
	app.interaction.selection = Some(whole);
	assert_eq!(
		app.selected_text().as_deref(),
		Some(SOURCE),
		"the whole document, paragraphs joined by the separator"
	);
}

#[test]
fn dragging_into_the_margin_scrolls_at_a_frame_rate_independent_speed() {
	let (mut app, _) = reader(&"Body line.\n\n".repeat(200), 760.0);
	// Scrolled away from the top, so dragging above the text has somewhere to
	// travel.
	app.readers.session.scrolling.offset = 100.0;
	app.interaction.selection = Some(selection(
		position(&app.readers.session.display.snapshot, 0, 0),
		position(&app.readers.session.display.snapshot, 0, 4),
	));
	app.interaction.pointer.press(Drag {
		start: Point::new(100.0, 100.0),
		link: None,
		grain: Grain::Char,
		base: None,
	});
	app.interaction.pointer.set_dragged(true);
	app.interaction.pointer.move_to((100.0, TOP + 4.0));

	app.update_drag();
	let scroll = app.readers.session.scrolling.offset;
	let now = Instant::now();
	assert!(app.advance_animations(now, Duration::from_millis(16)));
	assert_eq!(
		app.readers.session.scrolling.offset,
		scroll - 14.0,
		"16 ms at 875 px/s travels one 14 px step"
	);
	assert!(app.advance_animations(now, Duration::from_millis(16)));

	// Out of the margin and short of the text, motion stops.
	app.interaction.pointer.move_to((100.0, 400.0));
	app.update_drag();
	assert!(!app.advance_animations(now, Duration::from_millis(16)));
}

/// The window point at the centre of the first cluster of `block`, as the
/// renderer maps document coordinates onto the window.
fn point_over(app: &App<StubProxy>, block: usize) -> (f32, f32) {
	let geometry = app.view_geometry();
	let placed = &app.readers.session.display.snapshot.blocks[block];
	let cluster = &placed.layout.text[0].clusters.at(0);
	(
		geometry.left + cluster.rect.x + cluster.rect.w * 0.5,
		geometry.top + placed.y + cluster.rect.y + cluster.rect.h * 0.5
			- geometry.scroll,
	)
}

/// One physical drag: move there, press, move elsewhere, release.
fn physical_drag(app: &mut App<StubProxy>, from: (f32, f32), to: (f32, f32)) {
	// A tap holds mouse input back for a moment; this drives the mouse path.
	app.gestures.allow_mouse();
	let moved = |at: (f32, f32)| WindowEvent::CursorMoved {
		device_id: DeviceId::from_raw(0),
		position: PhysicalPosition::new(f64::from(at.0), f64::from(at.1)),
	};
	let button = |state| WindowEvent::MouseInput {
		device_id: DeviceId::from_raw(0),
		button: MouseButton::Left,
		state,
	};
	for event in [
		moved(from),
		button(ElementState::Pressed),
		moved(to),
		button(ElementState::Released),
	] {
		app.handle_window_event(&StubLoop, WindowId::from_raw(0), event);
	}
}

/// One physical click at a point: move there, press, release in place.
fn physical_click(app: &mut App<StubProxy>, at: (f32, f32)) {
	physical_drag(app, at, at);
}

#[test]
fn desktop_sidebar_toggle_requires_an_open_folder_independently_of_files() {
	let dir = crate::test_support::TestDir::new();
	for file_open in [false, true] {
		let (mut app, _) = reader("", 320.);
		app.tab_strip.phone = false;
		if file_open {
			app.readers.open(dir.path().join("note.md"), Instant::now());
		}
		let base = app.frame_layout().tabs;
		assert!(app.frame_layout().sidebar_toggle.is_none());
		assert!(
			!app.buttons()
				.iter()
				.any(|b| b.action == Command::Chrome(ChromeCommand::Folder))
		);

		app.folder.tree =
			Some(crate::app::folder::Tree::read(dir.path().into()).unwrap());
		assert!(app.frame_layout().sidebar_toggle.is_some());
		let button = app
			.buttons()
			.into_iter()
			.find(|b| b.action == Command::Chrome(ChromeCommand::Folder))
			.unwrap();
		let icon = button.icon.unwrap();
		let painted = |app: &mut App<StubProxy>| {
			app.overlay().iter().any(|draw| {
				matches!(draw,
				crate::layout::Draw::Icon { paths, .. } if std::ptr::eq(*paths, icon))
			})
		};
		assert!(painted(&mut app));

		app.folder.tree = None;
		assert_eq!(app.frame_layout().tabs, base);
		assert!(
			!app.buttons()
				.iter()
				.any(|b| b.action == Command::Chrome(ChromeCommand::Folder))
		);
		assert!(!painted(&mut app));

		app.tab_strip.phone = true;
		assert!(
			app.buttons()
				.iter()
				.any(|b| b.action == Command::Chrome(ChromeCommand::Tabs))
		);
	}
}

#[test]
fn folder_collapse_all_clears_nested_expansion_and_scroll_on_both_layouts() {
	use crate::app::folder::Tree;
	let dir = crate::test_support::TestDir::new();
	std::fs::create_dir_all(dir.path().join("notes/nested")).unwrap();
	std::fs::write(dir.path().join("notes/nested/Note.md"), SOURCE).unwrap();
	for phone in [false, true] {
		let (mut app, _) = reader(SOURCE, 320.);
		app.tab_strip.phone = phone;
		let mut tree = Tree::read(dir.path().into()).unwrap();
		tree.toggle(0);
		tree.toggle(1);
		assert_eq!(tree.rows().len(), 3);
		app.folder.tree = Some(tree);
		app.set_folder_open(true);
		app.advance_drawers(Instant::now() + Duration::from_secs(1));
		let buttons = app.buttons();
		assert_eq!(
			buttons
				.iter()
				.filter(
					|b| b.action == Command::Chrome(ChromeCommand::OpenFolder)
				)
				.count(),
			usize::from(phone),
		);
		let collapse = buttons
			.iter()
			.find(|b| {
				b.action == Command::Chrome(ChromeCommand::FolderCollapseAll)
			})
			.unwrap();
		let path = app.readers.session.path.clone();
		app.folder.scroll = 80.0.into();
		app.folder.grab = Some(4.);
		physical_click(
			&mut app,
			(
				collapse.rect.x + collapse.rect.w / 2.,
				collapse.rect.y + collapse.rect.h / 2.,
			),
		);
		let tree = app.folder.tree.as_ref().unwrap();
		assert_eq!(tree.rows(), &[0]);
		assert!(tree.collapsed(0) && tree.collapsed(1));
		assert_eq!(app.folder.scroll.offset(), 0.);
		assert!(app.folder.grab.is_none());
		assert_eq!(app.readers.session.path, path);
		assert_eq!(app.phone_folder_open(), phone);
		assert_eq!(app.folder.open, !phone);
		app.action(Command::Chrome(ChromeCommand::FolderEntry(0)));
		assert_eq!(app.folder.tree.as_ref().unwrap().rows(), &[0, 1]);
	}
}

#[test]
fn folder_toggles_keep_a_visible_parent_in_place() {
	use crate::app::folder::Tree;
	let dir = crate::test_support::TestDir::new();
	for i in 0..30 {
		std::fs::create_dir(dir.path().join(format!("folder-{i:02}"))).unwrap();
	}
	for i in 0..3 {
		std::fs::write(
			dir.path().join(format!("folder-29/note-{i}.md")),
			SOURCE,
		)
		.unwrap();
	}
	for phone in [false, true] {
		let (mut app, _) = reader(SOURCE, 320.);
		app.tab_strip.phone = phone;
		let mut tree = Tree::read(dir.path().into()).unwrap();
		let parent = tree
			.entries
			.iter()
			.position(|e| e.path.ends_with("folder-29"))
			.unwrap();
		tree.toggle(parent);
		app.folder.tree = Some(tree);
		app.set_folder_open(true);
		app.advance_drawers(Instant::now() + Duration::from_secs(1));
		let list = app.folder.list(app.folder_rect(), Instant::now());
		let offset = list.content_height - list.viewport.h;
		assert!(offset > 0.);
		app.scroll_folder(offset);
		let parent_rect = |app: &App<StubProxy>, now: Instant| {
			let list = app.folder.list(app.folder_rect(), now);
			let row = app
				.folder
				.list_rows(&list, now)
				.into_iter()
				.find(|row| row.index == parent)
				.unwrap();
			list.slot_rect(row.slot)
		};
		let original = parent_rect(&app, Instant::now());
		for elapsed in [0, 40, 0, 80, 0, 180] {
			app.action(Command::Chrome(ChromeCommand::FolderEntry(parent)));
			let now = app.folder.freeze_rows(Duration::from_millis(elapsed));
			app.advance_drawers(now);
			assert_eq!(app.folder.scroll.offset(), offset);
			assert_eq!(parent_rect(&app, now), original);
			let button = app
				.buttons()
				.into_iter()
				.find(|b| {
					b.action
						== Command::Chrome(ChromeCommand::FolderEntry(parent))
				})
				.unwrap();
			assert_eq!(button.rect.y, original.y);
		}
		app.advance_drawers(Instant::now() + Duration::from_secs(1));
		assert_eq!(parent_rect(&app, Instant::now()), original);

		app.scroll_folder(10_000.);
		let bottom = app.folder.scroll.offset();
		app.action(Command::Chrome(ChromeCommand::FolderCollapseAll));
		assert_eq!(app.folder.scroll.offset(), bottom);
		let mut previous = bottom;
		for elapsed in [40, 80] {
			let now = app.folder.freeze_rows(Duration::from_millis(elapsed));
			app.advance_drawers(now);
			let offset = app.folder.scroll.offset();
			assert!(offset < previous && offset > 29. * 28.);
			previous = offset;
		}
		app.advance_drawers(Instant::now() + Duration::from_secs(1));
		assert_eq!(app.folder.scroll.offset(), 29. * 28.);
	}
}

#[test]
fn folder_reveal_survives_the_expanding_scroll_range() {
	use crate::app::folder::Tree;
	let dir = crate::test_support::TestDir::new();
	let root = dir.path().to_owned();
	std::fs::create_dir(root.join("notes")).unwrap();
	for i in 0..60 {
		std::fs::write(root.join(format!("notes/note-{i:02}.md")), SOURCE)
			.unwrap();
	}
	for phone in [false, true] {
		let (mut app, _) = reader(SOURCE, 320.);
		app.tab_strip.phone = phone;
		app.folder.tree = Some(Tree::read(root.clone()).unwrap());
		app.set_folder_open(true);
		app.advance_drawers(Instant::now() + Duration::from_secs(1));
		app.readers.session.path = Some(root.join("notes/note-59.md"));
		app.expand_folder_to_tab();
		assert_eq!(app.folder.tree.as_ref().unwrap().rows().len(), 61);
		app.folder.freeze_rows(Duration::from_millis(1));
		app.advance_drawers(Instant::now());
		app.folder.freeze_rows(Duration::from_millis(40));
		app.advance_drawers(Instant::now());
		app.advance_drawers(Instant::now() + Duration::from_secs(1));
		let tree = app.folder.tree.as_ref().unwrap();
		let target = tree
			.entries
			.iter()
			.position(|e| e.path.ends_with("note-59.md"))
			.unwrap();
		assert!(app.folder.scroll.offset() > 0.);
		assert!(
			app.buttons().iter().any(|b| b.action
				== Command::Chrome(ChromeCommand::FolderEntry(target)))
		);
	}
}

#[test]
fn phone_sidebar_shares_one_shell_and_keeps_each_list_and_selected_page() {
	use crate::{
		app::folder::Tree,
		state::{PanelPage, SidebarTab},
	};
	let (mut app, _) = reader(SOURCE, 320.);
	app.tab_strip.phone = true;
	app.preferences.values.tabs_width = 360.;
	app.preferences.values.folder_width = 240.;
	let dir = crate::test_support::TestDir::new();
	for i in 0..80 {
		std::fs::write(dir.path().join(format!("note-{i:02}.md")), "# Note")
			.unwrap();
	}
	app.folder.tree = Some(Tree::read(dir.path().into()).unwrap());
	for i in 0..30 {
		app.readers
			.open(dir.path().join(format!("note-{i:02}.md")), Instant::now());
	}
	app.action(Command::Chrome(ChromeCommand::Tabs));
	let reveal = app.tabs_reveal();
	app.action(Command::Chrome(ChromeCommand::SidebarTab(
		SidebarTab::Folder,
	)));
	assert!(app.tabs_reveal() >= reveal);
	assert!(app.tab_strip.animating());
	assert!(!app.folder.animating());
	app.advance_drawers(Instant::now() + Duration::from_secs(1));
	assert_eq!(app.folder_rect().w, 360.);
	assert_eq!(
		app.folder_rect(),
		crate::app::chrome::tab_drawer::folder_rect(
			crate::app::chrome::tab_drawer::rect(1200., 800., 360.)
		)
	);
	assert!(app.phone_folder_open());
	assert!(!app.folder.open);
	app.scroll_panel(250.);
	let folder_scroll = app.folder.scroll.offset();
	assert!(folder_scroll > 0.);
	let select_page = |app: &mut App<StubProxy>, tab| {
		let button = app
			.buttons()
			.into_iter()
			.find(|b| {
				b.action == Command::Chrome(ChromeCommand::SidebarTab(tab))
			})
			.unwrap();
		physical_click(
			app,
			(
				button.rect.x + button.rect.w / 2.,
				button.rect.y + button.rect.h / 2.,
			),
		);
	};
	select_page(&mut app, SidebarTab::Tabs);
	app.scroll_panel(140.);
	let tab_scroll = app.tab_strip.drawer_scroll.offset();
	assert!(tab_scroll > 0.);
	assert_eq!(app.folder.scroll.offset(), folder_scroll);
	select_page(&mut app, SidebarTab::Folder);
	assert_eq!(app.folder.scroll.offset(), folder_scroll);
	let buttons = app.buttons();
	assert!(!buttons.iter().any(|b| matches!(
		b.action,
		Command::Chrome(ChromeCommand::Folder)
			| Command::Chrome(ChromeCommand::SelectTab(_))
			| Command::Chrome(ChromeCommand::CloseTab(_))
			| Command::Document(DocumentCommand::Open)
	)));
	assert_eq!(
		buttons
			.iter()
			.filter(|b| b.action == Command::Chrome(ChromeCommand::OpenFolder))
			.count(),
		1
	);
	assert_eq!(
		buttons
			.iter()
			.map(|b| b.id)
			.collect::<std::collections::HashSet<_>>()
			.len(),
		buttons.len()
	);
	app.android_back();
	assert_eq!(app.interaction.panel, PanelPage::Closed);
	app.action(Command::Chrome(ChromeCommand::Tabs));
	assert!(app.phone_folder_open());
	assert_eq!(app.folder.scroll.offset(), folder_scroll);
	assert_eq!(app.tab_strip.drawer_scroll.offset(), tab_scroll);
	let file = app
		.folder
		.tree
		.as_ref()
		.unwrap()
		.entries
		.iter()
		.position(|e| e.path.ends_with("note-00.md"))
		.unwrap();
	app.action(Command::Chrome(ChromeCommand::FolderEntry(file)));
	assert_eq!(app.interaction.panel, PanelPage::Closed);
	assert!(
		app.readers
			.session
			.path
			.as_ref()
			.unwrap()
			.ends_with("note-00.md")
	);
}

#[test]
fn android_configuration_closes_the_tabs_drawer_with_its_slide() {
	use crate::state::PanelPage;
	let (mut app, _) = reader(SOURCE, 760.0);

	// A settled-open drawer closes from fully revealed.
	app.show_panel(PanelPage::Tabs);
	app.advance_drawers(Instant::now() + Duration::from_secs(1));
	assert_eq!(app.tabs_reveal(), 1.0);
	assert!(!app.tab_strip.animating());
	app.handle_user_event(&StubLoop, Event::AndroidConfiguration);
	assert_eq!(app.interaction.panel, PanelPage::Closed);
	assert!(app.tab_strip.animating());
	app.tab_strip.freeze_animation(Duration::from_millis(110));
	assert!((app.tabs_reveal() - 0.125).abs() < 0.01);
	app.advance_drawers(Instant::now() + Duration::from_secs(1));
	assert_eq!(app.tabs_reveal(), 0.0);
	assert!(!app.tab_strip.animating());

	// A drawer caught mid-open retargets from the reveal on screen to zero.
	app.show_panel(PanelPage::Tabs);
	app.tab_strip.freeze_animation(Duration::from_millis(110));
	let mid = app.tabs_reveal();
	assert!((mid - 0.875).abs() < 0.01);
	app.handle_user_event(&StubLoop, Event::AndroidConfiguration);
	assert_eq!(app.interaction.panel, PanelPage::Closed);
	assert!(app.tab_strip.animating());
	assert!(
		(app.tabs_reveal() - mid).abs() < 0.01,
		"the close continues from the reveal already on screen"
	);
	app.tab_strip.freeze_animation(Duration::from_millis(96));
	assert!(app.tabs_reveal() < mid);
	app.advance_drawers(Instant::now() + Duration::from_secs(1));
	assert_eq!(app.tabs_reveal(), 0.0);
}

#[test]
fn phone_sidebar_offers_folder_selection_before_a_tree_exists_and_stays_phone_only()
 {
	use crate::state::{PanelPage, SidebarTab};
	let (mut app, _) = reader(SOURCE, 320.);
	app.tab_strip.phone = true;
	app.action(Command::Chrome(ChromeCommand::SidebarTab(
		SidebarTab::Folder,
	)));
	app.tab_strip.stop_animation();
	assert!(app.phone_folder_open());
	let buttons = app.buttons();
	assert!(
		buttons
			.iter()
			.any(|b| b.action == Command::Chrome(ChromeCommand::OpenFolder))
	);
	assert!(!buttons.iter().any(|b| matches!(
		b.action,
		Command::Chrome(ChromeCommand::FolderEntry(_))
			| Command::Chrome(ChromeCommand::SelectTab(_))
	)));
	assert!(!app.overlay().is_empty());
	app.action(Command::Chrome(ChromeCommand::Tabs));
	app.tab_strip.phone = false;
	app.action(Command::Chrome(ChromeCommand::SidebarTab(SidebarTab::Tabs)));
	app.action(Command::Chrome(ChromeCommand::Tabs));
	assert_eq!(app.interaction.panel, PanelPage::Closed);
	assert!(!app.buttons().iter().any(|b| matches!(
		b.action,
		Command::Chrome(ChromeCommand::Tabs)
			| Command::Chrome(ChromeCommand::SidebarTab(_))
	)));
}

#[test]
fn desktop_sidebar_drags_resize_independently_and_capture_the_release() {
	use crate::{app::folder::Tree, settings::Sidebar, state::PanelPage};
	let (mut app, _) = reader("# Heading\n\nReading text.", 760.);
	let dir = crate::test_support::TestDir::new();
	std::fs::write(dir.path().join("note.md"), "# Note").unwrap();
	app.folder.tree = Some(Tree::read(dir.path().into()).unwrap());
	app.folder.open = true;
	let scroll = app.readers.session.scrolling.offset;
	physical_drag(&mut app, (262., 200.), (362., 200.));
	assert_eq!(app.preferences.values.folder_width, 360.);
	assert_eq!(app.folder_inset(), 360.);
	assert_eq!(app.chrome().outline_drawer().w, 300.);
	assert!(app.options().width <= 800.);
	assert!(app.interaction.pointer.drag().is_none());
	assert!(app.interaction.panels.sidebar().drag().is_none());
	assert!(app.interaction.selection.is_none());
	assert_eq!(app.readers.session.scrolling.offset, scroll);
	assert_eq!(app.preferences.values.outline_width, 300.);
	app.interaction.overlays.outline.set_open(true);
	physical_drag(&mut app, (900., 200.), (820., 200.));
	assert_eq!(app.preferences.values.outline_width, 380.);
	assert_eq!(app.outline_drawer().w, 380.);
	assert!(app.interaction.overlays.outline.open());
	assert_eq!(app.preferences.values.folder_width, 360.);
	physical_drag(&mut app, (820., 200.), (1500., 200.));
	assert_eq!(app.preferences.values.outline_width, 200.);
	physical_drag(&mut app, (1000., 200.), (-500., 200.));
	assert_eq!(app.preferences.values.outline_width, 600.);
	app.preferences.values.folder_width = 600.;
	app.interaction.pointer.move_to((598., 200.));
	assert_eq!(app.sidebar_edge(), Some(Sidebar::Folder));
	app.interaction.pointer.move_to((602., 200.));
	assert_eq!(app.sidebar_edge(), Some(Sidebar::Outline));
	physical_drag(&mut app, (598., 200.), (558., 200.));
	assert_eq!(app.preferences.values.folder_width, 560.);
	app.preferences.values.folder_width = 360.;
	app.tab_strip.phone = true;
	app.interaction.panel = PanelPage::Tabs;
	physical_drag(&mut app, (320., 200.), (400., 200.));
	assert_eq!(app.preferences.values.tabs_width, 400.);
	assert_eq!(app.interaction.panel, PanelPage::Tabs);
	assert!(
		app.buttons()
			.iter()
			.any(|b| b.action == Command::Chrome(ChromeCommand::Tabs)
				&& b.label.is_empty()
				&& b.rect.x == 400.)
	);
	for sidebar in [Sidebar::Folder, Sidebar::Outline, Sidebar::Tabs] {
		app.action(Command::Settings(SettingsCommand::SidebarWidth(
			sidebar, 1,
		)));
	}
	assert_eq!(app.preferences.values.folder_width, 380.);
	assert_eq!(app.preferences.values.outline_width, 600.);
	assert_eq!(app.preferences.values.tabs_width, 420.);
}

#[test]
fn sidebar_edges_yield_to_overlays_and_cancel_on_focus_loss() {
	use crate::state::{PanelPage, PanelTab};
	let (mut app, _) = reader(SOURCE, 760.);
	app.interaction.overlays.outline.set_open(true);
	app.interaction.pointer.move_to((900., 200.));
	assert!(app.sidebar_edge().is_some());
	app.interaction.panel = PanelPage::Settings(PanelTab::Generic);
	assert!(!app.begin_sidebar_resize());
	app.interaction.panel = PanelPage::Closed;
	app.interaction
		.overlays
		.modal
		.send(Message::Open(Modal::OpenLocal {
			path: "unknown".into(),
			dir: "".into(),
			document_dir: None,
		}));
	assert!(!app.begin_sidebar_resize());
	app.interaction.overlays.modal.send(Message::Dismiss);
	assert!(app.begin_sidebar_resize());
	app.handle_window_event(
		&StubLoop,
		WindowId::from_raw(0),
		WindowEvent::CursorLeft {
			device_id: DeviceId::from_raw(0),
		},
	);
	assert!(app.interaction.panels.sidebar().drag().is_some());
	app.handle_window_event(
		&StubLoop,
		WindowId::from_raw(0),
		WindowEvent::Focused(false),
	);
	assert!(app.interaction.panels.sidebar().drag().is_none());
	app.interaction.pointer.move_to((800., 200.));
	app.drag_sidebar();
	assert_eq!(app.preferences.values.outline_width, 300.);
	app.preferences.values.folder_width = 600.;
	app.preferences.values.outline_width = 600.;
	app.preferences.values.tabs_width = 600.;
	let drawer = crate::app::chrome::tab_drawer::rect(
		320.,
		760.,
		app.preferences.values.tabs_width,
	);
	assert_eq!(drawer.w, 272.);
	assert_eq!(app.preferences.values.tabs_width, 600.);
}

#[test]
fn a_press_and_a_drag_over_text_select_it() {
	let (mut app, _) = reader(
		"One line here.\n\nTwo line here.\n\nThree line here.",
		760.0,
	);
	let from = point_over(&app, 0);
	// Past the first letter of the last paragraph, so the drag covers it.
	let (x, y) = point_over(&app, 2);
	let to = (x + 40.0, y);
	physical_drag(&mut app, from, to);
	let selection =
		app.interaction.selection.expect("a drag over text selects");
	assert!(!selection.is_empty(), "{selection:?}");
	let text = app.selected_text().expect("the drag copies reading text");
	assert!(text.starts_with("One line here."), "{text:?}");
	assert!(text.contains("Two line here."), "{text:?}");
	assert!(text.contains("Three"), "{text:?}");
}

/// The same drag over every kind of content a block can hold, so a change to
/// how a cluster is split cannot pass by only ever seeing plain paragraphs.
#[test]
fn a_drag_selects_across_code_tables_math_and_ligatures() {
	let source = "office and file\n\n```rust\nlet x = 1;\n```\n\n| A | B |\n|---|---|\n| one | two |\n\n$x^2$ and 中文\n\nLast paragraph.";
	let (mut app, _) = reader(source, 760.0);
	let blocks = app.readers.session.display.snapshot.blocks.len();
	assert!(blocks >= 5, "the source laid out as {blocks} blocks");
	let from = point_over(&app, 0);
	let (x, y) = point_over(&app, blocks - 1);
	let to = (x + 60.0, y);
	physical_drag(&mut app, from, to);
	let text = app.selected_text().expect("the drag selects reading text");
	assert!(text.contains("office"), "{text:?}");
	assert!(text.contains("let x = 1;"), "{text:?}");
	assert!(text.contains("one"), "{text:?}");
	assert!(text.contains("中文"), "{text:?}");
}

#[test]
fn a_double_click_selects_the_word_and_a_triple_click_the_paragraph() {
	let (mut app, _) = reader("First one here.\n\nSecond one here.", 760.0);
	let at = point_over(&app, 0);
	physical_click(&mut app, at);
	physical_click(&mut app, at);
	let word = app
		.selected_text()
		.expect("the double click selects a word");
	assert!(
		word.split_whitespace().count() == 1,
		"a word, not a paragraph: {word:?}"
	);
	physical_click(&mut app, at);
	let paragraph = app
		.selected_text()
		.expect("the triple click selects a block");
	assert!(
		paragraph.contains("First one here."),
		"the whole block: {paragraph:?}"
	);
}

#[test]
fn repeated_clicks_toggle_disclosure_titles_but_dragging_selects_them() {
	for (source, title, ofm) in [
		(
			"<details open>\n<summary>Disclosure title</summary>\n\nHidden words.\n\n</details>",
			"Disclosure title",
			false,
		),
		(
			"> [!note]+ Foldable title\n> Hidden words.",
			"Foldable title",
			true,
		),
	] {
		let dialect = markview_commonmark::Dialect {
			ofm,
			..Default::default()
		};
		let (mut app, _) = reader_with_dialect(source, 760.0, dialect);
		let at = point_over(&app, 0);
		let id = app.readers.session.display.snapshot.blocks[0]
			.layout
			.links
			.iter()
			.find_map(|link| match link.target {
				markview_layout::scene::LinkTarget::Disclosure(id) => Some(*id),
				_ => None,
			})
			.expect("a disclosure target");
		for (click, open) in [(1, false), (2, true), (3, false)] {
			physical_click(&mut app, at);
			assert_eq!(
				app.readers.session.details_open.get(&id),
				Some(&open),
				"{title}: click {click} toggles"
			);
			assert_eq!(
				app.selected_text(),
				None,
				"{title}: click {click} does not select"
			);
		}

		physical_drag(&mut app, at, (at.0 + 50.0, at.1));
		let selected = app.selected_text().expect("a title drag selects text");
		assert!(title.contains(&selected), "{title}: selected {selected:?}");
		assert_eq!(app.readers.session.details_open.get(&id), Some(&false));
	}
}

#[test]
fn a_shift_click_extends_from_where_the_press_landed() {
	let (mut app, _) = reader("Alpha beta.\n\nGamma delta.", 760.0);
	let at = point_over(&app, 0);
	physical_click(&mut app, at);
	let split = app.readers.session.display.snapshot.select_all(1).unwrap();
	app.interaction.selection = Some(split);
	app.interaction.pointer.set_modifiers(ModifiersState::SHIFT);
	let next = point_over(&app, 1);
	physical_click(&mut app, next);
	let selection = app.interaction.selection.expect("shift extends");
	assert_eq!(
		selection.anchor.block,
		app.readers.session.display.snapshot.blocks[0].id,
		"the earlier press keeps the anchor"
	);
	assert_eq!(
		selection.focus.block,
		app.readers.session.display.snapshot.blocks[1].id,
		"the shift click moves the focus"
	);
}

#[test]
fn scrolling_moves_what_a_held_press_covers() {
	let (mut app, _) = reader(&"Body line.\n\n".repeat(200), 760.0);
	app.interaction.pointer.move_to((100.0, 200.0));
	let pressed = app.text_at_cursor().expect("text under the pointer");
	app.interaction.begin_selection(pressed, None);
	// Far enough that the press counts as a drag rather than a click.
	app.interaction.pointer.move_to((160.0, 260.0));
	app.update_drag();
	let held = app.interaction.selection.expect("a drag selects");
	assert_eq!(held.anchor, pressed, "the anchor is where the press landed");

	// The wheel moves the text under a pointer that has not moved, so no
	// pointer event arrives to say the focus now covers something else.
	app.scroll_by(100.0);
	let covered = app.text_at_cursor().expect("text under the pointer");
	assert_ne!(covered, held.focus, "the scroll did move the text under it");
	let after = app.interaction.selection.unwrap();
	assert_eq!(
		after.focus, covered,
		"the focus follows the text now under the pointer"
	);
	assert_eq!(
		after.anchor, held.anchor,
		"the anchor stays where the press landed"
	);
}

#[test]
fn an_update_carries_the_selection_into_the_new_layout() {
	let (mut app, document) = reader(SOURCE, 760.0);
	let path = PathBuf::from("/tmp/markview-interaction-test.md");
	app.readers.session.path = Some(path.clone());
	app.readers.session.version = 1;
	app.interaction.selection =
		app.readers.session.display.snapshot.select_all(1);
	let before = app.selected_text().expect("the selection copies");

	// The same reading text laid out at another width moves every block on
	// the page without changing a word of it, so the selection must come
	// across rather than being dropped. The revision moves too, which is what
	// makes the order matter: a selection is rebased against the snapshot that
	// produced it, before the new one is accepted, or it no longer names a
	// revision the layout recognises and is silently dropped.
	let options = LayoutOptions {
		width: 520.0,
		..app.options()
	};
	let layout = LayoutEngine::new().layout(&document, &options);
	app.handle_user_event(&StubLoop, update(path, document, layout, 2));

	assert_eq!(
		app.readers.session.accepted_revision, 2,
		"the update's revision is the one a selection now names"
	);
	assert_eq!(
		app.selected_text().as_deref(),
		Some(before.as_str()),
		"a re-layout of the same reading text keeps the selection"
	);
}

#[test]
fn a_deferred_select_all_resolves_once_the_layout_is_complete() {
	let (mut app, document) = reader(SOURCE, 760.0);
	let path = PathBuf::from("/tmp/markview-select-all-test.md");
	app.readers.session.path = Some(path.clone());
	app.readers.session.version = 1;
	// What `Ctrl+A` leaves behind when the layout is still running: nothing
	// selected yet, and the request waiting for a complete snapshot.
	app.readers.session.layout_pending = true;
	app.readers.session.select_all_pending = true;
	assert_eq!(app.interaction.selection, None);

	let options = LayoutOptions {
		width: 760.0,
		..app.options()
	};
	let layout = LayoutEngine::new().layout(&document, &options);
	app.handle_user_event(&StubLoop, update(path, document, layout, 1));

	assert!(
		!app.readers.session.select_all_pending,
		"the deferred request is consumed"
	);
	let expected = app.readers.session.display.snapshot.extract_text(
		app.readers.session.display.snapshot.select_all(1).unwrap(),
		1,
	);
	assert_eq!(
		app.selected_text().as_deref(),
		Some(expected.as_str()),
		"the completed layout selects the whole document"
	);
}

#[test]
fn wheel_travel_eases_the_settings_panel_and_tab_strip() {
	let wheel = |app: &mut App<StubProxy>| {
		app.handle_window_event(
			&StubLoop,
			WindowId::from_raw(0),
			WindowEvent::MouseWheel {
				device_id: DeviceId::from_raw(0),
				delta: markview_platform::event::MouseScrollDelta::LineDelta(
					0.0, -1.0,
				),
				phase: TouchPhase::Moved,
			},
		);
	};
	let mut app = App::new(
		crate::cli::LaunchOptions {
			mode: Mode::Smoke,
			options: crate::test_support::options(),
			..Default::default()
		},
		StubProxy,
	);
	app.show_panel(crate::state::PanelPage::Settings(
		crate::state::PanelTab::Generic,
	));
	app.interaction.pointer.move_to((700.0, 400.0));
	let (_, max) = app.panel_scroll_range().expect("the page scrolls");
	assert!(max > 0.0);
	assert_eq!(app.preferences.settings_scroll().offset(), 0.0);
	wheel(&mut app);
	assert_eq!(
		app.preferences.settings_scroll().offset(),
		0.0,
		"the wheel starts an ease instead of jumping"
	);
	assert!(app.control_scroll_animating());
	app.advance_control_scroll(Instant::now() + Duration::from_secs(1));
	assert!(app.preferences.settings_scroll().offset() > 0.0);
	assert!(!app.control_scroll_animating());

	app.show_panel(crate::state::PanelPage::Closed);
	let now = Instant::now();
	for index in 0..30 {
		app.readers
			.open(PathBuf::from(format!("/tmp/wheel-tab-{index}.md")), now);
	}
	let layout = app.frame_layout();
	app.interaction
		.pointer
		.move_to((layout.tabs.x + layout.tabs.w / 2.0, 10.0));
	assert_eq!(app.tab_strip.scroll.offset(), 0.0);
	wheel(&mut app);
	assert_eq!(
		app.tab_strip.scroll.offset(),
		0.0,
		"the strip eases under the detent"
	);
	assert!(app.control_scroll_animating());
	app.advance_control_scroll(Instant::now() + Duration::from_secs(1));
	assert!(app.tab_strip.scroll.offset() > 0.0);
	assert!(!app.control_scroll_animating());
}

#[test]
fn a_settings_page_round_trip_preserves_its_state_and_reopening_resets_it() {
	let mut app = App::new(
		crate::cli::LaunchOptions {
			mode: Mode::Smoke,
			options: crate::test_support::options(),
			..Default::default()
		},
		StubProxy,
	);
	app.show_panel(crate::state::PanelPage::Settings(
		crate::state::PanelTab::Generic,
	));
	*app.preferences.settings_scroll_mut() = 120.0.into();
	app.preferences.settings_preview = true;
	// Leaving for the Styles page and returning keeps both: they belong to
	// the settings page model, not to the page being left.
	app.action(Command::Settings(SettingsCommand::Styles));
	app.action(Command::Chrome(ChromeCommand::SettingsTab(
		crate::state::PanelTab::Generic,
	)));
	assert_eq!(app.preferences.settings_scroll().offset(), 120.0);
	assert!(app.preferences.settings_preview);
	// Closing and reopening starts a fresh visit.
	app.action(Command::Chrome(ChromeCommand::Settings));
	assert!(!app.interaction.panel_open());
	app.action(Command::Chrome(ChromeCommand::Settings));
	assert_eq!(app.preferences.settings_scroll().offset(), 0.0);
	assert!(!app.preferences.settings_preview);
}

#[test]
fn grabbing_the_panel_thumb_stops_its_ease() {
	let mut app = App::new(
		crate::cli::LaunchOptions {
			mode: Mode::Smoke,
			options: crate::test_support::options(),
			..Default::default()
		},
		StubProxy,
	);
	app.show_panel(crate::state::PanelPage::Settings(
		crate::state::PanelTab::Generic,
	));
	app.overlay();
	let (_, max) = app.panel_scroll_range().expect("the page scrolls");
	assert!(max > 0.0);
	app.interaction.pointer.move_to((700.0, 400.0));
	app.handle_window_event(
		&StubLoop,
		WindowId::from_raw(0),
		WindowEvent::MouseWheel {
			device_id: DeviceId::from_raw(0),
			delta: markview_platform::event::MouseScrollDelta::LineDelta(
				0.0, -1.0,
			),
			phase: TouchPhase::Moved,
		},
	);
	assert!(app.preferences.settings_scroll().animating());
	let (_, thumb) = app.panel_bar().expect("the page scrolls").bars();
	app.interaction
		.pointer
		.move_to((thumb.x + thumb.w / 2.0, thumb.y + thumb.h / 2.0));
	assert!(app.begin_panel_drag());
	assert!(!app.preferences.settings_scroll().animating());
	let held = app.preferences.settings_scroll().offset();
	app.advance_control_scroll(Instant::now() + Duration::from_secs(1));
	assert_eq!(
		app.preferences.settings_scroll().offset(),
		held,
		"the thumb stayed under the held pointer"
	);
}

#[test]
fn touching_a_panel_stops_its_ease() {
	let mut app = App::new(
		crate::cli::LaunchOptions {
			mode: Mode::Smoke,
			options: crate::test_support::options(),
			..Default::default()
		},
		StubProxy,
	);
	app.show_panel(crate::state::PanelPage::Settings(
		crate::state::PanelTab::Generic,
	));
	app.overlay();
	let (_, max) = app.panel_scroll_range().expect("the page scrolls");
	assert!(max > 0.0);
	app.interaction.pointer.move_to((700.0, 400.0));
	app.handle_window_event(
		&StubLoop,
		WindowId::from_raw(0),
		WindowEvent::MouseWheel {
			device_id: DeviceId::from_raw(0),
			delta: markview_platform::event::MouseScrollDelta::LineDelta(
				0.0, -1.0,
			),
			phase: TouchPhase::Moved,
		},
	);
	assert!(app.preferences.settings_scroll().animating());
	let at = (700.0, 400.0);
	app.handle_touch(Touch {
		device_id: DeviceId::from_raw(0),
		id: 1,
		phase: TouchPhase::Started,
		location: PhysicalPosition::new(at.0, at.1),
		force: None,
	});
	assert!(
		!app.preferences.settings_scroll().animating(),
		"the captured panel stopped easing under the finger"
	);
	let held = app.preferences.settings_scroll().offset();
	app.advance_control_scroll(Instant::now() + Duration::from_secs(1));
	assert_eq!(app.preferences.settings_scroll().offset(), held);
}

#[test]
fn tab_hits_follow_the_close_slide() {
	let (mut app, _) = reader(SOURCE, 900.0);
	let now = Instant::now();
	for index in 0..3 {
		app.readers
			.open(PathBuf::from(format!("/tmp/close-tab-{index}.md")), now);
	}
	let before = *app.tab_layout().rects.last().unwrap();
	let last = app.readers.entries().len() - 2;
	app.action(Command::Chrome(ChromeCommand::CloseTab(1)));
	assert!(app.tab_strip.animating());
	app.tab_strip.freeze_slide(Duration::ZERO);
	let at = (before.x + before.w - 4.0, before.y + before.h / 2.0);
	app.interaction.pointer.move_to(at);
	assert_eq!(app.tab_close_at_cursor(), Some(last));
	app.interaction
		.pointer
		.move_to((before.x + before.w / 2.0, at.1));
	assert_eq!(app.tab_at_cursor(), Some(last));
}

#[test]
fn opening_a_tab_grows_its_card_from_the_slot() {
	use crate::security::{Security, Trust};
	use crate::state::TabPlacement;
	let dir = crate::test_support::TestDir::new();
	let (mut app, _) = reader(SOURCE, 900.0);
	let now = Instant::now();
	for index in 0..3 {
		let path = dir.path().join(format!("tab-{index}.md"));
		std::fs::write(&path, SOURCE).unwrap();
		app.readers.open(path, now);
	}
	// A foreground open inserts after the selected tab, so tab 0 leaves room
	// at the middle of the strip.
	app.select_tab(0);
	app.normalize_tab_scroll();
	let before = app.tab_layout().rects.clone();
	let path = dir.path().join("opened.md");
	std::fs::write(&path, SOURCE).unwrap();
	app.open_document(path, Security::local(Trust::Trusted));
	assert!(app.tab_strip.animating());
	app.tab_strip.freeze_slide(Duration::ZERO);
	assert_eq!(app.readers.active(), 1);
	let shown = app.tab_layout().rects.clone();
	assert_eq!(shown.len(), 4);
	assert_eq!(shown[1].w, 0.0);
	assert_eq!(shown[1].x, before[1].x);
	assert_eq!(shown[0], before[0]);
	assert_eq!(shown[2], before[1], "the displaced tab starts where it was");
	assert_eq!(shown[3], before[2]);

	// A background open inserts in the same slot without switching tabs.
	app.tab_strip.stop_animation();
	app.select_tab(0);
	app.normalize_tab_scroll();
	let before = app.tab_layout().rects.clone();
	let path = dir.path().join("background.md");
	std::fs::write(&path, SOURCE).unwrap();
	app.open_markdown(
		path,
		None,
		TabPlacement::Background,
		Security::local(Trust::Trusted),
	);
	assert!(app.tab_strip.animating());
	app.tab_strip.freeze_slide(Duration::ZERO);
	assert_eq!(app.readers.active(), 0);
	let shown = app.tab_layout().rects.clone();
	assert_eq!(shown.len(), before.len() + 1);
	assert_eq!(shown[1].w, 0.0);
	assert_eq!(shown[1].x, before[1].x);
	assert_eq!(shown[2], before[1]);
	assert_eq!(shown[3], before[2]);
}

/// A drag started mid-open or mid-close snaps the strip to rest before it
/// measures the grab, so the gap it opens starts from one stable layout instead
/// of chasing the slide.
#[test]
fn starting_a_tab_drag_clears_the_open_slide() {
	use crate::security::{Security, Trust};
	let dir = crate::test_support::TestDir::new();
	let (mut app, _) = reader(SOURCE, 900.0);
	let now = Instant::now();
	for index in 0..3 {
		let path = dir.path().join(format!("slide-tab-{index}.md"));
		std::fs::write(&path, SOURCE).unwrap();
		app.readers.open(path, now);
	}
	app.select_tab(0);
	app.normalize_tab_scroll();
	let path = dir.path().join("opened.md");
	std::fs::write(&path, SOURCE).unwrap();
	app.open_document(path, Security::local(Trust::Trusted));
	assert!(app.tab_strip.animating(), "the open slide is in flight");
	app.tab_strip.freeze_slide(Duration::from_millis(10));
	// The displaced tab still sits near where it was before the open, so a
	// press there would grab it from a position its drag never keeps.
	let mid_slide = app.tab_layout().rects[2];
	let at = (mid_slide.x + 10.0, mid_slide.y + mid_slide.h / 2.0);
	app.interaction.pointer.move_to(at);
	app.begin_tab_drag(2);
	let drag = app.tab_strip.drag.expect("the press grabs the tab");
	let resting = app.displayed_tab_layout().rects[2].x;
	assert_eq!(
		drag.grab,
		at.0 - resting,
		"the grab keeps its distance to the tab at rest"
	);
	assert!(
		(drag.grab - (at.0 - mid_slide.x)).abs() > 1.0,
		"the grab comes from the resting layout, not the slide"
	);
	assert!(!app.tab_strip.animating(), "the open slide is gone");
}

#[test]
fn tab_hits_follow_the_gap_that_closes_after_a_drag() {
	let (mut app, _) = reader(SOURCE, 900.0);
	let now = Instant::now();
	for index in 0..3 {
		app.readers
			.open(PathBuf::from(format!("/tmp/shift-tab-{index}.md")), now);
	}
	let layout = app.tab_layout();
	let held = layout.rects[1];
	app.tab_strip.drag = Some(crate::app::tab_strip::TabDrag {
		index: 1,
		start: held.x,
		grab: held.w / 2.0,
		moving: true,
		slot: Some(0),
	});
	app.tab_strip
		.retarget_shift(&layout, &app.tab_metrics.widths);
	app.tab_strip.freeze_shift(Duration::from_secs(1));
	app.tab_strip.cancel_drag();
	let at = (held.x + 10.0, held.y + held.h / 2.0);
	app.interaction.pointer.move_to(at);
	assert_eq!(
		app.tab_at_cursor(),
		Some(0),
		"the gap-closing tab answers where it is painted"
	);
}

#[test]
fn a_new_drag_grabs_the_tab_where_it_is_painted() {
	let (mut app, _) = reader(SOURCE, 900.0);
	let now = Instant::now();
	for index in 0..3 {
		app.readers
			.open(PathBuf::from(format!("/tmp/grab-tab-{index}.md")), now);
	}
	let layout = app.tab_layout();
	let held = layout.rects[1];
	app.tab_strip.drag = Some(crate::app::tab_strip::TabDrag {
		index: 1,
		start: held.x,
		grab: held.w / 2.0,
		moving: true,
		slot: Some(0),
	});
	app.tab_strip
		.retarget_shift(&layout, &app.tab_metrics.widths);
	app.tab_strip.freeze_shift(Duration::from_secs(1));
	app.tab_strip.cancel_drag();
	app.tab_strip.freeze_shift(Duration::ZERO);
	let at = (held.x + 20.0, held.y + held.h / 2.0);
	app.interaction.pointer.move_to(at);
	app.begin_tab_drag(0);
	let grab = app.tab_strip.drag.unwrap().grab;
	let painted = app.displayed_tab_layout();
	assert_ne!(
		painted.rects[0].x,
		app.tab_layout().rects[0].x,
		"the new drag catches the tab mid-close"
	);
	assert_eq!(
		grab,
		at.0 - painted.rects[0].x,
		"the grab keeps its distance to the painted tab"
	);
	// `hold_shift` freezes the closing gap, so later frames paint the tab
	// where the grab measured it.
	app.advance_drawers(Instant::now() + Duration::from_secs(1));
	assert_eq!(painted.rects, app.displayed_tab_layout().rects);
}

#[test]
fn a_stationary_tab_press_does_not_edge_scroll() {
	let (mut app, _) = reader(SOURCE, 760.0);
	let now = Instant::now();
	for index in 0..30 {
		app.readers
			.open(PathBuf::from(format!("/tmp/drag-tab-{index}.md")), now);
	}
	app.begin_tab_drag(0);
	let layout = app.tab_layout();
	let viewport = app.frame_layout().tabs;
	app.tab_strip.scroll.set_max(layout.max_scroll);
	app.tab_strip.scroll.jump_to(100.0);
	app.interaction
		.pointer
		.move_to((viewport.x + 5.0, viewport.y + viewport.h / 2.0));
	let before = app.tab_strip.scroll.offset();
	app.advance_animations(now, Duration::from_millis(16));
	assert_eq!(app.tab_strip.scroll.offset(), before);
}

#[test]
fn a_scrolling_strip_moves_the_drop_slot_with_it() {
	let (mut app, _) = reader(SOURCE, 760.0);
	let now = Instant::now();
	for index in 0..30 {
		app.readers
			.open(PathBuf::from(format!("/tmp/drag-tab-{index}.md")), now);
	}
	let layout = app.tab_layout();
	let viewport = app.frame_layout().tabs;
	let start = layout
		.hit(viewport.x + viewport.w / 2.0, viewport.y + viewport.h / 2.0)
		.expect("the strip shows a tab in the middle");
	let tab = layout.rects[start];
	app.interaction
		.pointer
		.move_to((tab.x + tab.w / 2.0, tab.y + tab.h / 2.0));
	app.begin_tab_drag(start);
	app.tab_strip.drag.as_mut().unwrap().moving = true;

	app.handle_window_event(
		&StubLoop,
		WindowId::from_raw(0),
		WindowEvent::MouseWheel {
			device_id: DeviceId::from_raw(0),
			// Three detents clear a whole tab on every platform: macOS reports
			// one line per detent where X11 and Wayland report three.
			delta: markview_platform::event::MouseScrollDelta::LineDelta(
				0.0, -3.0,
			),
			phase: TouchPhase::Moved,
		},
	);
	assert_eq!(
		app.tab_strip.drag.unwrap().index,
		start,
		"the ease has not moved the strip yet"
	);
	app.advance_control_scroll(Instant::now() + Duration::from_secs(1));
	let drag = app.tab_strip.drag.unwrap();
	assert_eq!(drag.index, start, "scrolling must not reorder the strip");
	assert!(
		drag.drop_index().is_some_and(|to| to > start),
		"the drop slot followed the tabs sliding under the pointer"
	);
}

#[test]
fn dragging_a_tab_reorders_only_when_released() {
	let (mut app, _) = reader(SOURCE, 900.0);
	let now = Instant::now();
	let paths: Vec<_> = (0..3)
		.map(|index| PathBuf::from(format!("/tmp/drop-tab-{index}.md")))
		.collect();
	for path in &paths {
		app.readers.open(path.clone(), now);
	}
	let layout = app.tab_layout();
	let first = layout.rects[0];
	let last = layout.rects[2];
	physical_drag(
		&mut app,
		(first.x + first.w / 2.0, first.y + first.h / 2.0),
		(last.x + last.w - 2.0, last.y + last.h / 2.0),
	);
	assert_eq!(app.readers.entries()[2].path, paths[0]);
	assert!(app.tab_strip.animating());
}

#[test]
fn focusing_the_reader_refreshes_the_system_wheel_settings() {
	let (mut app, _) = reader(SOURCE, 760.0);
	app.wheel_notch.vertical = markview_platform::WheelAmount::Lines(0.0);
	app.handle_window_event(
		&StubLoop,
		WindowId::from_raw(0),
		WindowEvent::Focused(true),
	);
	assert_eq!(app.wheel_notch, markview_platform::wheel_notch());
}

#[test]
fn a_fractional_line_wheel_uses_short_packet_easing_only_on_windows() {
	let (mut app, _) = reader(&"A scrolling paragraph.\n\n".repeat(100), 760.0);
	app.interaction.pointer.move_to(point_over(&app, 0));
	let feed = |app: &mut App<StubProxy>, lines| {
		app.handle_window_event(
			&StubLoop,
			WindowId::from_raw(0),
			WindowEvent::MouseWheel {
				device_id: DeviceId::from_raw(0),
				delta: markview_platform::event::MouseScrollDelta::LineDelta(
					0.0, lines,
				),
				phase: markview_platform::event::TouchPhase::Moved,
			},
		);
	};
	app.wheel_notch.vertical = markview_platform::WheelAmount::Lines(0.0);
	feed(&mut app, -1.0);
	assert!(!app.readers.session.scroll_animating());
	app.wheel_notch.vertical = markview_platform::WheelAmount::Lines(3.0);
	feed(&mut app, -1.0);
	let whole = app.readers.session.scrolling.target.unwrap();
	assert!(app.readers.session.scrolling.animation.is_some());
	app.readers.session.cancel_scroll_animation();
	app.interaction.pointer.reset_wheel();
	feed(&mut app, -0.5);
	assert_eq!(app.readers.session.scrolling.target, Some(whole * 0.5));
	assert_eq!(whole, 126.0);
	let now = Instant::now();
	assert_eq!(
		app.readers.session.scrolling.wheel_stream_alive(now),
		markview_platform::wheel_packets()
	);
	app.readers.session.advance_scroll(
		Instant::now() + Duration::from_secs(1),
		app.viewport(),
	);
	assert_eq!(app.readers.session.scrolling.offset, whole * 0.5);
	assert!(!app.readers.session.scroll_animating());
}

/// Feeds the seam the way each desktop delivers pixel scrolling: macOS puts
/// its momentum in the deltas, the rest ask the reader to coast on release.
fn pixel_scroll(
	inertia: Inertia,
) -> impl FnMut(&mut App<StubProxy>, f32, TouchPhase) {
	move |app, dy, phase| app.trackpad_scroll(0.0, dy, phase, inertia)
}

#[test]
fn a_native_pixel_stream_follows_contact_and_stops_where_the_hand_stops() {
	let (mut app, _) = reader(&"A scrolling paragraph.\n\n".repeat(100), 760.0);
	app.interaction.pointer.move_to(point_over(&app, 0));
	let mut feed = pixel_scroll(Inertia::Native);
	feed(&mut app, -40.0, TouchPhase::Started);
	feed(&mut app, -60.0, TouchPhase::Moved);
	feed(&mut app, -20.0, TouchPhase::Moved);
	assert_eq!(
		app.readers.session.scrolling.offset, 120.0,
		"contact pans by exactly the deltas, with no easing and no lead"
	);
	feed(&mut app, -10.0, TouchPhase::Ended);
	assert_eq!(app.readers.session.scrolling.offset, 130.0);
	// The deltas were the whole motion: when the OS stops sending them, the
	// page rests where the last one put it and nothing of the reader's own
	// carries on.
	app.readers.session.advance_scroll(
		Instant::now() + Duration::from_secs(1),
		app.viewport(),
	);
	app.advance_gestures(Instant::now() + Duration::from_millis(16));
	assert_eq!(app.readers.session.scrolling.offset, 130.0);
	assert!(!app.readers.session.scroll_animating());
}

#[test]
fn a_native_pixel_stream_reverses_with_the_first_opposite_delta() {
	let (mut app, _) = reader(&"A scrolling paragraph.\n\n".repeat(100), 760.0);
	app.interaction.pointer.move_to(point_over(&app, 0));
	let mut feed = pixel_scroll(Inertia::Native);
	feed(&mut app, -50.0, TouchPhase::Started);
	feed(&mut app, -30.0, TouchPhase::Moved);
	assert_eq!(app.readers.session.scrolling.offset, 80.0);
	feed(&mut app, 12.0, TouchPhase::Moved);
	assert_eq!(app.readers.session.scrolling.offset, 68.0);
}

#[test]
fn a_native_stream_start_cancels_a_running_wheel_packet() {
	let (mut app, _) = reader(&"A scrolling paragraph.\n\n".repeat(100), 760.0);
	let start = Instant::now();
	app.readers.session.wheel(
		30.0,
		start,
		app.viewport(),
		markview_interaction::WheelMode::Packet,
	);
	app.readers
		.session
		.advance_scroll(start + Duration::from_millis(16), app.viewport());
	let displayed = app.readers.session.scrolling.offset;
	assert!((0.0..30.0).contains(&displayed));
	assert!(app.readers.session.scroll_animating());
	app.interaction.pointer.move_to(point_over(&app, 0));
	app.trackpad_scroll(0.0, -10.0, TouchPhase::Started, Inertia::Native);
	let resting = app.readers.session.scrolling.offset;
	assert_eq!(resting, displayed + 10.0);
	assert!(!app.readers.session.scroll_animating());
	assert!(
		!app.readers
			.session
			.scrolling
			.wheel_stream_alive(start + Duration::from_millis(32))
	);
	app.readers
		.session
		.advance_scroll(start + Duration::from_secs(1), app.viewport());
	assert_eq!(app.readers.session.scrolling.offset, resting);
}

#[test]
fn a_pixel_stream_without_native_inertia_still_coasts_on_release() {
	let (mut app, _) = reader(&"A scrolling paragraph.\n\n".repeat(100), 760.0);
	app.interaction.pointer.move_to(point_over(&app, 0));
	let mut feed = pixel_scroll(Inertia::Synthesized);
	feed(&mut app, -40.0, TouchPhase::Started);
	for _ in 0..4 {
		feed(&mut app, -40.0, TouchPhase::Moved);
	}
	feed(&mut app, 0.0, TouchPhase::Ended);
	let released = app.readers.session.scrolling.offset;
	app.advance_gestures(Instant::now() + Duration::from_millis(16));
	assert!(
		app.readers.session.scrolling.offset > released,
		"an unmarked stream keeps the reader's own coast on release"
	);
}

#[test]
fn a_scrollbar_a_selection_or_a_viewer_drag_owns_the_pan_input() {
	let (mut app, _) = reader(SOURCE, 400.0);
	assert!(!app.pointer_owns_input());
	// A press that has not crossed the drag threshold is only a click in
	// waiting; the stream it would interrupt is left alone.
	app.interaction.pointer.press(Drag {
		start: Point::new(40.0, 40.0),
		link: None,
		grain: Grain::Char,
		base: None,
	});
	assert!(!app.pointer_owns_input());
	app.interaction.pointer.set_dragged(true);
	assert!(app.pointer_owns_input(), "a text selection drag owns it");
	app.interaction.pointer.release();
	app.interaction.pointer.set_dragged(false);
	app.interaction
		.pointer
		.begin_scrollbar(crate::state::ScrollbarDrag {
			target: crate::state::ScrollbarAxis::Document,
			grab: 0.0,
		});
	assert!(app.pointer_owns_input(), "a scrollbar drag owns it");
	app.interaction.pointer.end_scrollbar();
	app.interaction
		.overlays
		.viewer
		.send(crate::app::viewer::Message::Open {
			src: String::new(),
			placement: Default::default(),
			size: Some(crate::app::viewer::SourceSize::Bitmap((10, 10))),
			scale: 1.0,
		});
	app.interaction
		.overlays
		.viewer
		.send(crate::app::viewer::Message::Press {
			pointer: (5.0, 5.0),
		});
	assert!(app.pointer_owns_input(), "a viewer grab owns it");
	app.interaction.overlays.viewer.cancel_press();
	assert!(!app.pointer_owns_input(), "a viewer at rest does not");
}

#[test]
fn forwarded_files_open_tabs_and_reuse_existing_tabs() {
	let (mut app, _) = reader(SOURCE, 400.0);
	let first = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
		.join("tests/fixtures/../fixtures/ordinary-10k.md");
	let second = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
		.join("tests/fixtures/code-10k.md");
	app.handle_user_event(
		&StubLoop,
		Event::Activate(Some(first.clone()), None),
	);
	app.handle_user_event(
		&StubLoop,
		Event::Activate(Some(second.clone()), None),
	);
	let first = first.canonicalize().unwrap();
	let second = second.canonicalize().unwrap();
	assert_eq!(app.readers.session.path.as_ref(), Some(&second));
	let count = app.readers.entries().len();
	assert_eq!(count, 2);
	app.handle_user_event(
		&StubLoop,
		Event::Activate(Some(first.clone()), None),
	);
	assert_eq!(app.readers.entries().len(), count);
	assert_eq!(app.readers.session.path.as_ref(), Some(&first));
}

#[test]
fn picked_and_dropped_files_stay_here_while_desktop_requests_follow_folder_windows()
 {
	use crate::app::single_instance::{Start, start};
	use std::sync::mpsc;
	use std::time::Duration;

	let dir = crate::test_support::TestDir::new();
	let lock = dir.path().join("instance.lock");
	let root = dir.path().join("notes");
	std::fs::create_dir(&root).unwrap();
	let Start::Primary(primary) =
		start(&lock, true, Some(root.clone()), false).unwrap()
	else {
		panic!()
	};
	let (tx, rx) = mpsc::channel();
	let _listener = primary.listen(move |event| {
		let Event::Activate(path, _) = event else {
			panic!()
		};
		tx.send(path).is_ok()
	});
	let (mut app, _) = reader(SOURCE, 400.0);
	app.instance_path = Some(lock.clone());
	app.preferences.values.single_instance = true;
	app.register_instance();
	let inside = root.join("inside.md");
	let outside = dir.path().join("outside.md");
	for path in [&inside, &outside, &inside] {
		app.handle_window_event(
			&StubLoop,
			WindowId::from_raw(0),
			WindowEvent::DroppedFile(path.clone()),
		);
		assert_eq!(app.readers.session.path.as_ref(), Some(path));
		assert!(rx.try_recv().is_err());
		app.handle_user_event(&StubLoop, Event::Picked(Some(path.clone())));
		assert_eq!(app.readers.session.path.as_ref(), Some(path));
		assert!(rx.try_recv().is_err());
	}
	assert_eq!(app.readers.entries().len(), 2);
	let desktop = root.join("desktop.md");
	app.handle_user_event(&StubLoop, Event::Open(Some(desktop.clone())));
	assert_eq!(
		rx.recv_timeout(Duration::from_secs(2)).unwrap(),
		Some(desktop)
	);
	assert_eq!(app.readers.session.path.as_ref(), Some(&inside));
	let other = dir.path().join("other");
	std::fs::create_dir(&other).unwrap();
	app.handle_window_event(
		&StubLoop,
		WindowId::from_raw(0),
		WindowEvent::DroppedFile(other.clone()),
	);
	assert_eq!(app.folder.root(), Some(&other));
	assert!(matches!(
		start(&lock, true, Some(other.join("pending.md")), false).unwrap(),
		Start::Forwarded(_)
	));
	app.folder_loaded(1, false, Err(anyhow::anyhow!("scan failed")));
	assert!(matches!(
		start(&lock, true, Some(other), false).unwrap(),
		Start::Primary(_)
	));
}

#[test]
fn touch_swipes_open_drawers_without_toggling_them_closed() {
	use crate::state::PanelPage;
	use markview_platform::event::Touch;
	let (mut app, _) = reader("# Heading\n\nText.", 400.0);
	let swipe = |app: &mut App<StubProxy>, start: f64, end: f64| {
		for (phase, x) in [
			(TouchPhase::Started, start),
			(TouchPhase::Moved, end),
			(TouchPhase::Ended, end),
		] {
			app.handle_touch(Touch {
				device_id: DeviceId::from_raw(0),
				id: 1,
				phase,
				location: PhysicalPosition::new(x, 300.0),
				force: None,
			});
		}
		app.advance_drawers(Instant::now() + Duration::from_secs(1));
	};
	for phone in [false, true] {
		app.tab_strip.phone = phone;
		swipe(&mut app, 600.0, 720.0);
		assert_eq!(
			app.interaction.panel,
			if phone {
				PanelPage::Tabs
			} else {
				PanelPage::Closed
			}
		);
		if phone {
			swipe(&mut app, 100.0, 220.0);
			assert_eq!(app.interaction.panel, PanelPage::Tabs);
			swipe(&mut app, 220.0, 100.0);
			assert_eq!(app.interaction.panel, PanelPage::Closed);
			assert!(!app.interaction.overlays.outline.open());
			assert!(app.gestures.deadline(Instant::now()).is_none());
			swipe(&mut app, 720.0, 600.0);
		} else {
			swipe(&mut app, 720.0, 600.0);
		}
		assert_eq!(app.interaction.panel, PanelPage::Closed);
		assert!(app.interaction.overlays.outline.open());
		assert_eq!(app.readers.session.outline_entries().len(), 1);
		swipe(&mut app, 1100.0, 980.0);
		assert!(app.interaction.overlays.outline.open());
		assert_eq!(app.readers.session.scrolling.offset, 0.0);
		assert!(app.gestures.deadline(Instant::now()).is_none());
		if phone {
			swipe(&mut app, 980.0, 1100.0);
			assert_eq!(app.interaction.panel, PanelPage::Tabs);
			assert!(!app.interaction.overlays.outline.open());
		}
		app.show_panel(PanelPage::Closed);
		app.interaction.close_outline();
	}
}

#[test]
fn drawer_animations_keep_outgoing_content_until_the_final_frame() {
	use crate::layout::{Draw, Paint};
	use crate::state::PanelPage;
	use markview_layout::style::{ColorField, Condition};
	let (mut app, _) = reader("# Heading\n\nText.", 400.0);
	let has_drawer = |draws: Vec<Draw>| {
		draws.iter().any(|draw| {
			matches!(
				draw,
				Draw::Rect(
					_,
					Paint::Styled(Condition::Panel, ColorField::Background)
				)
			)
		})
	};
	let settle = |app: &mut App<StubProxy>| {
		app.advance_drawers(Instant::now() + Duration::from_secs(1));
		assert!(app.drawer_deadline(Instant::now()).is_none());
	};
	for phone in [false, true] {
		app.tab_strip.phone = phone;
		let closed = app.outline_drawer();
		app.action(Command::Document(DocumentCommand::Outline));
		assert!(app.outline_drawer().x > closed.x - closed.w);
		settle(&mut app);
		let open = app.outline_drawer();
		assert_eq!(open.x + open.w, app.dimensions().0);
		assert!(has_drawer(app.overlay()));
		app.action(Command::Document(DocumentCommand::Outline));
		assert!(!app.interaction.overlays.outline.open());
		assert!(has_drawer(app.overlay()));
		settle(&mut app);
		assert!(!has_drawer(app.overlay()));
	}
	app.action(Command::Chrome(ChromeCommand::Tabs));
	settle(&mut app);
	assert!(has_drawer(app.overlay()));
	app.action(Command::Chrome(ChromeCommand::Tabs));
	assert_eq!(app.interaction.panel, PanelPage::Closed);
	assert!(has_drawer(app.overlay()));
	settle(&mut app);
	assert!(!has_drawer(app.overlay()));
}

#[test]
fn drawer_swipes_reject_short_cancelled_multitouch_and_owned_input() {
	use crate::state::{PanelPage, PanelTab};
	use markview_platform::event::Touch;
	let source = format!("{SOURCE}\n\n{}", "Body line.\n\n".repeat(100));
	let (mut app, _) = reader(&source, 400.0);
	app.tab_strip.phone = true;
	let touch = |id, phase, x, y| Touch {
		device_id: DeviceId::from_raw(0),
		id,
		phase,
		location: PhysicalPosition::new(x, y),
		force: None,
	};
	for (end, phase) in [
		(630.0, TouchPhase::Ended),
		(570.0, TouchPhase::Ended),
		(720.0, TouchPhase::Cancelled),
		(480.0, TouchPhase::Cancelled),
	] {
		app.handle_touch(touch(1, TouchPhase::Started, 600.0, 300.0));
		app.handle_touch(touch(1, TouchPhase::Moved, end, 300.0));
		app.handle_touch(touch(1, phase, end, 300.0));
		assert_eq!(app.interaction.panel, PanelPage::Closed);
		assert!(!app.interaction.overlays.outline.open());
	}
	app.handle_touch(touch(1, TouchPhase::Started, 600.0, 300.0));
	app.handle_touch(touch(1, TouchPhase::Moved, 650.0, 300.0));
	app.handle_touch(touch(2, TouchPhase::Started, 700.0, 300.0));
	app.handle_touch(touch(1, TouchPhase::Ended, 750.0, 300.0));
	app.handle_touch(touch(2, TouchPhase::Ended, 800.0, 300.0));
	assert_eq!(app.interaction.panel, PanelPage::Closed);
	assert!(!app.interaction.overlays.outline.open());
	app.handle_touch(touch(1, TouchPhase::Started, 600.0, 400.0));
	app.handle_touch(touch(1, TouchPhase::Moved, 605.0, 300.0));
	app.handle_touch(touch(1, TouchPhase::Ended, 720.0, 280.0));
	assert_eq!(app.readers.session.scrolling.offset, 120.0);
	assert_eq!(app.interaction.panel, PanelPage::Closed);
	app.cancel_gestures();
	app.interaction.pointer.move_to((600.0, 300.0));
	app.trackpad_scroll(120.0, 0.0, TouchPhase::Started, Inertia::Native);
	app.trackpad_scroll(0.0, 0.0, TouchPhase::Ended, Inertia::Native);
	assert_eq!(app.interaction.panel, PanelPage::Closed);
	for panel in [PanelPage::Closed, PanelPage::Settings(PanelTab::Generic)] {
		app.show_panel(panel);
		if panel == PanelPage::Closed {
			app.interaction.overlays.modal.send(Message::Open(
				Modal::OpenLocal {
					path: PathBuf::from("/tmp/file.bin"),
					dir: PathBuf::from("/tmp"),
					document_dir: None,
				},
			));
		}
		for end in [480.0, 720.0] {
			app.handle_touch(touch(1, TouchPhase::Started, 600.0, 300.0));
			app.handle_touch(touch(1, TouchPhase::Ended, end, 300.0));
			assert_eq!(app.interaction.panel, panel);
			assert!(!app.interaction.overlays.outline.open());
		}
		app.interaction.overlays.modal.send(Message::Dismiss);
	}
}

#[test]
fn phone_uses_available_column_width_and_preserves_the_saved_width() {
	use crate::state::PanelTab;

	let (mut app, _) = reader(SOURCE, 320.);
	app.show_panel(PanelPage::Settings(PanelTab::Generic));
	for saved in [240.0, 1600.0] {
		app.preferences.values.width = saved;
		app.tab_strip.phone = true;
		assert_eq!(app.options().width, app.dimensions().0 - 40.0);
		assert!(!app.panel_form().unwrap().buttons.iter().any(|b| matches!(
			b.action,
			Command::Settings(SettingsCommand::Narrower)
				| Command::Settings(SettingsCommand::Wider)
		)));
		for action in [
			Command::Settings(SettingsCommand::Narrower),
			Command::Settings(SettingsCommand::Wider),
		] {
			app.action(action);
			assert_eq!(app.preferences.values.width, saved);
		}
		app.tab_strip.phone = false;
		assert_eq!(app.options().width, saved.min(app.dimensions().0 - 40.0));
		for action in [
			Command::Settings(SettingsCommand::Narrower),
			Command::Settings(SettingsCommand::Wider),
		] {
			assert!(
				app.panel_form()
					.unwrap()
					.buttons
					.iter()
					.any(|b| b.action == action)
			);
		}
	}
	app.preferences.values.width = 300.0;
	app.action(Command::Settings(SettingsCommand::Wider));
	assert_eq!(app.options().width, 360.0);
}

#[test]
fn phone_drawer_switches_and_closes_shared_tabs() {
	use crate::state::{PanelPage, PanelTab};
	let (mut app, _) = reader(SOURCE, 320.);
	let now = Instant::now();
	for index in 0..30 {
		app.readers
			.open(PathBuf::from(format!("/tmp/phone-tab-{index}.md")), now);
	}
	app.tab_strip.phone = true;
	assert!(app.tab_layout().rects.is_empty());
	app.action(Command::Chrome(ChromeCommand::Tabs));
	assert_eq!(app.interaction.panel, PanelPage::Tabs);
	assert!(app.tab_strip.drawer_scroll.offset() > 0.);
	assert!(
		app.buttons()
			.iter()
			.any(|b| b.action == Command::Chrome(ChromeCommand::SelectTab(29)))
	);
	let before = app.readers.session.scrolling.offset;
	app.scroll_panel(-f32::INFINITY);
	assert_eq!(app.readers.session.scrolling.offset, before);
	assert!(
		app.buttons()
			.iter()
			.any(|b| b.action == Command::Chrome(ChromeCommand::SelectTab(0)))
	);
	app.action(Command::Chrome(ChromeCommand::SelectTab(0)));
	assert_eq!(app.readers.active(), 0);
	assert_eq!(app.interaction.panel, PanelPage::Closed);
	app.action(Command::Chrome(ChromeCommand::Tabs));
	app.action(Command::Chrome(ChromeCommand::CloseTab(1)));
	assert_eq!(app.readers.entries().len(), 29);
	assert_eq!(app.interaction.panel, PanelPage::Tabs);
	app.action(Command::Chrome(ChromeCommand::Tabs));
	assert_eq!(app.interaction.panel, PanelPage::Closed);
	app.show_panel(PanelPage::Settings(PanelTab::Generic));
	app.tab_strip.phone = false;
	assert_eq!(app.tab_layout().rects.len(), 29);
}

#[test]
fn permission_modals_over_forms_keep_close_geometry_and_own_input() {
	use crate::app::modal::{Message, Modal, PermissionAction};
	use crate::layout::Draw;
	use crate::state::{PanelPage, PanelTab};
	for page in [
		PanelPage::Export,
		PanelPage::Settings(PanelTab::Generic),
		PanelPage::Settings(PanelTab::About),
	] {
		let (mut app, _) = reader(SOURCE, 760.);
		app.show_panel(page);
		app.overlay();
		app.interaction
			.overlays
			.modal
			.send(Message::Open(Modal::Permission {
				resource: crate::security::Resource::File(PathBuf::from(
					"resource.png",
				)),
				resume: PermissionAction::Images,
			}));
		let draws = app.overlay();
		let buttons = app.buttons();
		assert!(buttons.iter().all(|b| matches!(
			b.action,
			Command::Chrome(ChromeCommand::ModalDismiss)
				| Command::Chrome(ChromeCommand::ModalConfirm)
		)));
		for (index, button) in buttons.iter().enumerate() {
			assert!(
				buttons[index + 1..]
					.iter()
					.all(|other| button.id != other.id)
			);
		}
		let close = buttons.iter().find(|b| b.icon.is_some()).unwrap();
		assert!(draws.iter().any(|draw| matches!(draw, Draw::Icon { x, y, size, .. }
			if *x == close.rect.x + (close.rect.w - size) / 2.0 && *y == close.rect.y + (close.rect.h - size) / 2.0)));
		app.interaction.pointer.move_to((
			close.rect.x + close.rect.w / 2.0,
			close.rect.y + close.rect.h / 2.0,
		));
		app.press_widget(&buttons);
		assert_eq!(app.interaction.widgets.captured, Some(close.id));
		let action = app.release_widget().unwrap();
		app.action(action);
		assert!(!app.interaction.overlays.modal_open());
		assert_eq!(app.interaction.panel, page);
		app.overlay();
	}
}

/// Every domain command observes the same pre-dispatch rules, and an open
/// confirmation does not change them: routing still leaves the text input,
/// cancels the gesture that was in flight and reaches the command's owner,
/// while the confirmation keeps owning input until it is answered.
#[test]
fn each_domain_observes_the_shared_preamble_while_a_confirmation_owns_input() {
	use crate::app::font_panel;
	use crate::app::frame::Caption;
	use crate::app::modal::{Message, Modal};
	use crate::state::{DropdownId, TextField};

	fn open_question(app: &mut App<StubProxy>) {
		app.interaction
			.overlays
			.modal
			.send(Message::Open(Modal::OpenLocal {
				path: PathBuf::from("/tmp/file.bin"),
				dir: PathBuf::from("/tmp"),
				document_dir: None,
			}));
	}

	type Case = (Command, &'static str, fn(&mut App<StubProxy>) -> bool);
	let cases: &[Case] = &[
		(
			Command::Document(DocumentCommand::RemoteDismiss),
			"document",
			|app| app.readers.session.remote_notice_dismissed,
		),
		(
			Command::Settings(SettingsCommand::Align),
			"settings",
			|app| {
				app.preferences.values.justify
					!= crate::settings::ReaderSettings::default().justify
			},
		),
		(
			Command::Export(ExportCommand::ExportSize(1)),
			"export",
			|app| {
				app.preferences.export.font_size
					> crate::settings::ExportSettings::default().font_size
			},
		),
		(
			Command::Chrome(ChromeCommand::ToggleDropdown(
				DropdownId::WindowBorder,
				0,
			)),
			"chrome",
			|app| app.interaction.overlays.dropdown_open(),
		),
		(
			Command::Search(SearchCommand::SearchCase),
			"search",
			|app| app.readers.session.search.options.case_sensitive,
		),
		(
			Command::Fonts(font_panel::Command::Choosers),
			"fonts",
			|app| app.preferences.fonts.choosers(),
		),
	];
	for (command, domain, effect) in cases {
		let (mut app, _) = reader(SOURCE, 760.);
		open_question(&mut app);
		app.interaction.widgets.focus = Some(
			Command::Chrome(ChromeCommand::FocusInput(TextField::Search))
				.widget_id(),
		);
		app.frame.pressed = Some(Caption::Close);
		app.action(*command);
		assert!(
			app.interaction.overlays.modal_open(),
			"{domain}: a routed command must not answer the confirmation"
		);
		assert!(
			app.focused_input().is_none(),
			"{domain}: the preamble leaves the text input"
		);
		assert_eq!(
			app.frame.pressed, None,
			"{domain}: the preamble cancels the gesture"
		);
		assert!(
			(*effect)(&mut app),
			"{domain}: the command reaches its owner"
		);
	}

	// Commands that take the page away from search close it before their own
	// effects, whether or not a confirmation is open.
	for command in [
		Command::Chrome(ChromeCommand::Settings),
		Command::Chrome(ChromeCommand::SettingsTab(
			crate::state::PanelTab::Generic,
		)),
		Command::Settings(SettingsCommand::Styles),
		Command::Export(ExportCommand::Export),
		Command::Export(ExportCommand::ExportStyles),
		Command::Chrome(ChromeCommand::Tabs),
		Command::Chrome(ChromeCommand::SidebarTab(
			crate::state::SidebarTab::Folder,
		)),
	] {
		let (mut app, _) = reader(SOURCE, 760.);
		open_question(&mut app);
		app.readers.session.search.open = true;
		app.action(command);
		assert!(
			!app.readers.session.search.open,
			"{command:?}: the page leaves search"
		);
		assert!(
			app.interaction.overlays.modal_open(),
			"{command:?}: the confirmation keeps owning input"
		);
	}
}

#[test]
fn touch_drawer_distinguishes_same_path_tabs_and_keeps_ids_when_reordered() {
	use crate::security::{Security, Trust};
	use crate::state::PanelPage;
	use markview_platform::event::Touch;
	let dir = crate::test_support::TestDir::new();
	let path = dir.path().join("shared.md");
	std::fs::write(&path, SOURCE).unwrap();
	let (mut app, _) = reader(SOURCE, 320.);
	app.readers.open(path.clone(), Instant::now());
	assert!(
		app.readers
			.open_background_secure(
				path,
				None,
				Security::local(Trust::Untrusted)
			)
			.is_some()
	);
	app.tab_strip.phone = true;
	app.show_panel(PanelPage::Tabs);
	app.tab_strip.stop_animation();
	let before = app.buttons();
	for (index, button) in before.iter().enumerate() {
		assert!(
			before[index + 1..]
				.iter()
				.all(|other| button.id != other.id)
		);
	}
	assert!(
		app.focus_buttons()
			.iter()
			.all(|button| !button.label.is_empty())
	);
	let ids = |buttons: &[crate::app::Button], action| {
		buttons.iter().find(|b| b.action == action).unwrap().id
	};
	for action in [
		|index| Command::Chrome(ChromeCommand::SelectTab(index)),
		|index| Command::Chrome(ChromeCommand::CloseTab(index)),
	] {
		assert_ne!(ids(&before, action(0)), ids(&before, action(1)));
	}
	app.readers.move_tab(0, 1);
	let moved = app.buttons();
	for action in [
		|index| Command::Chrome(ChromeCommand::SelectTab(index)),
		|index| Command::Chrome(ChromeCommand::CloseTab(index)),
	] {
		assert_eq!(ids(&before, action(0)), ids(&moved, action(1)));
		assert_eq!(ids(&before, action(1)), ids(&moved, action(0)));
	}
	app.readers.move_tab(1, 0);
	for action in [
		Command::Chrome(ChromeCommand::SelectTab(1)),
		Command::Chrome(ChromeCommand::CloseTab(1)),
	] {
		app.show_panel(PanelPage::Tabs);
		app.tab_strip.stop_animation();
		app.overlay();
		let target = app
			.buttons()
			.into_iter()
			.find(|b| b.action == action)
			.unwrap();
		for phase in [TouchPhase::Started, TouchPhase::Ended] {
			app.handle_touch(Touch {
				device_id: DeviceId::from_raw(0),
				phase,
				id: 1,
				force: None,
				location: PhysicalPosition::new(
					f64::from(target.rect.x + target.rect.w / 2.0),
					f64::from(target.rect.y + target.rect.h / 2.0),
				),
			});
		}
		if action == Command::Chrome(ChromeCommand::SelectTab(1)) {
			assert_eq!(app.readers.active(), 1);
			assert_eq!(
				app.readers.session.security.origin.trust(),
				Trust::Untrusted
			);
		} else {
			assert_eq!(app.readers.entries().len(), 1);
			assert_eq!(
				ids(
					&app.buttons(),
					Command::Chrome(ChromeCommand::SelectTab(0))
				),
				ids(&before, Command::Chrome(ChromeCommand::SelectTab(0)))
			);
		}
	}
}

#[test]
fn only_window_border_changes_replace_the_saved_hint_until_reverted() {
	use crate::layout::{Draw, Paint};
	use crate::settings::WindowBorder;
	use markview_layout::style::{ColorField, Condition};

	let mut app = App::new(
		crate::cli::LaunchOptions {
			mode: Mode::Smoke,
			options: crate::test_support::options(),
			..Default::default()
		},
		StubProxy,
	);
	let initial = app.preferences.values.window_border;
	let changed = if initial == WindowBorder::Breeze {
		WindowBorder::Windows
	} else {
		WindowBorder::Breeze
	};
	app.action(Command::Chrome(ChromeCommand::Settings));
	assert!(!app.chrome().settings.restart_pending);
	app.action(Command::Settings(SettingsCommand::SingleInstance));
	assert!(!app.chrome().settings.restart_pending);
	app.action(Command::Settings(SettingsCommand::SingleInstance));
	assert!(!app.chrome().settings.restart_pending);
	app.action(Command::Settings(SettingsCommand::ScrollSpeed(1)));
	assert!(!app.chrome().settings.restart_pending);
	app.action(Command::Settings(SettingsCommand::WindowBorder(initial)));
	assert!(!app.chrome().settings.restart_pending);
	app.action(Command::Settings(SettingsCommand::WindowBorder(changed)));
	app.action(Command::Settings(SettingsCommand::Language(Some(
		crate::lang::Lang::ZhHans,
	))));
	assert!(app.preferences.flush());
	assert!(app.chrome().settings.restart_pending);
	let draws = app.overlay();
	let warning_ids: Vec<_> = draws
		.iter()
		.filter_map(|draw| match draw {
			Draw::Glyph(g)
				if g.paint
					== Paint::Styled(Condition::Panel, ColorField::Warning) =>
			{
				Some(g.id)
			}
			_ => None,
		})
		.collect();
	let expected: Vec<_> = app
		.ui
		.label(
			"部分选项可能需重启应用才会生效",
			12.,
			0.,
			0.,
			Paint::Styled(Condition::Panel, ColorField::Warning),
		)
		.into_iter()
		.filter_map(|draw| match draw {
			Draw::Glyph(g) => Some(g.id),
			_ => None,
		})
		.collect();
	assert!(!warning_ids.is_empty());
	assert_eq!(warning_ids, expected);
	app.action(Command::Settings(SettingsCommand::SingleInstance));
	assert!(app.chrome().settings.restart_pending);
	app.action(Command::Chrome(ChromeCommand::Settings));
	app.action(Command::Chrome(ChromeCommand::Settings));
	assert!(app.chrome().settings.restart_pending);
	app.action(Command::Settings(SettingsCommand::WindowBorder(initial)));
	assert!(!app.chrome().settings.restart_pending);
	app.action(Command::Settings(SettingsCommand::SingleInstance));
	assert!(!app.chrome().settings.restart_pending);
	assert!(!app.overlay().iter().any(|draw| matches!(draw,
		Draw::Glyph(g) if g.paint == Paint::Styled(Condition::Panel, ColorField::Warning))));
}

#[test]
fn document_thumb_drag_cancels_restoration_during_reflow() {
	let (mut app, document) = reader(&"Paragraph.\n\n".repeat(200), 760.0);
	let full = app.readers.session.display.snapshot.clone();
	app.show_document_scrollbar(Instant::now());
	let bar = app.document_scrollbar().unwrap();
	let (_, thumb) = bar.bars();
	for loading in [false, true] {
		let session = &mut app.readers.session;
		session.saved_reading = None;
		session.display.snapshot = full.clone();
		session.scrolling.offset = full.blocks.last().unwrap().y;
		session.saved_reading =
			Some(crate::app::session::Reading::capture(session));
		session.display.snapshot.blocks.truncate(100);
		session.display.snapshot.height = session.display.snapshot.blocks[99].y
			+ session.display.snapshot.blocks[99].height();
		session.snapshot_complete = false;
		session.layout_pending = loading;
		session.scrolling.offset = 0.0;
		app.interaction
			.pointer
			.begin_scrollbar(crate::state::ScrollbarDrag {
				target: crate::state::ScrollbarAxis::Document,
				grab: 10.0,
			});
		app.interaction
			.pointer
			.move_to((thumb.x + thumb.w / 2.0, thumb.y + 110.0));
		app.drag_scrollbar();
		assert!(app.readers.session.saved_reading.is_none());
		let dragged = app.readers.session.scrolling.offset;
		if !loading {
			assert!(dragged > 0.0);
		}
		let viewport = app.viewport();
		app.readers.session.accept(
			ReaderSnapshot {
				blocked_images: Default::default(),
				document: document.clone(),
				layout: full.clone(),
				content_version: 1,
				complete: true,
				parse_complete: true,
				remote_deferred: 0,
			},
			viewport,
			None,
		);
		assert!((app.readers.session.scrolling.offset - dragged).abs() < 0.01);
	}
}

#[test]
fn opening_a_panel_cancels_the_press_and_hover() {
	let (mut app, _) = reader(SOURCE, 760.0);
	app.interaction.pointer.press(Drag {
		start: Point::new(100.0, 100.0),
		link: None,
		grain: Grain::Char,
		base: None,
	});
	app.interaction
		.pointer
		.set_pressed_image(Some(("picture.png".into(), (100.0, 100.0))));
	app.interaction
		.pointer
		.begin_scrollbar(crate::state::ScrollbarDrag {
			target: crate::state::ScrollbarAxis::Document,
			grab: 0.0,
		});
	app.interaction.pointer.set_hover(
		Some(HoveredLink {
			url: "https://example.com".into(),
			target: markview_layout::scene::LinkTarget::Url(
				"https://example.com".into(),
			),
			block: markview_document::BlockId::new(1).unwrap(),
			id: LinkId::Inline(
				markview_document::LinkOccurrenceId::new(1).unwrap(),
			),
		}),
		Some("picture.png".into()),
	);

	app.action(Command::Chrome(ChromeCommand::Settings));

	assert!(app.interaction.panel_open());
	assert!(app.interaction.pointer.drag().is_none());
	assert!(app.interaction.pointer.pressed_image().is_none());
	assert!(app.interaction.pointer.scrollbar().is_none());
	assert!(app.interaction.pointer.hover().is_none());
	assert!(app.interaction.pointer.hover_image().is_none());
}

fn code_buttons(app: &mut App<StubProxy>) -> Vec<super::super::Button> {
	app.buttons()
		.into_iter()
		.filter(|button| {
			matches!(
				button.action,
				Command::Document(DocumentCommand::CopyCode { .. })
			)
		})
		.collect()
}

#[test]
fn a_touch_on_the_pinned_scrollbar_does_not_capture_copy_code() {
	let line = format!("{}\n", "very_wide_line_".repeat(60));
	let source = format!(
		"{}\n```text\n{}```\n",
		"Preamble.\n\n".repeat(40),
		line.repeat(40)
	);
	let (mut app, _) = reader(&source, 240.0);
	let snapshot = &app.readers.session.display.snapshot;
	let index = snapshot.blocks.len() - 1;
	let block = &snapshot.blocks[index];
	let code_y = block.y + block.codeblock_rect(0).unwrap().y;
	app.readers.session.scrolling.offset = code_y - app.viewport() + 38.0;
	let max = app.overflow_scrollbar(index, 0).unwrap().max_scroll();
	app.readers
		.session
		.display
		.horizontal
		.insert((index, 0), max);
	let thumb = app.overflow_scrollbar(index, 0).unwrap().bars().1;
	let buttons = code_buttons(&mut app);
	assert_eq!(buttons.len(), 1);
	let point = (thumb.x + thumb.w / 2.0, thumb.y + thumb.h / 2.0);
	let layout = super::super::widgets::layout(&buttons);
	assert!(layout.hit(point).is_none());
	assert_eq!(layout.hit_touch(point, 44.0).unwrap().id, buttons[0].id);
	assert!(app.overflow_scrollbar_at(point.0, point.1).is_some());
	send_reader_touch(&mut app, 1, TouchPhase::Started, point);
	let captured = app.interaction.widgets.captured;
	send_reader_touch(&mut app, 1, TouchPhase::Ended, point);
	assert_eq!(captured, None, "the painted thumb owns the touch");
	assert!(app.status.message().is_empty());

	let copy = buttons[0].rect;
	let point = (copy.x + copy.w / 2.0, copy.y + copy.h / 2.0);
	send_reader_touch(&mut app, 2, TouchPhase::Started, point);
	assert_eq!(app.interaction.widgets.captured, Some(buttons[0].id));
	send_reader_touch(&mut app, 2, TouchPhase::Cancelled, point);
}

#[test]
fn a_copy_button_does_not_cover_the_pinned_scrollbar_thumb() {
	let line = format!("{}\n", "very_wide_line_".repeat(60));
	let source = format!(
		"{}\n```text\n{}```\n",
		"Preamble.\n\n".repeat(40),
		line.repeat(40)
	);
	let (mut app, _) = reader(&source, 240.0);
	let snapshot = &app.readers.session.display.snapshot;
	let index = snapshot.blocks.len() - 1;
	let block = &snapshot.blocks[index];
	let mut code = block.codeblock_rect(0).expect("the final code block");
	code.y += block.y;
	let code_top = code.y;
	app.preferences.values.codeblock_copy = true;
	app.readers.session.scrolling.offset = code_top - 8.0;
	assert_eq!(code_buttons(&mut app).len(), 1);
	app.readers.session.scrolling.offset = code.y - app.viewport() + 28.5;
	let bar = app.overflow_scrollbar(index, 0).unwrap();
	let max = bar.max_scroll();
	app.readers
		.session
		.display
		.horizontal
		.insert((index, 0), max);
	let bar = app.overflow_scrollbar(index, 0).unwrap();
	let point = (
		bar.thumb.x + bar.thumb.w / 2.0,
		bar.thumb.y + bar.thumb.h / 2.0,
	);
	let code = app.view_geometry().window_rect(code);
	let copy_rect = crate::layout::Rect {
		x: code.x + code.w - 28.0,
		w: 28.0,
		h: 28.0,
		..code
	};
	assert!(copy_rect.contains(point.0, point.1));
	for copy_enabled in [false, true] {
		app.preferences.values.codeblock_copy = copy_enabled;
		app.readers
			.session
			.display
			.horizontal
			.insert((index, 0), max);
		app.interaction.pointer.move_to(point);
		app.pointer_pressed();
		assert!(
			app.interaction.pointer.scrollbar().is_some(),
			"copy enabled: {copy_enabled}"
		);
		app.pointer_moved(PhysicalPosition::new(
			f64::from(point.0 - 80.0),
			f64::from(point.1),
		));
		assert!(app.readers.session.display.horizontal[&(index, 0)] < max);
		app.pointer_released();
	}
	// Scrolling back to the top of the block restores its copy control.
	app.readers.session.scrolling.offset = code_top - 8.0;
	assert_eq!(code_buttons(&mut app).len(), 1);
}

#[test]
fn codeblock_copy_button_uses_original_text_and_shared_click_geometry() {
	let code = "\tSELECT '中文🙂';  \n\n  SELECT 2;\n";
	let source =
		format!("```sql\n{code}```\n\nInline `code`.\n\n    indented\n");
	let (mut app, _) = reader(&source, 300.);
	let buttons = code_buttons(&mut app);
	assert_eq!(buttons.len(), 2);
	assert_ne!(buttons[0].id, buttons[1].id);
	assert!(buttons[0].icon.is_some());
	let Command::Document(DocumentCommand::CopyCode {
		revision,
		block,
		node,
	}) = buttons[0].action
	else {
		panic!()
	};
	let placed = &app.readers.session.display.snapshot.blocks[block];
	assert_eq!(placed.layout.text[node].text.as_str(), code);
	let bounds = placed.codeblock_rect(node).unwrap();
	let view = app.view_geometry();
	assert!(
		(buttons[0].rect.x - (view.left + bounds.x + bounds.w - 28.)).abs()
			< 0.01
	);
	assert!(
		(buttons[0].rect.y - (view.top + placed.y + bounds.y - view.scroll))
			.abs()
			< 0.01
	);
	let point = (buttons[0].rect.x + 14., buttons[0].rect.y + 14.);
	app.interaction.pointer.move_to(point);
	app.refresh_hover();
	assert_eq!(
		app.interaction.pointer.hover_control(),
		Some(app.preferences.values.lang().copy_code())
	);
	app.pointer_pressed();
	assert!(app.interaction.pointer.drag().is_none());
	assert_eq!(app.release_widget(), Some(buttons[0].action));

	// A release outside the control cancels the copy.
	app.press_widget(&buttons);
	app.interaction.pointer.move_to((0., 0.));
	assert_eq!(app.release_widget(), None);

	// Old revisions and ordinary prose never reach the clipboard.
	app.action(Command::Document(DocumentCommand::CopyCode {
		revision: revision + 1,
		block,
		node,
	}));
	assert!(app.status.message().is_empty());
	let prose = app
		.readers
		.session
		.display
		.snapshot
		.blocks
		.iter()
		.enumerate()
		.find(|(_, b)| b.layout.text.iter().any(|n| n.codeblock.is_none()))
		.unwrap()
		.0;
	app.action(Command::Document(DocumentCommand::CopyCode {
		revision,
		block: prose,
		node: 0,
	}));
	assert!(app.status.message().is_empty());

	let version = app.readers.session.version;
	app.action(Command::Settings(SettingsCommand::CodeCopy));
	assert!(!app.preferences.values.codeblock_copy);
	assert_eq!(app.readers.session.version, version);
	assert!(code_buttons(&mut app).is_empty());
	app.action(buttons[0].action);
	assert!(app.status.message().is_empty());
	app.action(Command::Settings(SettingsCommand::CodeCopy));
	assert_eq!(code_buttons(&mut app).len(), 2);
}

#[test]
fn codeblock_copy_tracks_scroll_disclosures_and_horizontal_overflow() {
	let source = format!("```\n{}\n```\n", "\tlong line 中文 ".repeat(80));
	let (mut app, document) = reader(&source, 240.);
	let first = code_buttons(&mut app).remove(0);
	app.readers.session.display.horizontal.insert((0, 0), 90.);
	assert_eq!(code_buttons(&mut app)[0].rect, first.rect);
	let wrapped = LayoutEngine::new().layout(
		&document,
		&LayoutOptions {
			width: 240.,
			codeblock_wrap: true,
			..app.options()
		},
	);
	let before = app.readers.session.display.snapshot.blocks[0].layout.text[0]
		.text
		.clone();
	app.readers.session.display.snapshot = wrapped;
	assert_eq!(
		app.readers.session.display.snapshot.blocks[0].layout.text[0].text,
		before
	);
	assert_eq!(code_buttons(&mut app).len(), 1);
	app.readers.session.scrolling.offset = 2000.;
	assert!(code_buttons(&mut app).is_empty());

	let (mut app, _) = reader(
		"<details>\n<summary>Example</summary>\n\n```sh\n\techo hello\n```\n\n</details>\n",
		300.,
	);
	assert!(code_buttons(&mut app).is_empty());
	let id = app.readers.session.display.snapshot.blocks[0].id;
	app.toggle_details(id);
	let buttons = code_buttons(&mut app);
	assert_eq!(buttons.len(), 1);
	let Command::Document(DocumentCommand::CopyCode { block, node, .. }) =
		buttons[0].action
	else {
		panic!()
	};
	let placed = &app.readers.session.display.snapshot.blocks[block];
	let rect = placed.codeblock_rect(node).unwrap();
	let cluster = placed.layout.text[node].clusters.iter().next().unwrap();
	let cluster_rect = placed.rect(cluster.command, cluster.rect).unwrap();
	assert!(cluster_rect.y >= rect.y && cluster_rect.y < rect.y + rect.h);
	app.toggle_details(id);
	assert!(code_buttons(&mut app).is_empty());
}

#[test]
fn page_keys_follow_rendered_lines_and_shift_space_goes_back() {
	use winit::keyboard::{Key, NamedKey};
	let (mut app, _) = reader(&"Body line.\n\n".repeat(200), 760.0);
	let viewport = app.viewport();
	let snapshot = app.readers.session.display.snapshot.clone();
	let settle = |app: &mut App<StubProxy>| {
		app.readers.session.advance_scroll(
			Instant::now() + Duration::from_secs(1),
			app.viewport(),
		);
	};
	let start = app.readers.session.scrolling.offset;
	let forward = snapshot.page_scroll_offset(start, viewport, true);
	assert!(forward - start >= viewport * 0.5 - 0.01);
	assert!(
		(forward - viewport * 0.9).abs() >= 0.01,
		"the page lands on an actual line rather than the fixed fallback"
	);
	assert!(app.key_pressed(&Key::Named(NamedKey::PageDown)));
	assert_eq!(app.readers.session.scrolling.target, Some(forward));
	settle(&mut app);
	assert!((app.readers.session.scrolling.offset - forward).abs() < 0.01);

	let before_space = app.readers.session.scrolling.offset;
	let after_space = snapshot.page_scroll_offset(before_space, viewport, true);
	assert!(app.key_pressed(&Key::Character(" ".into())));
	assert_eq!(app.readers.session.scrolling.target, Some(after_space));
	settle(&mut app);
	assert!((app.readers.session.scrolling.offset - after_space).abs() < 0.01);

	let before_up = app.readers.session.scrolling.offset;
	let after_up = snapshot.page_scroll_offset(before_up, viewport, false);
	assert!(app.key_pressed(&Key::Named(NamedKey::PageUp)));
	assert_eq!(app.readers.session.scrolling.target, Some(after_up));
	settle(&mut app);
	assert!((app.readers.session.scrolling.offset - after_up).abs() < 0.01);

	let before_shift = app.readers.session.scrolling.offset;
	let after_shift =
		snapshot.page_scroll_offset(before_shift, viewport, false);
	app.interaction.pointer.set_modifiers(ModifiersState::SHIFT);
	assert!(app.key_pressed(&Key::Character(" ".into())));
	assert_eq!(app.readers.session.scrolling.target, Some(after_shift));
	settle(&mut app);
	assert!((app.readers.session.scrolling.offset - after_shift).abs() < 0.01);
	assert!(after_shift < before_shift);
}

#[test]
fn continuous_page_keys_cover_the_document_without_gaps_or_moving_at_bounds() {
	use winit::keyboard::{Key, NamedKey};
	let (mut app, _) = reader(&"Body line.\n\n".repeat(160), 760.0);
	let viewport = app.viewport();
	let max = app.readers.session.display.snapshot.scroll_limit(viewport);
	assert!(max > viewport);
	let settle = |app: &mut App<StubProxy>| {
		app.readers.session.advance_scroll(
			Instant::now() + Duration::from_secs(1),
			app.viewport(),
		);
	};
	let mut previous = 0.0;
	for _ in 0..100 {
		assert!(app.key_pressed(&Key::Named(NamedKey::PageDown)));
		settle(&mut app);
		let current = app.readers.session.scrolling.offset;
		assert!(current >= previous - 0.01);
		assert!(current <= previous + viewport + 0.01);
		if (current - max).abs() < 0.01 {
			previous = current;
			break;
		}
		previous = current;
	}
	assert!((previous - max).abs() < 0.01);
	assert!(app.key_pressed(&Key::Named(NamedKey::PageDown)));
	assert!(!app.readers.session.scroll_animating());
	assert_eq!(app.readers.session.scrolling.offset, max);

	for _ in 0..100 {
		assert!(app.key_pressed(&Key::Named(NamedKey::PageUp)));
		settle(&mut app);
		let current = app.readers.session.scrolling.offset;
		assert!(current <= previous + 0.01);
		assert!(current >= previous - viewport - 0.01);
		if current <= 0.01 {
			previous = current;
			break;
		}
		previous = current;
	}
	assert_eq!(previous, 0.0);
	assert!(app.key_pressed(&Key::Named(NamedKey::PageUp)));
	assert!(!app.readers.session.scroll_animating());
	assert_eq!(app.readers.session.scrolling.offset, 0.0);
}

#[test]
fn page_keys_do_not_scroll_behind_a_panel_or_quick_open() {
	use crate::state::{PanelPage, PanelTab};
	use winit::keyboard::{Key, NamedKey};
	let (mut app, _) = reader(&"Body line.\n\n".repeat(100), 760.0);
	app.readers.session.scrolling.offset = 120.0;
	app.show_panel(PanelPage::Settings(PanelTab::Generic));
	for key in [
		Key::Named(NamedKey::PageDown),
		Key::Named(NamedKey::PageUp),
		Key::Character(" ".into()),
	] {
		assert!(app.key_pressed(&key));
		assert_eq!(app.readers.session.scrolling.offset, 120.0);
		assert!(!app.readers.session.scroll_animating());
	}
	app.show_panel(PanelPage::Closed);
	app.open_quick_open();
	app.interaction
		.pointer
		.set_modifiers(ModifiersState::empty());
	for key in [
		Key::Named(NamedKey::PageDown),
		Key::Named(NamedKey::PageUp),
		Key::Character(" ".into()),
	] {
		assert!(app.key_pressed(&key));
		assert_eq!(app.readers.session.scrolling.offset, 120.0);
		assert!(!app.readers.session.scroll_animating());
	}
	app.close_quick_open();
}

#[test]
fn end_follow_requires_explicit_end_and_pending_images() {
	use winit::keyboard::{Key, NamedKey};
	let (mut app, _) = reader("Short document.", 760.0);
	app.readers.session.scrolling.offset = 0.0;
	assert!(app.key_pressed(&Key::Named(NamedKey::End)));
	assert!(app.readers.session.display.follow_end_revision.is_none());
	assert!(!app.readers.session.scroll_animating());
}

#[test]
fn end_follow_key_chases_growing_image_geometry() {
	use markview_layout::image::ImageInfo;
	use winit::keyboard::{Key, NamedKey};
	let (mut app, document) = reader(&"Body line.\n\n".repeat(120), 760.0);
	app.readers.session.display.snapshot.images.entries.insert(
		"picture.png".into(),
		ImageInfo {
			loading: true,
			version: 1,
			..Default::default()
		},
	);
	assert!(app.key_pressed(&Key::Named(NamedKey::End)));
	assert_eq!(app.readers.session.display.follow_end_revision, Some(1));
	let viewport = app.viewport();
	let old_max = app.readers.session.display.snapshot.scroll_limit(viewport);
	app.readers
		.session
		.advance_scroll(Instant::now() + Duration::from_secs(1), viewport);
	assert!((app.readers.session.scrolling.offset - old_max).abs() < 0.01);
	let mut layout = app.readers.session.display.snapshot.clone();
	layout.height += 800.;
	if let Some(last) = layout.blocks.last_mut() {
		last.y += 800.;
	}
	layout.images.entries.insert(
		"picture.png".into(),
		ImageInfo {
			version: 2,
			size: Some((512, 512)),
			..Default::default()
		},
	);
	let new_max = layout.scroll_limit(viewport);
	assert!(new_max > old_max + 1.);
	app.readers.session.accept(
		ReaderSnapshot {
			blocked_images: Default::default(),
			document,
			layout,
			content_version: 1,
			complete: true,
			parse_complete: true,
			remote_deferred: 0,
		},
		viewport,
		None,
	);
	assert!(app.readers.session.display.follow_end_revision.is_none());
	assert!(app.readers.session.scroll_animating());
	app.readers
		.session
		.advance_scroll(Instant::now() + Duration::from_secs(10), viewport);
	assert!((app.readers.session.scrolling.offset - new_max).abs() < 0.01);
}

#[test]
fn end_follow_is_cleared_by_superseding_input_and_hidden_tabs() {
	use markview_layout::image::ImageInfo;
	use winit::keyboard::{Key, NamedKey};
	let (mut app, _) = reader(&"Body line.\n\n".repeat(120), 760.0);
	let pending = |app: &mut App<StubProxy>| {
		app.readers.session.display.snapshot.images.entries.insert(
			"picture.png".into(),
			ImageInfo {
				loading: true,
				version: 1,
				..Default::default()
			},
		);
	};
	pending(&mut app);
	assert!(app.key_pressed(&Key::Named(NamedKey::End)));
	assert_eq!(app.readers.session.display.follow_end_revision, Some(1));
	app.scroll_by(-40.0);
	assert!(app.readers.session.display.follow_end_revision.is_none());
	pending(&mut app);
	assert!(app.key_pressed(&Key::Named(NamedKey::End)));
	assert_eq!(app.readers.session.display.follow_end_revision, Some(1));
	let hidden = PathBuf::from("/tmp/markview-end-follow-hidden.md");
	app.readers.open(hidden, Instant::now());
	assert!(app.readers.session.display.follow_end_revision.is_none());
	assert!(
		app.readers
			.session_at(0)
			.unwrap()
			.display
			.follow_end_revision
			.is_none()
	);
}

#[test]
fn end_follow_survives_stale_and_partial_reload_snapshots() {
	use markview_layout::image::ImageInfo;
	use winit::keyboard::{Key, NamedKey};
	let (mut app, document) = reader(&"Body line.\n\n".repeat(120), 760.0);
	let viewport = app.viewport();
	let stale_layout = app.readers.session.display.snapshot.clone();
	let (new_page, updated) = reader(&"More lines.\n\n".repeat(180), 760.0);
	app.readers.session.content_version = 2;
	app.readers.session.layout_pending = true;
	assert!(app.key_pressed(&Key::Named(NamedKey::End)));
	assert_eq!(app.readers.session.display.follow_end_revision, Some(2));
	let snapshot =
		|layout: LayoutSnapshot, content_version: u64, complete: bool| {
			ReaderSnapshot {
				blocked_images: Default::default(),
				document: if content_version == 1 {
					document.clone()
				} else {
					updated.clone()
				},
				layout,
				content_version,
				complete,
				parse_complete: true,
				remote_deferred: 0,
			}
		};
	app.readers
		.session
		.accept(snapshot(stale_layout, 1, true), viewport, None);
	assert_eq!(app.readers.session.display.follow_end_revision, Some(2));
	// `Event::Parsed` can arrive before the first layout of revision 2.
	app.readers.session.parse_complete = true;
	let mut pending_layout = new_page.readers.session.display.snapshot.clone();
	pending_layout.images.entries.insert(
		"picture.png".into(),
		ImageInfo {
			loading: true,
			version: 1,
			..Default::default()
		},
	);
	app.readers.session.accept(
		snapshot(pending_layout.clone(), 2, false),
		viewport,
		None,
	);
	assert_eq!(app.readers.session.display.follow_end_revision, Some(2));
	app.readers.session.accept(
		snapshot(pending_layout.clone(), 2, true),
		viewport,
		None,
	);
	assert_eq!(app.readers.session.display.follow_end_revision, Some(2));
	let pending_limit =
		app.readers.session.display.snapshot.scroll_limit(viewport);
	let scroll = &app.readers.session.scrolling;
	assert!(
		(scroll.target.unwrap_or(scroll.offset) - pending_limit).abs() < 0.01
	);
	let mut resolved_layout = pending_layout;
	resolved_layout.height += 600.;
	if let Some(last) = resolved_layout.blocks.last_mut() {
		last.y += 600.;
	}
	resolved_layout.images.entries.insert(
		"picture.png".into(),
		ImageInfo {
			version: 2,
			size: Some((512, 512)),
			..Default::default()
		},
	);
	let final_limit = resolved_layout.scroll_limit(viewport);
	assert!(final_limit > pending_limit + 1.);
	app.readers.session.accept(
		snapshot(resolved_layout, 2, true),
		viewport,
		None,
	);
	assert!(app.readers.session.display.follow_end_revision.is_none());
	assert!(app.readers.session.scroll_animating());
	assert_eq!(app.readers.session.scrolling.target, Some(final_limit));
	app.readers
		.session
		.advance_scroll(Instant::now() + Duration::from_secs(10), viewport);
	assert!(!app.readers.session.scroll_animating());
	assert!((app.readers.session.scrolling.offset - final_limit).abs() < 0.01);
}

#[test]
fn the_default_outline_remains_a_temporary_overlay_without_document_shift() {
	let source = format!("# One\n\n## Two\n\n{}", "Body line.\n\n".repeat(100));
	let (mut app, _) = reader(&source, 760.0);
	let left = app.view_geometry().left;
	let clip = app.view_geometry().clip();
	let width = app.options().width;
	app.action(Command::Document(DocumentCommand::Outline));
	assert!(app.interaction.overlays.outline.open());
	assert_eq!(app.outline_inset(), 0.0);
	assert_eq!(app.view_geometry().left, left);
	assert_eq!(app.view_geometry().clip().w, clip.w);
	assert_eq!(app.options().width, width);
	// An outside press still dismisses the temporary drawer.
	app.interaction.pointer.move_to((120.0, 300.0));
	app.pointer_pressed();
	assert!(!app.interaction.overlays.outline.open());
	app.pointer_released();
}

#[test]
fn pinned_outline_reserves_space_stays_open_and_leaves_the_document_usable() {
	use crate::state::SettingsCommand;
	use winit::keyboard::{Key, NamedKey};
	let source = format!("# One\n\n## Two\n\n{}", "Body line.\n\n".repeat(100));
	let (mut app, _) = reader(&source, 760.0);
	app.preferences.values.width = 1000.0;
	app.action(Command::Settings(SettingsCommand::OutlinePinned));
	app.advance_drawers(Instant::now() + std::time::Duration::from_secs(1));
	assert!(app.preferences.values.outline_pinned);
	assert!(app.interaction.overlays.outline.open());
	assert_eq!(app.outline_inset(), 300.0);
	assert_eq!(app.view_geometry().clip().w, 900.0);
	assert_eq!(app.view_geometry().right, 300.0);
	assert_eq!(app.options().width, 860.0);
	assert!((app.view_geometry().left - 70.0).abs() < 0.01);
	app.show_document_scrollbar(Instant::now());
	let bar = app
		.document_scrollbar()
		.expect("pinned body keeps its scrollbar");
	let (track, _) = bar.bars();
	assert_eq!(track.x + track.w, 900.0);
	let drawer = app.outline_drawer();
	app.interaction
		.pointer
		.move_to((drawer.x + 20.0, drawer.y + 80.0));
	assert!(app.pointer_in_outline());
	// A press on reading text neither closes the drawer nor loses selection.
	let placed = &app.readers.session.display.snapshot.blocks[0];
	let (command, _, rect) = placed.clusters().next().unwrap();
	let rect = app
		.view_geometry()
		.window_rect(placed.rect(command, rect).unwrap());
	let point = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
	assert!(
		app.document_interaction()
			.contains_text(markview_interaction::Point::new(point.0, point.1))
	);
	app.interaction.pointer.move_to(point);
	app.pointer_pressed();
	assert!(app.interaction.overlays.outline.open());
	assert!(app.interaction.selection.is_some());
	app.pointer_released();
	// Heading navigation keeps the pinned drawer open.
	app.action(Command::Document(DocumentCommand::OutlineGoto(1)));
	assert!(app.interaction.overlays.outline.open());
	// Arrow keys still scroll the document rather than moving outline selection.
	let start = app.readers.session.scrolling.offset;
	assert!(app.key_pressed(&Key::Named(NamedKey::ArrowDown)));
	app.readers.session.advance_scroll(
		Instant::now() + Duration::from_secs(1),
		app.viewport(),
	);
	assert!(app.readers.session.scrolling.offset > start);
	// Ctrl+B hides and reopens in pinned mode, saving visibility separately.
	app.action(Command::Document(DocumentCommand::Outline));
	assert!(!app.interaction.overlays.outline.open());
	assert!(app.preferences.values.outline_pinned);
	assert!(!app.preferences.values.outline_visible);
	assert_eq!(app.outline_inset(), 0.0);
	assert_eq!(app.options().width, 1000.0);
	app.action(Command::Document(DocumentCommand::Outline));
	assert!(app.interaction.overlays.outline.open());
	assert_eq!(app.outline_inset(), 300.0);
	assert!(app.preferences.values.outline_visible);
	// Unpinning leaves it visible as a temporary overlay with no reserved width.
	app.action(Command::Settings(SettingsCommand::OutlinePinned));
	app.advance_drawers(Instant::now() + std::time::Duration::from_secs(1));
	assert!(!app.preferences.values.outline_pinned);
	assert!(app.interaction.overlays.outline.open());
	assert_eq!(app.outline_inset(), 0.0);
	assert_eq!(app.view_geometry().clip().w, 1200.0);
}

#[test]
fn pinned_outline_coexists_with_folder_and_ignores_phone_layout() {
	use crate::app::folder::Tree;
	use crate::state::SettingsCommand;
	let source = format!("# One\n\n## Two\n\n{}", "Body line.\n\n".repeat(60));
	let (mut app, _) = reader(&source, 760.0);
	let dir = crate::test_support::TestDir::new();
	std::fs::write(dir.path().join("note.md"), "# Note").unwrap();
	app.folder.tree = Some(Tree::read(dir.path().into()).unwrap());
	app.set_folder_open(true);
	app.advance_drawers(Instant::now() + std::time::Duration::from_secs(1));
	app.action(Command::Settings(SettingsCommand::OutlinePinned));
	app.advance_drawers(Instant::now() + std::time::Duration::from_secs(1));
	assert!(app.folder.open);
	assert_eq!(app.folder_inset(), 260.0);
	assert_eq!(app.outline_inset(), 300.0);
	assert_eq!(app.options().width, 600.0);
	assert_eq!(app.view_geometry().clip().w, 900.0);
	assert!((app.view_geometry().left - 280.0).abs() < 0.01);
	// The phone layout keeps the mobile drawer behavior even with the preference.
	app.tab_strip.phone = true;
	assert_eq!(app.outline_inset(), 0.0);
}

#[test]
fn narrow_pinned_overlay_dismisses_outside_click_without_clearing_pin() {
	use crate::app::folder::Tree;
	use crate::state::SettingsCommand;
	let source = format!("# One\n\n## Two\n\n{}", "Body line.\n\n".repeat(60));
	let (mut app, _) = reader(&source, 760.0);
	let dir = crate::test_support::TestDir::new();
	std::fs::write(dir.path().join("note.md"), "# Note").unwrap();
	app.folder.tree = Some(Tree::read(dir.path().into()).unwrap());
	app.set_folder_open(true);
	app.preferences.values.folder_width = 600.0;
	app.preferences.values.outline_width = 600.0;
	app.advance_drawers(Instant::now() + std::time::Duration::from_secs(1));
	app.action(Command::Settings(SettingsCommand::OutlinePinned));
	app.advance_drawers(Instant::now() + std::time::Duration::from_secs(1));
	assert!(app.preferences.values.outline_pinned);
	assert!(app.interaction.overlays.outline.open());
	assert_eq!(app.outline_inset(), 0.0);
	app.interaction.pointer.move_to((100.0, 10.0));
	app.pointer_pressed();
	assert!(!app.interaction.overlays.outline.open());
	assert!(app.preferences.values.outline_pinned);
	app.pointer_released();
}
