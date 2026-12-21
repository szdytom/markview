use super::*;
use crate::app::modal::{Message, Modal};
use markview_interaction::{
	SCROLL_MAX, SCROLL_MIN, ScrollAnimation, ease_out_cubic,
};
use markview_layout::{
	layout::LayoutSnapshot,
	text::{Affinity, SemanticPosition},
};
use markview_platform::event::TouchPhase;
use winit::keyboard::ModifiersState;
fn position(snapshot: &LayoutSnapshot, offset: usize) -> SemanticPosition {
	snapshot
		.semantic_at(0, 0, offset, Affinity::Before)
		.unwrap_or(SemanticPosition {
			projection: None,
			revision: snapshot.revision,
			block: markview_document::BlockId::new(1).unwrap(),
			field: markview_document::FieldId::from_index(0),
			offset,
			affinity: Affinity::Before,
		})
}
fn position_in(
	snapshot: &LayoutSnapshot,
	block: usize,
	offset: usize,
) -> SemanticPosition {
	snapshot
		.semantic_at(block, 0, offset, Affinity::Before)
		.unwrap()
}
fn snapshot_of(source: &str) -> LayoutSnapshot {
	let document = crate::loaded::LoadedDocument::markdown(Arc::new(
		markview_commonmark::parse(source),
	));
	crate::layout::LayoutEngine::new()
		.layout(&document, &crate::test_support::options())
}
fn link(url: &str) -> markview_layout::scene::LinkTarget {
	markview_layout::scene::LinkTarget::Url(url.into())
}

#[test]
fn click_opens_only_on_release_and_drag_never_opens_link() {
	let snapshot = LayoutSnapshot::default();
	let mut interaction = InteractionState::default();
	interaction.begin_selection(
		position(&snapshot, 0),
		Some(link("https://example.com")),
	);
	assert!(interaction.pointer.drag().is_some());
	assert_eq!(
		interaction.finish_selection(Some(&link("https://example.com"))),
		Some(link("https://example.com"))
	);
	interaction.begin_selection(
		position(&snapshot, 0),
		Some(link("https://example.com")),
	);
	interaction.pointer.move_to((8.0, 0.0));
	interaction.move_selection(Some(position(&snapshot, 4)), &snapshot);
	interaction.pointer.move_to((0.0, 0.0));
	interaction.move_selection(Some(position(&snapshot, 0)), &snapshot);
	assert!(
		interaction
			.finish_selection(Some(&link("https://example.com")))
			.is_none()
	);
	interaction.begin_selection(
		position(&snapshot, 0),
		Some(link("https://example.com")),
	);
	assert!(interaction.finish_selection(None).is_none());
}
#[test]
fn word_and_block_drag_extend_from_the_multi_click_base() {
	let snapshot = snapshot_of("测试 中文 一下");
	let base = snapshot.select_word_at(position(&snapshot, 7)).unwrap();
	assert_eq!(snapshot.extract_text(base, 1), "中文");
	let mut interaction = InteractionState {
		pointer: crate::app::pointer::State::at((0.0, 0.0)),
		..Default::default()
	};
	assert!(interaction.begin_grain_selection(Some(base), Grain::Word));
	// Below the drag threshold the double-clicked word stays selected.
	interaction.pointer.move_to((2.0, 0.0));
	interaction.move_selection(Some(position(&snapshot, 17)), &snapshot);
	assert_eq!(interaction.selection.unwrap(), base);
	// Right of the base word, the far edge follows the word under the pointer.
	interaction.pointer.move_to((60.0, 0.0));
	interaction.move_selection(Some(position(&snapshot, 17)), &snapshot);
	assert_eq!(
		snapshot.extract_text(interaction.selection.unwrap(), 1),
		"中文 一下"
	);
	// Left of the base word, the anchor moves and the base end stays fixed.
	interaction.move_selection(Some(position(&snapshot, 0)), &snapshot);
	assert_eq!(
		snapshot.extract_text(interaction.selection.unwrap(), 1),
		"测试 中文"
	);
	// Triple-click drags whole blocks.
	let blocks = snapshot_of("First paragraph.\n\nSecond paragraph.");
	let base = blocks.select_block_at(position(&blocks, 2)).unwrap();
	let mut interaction = InteractionState {
		pointer: crate::app::pointer::State::at((0.0, 0.0)),
		..Default::default()
	};
	assert!(interaction.begin_grain_selection(Some(base), Grain::Block));
	interaction.pointer.move_to((60.0, 0.0));
	interaction.move_selection(Some(position_in(&blocks, 1, 2)), &blocks);
	assert_eq!(
		blocks.extract_text(interaction.selection.unwrap(), 1),
		"First paragraph.\n\nSecond paragraph."
	);
}
#[test]
fn triple_click_drag_extends_by_cells_inside_one_table() {
	let snapshot =
		snapshot_of("| A | B | C |\n|---|---|---|\n| First | Middle | Last |");
	let cell =
		|node| snapshot.semantic_at(0, node, 2, Affinity::Before).unwrap();
	let base = snapshot.select_block_at(cell(4)).unwrap();
	assert_eq!(snapshot.extract_text(base, 1), "Middle");
	let mut interaction = InteractionState::default();
	assert!(interaction.begin_grain_selection(Some(base), Grain::Block));
	interaction.pointer.move_to((60.0, 0.0));
	interaction.move_selection(Some(cell(5)), &snapshot);
	assert_eq!(
		snapshot.extract_text(interaction.selection.unwrap(), 1),
		"Middle\tLast"
	);
	interaction.move_selection(Some(cell(3)), &snapshot);
	assert_eq!(
		snapshot.extract_text(interaction.selection.unwrap(), 1),
		"First\tMiddle"
	);
	interaction.move_selection(Some(cell(4)), &snapshot);
	assert_eq!(interaction.selection.unwrap(), base);
}

#[test]
fn move_selection_reports_whether_the_selection_moved() {
	let snapshot = LayoutSnapshot::default();
	let mut interaction = InteractionState {
		pointer: crate::app::pointer::State::at((0.0, 0.0)),
		..Default::default()
	};
	// A hover with no press in flight has nothing to extend.
	assert!(
		!interaction.move_selection(Some(position(&snapshot, 4)), &snapshot)
	);
	interaction.begin_selection(position(&snapshot, 0), None);
	// Below the drag threshold the press is still a click, and the selection
	// stays where it was.
	interaction.pointer.move_to((2.0, 0.0));
	assert!(
		!interaction.move_selection(Some(position(&snapshot, 4)), &snapshot)
	);
	// Past the threshold the focus follows the reading position...
	interaction.pointer.move_to((8.0, 0.0));
	assert!(
		interaction.move_selection(Some(position(&snapshot, 4)), &snapshot)
	);
	assert_eq!(interaction.selection.unwrap().focus, position(&snapshot, 4));
	// ...and landing on a position already selected is not a change either.
	assert!(
		!interaction.move_selection(Some(position(&snapshot, 4)), &snapshot)
	);
}
#[test]
fn shift_extends_original_anchor_and_reload_clears_gesture() {
	let snapshot = LayoutSnapshot::default();
	let mut interaction = InteractionState::default();
	interaction.begin_selection(position(&snapshot, 2), None);
	interaction.finish_selection(None);
	interaction.pointer.set_modifiers(ModifiersState::SHIFT);
	interaction.begin_selection(
		position(&snapshot, 10),
		Some(link("https://example.com")),
	);
	assert_eq!(interaction.selection.unwrap().anchor.offset, 2);
	assert_eq!(interaction.selection.unwrap().focus.offset, 10);
	assert!(
		interaction
			.finish_selection(Some(&link("https://example.com")))
			.is_none()
	);
	interaction.clear_selection();
	assert!(interaction.selection.is_none());
}
#[test]
fn repeated_presses_within_the_interval_cycle_word_and_block_click() {
	let mut interaction = InteractionState {
		pointer: crate::app::pointer::State::at((40.0, 40.0)),
		..Default::default()
	};
	let start = Instant::now();
	assert_eq!(interaction.click_count(start), 1);
	assert_eq!(
		interaction.click_count(start + Duration::from_millis(120)),
		2
	);
	assert_eq!(
		interaction.click_count(start + Duration::from_millis(240)),
		3
	);
	assert_eq!(
		interaction.click_count(start + Duration::from_millis(360)),
		1
	);
	// A pause, a pointer move or a toolbar press starts a new single click.
	assert_eq!(interaction.click_count(start + Duration::from_secs(2)), 1);
	interaction.pointer.move_to((60.0, 40.0));
	assert_eq!(
		interaction.click_count(
			start + Duration::from_secs(2) + Duration::from_millis(100)
		),
		1
	);
	interaction.reset_clicks();
	assert_eq!(
		interaction.click_count(
			start + Duration::from_secs(2) + Duration::from_millis(200)
		),
		1
	);
}
#[test]
fn identical_content_with_a_new_version_keeps_the_selection() {
	let document = crate::loaded::LoadedDocument::markdown(Arc::new(
		markview_commonmark::parse("Hello"),
	));
	let mut engine = crate::layout::LayoutEngine::new();
	let mut session = ReaderSession::default();
	let layout = engine.layout(&document, &crate::test_support::options());
	assert!(session.accept(
		crate::worker::ReaderSnapshot {
			blocked_images: Default::default(),
			document: document.clone(),
			layout: layout.clone(),
			content_version: 1,
			complete: true,
			parse_complete: true,
			remote_deferred: 0,
		},
		300.0,
		None,
	));
	// A file event re-reads the same bytes: a new revision, same content.
	assert!(!session.accept(
		crate::worker::ReaderSnapshot {
			blocked_images: Default::default(),
			document,
			layout,
			content_version: 2,
			complete: true,
			parse_complete: true,
			remote_deferred: 0,
		},
		300.0,
		None,
	));
	assert_eq!(session.accepted_revision, 2);
}

#[test]
fn pending_pages_accumulate_reverse_and_resolve_without_blank_frames() {
	let mut session = ReaderSession {
		layout_pending: true,
		..Default::default()
	};
	session.display.snapshot.height = 700.;
	for _ in 0..3 {
		session.scroll_by(540., 600.);
	}
	assert_eq!(session.scrolling.offset, 0.);
	assert_eq!(session.scrolling.target, Some(1620.));
	session.display.snapshot.height = 1500.;
	session.resolve_scroll(600.);
	assert_eq!(session.scrolling.offset, 0.);
	session.display.snapshot.height = 2300.;
	session.resolve_scroll(600.);
	assert_eq!(session.scrolling.offset, 1620.);
	assert_eq!(session.scrolling.target, None);
	session.scroll_by(f32::INFINITY, 600.);
	assert_eq!(session.scrolling.offset, 1620.);
	session.scroll_by(-540., 600.);
	assert_eq!(session.scrolling.offset, 1080.);
	session.scroll_by(5400., 600.);
	session.scroll_by(f32::NEG_INFINITY, 600.);
	assert_eq!(session.scrolling.offset, 0.);
	assert_eq!(session.scrolling.target, None);
	session.scroll_by(f32::INFINITY, 600.);
	session.scroll_by(0., 600.);
	assert_eq!(session.scrolling.target, Some(f32::INFINITY));
	session.layout_pending = false;
	session.resolve_scroll(600.);
	assert_eq!(session.scrolling.offset, 1700.);
}

#[test]
fn scrolling_to_the_end_keeps_only_the_last_text_line_visible() {
	let snapshot = snapshot_of("First line.  \nSecond line.  \nLast line.");
	let block = snapshot.blocks.last().unwrap();
	let last_line = block
		.clusters()
		.map(|(_, _, rect)| block.y + rect.y)
		.max_by(f32::total_cmp)
		.unwrap();
	let mut session = ReaderSession::default();
	session.display.snapshot = snapshot;
	for viewport in [300.0, 900.0] {
		session.scroll_by(f32::INFINITY, viewport);
		assert_eq!(session.scrolling.offset, last_line);
		session.scroll_by(400.0, viewport);
		assert_eq!(session.scrolling.offset, last_line);
	}
}

#[test]
fn scrolling_without_line_geometry_stops_at_the_content_bottom() {
	let page = 600.;
	let mut session = ReaderSession::default();
	session.display.snapshot.height = 2000.;
	session.scroll_by(f32::INFINITY, page);
	assert_eq!(session.scrolling.offset, 1400.);
	// Scrolling further only repeats the limit.
	session.scroll_by(400., page);
	assert_eq!(session.scrolling.offset, 1400.);
	session.display.snapshot.height = 500.;
	session.scroll_by(f32::INFINITY, page);
	assert_eq!(session.scrolling.offset, 0.);
	session.display.snapshot.height = 150.;
	session.scroll_by(f32::INFINITY, page);
	assert_eq!(session.scrolling.offset, 0.);
	assert_eq!(session.scrolling.target, None);
}

#[test]
fn heading_anchors_queue_until_their_heading_is_laid_out() {
	let mut engine = crate::layout::LayoutEngine::new();
	let options = crate::test_support::options();
	let document = crate::loaded::LoadedDocument::markdown(Arc::new(
		markview_commonmark::parse(
			"# Intro\n\nParagraph.\n\n# Details\n\nMore.\n",
		),
	));
	let layout = engine.layout(&document, &options);
	let details = layout.anchor_y("details").unwrap();
	let mut session = ReaderSession::default();
	session.accept(
		crate::worker::ReaderSnapshot {
			blocked_images: Default::default(),
			document: document.clone(),
			layout: layout.clone(),
			content_version: 1,
			complete: true,
			parse_complete: true,
			remote_deferred: 0,
		},
		300.,
		None,
	);
	session.pending_anchor = Some(PendingAnchor {
		target: "details".into(),
		revision: None,
	});
	assert_eq!(session.resolve_anchor(300.), Some(Ok(())));
	assert!(session.pending_anchor.is_none());
	let max = layout.scroll_limit(300.);
	assert_eq!(session.scrolling.offset, details.clamp(0., max));
	// A heading the finished document lacks is reported once.
	session.pending_anchor = Some(PendingAnchor {
		target: "missing".into(),
		revision: None,
	});
	assert_eq!(session.resolve_anchor(300.), Some(Err("missing".into())));
	assert!(session.pending_anchor.is_none());
	// An unfinished prefix keeps the anchor queued.
	let mut prefix = layout.clone();
	prefix.blocks.truncate(1);
	prefix.height = layout.blocks[1].y;
	session.accept(
		crate::worker::ReaderSnapshot {
			blocked_images: Default::default(),
			document,
			layout: prefix,
			content_version: 2,
			complete: false,
			parse_complete: false,
			remote_deferred: 0,
		},
		300.,
		None,
	);
	session.pending_anchor = Some(PendingAnchor {
		target: "details".into(),
		revision: None,
	});
	assert_eq!(session.resolve_anchor(300.), None);
	assert_eq!(
		session
			.pending_anchor
			.as_ref()
			.map(|pending| &pending.target)
			.and_then(markview_document::AnchorId::fragment),
		Some("details")
	);
	// A deliberate scroll abandons the queued anchor.
	session.scroll_by(40., 300.);
	assert!(session.pending_anchor.is_none());
}

#[test]
fn a_jump_into_a_collapsed_body_expands_its_containers_first() {
	let document = crate::loaded::LoadedDocument::markdown(Arc::new(
		markview_commonmark::parse(
			"# Intro\n\n<details>\n<summary>More</summary>\n\n## Hidden\n\n</details>\n",
		),
	));
	let id = document.blocks()[1].id();
	let collapsed = crate::layout::LayoutEngine::new()
		.layout(&document, &crate::test_support::options());
	// A collapsed body's retained anchor is excluded from visible flow.
	assert!(collapsed.anchor_y("hidden").is_none());
	let mut session = ReaderSession::default();
	session.accept(
		crate::worker::ReaderSnapshot {
			blocked_images: Default::default(),
			document: document.clone(),
			layout: collapsed,
			content_version: 1,
			complete: true,
			parse_complete: true,
			remote_deferred: 0,
		},
		300.,
		None,
	);
	// The jump opens the enclosing disclosure and reports the change, so the
	// caller requests the reflow.
	assert!(session.open_enclosing_details("hidden"));
	assert_eq!(session.details_open.get(&id), Some(&true));
	// The reflow lays the heading out, and the queued anchor scrolls to it.
	let mut options = crate::test_support::options();
	options.details_open = session.details_open.clone();
	let expanded =
		crate::layout::LayoutEngine::new().layout(&document, &options);
	let at = expanded
		.anchor_y("hidden")
		.expect("the opened body lays the heading out");
	session.accept(
		crate::worker::ReaderSnapshot {
			blocked_images: Default::default(),
			document,
			layout: expanded,
			content_version: 1,
			complete: true,
			parse_complete: true,
			remote_deferred: 0,
		},
		300.,
		None,
	);
	session.pending_anchor = Some(PendingAnchor {
		target: "hidden".into(),
		revision: None,
	});
	assert_eq!(session.resolve_anchor(300.), Some(Ok(())));
	assert_eq!(
		session.scrolling.offset,
		at.clamp(0.0, session.display.snapshot.scroll_limit(300.0))
	);
	// An anchor outside every disclosure needs no reflow, and a second jump
	// into the same body is a no-op now that it is open.
	assert!(!session.open_enclosing_details("intro"));
	assert!(!session.open_enclosing_details("hidden"));
	assert!(!session.open_enclosing_details("missing"));
}

#[test]
fn partial_reload_waits_for_anchor_and_keeps_the_old_snapshot() {
	let mut engine = crate::layout::LayoutEngine::new();
	let options = crate::test_support::options();
	let document = crate::loaded::LoadedDocument::markdown(Arc::new(
		markview_commonmark::parse("Paragraph.\n\n".repeat(100)),
	));
	let full = engine.layout(&document, &options);
	let mut session = ReaderSession::default();
	session.accept(
		crate::worker::ReaderSnapshot {
			blocked_images: Default::default(),
			document: document.clone(),
			layout: full.clone(),
			content_version: 1,
			complete: true,
			parse_complete: true,
			remote_deferred: 0,
		},
		600.,
		None,
	);
	session.scrolling.offset = 1800.;
	let mut partial = full.clone();
	partial.blocks.truncate(5);
	partial.height = full.blocks[5].y;
	let reader = crate::worker::ReaderSnapshot {
		blocked_images: Default::default(),
		document,
		layout: partial,
		content_version: 2,
		complete: false,
		parse_complete: false,
		remote_deferred: 0,
	};
	assert!(!session.can_display(&reader, 600.));
	assert_eq!(session.display.snapshot.blocks.len(), 100);
	assert_eq!(session.scrolling.offset, 1800.);
}

#[test]
fn completing_a_prefix_preserves_scroll_and_selection_and_finishes_counts() {
	let document = crate::loaded::LoadedDocument::markdown(Arc::new(
		markview_commonmark::parse("Paragraph.\n\n".repeat(100)),
	));
	let mut engine = crate::layout::LayoutEngine::new();
	let mut prefix = None;
	let layout = engine
		.layout_progressive(
			&document,
			&crate::test_support::options(),
			&Default::default(),
			|p| {
				if p.blocks.len() == 10 {
					prefix = Some(p.clone());
				}
				true
			},
		)
		.unwrap();
	let mut session = ReaderSession::default();
	session.accept(
		crate::worker::ReaderSnapshot {
			blocked_images: Default::default(),
			document: document.clone(),
			layout: prefix.unwrap(),
			content_version: 1,
			complete: false,
			parse_complete: false,
			remote_deferred: 0,
		},
		100.,
		None,
	);
	session.scroll_by(100., 100.);
	let selection = session.display.snapshot.select_all(1).unwrap();
	let text = session.display.snapshot.extract_text(selection, 1);
	let reader = crate::worker::ReaderSnapshot {
		blocked_images: Default::default(),
		document,
		layout,
		content_version: 1,
		complete: true,
		parse_complete: true,
		remote_deferred: 0,
	};
	assert!(session.extends_prefix(&reader));
	let rebased = session
		.display
		.snapshot
		.rebase_selection(&reader.layout, selection, 1, 1)
		.unwrap();
	assert_eq!(reader.layout.extract_text(rebased, 1), text);
	assert_eq!(session.counts, TextCounts::default());
	let full = reader.layout.select_all(1).unwrap();
	let counts = TextCounts::of(&reader.layout.extract_text(full, 1));
	session.accept(reader, 100., Some(counts));
	assert_eq!(session.counts, counts);
	assert_eq!(session.scrolling.offset, 100.);
	assert!(session.snapshot_complete);
	assert!(!session.layout_pending);
	assert!(session.counts.chars > text.len());
}
#[test]
fn text_and_layout_are_accepted_together_and_reflow_is_not_new_content() {
	let document = crate::loaded::LoadedDocument::markdown(Arc::new(
		markview_commonmark::parse("Hello"),
	));
	let mut engine = crate::layout::LayoutEngine::new();
	let mut session = ReaderSession::default();
	let reader = crate::worker::ReaderSnapshot {
		blocked_images: Default::default(),
		document: document.clone(),
		layout: engine.layout(&document, &crate::test_support::options()),
		content_version: 1,
		complete: true,
		parse_complete: true,
		remote_deferred: 0,
	};
	let counts = TextCounts { chars: 5, words: 1 };
	assert!(session.accept(reader.clone(), 300.0, Some(counts)));
	assert_eq!(session.counts, counts);
	// A reflow of the same content arrives without counts and keeps them.
	assert!(!session.accept(reader, 300.0, None));
	assert_eq!(session.counts, counts);
	assert!(Arc::ptr_eq(session.document.as_ref().unwrap(), &document));
}

#[test]
fn the_remote_notice_is_per_session_and_per_content() {
	// Every freshly opened tab starts at revision 1, so a shared "dismissed"
	// flag keyed by revision once hid the notice in every new document.
	let mut a = ReaderSession {
		remote_deferred: 12,
		..Default::default()
	};
	assert_eq!(a.remote_notice(), Some(12));
	a.remote_notice_dismissed = true;
	assert_eq!(a.remote_notice(), None);
	// Another tab is unaffected by what this one answered.
	let b = ReaderSession {
		remote_deferred: 3,
		..Default::default()
	};
	assert_eq!(b.remote_notice(), Some(3));
	// So is this one after its content changes.
	let mut c = ReaderSession {
		remote_deferred: 5,
		remote_notice_dismissed: true,
		..Default::default()
	};
	assert_eq!(c.remote_notice(), None);
	c.remote_notice_dismissed = false;
	assert_eq!(c.remote_notice(), Some(5));
	// Nothing deferred means no notice, whatever was answered before.
	c.remote_deferred = 0;
	assert_eq!(c.remote_notice(), None);
}

#[test]
fn a_footnote_returns_to_the_reference_it_was_opened_from() {
	let note = |label: &str| {
		markview_document::AnchorId::FootnoteDefinition(
			markview_document::FootnoteId::new(label),
		)
	};
	let two = markview_document::FootnoteId::new("2");
	let one = markview_document::FootnoteId::new("1");
	let mut session = ReaderSession {
		jump_origin: Some((note("2"), 640.)),
		..Default::default()
	};
	assert_eq!(session.footnote_return(&two), Some(640.));
	// Another note, and a heading jump, have no reference to return to.
	assert_eq!(session.footnote_return(&one), None);
	session.jump_origin = Some((
		markview_document::AnchorId::Fragment("details".into()),
		120.,
	));
	assert_eq!(session.footnote_return(&two), None);
	// Releasing the heavy layout drops the origin with it.
	session.jump_origin = Some((note("2"), 640.));
	session.release_heavy();
	assert_eq!(session.footnote_return(&two), None);
}

#[test]
fn the_outline_caches_per_document_and_its_entries_queue_heading_anchors() {
	let document = crate::loaded::LoadedDocument::markdown(Arc::new(
		markview_commonmark::parse("# One\n\nBody.\n\n> ## Two\n\n# Three\n"),
	));
	let layout = crate::layout::LayoutEngine::new()
		.layout(&document, &crate::test_support::options());
	let mut session = ReaderSession::default();
	session.accept(
		crate::worker::ReaderSnapshot {
			blocked_images: Default::default(),
			document,
			layout: layout.clone(),
			content_version: 1,
			complete: true,
			parse_complete: true,
			remote_deferred: 0,
		},
		300.,
		None,
	);
	// Nothing walks the document until the drawer asks for the outline.
	assert!(session.outline.is_none());
	session.ensure_outline();
	let anchors: Vec<&str> = session
		.outline_entries()
		.iter()
		.map(|entry| entry.anchor.as_str())
		.collect();
	assert_eq!(anchors, ["one", "two", "three"]);
	// An entry addresses the anchor the link path resolves.
	assert_eq!(session.outline_anchor(1), Some("two"));
	let two = layout.anchor_y("two").unwrap();
	// The reading position selects the last heading at or above the viewport.
	session.scrolling.offset = 0.0;
	assert_eq!(session.current_outline(), Some(0));
	session.scrolling.offset = two + 1.0;
	assert_eq!(session.current_outline(), Some(1));
	// An entry feeds the very anchor path a `#fragment` link uses.
	let third = session.outline_anchor(2).map(str::to_owned);
	session.pending_anchor = third.map(|target| PendingAnchor {
		target: target.into(),
		revision: None,
	});
	assert_eq!(session.resolve_anchor(300.0), Some(Ok(())));
	let three = layout.anchor_y("three").unwrap();
	assert_eq!(
		session.scrolling.offset,
		three.clamp(0.0, layout.scroll_limit(300.0))
	);
}

#[test]
fn an_outline_jump_into_the_reserved_blank_lifts_the_heading() {
	let viewport = 300.0;
	// Several sizes, because where the last heading falls relative to the
	// viewport depends on how the text breaks; the first that reaches the end
	// leaves less than one viewport below it.
	let at = (7..=30).find_map(|size| {
		let source = format!(
			"# One\n\n{}\n\n## Last\n\nTail.\n",
			"Body.\n\n".repeat(size)
		);
		let options = crate::layout::LayoutOptions {
			width: 600.0,
			..crate::test_support::options()
		};
		let document = crate::loaded::LoadedDocument::markdown(Arc::new(
			markview_commonmark::parse(source.as_str()),
		));
		let layout =
			crate::layout::LayoutEngine::new().layout(&document, &options);
		let y = layout.anchor_y("last").unwrap();
		let height = layout.height;
		(y > height - viewport && y <= layout.scroll_limit(viewport))
			.then_some((document, layout, y))
	});
	let (document, layout, y) =
		at.expect("a size whose last heading reaches the end of the document");
	assert!(y > layout.height - viewport);
	let mut session = ReaderSession::default();
	session.accept(
		crate::worker::ReaderSnapshot {
			blocked_images: Default::default(),
			document,
			layout: layout.clone(),
			content_version: 1,
			complete: true,
			parse_complete: true,
			remote_deferred: 0,
		},
		viewport,
		None,
	);
	session.pending_anchor = Some(PendingAnchor {
		target: "last".into(),
		revision: None,
	});
	assert_eq!(session.resolve_anchor(viewport), Some(Ok(())));
	// The heading lands at the top, using the blank every other scroll path
	// already reaches.
	assert_eq!(session.scrolling.offset, y);
}

#[test]
fn a_footnote_reference_between_headings_keeps_the_later_heading_current() {
	let document = crate::loaded::LoadedDocument::markdown(Arc::new(
		markview_commonmark::parse(
			"# One\n\nBody[^a].\n\n# Two\n\n[^a]: Note.\n",
		),
	));
	let layout = crate::layout::LayoutEngine::new()
		.layout(&document, &crate::test_support::options());
	let mut session = ReaderSession::default();
	session.accept(
		crate::worker::ReaderSnapshot {
			blocked_images: Default::default(),
			document,
			layout: layout.clone(),
			content_version: 1,
			complete: true,
			parse_complete: true,
			remote_deferred: 0,
		},
		300.,
		None,
	);
	session.ensure_outline();
	assert_eq!(session.outline_entries().len(), 2);
	// The reference registers `fnref:1` between the two heading anchors; the
	// scan must not mistake it for an outline entry and stop there.
	session.scrolling.offset = layout.anchor_y("two").unwrap();
	assert_eq!(session.current_outline(), Some(1));
}

#[test]
fn the_outline_toggles_closes_and_moves_its_selection() {
	let mut interaction = InteractionState::default();
	assert!(interaction.toggle_outline(3, Some(1)));
	assert!(interaction.overlays.outline.open());
	assert_eq!(interaction.overlays.outline.selection(), Some(1));
	assert!(!interaction.toggle_outline(3, Some(1)));
	assert!(!interaction.overlays.outline.open());
	// The drawer remembers its selection and offset while closed.
	assert_eq!(interaction.overlays.outline.selection(), Some(1));
	// Escape closes the drawer through the state, not through a panel.
	interaction.toggle_outline(3, Some(0));
	interaction.close_outline();
	assert!(!interaction.overlays.outline.open());
	assert_eq!(interaction.overlays.outline.selection(), Some(1));
	// Up/Down move and clamp the keyboard selection.
	interaction.toggle_outline(3, Some(0));
	assert!(interaction.move_outline(-1, &[0, 1, 2]));
	assert_eq!(interaction.overlays.outline.selection(), Some(0));
	assert!(interaction.move_outline(1, &[0, 1, 2]));
	assert_eq!(interaction.overlays.outline.selection(), Some(1));
	assert!(interaction.move_outline(9, &[0, 1, 2]));
	assert_eq!(interaction.overlays.outline.selection(), Some(2));
	// A headingless document has nothing to select.
	assert!(!interaction.move_outline(1, &[]));
	assert_eq!(interaction.overlays.outline.selection(), None);
	// The drawer's own wheel scroll stays inside its content.
	interaction.scroll_outline(40.0, 100.0);
	assert_eq!(interaction.overlays.outline.scroll_offset(), 40.0);
	interaction.scroll_outline(500.0, 100.0);
	assert_eq!(interaction.overlays.outline.scroll_offset(), 100.0);
	interaction.scroll_outline(-500.0, 100.0);
	assert_eq!(interaction.overlays.outline.scroll_offset(), 0.0);
}

#[test]
fn closing_and_reopening_the_outline_retains_its_scroll_and_selection() {
	let mut interaction = InteractionState::default();
	assert!(interaction.toggle_outline(8, Some(0)));
	interaction.scroll_outline(40.0, 100.0);
	assert!(interaction.move_outline(3, &[0, 1, 2, 3, 4, 5, 6, 7]));
	assert_eq!(interaction.overlays.outline.selection(), Some(3));
	// Closing keeps the drawer's place.
	interaction.close_outline();
	assert!(!interaction.overlays.outline.open());
	assert_eq!(interaction.overlays.outline.scroll_offset(), 40.0);
	assert_eq!(interaction.overlays.outline.selection(), Some(3));
	// Reopening shows the same offset and row instead of reseeding.
	assert!(interaction.toggle_outline(8, Some(0)));
	assert_eq!(interaction.overlays.outline.scroll_offset(), 40.0);
	assert_eq!(interaction.overlays.outline.selection(), Some(3));
}

#[test]
fn a_remembered_selection_is_clamped_to_a_shorter_outline() {
	use crate::app::outline::Model;
	let mut model = Model::default();
	model.set_open(true);
	model.select(Some(3));
	model.normalize(&[0, 1, 2, 3, 4], 0.0);
	assert_eq!(model.selection(), Some(3));
	// A shorter outline keeps a selection it still shows.
	model.normalize(&[0, 1, 3], 0.0);
	assert_eq!(model.selection(), Some(3));
	// A selection the outline no longer shows falls back to the last visible
	// row before it.
	model.normalize(&[0, 1], 0.0);
	assert_eq!(model.selection(), Some(1));
}

#[test]
fn a_press_outside_the_outline_closes_it_but_its_toggle_does_not() {
	let mut interaction = InteractionState::default();
	assert!(interaction.toggle_outline(2, Some(0)));
	assert!(!interaction.close_outline_if_outside(true, false));
	assert!(interaction.overlays.outline.open());
	assert!(!interaction.close_outline_if_outside(false, true));
	assert!(interaction.overlays.outline.open());
	assert!(interaction.close_outline_if_outside(false, false));
	assert!(!interaction.overlays.outline.open());
	assert_eq!(interaction.overlays.outline.selection(), Some(0));
}

#[test]
fn enter_follows_the_outline_selection_after_a_click_and_a_step() {
	let mut interaction = InteractionState::default();
	assert!(interaction.toggle_outline(3, Some(0)));
	// A press on the first row leaves button focus there, as the pointer path
	// does, and Enter activates it.
	interaction.widgets.focus =
		Some(Command::Document(DocumentCommand::OutlineGoto(0)).widget_id());
	let visible = || {
		[
			Command::Document(DocumentCommand::OutlineGoto(0)),
			Command::Document(DocumentCommand::OutlineGoto(1)),
		]
	};
	assert_eq!(
		interaction.enter_action(
			visible()
				.into_iter()
				.map(|action| (action.widget_id(), action))
		),
		Some(Command::Document(DocumentCommand::OutlineGoto(0)))
	);
	// Down moves the visible selection, and button focus follows it, so Enter
	// no longer jumps back to the row that was clicked.
	assert!(interaction.move_outline(1, &[0, 1, 2]));
	assert_eq!(interaction.overlays.outline.selection(), Some(1));
	assert_eq!(
		interaction.widgets.focus,
		Some(Command::Document(DocumentCommand::OutlineGoto(1)).widget_id())
	);
	assert_eq!(
		interaction.enter_action(
			visible()
				.into_iter()
				.map(|action| (action.widget_id(), action))
		),
		Some(Command::Document(DocumentCommand::OutlineGoto(1)))
	);
	// With no button focus, the selection is still what Enter activates.
	interaction.widgets.focus = None;
	assert_eq!(
		interaction.enter_action(
			visible()
				.into_iter()
				.map(|action| (action.widget_id(), action))
		),
		Some(Command::Document(DocumentCommand::OutlineGoto(1)))
	);
	// With nothing to select, the drawer leaves the focused button alone.
	interaction.overlays.outline.select(None);
	interaction.widgets.focus =
		Some(Command::Document(DocumentCommand::Outline).widget_id());
	assert_eq!(
		interaction.enter_action(
			[Command::Document(DocumentCommand::Outline)]
				.into_iter()
				.map(|action| (action.widget_id(), action))
		),
		Some(Command::Document(DocumentCommand::Outline))
	);
}

#[test]
fn tabbing_through_the_drawer_marks_the_row_focus_lands_on() {
	let mut interaction = InteractionState::default();
	assert!(interaction.toggle_outline(3, Some(0)));
	let buttons = [
		Command::Document(DocumentCommand::Outline),
		Command::Document(DocumentCommand::OutlineGoto(0)),
		Command::Document(DocumentCommand::OutlineGoto(1)),
		Command::Document(DocumentCommand::OutlineGoto(2)),
	];
	// Tab from the toolbar toggle lands on the first row and marks it.
	interaction.widgets.focus =
		Some(Command::Document(DocumentCommand::Outline).widget_id());
	assert_eq!(
		interaction
			.tab_focus(&crate::app::widgets::command_layout(&buttons), false),
		Some(Command::Document(DocumentCommand::OutlineGoto(0)))
	);
	assert_eq!(interaction.overlays.outline.selection(), Some(0));
	// Tabbing onward moves the visible selection with the focused row.
	assert_eq!(
		interaction
			.tab_focus(&crate::app::widgets::command_layout(&buttons), false),
		Some(Command::Document(DocumentCommand::OutlineGoto(1)))
	);
	assert_eq!(interaction.overlays.outline.selection(), Some(1));
	assert_eq!(
		interaction
			.tab_focus(&crate::app::widgets::command_layout(&buttons), false),
		Some(Command::Document(DocumentCommand::OutlineGoto(2)))
	);
	assert_eq!(interaction.overlays.outline.selection(), Some(2));
	// Shift+Tab walks back over the same rows.
	assert_eq!(
		interaction
			.tab_focus(&crate::app::widgets::command_layout(&buttons), true),
		Some(Command::Document(DocumentCommand::OutlineGoto(1)))
	);
	assert_eq!(interaction.overlays.outline.selection(), Some(1));
	// Tabbing onto a toolbar button leaves the drawer's selection where it is.
	assert_eq!(
		interaction
			.tab_focus(&crate::app::widgets::command_layout(&buttons), true),
		Some(Command::Document(DocumentCommand::OutlineGoto(0)))
	);
	assert_eq!(
		interaction
			.tab_focus(&crate::app::widgets::command_layout(&buttons), true),
		Some(Command::Document(DocumentCommand::Outline))
	);
	assert_eq!(interaction.overlays.outline.selection(), Some(0));
}

#[test]
fn a_panel_or_a_confirmation_stops_enter_from_reaching_the_outline() {
	let mut interaction = InteractionState::default();
	assert!(interaction.toggle_outline(3, Some(2)));
	// Opening a panel clears button focus, leaving the selection
	// behind the panel intact.
	interaction.widgets.focus = None;
	let visible = || {
		[
			Command::Settings(SettingsCommand::Styles),
			Command::Chrome(ChromeCommand::Settings),
		]
	};
	// With only the drawer open, Enter still jumps to its selection.
	assert_eq!(
		interaction.enter_action(
			visible()
				.into_iter()
				.map(|action| (action.widget_id(), action))
		),
		Some(Command::Document(DocumentCommand::OutlineGoto(2)))
	);
	// A panel owns input: Enter without a focused panel button does nothing
	// instead of scrolling the document behind the panel.
	interaction.show_panel(crate::state::PanelPage::Settings(
		crate::state::PanelTab::Generic,
	));
	assert!(!interaction.outline_owns_input());
	assert_eq!(
		interaction.enter_action(
			visible()
				.into_iter()
				.map(|action| (action.widget_id(), action))
		),
		None
	);
	// A visible panel button still answers Enter while the panel is open.
	interaction.widgets.focus =
		Some(Command::Chrome(ChromeCommand::Settings).widget_id());
	assert_eq!(
		interaction.enter_action(
			visible()
				.into_iter()
				.map(|action| (action.widget_id(), action))
		),
		Some(Command::Chrome(ChromeCommand::Settings))
	);
	// A confirmation owns input in the same way.
	interaction.widgets.focus = None;
	interaction.show_panel(crate::state::PanelPage::Closed);
	interaction
		.overlays
		.modal
		.send(Message::Open(Modal::OpenLocal {
			path: "local.bin".into(),
			dir: ".".into(),
			document_dir: None,
		}));
	assert_eq!(
		interaction.enter_action(
			visible()
				.into_iter()
				.map(|action| (action.widget_id(), action))
		),
		None
	);
	// With both gone, Enter reaches the drawer again.
	interaction.overlays.modal.send(Message::Dismiss);
	assert_eq!(
		interaction.enter_action(
			visible()
				.into_iter()
				.map(|action| (action.widget_id(), action))
		),
		Some(Command::Document(DocumentCommand::OutlineGoto(2)))
	);
}

#[test]
fn a_long_outline_resolves_the_reading_position_in_one_pass() {
	let source: String = (0..1000)
		.map(|i| format!("# Heading {i}\n\nBody {i}.\n\n"))
		.collect();
	let document = crate::loaded::LoadedDocument::markdown(Arc::new(
		markview_commonmark::parse(source),
	));
	let layout = crate::layout::LayoutEngine::new()
		.layout(&document, &crate::test_support::options());
	let mut session = ReaderSession::default();
	session.accept(
		crate::worker::ReaderSnapshot {
			blocked_images: Default::default(),
			document,
			layout: layout.clone(),
			content_version: 1,
			complete: true,
			parse_complete: true,
			remote_deferred: 0,
		},
		600.,
		None,
	);
	session.ensure_outline();
	assert_eq!(session.outline_entries().len(), 1000);
	// Above the first heading the first section is the reading position.
	session.scrolling.offset = 0.0;
	assert_eq!(session.current_outline(), Some(0));
	// In the middle of a section its own heading holds the position.
	for index in [1_usize, 250, 500, 999] {
		let anchor = format!("heading-{index}");
		session.scrolling.offset = layout.anchor_y(&anchor).unwrap();
		assert_eq!(session.current_outline(), Some(index));
	}
}

#[test]
fn a_heading_nested_in_a_container_is_part_of_the_outline() {
	let document = crate::loaded::LoadedDocument::markdown(Arc::new(
		markview_commonmark::parse("- ### Listed\n\n> ## Quoted\n"),
	));
	let mut session = ReaderSession {
		document: Some(document),
		..Default::default()
	};
	session.ensure_outline();
	let entries: Vec<(&str, u8)> = session
		.outline_entries()
		.iter()
		.map(|entry| (entry.text.as_str(), entry.level))
		.collect();
	assert_eq!(entries, [("Listed", 3), ("Quoted", 2)]);
}

#[test]
fn a_diagonal_first_event_cannot_steal_the_gesture() {
	let mut wheel = WheelGesture::default();
	let start = Instant::now();
	// The first event leans sideways, but only by a pixel: it is held.
	assert_eq!(
		wheel.feed(2.0, 1.0, start, false, TouchPhase::Moved),
		WheelStep::Pending
	);
	// The gesture turns out to be vertical, and nothing it travelled is lost.
	assert_eq!(
		wheel.feed(
			1.0,
			9.0,
			start + Duration::from_millis(8),
			false,
			TouchPhase::Moved
		),
		WheelStep::Travel(WheelAxis::Vertical, 3.0, 10.0)
	);
}

#[test]
fn a_gesture_keeps_the_axis_it_started_with() {
	let mut wheel = WheelGesture::default();
	let start = Instant::now();
	assert_eq!(
		wheel.feed(12.0, 1.0, start, false, TouchPhase::Moved),
		WheelStep::Travel(WheelAxis::Horizontal, 12.0, 1.0)
	);
	// A later event that leans vertically does not flip the pan mid-gesture.
	assert_eq!(
		wheel.feed(
			2.0,
			20.0,
			start + Duration::from_millis(8),
			false,
			TouchPhase::Moved
		),
		WheelStep::Travel(WheelAxis::Horizontal, 2.0, 20.0)
	);
}

#[test]
fn a_pause_between_events_starts_a_new_gesture() {
	let mut wheel = WheelGesture::default();
	let start = Instant::now();
	assert_eq!(
		wheel.feed(12.0, 1.0, start, false, TouchPhase::Moved),
		WheelStep::Travel(WheelAxis::Horizontal, 12.0, 1.0)
	);
	assert_eq!(
		wheel.feed(
			1.0,
			12.0,
			start + Duration::from_millis(200),
			false,
			TouchPhase::Moved
		),
		WheelStep::Travel(WheelAxis::Vertical, 1.0, 12.0)
	);
}

#[test]
fn shift_wheel_is_sideways_without_waiting() {
	let mut wheel = WheelGesture::default();
	let start = Instant::now();
	// A wheel has no horizontal delta at all; Shift turns the vertical one
	// into a pan, so the page must not wait for a direction to emerge.
	assert_eq!(
		wheel.feed(0.0, 42.0, start, true, TouchPhase::Moved),
		WheelStep::Travel(WheelAxis::Horizontal, 0.0, 42.0)
	);
}

#[test]
fn motion_below_the_decision_threshold_is_held_then_applied() {
	let mut wheel = WheelGesture::default();
	let start = Instant::now();
	assert_eq!(
		wheel.feed(1.0, 1.0, start, false, TouchPhase::Moved),
		WheelStep::Pending
	);
	// The deciding event reports both events, so a slow start scrolls too.
	assert_eq!(
		wheel.feed(
			5.0,
			0.0,
			start + Duration::from_millis(8),
			false,
			TouchPhase::Moved
		),
		WheelStep::Travel(WheelAxis::Horizontal, 6.0, 1.0)
	);
}

#[test]
fn a_reported_gesture_boundary_separates_two_quick_gestures() {
	let mut wheel = WheelGesture::default();
	let start = Instant::now();
	// A sideways pan over a wide formula...
	assert_eq!(
		wheel.feed(14.0, 1.0, start, false, TouchPhase::Moved),
		WheelStep::Travel(WheelAxis::Horizontal, 14.0, 1.0)
	);
	// ...ends, and the very next gesture scrolls the page, well inside the
	// pause that would otherwise carry the axis over.
	let ends = start + Duration::from_millis(8);
	assert_eq!(
		wheel.feed(0.0, 0.0, ends, false, TouchPhase::Ended),
		WheelStep::Pending
	);
	assert_eq!(
		wheel.feed(
			1.0,
			14.0,
			ends + Duration::from_millis(8),
			false,
			TouchPhase::Started
		),
		WheelStep::Travel(WheelAxis::Vertical, 1.0, 14.0)
	);
}

#[test]
fn a_boundary_event_still_moves_with_the_gesture_it_ends() {
	let mut wheel = WheelGesture::default();
	let start = Instant::now();
	assert_eq!(
		wheel.feed(2.0, 1.0, start, false, TouchPhase::Moved),
		WheelStep::Pending
	);
	// The last event of a gesture carries its remaining motion.
	assert_eq!(
		wheel.feed(
			0.0,
			9.0,
			start + Duration::from_millis(8),
			false,
			TouchPhase::Ended
		),
		WheelStep::Travel(WheelAxis::Vertical, 2.0, 10.0)
	);
	// The axis did not survive the boundary.
	assert_eq!(
		wheel.feed(
			12.0,
			1.0,
			start + Duration::from_millis(16),
			false,
			TouchPhase::Moved
		),
		WheelStep::Travel(WheelAxis::Horizontal, 12.0, 1.0)
	);
}

#[test]
fn held_motion_does_not_survive_a_reported_boundary() {
	let mut wheel = WheelGesture::default();
	let start = Instant::now();
	// A gesture that never travels far enough to have a direction...
	assert_eq!(
		wheel.feed(2.0, 1.0, start, false, TouchPhase::Moved),
		WheelStep::Pending
	);
	// ...ends, and leaves nothing for the next gesture to inherit.
	assert_eq!(
		wheel.feed(
			0.0,
			0.0,
			start + Duration::from_millis(8),
			false,
			TouchPhase::Ended
		),
		WheelStep::Pending
	);
	// Five pixels of a new gesture are still five pixels, not seven.
	assert_eq!(
		wheel.feed(
			5.0,
			0.0,
			start + Duration::from_millis(16),
			false,
			TouchPhase::Started
		),
		WheelStep::Pending
	);
	assert_eq!(
		wheel.feed(
			1.0,
			0.0,
			start + Duration::from_millis(24),
			false,
			TouchPhase::Moved
		),
		WheelStep::Travel(WheelAxis::Horizontal, 6.0, 0.0)
	);
}

#[test]
fn held_motion_does_not_survive_a_pause_without_reported_boundaries() {
	let mut wheel = WheelGesture::default();
	let start = Instant::now();
	assert_eq!(
		wheel.feed(2.0, 1.0, start, false, TouchPhase::Moved),
		WheelStep::Pending
	);
	// With no boundary reported, the pause is the boundary.
	assert_eq!(
		wheel.feed(
			4.0,
			0.0,
			start + Duration::from_millis(200),
			false,
			TouchPhase::Moved
		),
		WheelStep::Pending
	);
	assert_eq!(
		wheel.feed(
			2.0,
			0.0,
			start + Duration::from_millis(208),
			false,
			TouchPhase::Moved
		),
		WheelStep::Travel(WheelAxis::Horizontal, 6.0, 0.0)
	);
}

#[test]
fn a_reported_gesture_is_not_cut_in_half_by_a_slow_moment() {
	let mut wheel = WheelGesture::default();
	let start = Instant::now();
	assert_eq!(
		wheel.feed(4.0, 1.0, start, false, TouchPhase::Started),
		WheelStep::Pending
	);
	// The fingers never lifted, so a slow moment is not a new gesture and its
	// motion still accumulates.
	assert_eq!(
		wheel.feed(
			2.0,
			0.0,
			start + Duration::from_millis(400),
			false,
			TouchPhase::Moved
		),
		WheelStep::Travel(WheelAxis::Horizontal, 6.0, 1.0)
	);
}

#[test]
fn the_scroll_curve_is_monotonic_exact_and_not_linear() {
	// Both ends are exact, and the curve clamps outside them.
	assert_eq!(ease_out_cubic(0.0), 0.0);
	assert_eq!(ease_out_cubic(1.0), 1.0);
	assert_eq!(ease_out_cubic(-1.0), 0.0);
	assert_eq!(ease_out_cubic(2.0), 1.0);
	let mut previous = 0.0;
	for step in 1..=100 {
		let value = ease_out_cubic(step as f32 / 100.0);
		assert!(value > previous, "not increasing at {step}");
		previous = value;
	}
	// Ease-out leaves the start faster than a straight line would.
	assert!(ease_out_cubic(0.5) - 0.5 > 0.1);
}

#[test]
fn a_simulated_animation_reaches_its_target_within_its_duration() {
	let start = Instant::now();
	let animation = ScrollAnimation::new(0.0, 1000.0, start);
	assert_eq!(animation.offset_at(start), 0.0);
	assert_eq!(animation.offset_at(start + animation.duration), 1000.0);
	assert!(animation.finished(start + animation.duration));
	let mut previous = 0.0;
	for frame in 0..=64 {
		let now = start + animation.duration.mul_f32(frame as f32 / 64.0);
		let offset = animation.offset_at(now);
		assert!((0.0..=1000.0).contains(&offset));
		assert!(offset >= previous);
		previous = offset;
	}
	// The duration grows with the distance between its floor and ceiling.
	let short = ScrollAnimation::new(0.0, 1.0, start).duration;
	let long = ScrollAnimation::new(0.0, 100_000.0, start).duration;
	assert!(short >= SCROLL_MIN);
	assert!(long <= SCROLL_MAX);
	assert!(short < long);
}

#[test]
fn an_animation_stops_at_the_clamped_document_end() {
	let mut session = ReaderSession {
		snapshot_complete: true,
		..Default::default()
	};
	session.display.snapshot.height = 1000.0;
	let start = Instant::now();
	session.animate_scroll_to(99999.0, start);
	assert!(session.scroll_animating());
	// One frame past the deadline settles on the clamped limit, not the target.
	session.advance_scroll(start + Duration::from_secs(1), 600.0);
	assert_eq!(session.scrolling.offset, 400.0);
	assert!(!session.scroll_animating());
	assert_eq!(session.scrolling.target, None);
}

#[test]
fn a_retarget_continues_from_the_displayed_offset() {
	let mut session = ReaderSession {
		snapshot_complete: true,
		..Default::default()
	};
	session.display.snapshot.height = 5000.0;
	let start = Instant::now();
	session.animate_scroll_to(2000.0, start);
	session.advance_scroll(start + Duration::from_millis(80), 600.0);
	let mid = session.scrolling.offset;
	assert!(mid > 0.0 && mid < 2000.0, "{mid}");
	// A second request retargets from where the page is, not from zero.
	session.animate_scroll_by(400.0, start + Duration::from_millis(80));
	assert_eq!(session.scrolling.target, Some(2400.0));
	session.advance_scroll(start + Duration::from_millis(80), 600.0);
	assert!((session.scrolling.offset - mid).abs() < 0.5);
}

#[test]
fn a_page_pressed_during_an_animation_still_adds_a_full_page() {
	let mut session = ReaderSession {
		snapshot_complete: true,
		..Default::default()
	};
	session.display.snapshot.height = 5000.0;
	let page = 540.0;
	let start = Instant::now();
	session.animate_scroll_by(page, start);
	session.advance_scroll(start + Duration::from_millis(40), 600.0);
	assert!(session.scrolling.offset > 0.0 && session.scrolling.offset < page);
	session.animate_scroll_by(page, start + Duration::from_millis(40));
	assert_eq!(session.scrolling.target, Some(page * 2.0));
	session.advance_scroll(start + Duration::from_secs(1), 600.0);
	assert_eq!(session.scrolling.offset, page * 2.0);
	assert!(!session.scroll_animating());
}

#[test]
fn an_animation_chases_a_destination_beyond_the_geometry() {
	let mut session = ReaderSession {
		layout_pending: true,
		..Default::default()
	};
	session.display.snapshot.height = 700.0;
	let start = Instant::now();
	for _ in 0..3 {
		session.animate_scroll_by(540.0, start);
	}
	// The presses accumulate on the destination, and the worker can see it.
	assert_eq!(session.scrolling.target, Some(1620.0));
	assert!(session.coverage(600.0) > 1620.0);
	// The displayed offset never leaves the geometry that exists.
	session.advance_scroll(start + Duration::from_secs(1), 600.0);
	assert_eq!(session.scrolling.offset, 100.0);
	assert_eq!(session.scrolling.target, Some(1620.0));
	// Once the layout covers the target, it resolves as it always has.
	session.display.snapshot.height = 2300.0;
	session.layout_pending = false;
	session.resolve_scroll(600.0);
	assert_eq!(session.scrolling.offset, 1620.0);
	assert_eq!(session.scrolling.target, None);
}

#[test]
fn a_direct_scroll_cancels_a_running_animation() {
	let mut session = ReaderSession {
		snapshot_complete: true,
		..Default::default()
	};
	session.display.snapshot.height = 5000.0;
	let start = Instant::now();
	session.animate_scroll_to(2000.0, start);
	session.advance_scroll(start + Duration::from_millis(80), 600.0);
	let displayed = session.scrolling.offset;
	assert!(displayed > 0.0 && displayed < 2000.0, "{displayed}");
	assert!(session.scroll_animating());
	// The immediate path takes over from what the reader sees, not from the
	// destination the animation was still heading for.
	session.scroll_by(60.0, 600.0);
	assert!(!session.scroll_animating());
	assert_eq!(session.scrolling.offset, displayed + 60.0);
	assert_eq!(session.scrolling.target, None);
}

#[test]
fn an_immediate_reversal_never_continues_downward() {
	let mut session = ReaderSession {
		snapshot_complete: true,
		..Default::default()
	};
	session.display.snapshot.height = 5000.0;
	let start = Instant::now();
	session.animate_scroll_to(2000.0, start);
	session.advance_scroll(start + Duration::from_millis(80), 600.0);
	let displayed = session.scrolling.offset;
	assert!(displayed > 60.0 && displayed < 2000.0, "{displayed}");
	session.scroll_by(-60.0, 600.0);
	assert_eq!(session.scrolling.offset, displayed - 60.0);
	assert!(session.scrolling.offset < displayed);
	assert_eq!(session.scrolling.target, None);
}

#[test]
fn a_wheel_notch_eases_and_continues_from_the_destination() {
	let mut session = ReaderSession {
		snapshot_complete: true,
		..Default::default()
	};
	session.display.snapshot.height = 5000.0;
	session.resolve_scroll(600.0);
	let start = Instant::now();
	// The first notch starts an animation from the offset on screen instead
	// of moving it at once.
	session.animate_wheel_by(42.0, start);
	assert_eq!(session.scrolling.offset, 0.0);
	assert!(session.scroll_animating());
	session.advance_scroll(start + Duration::from_millis(40), 600.0);
	let displayed = session.scrolling.offset;
	assert!(displayed > 0.0 && displayed < 42.0, "{displayed}");
	// A second notch in the same direction adds to the destination the first
	// one named, so a spin still travels its whole distance.
	session.animate_wheel_by(42.0, start + Duration::from_millis(40));
	assert_eq!(session.scrolling.target, Some(84.0));
	session.advance_scroll(start + Duration::from_secs(1), 600.0);
	assert_eq!(session.scrolling.offset, 84.0);
	assert!(!session.scroll_animating());
}

/// Drives `packets` — milliseconds and logical pixels — through the reader at
#[test]
fn an_eased_wheel_reversal_takes_over_from_the_screen() {
	let mut session = ReaderSession {
		snapshot_complete: true,
		..Default::default()
	};
	session.display.snapshot.height = 5000.0;
	let start = Instant::now();
	session.animate_scroll_to(2000.0, start);
	session.advance_scroll(start + Duration::from_millis(80), 600.0);
	let displayed = session.scrolling.offset;
	assert!(displayed > 60.0 && displayed < 2000.0, "{displayed}");
	// An upward wheel drops the destination the animation was heading for,
	// so the page never keeps moving down after the hand has reversed.
	session.animate_wheel_by(-60.0, start + Duration::from_millis(80));
	assert_eq!(session.scrolling.target, Some(displayed - 60.0));
	session.advance_scroll(start + Duration::from_millis(80), 600.0);
	assert_eq!(session.scrolling.offset, displayed);
	session.advance_scroll(start + Duration::from_secs(1), 600.0);
	assert_eq!(session.scrolling.offset, displayed - 60.0);
}

#[test]
fn repeated_direct_scrolling_with_incomplete_geometry_accumulates() {
	let mut session = ReaderSession {
		layout_pending: true,
		..Default::default()
	};
	session.display.snapshot.height = 700.0;
	// Neither request fits the geometry at hand, so both stay pending.
	session.scroll_by(540.0, 600.0);
	session.scroll_by(540.0, 600.0);
	assert_eq!(session.scrolling.offset, 0.0);
	assert_eq!(session.scrolling.target, Some(1080.0));
	// Once the layout covers the sum, the page lands on it and forgets it.
	session.display.snapshot.height = 2300.0;
	session.layout_pending = false;
	session.resolve_scroll(600.0);
	assert_eq!(session.scrolling.offset, 1080.0);
	assert_eq!(session.scrolling.target, None);
}

#[test]
fn cancelling_an_animation_forgets_its_destination() {
	let mut session = ReaderSession {
		snapshot_complete: true,
		..Default::default()
	};
	session.display.snapshot.height = 5000.0;
	let start = Instant::now();
	session.animate_scroll_to(2000.0, start);
	session.advance_scroll(start + Duration::from_millis(80), 600.0);
	let displayed = session.scrolling.offset;
	assert!(displayed > 0.0 && displayed < 2000.0, "{displayed}");
	// A thumb drag cancels first, then moves the offset directly.
	session.cancel_scroll_animation();
	assert!(!session.scroll_animating());
	assert_eq!(session.scrolling.offset, displayed);
	assert_eq!(session.scrolling.target, None);
	session.scrolling.offset = 900.0;
	// The next step starts from the dragged position, not from the
	// destination the cancelled animation named.
	session.scroll_by(60.0, 600.0);
	assert_eq!(session.scrolling.offset, 960.0);
}

#[test]
fn a_cancelled_destination_does_not_come_back_with_the_layout() {
	let mut session = ReaderSession {
		layout_pending: true,
		..Default::default()
	};
	session.display.snapshot.height = 700.0;
	let start = Instant::now();
	session.animate_scroll_by(540.0, start);
	session.advance_scroll(start + Duration::from_millis(40), 600.0);
	assert_eq!(session.scrolling.offset, 100.0);
	session.cancel_scroll_animation();
	// The geometry grows past both the displayed offset and the destination.
	session.display.snapshot.height = 2300.0;
	session.layout_pending = false;
	session.resolve_scroll(600.0);
	assert_eq!(session.scrolling.offset, 100.0);
	assert_eq!(session.scrolling.target, None);
}

#[test]
fn the_immediate_scroll_path_never_starts_an_animation() {
	let mut session = ReaderSession::default();
	session.display.snapshot.height = 2000.0;
	session.scroll_by(540.0, 600.0);
	assert_eq!(session.scrolling.offset, 540.0);
	assert_eq!(session.scrolling.target, None);
	assert!(!session.scroll_animating());
	assert_eq!(session.scroll_animation_deadline(Instant::now()), None);
}

#[test]
fn the_animation_deadline_only_exists_while_one_runs() {
	let mut session = ReaderSession::default();
	let now = Instant::now();
	assert_eq!(session.scroll_animation_deadline(now), None);
	session.animate_scroll_to(10.0, now);
	let deadline = session
		.scroll_animation_deadline(now)
		.expect("a running animation wakes the loop");
	assert!(deadline > now && deadline <= now + Duration::from_millis(8));
	session.cancel_scroll_animation();
	assert_eq!(session.scroll_animation_deadline(now), None);
}

#[test]
fn a_page_toward_a_settled_end_stops_at_once() {
	let mut session = ReaderSession {
		snapshot_complete: true,
		..Default::default()
	};
	session.display.snapshot.height = 1000.0;
	session.scrolling.offset = 400.0;
	let start = Instant::now();
	session.animate_scroll_by(540.0, start);
	assert!(session.scroll_animating());
	// The first frame already sits on the clamp, so nothing waits out the clock.
	assert!(!session.advance_scroll(start, 600.0));
	assert!(!session.scroll_animating());
	assert_eq!(session.scrolling.offset, 400.0);
	assert_eq!(session.scrolling.target, None);
}

#[test]
fn a_page_away_from_the_settled_end_still_animates() {
	let mut session = ReaderSession {
		snapshot_complete: true,
		..Default::default()
	};
	session.display.snapshot.height = 1000.0;
	session.scrolling.offset = 400.0;
	let start = Instant::now();
	session.animate_scroll_by(-540.0, start);
	assert!(session.advance_scroll(start, 600.0));
	assert!(session.scroll_animating());
}

#[test]
fn panel_navigation_preserves_parent_scroll_and_resets_new_visits() {
	let mut interaction = InteractionState::default();
	interaction.overlays.outline.set_open(true);
	interaction.toggle_settings();
	assert_eq!(
		interaction.widgets.focus,
		Some(
			Command::Chrome(ChromeCommand::SettingsTab(PanelTab::Generic))
				.widget_id()
		)
	);
	// Page offsets do not live here; this pins the panel transitions the
	// interaction state owns. The settings round-trip is covered at the App
	// level by `app::interaction::tests`.
	interaction.show_styles(false);
	interaction.show_panel(PanelPage::Settings(PanelTab::Generic));
	assert!(interaction.panel_open());
	interaction.toggle_settings();
	assert!(!interaction.panel_open());
	assert!(interaction.overlays.outline.open());
	interaction.toggle_settings();
	assert_eq!(
		interaction.widgets.focus,
		Some(
			Command::Chrome(ChromeCommand::SettingsTab(PanelTab::Generic))
				.widget_id()
		)
	);
	interaction.toggle_export();
	*interaction.panels.export_scroll_mut() = 90.0.into();
	interaction.show_styles(true);
	assert!(interaction.export_styles_open());
	*interaction.panels.styles_scroll_mut() = 50.0.into();
	interaction.show_styles(true);
	assert!(interaction.export_open());
	assert!(!interaction.export_styles_open());
	assert_eq!(interaction.panels.export_scroll().offset(), 90.0);
	assert_eq!(interaction.panels.styles_scroll().offset(), 0.0);
	interaction.toggle_export();
	interaction.toggle_export();
	assert_eq!(interaction.panels.export_scroll().offset(), 0.0);
	assert_eq!(
		interaction.widgets.focus,
		Some(Command::Export(ExportCommand::ExportRun).widget_id())
	);
}

#[test]
fn every_panel_transition_clears_transient_input() {
	for page in [
		PanelPage::Closed,
		PanelPage::Settings(PanelTab::Generic),
		PanelPage::Settings(PanelTab::Styles),
		PanelPage::Settings(PanelTab::Fonts),
		PanelPage::Export,
		PanelPage::ExportStyles,
	] {
		let mut interaction = InteractionState {
			widgets: markview_ui_core::Interaction {
				focus: Some(
					Command::Settings(SettingsCommand::Larger).widget_id(),
				),
				captured: Some(
					Command::Settings(SettingsCommand::Larger).widget_id(),
				),
				..Default::default()
			},
			..Default::default()
		};
		interaction.panels.set_grab(Some(10.0));
		interaction.show_panel(page);
		assert_eq!(interaction.widgets.focus, None);
		assert_eq!(interaction.widgets.captured, None);
		assert_eq!(interaction.panels.grab(), None);
	}
}

#[test]
fn outline_collapse_is_per_session_and_resets_on_new_content() {
	let mut session = ReaderSession {
		document: Some(crate::loaded::LoadedDocument::markdown(Arc::new(
			markview_commonmark::parse("# Parent\n## Child\n# Next\n"),
		))),
		accepted_content_id: 1,
		..Default::default()
	};
	session.ensure_outline();
	session.outline_tree.toggle(0);
	session.ensure_outline();
	assert_eq!(session.outline_tree.rows(session.outline_entries()), [0, 2]);
	assert_eq!(session.outline_anchor(2), Some("next"));
	let mut other = ReaderSession {
		document: session.document.clone(),
		accepted_content_id: 1,
		..Default::default()
	};
	other.ensure_outline();
	assert_eq!(other.outline_tree.rows(other.outline_entries()), [0, 1, 2]);
	session.accepted_content_id = 2;
	session.ensure_outline();
	assert_eq!(
		session.outline_tree.rows(session.outline_entries()),
		[0, 1, 2]
	);
}

#[test]
fn an_anchor_queued_on_another_revision_is_rejected() {
	let document = crate::loaded::LoadedDocument::markdown(Arc::new(
		markview_commonmark::parse("# Intro\n\nParagraph.\n"),
	));
	let layout = crate::layout::LayoutEngine::new()
		.layout(&document, &crate::test_support::options());
	let mut session = ReaderSession::default();
	session.accept(
		crate::worker::ReaderSnapshot {
			blocked_images: Default::default(),
			document,
			layout,
			content_version: 1,
			complete: true,
			parse_complete: true,
			remote_deferred: 0,
		},
		300.,
		None,
	);
	session.pending_anchor = Some(PendingAnchor {
		target: "intro".into(),
		revision: Some(markview_document::DocumentRevision::new(
			session.display.snapshot.revision.get() + 1,
		)),
	});
	assert_eq!(
		session.resolve_anchor(300.),
		Some(Err("intro".into())),
		"an anchor from another revision is reported, not clamped"
	);
	assert!(session.pending_anchor.is_none());
}

#[test]
fn equation_link_opens_its_enclosing_disclosure() {
	check_equation_jump("");
}

#[test]
fn suppressed_equation_link_opens_its_enclosing_disclosure() {
	check_equation_jump(
		"$$\\begin{align}a&=1\\notag\\label{x}\\end{align}$$\n\n",
	);
}

fn check_equation_jump(extra: &str) {
	let document = crate::loaded::LoadedDocument::markdown(Arc::new(
		markview_commonmark::parse(format!(
			"$\\eqref{{x}}$\n\n{extra}<details>\n<summary>More</summary>\n\n$$\\begin{{equation}}x\\label{{x}}\\end{{equation}}$$\n\n</details>\n",
		)),
	));
	let id = document.blocks().last().unwrap().id();
	let mut engine = crate::layout::LayoutEngine::new();
	let mut opts = crate::test_support::options();
	let layout = engine.layout(&document, &opts);
	assert_eq!(layout.math_errors, 0);
	let target = layout.blocks[0]
		.links()
		.next()
		.unwrap()
		.0
		.url
		.strip_prefix('#')
		.unwrap()
		.to_owned();
	assert!(layout.anchor_y(&target).is_none());
	opts.force_open = true;
	assert!(engine.layout(&document, &opts).anchor_y(&target).is_some());
	let mut session = ReaderSession::default();
	session.accept(
		crate::worker::ReaderSnapshot {
			blocked_images: Default::default(),
			document,
			layout,
			content_version: 1,
			complete: true,
			parse_complete: true,
			remote_deferred: 0,
		},
		300.,
		None,
	);
	session.pending_anchor = Some(PendingAnchor {
		target: target.as_str().into(),
		revision: None,
	});
	assert!(session.open_enclosing_details(target.as_str()));
	assert_eq!(session.details_open.get(&id), Some(&true));
	session
		.display
		.snapshot
		.set_disclosures(&session.details_open, false);
	assert_eq!(session.resolve_anchor(300.), Some(Ok(())));
}

#[test]
fn end_follow_tracks_pending_image_geometry_with_easing() {
	use crate::{layout::LayoutEngine, worker::ReaderSnapshot};
	use markview_layout::image::{
		ImageInfo, ImageSnapshot, ImageSource, ResourceRef,
	};
	let source = format!(
		"# Gallery\n\n![Shot](shot.png)\n\n{}",
		"Caption paragraph.\n\n".repeat(40)
	);
	let document = crate::loaded::LoadedDocument::markdown(Arc::new(
		markview_commonmark::parse(source.as_str()),
	));
	let options = LayoutOptions {
		width: 420.,
		..crate::test_support::options()
	};
	let layout = |images: &ImageSnapshot| ReaderSnapshot {
		blocked_images: Default::default(),
		document: document.clone(),
		layout: LayoutEngine::new()
			.layout_with_images(&document, &options, images),
		content_version: 1,
		complete: true,
		parse_complete: true,
		remote_deferred: 0,
	};
	let mut pending = ImageSnapshot::default();
	pending.keys.insert(
		ImageSource::Resource(ResourceRef::document("shot.png")),
		"shot".into(),
	);
	pending.entries.insert(
		"shot".into(),
		ImageInfo {
			loading: true,
			version: 1,
			..Default::default()
		},
	);
	let mut resolved = pending.clone();
	resolved.entries.insert(
		"shot".into(),
		ImageInfo {
			version: 2,
			size: Some((512, 512)),
			..Default::default()
		},
	);
	let viewport = 200.;
	let mut session = ReaderSession::default();
	session.accept(layout(&pending), viewport, None);
	assert!(session.display.images_pending());
	let old_limit = session.display.snapshot.scroll_limit(viewport);
	let now = Instant::now();
	session.animate_scroll_to(old_limit, now);
	session.display.follow_end_revision = Some(1);
	session.advance_scroll(now + Duration::from_millis(30), viewport);
	let displayed = session.scrolling.offset;
	assert!(displayed > 0. && displayed < old_limit);
	let update = layout(&resolved);
	let new_limit = update.layout.scroll_limit(viewport);
	assert!(new_limit > old_limit + 1.);
	session.accept(update, viewport, None);
	assert!(session.display.follow_end_revision.is_none());
	assert!(session.scroll_animating());
	assert_eq!(session.scrolling.target, Some(new_limit));
	assert!(session.scrolling.offset < new_limit - 1.);
	session.advance_scroll(Instant::now() + Duration::from_secs(10), viewport);
	assert!(!session.scroll_animating());
	assert_eq!(session.scrolling.target, None);
	assert!((session.scrolling.offset - new_limit).abs() < 0.01);
}

#[test]
fn end_follow_clears_for_cancellation_anchors_and_new_revisions() {
	use crate::{layout::LayoutEngine, worker::ReaderSnapshot};
	use markview_layout::image::ImageInfo;
	let document = crate::loaded::LoadedDocument::markdown(Arc::new(
		markview_commonmark::parse("# Intro\n\nBody.\n\n# Details\n\nMore."),
	));
	let mut layout =
		LayoutEngine::new().layout(&document, &crate::test_support::options());
	let reader =
		|layout: crate::layout::LayoutSnapshot, revision| ReaderSnapshot {
			blocked_images: Default::default(),
			document: document.clone(),
			layout,
			content_version: revision,
			complete: true,
			parse_complete: true,
			remote_deferred: 0,
		};
	layout.images.entries.insert(
		"shot".into(),
		ImageInfo {
			loading: true,
			version: 1,
			..Default::default()
		},
	);
	let mut failed = layout.clone();
	failed.images.entries.insert(
		"shot".into(),
		ImageInfo {
			version: 2,
			error: Some("Image unavailable".into()),
			..Default::default()
		},
	);
	let mut session = ReaderSession::default();
	session.accept(reader(layout.clone(), 1), 200., None);
	assert!(session.display.images_pending());
	session.display.follow_end_revision = Some(1);
	session.cancel_scroll_animation();
	assert!(session.display.follow_end_revision.is_none());
	session.display.follow_end_revision = Some(1);
	session.pending_anchor = Some(PendingAnchor {
		target: "details".into(),
		revision: None,
	});
	assert_eq!(session.resolve_anchor(200.), Some(Ok(())));
	assert!(session.display.follow_end_revision.is_none());
	session.display.follow_end_revision = Some(1);
	session.accept(reader(layout, 2), 200., None);
	assert!(session.display.follow_end_revision.is_none());
	// A failed source no longer waits for dimensions.
	session.accept(reader(failed, 3), 200., None);
	assert!(!session.display.images_pending());
}
