use super::tabs;
use crate::watch::{FileWatch, file_stamp};
use std::{
	path::{Path, PathBuf},
	time::Instant,
};

use super::modal::Message;
use super::viewer::Message as ViewerMessage;
use super::{App, Event};
use crate::state::{DocumentCommand, Selection};
#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenMode {
	Regular,
	Preview,
	Pin,
}

impl<P: super::SendEvent> App<P> {
	/// Document commands: the URL and clipboard, the remote-image banner, the
	/// outline, page replacement and the file picker.
	pub(super) fn document_command(&mut self, command: DocumentCommand) {
		match command {
			DocumentCommand::OpenUrl => {
				let url = self.url_input.text().trim().to_owned();
				if !url.is_empty() {
					self.open_web_page(url);
					self.url_input.set_text(&mut self.ui, "");
				}
			}
			DocumentCommand::NewPage => self.new_page(),
			DocumentCommand::Open => {
				if self.interaction.panel == crate::state::PanelPage::Tabs {
					self.show_panel(crate::state::PanelPage::Closed);
					self.redraw();
				}
				if self.dialog_open {
					return;
				}
				self.dialog_open = true;
				let proxy = self.proxy.clone();
				markview_platform::pick_document(move |path| {
					proxy.send(Event::Picked(path));
				});
			}
			DocumentCommand::CopyPath => self.copy_path(),
			DocumentCommand::CopyCode {
				revision,
				block,
				node,
			} => self.copy_code(revision, block, node),
			DocumentCommand::RemoteDismiss => {
				// Both answers belong to this tab and this content revision.
				self.readers.session.remote_notice_dismissed = true;
				self.redraw();
			}
			DocumentCommand::RemoteLoadAll => {
				self.readers.session.remote_notice_dismissed = true;
				self.readers.session.image_loading.all = true;
				self.request(false);
			}
			DocumentCommand::Outline | DocumentCommand::OutlineTab => {
				self.toggle_outline()
			}
			DocumentCommand::Backlinks
			| DocumentCommand::BacklinksTab
			| DocumentCommand::Backlink(..) => self.backlink_command(command),
			DocumentCommand::OutlineGoto(index) => self.goto_outline(index),
			DocumentCommand::OutlineToggle(index) => {
				self.toggle_outline_entry(index)
			}
			DocumentCommand::OutlineExpandAll
			| DocumentCommand::OutlineCollapseAll => self.set_outline_collapsed(
				command == DocumentCommand::OutlineCollapseAll,
			),
		}
	}

	fn copy_code(&mut self, revision: u64, block: usize, node: usize) {
		let snapshot = &self.readers.session.display.snapshot;
		if !self.preferences.values.codeblock_copy
			|| snapshot.revision.get() != revision
		{
			return;
		}
		let Some(block) = snapshot.blocks.get(block) else {
			return;
		};
		if block.codeblock_rect(node).is_none() {
			return;
		}
		let text = block.layout.text[node].text.as_str().to_owned();
		let lang = self.preferences.values.lang();
		match self.clipboard.write(text) {
			Ok(()) => self.notify(lang.status_copied_code(), false, 3),
			Err(error) => self.notify(
				&lang.status_copy_failed(error.to_string()),
				true,
				4,
			),
		}
	}

	fn copy_path(&mut self) {
		if !self.preferences.values.footer_path {
			return;
		}
		let Some(path) = self.readers.session.path.clone() else {
			return;
		};
		let lang = self.preferences.values.lang();
		// The footer names a web page by its URL, never by its session path.
		let text = match &self.readers.session.security.origin {
			crate::security::Origin::Web(url) => url.clone(),
			_ => path.to_string_lossy().into_owned(),
		};
		match self.clipboard.write(text) {
			Ok(()) => self.notify(lang.status_copied_path(), false, 3),
			Err(error) => self.notify(
				&lang.status_copy_failed(error.to_string()),
				true,
				4,
			),
		}
	}

	pub(super) fn request(&mut self, follow: bool) {
		self.update_media();
		let options = self.options();
		if self.readers.session.requested_options.as_ref() != Some(&options) {
			self.readers.session.counts_content_id = None;
			self.readers.session.discard_cached_page();
		}
		let counts = self
			.readers
			.session
			.counts_content_id
			.map(|id| (id, self.readers.session.counts));
		if let Some(mut request) = self.readers.request(options, follow) {
			request.workspace = self.folder.root().cloned();
			if self.readers.session.accepted_revision != request.content_version
			{
				self.readers.session.source_stamp =
					Some(file_stamp(&request.path));
			}
			request.coverage = if follow
				&& self.readers.session.scrolling.offset
					>= (self.readers.session.display.snapshot.height
						- self.viewport()
						- 3.)
						.max(0.)
			{
				self.readers.session.scrolling.target = Some(f32::INFINITY);
				f32::INFINITY
			} else {
				self.readers.session.coverage(self.viewport())
			};
			self.status.set(
				self.preferences.values.lang().status_updating(),
				false,
				0,
			);
			self.worker.reuse_counts(counts);
			self.worker.submit(request);
			self.redraw();
		}
	}
	pub(super) fn observe_document(&mut self) {
		self.watch = self
			.readers
			.session
			.path
			.clone()
			.filter(|_| {
				!self.readers.session.web_loading
					&& !matches!(
						self.readers.session.security.origin,
						crate::security::Origin::Web(_)
					)
			})
			.map(|path| {
				let proxy = self.proxy.clone();
				let observed = path.clone();
				FileWatch::new(path, move || {
					proxy.send(Event::Changed(observed.clone()));
				})
			});
	}
	pub(super) fn reload_document(&mut self, path: &Path, follow: bool) {
		self.cancel_gestures();
		self.abandon_dm();
		let session = &mut self.readers.session;
		session.discard_cached_page();
		session.counts_content_id = None;
		session.content_version += 1;
		session.pending_preview_action = None;
		session.security.revoke();
		session.blocked_images.clear();
		self.interaction.overlays.modal.send(Message::Dismiss);
		session.load_error = None;
		// New content resets remote-image choices and `<details>` overrides.
		session.image_loading = Default::default();
		session.remote_notice_dismissed = false;
		session.details_open = Default::default();
		session.cancel_scroll_animation();
		self.invalidate_search_for_new_parse();
		self.request(follow);
		self.export.schedule_watch_export(path);
	}
	pub(super) fn reload_embeds(&mut self, path: &Path) {
		let session = &mut self.readers.session;
		session.discard_cached_page();
		session.counts_content_id = None;
		if let Some(pending) = &mut session.pending_preview_action
			&& pending.revision == session.content_version
		{
			pending.revision += 1;
		}
		session.content_version += 1;
		session.details_open = Default::default();
		self.invalidate_search_for_new_parse();
		self.request(false);
		self.export.schedule_watch_export(path);
	}
	fn window_title(&self) -> String {
		if self.readers.session.path.is_none() {
			return "Markview".to_owned();
		}
		let label = self.readers.label(self.readers.active());
		format!("{label} — Markview")
	}

	pub(super) fn refresh_window_title(&self) {
		if let Some(window) = &self.window {
			window.set_title(&self.window_title());
		}
	}

	fn resume_document(&mut self) {
		// A cached page may resume without another layout notification.
		self.refresh_window_title();
		if self.readers.session.display.cached_slice.is_some()
			&& self.readers.session.requested_options.as_ref()
				!= Some(&self.options())
		{
			self.readers.session.discard_cached_page();
		}
		if let crate::security::Origin::Web(url) =
			self.readers.session.security.origin.clone()
		{
			// A web page has no file behind it, so the previous document's
			// watcher must not outlive the switch.
			self.watch = None;
			self.resume_web_document(url);
			return;
		}
		self.observe_document();
		let session = &self.readers.session;
		if let Some(path) = session.path.clone()
			&& session
				.source_stamp
				.is_some_and(|stamp| stamp != file_stamp(&path))
		{
			self.reload_document(&path, false);
			return;
		}
		let composition = session
			.document
			.as_ref()
			.and_then(|document| document.composition());
		if let Some(path) = session.path.clone()
			&& composition
				.is_some_and(|composition| composition.dependencies.changed())
		{
			self.reload_embeds(&path);
			return;
		}
		if composition
			.is_some_and(|composition| !composition.dependencies.is_empty())
			|| self.needs_request()
		{
			self.request(false);
		}
	}
	/// Resumes a web tab: fetch what never loaded, re-layout what did.
	fn resume_web_document(&mut self, url: String) {
		if !self.readers.session.web_loading
			&& self.readers.session.document.is_none()
		{
			self.open_web_page(url);
			return;
		}
		let session = &self.readers.session;
		if !session.web_loading
			&& session.document.is_some()
			&& (session.layout_pending
				|| session.display.snapshot.blocks.is_empty()
				|| !session.display.snapshot.images.entries.is_empty()
				|| session.requested_options.as_ref() != Some(&self.options()))
		{
			self.request(false);
		}
	}
	/// Whether the session has no current layout of its last request.
	///
	/// The worker releases inactive pixels, so image tabs must resume loading.
	fn needs_request(&self) -> bool {
		let session = &self.readers.session;
		session.document.is_none()
			|| session.layout_pending
			|| !session.display.snapshot.images.entries.is_empty()
			|| session.requested_options.as_ref() != Some(&self.options())
	}
	pub(super) fn open(&mut self, path: PathBuf) {
		if path.is_dir() {
			self.restore_session();
			self.open_folder(path, true);
			return;
		}
		self.open_document(
			path,
			crate::security::Security::local(crate::security::Trust::Trusted),
		);
	}
	pub(super) fn open_document(
		&mut self,
		path: PathBuf,
		security: crate::security::Security,
	) {
		self.open_path(path, false, security, OpenMode::Regular);
	}
	pub(super) fn open_pending(
		&mut self,
		path: PathBuf,
		security: crate::security::Security,
	) {
		self.open_path(path, true, security, OpenMode::Regular);
	}
	pub(super) fn open_folder_entry(&mut self, path: PathBuf, pin: bool) {
		let security =
			crate::security::Security::local(crate::security::Trust::Trusted);
		let mode = if !self.preferences.values.folder_preview_tabs {
			OpenMode::Regular
		} else if pin {
			OpenMode::Pin
		} else {
			OpenMode::Preview
		};
		self.open_path(path, false, security, mode);
	}
	fn open_existing_document(
		&mut self,
		path: &std::path::Path,
		security: &crate::security::Security,
		mode: OpenMode,
		web: bool,
	) -> bool {
		let Some(index) = self.readers.find_origin(path, &security.origin)
		else {
			return false;
		};
		if mode == OpenMode::Pin && self.readers.is_temporary(index) {
			self.pin_tab(index);
		}
		if !web && !self.readers.is_temporary(index) {
			self.folder.start.visit(path.to_owned());
		}
		self.select_tab(index);
		if self.readers.session.load_error.take().is_some() {
			self.request(false);
		}
		true
	}
	fn open_path(
		&mut self,
		path: PathBuf,
		web_loading: bool,
		security: crate::security::Security,
		mode: OpenMode,
	) {
		self.restore_session();
		self.folder.navigation_revision += 1;
		self.interaction.overlays.modal.send(Message::Dismiss);
		if self.focused_input().is_some() {
			self.capture_search_focus();
		}
		self.cancel_gestures();
		self.abandon_dm();
		self.tab_strip.cancel_drag();
		self.tab_strip.reveal_active = true;
		let web = matches!(security.origin, crate::security::Origin::Web(_));
		let path = if web {
			path
		} else {
			let path = if path.is_absolute() {
				path
			} else {
				std::env::current_dir().unwrap_or_default().join(path)
			};
			std::fs::canonicalize(&path).unwrap_or(path)
		};
		let preview = mode == OpenMode::Preview
			&& !web
			&& self.preferences.values.folder_preview_tabs;
		if self.open_existing_document(&path, &security, mode, web) {
			return;
		}
		if !web && !preview {
			self.folder.start.visit(path.clone());
		}
		self.clear_input_focus();
		self.worker.cancel();
		let before = self.tab_layout();
		if preview {
			let (index, inserted) =
				self.readers.open_temporary(path, Instant::now());
			if inserted {
				self.tab_strip.begin_open(&before, index);
			}
		} else {
			self.readers.open(path, Instant::now());
			self.tab_strip.begin_open(&before, self.readers.active());
		}
		self.readers.session.security = security;
		self.readers.session.web_loading = web_loading;
		self.readers.session.layout_pending = true;
		self.refresh_start_files();
		self.status.clear_message();
		self.status.set_error(false);
		self.interaction.clear_selection();
		self.restore_search();
		if web_loading {
			self.watch = None;
			self.redraw();
		} else {
			self.observe_document();
			self.request(false);
		}
		// The tree follows a document opened in a new tab, like a tab switch.
		self.expand_folder_to_tab();
		self.redraw();
	}
	pub(super) fn new_page(&mut self) {
		self.restore_session();
		self.folder.navigation_revision += 1;
		self.interaction.overlays.modal.send(Message::Dismiss);
		if self.focused_input().is_some() {
			self.capture_search_focus();
		}
		self.clear_input_focus();
		self.cancel_gestures();
		self.abandon_dm();
		self.tab_strip.cancel_drag();
		self.tab_strip.reveal_active = false;
		self.readers.new_page(Instant::now());
		self.refresh_start_files();
		self.interaction.overlays.viewer.send(ViewerMessage::Close);
		self.worker.cancel();
		self.restore_search();
		self.search_worker.release();
		self.watch = None;
		self.interaction.clear_selection();
		if !self.outline_pinned_docked() {
			let was_open = self.interaction.overlays.outline.open();
			self.interaction.overlays.outline.set_open(false);
			if was_open {
				self.remember_outline_visibility();
			}
		}
		self.show_panel(crate::state::PanelPage::Closed);
		self.status.clear();
		self.refresh_window_title();
		self.refresh_hover();
		self.redraw();
	}
	pub(super) fn select_tab(&mut self, index: usize) {
		self.select_tab_with(index, true);
	}
	/// Records the active document as the most recently visited.
	pub(super) fn visit_active(&mut self) {
		if self.readers.is_temporary(self.readers.active()) {
			return;
		}
		if let Some(path) = self.readers.session.path.clone() {
			self.folder.start.visit(path);
		}
	}
	/// Turns a temporary preview tab into a regular tab.
	pub(super) fn pin_tab(&mut self, index: usize) -> bool {
		if !self.readers.pin(index) {
			return false;
		}
		if index == self.readers.active()
			&& let Some(path) = self.readers.session.path.clone()
		{
			self.folder.start.visit(path);
		}
		true
	}
	/// Disabling temporary previews keeps any preview tab open as a regular tab.
	pub(super) fn pin_temporary_tabs(&mut self) {
		let active = self.readers.active();
		let active_temporary = self.readers.is_temporary(active);
		if !self.readers.pin_all() {
			return;
		}
		if active_temporary
			&& let Some(path) = self.readers.session.path.clone()
		{
			self.folder.start.visit(path);
		}
	}
	pub(super) fn select_tab_untracked(&mut self, index: usize) -> bool {
		self.select_tab_with(index, false)
	}
	fn select_tab_with(&mut self, index: usize, track: bool) -> bool {
		self.readers.session.pending_preview_action = None;
		self.folder.navigation_revision += 1;
		if self.folder_inset() == 0. {
			self.set_folder_open(false);
		}
		self.interaction.overlays.modal.send(Message::Dismiss);
		if self.focused_input().is_some() {
			self.capture_search_focus();
		}
		self.clear_input_focus();
		self.cancel_gestures();
		self.abandon_dm();
		self.tab_strip.cancel_drag();
		self.tab_strip.reveal_active = true;
		let switched = if track {
			self.readers.select(index, Instant::now())
		} else {
			self.readers.select_untracked(index, Instant::now())
		};
		if switched {
			// A held Ctrl+Tab cycle records only the tab it settles on.
			if track {
				self.visit_active();
			}
			// The viewer showed the page that was active, so a tab switch
			// closes it rather than leaving the new document under it.
			self.interaction.overlays.viewer.send(ViewerMessage::Close);
			// A card describes the tab it was opened for, so a new active tab
			// closes it; the resting pointer re-arms it on its next move.
			self.dismiss_preview();
			self.interaction.clear_selection();
			self.worker.cancel();
			self.restore_search();
			self.status.clear();
			self.resume_document();
		} else {
			self.restore_search_focus();
		}
		// The tree follows the clicked tab, so a collapsed branch cannot
		// hide its entry.
		self.expand_folder_to_tab();
		self.apply_anchor();
		self.redraw();
		switched
	}
	pub(super) fn close_tab(&mut self, index: usize) {
		self.interaction.overlays.modal.send(Message::Dismiss);
		if self.focused_input().is_some() {
			self.capture_search_focus();
		}
		self.clear_input_focus();
		self.cancel_gestures();
		self.abandon_dm();
		self.tab_strip.cancel_drag();
		self.tab_strip.reveal_active = true;
		let Some(closed) = self
			.readers
			.entries()
			.get(index)
			.map(|tab| tab.path.clone())
		else {
			return;
		};
		let layout = self.tab_layout();
		self.tab_strip.begin_close(&layout.rects, index);
		let origin = self.readers.session_mut(index).security.origin.clone();
		self.dismiss_preview();
		let result = self.readers.close(index, Instant::now());
		// Closing the active tab may put another document on screen.
		self.visit_active();
		if self.readers.find_web(&closed).is_none() {
			self.web_pages.release_path(&closed);
		}
		self.refresh_start_files();
		// A watched export belongs to the document and origin that chose it.
		if self.export.watches_document(&closed, &origin) {
			self.export.disarm_watch();
		}
		match result {
			tabs::Closed::Missing => return,
			tabs::Closed::Inactive if !self.readers.entries().is_empty() => {
				self.redraw();
				return;
			}
			tabs::Closed::Active | tabs::Closed::Inactive => {}
		}
		self.folder.navigation_revision += 1;
		self.watch = None;
		if self.readers.entries().is_empty() {
			// No tab is left, so the worker can drop the document it kept for
			// the closed one instead of holding it until the next open. The
			// export panel has nothing to export either.
			self.worker.release();
			self.search_worker.release();
			self.show_panel(crate::state::PanelPage::Closed);
			self.refresh_window_title();
		} else {
			self.worker.cancel();
		}
		self.interaction.clear_selection();
		self.restore_search();
		self.status.clear();
		if !self.readers.entries().is_empty()
			&& self.readers.session.path.is_some()
		{
			self.resume_document();
		}
		self.redraw();
	}
}

#[cfg(test)]
mod tests;
