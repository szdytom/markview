use crate::cli::Mode;
use anyhow::Result;
use log::{debug, info};
use std::{
	sync::Arc,
	time::{Duration, Instant},
};
use winit::{
	application::ApplicationHandler,
	dpi::LogicalSize,
	event_loop::{ActiveEventLoop, ControlFlow},
	window::{Window, WindowId},
};

use super::window::Loop;
use super::{App, Event, dm};
use crate::state::Selection;
impl<P: super::SendEvent> ApplicationHandler for App<P> {
	fn can_create_surfaces(&mut self, event_loop: &dyn ActiveEventLoop) {
		self.ensure_window(event_loop);
	}
	fn suspended(&mut self, _: &dyn ActiveEventLoop) {
		self.cancel_gestures();
		self.flush_settings();
		self.flush_session();
	}
	fn destroy_surfaces(&mut self, _: &dyn ActiveEventLoop) {
		if !markview_platform::touch_layout() {
			return;
		}
		self.cancel_gestures();
		self.native_events.input = Default::default();
		self.flush_settings();
		self.flush_session();
		self.renderer.take();
		self.window.take();
	}
	fn proxy_wake_up(&mut self, event_loop: &dyn ActiveEventLoop) {
		while let Some(event) = self
			.native_events
			.pending
			.as_ref()
			.and_then(|events| events.try_recv().ok())
		{
			self.dispatch_native_event(event_loop, event);
		}
	}

	fn window_event(
		&mut self,
		event_loop: &dyn ActiveEventLoop,
		window: WindowId,
		event: winit::event::WindowEvent,
	) {
		if markview_platform::supports_windowless_reader()
			&& self
				.window
				.as_ref()
				.is_none_or(|current| current.id() != window)
		{
			return;
		}
		let events = self.native_events.input.convert(event_loop, event);
		for event in events {
			self.handle_window_event(&event_loop, window, event);
		}
	}
	fn about_to_wait(&mut self, event_loop: &dyn ActiveEventLoop) {
		let deadline = self.tick(&event_loop, Instant::now());
		event_loop.set_control_flow(
			deadline.map_or(ControlFlow::Wait, ControlFlow::WaitUntil),
		);
	}
}

impl<P> App<P> {
	pub(super) fn launched_directly(&self) -> bool {
		self.native_events.launch.reason()
			== Some(markview_platform::LaunchReason::Application)
	}
}

impl<P: super::SendEvent> App<P> {
	fn ensure_window(&mut self, event_loop: &dyn ActiveEventLoop) {
		if self.window.is_some() {
			return;
		}
		let result = (|| -> Result<()> {
			let window = self.create_window(event_loop)?;
			let proxy = self.proxy.clone();
			let style = self.frame.border;
			let tab_end = self.native_tab_end.clone();
			let scrollbar = self.native_scrollbar.clone();
			self.native_frame = markview_platform::NativeFrame::new(
				window.as_ref(),
				move |metrics, x, y| {
					super::frame::native_hit_test(
						style,
						tab_end.get(),
						scrollbar.get(),
						metrics,
						x,
						y,
					)
				},
				move || {
					proxy.send(Event::FrameFeedback);
				},
			)?;
			self.frame.focused = window.has_focus();
			let size = window.surface_size();
			let scale = window.scale_factor();
			info!(
				"Display scale (DPR): {scale:.3}; framebuffer: {}×{} physical px; window: {:.1}×{:.1} logical px",
				size.width,
				size.height,
				size.width as f64 / scale,
				size.height as f64 / scale,
			);
			let dm = dm::DirectManipulation::new(window.as_ref());
			self.window = Some(window);
			self.frame.closed = false;
			self.sync_refresh_rate();
			self.dm = dm;
			if self.args.mode == Mode::Window
				&& self.args.theme.is_none()
				&& self.args.style.is_none()
				&& self.preferences.theme_preference().is_none()
				&& let Some(theme) = self.system_theme()
			{
				self.preferences.values.theme = theme;
			}
			self.reload_styles();
			self.gpu()?;
			if !self.persistence.initialized {
				self.restore_session();
				if let Some(path) = self.args.path.clone() {
					self.open(path);
				}
			}
			if self.readers.session.path.is_some()
				&& self.readers.session.requested_options.as_ref()
					!= Some(&self.options())
			{
				self.request(false);
			}
			if let Some(url) = self.args.web_url.take() {
				self.open_web_page(url);
			}
			self.redraw();
			self.reveal_first_frame(&event_loop);
			Ok(())
		})();
		if let Err(e) = result {
			self.fatal = Some(format!("{e:#}"));
			event_loop.exit();
		}
	}

	fn dispatch_native_event(
		&mut self,
		event_loop: &dyn ActiveEventLoop,
		event: Event,
	) {
		let activate =
			matches!(&event, Event::Activate(_) | Event::Picked(Some(_)));
		let open = matches!(&event, Event::Open(Some(_)));
		self.handle_user_event(&event_loop, event);
		if markview_platform::supports_windowless_reader()
			&& (activate
				|| (open
					&& (!self.readers.entries().is_empty()
						|| self.folder.root().is_some())))
		{
			self.ensure_window(event_loop);
			if let Some(window) = &self.window {
				window.set_minimized(false);
				window.focus_window();
			}
		}
	}

	pub(super) fn close_window(&mut self, event_loop: &impl Loop) {
		if !markview_platform::supports_windowless_reader()
			|| self.args.mode != Mode::Window
			|| (!self.launched_directly() && !self.export.is_running())
		{
			event_loop.exit();
			return;
		}
		if !self.launched_directly() {
			self.flush_session();
		}
		self.clear_input_focus();
		self.cancel_gestures();
		self.dismiss_preview();
		while !self.readers.entries().is_empty() {
			self.readers
				.close(self.readers.entries().len() - 1, Instant::now());
		}
		self.worker.release();
		self.search_worker.release();
		self.watch = None;
		self.folder.close_workspace();
		self.folder.start.search.input.set_text(&mut self.ui, "");
		self.folder.start.scroll.reset();
		self.url_input.set_text(&mut self.ui, "");
		self.sync_instance_folder(None);
		self.refresh_start_files();
		self.export.window_closed();
		self.flush_settings();
		self.interaction = Default::default();
		self.text_input = Default::default();
		self.tab_strip = Default::default();
		self.frame = super::frame::State::new(self.frame.border);
		let scrolls = self.animations.scrolls.clone();
		self.animations = Default::default();
		self.animations.scrolls = scrolls;
		self.native_events.input = Default::default();
		self.frame.closed = true;
		self.flush_session();
		self.frame.focused = false;
		self.reflow_at = None;
		self.retry_at = None;
		self.prewarm_at = None;
		self.first_frame = None;
		self.scrollbar_reveal = Default::default();
		self.status.clear();
		self.dm = None;
		self.native_frame = None;
		self.renderer = None;
		self.window = None;
	}

	/// Draws the first frame of a window this platform created hidden, then
	/// reveals it. A hidden window receives no redraw event, so the frame has
	/// to be drawn here or the window would stay blank until the next one.
	fn reveal_first_frame(&mut self, event_loop: &impl super::window::Loop) {
		if !markview_platform::starts_hidden() {
			return;
		}
		self.redraw_event(event_loop);
		if let Some(window) = &self.window {
			markview_platform::reveal(window.as_ref());
		}
	}

	fn create_window(
		&self,
		event_loop: &dyn ActiveEventLoop,
	) -> Result<Arc<dyn Window>> {
		let mut attributes = winit::window::WindowAttributes::default()
			.with_title("Markview")
			.with_surface_size(LogicalSize::new(
				self.args.width,
				self.args.height,
			))
			.with_min_surface_size(LogicalSize::new(536, 300));
		attributes = markview_platform::window_attributes(
			attributes,
			self.frame.border == crate::settings::WindowBorder::Macos,
		);
		Ok(Arc::from(event_loop.create_window(attributes)?))
	}

	/// The loop's own events, handled without naming winit's loop type so a
	/// test can deliver an update to the same code the window runs. The only
	/// thing asked of the loop is whether to stop.
	#[cfg_attr(
		any(),
		markview::allow_complexity(
			reason = "Keep exhaustive user-event dispatch with revision and path guards; stale worker, picker and permission results must be rejected before any session effect."
		)
	)]
	pub(super) fn handle_user_event(
		&mut self,
		event_loop: &impl Loop,
		event: Event,
	) {
		match event {
			Event::NativeAssetsChanged => {
				self.register_fonts(1);
				self.settings_resources.invalidate();
				self.refresh_settings_resources(false);
				self.handle_user_event(event_loop, Event::StylesChanged);
			}
			Event::SystemThemeChanged(theme) => {
				self.desktop_theme = Some(theme);
				if self.preferences.theme_preference().is_none() {
					self.apply_saved_settings();
				}
			}
			Event::AndroidBack => self.android_back(),
			Event::AndroidConfiguration => {
				self.sync_refresh_rate();
				self.tab_strip.phone =
					markview_platform::android::phone_layout();
				if self.update_media() {
					self.request(false);
				}
				self.cancel_gestures();
				if self.interaction.panel == crate::state::PanelPage::Tabs {
					self.show_panel(crate::state::PanelPage::Closed);
				}
				self.tab_strip.reveal_active = true;
				self.redraw();
			}
			#[cfg(debug_assertions)]
			Event::AndroidInspect(send) => {
				let _ = send.send(self.android_snapshot());
			}
			Event::SettingsLoaded(completion) => {
				self.settings_loaded(*completion)
			}
			Event::SearchReady(result) => self.search_ready(result),
			Event::FilesReady(result) => self.start_files_ready(result),
			Event::QuickOpenFilesReady(result) => {
				self.quick_open_files_ready(result)
			}
			Event::ImageSelected {
				document,
				revision,
				source,
				file,
			} => {
				self.dialog_open = false;
				if self.readers.session.path == document
					&& self.readers.session.content_version == revision
					&& self.readers.session.security.origin
						== crate::security::Origin::Clipboard
					&& let Some(path) = file
				{
					let path = std::fs::canonicalize(&path).unwrap_or(path);
					self.readers.session.security.grant(
						crate::security::Resource::SelectedImage {
							source,
							path,
						},
					);
					if let Some(document) = &self.readers.session.document
						&& let Some(source) = document.source()
					{
						self.readers.session.security.bind(source);
					}
					self.request(false);
				}
			}
			Event::WebLoaded {
				url,
				path,
				generation,
				result,
			} => self.web_page_loaded(url, path, generation, *result),
			Event::Parsed {
				path,
				content_version,
				document,
			} if self.readers.session.path.as_ref() == Some(&path)
				&& self.readers.session.content_version == content_version =>
			{
				let stale = self.readers.session.discard_stale_disclosures(
					document.input_fingerprint(),
					document.frontend_version(),
				);
				if self.readers.session.restore_disclosures(&document) || stale
				{
					self.request(false);
				}
				self.readers.session.parse_complete = true;
				self.readers.session.search.document = Some(document);
				self.search_tick();
				self.redraw();
			}
			Event::FrameFeedback => self.redraw(),
			Event::Redraw => self.redraw(),
			Event::PreviewReady => self.preview_tick(Instant::now()),
			Event::QuickOpenPreviewReady => self.refresh_quick_open_preview(),
			Event::StylesChanged => {
				self.reload_styles();
				self.redraw();
			}
			Event::SettingsChanged => {
				if self.preferences.reload() {
					self.apply_saved_settings();
				}
				self.redraw();
			}
			Event::Activate(path) => {
				if let Some(path) = path {
					self.open(path);
				}
				if let Some(window) = &self.window {
					window.set_minimized(false);
					window.focus_window();
				}
			}
			Event::FolderUpdated { generation, update } => {
				self.folder_updated(generation, update)
			}
			Event::FolderLoaded {
				generation,
				select,
				result,
			} => self.folder_loaded(generation, select, result),
			Event::Open(path) => {
				self.dialog_open = false;
				if let Some(path) = path {
					self.route_open(path);
				}
			}
			Event::Picked(path) => {
				self.dialog_open = false;
				if let Some(path) = path {
					self.open(path);
				}
			}
			Event::AndroidInputText(text) => self.commit_native_input(text),
			Event::AndroidInputDelete {
				before,
				after,
				code_points,
			} => self.delete_native_input(before, after, code_points),
			Event::AndroidOpenUrl(url) => self.open_web_page(url),
			Event::AndroidShared(path) => {
				self.open_document(path, crate::security::Security::default());
				self.readers.session.content_version += 1;
				self.readers.session.security.revoke();
				self.request(false);
			}
			Event::Changed(path)
				if self.readers.session.path.as_ref() == Some(&path) =>
			{
				self.reload_document(&path, true);
			}
			Event::EmbedChanged(path, version)
				if self.readers.session.path.as_ref() == Some(&path)
					&& self.readers.session.version == version =>
			{
				self.reload_embeds(&path);
			}
			Event::Ready(mut update)
				if update.version == self.readers.session.version
					&& self.readers.session.path.as_ref()
						== Some(&update.path) =>
			{
				let counts = update.counts;
				match update.result.take() {
					Some(Ok(mut reader)) => {
						reader.layout.set_disclosures(
							&self.readers.session.details_open,
							false,
						);
						if !reader.complete
							&& self.interaction.selection.is_some_and(|s| {
								!reader.layout.contains_selection(s)
							}) {
							return;
						}
						if !self
							.readers
							.session
							.can_display(&reader, self.viewport())
						{
							return;
						}
						let first = self.readers.session.displayed_version
							!= update.version;
						let complete = reader.complete;
						let reading_changed =
							!self.readers.session.extends_prefix(&reader)
								&& !self
									.readers
									.session
									.display
									.snapshot
									.same_reading_text(&reader.layout);
						let rebased =
							self.interaction.selection.and_then(|s| {
								self.readers
									.session
									.display
									.snapshot
									.rebase_selection(
										&reader.layout,
										s,
										self.readers.session.accepted_revision,
										reader.content_version,
									)
							});
						if self.readers.session.accept(
							reader,
							self.viewport(),
							counts,
						) {
							self.interaction.clear_selection();
						} else {
							if reading_changed {
								self.interaction.clear_selection();
								self.interaction.selection_counts = None;
							}
							self.interaction.selection = rebased;
						}
						self.status.set_error(false);
						self.readers.session.load_error = None;
						self.readers.session.displayed_version = update.version;
						if complete && self.readers.session.select_all_pending {
							self.interaction.selection = self
								.readers
								.session
								.display
								.snapshot
								.select_all(
									self.readers.session.accepted_revision,
								);
							self.readers.session.select_all_pending = false;
						}
						self.refresh_hover();
						let lang = self.preferences.values.lang();
						let message = if !complete {
							lang.footer_loading().to_owned()
						} else if self
							.readers
							.session
							.display
							.snapshot
							.math_errors
							> 0
						{
							lang.status_math_errors(
								self.readers
									.session
									.display
									.snapshot
									.math_errors,
							)
						} else {
							String::new()
						};
						self.status.set_message(message);
						self.apply_anchor();
						self.search_tick();
						self.apply_search_navigation();
						if let Some(w) = &self.window {
							let label =
								self.readers.label(self.readers.active());
							w.set_title(&format!("{label} — Markview"));
						}
						if complete {
							debug!(
								"full layout complete: {:.2} ms; {} blocks",
								update.requested.elapsed().as_secs_f64()
									* 1000.,
								self.readers
									.session
									.display
									.snapshot
									.blocks
									.len()
							);
						}
						if first {
							self.first_frame = Some(*update);
						}
					}
					Some(Err(error)) => {
						self.readers.session.layout_pending = false;
						self.readers.session.load_error = Some(error.clone());
						self.readers.session.scrolling.target = None;
						self.readers.session.pending_anchor = None;
						self.readers.session.pending_preview_action = None;
						self.readers.session.select_all_pending = false;
						self.readers.session.cancel_scroll_animation();
						let smoke = self.args.mode == Mode::Smoke;
						if smoke {
							self.fatal = Some(error.clone());
						}
						self.status.set_error(true);
						self.status.set_message(error);
						if smoke {
							event_loop.exit();
						}
					}
					None => {}
				}
				self.redraw();
			}
			Event::Exported(outcome) => {
				self.export_finished(*outcome);
			}
			Event::Fonts(message) => self.font_message(message),
			Event::DeviceLost
				if self.frame.closed && self.renderer.is_none() => {}
			Event::DeviceLost => {
				if let Err(e) = self.gpu() {
					self.fatal = Some(
						self.preferences
							.values
							.lang()
							.status_gpu_failed(format!("{e:#}")),
					);
					event_loop.exit();
				} else {
					self.redraw();
				}
			}
			_ => {}
		}
	}
	fn pump_native_pan(&mut self) {
		let held = self.pointer_owns_input();
		// The window's hook offers its hit-tested touchpad pointers before
		// the pump: with `MANUALUPDATE` the OS buffers the gesture until the
		// pump's own `Update` consumes it, so the offer beats the input.
		// While a pointer drag, a confirmation, an option list or the image
		// viewer owns the input the offer is withheld, and the wheel paths
		// keep serving the pad — under the viewer they zoom it, as the wheel
		// always has.
		let offered = dm::DirectManipulation::take_offered_pointers();
		if !offered.is_empty()
			&& !held
			&& !self.interaction.overlays.modal_open()
			&& !self.interaction.overlays.dropdown_open()
			&& !self.interaction.overlays.viewer_open()
			&& let Some(viewport) = self.dm.as_mut()
		{
			for pointer in offered {
				viewport.contact(pointer);
			}
		}
		let pans = self.dm.as_mut().map_or_else(Vec::new, |dm| dm.pump(held));
		for (phase, dx, dy) in pans {
			self.trackpad_scroll(
				dx,
				dy,
				phase,
				super::gestures::Inertia::Native,
			);
		}
	}

	fn windowless_tick(
		&mut self,
		event_loop: &impl Loop,
		now: Instant,
	) -> Option<Instant> {
		self.advance_png_export();
		if !self.export.is_running() {
			self.renderer = None;
			if !self.launched_directly() {
				event_loop.exit();
				return None;
			}
		}
		if self
			.preferences
			.save_deadline()
			.is_some_and(|deadline| deadline <= now)
		{
			self.flush_settings();
		}
		self.preferences
			.save_deadline()
			.into_iter()
			.chain(self.export.needs_frame().then_some(now))
			.min()
	}

	/// Runs every deadline that came due and returns the soonest one still
	/// pending, so the loop can sleep until then. `None` means nothing is
	/// waiting, or this frame asked the loop to stop.
	///
	/// The loop type is named generically because a test drives the same
	/// timers without a window server, and because the only thing asked of
	/// the loop here is whether to stop.
	pub(super) fn tick(
		&mut self,
		event_loop: &impl Loop,
		now: Instant,
	) -> Option<Instant> {
		if self.frame.closed {
			return self.windowless_tick(event_loop, now);
		}
		let insets = self.insets();
		if self.surface_insets != insets {
			self.surface_insets = insets;
			self.cancel_gestures();
			self.request(false);
			self.redraw();
		}
		self.input_tick(now);
		self.search_tick();
		self.search_progress_tick(now);
		// Direct Manipulation's updates arrive by pumping, before any
		// synthesis of the reader's own: a stream that starts here cancels
		// what is running before this tick can carry it a frame further, and
		// the deltas drive the seam exactly as a macOS pixel stream does.
		// While a pointer-driven interaction owns the input the pump is
		// `held`: the deltas drop, and the stream they belonged to cannot
		// resume when the owner lets go.
		self.pump_native_pan();
		if self.animating() && self.animations.take_due(now) {
			self.redraw();
		}
		self.scrollbar_tick(now);
		self.folder_scrollbar_tick(now);
		// The hover preview opens only after its delay, so opening is a tick
		// rather than a pointer handler: a pointer sliding across tabs never
		// builds a card.
		self.preview_tick(now);
		self.refresh_quick_open_preview();
		self.tooltip_tick(now);
		self.readers.release_inactive(now);
		self.session_tick(now);
		// One PNG strip per frame keeps the window responsive and the status
		// line counting; the draw requests the next frame while work remains.
		self.advance_png_export();
		if self.status.deadline().is_some_and(|until| until <= now) {
			self.status.clear();
			self.redraw();
		}
		if self.preferences.save_deadline().is_some_and(|d| d <= now) {
			self.flush_settings();
			self.redraw();
		}
		if self.reflow_at.is_some_and(|d| d <= now) {
			self.reflow_at = None;
			if self.readers.session.requested_options.as_ref()
				!= Some(&self.options())
			{
				self.request(false);
			}
			self.scroll_by(0.0);
		}
		if self.retry_at.is_some_and(|d| d <= now) {
			self.retry_at = None;
			self.redraw();
		}
		if self.prewarm_at.is_some_and(|d| d <= now) {
			self.prewarm_at = None;
			self.redraw();
		}
		if self.export.take_due_watch(now) {
			self.start_watch_export();
		}
		if self.args.mode == Mode::Smoke
			&& self.started.elapsed() > Duration::from_secs(30)
		{
			self.fatal = Some("Native window smoke test timed out".into());
			event_loop.exit();
			return None;
		}
		self.flush_ime_area();
		self.reflow_at
			.into_iter()
			.chain(self.text_input.deadline)
			.chain(self.readers.session.search.progress_deadline())
			.chain(self.text_input.hold.map(|hold| hold.deadline))
			.chain(self.retry_at)
			.chain(self.prewarm_at)
			.chain(self.export.watch_deadline())
			.chain(self.status.deadline())
			.chain(self.scrollbar_deadline(now))
			.chain(self.folder.scrollbar_deadline(now))
			.chain(self.preferences.save_deadline())
			.chain(self.persistence.deadline)
			.chain(self.animations.deadline())
			.chain(self.gestures.preview_deadline())
			.chain(self.preview.deadline())
			.chain(self.interaction.overlays.tooltip.hint.deadline())
			.chain(self.dm.as_ref().and_then(|dm| dm.deadline(now)))
			.chain(self.readers.release_deadline())
			.chain(
				(self.args.mode == Mode::Smoke)
					.then_some(self.started + Duration::from_secs(30)),
			)
			.min()
	}
}

#[cfg(test)]
mod tests;
