//! Shared document info header and table of contents.
//!
//! Geometry here owns painting and hit testing alike: the row a press finds is
//! the row the frame drew. The drawer is an overlay, not a panel, so the
//! document behind it keeps its scroll position and its selection.
use super::super::Button;
use super::components;
use crate::state::DocumentCommand;
use crate::{
	lang::Lang,
	layout::{Draw, Paint, Rect, TextShaper},
	state::{Command, InteractionState, OutlineTree, Row},
};
use markview_document::OutlineEntry;
use markview_layout::style::{ColorField as C, Condition};

/// The drawer's width, flush with the right window edge.
#[cfg(test)]
pub(in crate::app) const WIDTH: f32 = 300.0;
/// The title band above the entry list.
pub(super) const HEADER: f32 = 40.0;
/// One entry row.
const ROW: f32 = 26.0;
/// Inset of a first-level entry from the drawer's left edge.
const INSET: f32 = 14.0;
/// Extra indent for each heading level below the first.
const LEVEL_INDENT: f32 = 12.0;
const SIZE: f32 = 13.0;
const DISCLOSURE: f32 = 18.0;
const HEADER_BUTTON: f32 = 28.0;
const HEADER_GAP: f32 = 4.0;

pub(super) fn header_buttons(
	drawer: Rect,
	lang: Lang,
	pin: Option<bool>,
	backlinks: bool,
) -> Vec<Button> {
	use super::icons;
	use crate::state::SettingsCommand;
	let count = 4. + f32::from(pin.is_some());
	let gap = HEADER_GAP.min(drawer.w / count / 8.);
	let side = HEADER_BUTTON.min((drawer.w - 6. * gap) / count);
	let inset = INSET.min((drawer.w - side * count - (count - 1.) * gap) / 2.);
	let mut buttons = Vec::with_capacity(count as usize);
	let mut add = |index: f32, label: &'static str, action, icon, active| {
		let x = if index < 2. {
			drawer.x + inset + index * (side + gap)
		} else {
			drawer.x + drawer.w
				- inset
				- side
				- (count - index - 1.) * (side + gap)
		};
		let mut b = components::button(
			label,
			action,
			Rect {
				x,
				y: drawer.y + (HEADER - side) / 2.,
				w: side,
				h: side,
			},
		);
		b.icon = Some(icon);
		b.kind = components::ButtonKind::Quiet;
		b.active = active;
		buttons.push(b);
	};
	add(
		0.,
		lang.outline_contents(),
		Command::Document(DocumentCommand::OutlineTab),
		icons::OUTLINE,
		!backlinks,
	);
	add(
		1.,
		lang.backlinks_title(),
		Command::Document(DocumentCommand::BacklinksTab),
		icons::BACKLINKS,
		backlinks,
	);
	add(
		2.,
		lang.outline_expand_all(),
		Command::Document(DocumentCommand::OutlineExpandAll),
		icons::EXPAND_ALL,
		false,
	);
	add(
		3.,
		lang.outline_collapse_all(),
		Command::Document(DocumentCommand::OutlineCollapseAll),
		icons::COLLAPSE_ALL,
		false,
	);
	if let Some(pinned) = pin {
		add(
			4.,
			if pinned {
				lang.outline_unpin()
			} else {
				lang.outline_pin()
			},
			Command::Settings(SettingsCommand::OutlinePinned),
			icons::PIN,
			pinned,
		);
	}
	buttons
}

pub(super) fn frame(
	ui: &mut TextShaper,
	interaction: &crate::app::widgets::Drawn<'_>,
	drawer: Rect,
	lang: Lang,
	pin: Option<bool>,
	backlinks: bool,
) -> Vec<Draw> {
	components::appearance(ui);
	let mut out = vec![
		Draw::Rect(drawer, Paint::Styled(Condition::Panel, C::Background)),
		Draw::Rect(
			Rect { w: 1., ..drawer },
			Paint::Styled(Condition::Panel, C::BorderColor),
		),
	];
	for button in header_buttons(drawer, lang, pin, backlinks) {
		if button.active
			&& matches!(
				button.action,
				Command::Document(
					DocumentCommand::OutlineTab | DocumentCommand::BacklinksTab
				)
			) {
			out.push(Draw::Rect(
				Rect {
					x: button.rect.x,
					y: drawer.y + HEADER - 2.,
					w: button.rect.w,
					h: 2.,
				},
				Paint::Styled(Condition::Button, C::Accent),
			));
		}
		out.extend(components::draw_button(ui, interaction, &button, true));
	}
	out
}

/// The drawer's rectangle, from `top` down to just above the footer.
#[cfg(test)]
pub(in crate::app) fn rect(width: f32, height: f32, top: f32) -> Rect {
	rect_above(width, height, top, super::super::BOTTOM, WIDTH)
}

pub(in crate::app) fn rect_above(
	width: f32,
	height: f32,
	top: f32,
	bottom: f32,
	preferred_width: f32,
) -> Rect {
	let w = preferred_width.min(width);
	Rect {
		x: width - w,
		y: top,
		w,
		h: (height - top - bottom).max(0.0),
	}
}

/// The entry list below the title.
fn viewport(drawer: Rect) -> Rect {
	Rect {
		x: drawer.x,
		y: drawer.y + HEADER,
		w: drawer.w,
		h: (drawer.h - HEADER).max(0.0),
	}
}

/// How far the entry list may scroll.
pub(in crate::app) fn max_scroll(drawer: Rect, entries: usize) -> f32 {
	(entries as f32 * ROW - viewport(drawer).h).max(0.0)
}

/// The row one entry occupies at `scroll`, in window coordinates.
#[cfg(test)]
fn row_rect(list: Rect, index: usize, scroll: f32) -> Rect {
	slot_rect(list, index as f32, scroll)
}

/// A fractional row slot while the list expands or collapses.
fn slot_rect(list: Rect, slot: f32, scroll: f32) -> Rect {
	Rect {
		x: list.x,
		y: list.y + slot * ROW - scroll,
		w: list.w,
		h: ROW,
	}
}

fn band_rect(list: Rect, row: Row, scroll: f32) -> Rect {
	let mut rect = slot_rect(list, row.slot, scroll);
	rect.h *= row.band;
	rect
}

/// The entries intersecting the list viewport at `scroll`.
#[cfg(test)]
fn visible(list: Rect, entries: usize, scroll: f32) -> std::ops::Range<usize> {
	if entries == 0 || list.h <= 0.0 {
		return 0..0;
	}
	let first = (scroll / ROW).floor().max(0.0) as usize;
	let last = ((((scroll + list.h) / ROW).ceil() as usize) + 1).min(entries);
	first.min(entries)..last
}

/// The scroll offset that brings `index` inside the list.
pub(in crate::app) fn reveal(
	drawer: Rect,
	entries: usize,
	scroll: f32,
	index: usize,
) -> f32 {
	let list = viewport(drawer);
	let top = index as f32 * ROW;
	let max = max_scroll(drawer, entries);
	if top < scroll {
		top.clamp(0.0, max)
	} else if top + ROW > scroll + list.h {
		(top + ROW - list.h).clamp(0.0, max)
	} else {
		scroll.clamp(0.0, max)
	}
}

/// The disclosure target before clipping to the list viewport.
fn disclosure_rect(row: Rect, level: u8) -> Rect {
	Rect {
		x: row.x + INSET + f32::from(level.saturating_sub(1)) * LEVEL_INDENT,
		w: DISCLOSURE,
		..row
	}
}

/// The clickable entry rows, already clipped to the list viewport.
#[cfg(test)]
pub(super) fn buttons(
	drawer: Rect,
	entries: &[OutlineEntry],
	tree: &OutlineTree,
	scroll: f32,
	lang: Lang,
) -> Vec<Button> {
	let rows = Row::sequential(&tree.rows(entries));
	buttons_with_rows(drawer, entries, tree, &rows, scroll, lang)
}

pub(super) fn buttons_with_rows(
	drawer: Rect,
	entries: &[OutlineEntry],
	tree: &OutlineTree,
	rows: &[Row],
	scroll: f32,
	lang: Lang,
) -> Vec<Button> {
	let list = viewport(drawer);
	let mut buttons = Vec::new();
	for row in rows {
		let index = row.index;
		let rect = band_rect(list, *row, scroll);
		if rect.h <= 0.0 || rect.intersect(list).is_none() {
			continue;
		}
		let disclosure = disclosure_rect(rect, entries[index].level);
		let mut heading = rect;
		if OutlineTree::has_children(entries, index) {
			if let Some(rect) = disclosure.intersect(list) {
				let mut button = components::button(
					if tree.is_collapsed(index) {
						lang.outline_expand()
					} else {
						lang.outline_collapse()
					},
					Command::Document(DocumentCommand::OutlineToggle(index)),
					rect,
				);
				button.kind = components::ButtonKind::Quiet;
				buttons.push(button);
			}
			heading.x = disclosure.x + disclosure.w;
			heading.w = (rect.x + rect.w - heading.x).max(0.0);
		}
		if let Some(rect) = heading.intersect(list) {
			let mut button = components::button(
				lang.outline_heading(),
				Command::Document(DocumentCommand::OutlineGoto(index)),
				rect,
			);
			button.kind = components::ButtonKind::Quiet;
			buttons.push(button);
		}
	}
	buttons
}

/// Puts the drawer's scroll and selection back inside the entries it shows.
///
/// Switching to a shorter document, or a reload that drops headings, leaves
/// the old offsets behind; a resize changes how much of the list fits. Left
/// alone, the visible range can be empty while headings exist, and Enter can
/// address a row that is gone.
pub(in crate::app) fn normalize(
	drawer: Rect,
	rows: &[usize],
	interaction: &mut InteractionState,
) {
	let max = max_scroll(drawer, rows.len());
	interaction.overlays.outline.normalize(rows, max);
	if interaction.widgets.focus.is_some_and(|id| {
		(id.scope
			== Command::Document(DocumentCommand::OutlineGoto(0))
				.widget_id()
				.scope
			|| id.scope
				== Command::Document(DocumentCommand::OutlineToggle(0))
					.widget_id()
					.scope)
			&& !rows.iter().any(|index| {
				id == Command::Document(DocumentCommand::OutlineGoto(*index))
					.widget_id()
					|| id
						== Command::Document(DocumentCommand::OutlineToggle(
							*index,
						))
						.widget_id()
			})
	}) {
		interaction.widgets.focus = interaction
			.overlays
			.outline
			.selection()
			.map(|row| Command::Document(DocumentCommand::OutlineGoto(row)))
			.map(Command::widget_id);
	}
}

/// Draws the drawer: its frame, the title, and the entries currently visible.
///
/// `current` is the entry holding the reading position; it is filled with the
/// button condition's active background. The keyboard selection gets an accent
/// bar, so the two never have to be confused.
#[cfg(test)]
#[expect(
	clippy::too_many_arguments,
	reason = "one argument per borrowed outline paint input plus the desktop pin state"
)]
pub(super) fn draw(
	ui: &mut TextShaper,
	interaction: &crate::app::widgets::Drawn<'_>,
	entries: &[OutlineEntry],
	tree: &OutlineTree,
	current: Option<usize>,
	drawer: Rect,
	lang: Lang,
	pin: Option<bool>,
) -> Vec<Draw> {
	let rows = Row::sequential(&tree.rows(entries));
	draw_with_rows(
		ui,
		interaction,
		Body {
			entries,
			tree,
			rows: &rows,
		},
		current,
		drawer,
		lang,
		pin,
	)
}

pub(super) struct Body<'a> {
	pub entries: &'a [OutlineEntry],
	pub tree: &'a OutlineTree,
	pub rows: &'a [Row],
}

pub(super) fn draw_with_rows(
	ui: &mut TextShaper,
	interaction: &crate::app::widgets::Drawn<'_>,
	body: Body<'_>,
	current: Option<usize>,
	drawer: Rect,
	lang: Lang,
	pin: Option<bool>,
) -> Vec<Draw> {
	let Body {
		entries,
		tree,
		rows,
	} = body;
	let list = viewport(drawer);
	let mut out = frame(ui, interaction, drawer, lang, pin, false);
	if entries.is_empty() {
		out.extend(components::label(
			ui,
			lang.outline_empty(),
			12.0,
			Rect {
				x: drawer.x + INSET,
				y: list.y + 8.0,
				w: (drawer.w - 2.0 * INSET).max(0.0),
				h: ROW,
			},
			C::Muted,
		));
		return out;
	}
	let mut body = Vec::new();
	let scroll = interaction.overlays.outline.scroll_offset();
	let current = current.and_then(|index| {
		tree.rows(entries)
			.into_iter()
			.take_while(|row| *row <= index)
			.last()
	});
	for row in rows {
		let index = row.index;
		let rect = slot_rect(list, row.slot, scroll);
		if !rect.intersect(list).is_some_and(|_| row.band > 0.0) {
			continue;
		}
		let entry = &entries[index];
		let hovered = rect.contains(
			interaction.pointer.cursor().0,
			interaction.pointer.cursor().1,
		);
		let pressed = hovered
			&& interaction.widgets.captured
				== Some(
					Command::Document(DocumentCommand::OutlineGoto(index))
						.widget_id(),
				);
		let active = current == Some(index);
		let mut draws = Vec::new();
		if active {
			draws.push(Draw::Rect(
				rect,
				Paint::Styled(Condition::Button, C::ActiveBackground),
			));
		} else if pressed || hovered {
			draws.push(Draw::Rect(
				rect,
				Paint::Styled(Condition::Button, C::HoverBackground),
			));
		}
		if interaction.overlays.outline.selection() == Some(index) {
			draws.push(Draw::Rect(
				Rect {
					x: rect.x,
					y: rect.y + 3.0,
					w: 2.0,
					h: rect.h - 6.0,
				},
				Paint::Styled(Condition::Button, C::Accent),
			));
		}
		let indent = INSET
			+ f32::from(entry.level.saturating_sub(1)) * LEVEL_INDENT
			+ DISCLOSURE;
		if OutlineTree::has_children(entries, index) {
			let disclosure = disclosure_rect(rect, entry.level);
			draws.push(Draw::Polygon {
				center: [
					disclosure.x + DISCLOSURE / 2.0,
					disclosure.y + ROW / 2.0,
				],
				points: if tree.is_collapsed(index) {
					[[-2.5, -4.0], [2.5, 0.0], [-2.5, 4.0]].into()
				} else {
					[[-4.0, -2.5], [4.0, -2.5], [0.0, 2.5]].into()
				},
				paint: Paint::Styled(Condition::Panel, C::Muted),
			});
		}
		let text =
			ui.fit(&entry.text, SIZE, (rect.w - indent - INSET).max(0.0));
		draws.extend(ui.label(
			&text,
			SIZE,
			rect.x + indent,
			rect.y + ROW / 2.0 + 4.5,
			Paint::Styled(
				Condition::Panel,
				if active { C::Color } else { C::Muted },
			),
		));
		if row.band >= 0.999 {
			body.extend(draws);
		} else if let Some(rect) = band_rect(list, *row, scroll).intersect(list)
		{
			body.push(Draw::Clipped { rect, draws });
		}
	}
	out.push(Draw::Clipped {
		rect: list,
		draws: body,
	});
	out
}

#[cfg(test)]
#[path = "outline_tests.rs"]
mod tests;
