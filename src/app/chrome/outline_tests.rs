use super::*;
use crate::app::TOP;
use crate::state::DocumentCommand;

fn drawn(interaction: &InteractionState) -> crate::app::widgets::Drawn<'_> {
	crate::app::widgets::Drawn::new(interaction, None)
}

fn entry(level: u8, text: &str) -> OutlineEntry {
	OutlineEntry {
		block: markview_document::BlockId::new(level as u32 + 1).unwrap(),
		level,
		text: text.into(),
		anchor: text.to_lowercase(),
	}
}

fn glyphs(draws: &[Draw]) -> Vec<(f32, f32)> {
	draws
		.iter()
		.filter_map(|draw| match draw {
			Draw::Glyph(glyph) => Some((glyph.x, glyph.y)),
			_ => None,
		})
		.collect()
}

fn clipped(draws: &[Draw]) -> (Rect, &[Draw]) {
	draws
		.iter()
		.find_map(|draw| match draw {
			Draw::Clipped { rect, draws } => Some((*rect, draws.as_slice())),
			_ => None,
		})
		.expect("the entry list is clipped")
}

#[test]
fn entry_rows_indent_by_level_and_stay_inside_the_drawer() {
	let mut ui = crate::test_support::shaper();
	let drawer = rect(800.0, 600.0, TOP);
	let entries = [entry(1, "One"), entry(3, "Three")];
	let draws = draw(
		&mut ui,
		&drawn(&InteractionState::default()),
		&entries,
		&OutlineTree::default(),
		None,
		drawer,
		Lang::En,
		Some(false),
	);
	let (clip, body) = clipped(&draws);
	let list = viewport(drawer);
	assert_eq!(
		(clip.x, clip.y, clip.w, clip.h),
		(list.x, list.y, list.w, list.h)
	);
	// The leftmost glyph of each row shows the indent that level produced.
	let mut left = [f32::INFINITY; 2];
	for (x, y) in glyphs(body) {
		let row = ((y - list.y) / ROW).floor().max(0.0) as usize;
		if row < left.len() {
			left[row] = left[row].min(x);
		}
	}
	assert!(
		left[0].is_finite() && left[1].is_finite(),
		"both rows wrote"
	);
	assert!((left[0] - (drawer.x + INSET + DISCLOSURE)).abs() < 0.01);
	assert!(
		(left[1] - (drawer.x + INSET + DISCLOSURE + 2.0 * LEVEL_INDENT)).abs()
			< 0.01,
		"a level-three entry is indented twice more than a level one"
	);
	assert!(left[1] > left[0]);
	for (x, _) in glyphs(body) {
		assert!(x >= drawer.x && x < drawer.x + drawer.w);
	}
	for button in
		buttons(drawer, &entries, &OutlineTree::default(), 0.0, Lang::En)
	{
		assert!(button.rect.x >= drawer.x);
		assert!(button.rect.x + button.rect.w <= drawer.x + drawer.w);
		assert!(button.rect.y >= clip.y);
		assert!(button.rect.y + button.rect.h <= clip.y + clip.h);
	}
}

#[test]
fn tabbing_marks_the_row_keyboard_focus_lands_on() {
	let mut ui = crate::test_support::shaper();
	let drawer = rect(800.0, 600.0, TOP);
	let entries = [entry(1, "One"), entry(1, "Two"), entry(1, "Three")];
	let mut interaction = InteractionState::default();
	assert!(interaction.toggle_outline(entries.len(), Some(0)));
	// Tab walks from the toolbar toggle onto the second entry row.
	let buttons = [
		Command::Document(DocumentCommand::Outline),
		Command::Document(DocumentCommand::OutlineGoto(0)),
		Command::Document(DocumentCommand::OutlineGoto(1)),
		Command::Document(DocumentCommand::OutlineGoto(2)),
	];
	interaction.widgets.focus =
		Some(Command::Document(DocumentCommand::Outline).widget_id());
	interaction
		.tab_focus(&crate::app::widgets::command_layout(&buttons), false);
	assert_eq!(
		interaction
			.tab_focus(&crate::app::widgets::command_layout(&buttons), false),
		Some(Command::Document(DocumentCommand::OutlineGoto(1)))
	);
	// The frame marks exactly the row that took the focus.
	let draws = draw(
		&mut ui,
		&drawn(&interaction),
		&entries,
		&OutlineTree::default(),
		None,
		drawer,
		Lang::En,
		Some(false),
	);
	let (list, body) = clipped(&draws);
	let marked: Vec<Rect> = body
		.iter()
		.filter_map(|draw| match draw {
			Draw::Rect(rect, Paint::Styled(Condition::Button, C::Accent)) => {
				Some(*rect)
			}
			_ => None,
		})
		.collect();
	assert_eq!(marked.len(), 1, "exactly one row carries the marker");
	let row = row_rect(list, 1, interaction.overlays.outline.scroll_offset());
	assert_eq!((marked[0].x, marked[0].y), (row.x, row.y + 3.0));
}

#[test]
fn a_long_outline_only_offers_its_visible_rows() {
	let drawer = rect(800.0, 600.0, TOP);
	let entries: Vec<OutlineEntry> = (0..1000)
		.map(|i| entry(1, &format!("Heading {i}")))
		.collect();
	let rows =
		buttons(drawer, &entries, &OutlineTree::default(), 0.0, Lang::En);
	assert!(!rows.is_empty());
	assert!(rows.len() < 30, "only the visible rows are clickable");
	let list = viewport(drawer);
	let max = max_scroll(drawer, entries.len());
	assert!(max > 0.0);
	let bottom =
		buttons(drawer, &entries, &OutlineTree::default(), max, Lang::En);
	assert_eq!(
		bottom.last().map(|b| b.action),
		Some(Command::Document(DocumentCommand::OutlineGoto(
			entries.len() - 1
		)))
	);
	for button in bottom {
		assert!(list.intersect(button.rect).is_some());
	}
}

#[test]
fn row_hit_targets_stop_at_the_list_viewport() {
	let drawer = rect(800.0, 600.0, TOP);
	let entries: Vec<_> = (0..100).map(|_| entry(1, "Heading")).collect();
	let list = viewport(drawer);
	// Half a row is scrolled away, so the first row is only partly visible and
	// the extra row below the list must be dropped; buttons match what is drawn.
	let scroll = ROW / 2.0;
	let rows =
		buttons(drawer, &entries, &OutlineTree::default(), scroll, Lang::En);
	assert!(!rows.is_empty());
	for button in &rows {
		let hit = list
			.intersect(button.rect)
			.expect("a row button is inside the list");
		assert_eq!(
			(hit.x, hit.y, hit.w, hit.h),
			(button.rect.x, button.rect.y, button.rect.w, button.rect.h),
			"a row button is already clipped to the list"
		);
	}
	// The Contents header above the list is not a row.
	assert!(
		!rows
			.iter()
			.any(|b| b.rect.contains(list.x + 5.0, list.y - 1.0)),
		"the header must not activate a row"
	);
	// Nor is the strip just below the list.
	assert!(
		!rows
			.iter()
			.any(|b| b.rect.contains(list.x + 5.0, list.y + list.h + 1.0)),
		"nothing below the list must activate a row"
	);
	// The half-visible first row is still clickable where it is drawn.
	assert_eq!(
		rows[0].action,
		Command::Document(DocumentCommand::OutlineGoto(0))
	);
	assert!(rows[0].rect.contains(list.x + 5.0, list.y + 1.0));
	assert_eq!(rows[0].rect.y, list.y);
	assert!((rows[0].rect.h - scroll).abs() < 0.01);
}

#[test]
fn a_shorter_document_pulls_the_drawer_back_into_range() {
	let drawer = rect(800.0, 600.0, TOP);
	let list = viewport(drawer);
	let long = 1000;
	let mut interaction = InteractionState::default();
	assert!(interaction.toggle_outline(long, Some(0)));
	// The drawer was scrolled to the bottom of a long outline.
	*interaction.overlays.outline.scroll_mut() =
		max_scroll(drawer, long).into();
	interaction.overlays.outline.select(Some(long - 1));
	// A reload drops most headings, so the old offsets no longer fit.
	let short = 100;
	normalize(drawer, &(0..short).collect::<Vec<_>>(), &mut interaction);
	assert_eq!(
		interaction.overlays.outline.scroll_offset(),
		max_scroll(drawer, short)
	);
	let rows = buttons(
		drawer,
		&vec![entry(1, "Heading"); short],
		&OutlineTree::default(),
		interaction.overlays.outline.scroll_offset(),
		Lang::En,
	);
	assert!(!rows.is_empty(), "the shorter outline still shows rows");
	let selected = interaction.overlays.outline.selection().unwrap();
	assert!(
		rows.iter().any(|b| b.action
			== Command::Document(DocumentCommand::OutlineGoto(selected))),
		"the selection is a visible row"
	);
	// A document short enough to fit whole shows every row and scrolls back.
	let tiny = 4;
	normalize(drawer, &(0..tiny).collect::<Vec<_>>(), &mut interaction);
	assert_eq!(interaction.overlays.outline.scroll_offset(), 0.0);
	assert!(interaction.overlays.outline.selection().unwrap() < tiny);
	assert_eq!(visible(list, tiny, 0.0).len(), tiny);
	// A headingless document has nothing to select.
	normalize(drawer, &[], &mut interaction);
	assert_eq!(interaction.overlays.outline.selection(), None);
	assert_eq!(interaction.overlays.outline.scroll_offset(), 0.0);
}

#[test]
fn the_empty_outline_draws_a_short_empty_state() {
	let mut ui = crate::test_support::shaper();
	let drawer = rect(800.0, 600.0, TOP);
	let draws = draw(
		&mut ui,
		&drawn(&InteractionState::default()),
		&[],
		&OutlineTree::default(),
		None,
		drawer,
		Lang::En,
		Some(false),
	);
	assert!(
		buttons(drawer, &[], &OutlineTree::default(), 0.0, Lang::En).is_empty()
	);
	assert!(
		!draws
			.iter()
			.any(|draw| matches!(draw, Draw::Clipped { .. })),
		"there are no rows to clip"
	);
	let list = viewport(drawer);
	assert!(
		glyphs(&draws)
			.iter()
			.any(|(_, y)| *y >= list.y && *y <= list.y + ROW),
		"the empty state is written in the list area"
	);
}

#[test]
fn revealing_an_entry_scrolls_it_into_the_list() {
	let drawer = rect(800.0, 600.0, TOP);
	let entries = 100;
	let list = viewport(drawer);
	let max = max_scroll(drawer, entries);
	// An entry above the list pulls it up to the top of the viewport.
	assert_eq!(reveal(drawer, entries, 300.0, 2), 2.0 * ROW);
	// An entry below the list brings its bottom edge into view.
	let bottom = reveal(drawer, entries, 0.0, 40);
	assert!((bottom - (41.0 * ROW - list.h)).abs() < 0.01);
	// An entry already visible leaves the offset alone.
	assert_eq!(reveal(drawer, entries, 0.0, 1), 0.0);
	assert!(reveal(drawer, entries, max, entries - 1) <= max);
}

#[test]
fn the_wheel_over_the_list_scrolls_it_and_not_the_document() {
	let drawer = rect(800.0, 600.0, TOP);
	let mut interaction = InteractionState::default();
	assert!(interaction.toggle_outline(50, Some(0)));
	let max = max_scroll(drawer, 50);
	assert!(max > 0.0);
	// A point over the drawer routes to the list, which moves by the wheel.
	let over = (drawer.x + 10.0, drawer.y + 60.0);
	assert!(drawer.contains(over.0, over.1));
	interaction.scroll_outline(42.0, max);
	assert_eq!(interaction.overlays.outline.scroll_offset(), 42.0);
	// A point beside it does not, so the document keeps its own scroll.
	let beside = (drawer.x - 10.0, drawer.y + 60.0);
	assert!(!drawer.contains(beside.0, beside.1));
	assert_eq!(interaction.overlays.outline.scroll_offset(), 42.0);
}

#[test]
fn collapsed_outline_keeps_drawing_hits_and_navigation_in_sync() {
	let entries = markview_commonmark::parse(
		"# Parent\n### Child\n##### Grandchild\n## Sibling\n# Next\n",
	)
	.outline();
	let mut tree = OutlineTree::default();
	tree.toggle(1);
	tree.toggle(0);
	assert_eq!(tree.rows(&entries), [0, 4]);
	tree.toggle(0);
	assert_eq!(tree.rows(&entries), [0, 1, 3, 4]);
	let drawer = rect(800.0, 600.0, TOP);
	let buttons = buttons(drawer, &entries, &tree, 0.0, Lang::En);
	assert_eq!(
		buttons.iter().map(|b| b.action).collect::<Vec<_>>(),
		[
			Command::Document(DocumentCommand::OutlineToggle(0)),
			Command::Document(DocumentCommand::OutlineGoto(0)),
			Command::Document(DocumentCommand::OutlineToggle(1)),
			Command::Document(DocumentCommand::OutlineGoto(1)),
			Command::Document(DocumentCommand::OutlineGoto(3)),
			Command::Document(DocumentCommand::OutlineGoto(4)),
		]
	);
	assert!(buttons[0].rect.x + buttons[0].rect.w <= buttons[1].rect.x);
	let mut interaction = InteractionState {
		widgets: markview_ui_core::Interaction {
			focus: Some(
				Command::Document(DocumentCommand::OutlineGoto(2)).widget_id(),
			),
			..Default::default()
		},
		..Default::default()
	};
	interaction.overlays.outline.set_open(true);
	interaction.overlays.outline.select(Some(2));
	*interaction.overlays.outline.scroll_mut() = 900.0.into();
	let rows = tree.rows(&entries);
	normalize(drawer, &rows, &mut interaction);
	assert_eq!(interaction.overlays.outline.selection(), Some(1));
	assert_eq!(
		interaction.widgets.focus,
		Some(Command::Document(DocumentCommand::OutlineGoto(1)).widget_id())
	);
	assert_eq!(interaction.overlays.outline.scroll_offset(), 0.0);
	assert!(interaction.move_outline(1, &rows));
	assert_eq!(
		interaction.enter_action(
			buttons
				.iter()
				.filter(|b| b.enabled)
				.map(|b| (b.id, b.action))
		),
		Some(Command::Document(DocumentCommand::OutlineGoto(3)))
	);
	assert!(interaction.move_outline(-1, &rows));
	assert_eq!(interaction.overlays.outline.selection(), Some(1));
	let mut ui = crate::test_support::shaper();
	let draws = draw(
		&mut ui,
		&drawn(&interaction),
		&entries,
		&tree,
		Some(2),
		drawer,
		Lang::En,
		Some(false),
	);
	let (_, body) = clipped(&draws);
	let arrows: Vec<_> = body
		.iter()
		.filter_map(|draw| match draw {
			Draw::Polygon { center, points, .. } => Some((center, points)),
			_ => None,
		})
		.collect();
	assert_eq!(arrows.len(), 2);
	assert_eq!(arrows[0].1[2], [0.0, 2.5]);
	assert_eq!(arrows[1].1[1], [2.5, 0.0]);
	let active: Vec<_> = body
		.iter()
		.filter_map(|draw| match draw {
			Draw::Rect(
				rect,
				Paint::Styled(Condition::Button, C::ActiveBackground),
			) => Some(rect.y),
			_ => None,
		})
		.collect();
	assert_eq!(active, [row_rect(viewport(drawer), 1, 0.0).y]);
	tree.toggle(1);
	assert_eq!(tree.rows(&entries), [0, 1, 2, 3, 4]);
}

#[test]
fn bulk_controls_draw_in_the_header_and_collapse_every_level() {
	let drawer = rect(800.0, 600.0, TOP);
	let entries = markview_commonmark::parse(
		"# Parent\n### Child\n##### Grandchild\n## Sibling\n# Next\n",
	)
	.outline();
	let controls = header_buttons(drawer, Lang::En, Some(false), false);
	assert_eq!(
		controls[2].action,
		Command::Document(DocumentCommand::OutlineExpandAll)
	);
	assert_eq!(
		controls[3].action,
		Command::Document(DocumentCommand::OutlineCollapseAll)
	);
	assert!(controls[2].rect.x + controls[2].rect.w < controls[3].rect.x);
	assert_eq!(
		controls[4].rect.x + controls[4].rect.w,
		drawer.x + drawer.w - INSET
	);
	let mut interaction = InteractionState {
		widgets: markview_ui_core::Interaction {
			focus: Some(
				Command::Document(DocumentCommand::OutlineGoto(2)).widget_id(),
			),
			..Default::default()
		},
		..Default::default()
	};
	interaction.overlays.outline.set_open(true);
	interaction.overlays.outline.select(Some(2));
	*interaction.overlays.outline.scroll_mut() = 900.0.into();
	let mut tree = OutlineTree::all_collapsed(&entries);
	assert_eq!(tree.rows(&entries), [0, 4]);
	normalize(drawer, &tree.rows(&entries), &mut interaction);
	assert_eq!(interaction.overlays.outline.selection(), Some(0));
	assert_eq!(
		interaction.widgets.focus,
		Some(Command::Document(DocumentCommand::OutlineGoto(0)).widget_id())
	);
	assert_eq!(interaction.overlays.outline.scroll_offset(), 0.0);
	// Reopening a parent leaves its nested sections collapsed.
	tree.toggle(0);
	assert_eq!(tree.rows(&entries), [0, 1, 3, 4]);
	tree = OutlineTree::default();
	assert_eq!(tree.rows(&entries), [0, 1, 2, 3, 4]);
	let mut ui = crate::test_support::shaper();
	let draws = draw(
		&mut ui,
		&drawn(&interaction),
		&entries,
		&tree,
		None,
		drawer,
		Lang::En,
		Some(false),
	);
	let icons: Vec<_> = draws
		.iter()
		.filter_map(|draw| match draw {
			Draw::Icon { x, y, size, .. } => Some((*x, *y, *size)),
			_ => None,
		})
		.collect();
	assert_eq!(icons.len(), controls.len());
	for (button, (x, y, size)) in controls.iter().zip(icons) {
		assert!(button.icon.is_some());
		assert!(button.rect.contains(x, y));
		assert!(button.rect.contains(x + size, y + size));
		assert!(button.rect.y >= drawer.y);
		assert!(button.rect.y + button.rect.h <= viewport(drawer).y);
		interaction.widgets.focus = Some(button.action.widget_id());
		assert_eq!(
			interaction.enter_action(
				controls
					.iter()
					.filter(|b| b.enabled)
					.map(|b| (b.id, b.action))
			),
			Some(button.action)
		);
	}
	assert!(OutlineTree::all_collapsed(&[]).rows(&[]).is_empty());
}

#[test]
fn the_header_offers_a_desktop_pin_toggle_beside_the_bulk_controls() {
	let drawer = rect(800.0, 600.0, TOP);
	let controls = header_buttons(drawer, Lang::En, Some(true), false);
	assert_eq!(controls.len(), 5);
	let pin = controls
		.iter()
		.find(|b| {
			b.action
				== Command::Settings(
					crate::state::SettingsCommand::OutlinePinned,
				)
		})
		.expect("pin control");
	assert!(pin.active);
	assert_eq!(pin.label, Lang::En.outline_unpin());
	assert!(pin.icon.is_some());
	assert!(controls[3].rect.x + controls[3].rect.w < pin.rect.x);
	assert_eq!(pin.rect.y, controls[0].rect.y);
	assert!(pin.rect.y + pin.rect.h <= viewport(drawer).y);
	let off = header_buttons(drawer, Lang::En, Some(false), false);
	let off_pin = off.iter().find(|b| b.action == pin.action).unwrap();
	assert!(!off_pin.active);
	assert_eq!(off_pin.label, Lang::En.outline_pin());
	assert_eq!(header_buttons(drawer, Lang::ZhHans, None, false).len(), 4);
}

#[test]
fn narrow_headers_keep_both_tabs_and_the_pin_on_the_right() {
	let drawer =
		rect_above(600., 500., TOP, 0., crate::settings::SIDEBAR_WIDTH_MIN);
	for backlinks in [false, true] {
		let buttons =
			header_buttons(drawer, Lang::ZhHans, Some(true), backlinks);
		assert_eq!(buttons.len(), 5);
		assert_eq!(buttons[0].active, !backlinks);
		assert_eq!(buttons[1].active, backlinks);
		assert_eq!(buttons[0].label, Lang::ZhHans.outline_contents());
		assert_eq!(buttons[1].label, Lang::ZhHans.backlinks_title());
		assert_eq!(buttons[4].label, Lang::ZhHans.outline_unpin());
		for pair in buttons.windows(2) {
			assert!(pair[0].rect.x + pair[0].rect.w <= pair[1].rect.x);
		}
		for b in buttons {
			assert!(
				b.icon.is_some()
					&& drawer.contains(b.rect.x, b.rect.y)
					&& b.rect.x + b.rect.w <= drawer.x + drawer.w
			);
		}
	}
}
