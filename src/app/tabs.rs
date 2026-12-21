//! Tab ownership and request identity, independent of windows and file watchers.
use crate::{
	layout::LayoutOptions,
	state::{PendingAnchor, ReaderSession, ReaderTab},
	worker::{EmbedBaseline, Request},
};
use std::{
	path::PathBuf,
	time::{Duration, Instant},
};
const RELEASE_AFTER: Duration = Duration::from_secs(20);

/// A tab's readable title: the page title, else a web host, else the file name.
pub(super) fn readable_label(
	path: &std::path::Path,
	page_title: Option<&str>,
	origin: &crate::security::Origin,
) -> String {
	if let Some(title) = page_title {
		return title.to_owned();
	}
	match origin {
		crate::security::Origin::Web(url) => super::web_page::web_label(url),
		_ => path
			.file_name()
			.unwrap_or(path.as_os_str())
			.to_string_lossy()
			.into_owned(),
	}
}

/// The readable title of the tab at `index`.
///
/// The active tab's session lives outside its own entry, so it is passed in
/// rather than read from `tabs`.
pub(super) fn tab_label(
	tabs: &[ReaderTab],
	active_tab: usize,
	active: &ReaderSession,
	index: usize,
) -> String {
	let Some(tab) = tabs.get(index) else {
		return String::new();
	};
	let origin = if index == active_tab {
		&active.security.origin
	} else {
		&tab.session.security.origin
	};
	readable_label(&tab.path, tab.page_title.as_deref(), origin)
}

/// Every tab's readable title, in strip order.
pub(super) fn tab_labels(
	tabs: &[ReaderTab],
	active_tab: usize,
	active: &ReaderSession,
) -> Vec<String> {
	(0..tabs.len())
		.map(|index| tab_label(tabs, active_tab, active, index))
		.collect()
}

#[derive(Default)]
pub(super) struct Tabs {
	pub(super) session: ReaderSession,
	entries: Vec<ReaderTab>,
	active: usize,
	request_serial: u64,
	/// Recently used tab ids, most recent first.
	mru: Vec<u64>,
	/// The fixed MRU snapshot a held Ctrl+Tab is walking through.
	cycle: Option<TabCycle>,
}

#[derive(Default)]
struct TabCycle {
	order: Vec<u64>,
	index: usize,
}

pub(super) enum Closed {
	Missing,
	Inactive,
	Active,
}
impl Tabs {
	pub(super) fn restore_tab(
		&mut self,
		path: PathBuf,
		reading: super::session::Reading,
	) -> usize {
		let mut tab = ReaderTab::new(path.clone());
		tab.session.security =
			crate::security::Security::local(crate::security::Trust::Trusted);
		tab.session.path = Some(path);
		tab.session.content_version = 1;
		tab.session.saved_reading = Some(reading);
		self.entries.push(tab);
		if self.entries.len() == 1 {
			self.session = std::mem::take(&mut self.entries[0].session);
		}
		self.entries.len() - 1
	}

	pub(super) fn entries(&self) -> &[ReaderTab] {
		&self.entries
	}
	pub(super) fn temporary_index(&self) -> Option<usize> {
		self.entries.iter().position(|tab| tab.temporary)
	}
	pub(super) fn is_temporary(&self, index: usize) -> bool {
		self.entries.get(index).is_some_and(|tab| tab.temporary)
	}
	/// Marks the tab regular; a temporary preview becomes a pinned tab.
	pub(super) fn set_temporary(&mut self, index: usize, temporary: bool) {
		if let Some(tab) = self.entries.get_mut(index) {
			tab.temporary = temporary;
		}
	}
	pub(super) fn pin(&mut self, index: usize) -> bool {
		let Some(tab) = self.entries.get_mut(index) else {
			return false;
		};
		std::mem::take(&mut tab.temporary)
	}
	pub(super) fn pin_all(&mut self) -> bool {
		let mut pinned = false;
		for tab in &mut self.entries {
			pinned |= std::mem::take(&mut tab.temporary);
		}
		pinned
	}
	/// The session that owns the tab at `index`, including the active one.
	pub(super) fn session_at(&self, index: usize) -> Option<&ReaderSession> {
		self.entries.get(index).map(|tab| {
			if index == self.active() {
				&self.session
			} else {
				&tab.session
			}
		})
	}
	/// Whether the tab at `index` reads a web page rather than a local file.
	fn is_web(&self, index: usize) -> bool {
		self.session_at(index).is_some_and(|session| {
			matches!(session.security.origin, crate::security::Origin::Web(_))
		})
	}
	/// Every open tab's local path, in strip order; a web tab has none.
	pub(super) fn local_paths(&self) -> impl Iterator<Item = &std::path::Path> {
		(0..self.entries.len())
			.filter(|index| !self.is_web(*index))
			.map(|index| self.entries[index].path.as_path())
	}
	/// A readable title: the page title, else a web host, else the file name.
	pub(super) fn label(&self, index: usize) -> String {
		tab_label(&self.entries, self.active(), &self.session, index)
	}
	/// Every tab's readable title, in strip order.
	pub(super) fn labels(&self) -> Vec<String> {
		tab_labels(&self.entries, self.active(), &self.session)
	}
	/// The title and detail lines of a tab's hover card.
	pub(super) fn card_labels(&self, index: usize) -> (String, String) {
		let Some(tab) = self.entries.get(index) else {
			return (String::new(), String::new());
		};
		let detail = self
			.session_at(index)
			.and_then(|session| match &session.security.origin {
				crate::security::Origin::Web(url) => Some(url.clone()),
				_ => None,
			})
			.unwrap_or_else(|| tab.path.to_string_lossy().into_owned());
		(self.label(index), detail)
	}
	fn entry_index(&self, id: u64) -> Option<usize> {
		self.entries.iter().position(|tab| tab.id == id)
	}
	fn active_id(&self) -> Option<u64> {
		self.entries.get(self.active()).map(|tab| tab.id)
	}
	/// Moves `id` to the front of the recent order.
	fn remember(&mut self, id: u64) {
		self.mru.retain(|recent| *recent != id);
		self.mru.insert(0, id);
	}
	/// Every tab in MRU order, with the active tab first and tabs never used
	/// appended in strip order for the Ctrl+Tab cycle.
	pub(super) fn recent_order(&self) -> Vec<u64> {
		let mut order = Vec::with_capacity(self.entries.len());
		if let Some(id) = self.active_id() {
			order.push(id);
		}
		for id in &self.mru {
			if self.entry_index(*id).is_some() && !order.contains(id) {
				order.push(*id);
			}
		}
		for tab in &self.entries {
			if !order.contains(&tab.id) {
				order.push(tab.id);
			}
		}
		order
	}
	/// Every open tab's index in recent-use order.
	pub(super) fn recent_indices(&self) -> Vec<usize> {
		self.recent_order()
			.into_iter()
			.filter_map(|id| self.entry_index(id))
			.collect()
	}
	/// Restores a saved recent order and appends tabs it did not mention.
	pub(super) fn set_recent(&mut self, ids: Vec<u64>) {
		let mut order = Vec::with_capacity(self.entries.len());
		for id in ids {
			if self.entry_index(id).is_some() && !order.contains(&id) {
				order.push(id);
			}
		}
		for tab in &self.entries {
			if !order.contains(&tab.id) {
				order.push(tab.id);
			}
		}
		self.mru = order;
		self.cycle = None;
	}
	pub(super) fn remember_active(&mut self) {
		if let Some(id) = self.active_id() {
			self.remember(id);
		}
	}
	/// Advances the held Ctrl+Tab cycle and returns its next tab.
	pub(super) fn cycle(&mut self, forward: bool) -> Option<usize> {
		if self.entries.len() < 2 || self.active_id().is_none() {
			return None;
		}
		let order = self
			.cycle
			.as_ref()
			.map_or_else(|| self.recent_order(), |cycle| cycle.order.clone());
		if order.len() < 2 {
			return None;
		}
		let current = self.cycle.as_ref().map_or(0, |cycle| cycle.index);
		let index = if forward {
			(current + 1) % order.len()
		} else {
			(current + order.len() - 1) % order.len()
		};
		let target = self.entry_index(order[index])?;
		self.cycle = Some(TabCycle { order, index });
		Some(target)
	}
	pub(super) fn cycling(&self) -> bool {
		self.cycle.is_some()
	}
	/// Ends a held cycle and records only the tab it settled on.
	pub(super) fn commit_cycle(&mut self) {
		if self.cycle.take().is_some() {
			self.remember_active();
		}
	}
	pub(super) fn session_mut(&mut self, index: usize) -> &mut ReaderSession {
		if index == self.active() {
			&mut self.session
		} else {
			&mut self.entries[index].session
		}
	}
	/// `usize::MAX` leaves every tab unselected on the empty page.
	pub(super) fn active(&self) -> usize {
		if self.session.path.is_some() {
			self.active
		} else {
			usize::MAX
		}
	}
	fn stash_active(&mut self, now: Instant) {
		self.session.display.follow_end_revision = None;
		self.entries[self.active].preview =
			super::preview::Page::capture(&self.session);
		if self.session.display.cached_slice.is_some() {
			self.session.release_heavy();
		}
		let mut bytes = 0;
		for block in &self.session.display.snapshot.blocks {
			let base = block.layout.draws.storage_bytes();
			bytes += if base > super::preview::CACHE_BUDGET {
				base
			} else {
				block.retained_bytes()
			};
			if bytes > super::preview::CACHE_BUDGET {
				break;
			}
		}
		self.entries[self.active].geometry_bytes = bytes;
		self.entries[self.active].session = std::mem::take(&mut self.session);
		self.entries[self.active].last_active = now;
		self.trim_cache();
	}
	fn trim_cache(&mut self) {
		while self
			.entries
			.iter()
			.map(|tab| {
				tab.geometry_bytes
					+ tab
						.preview
						.as_ref()
						.map_or(0, super::preview::Page::bytes)
			})
			.sum::<usize>()
			> super::preview::CACHE_BUDGET
		{
			if let Some(tab) = self
				.entries
				.iter_mut()
				.filter(|tab| tab.geometry_bytes > 0)
				.min_by_key(|tab| tab.last_active)
			{
				tab.session.release_heavy();
				tab.geometry_bytes = 0;
			} else {
				let oldest = self
					.entries
					.iter_mut()
					.filter(|tab| tab.preview.is_some())
					.min_by_key(|tab| tab.last_active)
					.unwrap();
				oldest.preview = None;
			}
		}
	}
	fn restore_cached_page(&mut self) {
		self.entries[self.active].geometry_bytes = 0;
		if let Some(page) = self.entries[self.active].preview.take() {
			page.restore(&mut self.session);
		}
	}
	pub(super) fn new_page(&mut self, now: Instant) {
		self.cycle = None;
		self.session.cancel_scroll_animation();
		if self.session.path.is_some() {
			self.stash_active(now);
		}
	}
	/// Reorder entries without replacing the active session or issuing requests.
	pub(super) fn move_tab(&mut self, from: usize, to: usize) -> bool {
		if from >= self.entries.len() || to >= self.entries.len() || from == to
		{
			return false;
		}
		let tab = self.entries.remove(from);
		self.entries.insert(to, tab);
		if self.active == from {
			self.active = to;
		} else if from < self.active && to >= self.active {
			self.active -= 1;
		} else if from > self.active && to <= self.active {
			self.active += 1;
		}
		true
	}
	#[cfg(test)]
	pub(super) fn find(&self, path: &std::path::Path) -> Option<usize> {
		self.entries.iter().position(|tab| tab.path == path)
	}
	pub(super) fn find_web(&self, path: &std::path::Path) -> Option<usize> {
		self.entries.iter().enumerate().find_map(|(index, tab)| {
			let session = if index == self.active() {
				&self.session
			} else {
				&tab.session
			};
			(tab.path == path
				&& matches!(
					session.security.origin,
					crate::security::Origin::Web(_)
				))
			.then_some(index)
		})
	}
	pub(super) fn find_origin(
		&self,
		path: &std::path::Path,
		origin: &crate::security::Origin,
	) -> Option<usize> {
		self.entries.iter().enumerate().find_map(|(index, tab)| {
			let session = if index == self.active() {
				&self.session
			} else {
				&tab.session
			};
			(tab.path == path && &session.security.origin == origin)
				.then_some(index)
		})
	}
	pub(super) fn open(&mut self, path: PathBuf, now: Instant) {
		self.insert_open(path, now, false);
	}
	/// Opens a tree preview in the window's single temporary tab, or creates it.
	/// Returns the tab index and whether a new strip entry was inserted.
	pub(super) fn open_temporary(
		&mut self,
		path: PathBuf,
		now: Instant,
	) -> (usize, bool) {
		if let Some(index) = self.temporary_index() {
			self.replace_temporary(index, path, now);
			(index, false)
		} else {
			(self.insert_open(path, now, true), true)
		}
	}
	fn insert_open(
		&mut self,
		path: PathBuf,
		now: Instant,
		temporary: bool,
	) -> usize {
		// A switch ends whatever scroll was in flight in the old document.
		self.session.cancel_scroll_animation();
		let index = if let Some(current) = self.session.path.clone() {
			if self.entries.is_empty() {
				let mut tab = ReaderTab::new(current);
				tab.temporary = false;
				self.entries.push(tab);
			} else {
				self.stash_active(now);
			}
			self.active + 1
		} else {
			self.entries.len()
		};
		let mut tab = ReaderTab::new(path.clone());
		tab.temporary = temporary;
		self.entries.insert(index, tab);
		self.active = index;
		self.remember(self.entries[index].id);
		self.cycle = None;
		self.session.path = Some(path);
		self.session.security =
			crate::security::Security::local(crate::security::Trust::Trusted);
		self.session.content_version += 1;
		// A different document starts capped again.
		self.session.image_loading = Default::default();
		self.session.remote_notice_dismissed = false;
		self.session.scrolling.offset = 0.0;
		self.session.pending_anchor = None;
		self.session.pending_preview_action = None;
		self.session.jump_origin = None;
		self.session.display.horizontal.clear();
		index
	}
	fn replace_temporary(&mut self, index: usize, path: PathBuf, now: Instant) {
		self.session.cancel_scroll_animation();
		let version = if index == self.active() {
			self.session.content_version
		} else {
			self.entries[index].session.content_version
		};
		let session = ReaderSession {
			path: Some(path.clone()),
			security: crate::security::Security::local(
				crate::security::Trust::Trusted,
			),
			content_version: version + 1,
			..ReaderSession::default()
		};
		let id = self.entries[index].id;
		{
			let tab = &mut self.entries[index];
			tab.path = path;
			tab.page_title = None;
			tab.temporary = true;
			tab.preview = None;
			tab.geometry_bytes = 0;
			tab.last_active = now;
		}
		if index == self.active() {
			self.entries[index].session = ReaderSession::default();
			self.session = session;
			self.cycle = None;
			self.remember(id);
		} else {
			self.entries[index].session = session;
			self.select(index, now);
		}
	}
	/// Queue a tab for first use without disturbing the active reader or worker.
	#[cfg(test)]
	pub(super) fn open_background(
		&mut self,
		path: PathBuf,
		anchor: Option<String>,
	) -> bool {
		self.open_background_secure(
			path,
			anchor,
			crate::security::Security::local(crate::security::Trust::Trusted),
		)
		.is_some()
	}
	pub(super) fn open_background_secure(
		&mut self,
		path: PathBuf,
		anchor: Option<String>,
		security: crate::security::Security,
	) -> Option<usize> {
		if self.find_origin(&path, &security.origin).is_some() {
			return None;
		}
		let mut tab = ReaderTab::new(path.clone());
		tab.session.path = Some(path);
		tab.session.content_version = 1;
		tab.session.image_loading = Default::default();
		tab.session.remote_notice_dismissed = false;
		tab.session.pending_anchor = anchor.map(|anchor| PendingAnchor {
			target: markview_document::AnchorId::Fragment(anchor),
			revision: None,
		});
		tab.session.security = security;
		let index = if self.session.path.is_some() {
			self.active + 1
		} else {
			self.entries.len()
		};
		self.entries.insert(index, tab);
		Some(index)
	}
	/// Points one tab, and the session that owns it, at a path it was moved to.
	pub(super) fn rename(&mut self, index: usize, path: PathBuf) {
		self.entries[index].path = path.clone();
		self.session_mut(index).path = Some(path);
	}

	/// The front-end title of one tab, when it supplied one.
	pub(super) fn set_title(&mut self, index: usize, title: String) {
		if let Some(tab) = self.entries.get_mut(index) {
			tab.page_title = Some(title);
		}
	}

	/// Replace the heading anchor a tab will apply when it is next displayed.
	pub(super) fn queue_anchor(
		&mut self,
		index: usize,
		anchor: Option<String>,
	) {
		let session = if index == self.active() {
			&mut self.session
		} else if let Some(tab) = self.entries.get_mut(index) {
			&mut tab.session
		} else {
			return;
		};
		if anchor.is_some() {
			session.saved_reading = None;
		}
		session.pending_anchor = anchor.map(|anchor| PendingAnchor {
			target: markview_document::AnchorId::Fragment(anchor),
			revision: None,
		});
	}
	pub(super) fn select(&mut self, index: usize, now: Instant) -> bool {
		self.activate(index, now, true)
	}
	pub(super) fn select_untracked(
		&mut self,
		index: usize,
		now: Instant,
	) -> bool {
		self.activate(index, now, false)
	}
	fn activate(&mut self, index: usize, now: Instant, track: bool) -> bool {
		if index >= self.entries.len() || index == self.active() {
			return false;
		}
		self.session.cancel_scroll_animation();
		if self.session.path.is_some() {
			self.stash_active(now);
		}
		self.active = index;
		self.entries[index].last_active = now;
		self.session = std::mem::take(&mut self.entries[index].session);
		self.restore_cached_page();
		self.session.cancel_scroll_animation();
		if self.session.path.is_none() {
			self.session.path = Some(self.entries[index].path.clone());
		}
		if track {
			self.cycle = None;
			self.remember(self.entries[index].id);
		}
		true
	}
	pub(super) fn close(&mut self, index: usize, now: Instant) -> Closed {
		if index >= self.entries.len() {
			return Closed::Missing;
		}
		let closed = self.entries[index].id;
		self.mru.retain(|id| *id != closed);
		self.cycle = None;
		if index != self.active() {
			self.entries.remove(index);
			if index < self.active {
				self.active -= 1;
			}
			return Closed::Inactive;
		}
		self.entries[index].session = std::mem::take(&mut self.session);
		self.entries.remove(index);
		if self.entries.is_empty() {
			self.active = 0;
			self.session = ReaderSession::default();
			self.mru.clear();
		} else {
			self.mru
				.retain(|id| self.entries.iter().any(|tab| tab.id == *id));
			self.active = self
				.mru
				.first()
				.and_then(|id| self.entry_index(*id))
				.unwrap_or_else(|| index.min(self.entries.len() - 1));
			self.session =
				std::mem::take(&mut self.entries[self.active].session);
			self.restore_cached_page();
			self.session.cancel_scroll_animation();
			self.entries[self.active].last_active = now;
			self.remember(self.entries[self.active].id);
		}
		Closed::Active
	}
	pub(super) fn request(
		&mut self,
		options: LayoutOptions,
		follow: bool,
	) -> Option<Request> {
		if self.session.web_loading || self.session.load_error.is_some() {
			return None;
		}
		let path = self.session.path.clone()?;
		self.request_serial += 1;
		self.session.version = self.request_serial;
		self.session.follow_update |= follow;
		self.session.requested_options = Some(options.clone());
		self.session.layout_pending = true;
		Some(Request {
			security: self.session.security.clone(),
			version: self.session.version,
			content_version: self.session.content_version,
			path,
			loaded: matches!(
				self.session.security.origin,
				crate::security::Origin::Web(_)
			)
			.then(|| self.session.document.clone())
			.flatten(),
			embed_baseline: (self.session.accepted_revision != 0
				&& self.session.accepted_revision
					== self.session.content_version)
				.then(|| match self.session.document.as_deref() {
					Some(document) => EmbedBaseline::from_document(document),
					None => EmbedBaseline::after_release(
						self.session.accepted_content_id,
					),
				}),
			workspace: None,
			options,
			requested: Instant::now(),
			coverage: f32::INFINITY,
			load_all_images: self.session.image_loading.all,
			requested_image: self.session.image_loading.requested.clone(),
		})
	}
	pub(super) fn release_inactive(&mut self, now: Instant) {
		let active = self.active();
		for (index, tab) in self.entries.iter_mut().enumerate() {
			if index != active
				&& now.duration_since(tab.last_active) >= RELEASE_AFTER
				&& tab.session.document.is_some()
				&& (!matches!(
					tab.session.security.origin,
					crate::security::Origin::Web(_)
				) || !tab.session.display.snapshot.blocks.is_empty())
			{
				tab.session.release_heavy();
				tab.geometry_bytes = 0;
			}
		}
	}
	pub(super) fn release_deadline(&self) -> Option<Instant> {
		self.entries
			.iter()
			.filter(|tab| {
				tab.session.document.is_some()
					&& (!matches!(
						tab.session.security.origin,
						crate::security::Origin::Web(_)
					) || !tab.session.display.snapshot.blocks.is_empty())
			})
			.map(|tab| tab.last_active + RELEASE_AFTER)
			.min()
	}
}

#[cfg(test)]
mod tests;
