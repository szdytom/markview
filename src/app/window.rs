use crate::cli::Mode;
use crate::state::{
	ChromeCommand, DocumentCommand, ExportCommand, SettingsCommand,
};
use crate::state::{Command, Selection, WheelAxis, WheelStep};
use log::{error, info};
use markview_platform::event::{
	ElementState, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent,
};
use std::time::{Duration, Instant};
use winit::monitor::Fullscreen;
use winit::{
	dpi::PhysicalSize,
	event_loop::ActiveEventLoop,
	keyboard::{Key, NamedKey},
	window::{Window, WindowId},
};

use super::modal::Message;
use super::viewer::Message as ViewerMessage;
use super::{App, frame::Caption};

#[cfg(test)]
mod tests;

/// What the app asks of the loop it runs under.
///
/// `ActiveEventLoop` is the only real implementation; a test drives the app
/// without a window server by handing it a stub instead, which is why the
/// handlers below name this rather than the concrete type.
pub(super) trait Loop {
	fn exit(&self);
	fn activate(&self, _: &dyn Window, _: Option<String>) {}
	fn new_window(&self) -> anyhow::Result<()> {
		super::single_instance::spawn(None, true)
	}
	fn window_drag(
		&self,
		window: Option<&dyn Window>,
		direction: Option<winit::window::ResizeDirection>,
	) {
		if let Some(window) = window {
			let result = direction.map_or_else(
				|| window.drag_window(),
				|direction| window.drag_resize_window(direction),
			);
			if let Err(error) = result {
				log::debug!("Cannot start window drag: {error}");
			}
		}
	}
	fn window_action(&self, window: Option<&dyn Window>, caption: Caption) {
		if caption == Caption::Close {
			self.exit();
		} else if let Some(window) = window {
			match caption {
				Caption::Minimize => window.set_minimized(true),
				Caption::Expand if markview_platform::native_buttons() => {
					window.set_fullscreen(
						window
							.fullscreen()
							.is_none()
							.then_some(Fullscreen::Borderless(None)),
					)
				}
				Caption::Expand => window.set_maximized(!window.is_maximized()),
				Caption::Close => unreachable!(),
			}
		}
	}
}
impl Loop for &dyn ActiveEventLoop {
	fn activate(&self, window: &dyn Window, token: Option<String>) {
		markview_platform::activate_window(*self, window, token);
	}
	fn exit(&self) {
		ActiveEventLoop::exit(*self);
	}
}

impl<P: super::SendEvent> App<P> {
	pub(super) fn android_back(&mut self) {
		if self.dismiss_touch_preview() {
			return;
		}
		if self.interaction.overlays.quick_open.open() {
			self.close_quick_open();
		} else if self.readers.session.search.open {
			self.close_search();
		} else if self.interaction.panel_open()
			|| self.interaction.overlays.viewer_open()
			|| self.interaction.overlays.outline.open()
			|| self.folder.open
			|| self.interaction.overlays.modal_open()
		{
			self.key_pressed(&Key::Named(NamedKey::Escape));
		} else if let Err(error) =
			markview_platform::android::call_string("backgroundTask", "")
		{
			log::warn!("Android back: {error}");
		}
	}

	pub(super) fn handle_window_event(
		&mut self,
		event_loop: &impl Loop,
		_: WindowId,
		event: WindowEvent,
	) {
		self.capture_focus_before_input(&event);
		self.interrupt_tab_cycle(&event);
		if self.before_window_input(event_loop, &event)
			|| self.window_state_event(event_loop, &event)
		{
			return;
		}
		match event {
			WindowEvent::Touch(touch) => {
				self.dispatch_touch(event_loop, touch);
			}
			WindowEvent::DroppedFile(path) => self.open(path),
			WindowEvent::ModifiersChanged(m) => {
				self.interaction.pointer.set_modifiers(m.state());
			}
			WindowEvent::CursorMoved { position, .. } => {
				self.pointer_moved(position);
			}
			WindowEvent::CursorLeft { .. } => {
				self.pointer_left();
			}
			WindowEvent::MouseInput {
				button: MouseButton::Middle,
				state: ElementState::Pressed,
				..
			} => {
				self.middle_pressed();
			}
			WindowEvent::MouseInput {
				button: MouseButton::Left,
				state: ElementState::Pressed,
				..
			} => {
				self.pointer_pressed();
			}
			WindowEvent::MouseInput {
				button: MouseButton::Left,
				state: ElementState::Released,
				..
			} => {
				self.pointer_released();
			}
			WindowEvent::MouseWheel { delta, phase, .. } => {
				self.scroll_event(delta, phase);
			}
			WindowEvent::KeyboardInput { event, .. }
				if event.state == ElementState::Pressed =>
			{
				self.dispatch_key(event_loop, &event.logical_key, event.repeat);
			}
			_ => {}
		}
	}
	/// Keeps the focused search box with its tab before input clears it.
	fn capture_focus_before_input(&mut self, event: &WindowEvent) {
		let pressed = matches!(
			event,
			WindowEvent::MouseInput {
				state: ElementState::Pressed,
				..
			} | WindowEvent::KeyboardInput {
				event: markview_platform::event::KeyEvent {
					state: ElementState::Pressed,
					..
				},
				..
			}
		);
		if pressed {
			self.capture_search_focus();
		}
	}

	fn before_window_input(
		&mut self,
		event_loop: &impl Loop,
		event: &WindowEvent,
	) -> bool {
		if let WindowEvent::KeyboardInput { event, .. } = event
			&& event.state == ElementState::Pressed
			&& self.before_window_key(&event.logical_key)
		{
			return true;
		}
		if self.tooltip_event(event)
			|| self.frame_event(event_loop, event)
			|| self.viewer_event(event)
		{
			return true;
		}
		if !self.interaction.overlays.modal_open()
			&& let WindowEvent::KeyboardInput { event, .. } = event
			&& event.state == ElementState::Pressed
			&& (self.quick_open_shortcut(&event.logical_key)
				|| self.quick_open_key(&event.logical_key)
				|| (!self.interaction.overlays.quick_open.open()
					&& self.search_window_key(event)))
		{
			return true;
		}
		self.input_event(event)
	}

	fn before_window_key(&mut self, key: &Key) -> bool {
		if markview_platform::touch_layout()
			&& *key == Key::Named(NamedKey::BrowserBack)
		{
			self.android_back();
			return true;
		}
		self.dismiss_preview_on_escape(key)
	}

	fn search_window_key(
		&mut self,
		event: &markview_platform::event::KeyEvent,
	) -> bool {
		let primary = if markview_platform::command_key() {
			self.interaction.pointer.modifiers().meta_key()
		} else {
			self.interaction.pointer.modifiers().control_key()
				&& !self.interaction.pointer.modifiers().alt_key()
		};
		if primary
			&& matches!(&event.logical_key, Key::Character(c) if c.eq_ignore_ascii_case("f"))
		{
			self.open_search();
			return true;
		}
		if self.readers.session.search.open
			&& !self.readers.session.search.input.is_composing()
		{
			if event.logical_key == Key::Named(NamedKey::F3) {
				self.navigate_search(
					self.interaction.pointer.modifiers().shift_key(),
				);
				return true;
			}
			if event.logical_key == Key::Named(NamedKey::Escape) {
				self.close_search();
				return true;
			}
		}
		false
	}

	fn dispatch_touch(
		&mut self,
		event_loop: &impl Loop,
		touch: markview_platform::event::Touch,
	) {
		let action = self.handle_touch(touch);
		if markview_platform::client_resize() {
			let drag = match action {
				Some(super::gestures::TouchAction::Drag(direction)) => {
					Some(direction)
				}
				_ => None,
			};
			if let Some(direction) = drag {
				event_loop.window_drag(self.window.as_deref(), direction);
			}
		}
		if let Some(super::gestures::TouchAction::Caption(caption)) = action {
			event_loop.window_action(self.window.as_deref(), caption);
		}
	}

	fn window_resized(&mut self, width: u32, height: u32) {
		self.cancel_gestures();
		self.tab_strip.reveal_active = true;
		let scale = self.dimensions().2;
		if let Some(dm) = self.dm.as_mut() {
			// The layout changes under the gesture, so it is
			// abandoned and the offset clamps with the reflow.
			dm.abandon();
			dm.resize(width, height, scale);
		}
		if let Some(r) = &mut self.renderer {
			// Queued resize events can describe sizes the window has already left.
			let size = self
				.window
				.as_ref()
				.map_or(PhysicalSize::new(width, height), |window| {
					window.surface_size()
				});
			r.resize(size.width, size.height);
		}
		if width > 0 && height > 0 {
			let insets = self.insets();
			self.reconcile_drawers(
				width as f32 / scale - insets[0] - insets[2],
			);
			self.update_media();
			self.reveal_panel_focus();
			self.worker
				.prioritize(self.readers.session.coverage(self.viewport()));
			self.reflow_at = Some(Instant::now() + Duration::from_millis(40));
			self.redraw();
		}
	}

	fn scale_changed(&mut self, scale_factor: f64) {
		self.cancel_gestures();
		self.tab_strip.reveal_active = true;
		info!("Display scale (DPR) changed: {scale_factor:.3}");
		if let (Some(dm), Some(window)) =
			(self.dm.as_mut(), self.window.as_ref())
		{
			dm.abandon();
			let size = window.surface_size();
			dm.resize(size.width, size.height, scale_factor as f32);
		}
		if let Some(r) = &mut self.renderer {
			r.clear_raster_cache();
		}
		self.reconcile_drawers(self.dimensions().0);
		self.reflow_at = Some(Instant::now());
		self.redraw();
	}

	fn middle_pressed(&mut self) {
		self.dismiss_hover_preview();
		if self.middle_press_quick_access() {
			return;
		}
		if self.pointer_in_folder() || self.phone_folder_open() {
			let controls = self.ui_layout();
			if let Some(widget) =
				controls.hit.hit(self.interaction.pointer.cursor())
				&& let Command::Chrome(ChromeCommand::FolderEntry(index)) =
					widget.message
			{
				self.open_folder_entry_background(index);
			}
			return;
		}
		if !self.interaction.panel_open()
			&& !self.interaction.overlays.modal_open()
			&& !self.pointer_in_outline()
			&& !self.pointer_in_folder()
		{
			if let Some(index) = self.tab_at_cursor() {
				self.action(Command::Chrome(ChromeCommand::CloseTab(index)));
			} else if let Some(link) = self.link_target_at(
				self.interaction.pointer.cursor().0,
				self.interaction.pointer.cursor().1,
			) {
				self.open_link_target(&link, true);
			}
		}
	}

	fn window_unfocused(&mut self) {
		if let Some(native) = &self.native_frame {
			native.cancel();
		}
		self.frame.focused = false;
		if let Some(doc) =
			&mut self.interaction.overlays.quick_open.preview.document
		{
			let focused = doc.focused();
			doc.input(markview_interaction::ViewInput::Cancel);
			doc.state.focused = focused;
			doc.scroll.cancel();
		}
		self.frame.hover = None;
		self.frame.pressed = None;
		self.frame.last_click = None;
		self.cancel_gestures();
		// The gesture dies with the focus: the OS cancels it, and
		// the page is still when the window is revisited.
		self.abandon_dm();
		self.interaction.widgets.focus_visible = false;
		self.tab_strip.cancel_drag();
		self.interaction.widgets.captured = None;
		self.interaction.pointer.cancel();
		self.interaction.panels.set_grab(None);
		self.folder.grab = None;
		self.interaction.panels.sidebar_mut().clear();
		self.interaction.pointer.set_modifiers(Default::default());
		self.dismiss_preview();
		self.refresh_hover();
		self.redraw();
	}

	#[cfg_attr(
		any(),
		markview::allow_complexity(
			reason = "Keep wheel ownership, axis locking and native or coasting input together; interrupted streams must be abandoned before a new target receives deltas."
		)
	)]
	fn scroll_event(
		&mut self,
		delta: MouseScrollDelta,
		phase: markview_platform::event::TouchPhase,
	) {
		if self.gestures.touch_active() {
			return;
		}
		self.dismiss_tooltip();
		if self.interaction.overlays.quick_open.open() {
			let (dx, dy) = super::pointer::wheel_pixels(
				delta,
				self.wheel_notch,
				1.0,
				self.dimensions().2,
				self.viewport_size(),
			);
			if self.preview_captured() {
				return;
			}
			if matches!(delta, MouseScrollDelta::PixelDelta(_)) {
				self.trackpad_event(dx, dy, phase);
				return;
			}
			self.cancel_gestures();
			let (x, y) = self.interaction.pointer.cursor();
			if self
				.input_document()
				.is_some_and(|doc| doc.rect.contains(x, y))
			{
				self.document_wheel(
					dx * self.scroll_speed(),
					dy * self.scroll_speed(),
					phase,
					super::pointer::wheel_mode(delta),
				);
				return;
			}
			// The result list uses the desktop wheel speed.
			self.wheel_quick_open(self.animations.scrolls.wheel(
				-dy,
				Instant::now(),
				super::pointer::wheel_mode(delta),
			));
			return;
		}
		if self.readers.session.search.open
			&& self.interaction.pointer.cursor().1
				>= self.dimensions().1 - self.bottom()
		{
			return;
		}
		if self.interaction.overlays.modal_open() {
			return;
		}
		// An open option list owns the wheel wherever the pointer
		// rests, so the page behind it never scrolls out from under the
		// row the list hangs from. One notch of travel moves the list
		// one option, whatever the reader's own scroll speed is. A
		// chord with a modifier belongs to the reader, as it does for
		// the list's own keys.
		//
		// Owning the wheel also means the page's gesture is fed
		// nothing while the list is open, so it is put away here: the
		// wheel event that follows the list's close starts a fresh
		// page gesture instead of waking a stale one.
		if self.interaction.overlays.dropdown_open()
			&& !self.interaction.pointer.modifiers().control_key()
			&& !self.interaction.pointer.modifiers().meta_key()
		{
			self.interaction.pointer.reset_wheel();
			// One detent is one option, so a line delta counts
			// options directly: the desktop's lines-per-notch value
			// sizes the page's scroll, not the list's highlight, and
			// letting it in would move three options per detent on
			// the platforms that ship a three-line notch. A
			// trackpad's pixel travel still accumulates to a notch.
			let travel = match delta {
				MouseScrollDelta::LineDelta(_, y) => y * super::dropdown::NOTCH,
				MouseScrollDelta::PixelDelta(_) => {
					super::pointer::wheel_pixels(
						delta,
						self.wheel_notch,
						1.0,
						self.dimensions().2,
						self.viewport_size(),
					)
					.1
				}
				_ => 0.0,
			};
			self.wheel_dropdown(-travel);
			return;
		}
		let (dx, dy) = super::pointer::wheel_pixels(
			delta,
			self.wheel_notch,
			1.0,
			self.dimensions().2,
			self.viewport_size(),
		);
		if matches!(delta, MouseScrollDelta::PixelDelta(_)) {
			if self.interaction.pointer.modifiers().control_key()
				|| self.interaction.pointer.modifiers().meta_key()
			{
				// TODO: implement viewport zoom without changing the document layout.
			} else {
				self.trackpad_event(dx, dy, phase);
			}
			return;
		}
		let (dx, dy) = (dx * self.scroll_speed(), dy * self.scroll_speed());
		self.cancel_gestures();
		let request = self.animations.scrolls.wheel(
			-dy,
			Instant::now(),
			super::pointer::wheel_mode(delta),
		);
		if self.interaction.panel_open() {
			if self.pointer_in_panel() {
				self.wheel_panel(request);
			}
			return;
		}
		if self.pointer_in_folder() {
			self.wheel_folder(request);
			return;
		}
		if self.pointer_in_outline() {
			self.wheel_outline(request);
			return;
		}
		if self.scroll_tabs(self.animations.scrolls.wheel(
			if dx.abs() > dy.abs() { -dx } else { -dy },
			Instant::now(),
			super::pointer::wheel_mode(delta),
		)) {
			return;
		}
		if self.interaction.pointer.modifiers().control_key()
			|| self.interaction.pointer.modifiers().meta_key()
		{
			self.action(if dy > 0.0 {
				Command::Settings(SettingsCommand::Larger)
			} else {
				Command::Settings(SettingsCommand::Smaller)
			});
		} else {
			self.document_wheel(
				dx,
				dy,
				phase,
				super::pointer::wheel_mode(delta),
			);
		}
	}

	fn trackpad_event(
		&mut self,
		dx: f32,
		dy: f32,
		phase: markview_platform::event::TouchPhase,
	) {
		// macOS delivers its momentum inside the pixel deltas;
		// every other desktop's pixel stream asks the reader
		// to coast on its own when the stream ends.
		let inertia = if markview_platform::native_scroll_inertia() {
			super::gestures::Inertia::Native
		} else {
			super::gestures::Inertia::Synthesized
		};
		self.trackpad_scroll(dx, dy, phase, inertia);
	}
	fn document_wheel(
		&mut self,
		dx: f32,
		dy: f32,
		phase: markview_platform::event::TouchPhase,
		mode: markview_interaction::WheelMode,
	) {
		let now = Instant::now();
		let shift = self.interaction.pointer.modifiers().shift_key();
		match self
			.interaction
			.pointer
			.feed_wheel(dx, dy, now, shift, phase)
		{
			// Nothing to move: the direction is not decided yet,
			// or the event carried no motion.
			WheelStep::Pending => {}
			WheelStep::Travel(WheelAxis::Vertical, _, dy) => {
				self.scroll_wheel(-dy, mode);
			}
			WheelStep::Travel(WheelAxis::Horizontal, dx, dy) => {
				// A sideways gesture pans the block under the
				// pointer; Shift+wheel asks for sideways motion
				// with a mostly vertical wheel. With no block to
				// pan, the vertical motion the gesture carries
				// still scrolls the page rather than being
				// dropped; a purely sideways gesture has neither a
				// target nor vertical motion to apply.
				let pan = if dx.abs() >= dy.abs() { -dx } else { -dy };
				if !self.horizontal_by(pan) {
					self.scroll_wheel(-dy, mode);
				}
			}
		}
	}
	pub(super) fn tab_cycle_chord(&self, key: &Key) -> bool {
		let modifiers = self.interaction.pointer.modifiers();
		modifiers.control_key()
			&& !modifiers.alt_key()
			&& !modifiers.meta_key()
			&& *key == Key::Named(NamedKey::Tab)
	}

	pub(super) fn tab_cycle_keeps_cycle(&self, key: &Key) -> bool {
		self.tab_cycle_chord(key)
			|| matches!(
				key,
				Key::Named(
					NamedKey::Shift
						| NamedKey::Control
						| NamedKey::Alt
						| NamedKey::Meta
				)
			)
	}

	fn interrupt_tab_cycle(&mut self, event: &WindowEvent) {
		if !self.readers.cycling() {
			return;
		}
		match event {
			WindowEvent::ModifiersChanged(modifiers)
				if !modifiers.state().control_key() =>
			{
				self.commit_tab_cycle();
			}
			WindowEvent::KeyboardInput { event, .. }
				if event.state == ElementState::Pressed =>
			{
				if !self.tab_cycle_keeps_cycle(&event.logical_key) {
					self.commit_tab_cycle();
				}
			}
			WindowEvent::MouseInput { .. }
			| WindowEvent::MouseWheel { .. }
			| WindowEvent::Touch(_)
			| WindowEvent::DroppedFile(_)
			| WindowEvent::Focused(false) => self.commit_tab_cycle(),
			_ => {}
		}
	}

	/// Ends a held cycle and records the tab it settled on.
	fn commit_tab_cycle(&mut self) {
		self.readers.commit_cycle();
		self.visit_active();
	}

	pub(super) fn cycle_tab(&mut self, backwards: bool) {
		let Some(index) = self.readers.cycle(!backwards) else {
			return;
		};
		if !self.select_tab_untracked(index) {
			self.restore_search_focus();
		}
	}

	#[cfg_attr(
		any(),
		markview::allow_complexity(
			reason = "Keep the flat application shortcut map beside per-command focus guards; pending select-all and modal ownership must precede command effects."
		)
	)]
	fn dispatch_key(
		&mut self,
		event_loop: &impl Loop,
		key: &Key,
		repeat: bool,
	) {
		if self.preview_key(key) {
			return;
		}
		self.cancel_gestures();
		self.interaction.widgets.focus_visible = true;
		let modifiers = self.interaction.pointer.modifiers();
		let command = modifiers.control_key() || modifiers.meta_key();
		// A confirmation answers to Tab, Enter and Escape only.
		if self.interaction.overlays.modal_open()
			&& (command
				|| !matches!(
					key,
					Key::Named(
						NamedKey::Tab | NamedKey::Enter | NamedKey::Escape
					)
				)) {
			return;
		}
		if self.tab_cycle_chord(key) {
			if !self.panel_has_focus() {
				let backwards =
					self.interaction.pointer.modifiers().shift_key();
				self.cycle_tab(backwards);
			}
			return;
		}
		if command {
			if let Key::Character(c) = key {
				match c.to_lowercase().as_str() {
					"n" if markview_platform::desktop_cli()
						&& !repeat
						&& !modifiers.alt_key()
						&& !modifiers.shift_key() =>
					{
						if let Err(error) = event_loop.new_window() {
							self.notify(&error.to_string(), true, 4);
						}
					}
					"a" if !self.panel_has_focus() => {
						if self.readers.session.layout_pending {
							self.interaction.clear_selection();
							self.readers.session.select_all_pending = true;
							self.redraw();
							return;
						}
						self.interaction.selection =
							self.readers.session.display.snapshot.select_all(
								self.readers.session.accepted_revision,
							);
						self.redraw();
					}
					"c" if !self.panel_has_focus() => self.copy_selection(),
					"v" if !self.panel_has_focus() => self.paste_markdown(),
					"w" if !self.panel_has_focus() => {
						self.action(Command::Chrome(ChromeCommand::CloseTab(
							self.readers.active(),
						)))
					}
					"," => {
						self.action(Command::Chrome(ChromeCommand::Settings))
					}
					"b" if !self.panel_has_focus() => {
						self.action(Command::Document(DocumentCommand::Outline))
					}
					"o" if modifiers.shift_key()
						&& !markview_platform::unified_open()
						&& !self.panel_has_focus() =>
					{
						self.action(Command::Chrome(ChromeCommand::OpenFolder))
					}
					"o" if !modifiers.shift_key()
						&& !self.panel_has_focus() =>
					{
						self.action(Command::Document(DocumentCommand::Open))
					}
					"r" if markview_platform::folder_reveal()
						&& self.interaction.pointer.modifiers().alt_key()
						&& !self
							.interaction
							.pointer
							.modifiers()
							.shift_key()
						&& !self.panel_has_focus() =>
					{
						self.action(Command::Chrome(
							ChromeCommand::RevealFolder,
						))
					}
					"t" => {
						self.action(Command::Document(DocumentCommand::NewPage))
					}
					"e" => self.action(Command::Export(ExportCommand::Export)),
					"-" => {
						self.action(Command::Settings(SettingsCommand::Smaller))
					}
					"+" | "=" => {
						self.action(Command::Settings(SettingsCommand::Larger))
					}
					"[" => self
						.action(Command::Settings(SettingsCommand::Narrower)),
					"]" => {
						self.action(Command::Settings(SettingsCommand::Wider))
					}
					"l" => {
						self.action(Command::Settings(SettingsCommand::Align))
					}
					"h" => {
						self.action(Command::Settings(SettingsCommand::Hyphens))
					}
					"q" => event_loop.exit(),
					_ => {}
				}
			}
		} else {
			self.press_unmodified(event_loop, key);
		}
	}

	pub(super) fn redraw_event(&mut self, event_loop: &impl Loop) {
		if let Err(e) = self.render(event_loop) {
			let message = self
				.preferences
				.values
				.lang()
				.status_rendering_failed(format!("{e:#}"));
			self.status.set_error(true);
			self.status.set_message(message.clone());
			error!("{message}");
			if self.args.mode == Mode::Smoke {
				self.fatal = Some(message);
				event_loop.exit();
			}
		}
	}

	fn window_state_event(
		&mut self,
		event_loop: &impl Loop,
		event: &WindowEvent,
	) -> bool {
		match event {
			WindowEvent::CloseRequested => event_loop.exit(),
			WindowEvent::Moved(_) => {
				self.frame.last_click = None;
				self.sync_refresh_rate();
			}
			WindowEvent::Resized(PhysicalSize { width, height }) => {
				self.sync_refresh_rate();
				self.window_resized(*width, *height);
			}
			WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
				self.sync_refresh_rate();
				self.scale_changed(*scale_factor);
			}
			WindowEvent::Occluded(false) => self.redraw(),
			WindowEvent::ThemeChanged(_) if self.args.mode == Mode::Window => {
				self.apply_saved_settings();
			}
			WindowEvent::Focused(true) => {
				self.wheel_notch = markview_platform::wheel_notch();
				self.frame.focused = true;
				self.redraw();
			}
			WindowEvent::Focused(false) => {
				self.window_unfocused();
			}
			WindowEvent::RedrawRequested => {
				self.redraw_event(event_loop);
			}
			_ => return false,
		}
		true
	}

	/// Routes one unmodified key press through the owners of input, then
	/// answers the quit shortcut itself.
	///
	/// A chord with a modifier never reaches here; the caller answers those
	/// first. Inside, an open option list and the settings panel come before
	/// the shortcut, so a key they own never quits the reader.
	pub(super) fn press_unmodified(
		&mut self,
		event_loop: &impl Loop,
		key: &Key,
	) {
		if !self.key_pressed(key) && *key == Key::Character("q".into()) {
			event_loop.exit();
		}
	}
	/// The viewer captures input after window controls.
	pub(super) fn viewer_event(&mut self, event: &WindowEvent) -> bool {
		if !self.interaction.overlays.viewer_open() {
			return false;
		}
		if matches!(event, WindowEvent::Touch(_)) {
			return false;
		}
		self.refresh_viewer();
		let (width, height, scale) = self.dimensions();
		let insets = self.insets();
		match event {
			WindowEvent::CursorMoved { position, .. } => {
				self.interaction.pointer.move_to((
					position.x as f32 / scale - insets[0],
					position.y as f32 / scale - insets[1],
				));
				let pointer = self.interaction.pointer.cursor();
				self.interaction.overlays.viewer.send(ViewerMessage::Pan {
					pointer,
					window: (width, height),
				});
			}
			WindowEvent::CursorLeft { .. } => {
				let grabbing = self
					.interaction
					.overlays
					.viewer()
					.is_some_and(|viewer| viewer.grabbing());
				if !grabbing {
					self.interaction
						.pointer
						.move_to((f32::NEG_INFINITY, f32::NEG_INFINITY));
				}
			}
			WindowEvent::MouseInput {
				button: MouseButton::Left,
				state,
				..
			} => match state {
				ElementState::Pressed => {
					let pointer = self.interaction.pointer.cursor();
					self.interaction
						.overlays
						.viewer
						.send(ViewerMessage::Press { pointer });
				}
				ElementState::Released => {
					self.interaction
						.overlays
						.viewer
						.send(ViewerMessage::Release);
				}
			},
			WindowEvent::MouseWheel { .. }
			| WindowEvent::PinchGesture { .. } => {
				if !self.viewer_zoom(event, (width, height)) {
					return true;
				}
			}
			WindowEvent::KeyboardInput { event, .. } => {
				if event.state == ElementState::Pressed {
					self.key_pressed(&event.logical_key);
				}
			}
			WindowEvent::MouseInput { .. }
			| WindowEvent::Ime(_)
			| WindowEvent::PanGesture { .. }
			| WindowEvent::RotationGesture { .. }
			| WindowEvent::DoubleTapGesture { .. } => return true,
			WindowEvent::Focused(false) => {
				self.interaction.overlays.viewer.cancel_press();
				return false;
			}
			_ => return false,
		}
		self.refresh_hover();
		self.redraw();
		true
	}

	fn viewer_zoom(&mut self, event: &WindowEvent, window: (f32, f32)) -> bool {
		let factor = match event {
			WindowEvent::MouseWheel { delta, .. } => match delta {
				MouseScrollDelta::LineDelta(_, y) => (0.2 * y).exp(),
				MouseScrollDelta::PixelDelta(p) => (p.y as f32 / 240.).exp(),
				_ => 1.0,
			},
			WindowEvent::PinchGesture { delta, phase, .. }
				if *phase != TouchPhase::Cancelled =>
			{
				let factor = (1. + delta) as f32;
				if !factor.is_finite() || factor <= 0. || factor == 1. {
					return false;
				}
				factor
			}
			_ => return false,
		};
		let pointer = self.interaction.pointer.cursor();
		let pointer = if pointer.0.is_finite() && pointer.1.is_finite() {
			pointer
		} else {
			(window.0 / 2., window.1 / 2.)
		};
		self.interaction.overlays.viewer.send(ViewerMessage::Zoom {
			factor,
			pointer,
			window,
		});
		true
	}

	/// Routes one unmodified key press, with no window server involved,
	/// reporting whether an owner took the key.
	///
	/// A chord with a modifier is the reader's and never reaches here; the
	/// caller answers those first. An open option list comes before the
	/// settings panel's own guard, which would otherwise swallow the keys
	/// that move it. A key no owner takes comes back as `false`, which is
	/// what lets the caller answer it last.
	pub(super) fn key_pressed(&mut self, key: &Key) -> bool {
		if self.overlay_key(key) {
			return true;
		}
		match key {
			Key::Character(c)
				if c == "/"
					&& !self.interaction.pointer.modifiers().control_key()
					&& !self.interaction.pointer.modifiers().meta_key()
					&& !self.interaction.pointer.modifiers().alt_key() =>
			{
				self.open_new_search();
			}
			Key::Named(NamedKey::ArrowDown)
				if self
					.interaction
					.outline_owns_keyboard(self.outline_pinned_docked()) =>
			{
				self.move_outline(1)
			}
			Key::Named(NamedKey::ArrowUp)
				if self
					.interaction
					.outline_owns_keyboard(self.outline_pinned_docked()) =>
			{
				self.move_outline(-1)
			}
			Key::Named(NamedKey::Tab) => {
				self.navigate_focus();
			}
			Key::Named(NamedKey::Enter) => {
				let buttons = self.buttons();
				if let Some(action) = self.interaction.enter_action_pinned(
					buttons
						.iter()
						.filter(|b| b.enabled)
						.map(|b| (b.id, b.action)),
					self.outline_pinned_docked(),
				) {
					self.action(action);
				}
			}
			Key::Named(NamedKey::Escape) => {
				self.escape_key();
			}
			_ => return self.document_key(key),
		}
		true
	}
	fn overlay_key(&mut self, key: &Key) -> bool {
		if self.interaction.overlays.quick_open.open() {
			self.quick_open_key(key);
			return true;
		}
		if self.interaction.overlays.viewer_open() {
			if key == &Key::Named(NamedKey::Escape) {
				self.interaction.overlays.viewer.send(ViewerMessage::Close);
				self.refresh_hover();
				self.redraw();
			}
			return true;
		}
		// An open option list owns the keys while it is up. A key it hands
		// back still reaches the page behind it.
		if self.interaction.overlays.dropdown_open() && self.dropdown_key(key) {
			self.redraw();
			return true;
		}
		if self.phone_folder_open() && self.folder_key(key) {
			return true;
		}
		if self.panel_has_focus()
			&& !matches!(
				key,
				Key::Named(NamedKey::Tab | NamedKey::Enter | NamedKey::Escape)
			) {
			return true;
		}
		self.folder_key(key)
	}

	fn document_key(&mut self, key: &Key) -> bool {
		match key {
			Key::Named(NamedKey::ArrowDown) => {
				self.scroll_step(self.line_step())
			}
			Key::Named(NamedKey::ArrowUp) => {
				self.scroll_step(-self.line_step())
			}
			Key::Named(NamedKey::PageDown) => self.page_step(true),
			Key::Character(text) if text == " " => {
				let backwards =
					self.interaction.pointer.modifiers().shift_key();
				self.page_step(!backwards);
			}
			Key::Named(NamedKey::PageUp) => self.page_step(false),
			Key::Named(NamedKey::Home) => self.scroll_bound(false),
			Key::Named(NamedKey::End) => self.scroll_bound(true),
			Key::Named(NamedKey::ArrowLeft) => {
				self.horizontal_by(-self.line_step());
			}
			Key::Named(NamedKey::ArrowRight) => {
				self.horizontal_by(self.line_step());
			}
			_ => return false,
		}
		true
	}

	fn navigate_focus(&mut self) {
		let backward = self.interaction.pointer.modifiers().shift_key();
		if let Some(action) = self.navigate_widgets(backward) {
			if let Command::Document(DocumentCommand::OutlineGoto(index))
			| Command::Document(DocumentCommand::OutlineToggle(index)) =
				action
			{
				self.reveal_outline(index);
			}
			if let Command::Document(DocumentCommand::Backlink(..)) = action {
				self.reveal_backlink(action);
			}
			if let Command::Chrome(ChromeCommand::FolderEntry(index)) = action {
				self.reveal_folder(index);
			}
			self.reveal_panel_focus();
		}
		self.redraw();
	}

	fn escape_key(&mut self) {
		if let Some(native) = &self.native_frame {
			native.cancel();
		}
		if !self.interaction.panel_open()
			&& !self.interaction.overlays.modal_open()
			&& let Some(window) = &self.window
			&& window.fullscreen().is_some()
		{
			window.set_fullscreen(None);
		}
		self.frame.pressed = None;
		self.frame.last_click = None;
		self.tab_strip.cancel_drag();
		self.interaction.widgets.captured = None;
		self.interaction.widgets.focus = None;
		self.interaction.overlays.modal.send(Message::Dismiss);
		self.show_panel(crate::state::PanelPage::Closed);
		self.interaction.selection = None;
		self.interaction.pointer.release();
		self.interaction.pointer.end_scrollbar();
		self.interaction.panels.set_grab(None);
		self.folder.grab = None;
		self.interaction.panels.sidebar_mut().clear();
		let before_width = self.options().width;
		self.interaction.close_outline();
		self.remember_outline_visibility();
		if self.outline_pinned()
			&& !self.interaction.overlays.outline.backlinks()
		{
			self.interaction.overlays.outline.clear_animation();
		}
		if self.folder.open {
			self.set_folder_open(false);
			self.request(false);
		} else if self.options().width != before_width {
			self.request(false);
		}
		self.refresh_hover();
		self.redraw();
	}
}
