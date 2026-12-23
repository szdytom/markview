//! The current folder's reverse links and the reader's backlinks drawer.
mod index;
use super::{App, SendEvent, folder};
use crate::{
	security::{Origin, Security, Trust},
	settings::EffectiveDialect,
	state::{Command, DocumentCommand, ReaderSession},
};
pub(super) use index::Update;
use index::{Changes, Group, Hit, Worker};
use std::{
	collections::{BTreeMap, HashMap},
	path::{Path, PathBuf},
	sync::{Arc, atomic::Ordering},
	time::Instant,
};

#[derive(Default)]
struct Incoming {
	count: usize,
	groups: BTreeMap<Arc<Path>, Arc<Group>>,
	revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Count {
	Indexing,
	Known(usize),
}

#[derive(Default)]
pub(super) struct Workspace {
	pub(super) root: Option<PathBuf>,
	worker: Option<Worker>,
	incoming: HashMap<Arc<Path>, Incoming>,
	revision: u64,
	complete: bool,
	skipped: usize,
	jump: Option<SourceJump>,
	pub(super) view: View,
}

impl Workspace {
	fn path<'a>(&self, doc: &'a ReaderSession) -> Option<&'a Path> {
		let root = self.root.as_deref()?;
		let path = doc.path.as_deref()?;
		(matches!(doc.security.origin, Origin::Local(_))
			&& crate::link::is_markdown(path)
			&& eligible(root, path))
		.then_some(path)
	}

	pub(super) fn count(&self, doc: &ReaderSession) -> Option<Count> {
		let target = self.path(doc)?;
		let count = self.incoming.get(target).map_or(0, |entry| entry.count);
		Some(if self.complete || count > 0 {
			Count::Known(count)
		} else {
			Count::Indexing
		})
	}

	pub(super) fn complete(&self) -> bool {
		self.complete
	}

	pub(super) fn has_status(&self) -> bool {
		!self.complete || self.skipped != 0
	}

	pub(super) fn skipped(&self) -> usize {
		self.skipped
	}

	pub(super) fn clear_jump(&mut self) {
		self.jump = None;
	}

	pub(super) fn observer(
		&self,
		root: PathBuf,
	) -> impl Fn(&folder::observe::Update) + Send + use<> {
		let input = self.worker.as_ref().map(|worker| worker.input.clone());
		move |update| {
			let Some(input) = &input else { return };
			if update.catalog_changed.is_empty()
				&& update.files.is_empty()
				&& !update.audit_files
			{
				return;
			}
			input.changes(Changes {
				directories: update
					.directories
					.iter()
					.filter(|(dir, _)| {
						update.catalog_changed.contains(dir)
							&& eligible(&root, dir)
					})
					.map(|(dir, children)| {
						(
							dir.clone(),
							children
								.iter()
								.filter(|child| {
									!child.directory
										&& crate::link::is_markdown(&child.path)
										&& eligible(&root, &child.path)
								})
								.map(|child| child.path.clone())
								.collect(),
						)
					})
					.collect(),
				files: update
					.files
					.iter()
					.filter(|(path, _)| eligible(&root, path))
					.map(|(path, structural)| (path.clone(), *structural))
					.collect(),
				audit: update.audit_files,
			});
		}
	}

	pub(super) fn set_dialect(&self, dialect: EffectiveDialect) {
		if let Some(worker) = &self.worker {
			worker.input.dialect(parser_dialect(dialect));
		}
	}

	fn apply(&mut self, active: Option<&Path>, update: Update) -> bool {
		let mut repaint =
			self.complete != update.complete || self.skipped != update.skipped;
		self.complete = update.complete;
		self.skipped = update.skipped;
		for patch in update.patches {
			repaint |= active == Some(patch.target.as_ref());
			let bucket = self.incoming.entry(patch.target.clone()).or_default();
			if let Some(old) = bucket.groups.remove(&patch.source) {
				bucket.count -= old.hits.len();
			}
			if let Some(group) = patch.group {
				bucket.count += group.hits.len();
				bucket.groups.insert(patch.source, group);
			}
			self.revision = self.revision.wrapping_add(1);
			bucket.revision = self.revision;
			if bucket.groups.is_empty() {
				self.incoming.remove(&patch.target);
			}
		}
		repaint && active.is_some()
	}
}

fn parser_dialect(dialect: EffectiveDialect) -> markview_commonmark::Dialect {
	markview_commonmark::Dialect {
		hard_breaks: dialect.hard_breaks,
		highlight_marks: dialect.highlight_marks,
		ofm: dialect.ofm,
		grid_tables: dialect.grid_tables,
		math_dollars_block: dialect.math_dollars_block,
	}
}

fn eligible(root: &Path, path: &Path) -> bool {
	path.strip_prefix(root).is_ok_and(|relative| {
		relative.components().all(|part| {
			matches!(part, std::path::Component::Normal(_))
				&& !crate::link::workspace_excluded(
					Path::new(part.as_os_str()),
					true,
				)
		})
	})
}

#[derive(Default)]
pub(super) struct View {
	target: Option<PathBuf>,
	revision: u64,
	groups: Vec<Arc<Group>>,
	group_rows: HashMap<u64, usize>,
	focus: Option<Command>,
	expanded: Option<usize>,
}

impl View {
	fn sync(
		&mut self,
		path: Option<&Path>,
		incoming: Option<&Incoming>,
	) -> bool {
		let changed = self.target.as_deref() != path;
		let revision = incoming.map_or(0, |entry| entry.revision);
		if changed || self.revision != revision {
			let expanded = if changed {
				None
			} else {
				self.expanded.map(|i| self.groups[i].source.clone())
			};
			self.target = path.map(Path::to_owned);
			self.revision = revision;
			self.groups = incoming
				.into_iter()
				.flat_map(|entry| entry.groups.values())
				.cloned()
				.collect();
			self.group_rows.clear();
			self.group_rows.extend(
				self.groups
					.iter()
					.enumerate()
					.map(|(i, group)| (group.id, i)),
			);
			if changed {
				self.focus = None;
			}
			self.expanded = expanded.and_then(|path| {
				self.groups
					.binary_search_by(|group| group.source.cmp(&path))
					.ok()
			});
		}
		changed
	}

	pub(super) fn len(&self) -> usize {
		self.groups.len()
			+ self.expanded.map_or(0, |i| self.groups[i].hits.len())
	}

	pub(super) fn row(&self, row: usize) -> Option<Row<'_>> {
		let mut group = row;
		let mut hit = None;
		if let Some(expanded) = self.expanded
			&& row > expanded
		{
			let hits = self.groups[expanded].hits.len();
			let offset = row - expanded - 1;
			if offset < hits {
				group = expanded;
				hit = Some(offset);
			} else {
				group -= hits;
			}
		}
		Some(Row {
			group: self.groups.get(group)?,
			hit,
			expanded: self.expanded == Some(group),
		})
	}

	fn command_row(&self, command: Command) -> Option<usize> {
		let Command::Document(DocumentCommand::Backlink(id, hit)) = command
		else {
			return None;
		};
		let i = *self.group_rows.get(&id)?;
		let row = i + self
			.expanded
			.filter(|j| *j < i)
			.map_or(0, |j| self.groups[j].hits.len());
		match hit {
			Some(offset) if self.expanded == Some(i) => self.groups[i]
				.hits
				.binary_search_by_key(&offset, |hit| hit.offset)
				.ok()
				.map(|i| row + 1 + i),
			Some(_) => None,
			None => Some(row),
		}
	}
}

pub(super) struct Row<'a> {
	group: &'a Group,
	hit: Option<usize>,
	pub(super) expanded: bool,
}

impl<'a> Row<'a> {
	pub(super) fn command(&self) -> Command {
		Command::Document(DocumentCommand::Backlink(
			self.group.id,
			self.hit.map(|i| self.group.hits[i].offset),
		))
	}

	pub(super) fn source(&self) -> &'a Path {
		&self.group.source
	}

	pub(super) fn count(&self) -> usize {
		self.group.hits.len()
	}

	pub(super) fn excerpt(&self) -> Option<&'a str> {
		self.hit.map(|i| self.group.hits[i].excerpt.as_ref())
	}
}

struct SourceJump {
	path: PathBuf,
	fingerprint: u64,
	offset: usize,
}

impl<P: SendEvent> App<P> {
	pub(super) fn start_backlinks(&mut self, generation: u64, root: PathBuf) {
		let proxy = self.proxy.clone();
		let worker = Worker::start(
			root.clone(),
			parser_dialect(self.preferences.values.effective_dialect()),
			move |update| {
				proxy
					.send(super::Event::BacklinksUpdated { generation, update })
			},
		);
		self.folder.backlinks = Workspace {
			root: Some(root),
			worker: Some(worker),
			..Workspace::default()
		};
	}

	pub(super) fn backlinks_updated(
		&mut self,
		generation: u64,
		update: Update,
	) {
		if generation != self.folder.generation.load(Ordering::Relaxed) {
			return;
		}
		let active = self
			.folder
			.backlinks
			.path(&self.readers.session)
			.map(Path::to_owned);
		if self.folder.backlinks.apply(active.as_deref(), update) {
			self.ensure_backlinks();
			self.redraw();
		}
	}

	pub(super) fn ensure_backlinks(&mut self) {
		if !self.interaction.overlays.outline.backlinks()
			|| !self.interaction.overlays.outline.open()
		{
			return;
		}
		let workspace = &mut self.folder.backlinks;
		let Some(path) = workspace.path(&self.readers.session) else {
			let before_width = self.options().width;
			self.interaction.overlays.outline.set_backlinks(false);
			self.remember_outline_visibility();
			if self.options().width != before_width {
				self.request(false);
			}
			return;
		};
		let incoming = workspace.incoming.get(path);
		let changed = workspace.view.sync(Some(path), incoming);
		let max = self.backlinks_max_scroll();
		let outline = &mut self.interaction.overlays.outline;
		outline.backlink_scroll.set_max(max);
		if changed {
			outline.backlink_scroll.reset();
			let scope = Command::Document(DocumentCommand::Backlink(0, None))
				.widget_id()
				.scope;
			self.interaction.widgets.focus = self
				.interaction
				.widgets
				.focus
				.filter(|id| id.scope != scope);
			self.interaction.widgets.captured = self
				.interaction
				.widgets
				.captured
				.filter(|id| id.scope != scope);
		}
	}

	pub(super) fn backlinks_max_scroll(&self) -> f32 {
		super::chrome::backlinks::list(
			self.outline_drawer(),
			self.folder.backlinks.view.len(),
			0.0,
			self.folder.backlinks.has_status(),
		)
		.max_scroll()
	}

	pub(super) fn backlink_command(&mut self, command: DocumentCommand) {
		match command {
			DocumentCommand::Backlinks | DocumentCommand::BacklinksTab => {
				self.show_backlinks()
			}
			DocumentCommand::Backlink(id, hit) => {
				self.activate_backlink(id, hit)
			}
			_ => unreachable!("not a backlinks command"),
		}
	}

	fn show_backlinks(&mut self) {
		if self.folder.backlinks.path(&self.readers.session).is_none() {
			return;
		}
		let before_width = self.options().width;
		if self.interaction.overlays.outline.open()
			&& self.interaction.overlays.outline.backlinks()
		{
			self.interaction.close_outline();
		} else {
			if self.folder_inset() == 0.0 {
				self.set_folder_open(false);
			}
			self.interaction.overlays.outline.set_backlinks(true);
			if !self.interaction.overlays.outline.open() {
				self.interaction.toggle_outline(0, None);
			}
			self.interaction.widgets.focus = None;
			self.ensure_backlinks();
		}
		if self.options().width != before_width {
			self.request(false);
		}
		self.redraw();
	}

	fn activate_backlink(&mut self, id: u64, hit: Option<usize>) {
		self.ensure_backlinks();
		if !self.interaction.outline_owns_input()
			|| !self.interaction.overlays.outline.backlinks()
		{
			return;
		}
		let command = Command::Document(DocumentCommand::Backlink(id, hit));
		let workspace = &mut self.folder.backlinks;
		let Some(row) = workspace.view.command_row(command) else {
			return;
		};
		let item = workspace.view.row(row).unwrap();
		if let Some(hit) = item.hit {
			let Hit { offset, .. } = item.group.hits[hit];
			let fingerprint = item.group.fingerprint;
			let source = item.group.source.to_path_buf();
			// The path can be replaced after the background index read it.
			if !std::fs::symlink_metadata(&source)
				.is_ok_and(|metadata| metadata.is_file())
				|| source.canonicalize().ok().as_ref() != Some(&source)
			{
				return;
			}
			if self.folder_inset() == 0.0 {
				self.interaction.close_outline();
			}
			self.open_document(source.clone(), Security::local(Trust::Trusted));
			self.folder.backlinks.jump = Some(SourceJump {
				path: source,
				fingerprint,
				offset,
			});
			self.apply_backlink_jump();
		} else {
			workspace.view.expanded =
				(!item.expanded).then_some(workspace.view.group_rows[&id]);
			self.reveal_backlink(command);
			self.redraw();
		}
	}

	pub(super) fn move_backlinks(&mut self, delta: isize) {
		self.ensure_backlinks();
		let view = &self.folder.backlinks.view;
		let current = view
			.focus
			.filter(|command| {
				self.interaction.widgets.focus == Some(command.widget_id())
			})
			.and_then(|command| view.command_row(command));
		let row = current
			.map_or(0, |i| i.saturating_add_signed(delta))
			.min(view.len().saturating_sub(1));
		if let Some(row) = view.row(row) {
			let command = row.command();
			self.interaction.widgets.focus = Some(command.widget_id());
			self.reveal_backlink(command);
			self.redraw();
		}
	}

	pub(super) fn reveal_backlink(&mut self, command: Command) {
		let view = &mut self.folder.backlinks.view;
		let Some(row) = view.command_row(command) else {
			return;
		};
		view.focus = Some(command);
		let rows = view.len();
		let drawer = self.outline_drawer();
		let scroll = &mut self.interaction.overlays.outline.backlink_scroll;
		let list = super::chrome::backlinks::list(
			drawer,
			rows,
			scroll.offset(),
			self.folder.backlinks.has_status(),
		);
		scroll.set_max(list.max_scroll());
		let rect = list.row_rect(row);
		let delta = if rect.y < list.viewport.y {
			rect.y - list.viewport.y
		} else {
			(rect.y + rect.h - list.viewport.y - list.viewport.h).max(0.0)
		};
		if delta != 0.0 {
			scroll.jump_to(list.scroll + delta);
		}
	}

	pub(super) fn apply_backlink_jump(&mut self) {
		let Some(jump) = self.folder.backlinks.jump.as_ref() else {
			return;
		};
		let viewport = self.viewport();
		let session = &mut self.readers.session;
		if session.path.as_ref() != Some(&jump.path) {
			return;
		}
		if session.load_error.is_some() {
			self.folder.backlinks.clear_jump();
			return;
		}
		if session.accepted_revision != session.content_version
			|| !session.snapshot_complete
			|| session.layout_pending
		{
			return;
		}
		let jump = self.folder.backlinks.jump.take().unwrap();
		let Some(document) = session.document.as_deref() else {
			return;
		};
		let Some(parse) = document.markdown_parse() else {
			return;
		};
		if markview_document::stable_fingerprint(parse.source.as_bytes())
			!= jump.fingerprint
		{
			return;
		}
		let snapshot = &session.display.snapshot;
		let position = markview_layout::source::SourceIndex::new(
			parse.source.clone(),
			&parse.document,
			&parse.map,
		)
		.source_to_preview(
			snapshot,
			&session.display.horizontal,
			jump.offset,
		);
		let y = position.map(|position| position.rect.y).or_else(|| {
			let raw = parse
				.blocks()
				.iter()
				.find(|block| {
					parse
						.block_source(block)
						.is_some_and(|range| range.contains(&jump.offset))
				})?
				.id();
			snapshot
				.blocks
				.iter()
				.find(|block| {
					block.id == raw
						|| document
							.composition()
							.and_then(|composition| {
								composition.origins.get(&block.id)
							})
							.is_some_and(|origin| {
								origin.source.0 == 0 && origin.block == raw
							})
				})
				.map(|block| block.y)
		});
		if let Some(y) = y {
			let y = y.clamp(0.0, snapshot.scroll_limit(viewport));
			self.readers.session.cancel_scroll_animation();
			self.readers.session.animate_scroll_to(y, Instant::now());
			self.after_scroll();
		}
	}
}
