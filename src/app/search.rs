//! Session search, asynchronous matching, navigation and bottom chrome.
use super::chrome::{
	components::{ButtonKind, CONTROL},
	icons,
};
use super::{App, Button, SendEvent};
use crate::loaded::LoadedDocument;
use crate::state::{ChromeCommand, SearchCommand};
use crate::{
	layout::{Draw, Paint, Rect},
	state::{Command, PanelPage, TextField},
};
use markview_document::{BlockId, Document, DocumentRevision};
use markview_layout::{
	scene::{PlacedBlock, ScrollbarMetrics, Viewport},
	search::{SearchIndex, SearchMatch, SearchOptions},
	text_input::TextInput,
};
use std::{
	ops::Range,
	path::PathBuf,
	sync::{Arc, Condvar, Mutex, atomic::Ordering},
	time::{Duration, Instant},
};

pub(super) const HEIGHT: f32 = 44.0;
const ACTION_PITCH: f32 = CONTROL + 4.0;
const ACTIONS_WIDTH: f32 = 12.0 + CONTROL + 4.0 * ACTION_PITCH;

pub(super) fn bottom(open: bool) -> f32 {
	if open { HEIGHT } else { super::BOTTOM }
}

/// Incremental edits allocate new block IDs in the middle of reading order.
fn matches_in_block(
	document: &Document,
	matches: &[SearchMatch],
	block: BlockId,
) -> Range<usize> {
	let path = document.path_of(block);
	let start =
		matches.partition_point(|hit| document.path_of(hit.block) < path);
	let len = matches[start..].partition_point(|hit| hit.block == block);
	start..start + len
}

fn search_scroll_target(
	block: &PlacedBlock,
	rect: Rect,
	geometry: Viewport,
	metrics: ScrollbarMetrics,
	max_scroll: f32,
) -> f32 {
	let clip = geometry.clip();
	let obscured = |scroll| {
		let geometry = Viewport { scroll, ..geometry };
		let visible = geometry.window_rect(rect);
		(0..block.layout.overflow.len()).any(|index| {
			block
				.overflow_scrollbar(index, geometry, 0.0, metrics, true)
				.is_some_and(|bar| bar.bars().0.intersect(visible).is_some())
		})
	};
	let visible = geometry.window_rect(rect);
	if visible.y >= clip.y
		&& visible.y + visible.h <= clip.y + clip.h
		&& !obscured(geometry.scroll)
	{
		return geometry.scroll.clamp(0.0, max_scroll);
	}
	let typical = (rect.y - clip.h * 0.25).clamp(0.0, max_scroll);
	if obscured(typical) {
		rect.y.clamp(0.0, max_scroll)
	} else {
		typical
	}
}
#[derive(Default, Clone)]
pub(crate) struct SearchState {
	pub input: TextInput,
	pub document: Option<Arc<LoadedDocument>>,
	pub open: bool,
	pub options: SearchOptions,
	pub matches: Arc<[SearchMatch]>,
	pub current: Option<usize>,
	pub retained: Option<SearchMatch>,
	pub pending_navigation: bool,
	pub queued_navigation: Option<bool>,
	pub dirty: bool,
	pub sequence: u64,
	/// A tab can reparse the same file version after the worker switches files.
	content: Option<(u64, DocumentRevision)>,
	pub query: String,
	pub preparing: bool,
	progress_at: Option<Instant>,
	/// The search input had focus when its tab was switched away from.
	pub focused: bool,
	/// A restored query still needs to be put into the text editor.
	pub needs_query: bool,
}
impl SearchState {
	fn prepare(&mut self, sequence: u64) {
		self.sequence = sequence;
		self.preparing = true;
		self.progress_at = Some(Instant::now() + Duration::from_millis(100));
		self.dirty = true;
		self.pending_navigation = false;
	}
	pub(super) fn progress_deadline(&self) -> Option<Instant> {
		self.progress_at.filter(|_| self.open && self.preparing)
	}
	fn status(&self, lang: crate::lang::Lang) -> String {
		if self.preparing && self.progress_at.is_none() {
			lang.search_searching().to_owned()
		} else if let Some(i) = self.current {
			format!("{} / {}", i + 1, self.matches.len())
		} else {
			self.matches.len().to_string()
		}
	}
}
pub(super) struct Result {
	path: PathBuf,
	content: u64,
	sequence: u64,
	matches: Arc<[SearchMatch]>,
}
struct Request {
	path: PathBuf,
	content: u64,
	sequence: u64,
	document: Arc<LoadedDocument>,
	query: String,
	options: SearchOptions,
}
type Inbox = crate::mailbox::Inbox<Request, Option<DocumentRevision>>;

pub(super) struct Worker {
	inbox: Arc<(Mutex<Inbox>, Condvar)>,
	control: Arc<crate::mailbox::Control>,
	handle: Option<std::thread::JoinHandle<()>>,
}
impl Worker {
	pub(super) fn new(done: impl Fn(Result) + Send + 'static) -> Self {
		let inbox = Arc::new((Mutex::new(Inbox::default()), Condvar::new()));
		let control = Arc::new(crate::mailbox::Control::default());
		let index_serial = control.clone();
		let shared = inbox.clone();
		let serial = control.clone();
		let handle = std::thread::Builder::new()
			.name("markview-search".into())
			.spawn(move || {
				let mut cache: Option<(DocumentRevision, SearchIndex)> = None;
				loop {
					let (request, index_version) = {
						let (lock, wake) = &*shared;
						let mut inbox = Inbox::lock(lock);
						while inbox.pending.is_none()
							&& !inbox.stopped
							&& !inbox.release
						{
							inbox = Inbox::recover(lock, wake.wait(inbox));
						}
						if inbox.stopped {
							break;
						}
						if std::mem::take(&mut inbox.release) {
							cache = None;
							if inbox.pending.is_none() {
								continue;
							}
						}
						(
							inbox.pending.take().unwrap(),
							index_serial.generation.load(Ordering::Relaxed),
						)
					};
					let cancelled = || {
						serial.sequence.load(Ordering::Relaxed)
							!= request.sequence
					};
					if cancelled() {
						continue;
					}
					let revision = request.document.revision();
					if cache.as_ref().is_none_or(|(v, _)| *v != revision) {
						cache = Some((
							revision,
							match SearchIndex::new_cancellable(
								&request.document,
								|| {
									index_serial
										.generation
										.load(Ordering::Relaxed)
										!= index_version
								},
							) {
								Some(index) => index,
								None => continue,
							},
						));
					}
					if let Some(matches) =
						cache.as_ref().unwrap().1.find_cancellable(
							&request.query,
							request.options,
							cancelled,
						)
						&& !cancelled()
					{
						done(Result {
							path: request.path,
							content: request.content,
							sequence: request.sequence,
							matches: matches.into(),
						});
					}
				}
			})
			.unwrap();
		Self {
			inbox,
			control,
			handle: Some(handle),
		}
	}
	pub(super) fn cancel(&self) -> u64 {
		self.control.sequence.fetch_add(1, Ordering::Relaxed) + 1
	}
	pub(super) fn release(&self) {
		self.cancel();
		self.control.generation.fetch_add(1, Ordering::Relaxed);
		let (lock, wake) = &*self.inbox;
		let mut inbox = Inbox::lock(lock);
		inbox.pending = None;
		inbox.control = None;
		inbox.release = true;
		wake.notify_one();
	}

	fn submit(&self, request: Request) {
		let (lock, wake) = &*self.inbox;
		let mut inbox = Inbox::lock(lock);
		let revision = request.document.revision();
		if inbox.control != Some(revision) {
			inbox.control = Some(revision);
			self.control.generation.fetch_add(1, Ordering::Relaxed);
		}
		if inbox.stopped {
			return;
		}
		inbox.pending = Some(request);
		wake.notify_one();
	}
}
impl Worker {
	pub(super) fn shutdown(&mut self) {
		self.cancel();
		self.control.generation.fetch_add(1, Ordering::Relaxed);
		let (lock, wake) = &*self.inbox;
		{
			let mut inbox = Inbox::lock(lock);
			inbox.stopped = true;
			inbox.pending = None;
		}
		wake.notify_one();
		if let Some(handle) = self.handle.take() {
			crate::shutdown::join_within(handle, "Search worker");
		}
	}
}
impl Drop for Worker {
	fn drop(&mut self) {
		self.shutdown();
	}
}
impl<P: SendEvent> App<P> {
	/// Search commands: opening and closing the bar, moving between matches
	/// and toggling the matching options.
	pub(super) fn search_command(&mut self, command: SearchCommand) {
		match command {
			SearchCommand::SearchOpen => self.open_new_search(),
			SearchCommand::SearchClose => self.close_search(),
			SearchCommand::SearchNext | SearchCommand::SearchPrevious => {
				self.navigate_search(command == SearchCommand::SearchPrevious);
				self.interaction.widgets.focus = Some(
					Command::Chrome(ChromeCommand::FocusInput(
						TextField::Search,
					))
					.widget_id(),
				);
				self.sync_input();
			}
			SearchCommand::SearchCase | SearchCommand::SearchWord => {
				let options = &mut self.readers.session.search.options;
				if command == SearchCommand::SearchCase {
					options.case_sensitive = !options.case_sensitive;
				} else {
					options.whole_word = !options.whole_word;
				}
				self.search_changed();
			}
		}
	}

	pub(super) fn bottom(&self) -> f32 {
		bottom(self.readers.session.search.open)
	}
	pub(super) fn open_search(&mut self) {
		self.open_search_with(false);
	}
	pub(super) fn open_new_search(&mut self) {
		self.open_search_with(true);
	}
	fn open_search_with(&mut self, fresh: bool) {
		if self.interaction.overlays.modal_open()
			|| self.readers.session.path.is_none()
		{
			return;
		}
		if !super::chrome::folder::docked(
			self.dimensions().0,
			self.tab_strip.phone,
		) {
			self.set_folder_open(false);
			self.folder.stop_animation();
		}
		self.clear_input_focus();
		self.show_panel(PanelPage::Closed);
		self.readers.session.search.open = true;
		self.readers.session.search.focused = true;
		// The bar shrinks the reading area, which changes what a centered
		// picture has to fit into.
		self.reflow_at = Some(Instant::now());
		if fresh {
			let search = &mut self.readers.session.search;
			search.input.set_text(&mut self.ui, "");
			search.query.clear();
			search.matches = Arc::default();
			search.current = None;
			search.retained = None;
			self.search_changed();
		} else if let Some(selection) = self.interaction.selection {
			let session = &mut self.readers.session;
			let text = session
				.display
				.snapshot
				.extract_text(selection, session.accepted_revision);
			if !text.is_empty() {
				session.search.input.set_text(&mut self.ui, &text);
				self.search_changed();
			}
		}
		self.interaction.widgets.focus = Some(
			Command::Chrome(ChromeCommand::FocusInput(TextField::Search))
				.widget_id(),
		);
		self.readers.session.search.input.select_all(&mut self.ui);
		self.sync_input();
		self.search_tick();
		self.redraw();
	}
	pub(super) fn close_search(&mut self) {
		self.clear_input_focus();
		self.readers.session.search.open = false;
		self.readers.session.search.focused = false;
		self.readers.session.search.pending_navigation = false;
		self.reflow_at = Some(Instant::now());
		self.readers.session.search.queued_navigation = None;
		self.redraw();
	}
	/// Saves whether the search box owns the keyboard before a tab switch.
	pub(super) fn capture_search_focus(&mut self) {
		self.readers.session.search.focused =
			self.focused_input() == Some(TextField::Search);
	}
	/// Re-arms the stored search focus without touching the query.
	pub(super) fn restore_search_focus(&mut self) {
		let focused = self.readers.session.search.open
			&& self.readers.session.search.focused
			&& !self.panel_has_focus();
		if focused {
			self.interaction.widgets.focus = Some(
				Command::Chrome(ChromeCommand::FocusInput(TextField::Search))
					.widget_id(),
			);
		}
		self.sync_input();
	}
	/// Applies the active tab's own search bar after a switch or restore.
	pub(super) fn restore_search(&mut self) {
		if self.readers.session.search.needs_query {
			self.readers.session.search.needs_query = false;
			let query = self.readers.session.search.query.clone();
			self.readers
				.session
				.search
				.input
				.set_text(&mut self.ui, &query);
		}
		self.reflow_at = Some(Instant::now());
		self.restore_search_focus();
		self.search_changed();
	}
	pub(super) fn search_changed(&mut self) {
		let search = &mut self.readers.session.search;
		search.prepare(self.search_worker.cancel());
		search.queued_navigation = None;
		self.search_tick();
		self.redraw();
	}
	pub(super) fn search_progress_tick(&mut self, now: Instant) {
		let search = &mut self.readers.session.search;
		if search.progress_deadline().is_some_and(|at| at <= now) {
			search.progress_at = None;
			self.redraw();
		}
	}
	pub(super) fn search_tick(&mut self) {
		let session = &mut self.readers.session;
		let search = &mut session.search;
		if !search.open
			|| search.input.is_composing()
			|| !session.parse_complete
		{
			return;
		}
		let (Some(document), Some(path)) = (
			search.document.as_ref().or(session.document.as_ref()),
			session.path.as_ref(),
		) else {
			return;
		};
		let content = (session.content_version, document.revision());
		if !search.dirty && search.content == Some(content) {
			return;
		}
		let document = document.clone();
		if !search.dirty {
			search.prepare(self.search_worker.cancel());
		}
		search.dirty = false;
		search.content = Some(content);
		search.query = search.input.text().to_owned();
		self.search_worker.submit(Request {
			path: path.clone(),
			content: session.content_version,
			sequence: search.sequence,
			document,
			query: search.query.clone(),
			options: search.options,
		});
	}
	pub(super) fn search_ready(&mut self, result: Result) {
		let session = &mut self.readers.session;
		if session.path.as_ref() != Some(&result.path)
			|| session.content_version != result.content
			|| session.search.sequence != result.sequence
		{
			return;
		}
		let search = &mut session.search;
		let previous = search
			.current
			.and_then(|i| search.matches.get(i))
			.cloned()
			.or_else(|| search.retained.take());
		search.current = previous.and_then(|old| {
			let document =
				search.document.as_ref().or(session.document.as_ref())?;
			if old.revision != document.revision() {
				return None;
			}
			let hits = matches_in_block(document, &result.matches, old.block);
			result.matches[hits.clone()]
				.binary_search_by_key(&(old.field, old.range.start), |hit| {
					(hit.field, hit.range.start)
				})
				.ok()
				.map(|i| hits.start + i)
				.filter(|&i| result.matches[i] == old)
		});
		search.matches = result.matches;
		search.preparing = false;
		search.progress_at = None;
		if let Some(backwards) = search.queued_navigation.take() {
			self.navigate_search(backwards);
		}
		self.redraw();
	}
	pub(super) fn navigate_search(&mut self, backwards: bool) {
		self.search_tick();
		let session = &mut self.readers.session;
		let search = &mut session.search;
		if search.open && search.preparing {
			session.saved_reading = None;
			search.queued_navigation = Some(backwards);
			return;
		}
		if !search.open || search.matches.is_empty() {
			return;
		}
		session.saved_reading = None;
		let count = search.matches.len();
		let index = search.current.map_or_else(
			|| {
				let y = |m: &SearchMatch| {
					session
						.display
						.snapshot
						.search_selection(m, session.accepted_revision)
						.and_then(|s| {
							let anchor = session
								.display
								.snapshot
								.resolve_position(s.anchor)?;
							let b =
								&session.display.snapshot.blocks[anchor.block];
							b.layout.text[anchor.node]
								.clusters
								.iter()
								.find(|c| c.range.contains(&anchor.offset))
								.and_then(|c| {
									b.rect(c.command, c.rect)
										.map(|rect| b.y + rect.y)
								})
						})
						.or_else(|| {
							session
								.display
								.snapshot
								.blocks
								.iter()
								.find(|b| b.id == m.block)
								.map(|b| b.y)
						})
						.unwrap_or(f32::INFINITY)
				};
				if backwards {
					search
						.matches
						.iter()
						.rposition(|m| y(m) <= session.scrolling.offset)
						.unwrap_or(count - 1)
				} else {
					search
						.matches
						.iter()
						.position(|m| y(m) >= session.scrolling.offset)
						.unwrap_or(0)
				}
			},
			|i| {
				if backwards {
					(i + count - 1) % count
				} else {
					(i + 1) % count
				}
			},
		);
		search.current = Some(index);
		search.pending_navigation = true;
		let hit = &search.matches[index];
		let mut changed = false;
		for &id in hit.enclosing.iter() {
			let declared = search
				.document
				.as_ref()
				.or(session.document.as_ref())
				.unwrap()
				.details_declared(id)
				.unwrap();
			if !session.details_open.get(&id).copied().unwrap_or(declared) {
				Arc::make_mut(&mut session.details_open).insert(id, true);
				changed = true;
			}
		}
		if changed {
			self.present_disclosures();
		}
		self.apply_search_navigation();
		self.redraw();
	}
	pub(super) fn apply_search_navigation(&mut self) {
		let viewport = self.viewport();
		let geometry = self.view_geometry();
		let metrics = self
			.preferences
			.values
			.stylesheet
			.overflow_scrollbar_metrics();
		let session = &mut self.readers.session;
		let search = &mut session.search;
		if !search.open || !search.pending_navigation {
			return;
		}
		session.saved_reading = None;
		// A pending follow-to-end would override the jump on the final layout.
		session.follow_update = false;
		session.display.follow_end_revision = None;
		session.scrolling.target = None;
		if session.accepted_revision != session.content_version {
			return;
		}
		let Some(hit) = search.current.and_then(|i| search.matches.get(i))
		else {
			return;
		};
		let Some(selection) = session
			.display
			.snapshot
			.search_selection(hit, session.accepted_revision)
		else {
			self.worker.prioritize(f32::INFINITY);
			return;
		};
		let Some(anchor) =
			session.display.snapshot.resolve_position(selection.anchor)
		else {
			return;
		};
		let Some(focus) =
			session.display.snapshot.resolve_position(selection.focus)
		else {
			return;
		};
		let block_index = anchor.block;
		let block = &session.display.snapshot.blocks[block_index];
		let node = &block.layout.text[anchor.node];
		let Some(cluster) = node
			.clusters
			.iter()
			.find(|c| c.range.contains(&anchor.offset))
		else {
			search.pending_navigation = false;
			return;
		};
		for (oi, overflow) in block.layout.overflow.iter().enumerate() {
			if overflow.commands.contains(&cluster.command) {
				let rect = block.overflow_rect(oi).unwrap();
				let origin = block.command_offset(cluster.command).unwrap()[0];
				let offset = session
					.display
					.horizontal
					.entry((block_index, oi))
					.or_default();
				let x = cluster.rect.x + origin;
				let end = if anchor.node == focus.node {
					node.clusters
						.iter()
						.filter(|c| {
							c.range.start < focus.offset
								&& c.range.end > anchor.offset
								&& (c.rect.y - cluster.rect.y).abs() < 0.5
						})
						.map(|c| c.rect.x + c.rect.w + origin)
						.fold(x + cluster.rect.w, f32::max)
				} else {
					x + cluster.rect.w
				};
				if x < rect.x + *offset
					|| end > rect.x + overflow.rect.w + *offset
				{
					let target =
						if end - x > overflow.rect.w || x < rect.x + *offset {
							x - rect.x
						} else {
							end - rect.x - overflow.rect.w
						};
					*offset = target.clamp(
						0.0,
						(overflow.content_width - overflow.rect.w).max(0.0),
					);
				}
			}
		}
		let mut rect = block.rect(cluster.command, cluster.rect).unwrap();
		let (offset, _) = block.command_view(
			cluster.command,
			block_index,
			&session.display.horizontal,
		);
		rect.x -= offset;
		rect.y += block.y;
		let max_scroll = session.display.snapshot.scroll_limit(viewport);
		let to =
			search_scroll_target(block, rect, geometry, metrics, max_scroll);
		session.cancel_scroll_animation();
		session.scrolling.offset = to;
		session.search.pending_navigation = false;
		self.worker.prioritize(session.coverage(viewport));
	}
	pub(super) fn search_input_rect(&self) -> Rect {
		let (width, height, _) = self.dimensions();
		Rect {
			x: 12.0 + self.folder_chrome_inset(),
			y: height - HEIGHT + 6.0,
			w: (width - self.folder_chrome_inset() - ACTIONS_WIDTH - 128.0)
				.max(100.0),
			h: CONTROL,
		}
	}
	pub(super) fn search_buttons(&self) -> Vec<Button> {
		if !self.readers.session.search.open
			|| self.interaction.overlays.modal_open()
			|| self.interaction.panel_open()
		{
			return vec![];
		}
		let (width, _, _) = self.dimensions();
		let lang = self.preferences.values.lang();
		let search = &self.readers.session.search;
		let input = self.search_input_rect();
		let actions = [
			(
				lang.search_case(),
				SearchCommand::SearchCase,
				icons::CASE_SENSITIVE,
				search.options.case_sensitive,
			),
			(
				lang.search_word(),
				SearchCommand::SearchWord,
				icons::WHOLE_WORD,
				search.options.whole_word,
			),
			(
				lang.search_previous(),
				SearchCommand::SearchPrevious,
				icons::UP,
				false,
			),
			(
				lang.search_next(),
				SearchCommand::SearchNext,
				icons::DOWN,
				false,
			),
			(
				lang.panel_close(),
				SearchCommand::SearchClose,
				icons::CLOSE,
				false,
			),
		];
		std::iter::once(Button {
			id: crate::app::widgets::id(Command::Chrome(
				ChromeCommand::FocusInput(TextField::Search),
			)),
			clip: None,
			kind: ButtonKind::Quiet,
			enabled: true,
			rect: input,
			label: (lang.search_placeholder()).into(),
			icon: None,
			tooltip: None,
			marker: None,
			active: false,
			action: Command::Chrome(ChromeCommand::FocusInput(
				TextField::Search,
			)),
		})
		.chain(actions.into_iter().enumerate().map(
			|(i, (label, command, icon, active))| {
				let action = Command::Search(command);
				Button {
					id: crate::app::widgets::id(action),
					clip: None,
					kind: ButtonKind::Quiet,
					enabled: true,
					rect: Rect {
						x: width - ACTIONS_WIDTH + i as f32 * ACTION_PITCH,
						w: CONTROL,
						..input
					},
					label: label.into(),
					icon: Some(icon),
					tooltip: None,
					marker: None,
					active,
					action,
				}
			},
		))
		.collect()
	}
	pub(super) fn draw_search(&mut self) -> Vec<Draw> {
		if !self.readers.session.search.open {
			return vec![];
		}
		use markview_layout::style::{ColorField as C, Condition};
		let (width, height, _) = self.dimensions();
		let search = &self.readers.session.search;
		let lang = self.preferences.values.lang();
		let count = search.status(lang);
		let mut out = vec![
			Draw::Rect(
				Rect {
					x: self.folder_chrome_inset(),
					y: height - HEIGHT,
					w: width - self.folder_chrome_inset(),
					h: HEIGHT,
				},
				Paint::Styled(Condition::Statusbar, C::Background),
			),
			Draw::Rect(
				Rect {
					x: self.folder_chrome_inset(),
					y: height - HEIGHT,
					w: width - self.folder_chrome_inset(),
					h: 1.0,
				},
				Paint::Styled(Condition::Statusbar, C::BorderColor),
			),
		];
		self.ui.appearance = self.ui.stylesheet.text(
			&markview_layout::style::TextAppearance::default(),
			Condition::Ui,
		);
		let rect = self.search_input_rect();
		let count = self.ui.fit(
			&count,
			12.0,
			width - ACTIONS_WIDTH - rect.x - rect.w - 24.0,
		);
		out.extend(self.ui.label(
			&count,
			12.0,
			rect.x + rect.w + 12.0,
			height - 16.0,
			Paint::Styled(Condition::Statusbar, C::Color),
		));
		for button in self.search_buttons() {
			if matches!(
				button.action,
				Command::Chrome(ChromeCommand::FocusInput(_))
			) {
				continue;
			}
			out.extend(super::chrome::components::draw_button(
				&mut self.ui,
				&crate::app::widgets::Drawn::new(
					&self.interaction,
					self.controls.as_ref(),
				),
				&button,
				true,
			));
		}
		out
	}
	pub(super) fn draw_search_highlights(&self) -> Vec<Draw> {
		use markview_layout::style::{ColorField as C, Condition};
		let session = &self.readers.session;
		let search = &session.search;
		let Some(document) = &session.document else {
			return vec![];
		};
		if !search.open
			|| search.matches.first().is_none_or(|hit| {
				hit.revision != session.display.snapshot.revision
			})
			|| session.accepted_revision != session.content_version
		{
			return vec![];
		}
		let geometry = self.view_geometry();
		let visible = session.scrolling.offset
			..session.scrolling.offset + self.viewport();
		let mut out = Vec::new();
		let mut block = None;
		let mut hits = 0..0;
		session.display.snapshot.visit_search_clusters(
			&session.display.horizontal,
			visible,
			|id, field, range, mut rect| {
				if block != Some(id) {
					block = Some(id);
					hits = matches_in_block(document, &search.matches, id);
				}
				let matches = &search.matches[hits.clone()];
				let first = matches.partition_point(|hit| {
					hit.field < field
						|| (hit.field == field && hit.range.end <= range.start)
				});
				let mut active = None;
				for (i, hit) in matches.iter().enumerate().skip(first) {
					if hit.field != field || hit.range.start >= range.end {
						break;
					}
					active = Some(
						active.unwrap_or(false)
							|| search.current == Some(hits.start + i),
					);
				}
				if let Some(active) = active {
					rect.x += geometry.left;
					rect.y += geometry.top - geometry.scroll;
					out.push(Draw::Rect(
						rect,
						Paint::Styled(
							if active {
								Condition::SearchCurrent
							} else {
								Condition::Search
							},
							C::Background,
						),
					));
				}
			},
		);
		vec![Draw::Clipped {
			rect: geometry.clip(),
			draws: out,
		}]
	}
}

#[cfg(test)]
mod tests;
