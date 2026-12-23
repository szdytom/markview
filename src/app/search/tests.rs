use super::*;
use crate::app::Event;
use crate::state::{ChromeCommand, ExportCommand, SearchCommand};
use crate::{
	cli::{LaunchOptions, Mode},
	layout::LayoutEngine,
};
use std::{
	sync::mpsc,
	time::{Duration, Instant},
};

#[derive(Clone)]
struct Proxy(mpsc::Sender<Event>);
impl SendEvent for Proxy {
	fn try_send(&self, event: Event) -> bool {
		self.0.send(event).is_ok()
	}
}
struct Harness {
	app: App<Proxy>,
	events: mpsc::Receiver<Event>,
	dir: crate::test_support::TestDir,
}
impl Harness {
	fn new(source: &str) -> Self {
		let dir = crate::test_support::TestDir::new();
		let path = dir.path().join("one.md");
		std::fs::write(&path, source).unwrap();
		// Match the canonical tab identity used by `App::open`.
		let path = std::fs::canonicalize(path).unwrap();
		let (tx, events) = mpsc::channel();
		let mut app = App::new(
			LaunchOptions {
				mode: Mode::Smoke,
				options: crate::test_support::options(),
				..Default::default()
			},
			Proxy(tx),
		);
		app.ui = crate::test_support::shaper();
		app.preferences.values = crate::settings::ReaderSettings::default();
		app.readers.open(path, Instant::now());
		let document = crate::loaded::LoadedDocument::markdown(Arc::new(
			markview_commonmark::parse(source),
		));
		let options = app.options();
		let mut engine = LayoutEngine::new();
		let mut snapshot = engine.layout(&document, &options);
		// The harness has no frame loop to accept later syntax colors.
		if engine.wait_highlights() {
			snapshot = engine.layout(&document, &options);
		}
		let session = &mut app.readers.session;
		session.document = Some(document.clone());
		session.search.document = Some(document);
		session.display.snapshot = snapshot;
		session.content_version = 1;
		session.accepted_revision = 1;
		session.parse_complete = true;
		session.snapshot_complete = true;
		session.requested_options = Some(options);
		Self { app, events, dir }
	}
	fn query(&mut self, query: &str) {
		self.app.open_search();
		self.app
			.readers
			.session
			.search
			.input
			.set_text(&mut self.app.ui, query);
		self.app.search_changed();
		self.settle();
	}
	fn settle(&mut self) {
		struct Loop;
		impl crate::app::window::Loop for Loop {
			fn exit(&self) {}
		}
		let deadline = Instant::now() + Duration::from_secs(10);
		while self.app.readers.session.search.preparing
			|| self.app.readers.session.search.pending_navigation
			|| self.app.readers.session.layout_pending
		{
			let event = self
				.events
				.recv_timeout(
					deadline.saturating_duration_since(Instant::now()),
				)
				.expect("search or layout did not settle");
			self.app.handle_user_event(&Loop, event);
		}
	}

	fn check_navigation(&mut self) {
		use markview_layout::style::Condition::SearchCurrent;
		for (command, index) in [
			(SearchCommand::SearchNext, 0),
			(SearchCommand::SearchNext, 1),
			(SearchCommand::SearchPrevious, 0),
		] {
			self.app.search_command(command);
			assert_eq!(self.app.readers.session.search.current, Some(index));
			assert!(
				matches!(self.app.draw_search_highlights().as_slice(),
					[Draw::Clipped { draws, .. }] if draws.iter().any(|draw| matches!(
						draw, Draw::Rect(_, Paint::Styled(SearchCurrent, _))
					))
				),
				"match {index} should be visible"
			);
		}
	}
}
#[test]
fn slash_opens_empty_search_without_using_selection_or_previous_results() {
	use winit::keyboard::Key;
	let mut h = Harness::new("needle");
	let slash = Key::Character("/".into());
	assert!(h.app.key_pressed(&slash));
	h.settle();
	assert!(h.app.readers.session.search.open);
	assert!(h.app.readers.session.search.input.text().is_empty());
	assert_eq!(
		h.app.interaction.widgets.focus,
		Some(
			Command::Chrome(ChromeCommand::FocusInput(TextField::Search))
				.widget_id()
		)
	);
	for already_open in [false, true] {
		h.query("needle");
		h.app.navigate_search(false);
		h.settle();
		assert_eq!(h.app.readers.session.search.current, Some(0));
		if !already_open {
			h.app.close_search();
		}
		let selection = h.app.readers.session.display.snapshot.select_all(1);
		h.app.interaction.selection = selection;
		h.app.readers.session.search.retained =
			Some(h.app.readers.session.search.matches[0].clone());
		assert!(h.app.key_pressed(&slash));
		let search = &h.app.readers.session.search;
		assert!(search.open);
		assert!(search.input.text().is_empty());
		assert!(search.query.is_empty());
		assert!(search.matches.is_empty());
		assert_eq!(search.current, None);
		assert_eq!(search.retained, None);
		assert_eq!(h.app.interaction.selection, selection);
		h.settle();
		assert!(h.app.readers.session.search.matches.is_empty());
		h.app.interaction.selection = None;
	}
}

#[test]
fn slash_respects_panels_modals_and_modifier_chords() {
	use crate::app::modal::{Message, Modal};
	use winit::keyboard::{Key, ModifiersState};
	let mut h = Harness::new("needle");
	let slash = Key::Character("/".into());
	for modifiers in [
		ModifiersState::CONTROL,
		ModifiersState::META,
		ModifiersState::ALT,
	] {
		h.app.interaction.pointer.set_modifiers(modifiers);
		assert!(!h.app.key_pressed(&slash));
		assert!(!h.app.readers.session.search.open);
	}
	h.app
		.interaction
		.pointer
		.set_modifiers(ModifiersState::empty());
	for panel in [
		PanelPage::Settings(crate::state::PanelTab::Generic),
		PanelPage::Export,
	] {
		h.app.show_panel(panel);
		assert!(h.app.key_pressed(&slash));
		assert!(!h.app.readers.session.search.open);
	}
	h.app.show_panel(PanelPage::Closed);
	h.app
		.interaction
		.overlays
		.modal
		.send(Message::Open(Modal::OpenLocal {
			path: "file.txt".into(),
			dir: ".".into(),
			document_dir: None,
		}));
	h.app.key_pressed(&slash);
	assert!(!h.app.readers.session.search.open);
	assert!(h.app.interaction.overlays.modal_open());
	h.app.interaction.overlays.modal.send(Message::Dismiss);
	h.app.readers.session.path = None;
	h.app.key_pressed(&slash);
	assert!(!h.app.readers.session.search.open);
}

#[test]
fn opening_search_uses_document_selection_and_submits_it() {
	let mut h = Harness::new("选中文字");
	for already_open in [false, true] {
		h.query("previous");
		if !already_open {
			h.app.close_search();
		}
		let mut selection = h
			.app
			.readers
			.session
			.display
			.snapshot
			.select_all(1)
			.unwrap();
		if already_open {
			std::mem::swap(&mut selection.anchor, &mut selection.focus);
		}
		h.app.interaction.selection = Some(selection);
		h.app.open_search();
		h.settle();
		let search = &h.app.readers.session.search;
		assert!(search.open);
		assert_eq!(search.input.text(), "选中文字");
		assert_eq!(search.input.selected_text(), Some("选中文字"));
		assert_eq!(search.query, "选中文字");
		assert_eq!(search.matches.len(), 1);
		assert_eq!(h.app.interaction.selection, Some(selection));
		assert_eq!(
			h.app.interaction.widgets.focus,
			Some(
				Command::Chrome(ChromeCommand::FocusInput(TextField::Search))
					.widget_id()
			)
		);
		h.app.interaction.selection = None;
	}
}

#[test]
fn opening_search_without_valid_selected_text_preserves_query() {
	let mut h = Harness::new("needle");
	h.query("needle");
	let stale = h
		.app
		.readers
		.session
		.display
		.snapshot
		.select_all(0)
		.unwrap();
	let mut empty = h
		.app
		.readers
		.session
		.display
		.snapshot
		.select_all(1)
		.unwrap();
	empty.focus = empty.anchor;
	for selection in [None, Some(empty), Some(stale)] {
		h.app.close_search();
		h.app.interaction.selection = selection;
		h.app.open_search();
		h.settle();
		assert_eq!(h.app.readers.session.search.input.text(), "needle");
		assert_eq!(h.app.readers.session.search.matches.len(), 1);
	}
}

#[test]
fn edits_submit_immediately_and_latest_query_wins_without_a_timer() {
	let mut h = Harness::new("needle and needles");
	h.app.open_search();
	for query in ["n", "ne", "nee", "needle", "needles"] {
		h.app
			.readers
			.session
			.search
			.input
			.set_text(&mut h.app.ui, query);
		h.app.search_changed();
		let search = &h.app.readers.session.search;
		assert_eq!(search.query, query);
		assert!(!search.dirty, "the request must already be submitted");
		assert!(search.preparing);
	}
	h.settle();
	assert_eq!(h.app.readers.session.search.matches.len(), 1);
	h.app
		.readers
		.session
		.search
		.input
		.set_text(&mut h.app.ui, "");
	h.app.search_changed();
	h.settle();
	assert!(h.app.readers.session.search.matches.is_empty());
	assert!(h.app.draw_search_highlights().is_empty());
}

#[test]
fn search_progress_waits_for_100ms_and_restarts_after_each_edit() {
	use crate::lang::Lang;
	struct Loop;
	impl crate::app::window::Loop for Loop {
		fn exit(&self) {}
	}
	let mut h = Harness::new("needle");
	h.query("needle");
	h.app.navigate_search(false);
	h.app.search_changed();
	let due = h.app.readers.session.search.progress_deadline().unwrap();
	h.app.reflow_at = None;
	assert_eq!(h.app.tick(&Loop, due - Duration::from_millis(1)), Some(due));
	assert_eq!(h.app.readers.session.search.status(Lang::ZhHans), "1 / 1");
	h.app.tick(&Loop, due);
	let search = &h.app.readers.session.search;
	assert_eq!(search.progress_deadline(), None);
	for (lang, expected) in [
		(Lang::En, "Searching…"),
		(Lang::ZhHans, "搜索中…"),
		(Lang::ZhHant, "搜尋中…"),
		(Lang::Ja, "検索中…"),
	] {
		assert_eq!(search.status(lang), expected);
	}
	h.app.search_changed();
	let due = h.app.readers.session.search.progress_deadline().unwrap();
	h.app.search_progress_tick(due - Duration::from_millis(1));
	assert_eq!(h.app.readers.session.search.status(Lang::ZhHans), "1 / 1");
	h.app.navigate_search(false);
	assert_eq!(h.app.readers.session.search.queued_navigation, Some(false));
	h.settle();
	assert_eq!(h.app.readers.session.search.status(Lang::ZhHans), "1 / 1");
	assert_eq!(h.app.readers.session.search.progress_deadline(), None);
}

#[test]
fn completed_or_closed_search_never_shows_delayed_progress() {
	use crate::lang::Lang;
	let mut h = Harness::new("needle");
	h.query("needle");
	h.app.search_changed();
	let due = h.app.readers.session.search.progress_deadline().unwrap();
	h.app.search_ready(Result {
		path: h.app.readers.session.path.clone().unwrap(),
		content: 1,
		sequence: h.app.readers.session.search.sequence - 1,
		matches: Arc::default(),
	});
	assert_eq!(h.app.readers.session.search.progress_deadline(), Some(due));
	h.settle();
	h.app.search_progress_tick(due);
	assert_eq!(h.app.readers.session.search.status(Lang::ZhHans), "1");
	assert_eq!(h.app.readers.session.search.progress_deadline(), None);
	h.app.search_changed();
	let due = h.app.readers.session.search.progress_deadline().unwrap();
	h.app.close_search();
	h.app.search_progress_tick(due);
	assert_eq!(h.app.readers.session.search.progress_deadline(), None);
	assert!(h.app.draw_search().is_empty());
	h.settle();
}

#[test]
fn live_query_preserves_scroll_selection_and_disclosures() {
	let source = format!(
		"{}\n\n<details>\n<summary>hidden</summary>\n\nneedle\n\n</details>\n",
		"needle and **needle**.\n\n".repeat(80)
	);
	let mut h = Harness::new(&source);
	h.app.readers.session.scrolling.offset = 800.0;
	let selection = h
		.app
		.readers
		.session
		.display
		.snapshot
		.select_all(1)
		.unwrap();
	h.app.interaction.selection = Some(selection);
	let copied = h
		.app
		.readers
		.session
		.display
		.snapshot
		.extract_text(selection, 1);
	h.query("needle");
	assert_eq!(h.app.readers.session.search.matches.len(), 161);
	assert_eq!(h.app.readers.session.search.current, None);
	assert_eq!(h.app.readers.session.scrolling.offset, 800.0);
	assert!(h.app.readers.session.details_open.is_empty());
	assert_eq!(h.app.interaction.selection, Some(selection));
	assert_eq!(
		h.app
			.readers
			.session
			.display
			.snapshot
			.extract_text(selection, 1),
		copied
	);
	assert!(!h.app.draw_search_highlights().is_empty());
	assert_eq!(h.app.bottom(), 44.0);
	assert!(h.app.reflow_at.is_some());
	let drawer = h.app.outline_drawer();
	assert_eq!(drawer.y + drawer.h, h.app.dimensions().1 - h.app.bottom());
	h.app.close_search();
	assert!(h.app.draw_search_highlights().is_empty());
	assert_eq!(h.app.bottom(), 28.0);
	assert!(h.app.reflow_at.is_some());
	assert_eq!(h.app.readers.session.scrolling.offset, 800.0);
	assert_eq!(h.app.readers.session.search.input.text(), "needle");
}
#[test]
fn navigation_starts_near_viewport_wraps_and_opens_only_ancestors() {
	let source = format!(
		"{}\n<details>\n<summary>outer</summary>\n\n<details>\n<summary>inner</summary>\n\nneedle\n\n</details>\n\n<details>\n<summary>unrelated</summary>\n\nother\n\n</details>\n</details>\n",
		"needle.\n\n".repeat(40)
	);
	let mut h = Harness::new(&source);
	h.app.readers.session.scrolling.offset = 600.0;
	h.query("needle");
	h.app.navigate_search(false);
	let first = h.app.readers.session.search.current.unwrap();
	assert!(first > 0);
	h.app.readers.session.search.current = Some(39);
	h.app.navigate_search(false);
	h.settle();
	assert_eq!(h.app.readers.session.search.current, Some(40));
	assert_eq!(h.app.readers.session.details_open.len(), 2);
	let hit = &h.app.readers.session.search.matches[40];
	assert!(
		h.app
			.readers
			.session
			.display
			.snapshot
			.search_selection(hit, 1)
			.is_some()
	);
	h.app.navigate_search(false);
	assert_eq!(h.app.readers.session.search.current, Some(0));
	h.app.navigate_search(true);
	assert_eq!(h.app.readers.session.search.current, Some(40));
	h.app.close_search();
	assert_eq!(h.app.readers.session.details_open.len(), 2);
}
#[test]
fn navigation_after_reparse_reveals_the_current_match_in_both_directions() {
	let mut h = Harness::new(&format!(
		"needle\n\n{}needle\n",
		"Paragraph.\n\n".repeat(80)
	));
	h.query("needle");
	// Like returning from another tab, the layout worker has no cached
	// parse of this file, but the tab still has its original search index.
	let original = h.app.readers.session.display.snapshot.revision;
	h.app.request(false);
	h.settle();
	assert_ne!(h.app.readers.session.display.snapshot.revision, original);
	h.check_navigation();
}

#[test]
fn navigation_after_edit_follows_reading_order() {
	let source =
		format!("Title\n\nneedle\n\n{}needle\n", "Paragraph.\n\n".repeat(80));
	let mut h = Harness::new(&source);
	h.app.request(false);
	h.settle();
	h.query("needle");
	let path = h.app.readers.session.path.clone().unwrap();
	std::fs::write(&path, source.replacen("needle", "edited needle", 1))
		.unwrap();
	h.app.reload_document(&path, true);
	h.settle();
	let hits = &h.app.readers.session.search.matches;
	assert!(hits[0].block > hits[1].block);
	h.check_navigation();
	h.app.search_command(SearchCommand::SearchCase);
	h.settle();
	assert_eq!(h.app.readers.session.search.current, Some(0));
}

#[test]
fn horizontal_navigation_reveals_code_and_table_targets() {
	let source = format!(
		"```\n{}needle\n```\n\n{} needle |\n{}---|\n",
		"x".repeat(600),
		"| X ".repeat(20),
		"|---".repeat(20)
	);
	let mut h = Harness::new(&source);
	h.app.preferences.values.width = 300.0;
	let options = h.app.options();
	h.app.readers.session.display.snapshot = LayoutEngine::new()
		.layout(h.app.readers.session.document.as_ref().unwrap(), &options);
	h.app.readers.session.requested_options = Some(options);
	h.query("needle");
	assert_eq!(h.app.readers.session.search.matches.len(), 2);
	for index in [0, 1] {
		h.app.readers.session.search.current =
			Some(if index == 0 { 1 } else { 0 });
		h.app.navigate_search(false);
		let session = &h.app.readers.session;
		let hit = &session.search.matches[index];
		let selection =
			session.display.snapshot.search_selection(hit, 1).unwrap();
		let rects = session.display.snapshot.selection_rects(
			selection,
			&session.display.horizontal,
			1,
		);
		assert!(!rects.is_empty());
		assert!(
			session
				.display
				.horizontal
				.iter()
				.any(|((b, _), offset)| session.display.snapshot.blocks[*b].id
					== selection.anchor.block
					&& *offset > 0.0)
		);
	}
}
#[test]
fn horizontal_navigation_reveals_rtl_anchor() {
	let source =
		format!("```\n{}مرحبا{}\n```", "س".repeat(100), "س".repeat(100));
	let mut h = Harness::new(&source);
	h.app.preferences.values.width = 300.0;
	let options = h.app.options();
	h.app.readers.session.display.snapshot = LayoutEngine::new()
		.layout(h.app.readers.session.document.as_ref().unwrap(), &options);
	h.app.readers.session.requested_options = Some(options);
	h.query("مرحبا");
	h.app.navigate_search(false);
	let session = &h.app.readers.session;
	let hit = &session.search.matches[0];
	let selection = session.display.snapshot.search_selection(hit, 1).unwrap();
	let resolved = session
		.display
		.snapshot
		.resolve_position(selection.anchor)
		.unwrap();
	let block = &session.display.snapshot.blocks[resolved.block];
	let node = &block.layout.text[resolved.node];
	let anchor = node
		.clusters
		.iter()
		.find(|c| c.range.contains(&resolved.offset))
		.unwrap();
	assert!(anchor.rtl);
	let (oi, overflow) = block
		.layout
		.overflow
		.iter()
		.enumerate()
		.find(|(_, o)| o.commands.contains(&anchor.command))
		.unwrap();
	let offset = session
		.display
		.horizontal
		.get(&(resolved.block, oi))
		.copied()
		.unwrap_or_default();
	assert!(offset > 0.0);
	assert!(anchor.rect.x - offset >= overflow.rect.x - 0.5);
	assert!(
		anchor.rect.x + anchor.rect.w - offset
			<= overflow.rect.x + overflow.rect.w + 0.5
	);
}
#[test]
fn parsed_full_document_searches_before_layout_and_rejects_stale_results() {
	let mut h = Harness::new("first\n\nneedle\n");
	h.app.readers.session.display.snapshot.blocks.truncate(1);
	h.app.readers.session.snapshot_complete = false;
	h.query("needle");
	assert_eq!(h.app.readers.session.search.matches.len(), 1);
	let result = || Result {
		path: h.app.readers.session.path.clone().unwrap(),
		content: 1,
		sequence: h.app.readers.session.search.sequence,
		matches: Arc::default(),
	};
	let mut stale_query = result();
	stale_query.sequence -= 1;
	let mut stale_file = result();
	stale_file.content += 1;
	let mut stale_tab = result();
	stale_tab.path = h.dir.path().join("other.md");
	for stale in [stale_query, stale_file, stale_tab] {
		h.app.search_ready(stale);
		assert_eq!(h.app.readers.session.search.matches.len(), 1);
	}
	h.app.readers.session.content_version += 1;
	assert!(h.app.draw_search_highlights().is_empty());
	let document = crate::loaded::LoadedDocument::markdown(Arc::new(
		markview_commonmark::parse("needle needle"),
	));
	h.app.readers.session.search.document = Some(document);
	h.app.search_changed();
	h.app.search_tick();
	h.settle();
	assert_eq!(h.app.readers.session.search.matches.len(), 2);
}
#[test]
fn search_options_mark_active_toggles_with_icon_color() {
	use markview_layout::style::{ColorField, Condition};

	let mut h = Harness::new("needle");
	h.app.open_search();
	let lang = h.app.preferences.values.lang();
	for (command, icon, label) in [
		(
			SearchCommand::SearchCase,
			icons::CASE_SENSITIVE,
			lang.search_case(),
		),
		(
			SearchCommand::SearchWord,
			icons::WHOLE_WORD,
			lang.search_word(),
		),
	] {
		let command = Command::Search(command);
		for (step, active) in [false, true, false].into_iter().enumerate() {
			if step > 0 {
				h.app.action(command);
			}
			let button = h
				.app
				.search_buttons()
				.into_iter()
				.find(|b| b.action == command)
				.unwrap();
			assert_eq!(button.label.as_ref(), label);
			assert_eq!((button.rect.w, button.rect.h), (CONTROL, CONTROL));
			assert_eq!(button.active, active);
			let draws = h.app.draw_search();
			let color = if active {
				ColorField::Color
			} else {
				ColorField::Muted
			};
			assert!(draws.iter().any(|draw| {
				matches!(
					draw,
					Draw::Icon { paths, paint: Paint::Styled(Condition::Button, ink), size: 20.0, x, .. }
						if *x == button.rect.x + 6.0
							&& *ink == color
							&& paths.len() == icon.len()
							&& paths.iter().zip(icon).all(|(p, expected)| {
								p.fill && p.commands == expected.commands
							})
				)
			}));
			assert!(!draws.iter().any(|draw| {
				matches!(draw, Draw::Rect(rect, _) if *rect == button.rect)
			}));
		}
	}
}

#[test]
fn search_state_belongs_to_each_tab_and_panels_preserve_query() {
	let mut h = Harness::new("needle");
	h.query("needle");
	h.app.navigate_search(false);
	h.app.action(Command::Search(SearchCommand::SearchWord));
	let one = h.app.readers.session.path.clone().unwrap();
	let two = h.dir.path().join("two.md");
	std::fs::write(&two, "second needle").unwrap();
	h.app.open(two);
	assert!(!h.app.readers.session.search.open);
	assert!(h.app.readers.session.search.input.text().is_empty());
	let first = h.app.readers.find(&one).unwrap();
	h.app.select_tab(first);
	assert!(h.app.readers.session.search.open);
	assert_eq!(h.app.readers.session.search.input.text(), "needle");
	assert!(h.app.readers.session.search.options.whole_word);
	assert_eq!(h.app.readers.session.search.current, Some(0));
	h.app.open_search();
	h.app.action(Command::Chrome(ChromeCommand::Settings));
	assert!(!h.app.readers.session.search.open);
	h.app.open_search();
	assert!(!h.app.interaction.panel_open());
	assert_eq!(
		h.app.interaction.widgets.focus,
		Some(
			Command::Chrome(ChromeCommand::FocusInput(TextField::Search))
				.widget_id()
		)
	);
	h.app.action(Command::Export(ExportCommand::Export));
	assert!(!h.app.readers.session.search.open);
	assert_eq!(h.app.readers.session.search.input.text(), "needle");
}
#[test]
fn document_switches_keep_each_tabs_search_state() {
	let mut h = Harness::new("needle");
	h.query("needle");
	let one = h.app.readers.session.path.clone().unwrap();
	h.app.select_tab(0);
	assert!(h.app.readers.session.search.open);
	let two = h.dir.path().join("two.md");
	std::fs::write(&two, "second needle").unwrap();
	h.app.open(two.clone());
	let two = std::fs::canonicalize(two).unwrap();
	assert!(!h.app.readers.session.search.open);
	h.query("second");
	h.app.open(one.clone());
	assert!(h.app.readers.session.search.open);
	assert_eq!(h.app.readers.session.search.input.text(), "needle");
	assert_eq!(h.app.focused_input(), Some(TextField::Search));
	assert!(!h.app.draw_search_highlights().is_empty());
	h.app.open_search();
	h.settle();
	assert_eq!(h.app.readers.session.search.matches.len(), 1);
	h.app.select_tab(h.app.readers.find(&two).unwrap());
	assert!(h.app.readers.session.search.open);
	assert_eq!(h.app.readers.session.search.input.text(), "second");
	h.app.open_search();
	h.app.close_tab(h.app.readers.active());
	assert_eq!(h.app.readers.session.path.as_ref(), Some(&one));
	assert!(h.app.readers.session.search.open);
	assert_eq!(h.app.readers.session.search.input.text(), "needle");
	h.app.open_search();
	let background = h.dir.path().join("background.md");
	assert!(h.app.readers.open_background(background.clone(), None));
	h.app.close_tab(h.app.readers.find(&background).unwrap());
	assert!(h.app.readers.session.search.open);
	h.app.close_tab(h.app.readers.active());
	assert!(!h.app.readers.session.search.open);
}

#[test]
fn worker_latest_request_wins_after_cancellation() {
	let (tx, rx) = mpsc::channel();
	let worker = Worker::new(move |result| {
		let _ = tx.send(result);
	});
	let document = crate::loaded::LoadedDocument::markdown(Arc::new(
		markview_commonmark::parse("needle ".repeat(20000)),
	));
	let old = worker.cancel();
	worker.submit(Request {
		path: "one".into(),
		content: 1,
		sequence: old,
		document: document.clone(),
		query: "needle".into(),
		options: SearchOptions::default(),
	});
	let index_generation = worker.control.generation.load(Ordering::Relaxed);
	let latest = worker.cancel();
	assert_eq!(
		worker.control.generation.load(Ordering::Relaxed),
		index_generation
	);
	worker.submit(Request {
		path: "one".into(),
		content: 1,
		sequence: latest,
		document,
		query: "absent".into(),
		options: SearchOptions::default(),
	});
	assert_eq!(
		worker.control.generation.load(Ordering::Relaxed),
		index_generation,
		"typing must preserve in-progress indexing"
	);
	loop {
		let result = rx.recv_timeout(Duration::from_secs(10)).unwrap();
		if result.sequence == latest {
			assert!(result.matches.is_empty());
			break;
		}
	}
	let reloaded = worker.cancel();
	worker.submit(Request {
		path: "one".into(),
		content: 2,
		sequence: reloaded,
		document: crate::loaded::LoadedDocument::markdown(Arc::new(
			markview_commonmark::parse("needle"),
		)),
		query: "needle".into(),
		options: SearchOptions::default(),
	});
	assert!(
		worker.control.generation.load(Ordering::Relaxed) > index_generation
	);
	let result = rx.recv_timeout(Duration::from_secs(10)).unwrap();
	assert_eq!(result.sequence, reloaded);
	assert_eq!(result.matches.len(), 1);
}

#[test]
fn find_keeps_the_thumb_visible_over_matching_text() -> anyhow::Result<()> {
	use crate::render::{Renderer, View};
	let (mut h, matched) = search_match_under_pinned_thumb(40, 1.0)?;
	let geometry = h.app.view_geometry();
	let slot = geometry.window_rect(matched);
	let bar = h.app.overflow_scrollbar(0, 0).unwrap();
	let thumb = bar
		.bars()
		.1
		.intersect(slot)
		.expect("the thumb covers the match");
	let x = (thumb.x + thumb.w / 2.0).floor() as u32;
	let y = (thumb.y + thumb.h / 2.0).floor() as u32;
	let highlights = h.app.draw_search_highlights();
	let overlay = h.app.draw_chrome();
	let session = &h.app.readers.session;
	let view = View {
		width: geometry.width as u32,
		height: geometry.height as u32,
		scale: 1.0,
		scroll: geometry.scroll,
		left: geometry.left,
		top: geometry.top,
		bottom: geometry.bottom,
		theme: h.app.preferences.values.theme,
		horizontal: &session.display.horizontal,
		selection: None,
		revision: 1,
		right: 0.0,
		hovered_link: None,
		held_overflow: None,
	};
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	renderer.set_stylesheet(h.app.preferences.values.stylesheet.clone());
	let capture = |renderer: &mut Renderer,
	               highlights: &[Draw],
	               overlay: &[Draw]|
	 -> anyhow::Result<_> {
		let target = renderer.offscreen(view.width, view.height);
		let submitted = renderer.render_document_scenes_with_highlights(
			&session.display.snapshot,
			&view,
			highlights,
			overlay,
			&[],
			&target.create_view(&Default::default()),
		)?;
		renderer.wait(Some(submitted))?;
		let path = h.dir.path().join("highlight.png");
		renderer.save_png(&target, &path)?;
		Ok(image::open(path)?.into_rgba8())
	};
	let color = [255, 0, 255, 255];
	let control = capture(&mut renderer, &[], &[])?;
	assert_eq!(control.get_pixel(x, y).0, color);
	let frame = capture(&mut renderer, &highlights, &overlay)?;
	assert_eq!(frame.get_pixel(x, y).0, color);
	Ok(())
}

#[test]
fn find_next_moves_the_match_clear_of_the_pinned_scrollbar()
-> anyhow::Result<()> {
	for (thickness, size) in [(40, 1.0), (400, 9.0)] {
		let (mut h, matched) =
			search_match_under_pinned_thumb(thickness, size)?;
		if size > 1.0 {
			let height = h.app.viewport();
			assert!((height * 0.25..height * 0.5).contains(&matched.h));
		}
		h.app.navigate_search(false);
		let visible = h.app.view_geometry().window_rect(matched);
		let bar = h.app.overflow_scrollbar(0, 0).unwrap().bars().0;
		assert!(
			bar.intersect(visible).is_none(),
			"match {visible:?}, bar {bar:?}"
		);
		let clip = h.app.view_geometry().clip();
		assert!(clip.contains(visible.x, visible.y));
		assert!(clip.contains(visible.x + visible.w, visible.y + visible.h));
	}
	Ok(())
}

fn search_match_under_pinned_thumb(
	thickness: u32,
	size: f32,
) -> anyhow::Result<(Harness, Rect)> {
	use markview_layout::style::Stylesheet;
	let row = format!("{}\n", "widecode_".repeat(100));
	let source = format!(
		"```text\n{}needle {}{}```\n",
		row.repeat(35),
		row,
		row.repeat(35)
	);
	let mut h = Harness::new(&source);
	h.app.preferences.values.stylesheet = Arc::new(Stylesheet::parse(
		&format!(
			"format_version=4\nversion=1\n[[rule]]\nwhen=['code_block']\nsize={size}\n[[rule]]\nwhen=['scrollbar']\noverflow_thickness={thickness}\nthumb='#FF00FF'\n[[rule]]\nwhen=['search']\nbackground='#00FF00'\n[[rule]]\nwhen=['search_current']\nbackground='#00FF00'",
		),
	)?);
	let options = h.app.options();
	let session = &mut h.app.readers.session;
	session.display.snapshot = LayoutEngine::new()
		.layout(session.document.as_ref().unwrap(), &options);
	h.query("needle");
	let session = &h.app.readers.session;
	let snapshot = &session.display.snapshot;
	let hit = &session.search.matches[0];
	let selection = snapshot.search_selection(hit, 1).unwrap();
	let matched =
		snapshot.selection_rects(selection, &session.display.horizontal, 1)[0];
	h.app.readers.session.scrolling.offset =
		matched.y + matched.h - h.app.viewport() + 2.0;
	let geometry = h.app.view_geometry();
	let slot = geometry.window_rect(matched);
	let track = h.app.overflow_scrollbar(0, 0).unwrap().bars().0;
	assert!(geometry.clip().contains(slot.x, slot.y));
	assert!(
		track.contains(slot.x, slot.y)
			&& track.contains(slot.x + slot.w, slot.y + slot.h)
	);
	Ok((h, matched))
}

#[test]
fn search_states_match_rendering_baselines() -> anyhow::Result<()> {
	use crate::{
		lang::Lang,
		render::{Renderer, Theme, View},
	};
	for (name, dark, lang, scale) in [
		("light", false, Lang::En, 1.0),
		("dark", true, Lang::ZhHans, 1.0),
		("traditional-2x", false, Lang::ZhHant, 2.0),
		("japanese", false, Lang::Ja, 1.25),
	] {
		let mut h = Harness::new(
			"# Find in this document\n\nSearch for **needle** in this paragraph. Another needle is here.\n\n```rust\nlet needle = 42;\n```\n\n| Name | Value |\n|---|---|\n| needle | 42 |\n\n<details>\n<summary>Collapsed content</summary>\n\nneedle\n\n</details>\n",
		);
		let mut stylesheet =
			(*markview_layout::style::Stylesheet::bundled(dark)).clone();
		stylesheet.set_cjk_type(markview_layout::style::CjkType::Sc);
		stylesheet.merge(&markview_layout::style::Stylesheet::parse("format_version=4\nversion=1\n[[rule]]\nwhen=['search']\nbackground='#E9BA4550'\n[[rule]]\nwhen=['search_current']\nbackground='#E49B2390'\n[[rule]]\nwhen=['selection']\nbackground='#315D8650'")?);
		let stylesheet = Arc::new(stylesheet);
		h.app.preferences.values.stylesheet = stylesheet.clone();
		h.app.preferences.values.lang = Some(lang);
		h.app.ui.stylesheet = stylesheet.clone();
		h.query("needle");
		h.app.navigate_search(false);
		assert!(
			h.app.readers.session.display.snapshot.blocks[2].draws().any(
				|(_, draw, _)| matches!(draw, Draw::Glyph(glyph) if matches!(glyph.paint, Paint::Color(_)))
			),
			"Search snapshots must include settled syntax highlighting"
		);
		let selection = h
			.app
			.readers
			.session
			.display
			.snapshot
			.search_selection(&h.app.readers.session.search.matches[1], 1);
		h.app.interaction.selection = selection;
		h.app.interaction.widgets.focus = None;
		let overlay = h.app.overlay();
		let session = &h.app.readers.session;
		let view = View {
			selection,
			revision: 1,
			width: (1200.0 * scale) as u32,
			height: (800.0 * scale) as u32,
			scale,
			scroll: session.scrolling.offset,
			left: h.app.view_geometry().left,
			top: h.app.content_top() + 10.0,
			bottom: HEIGHT + 10.0,
			theme: if dark { Theme::Dark } else { Theme::Light },
			horizontal: &session.display.horizontal,
			right: 0.0,
			hovered_link: None,
			held_overflow: None,
		};
		let mut renderer = pollster::block_on(Renderer::new(None))?;
		renderer.set_stylesheet(stylesheet);
		let texture = renderer.offscreen(view.width, view.height);
		let submission = renderer.render(
			&session.display.snapshot,
			&view,
			&overlay,
			&texture.create_view(&Default::default()),
		)?;
		renderer.wait(Some(submission))?;
		let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
			.join(format!("artifacts/search/{name}.png"));
		std::fs::create_dir_all(path.parent().unwrap())?;
		renderer.save_png(&texture, &path)?;
		if markview_platform::test_support::desktop_goldens() {
			anyhow::ensure!(
				renderer.adapter_name.starts_with("llvmpipe")
					&& renderer.adapter_name.ends_with("(Vulkan, Cpu)"),
				"Search baselines require Lavapipe"
			);
			crate::test_support::render_goldens::assert_glyphs(&overlay)?;
			let actual = image::open(&path)?.into_rgba8();
			let baseline = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
				.join(format!("tests/goldens/search/{name}.png"));
			if std::env::var("MARKVIEW_UPDATE_RENDER_GOLDENS").as_deref()
				== Ok("1")
			{
				std::fs::create_dir_all(baseline.parent().unwrap())?;
				actual.save(&baseline)?;
			} else {
				crate::test_support::render_goldens::compare(
					&baseline,
					&actual,
					path.parent().unwrap(),
					name,
				)?;
			}
		}
	}
	Ok(())
}

#[test]
fn poisoned_search_inbox_accepts_new_requests_and_shuts_down() {
	let (tx, rx) = mpsc::channel();
	let worker = Worker::new(move |result| {
		let _ = tx.send(result);
	});
	crate::test_support::poison(&worker.inbox.0);
	worker.submit(Request {
		path: PathBuf::from("note.md"),
		content: 1,
		sequence: worker.cancel(),
		document: crate::loaded::LoadedDocument::markdown(Arc::new(
			markview_commonmark::parse("A recovered search."),
		)),
		query: "recovered".into(),
		options: SearchOptions::default(),
	});
	assert_eq!(
		rx.recv_timeout(Duration::from_secs(10))
			.unwrap()
			.matches
			.len(),
		1
	);
	assert!(!worker.inbox.0.is_poisoned());
	crate::test_support::poison(&worker.inbox.0);
	drop(worker);
}

#[test]
fn a_panicked_search_thread_does_not_panic_on_drop() {
	let worker = Worker {
		inbox: Arc::new((Mutex::new(Inbox::default()), Condvar::new())),
		control: Arc::new(crate::mailbox::Control::default()),
		handle: Some(std::thread::spawn(|| panic!("injected worker failure"))),
	};
	crate::test_support::poison(&worker.inbox.0);
	drop(worker);
}

#[test]
fn search_navigation_cancels_restoration_before_later_layouts_arrive() {
	let source = format!(
		"needle\n\n{}needle\n\n{}",
		"Paragraph.\n\n".repeat(80),
		"Following.\n\n".repeat(200)
	);
	let mut h = Harness::new(&source);
	h.query("needle");
	let full = h.app.readers.session.display.snapshot.clone();
	let document = h.app.readers.session.document.clone().unwrap();
	for hit in [0, 1] {
		let session = &mut h.app.readers.session;
		session.display.snapshot = full.clone();
		session.scrolling.offset = full.blocks.last().unwrap().y;
		session.saved_reading =
			Some(crate::app::session::Reading::capture(session));
		session.display.snapshot.blocks.truncate(40);
		session.display.snapshot.height = session.display.snapshot.blocks[39].y
			+ session.display.snapshot.blocks[39].height();
		session.snapshot_complete = false;
		session.layout_pending = true;
		session.scrolling.offset = 0.0;
		// Auto-refresh at the bottom defers following the end until completion.
		session.scrolling.target = Some(f32::INFINITY);
		session.search.current = Some(hit);
		session.search.pending_navigation = true;
		h.app.apply_search_navigation();
		assert!(h.app.readers.session.saved_reading.is_none());
		assert_eq!(h.app.readers.session.search.pending_navigation, hit == 1);
		let navigated = h.app.readers.session.scrolling.offset;
		let viewport = h.app.viewport();
		h.app.readers.session.accept(
			crate::worker::ReaderSnapshot {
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
		assert!(
			(h.app.readers.session.scrolling.offset - navigated).abs() < 0.01
		);
	}
}

#[test]
fn ctrl_tab_cycles_a_fixed_recent_snapshot_and_commits_only_the_end() {
	use winit::keyboard::{Key, ModifiersState, NamedKey};
	let mut h = Harness::new("needle");
	let one = h.app.readers.session.path.clone().unwrap();
	let mut paths = vec![one.clone()];
	for name in ["two.md", "three.md"] {
		let path = h.dir.path().join(name);
		std::fs::write(&path, "needle").unwrap();
		h.app.open(path);
		paths.push(h.app.readers.session.path.clone().unwrap());
	}
	let [one, two, three] = paths.as_slice() else {
		unreachable!()
	};
	h.app
		.interaction
		.pointer
		.set_modifiers(ModifiersState::CONTROL);
	let tab = Key::Named(NamedKey::Tab);
	assert!(h.app.tab_cycle_chord(&tab));
	assert!(h.app.tab_cycle_keeps_cycle(&Key::Named(NamedKey::Shift)));
	assert!(!h.app.tab_cycle_keeps_cycle(&Key::Character("x".into())));
	h.app
		.interaction
		.pointer
		.set_modifiers(ModifiersState::CONTROL | ModifiersState::SHIFT);
	assert!(h.app.tab_cycle_chord(&tab));
	for modifiers in [
		ModifiersState::CONTROL | ModifiersState::ALT,
		ModifiersState::META,
		ModifiersState::SHIFT,
	] {
		h.app.interaction.pointer.set_modifiers(modifiers);
		assert!(!h.app.tab_cycle_chord(&tab));
	}
	h.app
		.interaction
		.pointer
		.set_modifiers(ModifiersState::CONTROL);
	h.app.cycle_tab(false);
	assert_eq!(h.app.readers.session.path.as_ref(), Some(two));
	h.app.cycle_tab(false);
	assert_eq!(h.app.readers.session.path.as_ref(), Some(one));
	h.app.cycle_tab(false);
	assert_eq!(h.app.readers.session.path.as_ref(), Some(three));
	h.app.readers.commit_cycle();
	h.app.close_tab(h.app.readers.active());
	assert_eq!(h.app.readers.session.path.as_ref(), Some(two));
}

#[test]
fn clicking_tabs_preserves_the_focused_search_box() {
	use crate::state::TextField;
	use markview_platform::event::{
		DeviceId, ElementState, MouseButton, WindowEvent,
	};
	use winit::{dpi::PhysicalPosition, window::WindowId};
	struct Loop;
	impl crate::app::window::Loop for Loop {
		fn exit(&self) {}
	}
	let mut h = Harness::new("needle");
	h.query("needle");
	let one = h.app.readers.entries()[0].path.clone();
	let two = h.dir.path().join("two.md");
	std::fs::write(&two, "second needle").unwrap();
	let two = std::fs::canonicalize(two).unwrap();
	h.app.open(two.clone());
	h.app.select_tab(0);
	assert_eq!(h.app.focused_input(), Some(TextField::Search));
	// The clicks read the resting tab rects, not a slide still in flight.
	h.app.tab_strip.stop_animation();
	let click = |h: &mut Harness, index: usize| {
		let scale = h.app.dimensions().2;
		let rect = h.app.tab_layout().rects[index];
		let at = PhysicalPosition::new(
			((rect.x + rect.w / 2.0) * scale) as f64,
			((rect.y + rect.h / 2.0) * scale) as f64,
		);
		for event in [
			WindowEvent::CursorMoved {
				device_id: DeviceId::from_raw(0),
				position: at,
			},
			WindowEvent::MouseInput {
				device_id: DeviceId::from_raw(0),
				state: ElementState::Pressed,
				button: MouseButton::Left,
			},
		] {
			h.app
				.handle_window_event(&Loop, WindowId::from_raw(0), event);
		}
		h.app.handle_window_event(
			&Loop,
			WindowId::from_raw(0),
			WindowEvent::MouseInput {
				device_id: DeviceId::from_raw(0),
				state: ElementState::Released,
				button: MouseButton::Left,
			},
		);
	};
	let two_index = h.app.readers.find(&two).unwrap();
	click(&mut h, two_index);
	assert_eq!(h.app.readers.session.path.as_ref(), Some(&two));
	assert_eq!(h.app.focused_input(), None);
	click(&mut h, 0);
	assert_eq!(h.app.readers.session.path.as_ref(), Some(&one));
	assert_eq!(h.app.focused_input(), Some(TextField::Search));
}

#[test]
fn keyboard_switches_do_not_restore_stale_search_focus() {
	use crate::state::TextField;
	let mut h = Harness::new("needle");
	h.query("needle");
	let one = h.app.readers.entries()[0].path.clone();
	let two = h.dir.path().join("two.md");
	std::fs::write(&two, "second needle").unwrap();
	let two = std::fs::canonicalize(two).unwrap();
	h.app.open(two.clone());
	let two = h.app.readers.find(&two).unwrap();
	h.app.select_tab(0);
	assert_eq!(h.app.focused_input(), Some(TextField::Search));
	// The reader leaves the query for the document, then switches with keys.
	h.app.clear_input_focus();
	h.app.capture_search_focus();
	h.app.select_tab(two);
	h.app.select_tab(0);
	assert_eq!(h.app.readers.session.path.as_ref(), Some(&one));
	assert!(h.app.readers.session.search.open);
	assert_eq!(h.app.focused_input(), None);
}

#[test]
fn new_page_keeps_the_search_focus_captured_before_dispatch() {
	use crate::state::TextField;
	let mut h = Harness::new("needle");
	h.query("needle");
	let one = h.app.readers.session.path.clone().unwrap();
	assert_eq!(h.app.focused_input(), Some(TextField::Search));
	// The event path captures the input, then the command path clears it.
	h.app.capture_search_focus();
	h.app.clear_input_focus();
	h.app.new_page();
	h.app.open(one.clone());
	assert_eq!(h.app.readers.session.path.as_ref(), Some(&one));
	assert!(h.app.readers.session.search.open);
	assert_eq!(h.app.focused_input(), Some(TextField::Search));
}
#[test]
fn end_follow_is_cancelled_by_search_navigation() {
	use markview_layout::image::ImageInfo;
	use winit::keyboard::{Key, NamedKey};
	let source = format!("needle\n\n{}", "Paragraph.\n\n".repeat(120));
	let mut h = Harness::new(&source);
	h.app
		.readers
		.session
		.display
		.snapshot
		.images
		.entries
		.insert(
			"picture.png".into(),
			ImageInfo {
				loading: true,
				version: 1,
				..Default::default()
			},
		);
	assert!(h.app.key_pressed(&Key::Named(NamedKey::End)));
	assert_eq!(h.app.readers.session.display.follow_end_revision, Some(1));
	h.query("needle");
	h.app.navigate_search(false);
	assert!(h.app.readers.session.display.follow_end_revision.is_none());
	let mut layout = h.app.readers.session.display.snapshot.clone();
	layout.height += 900.;
	if let Some(last) = layout.blocks.last_mut() {
		last.y += 900.;
	}
	layout.images.entries.insert(
		"picture.png".into(),
		ImageInfo {
			version: 2,
			size: Some((512, 512)),
			..Default::default()
		},
	);
	let viewport = h.app.viewport();
	let max = layout.scroll_limit(viewport);
	let document = h.app.readers.session.document.clone().unwrap();
	h.app.readers.session.accept(
		crate::worker::ReaderSnapshot {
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
	h.app
		.readers
		.session
		.advance_scroll(Instant::now() + Duration::from_secs(10), viewport);
	assert!(h.app.readers.session.scrolling.offset < max - 1.);
}
