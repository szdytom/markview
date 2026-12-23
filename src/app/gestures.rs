//! Route captured touch and touchpad gestures through shared scrolling and zoom.
use crate::state::{ChromeCommand, DocumentCommand, ExportCommand};
use markview_platform::event::{Touch, TouchPhase};
use std::time::{Duration, Instant};

use crate::state::Selection;
mod recognizer;
use recognizer::{Gesture, Motion, Recognizer};

use super::App;
use super::preview::{Target as PreviewTarget, TouchAnchor};
use crate::state::{Command, PanelPage, TextField, WheelAxis, WheelStep};

type Point = (f32, f32);
const PREVIEW_HOLD: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TouchAction {
	Caption(super::frame::Caption),
	Drag(Option<winit::window::ResizeDirection>),
}

#[derive(Clone, Debug, PartialEq)]
enum Tap {
	Caption(super::frame::Caption),
	Command(Command),
	Widget(markview_ui_core::WidgetId),
	FolderEntry(markview_ui_core::WidgetId, usize),
	Input(TextField),
	Link(markview_layout::scene::LinkTarget),
	Image(String),
	CloseViewer,
	CloseQuickOpen,
	ClearSelection,
	/// A tap the open option list owns but that lands on none of its options:
	/// it closes the list and reaches nothing behind it.
	DismissDropdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Surface {
	QuickOpen,
	None,
	Document,
	Overflow(usize, usize),
	Floating(u64, Option<(usize, usize)>),
	Panel,
	Outline,
	Folder,
	Tabs,
	Viewer,
}

#[derive(Clone)]
struct Capture {
	surface: Surface,
	tap: Option<Tap>,
	preview: Option<PreviewHold>,
}

#[derive(Clone, Copy)]
struct PreviewHold {
	target: PreviewTarget,
	anchor: TouchAnchor,
	deadline: Option<Instant>,
}

/// Who authors a pixel stream's release inertia: the OS already put it in the
/// deltas, or the reader synthesizes a coast of its own when the stream ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Inertia {
	Native,
	Synthesized,
}

#[derive(Default)]
pub(super) struct GestureState {
	gesture: Recognizer<Capture>,
	mouse_after: Option<Instant>,
	motion: Option<(Surface, Motion)>,
	coasting: bool,
	trackpad: Option<(Surface, Instant)>,
	swipe_distance: f32,
	input_drag: bool,
}

impl GestureState {
	pub(super) fn preview_deadline(&self) -> Option<Instant> {
		self.gesture.stationary()?.preview?.deadline
	}

	#[cfg(test)]
	pub(super) fn deadline(&self, now: Instant) -> Option<Instant> {
		self.coasting.then_some(now + Duration::from_millis(16))
	}

	/// Clears the pause a touch leaves on mouse input, so a test that drives
	/// both paths is not held back by one it just sent.
	#[cfg(test)]
	pub(super) fn allow_mouse(&mut self) {
		self.mouse_after = None;
	}

	pub(super) fn suppress_mouse(&self) -> bool {
		self.touch_active()
			|| self.mouse_after.is_some_and(|until| Instant::now() < until)
	}

	pub(super) fn touch_active(&self) -> bool {
		!self.gesture.contacts.is_empty()
	}
}

impl<P: super::SendEvent> App<P> {
	pub(super) fn touch_preview_tick(&mut self, now: Instant) {
		let Some(capture) = self.gestures.gesture.stationary_mut() else {
			return;
		};
		let Some(hold) = capture
			.preview
			.as_mut()
			.filter(|hold| hold.deadline.is_some_and(|at| at <= now))
		else {
			return;
		};
		// The hold consumes the tap. The finger can still pan until a card appears.
		hold.deadline = None;
		let hold = *hold;
		capture.tap = None;
		self.interaction.widgets.captured = None;
		self.begin_touch_preview(hold.target, hold.anchor, now);
		self.redraw();
	}

	pub(super) fn finish_touch_preview_hold(&mut self) {
		if self
			.gestures
			.gesture
			.stationary()
			.and_then(|capture| capture.preview)
			.is_some_and(|hold| hold.deadline.is_none())
		{
			self.gestures.gesture.drag = None;
			self.gestures.motion = None;
		}
	}

	pub(super) fn cancel_folder_preview_hold(&mut self) {
		if let Some(capture) = self.gestures.gesture.stationary_mut()
			&& capture.preview.is_some_and(|hold| {
				matches!(hold.target, PreviewTarget::File(_))
			}) {
			capture.preview = None;
			capture.tap = None;
		}
	}

	pub(super) fn cancel_gestures(&mut self) {
		self.dismiss_tooltip();
		self.text_input.hold = None;
		self.interaction.panels.sidebar_mut().clear();
		self.interaction.overlays.viewer.cancel_press();
		self.frame.pressed = None;
		if !self.gestures.gesture.contacts.is_empty() {
			self.interaction.widgets.captured = None;
		}
		self.gestures.gesture = Recognizer::default();
		self.gestures.motion = None;
		self.gestures.coasting = false;
		self.gestures.trackpad = None;
		self.gestures.swipe_distance = 0.0;
		self.gestures.input_drag = false;
	}

	fn touch_tap(&mut self) -> Option<Tap> {
		let (x, y) = self.interaction.pointer.cursor();
		if let Some(caption) = self.frame_layout().caption_at(x, y) {
			return Some(Tap::Caption(caption));
		}
		if self.interaction.overlays.viewer_open() {
			return Some(Tap::CloseViewer);
		}
		if let Some(field) = self.input_at_cursor() {
			return Some(Tap::Input(field));
		}
		if let Some(doc) =
			self.input_document().filter(|doc| doc.rect.contains(x, y))
		{
			let view = doc.view();
			let point = markview_interaction::Point::new(x, y);
			return Some(
				view.link(point)
					.map(Tap::Link)
					.or_else(|| {
						view.image(point).map(|(src, _)| Tap::Image(src))
					})
					.unwrap_or(Tap::ClearSelection),
			);
		}
		if self.interaction.overlays.quick_open.open() {
			return self.quick_open_tap();
		}
		// An open option list owns the tap the way it owns a press: only its
		// own exact option rectangles answer, and a tap anywhere else only
		// dismisses it. The page controls under it and the 44-pixel expansion
		// below stay out of reach, so reaching for a covered setting cannot
		// activate it and the list's padding cannot commit a nearby option.
		if self.interaction.overlays.dropdown_open() {
			let buttons = self.dropdown_buttons();
			let layout = super::widgets::layout(&buttons);
			return Some(
				layout
					.hit(self.interaction.pointer.cursor())
					.filter(|w| w.enabled)
					.map_or(Tap::DismissDropdown, |w| Tap::Widget(w.id)),
			);
		}
		let buttons = self.buttons();
		let layout = super::widgets::layout(&buttons);
		if let Some(widget) = layout.hit_touch((x, y), 44.0).filter(|widget| {
			!matches!(
				widget.message,
				Command::Document(DocumentCommand::CopyCode { .. })
			) || self.overflow_scrollbar_at(x, y).is_none()
		}) {
			return widget.enabled.then_some(match widget.message {
				Command::Chrome(ChromeCommand::FolderEntry(id)) => {
					Tap::FolderEntry(widget.id, id)
				}
				_ => Tap::Widget(widget.id),
			});
		}

		if self.interaction.overlays.modal_open() {
			return None;
		}
		if self.interaction.panel_open() {
			return (!self.pointer_in_panel()).then_some(Tap::Command(
				if self.interaction.export_open() {
					Command::Export(ExportCommand::Export)
				} else {
					Command::Chrome(ChromeCommand::Settings)
				},
			));
		}
		if self.pointer_in_outline() || self.pointer_in_folder() {
			return None;
		}
		if let Some(tap) = self.touch_tab() {
			return Some(tap);
		}
		self.touch_document()
	}

	fn touch_document(&mut self) -> Option<Tap> {
		let (x, y) = self.interaction.pointer.cursor();
		if !self.view_geometry().clip().contains(x, y)
			|| self.overflow_scrollbar_at(x, y).is_some()
		{
			return None;
		}
		if let Some(link) = self.link_target_at(x, y) {
			return Some(Tap::Link(link));
		}
		if let Some((src, _)) = self.image_at_cursor() {
			return Some(Tap::Image(src));
		}
		Some(Tap::ClearSelection)
	}

	fn touch_tab(&mut self) -> Option<Tap> {
		if let Some(index) = self.tab_close_at_cursor() {
			return Some(Tap::Command(Command::Chrome(
				ChromeCommand::CloseTab(index),
			)));
		}
		self.tab_at_cursor().map(|index| {
			Tap::Command(Command::Chrome(ChromeCommand::SelectTab(index)))
		})
	}

	fn quick_open_tap(&mut self) -> Option<Tap> {
		let point = self.interaction.pointer.cursor();
		let buttons = self.buttons();
		let layout = super::widgets::layout(&buttons);
		layout
			.hit(point)
			.filter(|widget| widget.enabled)
			.map(|widget| Tap::Widget(widget.id))
			.or_else(|| {
				(!self.quick_open_geometry().panel.contains(point.0, point.1))
					.then_some(Tap::CloseQuickOpen)
			})
	}

	/// The first surface that owns the cursor wins; `Some(Surface::None)` stops
	/// the chain because an overlay there must swallow the gesture.
	fn touch_surface(&mut self) -> Surface {
		if self.interaction.overlays.viewer_open() {
			return Surface::Viewer;
		}
		if self.interaction.overlays.modal_open() {
			return Surface::None;
		}
		let (x, y) = self.interaction.pointer.cursor();
		if let Some(surface) = self.floating_surface(x, y) {
			return surface;
		}
		if let Some(surface) = self.overlay_surface(x, y) {
			return surface;
		}
		if let Some(surface) = self.chrome_surface(x, y) {
			return surface;
		}
		self.document_surface(x, y)
	}

	fn floating_surface(&mut self, x: f32, y: f32) -> Option<Surface> {
		let doc = self
			.input_document()
			.filter(|doc| doc.rect.contains(x, y))?;
		let view = doc.view();
		let point = markview_interaction::Point::new(x, y);
		Some(Surface::Floating(
			doc.snapshot.presentation_key,
			view.overflow_pan_target(point),
		))
	}

	fn overlay_surface(&mut self, x: f32, y: f32) -> Option<Surface> {
		if self.interaction.overlays.quick_open.open() {
			let preview = self
				.quick_open_geometry()
				.preview
				.is_some_and(|rect| rect.contains(x, y));
			return Some(if preview {
				Surface::None
			} else {
				Surface::QuickOpen
			});
		}
		// The open list owns the gesture too: nothing behind it pans, so the
		// row its list hangs from cannot move out from under it.
		if self.interaction.overlays.dropdown_open() {
			return Some(Surface::None);
		}
		if self.interaction.panel_open() {
			return Some(if self.pointer_in_panel() {
				Surface::Panel
			} else {
				Surface::None
			});
		}
		None
	}

	fn chrome_surface(&mut self, x: f32, y: f32) -> Option<Surface> {
		if self.pointer_in_folder() {
			return Some(Surface::Folder);
		}
		if self.pointer_in_outline() {
			return Some(Surface::Outline);
		}
		if self.tab_layout().viewport.contains(x, y) {
			return Some(Surface::Tabs);
		}
		None
	}

	fn document_surface(&self, x: f32, y: f32) -> Surface {
		let document = self.document_interaction();
		let point = markview_interaction::Point::new(x, y);
		if !document.contains(point) {
			return Surface::None;
		}
		document
			.overflow_pan_target(
				point,
				self.preferences
					.values
					.stylesheet
					.overflow_scrollbar_metrics(),
			)
			.map_or(Surface::Document, |(block, overflow)| {
				Surface::Overflow(block, overflow)
			})
	}

	/// Returns a native drag on contact or a caption action on release.
	pub(super) fn handle_touch(&mut self, touch: Touch) -> Option<TouchAction> {
		log::debug!("touch {:?} id {}", touch.phase, touch.id);
		let scale = self.dimensions().2;
		let insets = self.insets();
		let point = (
			touch.location.x as f32 / scale - insets[0],
			touch.location.y as f32 / scale - insets[1],
		);
		if markview_platform::touch_layout() {
			self.input_touch(
				touch,
				point,
				self.gestures.gesture.contacts.is_empty(),
			);
		}
		let id = (touch.device_id, touch.id);
		if touch.phase != TouchPhase::Started
			&& !self.gestures.gesture.contacts.contains_key(&id)
		{
			return None;
		}
		self.gestures.mouse_after =
			Some(Instant::now() + Duration::from_millis(500));
		self.interaction.pointer.move_to(point);
		self.frame.pressed = None;
		let window_action = if touch.phase == TouchPhase::Started {
			self.start_touch_contact(id, point)
		} else {
			self.update_touch_contact(id, touch.phase, point)
		};
		if touch.phase == TouchPhase::Ended
			&& self.gestures.gesture.contacts.is_empty()
		{
			self.gestures.coasting = self
				.gestures
				.motion
				.as_mut()
				.is_some_and(|(_, motion)| motion.release(Instant::now()));
		} else if touch.phase == TouchPhase::Cancelled {
			self.gestures.motion = None;
			self.gestures.coasting = false;
			self.gestures.trackpad = None;
		}
		if self.gestures.gesture.contacts.is_empty() {
			self.interaction.widgets.captured = None;
			self.interaction.overlays.viewer.cancel_press();
			self.interaction
				.pointer
				.move_to((f32::NEG_INFINITY, f32::NEG_INFINITY));
		}
		self.refresh_hover();
		self.redraw();
		window_action
	}

	/// Stops the eased scroll of the surface a touch just captured.
	fn cancel_control_scroll(&mut self, surface: Surface) {
		match surface {
			Surface::QuickOpen => {
				self.interaction.overlays.quick_open.cancel_scroll()
			}
			Surface::Panel => self.cancel_panel_scroll(),
			Surface::Folder => self.folder.scroll.cancel(),
			Surface::Outline => {
				self.interaction.overlays.outline.cancel_scroll()
			}
			Surface::Tabs => self.tab_strip.scroll.cancel(),
			Surface::Document => self.folder.start.scroll.cancel(),
			Surface::Floating(key, _) => {
				if let Some(floating) = self
					.input_document()
					.filter(|f| f.snapshot.presentation_key == key)
				{
					floating.scroll.cancel();
				}
			}
			Surface::None | Surface::Overflow(..) | Surface::Viewer => {}
		}
	}

	fn start_touch_contact(
		&mut self,
		id: recognizer::Contact,
		point: Point,
	) -> Option<TouchAction> {
		self.gestures.swipe_distance = 0.0;
		self.gestures.input_drag = false;
		self.gestures.motion = None;
		self.gestures.coasting = false;
		self.gestures.trackpad = None;
		self.readers.session.cancel_scroll_animation();
		self.tab_strip.cancel_drag();
		self.interaction.pointer.release();
		self.interaction.pointer.clear_pressed_image();
		self.interaction.pointer.end_scrollbar();
		self.interaction.panels.set_grab(None);
		self.interaction.panels.sidebar_mut().clear();
		self.interaction.widgets.focus_visible = false;
		self.interaction.reset_clicks();
		self.readers.session.select_all_pending = false;
		let first = self.gestures.gesture.contacts.is_empty();
		let dismissed = first && self.prepare_preview_for_touch(point);
		let window_action = self.touch_window_drag(first, point);
		let mut capture = Capture {
			surface: Surface::None,
			tap: None,
			preview: None,
		};
		if window_action.is_none() {
			capture.surface = self.touch_surface();
			capture.tap = self.touch_tap();
		}
		// A finger that lands on a control owns it: nothing eases under it
		// while the contact decides between a tap and a pan.
		self.cancel_control_scroll(capture.surface);
		if first {
			capture.preview =
				self.preview_hold_target(&capture)
					.map(|target| PreviewHold {
						target,
						anchor: TouchAnchor {
							point,
							revision: (!matches!(
								target,
								PreviewTarget::File(_)
							))
							.then_some(
								self.document_interaction().snapshot.revision,
							),
						},
						deadline: Some(Instant::now() + PREVIEW_HOLD),
					});
		}
		if dismissed {
			capture.tap = None;
		}
		self.frame.pressed = match &capture.tap {
			Some(Tap::Caption(caption)) => Some(*caption),
			_ => None,
		};
		self.interaction.widgets.captured = match &capture.tap {
			Some(Tap::Widget(id) | Tap::FolderEntry(id, _)) => Some(*id),
			Some(Tap::Command(command)) => Some(command.widget_id()),
			_ => None,
		};
		if capture.surface == Surface::Viewer
			&& matches!(&capture.tap, Some(Tap::CloseViewer))
		{
			if first {
				self.interaction
					.overlays
					.viewer
					.send(super::viewer::Message::Press { pointer: point });
			} else {
				self.interaction.overlays.viewer.cancel_press();
			}
		}
		self.gestures.motion = (capture.surface != Surface::Viewer)
			.then_some((capture.surface, Motion::new(Instant::now())));
		self.gestures.gesture.begin(id, point, capture);
		if self.gestures.gesture.drag.is_none() {
			self.gestures.motion = None;
			self.interaction.widgets.captured = None;
			self.frame.pressed = None;
		}
		window_action
	}

	fn touch_window_drag(
		&mut self,
		first: bool,
		point: Point,
	) -> Option<TouchAction> {
		if !markview_platform::client_resize() || !first {
			return None;
		}
		self.tab_metrics.sync(&mut self.ui, &self.readers.labels());
		let layout = self.frame_layout();
		let direction = layout.resize_at(point.0, point.1);
		if direction.is_some() || layout.draggable(point.0, point.1) {
			self.frame.last_click = None;
			Some(TouchAction::Drag(direction))
		} else {
			None
		}
	}

	fn preview_hold_target(&self, capture: &Capture) -> Option<PreviewTarget> {
		let target = match (&capture.tap, capture.surface) {
			(Some(Tap::Link(_)), Surface::Document | Surface::Overflow(..)) => {
				self.document_preview_target(
					self.interaction.pointer.cursor(),
					true,
				)
			}
			(Some(Tap::FolderEntry(_, id)), _) => self
				.folder_preview_path(*id)
				.map(|_| PreviewTarget::File(*id)),
			_ => None,
		}?;
		self.preview_enabled(target).then_some(target)
	}

	fn update_touch_contact(
		&mut self,
		id: recognizer::Contact,
		phase: TouchPhase,
		point: Point,
	) -> Option<TouchAction> {
		match self.gestures.gesture.update(id, phase, point) {
			Some(Gesture::Tap(capture)) => {
				let now = Instant::now();
				if let Some(hold) = capture
					.preview
					.filter(|hold| hold.deadline.is_some_and(|at| at <= now))
				{
					self.begin_touch_preview(hold.target, hold.anchor, now);
					None
				} else {
					self.activate_tap(capture)
				}
			}
			Some(Gesture::Pan(capture, delta)) => {
				self.pan_contact(capture, delta, phase, point);
				None
			}
			Some(Gesture::Pinch {
				factor,
				centre,
				pan,
			}) => {
				self.pinch_viewer(factor, centre, pan);
				None
			}
			None => None,
		}
	}

	#[cfg_attr(
		any(),
		markview::allow_complexity(
			reason = "Keep the flat Tap-to-effect dispatch beside the floating-preview special case; every variant's target must stay visible in one place."
		)
	)]
	fn activate_tap(&mut self, capture: Capture) -> Option<TouchAction> {
		self.interaction.widgets.captured = None;
		if capture.tap != self.touch_tap() {
			return None;
		}
		if let Surface::Floating(key, _) = capture.surface {
			if capture.tap.is_some()
				&& self
					.input_document()
					.is_some_and(|doc| doc.snapshot.presentation_key == key)
			{
				self.pointer_pressed();
				self.pointer_released();
			}
			return None;
		}
		match capture.tap {
			Some(Tap::Input(field)) => {
				self.point_input_touch(
					field,
					self.interaction.pointer.cursor(),
				);
				None
			}
			Some(Tap::Caption(caption)) => Some(TouchAction::Caption(caption)),
			Some(Tap::Command(command)) => {
				self.action(command);
				None
			}
			Some(Tap::Widget(id) | Tap::FolderEntry(id, _)) => {
				let buttons = self.buttons();
				if let Some(button) =
					buttons.iter().find(|b| b.id == id && b.enabled)
				{
					self.action(button.action);
				}
				None
			}
			Some(Tap::Link(link)) => {
				self.open_link_target(&link, false);
				None
			}
			Some(Tap::Image(_)) => {
				self.open_viewer_at_cursor();
				None
			}
			Some(Tap::CloseQuickOpen) => {
				self.close_quick_open();
				None
			}
			Some(Tap::CloseViewer) => {
				self.interaction
					.overlays
					.viewer
					.send(super::viewer::Message::Close);
				None
			}
			Some(Tap::ClearSelection) => {
				self.interaction.clear_selection();
				if !self.outline_pinned_docked() {
					self.interaction.close_outline();
					self.remember_outline_visibility();
				}
				None
			}
			Some(Tap::DismissDropdown) => {
				self.close_dropdown();
				None
			}
			None => None,
		}
	}

	fn pan_contact(
		&mut self,
		capture: Capture,
		delta: Point,
		phase: TouchPhase,
		point: Point,
	) {
		self.interaction.widgets.captured = None;
		if let Some(Tap::Input(field)) = capture.tap
			&& (delta.0 != 0.0 || self.gestures.input_drag)
		{
			self.gestures.input_drag = true;
			self.gestures.motion = None;
			self.point_input_touch(field, point);
			return;
		}
		if capture.surface == Surface::Viewer {
			let (width, height, _) = self.dimensions();
			self.interaction.overlays.viewer.send(
				super::viewer::Message::Pan {
					pointer: point,
					window: (width, height),
				},
			);
			return;
		}
		self.gestures.swipe_distance += delta.0;
		if let Some((_, motion)) = &mut self.gestures.motion {
			motion.sample(delta, Instant::now());
		}
		self.pan_gesture(capture.surface, delta);
		if phase == TouchPhase::Ended {
			self.open_swipe_drawer(capture.surface);
		}
	}

	fn pinch_viewer(&mut self, factor: f32, centre: Point, pan: Point) {
		self.gestures.motion = None;
		if !self.interaction.overlays.viewer_open() {
			return;
		}
		self.interaction.overlays.viewer.cancel_press();
		let (width, height, _) = self.dimensions();
		self.interaction
			.overlays
			.viewer
			.send(super::viewer::Message::Pinch {
				factor,
				centre,
				pan,
				window: (width, height),
			});
	}

	fn open_swipe_drawer(&mut self, surface: Surface) {
		let swipes_drawer =
			matches!(surface, Surface::Document | Surface::Outline)
				|| (matches!(surface, Surface::Panel)
					&& self.interaction.panel == PanelPage::Tabs);
		if !swipes_drawer {
			return;
		}
		let distance = self.gestures.swipe_distance;
		if distance <= -64.0 {
			self.cancel_gestures();
			if self.interaction.panel == PanelPage::Tabs {
				self.action(Command::Chrome(ChromeCommand::Tabs));
			} else if !self.interaction.overlays.outline.open() {
				self.action(Command::Document(DocumentCommand::Outline));
			}
		} else if distance >= 64.0 && self.tab_strip.phone {
			self.cancel_gestures();
			self.interaction.close_outline();
			if self.interaction.panel != PanelPage::Tabs {
				self.action(Command::Chrome(ChromeCommand::Tabs));
			}
		}
	}

	/// Pixel scrolling already carries the OS speed. A stream with
	/// [`Inertia::Native`] also carries the OS's own momentum, so its deltas
	/// are the whole motion: none are eased, none are loaned a lead, and none
	/// are followed by a coast of the reader's own when the stream ends.
	pub(super) fn trackpad_scroll(
		&mut self,
		dx: f32,
		dy: f32,
		phase: TouchPhase,
		inertia: Inertia,
	) {
		let now = Instant::now();
		if phase == TouchPhase::Cancelled {
			self.cancel_gestures();
			self.interaction.pointer.reset_wheel();
			return;
		}
		let new = phase == TouchPhase::Started
			|| self.gestures.trackpad.is_none_or(|(_, last)| {
				now.duration_since(last) > Duration::from_millis(140)
			});
		if new {
			self.cancel_gestures();
			self.readers.session.cancel_scroll_animation();
			self.interaction.pointer.reset_wheel();
			let surface = self.touch_surface();
			self.gestures.trackpad = Some((surface, now));
			if inertia == Inertia::Synthesized {
				self.gestures.motion = Some((surface, Motion::new(now)));
			}
		}
		let surface = self
			.gestures
			.trackpad
			.as_mut()
			.map(|(surface, last)| {
				*last = now;
				*surface
			})
			.unwrap();
		let speed = if matches!(surface, Surface::QuickOpen) {
			1.0
		} else {
			self.scroll_speed()
		};
		let (dx, dy) = (dx * speed, dy * speed);
		self.gestures.coasting = false;
		let shift = self.interaction.pointer.modifiers().shift_key();
		let step = self
			.interaction
			.pointer
			.feed_wheel(dx, dy, now, shift, phase);
		let delta = match step {
			WheelStep::Pending => (0.0, 0.0),
			WheelStep::Travel(WheelAxis::Vertical, _, dy) => {
				if matches!(surface, Surface::Tabs) {
					(dy, 0.0)
				} else {
					(0.0, dy)
				}
			}
			WheelStep::Travel(WheelAxis::Horizontal, dx, dy) => {
				let pan = if dx.abs() >= dy.abs() { dx } else { dy };
				if matches!(
					surface,
					Surface::Tabs
						| Surface::Overflow(..)
						| Surface::Floating(_, Some(_))
				) {
					(pan, 0.0)
				} else {
					(0.0, dy)
				}
			}
		};
		if let Some((_, motion)) = &mut self.gestures.motion {
			motion.sample(delta, now);
		}
		self.pan_gesture(surface, delta);
		// A native stream keeps no `Motion`, so its release coasts nothing.
		if phase == TouchPhase::Ended {
			self.gestures.coasting = self
				.gestures
				.motion
				.as_mut()
				.is_some_and(|(_, motion)| motion.release(now));
		}
		self.redraw();
	}

	/// Whether a pointer-driven interaction — a scrollbar drag, a text
	/// selection drag, a viewer grab — owns the input right now. Direct
	/// Manipulation's stream yields to it: two inputs must never fight over
	/// the offset.
	pub(super) fn pointer_owns_input(&self) -> bool {
		self.preview_captured()
			|| self.interaction.pointer.scrollbar().is_some()
			|| self.interaction.panels.sidebar().drag().is_some()
			|| (self.interaction.pointer.drag().is_some()
				&& self.interaction.pointer.dragged())
			|| self
				.interaction
				.overlays
				.viewer()
				.is_some_and(|viewer| viewer.grabbing())
	}

	/// Abandons the viewport: the OS cancels its running gesture and the
	/// stream's bookkeeping ends, so no stale delta can speak for a view
	/// that focus loss, a resize, a reload or a tab switch replaced.
	pub(super) fn abandon_dm(&mut self) {
		if let Some(dm) = self.dm.as_mut() {
			dm.abandon();
		}
	}

	pub(super) fn advance_gestures(&mut self, now: Instant) -> bool {
		if !self.gestures.coasting {
			return false;
		}
		let next =
			self.gestures.motion.as_mut().and_then(|(surface, motion)| {
				motion.advance(now).map(|delta| (*surface, delta))
			});
		if let Some((surface, delta)) = next {
			let before = self.touch_offset(surface);
			self.pan_gesture(surface, delta);
			self.gestures.coasting = before != self.touch_offset(surface);
			self.redraw();
		} else {
			self.gestures.coasting = false;
		}
		self.gestures.coasting
	}

	fn touch_offset(&mut self, surface: Surface) -> Point {
		match surface {
			Surface::None | Surface::Viewer => (0.0, 0.0),
			Surface::Floating(key, overflow) => self
				.input_document()
				.filter(|f| f.snapshot.presentation_key == key)
				.map_or((0.0, 0.0), |f| {
					(
						overflow
							.and_then(|key| f.horizontal.get(&key))
							.copied()
							.unwrap_or(0.0),
						f.scroll.offset(),
					)
				}),
			Surface::Document => (
				0.0,
				if self.readers.session.path.is_none()
					&& self.readers.session.display.snapshot.blocks.is_empty()
				{
					self.folder.start.scroll.offset()
				} else {
					self.readers.session.scrolling.offset
				},
			),
			Surface::Overflow(bi, oi) => (
				*self
					.readers
					.session
					.display
					.horizontal
					.get(&(bi, oi))
					.unwrap_or(&0.0),
				self.readers.session.scrolling.offset,
			),
			Surface::Tabs => (self.tab_strip.scroll.offset(), 0.0),
			Surface::Outline => {
				(0.0, self.interaction.overlays.outline.scroll_offset())
			}
			Surface::Folder => (0.0, self.folder.scroll.offset()),
			Surface::QuickOpen => {
				(0.0, self.interaction.overlays.quick_open.scroll())
			}
			Surface::Panel => (
				0.0,
				self.panel_scroll_range().map_or(0.0, |(scroll, _)| scroll),
			),
		}
	}

	fn pan_gesture(&mut self, surface: Surface, (dx, dy): Point) {
		if matches!(surface, Surface::Floating(..)) && dy != 0.0 {
			self.interaction.overlays.quick_open.preview.follow_end = false;
		}
		match surface {
			Surface::None | Surface::Viewer => {}
			Surface::Floating(key, overflow) => {
				if let Some(floating) = self
					.input_document()
					.filter(|f| f.snapshot.presentation_key == key)
				{
					floating.pan(overflow, -dx, -dy);
				}
			}
			Surface::QuickOpen => {
				let list = self.quick_open_list();
				self.interaction.overlays.quick_open.set_scroll(
					(list.scroll - dy).clamp(0.0, list.max_scroll()),
				);
				self.interaction.widgets.captured = None;
			}
			Surface::Panel => self.scroll_panel(-dy),
			Surface::Outline => self.scroll_outline(-dy),
			Surface::Folder => self.scroll_folder(-dy),
			Surface::Tabs => {
				let layout = self.tab_layout();
				self.tab_strip.scroll.set_max(layout.max_scroll);
				self.tab_strip.scroll.pan_by(-dx);
			}
			Surface::Overflow(bi, oi) if dx != 0.0 => {
				if let Some(overflow) = self
					.readers
					.session
					.display
					.snapshot
					.blocks
					.get(bi)
					.and_then(|block| block.layout.overflow.get(oi))
				{
					let offset = self
						.readers
						.session
						.display
						.horizontal
						.entry((bi, oi))
						.or_default();
					*offset = (*offset - dx).clamp(
						0.0,
						(overflow.content_width - overflow.rect.w).max(0.0),
					);
				}
			}
			Surface::Document | Surface::Overflow(..) => self.scroll_by(-dy),
		}
	}
}

#[cfg(test)]
mod tests;
