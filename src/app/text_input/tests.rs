use super::*;
use crate::state::{
	ChromeCommand, DocumentCommand, ExportCommand, SearchCommand,
};
use crate::{
	app::{Event, window::Loop},
	cli::{LaunchOptions, Mode},
	state::PanelPage,
};
use markview_platform::event::DeviceId;
use winit::window::WindowId;

#[derive(Clone)]
struct Proxy;
impl SendEvent for Proxy {
	fn try_send(&self, _: Event) -> bool {
		true
	}
}
struct TestLoop;
impl Loop for TestLoop {
	fn exit(&self) {
		panic!("input must not quit reader")
	}
}
fn app() -> App<Proxy> {
	let mut app = App::new(
		LaunchOptions {
			mode: Mode::Smoke,
			options: crate::test_support::options(),
			..Default::default()
		},
		Proxy,
	);
	app.ui = crate::test_support::shaper();
	app.show_panel(PanelPage::Export);
	app.interaction.widgets.focus = Some(
		Command::Chrome(ChromeCommand::FocusInput(TextField::ExportTitle))
			.widget_id(),
	);
	app.reveal_panel_focus();
	app.sync_input();
	app
}
fn event(app: &mut App<Proxy>, event: WindowEvent) {
	app.handle_window_event(&TestLoop, WindowId::from_raw(0), event);
}

fn touch(
	app: &mut App<Proxy>,
	id: u64,
	phase: markview_platform::event::TouchPhase,
	point: (f32, f32),
) {
	let scale = app.dimensions().2;
	let insets = app.insets();
	event(
		app,
		WindowEvent::Touch(markview_platform::event::Touch {
			device_id: DeviceId::from_raw(0),
			id,
			phase,
			location: winit::dpi::PhysicalPosition::new(
				((point.0 + insets[0]) * scale) as f64,
				((point.1 + insets[1]) * scale) as f64,
			),
			force: None,
		}),
	);
}

fn field_app(id: TextField, root: &std::path::Path) -> App<Proxy> {
	let mut app = app();
	app.folder_loaded(0, false, crate::app::folder::Tree::read(root.into()));
	match id {
		TextField::Url | TextField::Files => app.show_panel(PanelPage::Closed),
		TextField::QuickOpen => app.open_quick_open(),
		TextField::Search => {
			app.show_panel(PanelPage::Closed);
			app.readers.session.path = Some("search.md".into());
			app.open_search();
		}
		TextField::ExportTitle => {}
	}

	app
}

fn keyboard(
	app: &mut App<Proxy>,
	key: Key,
	text: Option<&str>,
	state: ElementState,
	repeat: bool,
) {
	use winit::keyboard::{KeyCode, KeyLocation, PhysicalKey};
	event(
		app,
		WindowEvent::KeyboardInput {
			device_id: DeviceId::from_raw(0),
			event: markview_platform::event::KeyEvent {
				physical_key: PhysicalKey::Code(KeyCode::KeyQ),
				key_without_modifiers: key.clone(),
				logical_key: key,
				text: text.map(Into::into),
				text_with_all_modifiers: None,
				location: KeyLocation::Standard,
				state,
				repeat,
			},
			is_synthetic: false,
		},
	);
}

#[test]
fn window_routes_composition_and_typing_to_each_focused_field_once() {
	use ElementState::{Pressed, Released};
	let dir = crate::test_support::TestDir::new();
	for id in [
		TextField::Url,
		TextField::Files,
		TextField::QuickOpen,
		TextField::Search,
		TextField::ExportTitle,
	] {
		let mut app = field_app(id, dir.path());
		app.action(Command::Chrome(ChromeCommand::FocusInput(id)));
		assert_eq!(app.text_input.focused, Some(id));
		let (input, ui) = app.input(id);
		input.set_text(ui, "");
		event(&mut app, WindowEvent::Ime(Ime::Enabled));
		for cancel in [true, false] {
			event(
				&mut app,
				WindowEvent::Ime(Ime::Preedit("ni".into(), Some((2, 2)))),
			);
			for key in [
				Key::Named(NamedKey::Enter),
				Key::Named(NamedKey::ArrowDown),
				Key::Character(" ".into()),
			] {
				keyboard(&mut app, key, Some(" "), Pressed, false);
				assert!(app.input(id).0.is_composing(), "{id:?}");
				assert_eq!(app.input(id).0.text(), "");
			}
			if cancel {
				keyboard(
					&mut app,
					Key::Named(NamedKey::Escape),
					None,
					Pressed,
					false,
				);
			} else {
				event(&mut app, WindowEvent::Ime(Ime::Commit("你".into())));
			}
			assert!(!app.input(id).0.is_composing());
			assert_eq!(app.text_input.focused, Some(id));
		}
		for (state, repeat) in
			[(Pressed, false), (Pressed, true), (Released, false)]
		{
			keyboard(
				&mut app,
				Key::Character("q".into()),
				Some("q"),
				state,
				repeat,
			);
		}
		assert_eq!(app.input(id).0.text(), "你qq");
		let primary = if markview_platform::command_key() {
			ModifiersState::META
		} else {
			ModifiersState::CONTROL
		};
		app.interaction.pointer.set_modifiers(primary);
		keyboard(&mut app, Key::Character("a".into()), None, Pressed, false);
		assert_eq!(app.input(id).0.selected_text(), Some("你qq"));
		assert!(app.interaction.selection.is_none());
		app.interaction
			.pointer
			.set_modifiers(ModifiersState::empty());
		event(&mut app, WindowEvent::Ime(Ime::Preedit("ma".into(), None)));
		event(&mut app, WindowEvent::Focused(false));
		event(&mut app, WindowEvent::Ime(Ime::Commit("吗".into())));
		assert!(!app.input(id).0.is_composing());
		assert_eq!(app.input(id).0.text(), "你qq");
	}
}

#[test]
fn window_focus_change_cancels_preedit_before_routing_new_text() {
	let dir = crate::test_support::TestDir::new();
	let mut app = field_app(TextField::Files, dir.path());
	app.action(Command::Chrome(ChromeCommand::FocusInput(TextField::Files)));
	event(
		&mut app,
		WindowEvent::Ime(Ime::Preedit("ma".into(), Some((2, 2)))),
	);
	assert!(app.input(TextField::Files).0.is_composing());

	app.action(Command::Chrome(ChromeCommand::FocusInput(TextField::Url)));
	assert!(!app.input(TextField::Files).0.is_composing());
	event(&mut app, WindowEvent::Ime(Ime::Commit("吗".into())));
	assert_eq!(app.input(TextField::Url).0.text(), "吗");
	assert_eq!(app.input(TextField::Files).0.text(), "");
}

#[test]
fn window_escape_retains_the_existing_panel_and_folder_close_policy() {
	let mut app = app();
	app.folder.open = true;
	let escape = Key::Named(NamedKey::Escape);
	keyboard(&mut app, escape.clone(), None, ElementState::Pressed, false);
	assert!(app.interaction.panel_open());
	assert!(app.folder.open);
	assert_eq!(app.text_input.focused, None);
	keyboard(&mut app, escape, None, ElementState::Pressed, false);
	assert!(!app.folder.open);
	assert!(!app.interaction.panel_open());
}

#[test]
fn touchscreen_taps_position_the_caret_in_every_input() {
	use markview_platform::event::TouchPhase::{Ended, Started};
	let dir = crate::test_support::TestDir::new();
	for id in [
		TextField::Url,
		TextField::Files,
		TextField::QuickOpen,
		TextField::Search,
		TextField::ExportTitle,
	] {
		let mut app = field_app(id, dir.path());
		let (input, ui) = app.input(id);
		input.set_text(ui, "a中👩‍💻z");
		input.select_all(ui);
		let (rect, _) = app.input_geometry(id).unwrap();
		let start = (rect.x + 8.0, rect.y + rect.h / 2.0);
		touch(&mut app, 1, Started, start);
		touch(&mut app, 1, Ended, start);
		assert_eq!(app.text_input.focused, Some(id));
		assert!(app.input(id).0.selected_text().is_none());
		app.commit_native_input("L".into());
		assert_eq!(app.input(id).0.text(), "La中👩‍💻z", "{id:?}");

		let end = (rect.x + rect.w - 8.0, start.1);
		touch(&mut app, 2, Started, end);
		touch(&mut app, 2, Ended, end);
		app.commit_native_input("R".into());
		assert_eq!(app.input(id).0.text(), "La中👩‍💻zR", "{id:?}");
	}
}

#[test]
fn touchscreen_drag_moves_a_collapsed_caret_and_keeps_the_ime_session() {
	use markview_platform::event::TouchPhase::{Ended, Moved, Started};
	let mut app = app();
	let initial_scroll = app.panel_scroll_range().unwrap().0;
	let id = TextField::ExportTitle;
	let (rect, _) = app.input_geometry(id).unwrap();
	let (input, ui) = app.input(id);
	input.set_text(ui, "a中👩‍💻z");
	input.move_cursor(ui, Motion::Start, false);
	input.move_cursor(ui, Motion::Right, false);
	input.move_cursor(ui, Motion::Right, false);
	let Draw::Clipped { draws, .. } =
		input.draw(ui, rect, true, true, "").pop().unwrap()
	else {
		panic!("input text is clipped");
	};
	let Draw::Rect(middle, _) = draws.last().unwrap() else {
		panic!("input draws the caret last");
	};
	input.select_all(ui);
	event(&mut app, WindowEvent::Ime(Ime::Enabled));
	let start = (rect.x + rect.w - 8.0, rect.y + rect.h / 2.0);
	let target = (middle.x, start.1 + 10.0);
	touch(&mut app, 1, Started, start);
	touch(&mut app, 1, Moved, target);
	assert!(app.readers.session.export_title.selected_text().is_none());
	assert!(app.text_input.ime_enabled);
	assert_eq!(app.panel_scroll_range().unwrap().0, initial_scroll);
	touch(&mut app, 1, Ended, target);
	app.commit_native_input("|".into());
	assert_eq!(app.readers.session.export_title.text(), "a中|👩‍💻z");
	assert!(!app.advance_gestures(Instant::now() + Duration::from_secs(1)));
}

#[test]
fn cancelled_multitouch_and_vertical_gestures_do_not_reposition_the_caret() {
	use markview_platform::event::TouchPhase::{
		Cancelled, Ended, Moved, Started,
	};
	let mut app = app();
	app.readers
		.session
		.export_title
		.set_text(&mut app.ui, "original");
	let (rect, _) = app.input_geometry(TextField::ExportTitle).unwrap();
	let start = (rect.x + 8.0, rect.y + rect.h / 2.0);
	touch(&mut app, 1, Started, start);
	touch(&mut app, 1, Cancelled, start);
	touch(&mut app, 2, Started, start);
	touch(&mut app, 3, Started, (start.0 + 40.0, start.1));
	touch(&mut app, 2, Ended, start);
	touch(&mut app, 3, Ended, start);
	touch(&mut app, 4, Started, start);
	touch(&mut app, 4, Moved, (start.0, start.1 - 40.0));
	touch(&mut app, 4, Ended, (start.0, start.1 - 40.0));
	app.commit_native_input("|".into());
	assert_eq!(app.readers.session.export_title.text(), "original|");
}

#[test]
fn slash_is_literal_text_in_export_and_search_inputs() {
	let mut app = app();
	let slash = Key::Character("/".into());
	assert_eq!(app.input_key(&slash, Some("/")), Outcome::Consumed);
	assert_eq!(app.readers.session.export_title.text(), "/");
	assert!(!app.readers.session.search.open);
	app.readers.session.path = Some("search.md".into());
	app.open_search();
	assert_eq!(app.input_key(&slash, Some("/")), Outcome::Consumed);
	assert_eq!(app.readers.session.search.input.text(), "/");
	assert!(app.readers.session.search.open);
}

#[test]
fn slash_followed_by_typing_starts_a_new_query() {
	let mut app = app();
	app.readers.session.path = Some("search.md".into());
	app.show_panel(PanelPage::Closed);
	app.readers
		.session
		.search
		.input
		.set_text(&mut app.ui, "old");
	assert!(app.key_pressed(&Key::Character("/".into())));
	for c in "foobar".chars() {
		let text = c.to_string();
		assert_eq!(
			app.input_key(&Key::Character(text.clone().into()), Some(&text)),
			Outcome::Consumed
		);
	}
	assert!(app.readers.session.search.open);
	assert_eq!(app.readers.session.search.input.text(), "foobar");
}

#[test]
fn form_focus_routes_typing_ime_and_tab_without_document_shortcuts() {
	let mut app = app();
	assert_eq!(
		app.input_key(&Key::Character("q".into()), Some("q")),
		Outcome::Consumed
	);
	assert_eq!(app.readers.session.export_title.text(), "q");
	app.readers.session.export_title.select_all(&mut app.ui);
	event(
		&mut app,
		WindowEvent::Ime(Ime::Preedit("ni".into(), Some((2, 2)))),
	);
	assert_eq!(app.readers.session.export_title.text(), "q");
	event(&mut app, WindowEvent::Ime(Ime::Preedit("".into(), None)));
	event(&mut app, WindowEvent::Ime(Ime::Commit("你好".into())));
	assert_eq!(app.readers.session.export_title.text(), "你好");
	let actions = app.focus_buttons();
	let at = actions
		.iter()
		.position(|b| {
			b.action
				== Command::Chrome(ChromeCommand::FocusInput(
					TextField::ExportTitle,
				))
		})
		.unwrap();
	assert_eq!(
		app.input_key(&Key::Named(NamedKey::Tab), None),
		Outcome::Traverse
	);
	app.key_pressed(&Key::Named(NamedKey::Tab));
	app.sync_input();
	assert_eq!(
		app.interaction.widgets.focus,
		Some(actions[(at + 1) % actions.len()].action.widget_id())
	);
	assert_eq!(app.text_input.focused, None);
	app.interaction.pointer.set_modifiers(ModifiersState::SHIFT);
	app.key_pressed(&Key::Named(NamedKey::Tab));
	app.sync_input();
	assert_eq!(app.text_input.focused, Some(TextField::ExportTitle));
	assert_eq!(
		app.input_key(&Key::Named(NamedKey::Enter), None),
		Outcome::Submit
	);
	assert!(!app.export.is_running());
}

#[test]
fn pointer_drag_and_focus_loss_cancel_composition_without_losing_committed_text()
 {
	let mut app = app();
	app.readers
		.session
		.export_title
		.set_text(&mut app.ui, "original");
	app.readers.session.export_title.select_all(&mut app.ui);
	event(
		&mut app,
		WindowEvent::Ime(Ime::Preedit("候选".into(), None)),
	);
	event(&mut app, WindowEvent::Focused(false));
	assert_eq!(app.readers.session.export_title.text(), "original");
	assert!(!app.readers.session.export_title.is_composing());
	assert!(app.text_input.deadline.is_none());
	event(&mut app, WindowEvent::Focused(true));
	let (rect, viewport) = app.input_geometry(TextField::ExportTitle).unwrap();
	assert!(rect.intersect(viewport).is_some());
	app.interaction.pointer.move_to((rect.x + 9., rect.y + 16.));
	event(
		&mut app,
		WindowEvent::MouseInput {
			device_id: DeviceId::from_raw(0),
			state: ElementState::Pressed,
			button: MouseButton::Left,
		},
	);
	assert!(app.text_input.dragging);
	app.interaction
		.pointer
		.move_to((rect.x + rect.w + 30., rect.y + 16.));
	app.drag_input();
	event(
		&mut app,
		WindowEvent::MouseInput {
			device_id: DeviceId::from_raw(0),
			state: ElementState::Released,
			button: MouseButton::Left,
		},
	);
	assert!(app.readers.session.export_title.selected_text().is_some());
	assert!(!app.text_input.dragging);
	app.action(Command::Export(ExportCommand::ExportFormat(
		crate::settings::ExportFormat::Png,
	)));
	app.sync_input();
	assert!(app.text_input.focused.is_none());
	assert_eq!(app.readers.session.export_title.text(), "original");
	assert!(app.input_geometry(TextField::ExportTitle).is_none());
}

#[test]
fn title_and_undo_history_belong_to_document_sessions() {
	let mut app = app();
	let now = Instant::now();
	app.readers.open("a.md".into(), now);
	app.readers
		.session
		.export_title
		.insert(&mut app.ui, "A", EditKind::Typing);
	app.readers.open("b.md".into(), now);
	assert_eq!(app.readers.session.export_title.text(), "");
	app.readers
		.session
		.export_title
		.insert(&mut app.ui, "B", EditKind::Typing);
	assert!(app.readers.select(0, now));
	app.readers.session.release_heavy();
	assert_eq!(app.readers.session.export_title.text(), "A");
	app.readers.session.export_title.undo(&mut app.ui, false);
	assert_eq!(app.readers.session.export_title.text(), "");
	assert!(app.readers.select(1, now));
	assert_eq!(app.readers.session.export_title.text(), "B");
}

#[test]
fn clipboard_shortcuts_replace_selection_and_undo_without_a_desktop_clipboard()
{
	#[derive(Default)]
	struct Clipboard(String);
	impl InputClipboard for Clipboard {
		fn read(&mut self) -> anyhow::Result<String> {
			Ok(self.0.clone())
		}
		fn write(&mut self, text: String) -> anyhow::Result<()> {
			self.0 = text;
			Ok(())
		}
	}
	let mut ui = crate::test_support::shaper();
	let mut input = TextInput::default();
	let mut clipboard = Clipboard::default();
	let primary = if markview_platform::command_key() {
		ModifiersState::META
	} else {
		ModifiersState::CONTROL
	};
	input.set_text(&mut ui, "标题");
	input.select_all(&mut ui);
	key(
		&mut input,
		&mut ui,
		&mut clipboard,
		&Key::Character("x".into()),
		None,
		primary,
	);
	assert_eq!(clipboard.0, "标题");
	assert_eq!(input.text(), "");
	clipboard.0 = "two\r\nlines".into();
	key(
		&mut input,
		&mut ui,
		&mut clipboard,
		&Key::Character("v".into()),
		None,
		primary,
	);
	assert_eq!(input.text(), "two lines");
	key(
		&mut input,
		&mut ui,
		&mut clipboard,
		&Key::Character("z".into()),
		None,
		primary,
	);
	assert_eq!(input.text(), "");
	key(
		&mut input,
		&mut ui,
		&mut clipboard,
		&Key::Character("z".into()),
		None,
		primary,
	);
	assert_eq!(input.text(), "标题");
}

#[test]
fn text_input_frames() -> anyhow::Result<()> {
	use crate::render::{Renderer, Theme, View};
	use markview_layout::style::Stylesheet;
	let mut app = app();
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	let directory =
		std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("artifacts");
	std::fs::create_dir_all(&directory)?;
	for (name, dark, scale, text, compose) in [
		("empty", false, 1.0, "", false),
		("selection", false, 1.0, "Markdown 中文", false),
		("ime", true, 1.5, "Document ", true),
		(
			"scroll",
			false,
			1.5,
			"A long title that extends far beyond the right edge of this input field",
			false,
		),
	] {
		let sheet = Stylesheet::bundled(dark);
		app.ui.set_stylesheet(sheet.clone());
		renderer.set_stylesheet(sheet);
		app.readers.session.export_title.set_text(&mut app.ui, text);
		if name == "selection" {
			app.readers.session.export_title.select_all(&mut app.ui);
		}
		if compose {
			app.readers.session.export_title.preedit(
				&mut app.ui,
				"中文",
				Some((0, 6)),
			);
		}
		let overlay = app.overlay();
		let view = View {
			width: (1200.0 * scale) as u32,
			height: (800.0 * scale) as u32,
			scale,
			scroll: 0.0,
			left: 20.0,
			top: 50.0,
			bottom: 38.0,
			theme: if dark { Theme::Dark } else { Theme::Light },
			horizontal: &std::collections::HashMap::new(),
			selection: None,
			revision: 0,
			right: 0.0,
			hovered_link: None,
			held_overflow: None,
		};
		let target = renderer.offscreen(view.width, view.height);
		let submission = renderer.render(
			&app.readers.session.display.snapshot,
			&view,
			&overlay,
			&target.create_view(&Default::default()),
		)?;
		renderer.wait(Some(submission))?;
		renderer.save_png(
			&target,
			&directory.join(format!("text-input-{name}.png")),
		)?;
	}
	Ok(())
}

#[test]
fn ime_cursor_requests_settle_after_callbacks_and_coalesce_preedit_batches() {
	let mut app = app();
	app.readers
		.session
		.export_title
		.set_text(&mut app.ui, "Existing title ");
	assert!(app.take_ime_area().is_none());
	event(&mut app, WindowEvent::Ime(Ime::Enabled));
	let initial = app
		.take_ime_area()
		.expect("enabled IME receives its initial rectangle");
	// A Wayland `done` with no pending text is delivered as an empty preedit.
	for _ in 0..10 {
		event(
			&mut app,
			WindowEvent::Ime(Ime::Preedit(String::new(), None)),
		);
		app.draw_inputs();
		app.input_tick(Instant::now() + BLINK);
		assert!(
			app.take_ime_area().is_none(),
			"callbacks and blinking must not trigger more requests"
		);
	}
	event(
		&mut app,
		WindowEvent::Ime(Ime::Preedit("nihao".repeat(20), Some((100, 100)))),
	);
	let composing = app
		.take_ime_area()
		.expect("composition moves the candidate window");
	assert_ne!(composing, initial);
	event(
		&mut app,
		WindowEvent::Ime(Ime::Preedit(String::new(), None)),
	);
	app.sync_input();
	assert_eq!(
		app.text_input.last_ime_area,
		Some(composing),
		"transient clear must not send the old cursor position"
	);
	event(&mut app, WindowEvent::Ime(Ime::Commit("你好".into())));
	let committed = app
		.take_ime_area()
		.expect("publish final committed position once");
	assert_ne!(committed, composing);
	assert!(app.take_ime_area().is_none());
	event(&mut app, WindowEvent::Ime(Ime::Disabled));
	assert!(app.take_ime_area().is_none());
	event(&mut app, WindowEvent::Ime(Ime::Enabled));
	assert_eq!(
		app.take_ime_area(),
		Some(committed),
		"new IME session needs the same rectangle again"
	);
	event(&mut app, WindowEvent::Focused(false));
	assert!(app.take_ime_area().is_none());
}

#[test]
fn search_ime_defers_queries_enter_and_escape_until_composition_ends() {
	let mut app = app();
	app.readers.session.path = Some("search.md".into());
	app.open_search();
	app.readers.session.search.dirty = false;
	let sequence = app.readers.session.search.sequence;
	event(&mut app, WindowEvent::Ime(Ime::Enabled));
	event(
		&mut app,
		WindowEvent::Ime(Ime::Preedit("ni".into(), Some((2, 2)))),
	);
	app.input_key(&Key::Named(NamedKey::Enter), None);
	assert_eq!(app.readers.session.search.current, None);
	assert_eq!(app.readers.session.search.sequence, sequence);
	assert!(!app.readers.session.search.dirty);
	assert!(app.readers.session.search.input.is_composing());
	app.input_key(&Key::Named(NamedKey::Escape), None);
	assert!(!app.readers.session.search.input.is_composing());
	assert!(app.readers.session.search.open);
	event(
		&mut app,
		WindowEvent::Ime(Ime::Preedit("ni".into(), Some((2, 2)))),
	);
	event(&mut app, WindowEvent::Ime(Ime::Commit("你".into())));
	assert_eq!(app.readers.session.search.input.text(), "你");
	assert!(app.readers.session.search.dirty);
	assert!(app.readers.session.search.sequence > sequence);
	assert!(app.take_ime_area().is_some());
	for _ in 0..20 {
		event(&mut app, WindowEvent::Ime(Ime::Preedit("".into(), None)));
		assert!(app.take_ime_area().is_none());
	}
	app.input_key(&Key::Named(NamedKey::Escape), None);
	assert!(!app.readers.session.search.open);
	assert_eq!(app.readers.session.search.input.text(), "你");
}

#[test]
fn quick_open_routes_text_and_ime_to_its_own_search_while_reading() {
	let dir = crate::test_support::TestDir::new();
	std::fs::write(dir.path().join("阅读.md"), "# Note").unwrap();
	let mut app = app();
	app.folder_loaded(
		0,
		false,
		crate::app::folder::Tree::read(dir.path().into()),
	);
	app.folder.start.input.set_text(&mut app.ui, "start");
	app.readers.session.path = Some(dir.path().join("阅读.md"));
	let opened = app.readers.session.path.clone();
	app.open_quick_open();
	assert_eq!(app.text_input.focused, Some(TextField::QuickOpen));
	assert!(!app.interaction.panel_open());
	let (rect, viewport) = app.input_geometry(TextField::QuickOpen).unwrap();
	assert!(viewport.contains(rect.x, rect.y));
	assert!(app.input_geometry(TextField::Files).is_none());
	assert!(!app.draw_inputs().is_empty());
	app.input_key(&Key::Character("read".into()), Some("read"));
	assert_eq!(
		app.interaction.overlays.quick_open.search.input.text(),
		"read"
	);
	assert!(app.interaction.overlays.quick_open.search.pending);
	assert_eq!(app.folder.start.input.text(), "start");
	assert!(!app.readers.session.search.open);
	app.interaction
		.overlays
		.quick_open
		.search
		.input
		.select_all(&mut app.ui);
	event(&mut app, WindowEvent::Ime(Ime::Enabled));
	event(
		&mut app,
		WindowEvent::Ime(Ime::Preedit("yue".into(), Some((3, 3)))),
	);
	app.input_key(&Key::Named(NamedKey::ArrowDown), None);
	app.input_key(&Key::Named(NamedKey::Enter), None);
	assert!(
		app.interaction
			.overlays
			.quick_open
			.search
			.input
			.is_composing()
	);
	assert_eq!(app.readers.session.path, opened);
	app.input_key(&Key::Named(NamedKey::Escape), None);
	assert!(
		!app.interaction
			.overlays
			.quick_open
			.search
			.input
			.is_composing()
	);
	assert!(app.interaction.overlays.quick_open.open());
	event(&mut app, WindowEvent::Ime(Ime::Commit("阅读".into())));
	assert_eq!(
		app.interaction.overlays.quick_open.search.input.text(),
		"阅读"
	);
	assert!(app.interaction.overlays.quick_open.search.pending);
	app.input_key(&Key::Named(NamedKey::Escape), None);
	assert!(!app.interaction.overlays.quick_open.open());
	assert_eq!(app.text_input.focused, None);
	assert_eq!(app.readers.session.path, opened);
	assert_eq!(
		app.interaction.overlays.quick_open.search.input.text(),
		"阅读"
	);
	assert_eq!(app.folder.start.input.text(), "start");
}

#[test]
fn empty_page_url_input_accepts_text_and_submits_with_enter() {
	let mut app = app();
	app.show_panel(PanelPage::Closed);
	app.args.offline = true;
	let id = TextField::Url;
	let rect = app.input_geometry(id).unwrap().0;
	app.interaction
		.pointer
		.move_to((rect.x + 8.0, rect.y + 16.0));
	assert_eq!(app.input_at_cursor(), Some(id));
	app.action(Command::Chrome(ChromeCommand::FocusInput(id)));
	assert_eq!(app.text_input.focused, Some(id));
	assert_eq!(
		app.input_key(
			&Key::Character("h".into()),
			Some(" https://example.com/article ")
		),
		Outcome::Consumed
	);
	assert_eq!(
		app.input_key(&Key::Named(NamedKey::Enter), None),
		Outcome::Consumed
	);
	assert!(app.web_pages.contains_key("https://example.com/article"));
	assert!(app.readers.session.load_error.is_some());
	assert!(app.url_input.text().is_empty());
	assert!(app.input_geometry(id).is_none());
	assert!(app.text_input.focused.is_none());
}

#[test]
fn focused_start_inputs_stop_revealing_at_the_scroll_limit() {
	use crate::app::{chrome::empty, folder};
	let dir = crate::test_support::TestDir::new();
	std::fs::write(dir.path().join("README.md"), "# Reading").unwrap();
	let mut browser = folder::Browser::default();
	browser.tree = Some(folder::Tree::read(dir.path().into()).unwrap());
	browser.start.matches = browser
		.tree
		.as_ref()
		.unwrap()
		.entries
		.iter()
		.filter_map(|entry| entry.file.clone())
		.collect();
	for id in [TextField::Files, TextField::Url] {
		for height in [180.0, 240.0, 350.0] {
			browser.start.scroll.reset();
			let geometry = |browser: &folder::Browser| {
				empty::geometry(empty::View {
					rect: Rect {
						x: 0.0,
						y: 40.0,
						w: 360.0,
						h: height,
					},
					phone: true,
					browser: Some(browser),
				})
			};
			let input = |g: &empty::Geometry| {
				if id == TextField::Files {
					g.search
				} else {
					g.url
				}
			};
			let before = geometry(&browser);
			browser.start.scroll.set_max(before.max_scroll);
			browser.start.scroll.jump_to(
				start_input_scroll(&before, input(&before), id).unwrap(),
			);
			let after = geometry(&browser);
			assert_eq!(start_input_scroll(&after, input(&after), id), None);
			assert!(after.scroll <= after.max_scroll);
		}
	}
}

#[test]
fn workspace_search_ime_commit_filters_and_enter_opens_a_local_file() {
	let dir = crate::test_support::TestDir::new();
	let root = dir.path().to_owned();
	let path = root.join("阅读.md");
	std::fs::write(&path, "# 阅读").unwrap();
	let mut app = app();
	app.show_panel(PanelPage::Closed);
	app.folder_loaded(0, false, crate::app::folder::Tree::read(root));
	app.action(Command::Chrome(ChromeCommand::FocusInput(TextField::Files)));
	assert_eq!(app.text_input.focused, Some(TextField::Files));
	app.scroll_by(0.0);
	assert_eq!(app.text_input.focused, Some(TextField::Files));
	app.folder.start.pending = false;
	event(
		&mut app,
		WindowEvent::Ime(Ime::Preedit("yue".into(), Some((3, 3)))),
	);
	assert!(!app.folder.start.pending);
	assert!(app.folder.start.input.is_composing());
	event(&mut app, WindowEvent::Ime(Ime::Commit("阅读".into())));
	assert_eq!(app.folder.start.input.text(), "阅读");
	assert!(app.folder.start.pending);
	assert!(!app.folder.start.input.is_composing());
	app.folder.start.matches = app
		.folder
		.tree
		.as_ref()
		.unwrap()
		.entries
		.iter()
		.filter_map(|entry| entry.file.clone())
		.collect();
	app.folder.start.pending = false;
	assert_eq!(
		app.input_key(&Key::Named(NamedKey::Enter), None),
		Outcome::Consumed
	);
	assert_eq!(app.readers.session.path, Some(path));
	assert!(app.input_geometry(TextField::Files).is_none());
}

#[test]
fn empty_page_link_button_and_focus_follow_page_visibility() {
	let mut app = app();
	app.show_panel(PanelPage::Closed);
	app.args.offline = true;
	assert!(app.focus_buttons().iter().any(|b| b.action
		== Command::Chrome(ChromeCommand::FocusInput(TextField::Url))));
	app.action(Command::Document(DocumentCommand::OpenUrl));
	assert!(app.readers.session.path.is_none());
	app.show_panel(PanelPage::Tabs);
	assert!(app.input_geometry(TextField::Url).is_none());
	app.show_panel(PanelPage::Closed);
	app.url_input
		.set_text(&mut app.ui, "https://example.com/button");
	app.action(Command::Document(DocumentCommand::OpenUrl));
	assert!(app.web_pages.contains_key("https://example.com/button"));
	assert!(!app.buttons().iter().any(|b| b.action
		== Command::Chrome(ChromeCommand::FocusInput(TextField::Url))));
}

#[test]
fn search_navigation_preserves_the_input_method_session() {
	let mut app = app();
	app.readers.session.path = Some("search.md".into());
	app.open_search();
	event(&mut app, WindowEvent::Ime(Ime::Enabled));
	for action in [
		Command::Search(SearchCommand::SearchNext),
		Command::Search(SearchCommand::SearchPrevious),
	] {
		app.action(action);
		assert_eq!(app.text_input.focused, Some(TextField::Search));
		assert!(app.text_input.ime_enabled);
	}
	app.action(Command::Search(SearchCommand::SearchClose));
	assert!(!app.text_input.ime_enabled);
}

#[test]
fn native_text_replaces_selection_and_ignores_unfocused_input() {
	let mut app = app();
	app.readers
		.session
		.export_title
		.set_text(&mut app.ui, "before");
	app.readers.session.export_title.select_all(&mut app.ui);
	app.handle_user_event(
		&TestLoop,
		super::super::native_event(markview_platform::NativeEvent::InputText(
			"中文🙂\ntext".into(),
		)),
	);
	assert_eq!(app.readers.session.export_title.text(), "中文🙂 text");
	app.readers.session.export_title.undo(&mut app.ui, false);
	assert_eq!(app.readers.session.export_title.text(), "before");
	app.clear_input_focus();
	app.commit_native_input("ignored".into());
	assert_eq!(app.readers.session.export_title.text(), "before");
}

#[test]
fn input_long_press_preserves_selection_and_cancels_on_movement() {
	use markview_platform::event::{Touch, TouchPhase};
	let mut app = app();
	app.readers
		.session
		.export_title
		.set_text(&mut app.ui, "selected");
	app.readers.session.export_title.select_all(&mut app.ui);
	let (rect, _) = app.input_geometry(TextField::ExportTitle).unwrap();
	let point = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
	let touch = |phase| Touch {
		device_id: DeviceId::from_raw(0),
		id: 1,
		phase,
		location: winit::dpi::PhysicalPosition::new(
			point.0 as f64,
			point.1 as f64,
		),
		force: None,
	};
	app.input_touch(touch(TouchPhase::Started), point, true);
	let deadline = app.text_input.hold.unwrap().deadline;
	app.input_hold_tick(deadline);
	assert!(app.text_input.hold.is_none());
	assert_eq!(
		app.readers.session.export_title.selected_text(),
		Some("selected")
	);
	app.input_touch(touch(TouchPhase::Started), point, true);
	app.input_touch(touch(TouchPhase::Moved), (point.0 + 20.0, point.1), false);
	assert!(app.text_input.hold.is_none());
	app.input_touch(touch(TouchPhase::Started), point, true);
	app.input_touch(touch(TouchPhase::Cancelled), point, false);
	assert!(app.text_input.hold.is_none());
}

#[test]
fn native_surrounding_deletion_counts_unicode_preserves_selection_and_undo() {
	let mut app = app();
	let input = &mut app.readers.session.export_title;
	input.set_text(&mut app.ui, "a🙂中bc");
	input.move_cursor(&mut app.ui, Motion::Start, false);
	input.move_cursor(&mut app.ui, Motion::Right, false);
	input.move_cursor(&mut app.ui, Motion::Right, false);
	input.move_cursor(&mut app.ui, Motion::Right, true);
	app.handle_user_event(
		&TestLoop,
		super::super::native_event(
			markview_platform::NativeEvent::InputDelete {
				before: 2,
				after: 1,
				code_points: false,
			},
		),
	);
	assert_eq!(app.readers.session.export_title.text(), "a中c");
	assert_eq!(app.readers.session.export_title.selected_text(), Some("中"));
	app.readers.session.export_title.undo(&mut app.ui, false);
	assert_eq!(app.readers.session.export_title.text(), "a🙂中bc");
	app.readers.session.export_title.move_cursor(
		&mut app.ui,
		Motion::End,
		false,
	);
	app.delete_native_input(3, 0, true);
	assert_eq!(app.readers.session.export_title.text(), "a🙂");
	app.delete_native_input(2, 0, false);
	assert_eq!(app.readers.session.export_title.text(), "a");
	app.clear_input_focus();
	app.delete_native_input(1, 0, true);
	assert_eq!(app.readers.session.export_title.text(), "a");
}
