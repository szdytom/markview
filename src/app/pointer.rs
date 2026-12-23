use crate::state::{ChromeCommand, DocumentCommand};
use crate::state::{
	Command, Drag, HoveredLink, ScrollbarDrag, Selection, WheelGesture,
	WheelStep,
};
use crate::{link, state};
use markview_platform::event::{MouseScrollDelta, TouchPhase};
use std::{
	path::PathBuf,
	time::{Duration, Instant},
};
use winit::{cursor::CursorIcon, keyboard::ModifiersState};

use super::modal::{Message, Modal, PermissionAction};
use super::viewer::{Message as ViewerMessage, SourceSize};
use super::{App, LINE_STEP, TOP, anchor, chrome};
use markview_layout::scene::{ImagePlacement, LinkTarget};
use markview_platform::{WheelAmount, WheelNotch};

#[derive(PartialEq)]
enum PinTarget {
	File(PathBuf),
	Tab(u64),
}

/// Everything the pointer owns between events: the press in flight, what it
/// hovers, the scrollbar grab and the wheel gesture.
///
/// The input hot paths call these methods directly; no message queue stands
/// between the event and the state. The fields stay private so every direct
/// write has exactly one owner, and every other module reads and writes
/// through the methods.
#[derive(Default)]
pub(crate) struct State {
	/// The press the selection machine is extending, if any.
	pointer_down: Option<Drag>,
	/// An image press, independent of whether the page has selectable text.
	pressed_image: Option<(String, (f32, f32))>,
	dragged: bool,
	modifiers: ModifiersState,
	cursor: (f32, f32),
	hover: Option<HoveredLink>,
	hover_image: Option<String>,
	hover_control: Option<&'static str>,
	scrollbar: Option<ScrollbarDrag>,
	last_click: Option<(Instant, (f32, f32), u8)>,
	preview_click: Option<(Instant, (f32, f32), PinTarget)>,
	folder_entry_pin: bool,
	/// The axis of the wheel gesture in flight.
	wheel: WheelGesture,
}

impl State {
	/// A pointer state that only carries a position, for the throwaway
	/// interaction values the chrome draws with.
	pub(crate) fn at(cursor: (f32, f32)) -> Self {
		Self {
			cursor,
			..Default::default()
		}
	}

	pub(crate) fn cursor(&self) -> (f32, f32) {
		self.cursor
	}

	pub(crate) fn move_to(&mut self, point: (f32, f32)) {
		self.cursor = point;
	}

	/// The pointer left the window or the surface that reported it.
	pub(crate) fn leave(&mut self) {
		self.cursor = (f32::NEG_INFINITY, f32::NEG_INFINITY);
	}

	pub(crate) fn modifiers(&self) -> ModifiersState {
		self.modifiers
	}

	pub(crate) fn set_modifiers(&mut self, modifiers: ModifiersState) {
		self.modifiers = modifiers;
	}

	pub(crate) fn drag(&self) -> Option<&Drag> {
		self.pointer_down.as_ref()
	}

	pub(crate) fn press(&mut self, drag: Drag) {
		self.pointer_down = Some(drag);
	}

	pub(crate) fn release(&mut self) -> Option<Drag> {
		self.pointer_down.take()
	}

	pub(crate) fn dragged(&self) -> bool {
		self.dragged
	}

	pub(crate) fn set_dragged(&mut self, dragged: bool) {
		self.dragged = dragged;
	}

	pub(crate) fn pressed_image(&self) -> Option<&(String, (f32, f32))> {
		self.pressed_image.as_ref()
	}

	pub(crate) fn set_pressed_image(
		&mut self,
		image: Option<(String, (f32, f32))>,
	) {
		self.pressed_image = image;
	}

	pub(crate) fn take_pressed_image(
		&mut self,
	) -> Option<(String, (f32, f32))> {
		self.pressed_image.take()
	}

	pub(crate) fn clear_pressed_image(&mut self) {
		self.pressed_image = None;
	}

	pub(crate) fn hover(&self) -> Option<&HoveredLink> {
		self.hover.as_ref()
	}

	pub(crate) fn hover_image(&self) -> Option<&str> {
		self.hover_image.as_deref()
	}

	pub(crate) fn set_hover(
		&mut self,
		hover: Option<HoveredLink>,
		image: Option<String>,
	) {
		self.hover = hover;
		self.hover_image = image;
	}

	pub(crate) fn hover_control(&self) -> Option<&'static str> {
		self.hover_control
	}
	pub(crate) fn set_hover_control(&mut self, hint: Option<&'static str>) {
		self.hover_control = hint;
	}
	pub(crate) fn clear_hover(&mut self) {
		self.hover_control = None;
		self.set_hover(None, None);
	}

	/// The document hover ends while the image hint stays, which is what a
	/// pointer leaving the window has always left behind.
	pub(crate) fn clear_document_hover(&mut self) {
		self.hover = None;
	}

	pub(crate) fn scrollbar(&self) -> Option<ScrollbarDrag> {
		self.scrollbar
	}

	pub(crate) fn begin_scrollbar(&mut self, drag: ScrollbarDrag) {
		self.scrollbar = Some(drag);
	}

	pub(crate) fn end_scrollbar(&mut self) {
		self.scrollbar = None;
	}

	fn double_click(&mut self, target: PinTarget) -> bool {
		let now = Instant::now();
		let point = self.cursor();
		if let Some((at, last, clicked)) = self.preview_click.take()
			&& clicked == target
			&& now.saturating_duration_since(at) <= Duration::from_millis(500)
			&& (point.0 - last.0).abs() < 5.0
			&& (point.1 - last.1).abs() < 5.0
		{
			return true;
		}
		self.preview_click = Some((now, point, target));
		false
	}

	pub(super) fn take_folder_pin(&mut self) -> bool {
		std::mem::take(&mut self.folder_entry_pin)
	}

	pub(crate) fn last_click(&self) -> Option<(Instant, (f32, f32), u8)> {
		self.last_click
	}

	pub(crate) fn set_last_click(
		&mut self,
		click: Option<(Instant, (f32, f32), u8)>,
	) {
		self.last_click = click;
	}

	pub(crate) fn feed_wheel(
		&mut self,
		dx: f32,
		dy: f32,
		now: Instant,
		horizontal_only: bool,
		phase: TouchPhase,
	) -> WheelStep {
		self.wheel.feed(dx, dy, now, horizontal_only, phase)
	}

	pub(crate) fn reset_wheel(&mut self) {
		self.wheel = WheelGesture::default();
	}

	/// Ends an unfinished press: the drag, the image target, the auto-scroll
	/// deadline and the scrollbar grab. Hover and click history are not a
	/// press and stay.
	pub(crate) fn cancel(&mut self) {
		self.pointer_down = None;
		self.pressed_image = None;
		self.scrollbar = None;
	}

	/// A new press ends what a swallowed release left behind: the previous
	/// image target and scrollbar grab go before the new owner runs.
	pub(crate) fn reset_press(&mut self) {
		self.pressed_image = None;
		self.scrollbar = None;
	}
}

/// The logical pixels one notch of `amount` travels along an axis `extent` long.
///
/// A character borrows the line step: Windows names lines and characters in
/// separate settings, but the two only differ in the count they carry.
fn notch_pixels(amount: WheelAmount, extent: f32) -> f32 {
	match amount {
		WheelAmount::Lines(lines) => LINE_STEP * lines,
		WheelAmount::Page => extent * 0.9,
	}
}

/// The logical pixels one wheel event asks the reader to move.
///
/// A line delta is a notch on X11 and Wayland, where the desktop's own speed
/// setting never reaches the event, and an already-scaled line on macOS, where
/// it does, so the notch only multiplies where the platform left it raw. Each
/// axis carries the desktop's own value, because Windows configures the two
/// separately. A pixel delta is physical, so the display scale turns it back
/// into logical pixels. The reader's speed multiplier scales both.
pub(super) fn wheel_pixels(
	delta: MouseScrollDelta,
	notch: WheelNotch,
	speed: f32,
	scale: f32,
	viewport: (f32, f32),
) -> (f32, f32) {
	match delta {
		MouseScrollDelta::LineDelta(x, y) => (
			x * notch_pixels(notch.horizontal, viewport.0) * speed,
			y * notch_pixels(notch.vertical, viewport.1) * speed,
		),
		MouseScrollDelta::PixelDelta(p) => {
			let step = speed / scale;
			(p.x as f32 * step, p.y as f32 * step)
		}
		_ => (0.0, 0.0),
	}
}

/// Whether a wheel event comes from a high-resolution device.
///
/// A mouse wheel names whole detents. A touchpad emulating one through
/// Windows' high-resolution wheel support names the fractional counts it
/// accumulated instead, and the same device hands its inertia over in a few
/// large packets rather than as the stream a desktop's own smooth scrolling
/// would give.
pub(super) fn high_resolution(delta: MouseScrollDelta) -> bool {
	match delta {
		MouseScrollDelta::LineDelta(x, y) => {
			x.fract() != 0.0 || y.fract() != 0.0
		}
		_ => false,
	}
}

/// How this wheel event should move a scroll.
///
/// A fractional line on a platform that reports wheel packets names a
/// high-resolution stream; everything else is a whole detent, which the
/// scroll itself upgrades when a stream is still live.
pub(super) fn wheel_mode(
	delta: MouseScrollDelta,
) -> markview_interaction::WheelMode {
	if markview_platform::wheel_packets() && high_resolution(delta) {
		markview_interaction::WheelMode::Packet
	} else {
		markview_interaction::WheelMode::Detent
	}
}

/// Whether a `dy` of input has a finite distance to ease over.
fn eases(dy: f32) -> bool {
	dy.is_finite() && dy != 0.0
}

impl<P: super::SendEvent> App<P> {
	pub(super) fn pointer_moved(
		&mut self,
		position: winit::dpi::PhysicalPosition<f64>,
	) {
		let scale = self.dimensions().2;
		let insets = self.insets();
		let point = (
			position.x as f32 / scale - insets[0],
			position.y as f32 / scale - insets[1],
		);
		// The macOS backend reports the pointer's position again
		// before every wheel event, hand still or not. A report that
		// moves nothing is not motion, and every handler below
		// answers motion — the open list's hover, most urgently,
		// must not claim the highlight back from the wheel the
		// report precedes.
		if point != self.interaction.pointer.cursor() {
			self.interaction.overlays.tooltip.pointer();
			let old = self.interaction.pointer.cursor();
			let was_button = self.button_at_cursor();
			let was_scrollbar = self.document_scrollbar().is_some();
			let was_scrollbar_opacity = self.scrollbar_opacity();
			self.interaction.pointer.move_to(point);
			if self.preview_input(markview_interaction::ViewInput::Move(
				markview_interaction::Point::new(point.0, point.1),
			)) {
				return;
			}
			if let Some((_, (px, py))) =
				self.interaction.pointer.pressed_image()
				&& (point.0 - px).hypot(point.1 - py) > 3.
			{
				self.interaction.pointer.clear_pressed_image();
			}
			self.hover_dropdown();
			self.drag_sidebar();
			self.move_tab_drag();
			self.drag_scrollbar();
			self.drag_panel();
			self.drag_folder();
			self.update_drag();
			let now = Instant::now();
			// The document bar is an overlay: motion over the reading area
			// reveals it for a moment, and motion elsewhere puts it away.
			let over_reader = self.document_scrollbar_geometry().is_some()
				&& self.reading_area_contains(point.0, point.1);
			if over_reader {
				self.show_document_scrollbar(now);
			} else if self.interaction.pointer.scrollbar().is_none() {
				self.hide_document_scrollbar(now);
			}
			if self.pointer_in_folder() {
				self.folder.show_scrollbar(now);
			} else if self.folder.grab.is_none() {
				self.folder.hide_scrollbar(now);
			}
			// Visibility gates the right resize edge, so the cursor follows it.
			self.refresh_hover();
			if self.hover_preview(now) {
				self.redraw();
			}
			// Revealing a partially faded bar changes its opacity even though
			// it was already present, so its paint still needs a frame.
			let scrollbar_changed = was_scrollbar
				!= self.document_scrollbar().is_some()
				|| (was_scrollbar_opacity - self.scrollbar_opacity()).abs()
					> 0.001;
			if self.pointer_move_repaints(old, was_button) || scrollbar_changed
			{
				self.redraw();
			}
		}
	}

	/// Whether moving from `old` to the current point changes paint that no
	/// widget owns: button and drawer hover, the toolbar's band and the
	/// scrollbars beside the reading view.
	pub(super) fn pointer_move_repaints(
		&mut self,
		old: (f32, f32),
		was_button: bool,
	) -> bool {
		let point = self.interaction.pointer.cursor();
		let scrollbar = self.document_scrollbar_geometry().is_some_and(|bar| {
			bar.hit(old.0, old.1) || bar.hit(point.0, point.1)
		});
		// An overflowing block's thumb still changes color under the pointer,
		// so entering, leaving or crossing between them must ask for a frame.
		let overflow_thumb = |x, y| {
			self.overflow_scrollbar_at(x, y)
				.filter(|(_, _, bar)| bar.on_thumb(x, y))
				.map(|(block, overflow, _)| (block, overflow))
		};
		let overflow =
			overflow_thumb(old.0, old.1) != overflow_thumb(point.0, point.1);
		// The picker's bar is interactive too, so its thumb changes color
		// when the pointer crosses it.
		let quick_open = self.interaction.overlays.quick_open.open()
			&& self.quick_open_scrollbar().is_some_and(|bar| {
				bar.hit(old.0, old.1) || bar.hit(point.0, point.1)
			});
		self.interaction.panel_open()
			|| was_button
			|| self.button_at_cursor()
			|| old.1 < TOP
			|| point.1 < TOP
			|| scrollbar
			|| overflow
			|| quick_open
			|| self.pointer_over_drawer(old)
			|| self.pointer_over_drawer(point)
	}

	pub(super) fn pointer_left(&mut self) {
		self.dismiss_tooltip();
		if self.tab_strip.drag.is_none()
			&& self.interaction.pointer.scrollbar().is_none()
			&& self.interaction.panels.grab().is_none()
			&& self.folder.grab.is_none()
			&& self.interaction.panels.sidebar().drag().is_none()
		{
			self.interaction.pointer.leave();
			// Leaving the window does not cut the bar's linger short; the
			// same timer fades it.
		}
		// A scrollbar drag survives leaving the window: the implicit
		// pointer grab still reports motion and the release, so the
		// thumb keeps following the pointer past the edges. The text
		// selection gesture still ends here.
		self.interaction.pointer.release();
		self.interaction.pointer.clear_pressed_image();
		self.interaction.pointer.clear_document_hover();
		if !self.preview_captured() {
			self.dismiss_hover_preview();
		}
		if let Some(w) = &self.window {
			w.set_cursor(CursorIcon::Default.into());
		}
		self.redraw();
	}

	pub(super) fn pointer_pressed(&mut self) {
		self.dismiss_tooltip();
		let point = self.interaction.pointer.cursor();
		let mods = self.interaction.pointer.modifiers();
		if self.preview_input(markview_interaction::ViewInput::Press {
			point: markview_interaction::Point::new(point.0, point.1),
			modifiers: markview_interaction::Modifiers {
				shift: mods.shift_key(),
				control: mods.control_key(),
				alt: mods.alt_key(),
				meta: mods.meta_key(),
			},
			at: Instant::now(),
		}) {
			return;
		}
		self.prepare_press();
		if self.press_modal()
			|| self.press_quick_open()
			|| self.press_dropdown()
			|| self.begin_sidebar_resize()
			|| self.press_drawer()
			|| self.press_tab()
			|| self.press_button()
			|| self.press_panel()
		{
			return;
		}
		self.press_page();
	}

	/// Readies the pointer for the press about to land: the previous gesture
	/// ends and the capture a swallowed release may have left starts clean.
	fn prepare_press(&mut self) {
		self.dismiss_hover_preview();
		self.cancel_gestures();
		self.tab_strip.cancel_drag();
		self.interaction.widgets.focus_visible = false;
		self.interaction.widgets.captured = None;
		self.interaction.pointer.reset_press();
		self.readers.session.select_all_pending = false;
		self.interaction.panels.set_grab(None);
		self.folder.grab = None;
		self.interaction.panels.sidebar_mut().clear();
	}

	/// A confirmation owns input: only its buttons answer.
	fn press_modal(&mut self) -> bool {
		if !self.interaction.overlays.modal_open() {
			return false;
		}
		self.interaction.reset_clicks();
		let buttons = self.buttons();
		self.press_widget(&buttons);
		self.redraw();
		true
	}

	/// An open option list owns input the way a confirmation does: a press on
	/// one of its own options picks it, and a press anywhere else closes it
	/// without reaching the page it covered. Nothing behind it answers the
	/// same click, so the press is always the last word and the release that
	/// follows has nothing left to dispatch.
	fn press_dropdown(&mut self) -> bool {
		if !self.interaction.overlays.dropdown_open() {
			return false;
		}
		self.interaction.reset_clicks();
		let buttons = self.dropdown_buttons();
		self.press_widget(&buttons);
		if self.interaction.widgets.captured.is_none() {
			self.close_dropdown();
		}
		self.redraw();
		true
	}

	/// The drawer answers a press inside it; a press outside closes the
	/// outline unless it landed on its toggle. Returns whether a folder drag
	/// consumed the press.
	fn press_drawer(&mut self) -> bool {
		let (x, y) = self.interaction.pointer.cursor();
		let on_outline_toggle = self.buttons().into_iter().any(|button| {
			matches!(
				button.action,
				Command::Document(
					DocumentCommand::Outline | DocumentCommand::Backlinks
				)
			) && button.rect.contains(x, y)
		});
		if !self.outline_pinned_docked()
			&& self.interaction.close_outline_if_outside(
				self.pointer_in_outline(),
				on_outline_toggle,
			) {
			self.remember_outline_visibility();
			self.redraw();
		}
		self.pointer_in_folder() && self.begin_folder_drag()
	}

	/// A press on a tab answers before the toolbar buttons under it.
	fn press_tab(&mut self) -> bool {
		if self.interaction.panel_open() {
			return false;
		}
		if let Some(index) = self.tab_close_at_cursor() {
			self.interaction.reset_clicks();
			self.interaction.widgets.focus = None;
			self.action(Command::Chrome(ChromeCommand::CloseTab(index)));
			return true;
		}
		let Some(index) = self.tab_at_cursor() else {
			return false;
		};
		let id = self.readers.entries()[index].id;
		let double = self.readers.is_temporary(index)
			&& self.interaction.pointer.double_click(PinTarget::Tab(id));
		self.interaction.reset_clicks();
		self.interaction.widgets.focus = None;
		self.begin_tab_drag(index);
		if double {
			self.pin_tab(index);
		}
		true
	}

	fn press_button(&mut self) -> bool {
		if !self.button_at_cursor() {
			return false;
		}
		self.interaction.reset_clicks();
		let buttons = self.buttons();
		self.press_widget(&buttons);
		self.redraw();
		true
	}

	/// A panel draws over the drawer, so it answers first: its scrollbar drag
	/// and its outside-click dismissal must work where the two overlap.
	fn press_panel(&mut self) -> bool {
		if !self.interaction.panel_open() {
			return false;
		}
		if self.begin_panel_drag() {
			self.redraw();
			return true;
		}
		self.interaction.reset_clicks();
		if !self.pointer_in_panel() {
			self.action(Command::Chrome(ChromeCommand::Settings));
		}
		true
	}

	/// The page behind every overlay: the drawer takes a press inside it, the
	/// scrollbar next, and only then the text selection.
	fn press_page(&mut self) {
		if self.pointer_in_folder() || self.pointer_in_outline() {
			// The drawer owns presses inside it; one between its rows must not
			// start a document selection underneath.
			self.interaction.reset_clicks();
			return;
		}
		if self.pointer_in_panel() {
			return;
		}
		self.interaction.widgets.focus = None;
		if self.press_scrollbar() {
			return;
		}
		self.press_selection();
	}

	fn press_scrollbar(&mut self) -> bool {
		if !self.begin_scrollbar_drag() {
			return false;
		}
		self.redraw();
		true
	}

	fn press_selection(&mut self) {
		let (x, y) = self.interaction.pointer.cursor();
		if y < self.content_top() + 10.0
			|| y >= self.dimensions().1 - self.bottom() - 10.0
		{
			return;
		}
		self.interaction.pointer.set_pressed_image(
			self.image_at_cursor().map(|(src, _)| (src, (x, y))),
		);
		self.interaction.pointer.set_dragged(false);
		let geometry = self.view_geometry();
		let context = markview_interaction::DocumentInteraction {
			snapshot: &self.readers.session.display.snapshot,
			viewport: geometry,
			horizontal: &self.readers.session.display.horizontal,
			revision: self.readers.session.accepted_revision,
		};
		markview_interaction::DocumentView::from(context)
			.press_selection(&mut self.interaction, Instant::now());
		self.redraw();
	}

	pub(super) fn pointer_released(&mut self) {
		let point = self.interaction.pointer.cursor();
		if self.preview_input(markview_interaction::ViewInput::Release(
			markview_interaction::Point::new(point.0, point.1),
		)) {
			return;
		}
		if self.interaction.panels.sidebar_mut().take().is_some() {
			self.refresh_hover();
			self.redraw();
			return;
		}
		self.finish_tab_drag();
		self.tab_strip.cancel_drag();
		let pressed_image = self.interaction.pointer.take_pressed_image();
		let was_pressed = self.interaction.widgets.captured.is_some();
		let action = self.release_widget();
		self.interaction.pointer.end_scrollbar();
		self.interaction.panels.set_grab(None);
		self.folder.grab = None;
		self.interaction.panels.sidebar_mut().clear();
		if was_pressed {
			if let Some(action) = action {
				self.prepare_pointer_action(action);
				self.action(action);
			}
			self.refresh_hover();
			self.redraw();
			return;
		}
		if self.interaction.overlays.modal_open()
			|| self.interaction.overlays.quick_open.open()
		{
			self.redraw();
			return;
		}
		let (x, y) = self.interaction.pointer.cursor();
		let link = self.link_target_at(x, y);
		if let Some(link) = self.interaction.finish_selection(link.as_ref()) {
			self.open_link_target(&link, false);
		} else if !self.interaction.pointer.dragged()
			&& pressed_image.is_some_and(|(src, _)| {
				self.image_at_cursor()
					.is_some_and(|(released, _)| released == src)
			}) {
			// A click that selected nothing and hit no link opens the
			// viewer when it landed on an image.
			self.open_viewer_at_cursor();
		}
		self.refresh_hover();
		self.redraw();
	}

	/// Detects a double-click on a file-tree row before its release action.
	fn prepare_pointer_action(&mut self, action: Command) {
		let pointer = &mut self.interaction.pointer;
		pointer.folder_entry_pin = false;
		if self.preferences.values.folder_preview_tabs
			&& let Command::Chrome(ChromeCommand::FolderEntry(index)) = action
			&& let Some(entry) = self
				.folder
				.tree
				.as_ref()
				.and_then(|tree| tree.entries.get(index))
			&& !entry.directory
		{
			pointer.folder_entry_pin =
				pointer.double_click(PinTarget::File(entry.path.clone()));
		} else {
			pointer.preview_click = None;
		}
	}

	pub(super) fn pointer_in_panel(&self) -> bool {
		let (width, height, _) = self.dimensions();
		let rect = if self.interaction.panel == crate::state::PanelPage::Tabs {
			chrome::tab_drawer::animated_rect(
				width,
				height,
				self.tabs_reveal(),
				self.preferences.values.tabs_width,
			)
		} else {
			chrome::panel_rect(width, height)
		};
		self.interaction.panel_open()
			&& rect.contains(
				self.interaction.pointer.cursor().0,
				self.interaction.pointer.cursor().1,
			)
	}
	pub(super) fn panel_has_focus(&self) -> bool {
		self.interaction.panel_open()
			|| self.interaction.overlays.quick_open.open()
	}
	/// The reader's scroll-speed multiplier over the desktop's own speed.
	pub(super) fn scroll_speed(&self) -> f32 {
		self.preferences.values.scroll_speed
	}
	/// Logical pixels one line of a discrete scroll travels.
	pub(super) fn line_step(&self) -> f32 {
		LINE_STEP * self.scroll_speed()
	}
	pub(super) fn scroll_by(&mut self, dy: f32) {
		if self.scroll_start(self.animations.scrolls.wheel(
			dy,
			Instant::now(),
			markview_interaction::WheelMode::Direct,
		)) {
			return;
		}
		if dy != 0.0 {
			self.show_document_scrollbar(Instant::now());
		}
		self.readers.session.scroll_by(dy, self.viewport());
		self.after_scroll();
	}
	/// A discrete scroll step, eased to its destination.
	pub(super) fn scroll_step(&mut self, dy: f32) {
		let mode = if eases(dy) {
			markview_interaction::WheelMode::Detent
		} else {
			markview_interaction::WheelMode::Direct
		};
		if self.scroll_start(self.animations.scrolls.wheel(
			dy,
			Instant::now(),
			mode,
		)) {
			return;
		}
		if eases(dy) {
			self.readers.session.resolve_scroll(self.viewport());
			self.readers.session.animate_scroll_by(dy, Instant::now());
		} else {
			self.readers.session.scroll_by(dy, self.viewport());
		}
		self.after_scroll();
	}
	/// One page through the reading body, aligned to rendered lines.
	pub(super) fn page_step(&mut self, forward: bool) {
		if self.readers.session.path.is_none()
			&& self.readers.session.display.snapshot.blocks.is_empty()
		{
			let distance = self.viewport() * 0.9;
			self.scroll_step(if forward { distance } else { -distance });
			return;
		}
		let viewport = self.viewport();
		self.readers.session.resolve_scroll(viewport);
		let session = &self.readers.session;
		let base = session
			.scrolling
			.target
			.filter(|target| target.is_finite())
			.unwrap_or(session.scrolling.offset);
		let target = session
			.display
			.snapshot
			.page_scroll_offset(base, viewport, forward);
		if target != base {
			self.scroll_step(target - base);
		}
	}
	/// A wheel travel in whichever mode the device supplied.
	pub(super) fn scroll_wheel(
		&mut self,
		dy: f32,
		mode: markview_interaction::WheelMode,
	) {
		if self.interaction.overlays.quick_open.open() {
			self.wheel_quick_open(self.animations.scrolls.wheel(
				dy,
				Instant::now(),
				mode,
			));
			return;
		}
		if self.preview.scroll(
			self.interaction.pointer.cursor(),
			self.animations.scrolls.wheel(dy, Instant::now(), mode),
		) {
			self.redraw();
			return;
		}
		if self.scroll_start(self.animations.scrolls.wheel(
			dy,
			Instant::now(),
			mode,
		)) {
			return;
		}
		if dy != 0.0 {
			self.show_document_scrollbar(Instant::now());
		}
		if eases(dy) {
			self.readers.session.wheel(
				dy,
				Instant::now(),
				self.viewport(),
				mode,
			);
		} else {
			self.readers.session.scroll_by(dy, self.viewport());
		}
		self.after_scroll();
	}
	/// Home and End. The top is known before the geometry is, so it eases to
	/// zero; the end is only a number once the snapshot is complete, and until
	/// then the existing infinite target waits for the final height.
	pub(super) fn scroll_bound(&mut self, to_end: bool) {
		if self.scroll_start(
			self.animations
				.scrolls
				.to(if to_end { f32::MAX } else { 0.0 }, Instant::now()),
		) {
			return;
		}
		let destination = if to_end {
			(self.readers.session.snapshot_complete
				&& !self.readers.session.layout_pending)
				.then(|| {
					self.readers
						.session
						.display
						.snapshot
						.scroll_limit(self.viewport())
				})
		} else {
			Some(0.0)
		};
		if let Some(destination) = destination
			&& (destination - self.readers.session.scrolling.offset).abs() > 0.5
		{
			self.readers.session.resolve_scroll(self.viewport());
			self.readers
				.session
				.animate_scroll_to(destination, Instant::now());
			self.after_scroll();
		} else {
			self.scroll_by(if to_end {
				f32::INFINITY
			} else {
				f32::NEG_INFINITY
			});
		}
		let session = &mut self.readers.session;
		session.display.follow_end_revision = (to_end
			&& (session.layout_pending || session.display.images_pending()))
		.then_some(session.content_version);
	}
	/// Steps a running scroll animation and asks for the next frame.
	pub(super) fn advance_scroll(&mut self, now: Instant) -> bool {
		if !self.readers.session.scroll_animating() {
			return false;
		}
		let active = self.readers.session.advance_scroll(now, self.viewport());
		if active {
			self.last_scroll_at = now;
			self.worker
				.prioritize(self.readers.session.coverage(self.viewport()));
		}
		self.follow_scroll();
		self.refresh_hover();
		self.redraw();
		active
	}
	/// Re-prioritizes the worker, follows the pointer and repaints after the
	/// offset moved.
	pub(super) fn after_scroll(&mut self) {
		self.last_scroll_at = Instant::now();
		self.follow_scroll();
		self.worker
			.prioritize(self.readers.session.coverage(self.viewport()));
		self.refresh_hover();
		self.redraw();
	}
	/// The text moves under a pointer that has not, so a press in flight now
	/// covers different reading text. No pointer event arrives to say so: the
	/// pointer never moved, which is why every path that moves the offset has
	/// to say it instead.
	fn follow_scroll(&mut self) {
		if self.interaction.pointer.drag().is_some() {
			self.update_drag();
		}
	}
	pub(super) fn link_target_at(
		&self,
		px: f32,
		py: f32,
	) -> Option<LinkTarget> {
		if self.overflow_scrollbar_at(px, py).is_some() {
			return None;
		}
		self.document_interaction()
			.link_ref(markview_interaction::Point::new(px, py))
			.map(|link| link.target.clone())
	}
	pub(super) fn button_at_cursor(&mut self) -> bool {
		let buttons = self.buttons();
		super::widgets::layout(&buttons)
			.hit(self.interaction.pointer.cursor())
			.is_some()
	}

	pub(super) fn holding_pointer(&self) -> bool {
		self.interaction.pointer.drag().is_some()
			|| self.interaction.pointer.scrollbar().is_some()
			|| self.tab_strip.drag.is_some()
			|| self.interaction.panels.sidebar().drag().is_some()
	}

	/// Hover state follows scrolling and reflow, not only pointer motion.
	pub(super) fn refresh_hover(&mut self) -> CursorIcon {
		let cursor = self.refresh_hover_cursor();
		if let Some(window) = &self.window {
			window.set_cursor(cursor.into());
		}
		cursor
	}

	fn refresh_hover_cursor(&mut self) -> CursorIcon {
		if self.interaction.overlays.viewer_open() {
			let grabbing = self
				.interaction
				.overlays
				.viewer()
				.is_some_and(|viewer| viewer.grabbing());
			self.interaction.pointer.clear_hover();
			return if grabbing {
				CursorIcon::Grabbing
			} else {
				self.frame_cursor().unwrap_or(CursorIcon::Default)
			};
		}
		if self.refresh_open_preview() {
			self.redraw();
		}
		let controls = self.ui_layout();
		self.update_tooltip(&controls, Instant::now());
		if let Some(cursor) = self.refresh_preview_hover() {
			return cursor;
		}
		self.interaction.widgets.handle(
			&controls.hit,
			markview_ui_core::Input::Move(self.interaction.pointer.cursor()),
		);
		let over = controls.hit.hit(self.interaction.pointer.cursor());
		let over_control = over.is_some();
		let lang = self.preferences.values.lang();
		let ofm = self.preferences.values.markdown_flavor
			!= crate::settings::MarkdownFlavor::Gfm;
		let hover_control = over.and_then(|widget| match &widget.message {
			state::Command::Document(DocumentCommand::CopyCode { .. }) => {
				Some(lang.copy_code())
			}
			state::Command::Settings(
				crate::state::SettingsCommand::HighlightMarks,
			) if ofm => Some(lang.settings_dialect_obsidian_forced()),
			_ => None,
		});
		let holding = self.holding_pointer();
		// The drawer covers document content, so it must not inherit the link
		// or image hover underneath it.
		let over_outline = self.pointer_in_outline()
			|| self.pointer_in_folder()
			|| self.sidebar_edge().is_some();
		let idle = !self.panel_has_focus()
			&& !self.interaction.overlays.modal_open()
			&& !holding
			&& !over_outline;
		let (x, y) = self.interaction.pointer.cursor();
		let document_hover =
			if idle && self.overflow_scrollbar_at(x, y).is_none() {
				self.document_interaction().hover(
					markview_interaction::Point::new(x, y),
					false,
					true,
				)
			} else {
				markview_interaction::Hover::default()
			};
		let cursor = self.hover_cursor(
			document_hover.cursor,
			document_hover.link.is_some(),
			over_control,
			over_outline,
			idle,
		);
		let hover = document_hover.link;

		let hover_changed = hover.as_ref() != self.interaction.pointer.hover();
		let hover_image = document_hover.image_title;
		let hover_changed = hover_changed
			|| hover_image.as_deref() != self.interaction.pointer.hover_image();
		let hover_changed = hover_changed
			|| hover_control != self.interaction.pointer.hover_control();
		self.interaction.pointer.set_hover_control(hover_control);
		self.interaction.pointer.set_hover(hover, hover_image);
		if hover_changed {
			self.redraw();
		}
		cursor
	}
	fn hover_cursor(
		&mut self,
		document_cursor: markview_interaction::Cursor,
		over_link: bool,
		over_control: bool,
		over_outline: bool,
		idle: bool,
	) -> CursorIcon {
		if self.interaction.panels.sidebar().drag().is_some()
			|| self.sidebar_edge().is_some()
		{
			CursorIcon::ColResize
		} else if self.input_at_cursor().is_some() {
			CursorIcon::Text
		} else if self.tab_strip.drag.is_some_and(|d| d.moving) {
			CursorIcon::Grabbing
		} else if self.interaction.pointer.scrollbar().is_some() {
			CursorIcon::Default
		} else if self.interaction.pointer.drag().is_some() {
			if self.text_under_cursor() {
				CursorIcon::Text
			} else {
				CursorIcon::Default
			}
		} else if let Some(cursor) = self.frame_cursor() {
			cursor
		} else if over_control || self.tab_at_cursor().is_some() || over_link {
			CursorIcon::Pointer
		} else if !self.interaction.panel_open() && !over_outline {
			self.document_hover_cursor(document_cursor, idle)
		} else {
			CursorIcon::Default
		}
	}

	fn document_hover_cursor(
		&self,
		document_cursor: markview_interaction::Cursor,
		idle: bool,
	) -> CursorIcon {
		let cursor = if idle {
			document_cursor
		} else {
			self.document_interaction().cursor(
				markview_interaction::Point::new(
					self.interaction.pointer.cursor().0,
					self.interaction.pointer.cursor().1,
				),
				false,
				true,
			)
		};
		match cursor {
			markview_interaction::Cursor::Default => CursorIcon::Default,
			markview_interaction::Cursor::Text => CursorIcon::Text,
			markview_interaction::Cursor::Pointer => CursorIcon::Pointer,
		}
	}

	/// The image under the cursor, named the way the viewer and the renderer
	/// name textures.
	pub(super) fn image_at_cursor(&self) -> Option<(String, ImagePlacement)> {
		let (x, y) = self.interaction.pointer.cursor();
		if self.overflow_scrollbar_at(x, y).is_some() {
			return None;
		}
		self.document_interaction()
			.image(markview_interaction::Point::new(x, y))
			.map(|(src, placement, _)| (src.to_owned(), placement))
	}

	/// Opens the full-size viewer over the image under the cursor, if any.
	pub(super) fn open_viewer_at_cursor(&mut self) {
		if let Some((source, placement)) = self.image_at_cursor() {
			self.open_viewer_image(source, placement);
		}
	}

	pub(super) fn open_viewer_image(
		&mut self,
		src: String,
		placement: ImagePlacement,
	) {
		if self.interaction.overlays.viewer_open() {
			return;
		}
		if let Some(resource) =
			self.readers.session.blocked_images.get(&src).cloned()
		{
			self.ask_permission(resource, PermissionAction::Images);
			return;
		}
		// A failed source has no picture to show, so the viewer stays closed.
		let info = self
			.readers
			.session
			.display
			.snapshot
			.images
			.entries
			.get(&src);
		if info.is_some_and(|info| info.error.is_some()) {
			return;
		}
		let scale = self.dimensions().2;
		self.interaction.overlays.viewer.send(ViewerMessage::Open {
			src,
			placement,
			size: info.and_then(SourceSize::from_info),
			scale,
		});
		self.cancel_gestures();
		// Opening the viewer replaces the view, so the viewport's gesture
		// is abandoned with the reader's own motion.
		self.abandon_dm();
		self.interaction.reset_clicks();
		self.sync_input();
		self.refresh_hover();
		self.redraw();
	}

	/// Image metadata can arrive while the viewer is already open.
	pub(super) fn refresh_viewer(&mut self) {
		let (width, height, scale) = self.dimensions();
		let Some(viewer) = self.interaction.overlays.viewer() else {
			return;
		};
		let info = self
			.readers
			.session
			.display
			.snapshot
			.images
			.entries
			.get(viewer.src());
		// A picture that failed while open has nothing left to fit.
		if info.is_some_and(|info| info.error.is_some()) {
			self.interaction.overlays.viewer.send(ViewerMessage::Close);
			return;
		}
		self.interaction.overlays.viewer.refresh(
			info.and_then(SourceSize::from_info),
			scale,
			(width, height),
		);
	}

	pub(super) fn open_link_target(
		&mut self,
		target: &LinkTarget,
		background: bool,
	) {
		match target {
			LinkTarget::Url(url) => self.open_link(url, background),
			LinkTarget::Disclosure(id) => self.toggle_details(*id),
			LinkTarget::FootnoteDefinition(id) => {
				self.goto_target(
					markview_document::AnchorId::FootnoteDefinition(id.clone()),
				);
			}
			LinkTarget::FootnoteReturn(id) => {
				self.return_from_footnote(id);
			}
		}
	}

	pub(super) fn open_link(&mut self, url: &str, background: bool) {
		// Activating a link is direct input, so nothing keeps easing behind it.
		self.readers.session.cancel_scroll_animation();
		let fragment = anchor::link_fragment(url);
		if anchor::link_target(url).is_empty() {
			// A bare fragment addresses the current document.
			if let Some(fragment) = fragment {
				self.goto_anchor(fragment);
			}
			return;
		}
		let directory = self
			.readers
			.session
			.path
			.as_deref()
			.and_then(std::path::Path::parent);
		let folder_target =
			self.folder_link(anchor::link_target(url), directory);
		let resolved =
			folder_target.map(|path| link::classify(&path)).or_else(|| {
				crate::link::resolve_for(
					url,
					directory,
					&self.readers.session.security,
				)
			});
		match resolved {
			Some(link::Target::Markdown(path)) => {
				let placement = if background {
					state::TabPlacement::Background
				} else {
					state::TabPlacement::Foreground
				};
				let trust = self.readers.session.security.origin.trust();
				if let Err(error) =
					self.readers.session.security.check_file(&path)
				{
					let required = error
						.downcast_ref::<crate::security::PermissionRequired>()
						.unwrap();
					self.ask_permission(
						required.0.clone(),
						PermissionAction::Markdown {
							path,
							anchor: fragment,
							placement,
						},
					);
				} else {
					self.open_markdown(
						path,
						fragment,
						placement,
						crate::security::Security::local(trust),
					);
				}
			}
			Some(link::Target::Remote(link)) => self.launch(&link),
			Some(link::Target::OsDirect(path)) => {
				self.launch(&path.display().to_string())
			}
			Some(link::Target::Confirm(path)) => {
				let dir = path
					.parent()
					.filter(|p| !p.as_os_str().is_empty())
					.map_or_else(|| PathBuf::from("."), PathBuf::from);
				self.interaction.overlays.modal.send(Message::Open(
					Modal::OpenLocal {
						path,
						dir,
						document_dir: directory
							.map(std::path::Path::to_path_buf),
					},
				));
				// "Open folder" is the default, and Enter activates it.
				self.interaction.widgets.focus = Some(
					crate::state::Command::Chrome(
						crate::state::ChromeCommand::ModalOpenFolder,
					)
					.widget_id(),
				);
				self.refresh_hover();
				self.redraw();
			}
			None => {
				self.status.set(
					self.preferences.values.lang().status_not_opened(url),
					true,
					4,
				);
				self.redraw();
			}
		}
	}

	pub(super) fn present_disclosures(&mut self) {
		self.readers.session.present_disclosures(self.viewport());
		self.interaction.selection_counts = None;
	}

	/// Toggles presentation while keeping the worker's retained geometry.
	pub(super) fn toggle_details(&mut self, id: markview_document::BlockId) {
		let declared = self
			.readers
			.session
			.document
			.as_ref()
			.and_then(|document| document.details_declared(id))
			.unwrap_or(false);
		let expanded = self
			.readers
			.session
			.details_open
			.get(&id)
			.copied()
			.unwrap_or(declared);
		std::sync::Arc::make_mut(&mut self.readers.session.details_open)
			.insert(id, !expanded);
		self.present_disclosures();
		self.refresh_hover();
		self.redraw();
	}

	/// Hands an already-approved target to the operating system.
	pub(super) fn launch(&mut self, target: &str) {
		let lang = self.preferences.values.lang();
		let (message, error) = match markview_platform::open_external(target) {
			Ok(()) => (lang.status_opened(target), false),
			Err(error) => (lang.status_cannot_open(target, error), true),
		};
		self.status.set(message, error, 4);
		self.redraw();
	}

	/// Pans the wide block under the pointer. `false` means no block was
	/// there, so the caller can scroll the page instead of dropping the event.
	pub(super) fn horizontal_by(&mut self, dx: f32) -> bool {
		let (x, y) = self.interaction.pointer.cursor();
		let point = markview_interaction::Point::new(x, y);
		let consumed = if let Some(doc) =
			self.input_document().filter(|doc| doc.rect.contains(x, y))
		{
			doc.horizontal_by(point, dx)
		} else {
			markview_interaction::horizontal_by(
				&self.readers.session.display.snapshot,
				self.view_geometry(),
				&mut self.readers.session.display.horizontal,
				point,
				dx,
			)
		};
		if consumed {
			self.refresh_hover();
			self.redraw();
		}
		consumed
	}
}

#[cfg(test)]
mod tests;
