//! The document info drawer model and the application’s
//! commands and pointer routing around the chrome's geometry.
//!
//! `Model` owns the drawer's open flag, list offset, keyboard selection and
//! slide animation. The interaction state routes to it through
//! `InteractionState.overlays`; `chrome::outline` paints and hit-tests it.
//!
//! The drawer is not a panel: opening it leaves `interaction.panel_open()`
//! false, so the document keeps scrolling, selecting and following links; only
//! the wheel over the drawer, the entry rows, and Up/Down while it is open are
//! routed to the list. A panel or a confirmation opened over it owns input
//! first, and `outline_owns_input` makes every drawer path stand down.
use super::App;
use crate::layout::Rect;
use crate::settings::Setting;
use crate::state::DocumentCommand;
use crate::state::{
	Command, DrawerAnimation, InteractionState, OutlineTree, Row, RowSlide,
};
use markview_interaction::ScrollSurface;
use markview_ui_core::{Component, Invalidation, Update};
use std::time::Instant;

/// The drawer's own state: whether it is open, its list offset, the entry its
/// keyboard selection is on and its slide animation.
///
/// The drawer remembers its scroll and selection while closed, so reopening it
/// shows the rows the reader was last looking at. Geometry stays with the
/// chrome that paints and hit-tests the drawer; the host passes in the numbers
/// each transition needs.
#[derive(Default)]
pub(crate) struct Model {
	open: bool,
	scroll: ScrollSurface,
	pub(super) backlink_scroll: ScrollSurface,
	backlinks: bool,
	selection: Option<usize>,
	animation: Option<DrawerAnimation>,
	pin_animation: Option<DrawerAnimation>,
	rows: RowSlide,
	content: Option<u64>,
}

/// The drawer's control-flow transitions.
pub(crate) enum Message {
	/// Open or close on the heading at the reading position. `entries` and
	/// `current` seed the selection only when the drawer remembers none.
	Toggle {
		entries: usize,
		current: Option<usize>,
	},
	Close,
	/// Move the keyboard selection by `delta` rows.
	Move {
		delta: isize,
		rows: Vec<usize>,
	},
}

impl Component for Model {
	type Message = Message;
	type Effect = ();
	type View<'a> = &'a Model;
	fn view(&self) -> &Model {
		self
	}
	fn update(&mut self, message: Message) -> Update<()> {
		match message {
			Message::Toggle { entries, current } => {
				self.toggle(entries, current);
			}
			Message::Close => self.close(),
			Message::Move { delta, rows } => {
				self.move_selection(delta, &rows);
			}
		}
		Update::new(Invalidation::Paint)
	}
}

impl Model {
	pub(crate) fn clear_animation(&mut self) {
		self.animation = None;
		self.pin_animation = None;
	}

	pub(crate) fn open(&self) -> bool {
		self.open
	}

	pub(crate) fn selection(&self) -> Option<usize> {
		self.selection
	}

	pub(crate) fn backlinks(&self) -> bool {
		self.backlinks
	}

	pub(super) fn set_backlinks(&mut self, open: bool) {
		self.backlinks = open;
	}

	pub(crate) fn scroll_offset(&self) -> f32 {
		if self.backlinks {
			self.backlink_scroll.offset()
		} else {
			self.scroll.offset()
		}
	}

	#[cfg(test)]
	pub(crate) fn scroll_mut(&mut self) -> &mut ScrollSurface {
		&mut self.scroll
	}

	fn toggle(&mut self, entries: usize, current: Option<usize>) -> bool {
		DrawerAnimation::retarget(&mut self.animation, !self.open, self.open);
		self.open = !self.open;
		if self.open && self.selection.is_none() {
			self.selection = (entries > 0).then_some(current.unwrap_or(0));
		}
		self.open
	}

	fn close(&mut self) {
		DrawerAnimation::retarget(&mut self.animation, false, self.open);
		self.open = false;
	}

	/// Sets openness without touching the scroll, selection or animation, as
	/// a page change that drops the old drawer does.
	pub(crate) fn set_open(&mut self, open: bool) {
		self.open = open;
	}

	pub(crate) fn select(&mut self, index: Option<usize>) {
		self.selection = index;
	}

	fn move_selection(&mut self, delta: isize, rows: &[usize]) {
		if rows.is_empty() {
			self.selection = None;
			return;
		}
		let base = rows
			.iter()
			.position(|index| Some(*index) == self.selection)
			.unwrap_or(0) as isize;
		let next =
			rows[(base + delta).clamp(0, rows.len() as isize - 1) as usize];
		self.selection = Some(next);
	}

	/// Puts the remembered selection back inside the rows the drawer can show
	/// and clamps the offset to the list's new bound.
	pub(crate) fn normalize(&mut self, rows: &[usize], max: f32) {
		self.scroll.set_max(max);
		self.selection = rows
			.iter()
			.copied()
			.take_while(|index| *index <= self.selection.unwrap_or(0))
			.last()
			.or_else(|| rows.first().copied());
	}

	/// Brings one entry row into the drawer's own viewport.
	pub(crate) fn reveal_row(
		&mut self,
		drawer: Rect,
		rows: &[usize],
		index: usize,
	) {
		let Some(row) = rows.iter().position(|entry| *entry == index) else {
			return;
		};
		let max = super::chrome::outline::max_scroll(drawer, rows.len());
		self.scroll.set_max(max);
		self.scroll.jump_to(super::chrome::outline::reveal(
			drawer,
			rows.len(),
			self.scroll.offset(),
			row,
		));
	}

	pub(crate) fn scroll_by(&mut self, delta: f32, max: f32) {
		self.scroll.set_max(max);
		self.scroll.pan_by(delta);
	}

	pub(crate) fn wheel(
		&mut self,
		request: markview_interaction::ScrollRequest,
		max: f32,
	) {
		self.scroll.set_max(max);
		self.scroll.apply(request);
	}

	pub(crate) fn cancel_scroll(&mut self) {
		self.scroll.cancel();
		self.backlink_scroll.cancel();
	}

	/// The drawer's slide reveal at `now`.
	pub(crate) fn reveal(&self, now: Instant) -> f32 {
		DrawerAnimation::reveal(&self.animation, self.open, now)
	}

	pub(super) fn chrome_inset(
		&self,
		width: f32,
		folder: f32,
		drawer: f32,
		phone: bool,
		pinned: bool,
		now: Instant,
	) -> f32 {
		let pin = DrawerAnimation::reveal(&self.pin_animation, pinned, now);
		reserved_width(width, folder, drawer, phone, true, true)
			* pin
			* self.reveal(now)
	}
	pub(crate) fn animating(&self) -> bool {
		self.animation.is_some()
			|| self.pin_animation.is_some()
			|| self.rows.animating()
	}

	pub(crate) fn advance_animation(&mut self, now: Instant) {
		for animation in [&mut self.animation, &mut self.pin_animation] {
			if animation.as_ref().is_some_and(|a| a.is_finished(now)) {
				*animation = None;
			}
		}
		self.rows.advance(now);
	}

	pub(crate) fn retarget_rows(
		&mut self,
		from: &[usize],
		to: &[usize],
		now: Instant,
	) {
		self.rows.retarget(from, to, now);
	}

	/// Drops row motion when the document changes while the drawer closes.
	pub(crate) fn settle_content(&mut self, content: u64) {
		if self.content != Some(content) {
			self.content = Some(content);
			self.rows.reset(&[]);
		}
	}

	/// Snaps rows to a document that was replaced rather than toggled.
	pub(crate) fn settle_rows(
		&mut self,
		content: u64,
		rows: &[usize],
		now: Instant,
	) {
		if self.content != Some(content) {
			self.content = Some(content);
			self.rows.reset(rows);
		} else if !self.rows.animating()
			&& self.rows.animated(rows, now).is_none()
		{
			self.rows.reset(rows);
		}
	}

	pub(crate) fn rows(&self, current: &[usize], now: Instant) -> Vec<Row> {
		self.rows
			.animated(current, now)
			.unwrap_or_else(|| Row::sequential(current))
	}

	#[cfg(test)]
	pub(crate) fn freeze_rows(&mut self, elapsed: std::time::Duration) {
		self.rows.freeze(elapsed);
	}
}

/// The reading column kept beside a docked pinned outline.
pub(super) const MIN_READING_WIDTH: f32 = 440.0;

/// Whether desktop pinning may apply in this layout.
pub(in crate::app) fn pin_supported(phone: bool) -> bool {
	!phone && !markview_platform::touch_layout()
}

/// The width a pinned, visible outline reserves in the document area.
pub(in crate::app) fn reserved_width(
	window_width: f32,
	folder_inset: f32,
	outline_width: f32,
	phone: bool,
	pinned: bool,
	open: bool,
) -> f32 {
	if !pinned || !open || !pin_supported(phone) {
		return 0.0;
	}
	let available = (window_width - folder_inset).max(0.0);
	let width = outline_width.min(available);
	if width <= 0.0 || available - width < MIN_READING_WIDTH {
		0.0
	} else {
		width
	}
}

/// Whether the drawer claims a pointer position.
///
/// A panel or a confirmation draws over the drawer and owns input first, so
/// the drawer stands down while either is present: the panel's scrollbar drag
/// and its outside-click dismissal must still answer where the two overlap.
pub(super) fn claims_pointer(
	interaction: &InteractionState,
	drawer: Rect,
	x: f32,
	y: f32,
) -> bool {
	interaction.outline_owns_input() && drawer.contains(x, y)
}

impl<P: super::SendEvent> App<P> {
	/// Whether desktop pinning is in force for this window.
	pub(super) fn outline_pinned(&self) -> bool {
		pin_supported(self.tab_strip.phone)
			&& self.preferences.values.outline_pinned
	}

	/// Whether a pinned outline is currently docked and reserving width.
	pub(super) fn outline_pinned_docked(&self) -> bool {
		self.outline_inset() > 0.0
	}

	/// The width the pinned outline reserves from the document area.
	pub(super) fn outline_inset(&self) -> f32 {
		let (width, _, _) = self.dimensions();
		reserved_width(
			width,
			self.folder_inset(),
			self.preferences.values.outline_width,
			self.tab_strip.phone,
			self.preferences.values.outline_pinned,
			self.interaction.overlays.outline.open(),
		)
	}

	pub(super) fn outline_reveal(&self) -> f32 {
		self.interaction.overlays.outline.reveal(self.frame_now())
	}

	/// The animated inset used for painting and hit testing.
	pub(super) fn outline_chrome_inset(&self) -> f32 {
		self.interaction.overlays.outline.chrome_inset(
			self.dimensions().0,
			self.folder_inset(),
			self.preferences.values.outline_width,
			self.tab_strip.phone,
			self.outline_pinned(),
			self.frame_now(),
		)
	}

	pub(super) fn set_outline_collapsed(&mut self, collapsed: bool) {
		if self.interaction.overlays.outline.backlinks() {
			self.set_backlinks_collapsed(collapsed);
			return;
		}

		self.ensure_outline();
		let before = self.outline_rows();
		self.readers.session.outline_tree = if collapsed {
			OutlineTree::all_collapsed(self.readers.session.outline_entries())
		} else {
			OutlineTree::default()
		};
		self.interaction.overlays.outline.retarget_rows(
			&before,
			&self.outline_rows(),
			Instant::now(),
		);
		self.ensure_outline();
		if let Some(index) = self.interaction.overlays.outline.selection() {
			self.reveal_outline(index);
		}
		self.redraw();
	}

	fn outline_rows(&self) -> Vec<usize> {
		self.readers
			.session
			.outline_tree
			.rows(self.readers.session.outline_entries())
	}

	pub(super) fn toggle_outline_entry(&mut self, index: usize) {
		self.ensure_outline();
		if !OutlineTree::has_children(
			self.readers.session.outline_entries(),
			index,
		) {
			return;
		}
		let before = self.outline_rows();
		self.readers.session.outline_tree.toggle(index);
		self.interaction.overlays.outline.select(Some(index));
		self.interaction.widgets.focus = Some(
			Command::Document(DocumentCommand::OutlineToggle(index))
				.widget_id(),
		);
		self.interaction.overlays.outline.retarget_rows(
			&before,
			&self.outline_rows(),
			Instant::now(),
		);
		self.ensure_outline();
		self.reveal_outline(index);
		self.redraw();
	}

	/// The drawer's rectangle, matching what the chrome draws.
	pub(super) fn outline_drawer(&self) -> Rect {
		let (width, height, _) = self.dimensions();
		let mut drawer = super::chrome::outline::rect_above(
			width,
			height,
			self.content_top(),
			self.bottom(),
			self.preferences
				.values
				.outline_width
				.min(width - self.folder_inset()),
		);
		drawer.x += drawer.w * (1.0 - self.outline_reveal());
		drawer
	}

	/// Whether the pointer is over the open drawer, with no panel or
	/// confirmation owning input.
	pub(super) fn pointer_in_outline(&self) -> bool {
		claims_pointer(
			&self.interaction,
			self.outline_drawer(),
			self.interaction.pointer.cursor().0,
			self.interaction.pointer.cursor().1,
		)
	}

	/// Builds the session's outline when the drawer may read it, and keeps the
	/// drawer's scroll and selection inside it. While the drawer is closed
	/// this is one branch and no document walk.
	pub(super) fn ensure_outline(&mut self) {
		if self.interaction.overlays.outline.backlinks() {
			self.ensure_backlinks();
			return;
		}
		let content = self.readers.session.accepted_content_id;
		if !self.interaction.overlays.outline.open() {
			self.interaction.overlays.outline.settle_content(content);
			return;
		}
		self.readers.session.ensure_outline();
		let drawer = self.outline_drawer();
		let rows = self.outline_rows();
		self.interaction.overlays.outline.settle_rows(
			content,
			&rows,
			self.frame_now(),
		);
		super::chrome::outline::normalize(drawer, &rows, &mut self.interaction);
	}

	/// Opens the drawer on the reading position's entry.
	pub(super) fn open_outline_at_reading(&mut self) {
		self.readers.session.ensure_outline();
		let entries = self.readers.session.outline_entries().len();
		let rows = self.outline_rows();
		let current =
			self.readers.session.current_outline().and_then(|index| {
				rows.iter().copied().take_while(|row| *row <= index).last()
			});
		self.interaction.toggle_outline(entries, current);
		// A remembered selection may no longer be on screen: a shorter document
		// drops the entry and a collapsed parent hides it. Seed from the
		// reading position so Enter never activates a row the drawer cannot
		// show.
		let remembered = self.interaction.overlays.outline.selection();
		if !remembered.is_some_and(|index| rows.contains(&index)) {
			self.interaction
				.overlays
				.outline
				.select((entries > 0).then_some(current.unwrap_or(0)));
		}
		if let Some(index) = self.interaction.overlays.outline.selection() {
			self.reveal_outline(index);
		}
	}

	/// Records the pinned drawer's visibility and relayouts if its width moved.
	fn finish_outline_visibility(&mut self, before_width: f32) {
		self.remember_outline_visibility();
		if self.options().width != before_width {
			self.request(false);
		}
	}

	/// Saves the pinned outline's visible state without adding a second switch.
	pub(super) fn remember_outline_visibility(&mut self) {
		if !self.outline_pinned() {
			return;
		}
		let visible = self.interaction.overlays.outline.open();
		if self.preferences.values.outline_visible != visible {
			self.preferences.values.outline_visible = visible;
			self.setting_changed(Some(Setting::OutlineVisible));
		}
	}

	/// Matches the drawer to visibility loaded from the settings file.
	pub(super) fn apply_saved_outline_visibility(&mut self) {
		if !self.outline_pinned() {
			return;
		}
		let visible = self.preferences.values.outline_visible;
		if visible && !self.interaction.overlays.outline.open() {
			self.open_outline_at_reading();
		} else if !visible && self.interaction.overlays.outline.open() {
			self.interaction.close_outline();
		}
		self.interaction.overlays.outline.clear_animation();
	}

	/// Applies the desktop pinning preference to the open drawer.
	pub(super) fn sync_outline_pin(&mut self) {
		let pinned = self.outline_pinned();
		if self.interaction.overlays.outline.open() {
			DrawerAnimation::retarget(
				&mut self.interaction.overlays.outline.pin_animation,
				pinned,
				!pinned,
			);
		}
		if pinned && !self.interaction.overlays.outline.open() {
			if self.folder_inset() == 0.0 {
				self.set_folder_open(false);
			}
			self.open_outline_at_reading();
		}

		self.remember_outline_visibility();
		let options = self.options();
		if self.readers.session.requested_options.as_ref() != Some(&options) {
			self.request(false);
		}
		self.redraw();
	}

	pub(super) fn select_outline_page(&mut self, backlinks: bool) {
		self.interaction.overlays.outline.set_backlinks(backlinks);
		if !self.interaction.overlays.outline.open() {
			self.toggle_outline();
			return;
		}
		if self.interaction.widgets.focus_visible {
			self.interaction.widgets.focus = Some(
				Command::Document(if backlinks {
					DocumentCommand::BacklinksTab
				} else {
					DocumentCommand::OutlineTab
				})
				.widget_id(),
			);
		} else {
			self.interaction.widgets.focus = None;
		}
		self.ensure_outline();
		self.redraw();
	}

	/// Toggle the entire drawer, preserving its active page.
	pub(super) fn toggle_outline(&mut self) {
		if self.folder_inset() == 0. {
			self.set_folder_open(false);
		}
		let before_width = self.options().width;
		if self.interaction.overlays.outline.open() {
			self.interaction.close_outline();
		} else if self.interaction.overlays.outline.backlinks() {
			self.interaction.toggle_outline(0, None);
			self.ensure_backlinks();
		} else {
			self.open_outline_at_reading();
		}
		self.finish_outline_visibility(before_width);
		self.redraw();
	}

	/// Pans the drawer's own list by a touch or touchpad stream.
	pub(super) fn scroll_outline(&mut self, delta: f32) {
		if self.interaction.overlays.outline.backlinks() {
			let max = self.backlinks_max_scroll();
			let scroll = &mut self.interaction.overlays.outline.backlink_scroll;
			scroll.set_max(max);
			scroll.pan_by(delta);
			self.redraw();
			return;
		}
		self.readers.session.ensure_outline();
		let entries = self.outline_rows().len();
		let max =
			super::chrome::outline::max_scroll(self.outline_drawer(), entries);
		self.interaction.overlays.outline.scroll_by(delta, max);
		self.redraw();
	}

	/// A wheel step over the drawer, eased like the document's own.
	pub(super) fn wheel_outline(
		&mut self,
		request: markview_interaction::ScrollRequest,
	) {
		if self.interaction.overlays.outline.backlinks() {
			let max = self.backlinks_max_scroll();
			let scroll = &mut self.interaction.overlays.outline.backlink_scroll;
			scroll.set_max(max);
			scroll.apply(request);
			self.redraw();
			return;
		}
		self.readers.session.ensure_outline();
		let entries = self.outline_rows().len();
		let max =
			super::chrome::outline::max_scroll(self.outline_drawer(), entries);
		self.interaction.overlays.outline.wheel(request, max);
		self.redraw();
	}

	/// Moves the drawer's keyboard selection and keeps it in view.
	pub(super) fn move_outline(&mut self, delta: isize) {
		if self.interaction.overlays.outline.backlinks() {
			self.move_backlinks(delta);
			return;
		}
		self.readers.session.ensure_outline();
		let rows = self.outline_rows();
		if !self.interaction.move_outline(delta, &rows) {
			return;
		}
		if let Some(index) = self.interaction.overlays.outline.selection() {
			self.reveal_outline(index);
		}
		self.redraw();
	}

	/// Brings one entry row into the drawer's own viewport.
	pub(super) fn reveal_outline(&mut self, index: usize) {
		self.readers.session.ensure_outline();
		let rows = self.outline_rows();
		self.interaction.overlays.outline.reveal_row(
			self.outline_drawer(),
			&rows,
			index,
		);
	}

	/// Jumps the document to one entry through the ordinary anchor path.
	pub(super) fn goto_outline(&mut self, index: usize) {
		self.readers.session.ensure_outline();
		let anchor = self
			.readers
			.session
			.outline_anchor(index)
			.map(str::to_owned);
		if let Some(anchor) = anchor {
			self.interaction.overlays.outline.select(Some(index));
			self.goto_anchor(anchor);
		}
	}
}

#[cfg(test)]
#[path = "outline_tests.rs"]
mod tests;
