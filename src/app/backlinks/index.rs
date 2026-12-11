//! Incremental link resolution within an open folder.
use crate::{link, watch::FileStamp};
use markview_commonmark::Dialect;
use std::{
	collections::{BTreeMap, HashMap, HashSet},
	path::{Component, Path, PathBuf},
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
		mpsc,
	},
	thread,
	time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Hit {
	pub(super) offset: usize,
	pub(super) excerpt: Arc<str>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Group {
	pub(super) id: u64,
	pub(super) source: Arc<Path>,
	pub(super) fingerprint: u64,
	pub(super) hits: Vec<Hit>,
}

pub(super) struct Patch {
	pub(super) target: Arc<Path>,
	pub(super) source: Arc<Path>,
	pub(super) group: Option<Arc<Group>>,
}

#[derive(Default)]
pub(in crate::app) struct Update {
	pub(super) patches: Vec<Patch>,
	pub(super) complete: bool,
	pub(super) skipped: usize,
}

#[derive(Default)]
pub(in crate::app) struct Changes {
	pub directories: Vec<(PathBuf, HashSet<PathBuf>)>,
	pub files: HashMap<PathBuf, bool>,
	pub audit: bool,
}

enum Work {
	Changes(Changes),
	Dialect(Dialect),
	Stop,
}

#[derive(Clone)]
pub(super) struct Input(mpsc::Sender<Work>);

impl Input {
	pub(super) fn changes(&self, changes: Changes) {
		let _ = self.0.send(Work::Changes(changes));
	}

	pub(super) fn dialect(&self, dialect: Dialect) {
		let _ = self.0.send(Work::Dialect(dialect));
	}
}

pub(super) struct Worker {
	pub(super) input: Input,
	cancel: Arc<AtomicBool>,
}

impl Worker {
	pub(super) fn start(
		root: PathBuf,
		dialect: Dialect,
		mut publish: impl FnMut(Update) + Send + 'static,
	) -> Self {
		let (tx, rx) = mpsc::channel();
		let cancel = Arc::new(AtomicBool::new(false));
		let stopped = cancel.clone();
		thread::spawn(move || {
			let mut index = Index::new(root, dialect);
			let mut last = None;
			while !stopped.load(Ordering::Relaxed) {
				let mut requests = rx.try_iter().take(16).peekable();
				if index.idle() && requests.peek().is_none() {
					let Ok(request) = rx.recv() else { break };
					index.request(request);
				}
				for request in requests {
					index.request(request);
				}
				let mut update = index.step(&stopped);
				// Publish one coherent batch and let the reader run between batches.
				let status = (update.complete, update.skipped);
				if !stopped.load(Ordering::Relaxed)
					&& (!update.patches.is_empty() || last != Some(status))
				{
					last = Some(status);
					publish(std::mem::take(&mut update));
				}
				if !index.idle() {
					thread::sleep(Duration::from_millis(2));
				}
			}
		});
		Self {
			input: Input(tx),
			cancel,
		}
	}
}

impl Drop for Worker {
	fn drop(&mut self) {
		self.cancel.store(true, Ordering::Relaxed);
		let _ = self.input.0.send(Work::Stop);
	}
}

type Paths = HashSet<Arc<Path>>;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
	Exact(PathBuf),
	Suffix(PathBuf),
}

struct Reference {
	exact: Vec<PathBuf>,
	suffix: PathBuf,
	direct: Option<PathBuf>,
	hits: Vec<Hit>,
}

impl Reference {
	fn new(root: &Path, source: &Path, url: &str) -> Option<Self> {
		let decoded = link::workspace_target(url)?;
		let name = Path::new(decoded.as_ref());
		let parent = source.parent().unwrap();
		let exact =
			link::workspace_candidates(name, parent, Some(root)).collect();
		let direct = url
			.split_once('?')
			.and_then(|(path, _)| link::workspace_target(path))
			.map(|path| parent.join(path.as_ref()));
		Some(Self {
			exact,
			suffix: link::workspace_suffix(name),
			direct,
			hits: Vec::new(),
		})
	}

	fn keys(&self) -> impl Iterator<Item = Key> + '_ {
		self.exact
			.iter()
			.chain(self.direct.iter())
			.map(|path| Key::Exact(dependency_path(path)))
			.chain(std::iter::once(Key::Suffix(self.suffix.clone())))
	}
}

fn lexical_path(path: &Path) -> PathBuf {
	let mut result = PathBuf::new();
	for component in path.components() {
		match component {
			Component::ParentDir => {
				result.pop();
			}
			Component::CurDir => {}
			_ => result.push(component),
		}
	}
	result
}

fn dependency_path(path: &Path) -> PathBuf {
	let path = lexical_path(path);
	// Match invalidation keys even on case-insensitive filesystems. Resolution
	// still uses the unchanged path and the filesystem's own rules.
	if let Some(text) = path.to_str()
		&& text.chars().any(char::is_uppercase)
	{
		return text.to_lowercase().into();
	}
	path
}

fn excerpt(text: &str, offset: usize) -> Arc<str> {
	let before = &text[..offset];
	let after = &text[offset..];
	let start = before
		.char_indices()
		.rev()
		.take(35)
		.take_while(|(_, ch)| *ch != '\n' && *ch != '\r')
		.last()
		.map_or(offset, |(i, _)| i);
	let line: String = before[start..]
		.chars()
		.chain(after.chars())
		.take_while(|ch| *ch != '\n' && *ch != '\r')
		.take(110)
		.collect();
	line.trim().into()
}

#[derive(Default)]
struct Source {
	stamp: FileStamp,
	fingerprint: u64,
	references: Vec<Reference>,
	incoming: HashMap<Arc<Path>, Arc<Group>>,
}

struct Index {
	root: PathBuf,
	dialect: Dialect,
	paths: HashMap<PathBuf, Paths>,
	suffixes: HashMap<PathBuf, Paths>,
	sources: HashMap<Arc<Path>, Source>,
	dependents: HashMap<Key, Paths>,
	exact: HashMap<PathBuf, Option<PathBuf>>,
	pending: BTreeMap<Arc<Path>, bool>,
	catalog_ready: bool,
	skipped: Paths,
	patches: Vec<Patch>,
}

impl Index {
	fn new(root: PathBuf, dialect: Dialect) -> Self {
		Self {
			root,
			dialect,
			paths: HashMap::new(),
			suffixes: HashMap::new(),
			sources: HashMap::new(),
			dependents: HashMap::new(),
			exact: HashMap::new(),
			pending: BTreeMap::new(),
			catalog_ready: false,
			skipped: HashSet::new(),
			patches: Vec::new(),
		}
	}

	fn idle(&self) -> bool {
		self.pending.is_empty()
	}

	fn add_path(&mut self, path: &Arc<Path>) {
		self.pending.insert(path.clone(), true);
		self.exact.remove(path.as_ref());
		for key in suffixes(path, &self.root) {
			self.suffixes.entry(key).or_default().insert(path.clone());
		}
	}

	fn remove_path(&mut self, path: &Arc<Path>) {
		self.pending.remove(path);
		self.skipped.remove(path);
		self.exact.remove(path.as_ref());
		for key in suffixes(path, &self.root) {
			let paths = self.suffixes.get_mut(&key).unwrap();
			paths.remove(path);
			if paths.is_empty() {
				self.suffixes.remove(&key);
			}
		}
		if let Some(mut source) = self.sources.remove(path) {
			self.unsubscribe(path, &source);
			self.publish_groups(path, &mut source, HashMap::new());
		}
	}

	fn request(&mut self, work: Work) {
		match work {
			Work::Changes(changes) => self.changed(changes),
			Work::Dialect(dialect) if self.dialect != dialect => {
				self.dialect = dialect;
				self.pending.extend(
					self.paths
						.values()
						.flatten()
						.map(|path| (path.clone(), true)),
				);
			}
			Work::Dialect(_) | Work::Stop => {}
		}
	}

	fn changed(&mut self, changes: Changes) {
		let mut affected = HashSet::new();
		let mut structural = false;
		for (dir, paths) in changes.directories {
			self.catalog_ready |= dir == self.root;
			let after: Paths =
				paths.into_iter().map(Arc::<Path>::from).collect();
			let before = self.paths.remove(&dir).unwrap_or_default();
			for path in before.difference(&after) {
				structural = true;
				self.affected(path, &mut affected);
				self.remove_path(path);
			}
			for path in after.difference(&before) {
				structural = true;
				self.affected(path, &mut affected);
				self.add_path(path);
			}
			if !after.is_empty() {
				self.paths.insert(dir, after);
			}
		}
		for (path, lookup_changed) in changes.files {
			if let Some(path) = self.note(&path).cloned() {
				self.pending.insert(path, true);
			} else if lookup_changed
				&& let Some(sources) =
					self.dependents.get(&Key::Exact(dependency_path(&path)))
			{
				structural = true;
				affected.extend(sources.iter().cloned());
			}
		}
		if structural {
			self.exact.clear();
		}
		if changes.audit {
			self.audit_files();
		}
		for path in affected {
			if self.note(&path).is_some() {
				self.pending.entry(path).or_insert(false);
			}
		}
	}

	fn audit_files(&mut self) {
		self.pending.extend(
			self.paths
				.values()
				.flatten()
				.filter(|path| {
					self.skipped.contains(*path)
						|| self.sources.get(*path).is_none_or(|source| {
							source.stamp != crate::watch::file_stamp(path)
						})
				})
				.map(|path| (path.clone(), true)),
		);
	}

	fn affected(&self, path: &Path, affected: &mut Paths) {
		let keys = std::iter::once(Key::Exact(dependency_path(path)))
			.chain(suffixes(path, &self.root).map(Key::Suffix));
		for key in keys {
			affected.extend(
				self.dependents.get(&key).into_iter().flatten().cloned(),
			);
		}
	}

	fn note(&self, path: &Path) -> Option<&Arc<Path>> {
		self.paths.get(path.parent()?)?.get(path)
	}

	fn exact_path(&mut self, path: &Path) -> Option<Arc<Path>> {
		if let Some(note) = self.note(path) {
			return Some(note.clone());
		}
		if !lexical_path(path).starts_with(&self.root) {
			return None;
		}
		let canonical = self
			.exact
			.entry(path.to_owned())
			.or_insert_with(|| path.canonicalize().ok());
		// An existing exact match has precedence even when it is outside the index.
		canonical.as_ref().map(|path| Arc::from(path.as_path()))
	}

	fn resolve(&mut self, reference: &Reference) -> Option<Arc<Path>> {
		for path in &reference.exact {
			if let Some(resolved) = self.exact_path(path) {
				return self.note(&resolved).cloned();
			}
		}
		if let Some(paths) = self.suffixes.get(&reference.suffix)
			&& paths.len() == 1
		{
			return paths.iter().next().cloned();
		}
		let path = self.exact_path(reference.direct.as_deref()?)?;
		self.note(&path).cloned()
	}

	fn unsubscribe(&mut self, path: &Path, source: &Source) {
		let keys: HashSet<_> =
			source.references.iter().flat_map(Reference::keys).collect();
		for key in keys {
			let paths = self.dependents.get_mut(&key).unwrap();
			paths.remove(path);
			if paths.is_empty() {
				self.dependents.remove(&key);
				if let Key::Exact(path) = key {
					self.exact.remove(&path);
				}
			}
		}
	}

	fn read_source(&mut self, path: &Arc<Path>, source: &mut Source) {
		let stamp = crate::watch::file_stamp(path);
		let source_text = path
			.canonicalize()
			.ok()
			.filter(|canonical| canonical.as_path() == path.as_ref())
			.and_then(|_| crate::file::read_document(path).ok());
		let Some(text) = source_text else {
			self.skipped.insert(path.clone());
			return;
		};
		self.skipped.remove(path);
		self.unsubscribe(path, source);
		source.stamp = stamp;
		let links = markview_commonmark::source_links(&text, self.dialect);
		let mut references = HashMap::new();
		for link in &links {
			let url = super::super::anchor::link_target(&link.url);
			if let Some(reference) = references
				.entry(url)
				.or_insert_with(|| Reference::new(&self.root, path, url))
			{
				reference.hits.push(Hit {
					offset: link.range.start,
					excerpt: excerpt(&text, link.range.start),
				});
			}
		}
		source.references = references.into_values().flatten().collect();
		source.fingerprint = if source.references.is_empty() {
			0
		} else {
			markview_document::stable_fingerprint(text.as_bytes())
		};
		for key in source.references.iter().flat_map(Reference::keys) {
			self.dependents.entry(key).or_default().insert(path.clone());
		}
	}

	fn publish_groups(
		&mut self,
		path: &Arc<Path>,
		source: &mut Source,
		groups: HashMap<Arc<Path>, Arc<Group>>,
	) {
		for target in source
			.incoming
			.keys()
			.filter(|target| !groups.contains_key(*target))
		{
			self.patches.push(Patch {
				target: target.clone(),
				source: path.clone(),
				group: None,
			});
		}
		for (target, group) in &groups {
			if source.incoming.get(target) != Some(group) {
				self.patches.push(Patch {
					target: target.clone(),
					source: path.clone(),
					group: Some(group.clone()),
				});
			}
		}
		source.incoming = groups;
	}

	fn step(&mut self, cancelled: &AtomicBool) -> Update {
		let deadline = std::time::Instant::now() + Duration::from_millis(12);
		while let Some((path, dirty)) = self.pending.pop_first() {
			if cancelled.load(Ordering::Relaxed) {
				break;
			}
			let mut source = self.sources.remove(&path).unwrap_or_default();
			if dirty {
				self.read_source(&path, &mut source);
			}
			let mut hits = HashMap::<_, Vec<_>>::new();
			for reference in &source.references {
				if let Some(target) = self.resolve(reference)
					&& target != path
				{
					hits.entry(target)
						.or_default()
						.extend_from_slice(&reference.hits);
				}
			}
			let groups = hits
				.into_iter()
				.map(|(target, mut hits)| {
					hits.sort_unstable_by_key(|hit| hit.offset);
					(
						target,
						Arc::new(Group {
							id: markview_document::fingerprint(&path),
							source: path.clone(),
							fingerprint: source.fingerprint,
							hits,
						}),
					)
				})
				.collect();
			self.publish_groups(&path, &mut source, groups);
			self.sources.insert(path, source);
			if std::time::Instant::now() >= deadline {
				break;
			}
		}
		if self.exact.len() > 65_536 {
			self.exact.clear();
		}
		Update {
			patches: std::mem::take(&mut self.patches),
			complete: self.catalog_ready && self.pending.is_empty(),
			skipped: self.skipped.len(),
		}
	}
}

fn suffixes<'a>(
	path: &'a Path,
	root: &Path,
) -> impl Iterator<Item = PathBuf> + 'a {
	let relative = path.strip_prefix(root).unwrap_or(Path::new(""));
	std::iter::successors(Some(relative), |path| {
		path.components()
			.next()
			.map(|part| path.strip_prefix(part.as_os_str()).unwrap())
	})
	.filter(|path| !path.as_os_str().is_empty())
	.map(Path::to_owned)
}

#[cfg(test)]
mod tests {
	use super::*;
	use proptest::prelude::*;

	fn files(root: &Path, names: &[&str]) -> (PathBuf, HashSet<PathBuf>) {
		(
			root.to_owned(),
			names.iter().map(|name| root.join(name)).collect(),
		)
	}

	fn drain(index: &mut Index) -> Vec<Patch> {
		let stopped = AtomicBool::new(false);
		let mut patches = Vec::new();
		loop {
			let update = index.step(&stopped);
			patches.extend(update.patches);
			if update.complete {
				return patches;
			}
		}
	}

	#[test]
	fn new_candidates_rebind_unchanged_sources_and_ambiguity_clears_them() {
		let temp = crate::test_support::TestDir::new();
		let root = temp.path().canonicalize().unwrap();
		let origin = root.join("origin");
		let left = root.join("left");
		let right = root.join("right");
		for dir in [&origin, &left, &right] {
			std::fs::create_dir(dir).unwrap();
		}
		let source = origin.join("Source.md");
		std::fs::write(&source, "[[Note]] [[Note#Heading]]").unwrap();
		std::fs::write(left.join("Note.md"), "").unwrap();
		let mut index = Index::new(root.clone(), Dialect::default());
		index.changed(Changes {
			directories: vec![
				files(&root, &[]),
				files(&origin, &["Source.md"]),
				files(&left, &["Note.md"]),
			],
			..Changes::default()
		});
		let initial = drain(&mut index);
		assert_eq!(initial.len(), 1);
		assert_eq!(&*initial[0].target, left.join("Note.md"));
		assert_eq!(initial[0].group.as_ref().unwrap().hits.len(), 2);

		std::fs::write(right.join("Note.md"), "").unwrap();
		index.changed(Changes {
			directories: vec![files(&right, &["Note.md"])],
			..Changes::default()
		});
		assert_eq!(index.pending.get(source.as_path()), Some(&false));
		let ambiguous = drain(&mut index);
		assert_eq!(ambiguous.len(), 1);
		assert!(ambiguous[0].group.is_none());

		std::fs::write(origin.join("Note.md"), "").unwrap();
		index.changed(Changes {
			directories: vec![files(&origin, &["Note.md", "Source.md"])],
			..Changes::default()
		});
		assert_eq!(index.pending.get(source.as_path()), Some(&false));
		let closer = drain(&mut index);
		assert_eq!(closer.len(), 1);
		assert_eq!(&*closer[0].target, origin.join("Note.md"));
		assert_eq!(closer[0].group.as_ref().unwrap().hits.len(), 2);
	}

	#[test]
	fn ordinary_content_events_parse_only_the_changed_file() {
		let temp = crate::test_support::TestDir::new();
		let root = temp.path().canonicalize().unwrap();
		let note = root.join("Note.md");
		std::fs::write(&note, "First version.").unwrap();
		std::fs::write(root.join("Link.md"), "[[Note]]").unwrap();
		let mut index = Index::new(root.clone(), Dialect::default());
		index.changed(Changes {
			directories: vec![files(&root, &["Note.md", "Link.md"])],
			..Changes::default()
		});
		assert_eq!(drain(&mut index).len(), 1);
		std::fs::write(&note, "Changed body.").unwrap();
		index.changed(Changes {
			files: HashMap::from([(note.clone(), false)]),
			..Changes::default()
		});
		assert_eq!(
			index.pending.keys().map(AsRef::as_ref).collect::<Vec<_>>(),
			[note.as_path()]
		);
		assert!(drain(&mut index).is_empty());
	}

	#[test]
	fn audit_updates_outgoing_references_after_a_missed_save() {
		let temp = crate::test_support::TestDir::new();
		let root = temp.path().canonicalize().unwrap();
		let source = root.join("Source.md");
		std::fs::write(&source, "[Link](Target%20%E5%AD%97.md?view=read)")
			.unwrap();
		std::fs::write(root.join("Target 字.md"), "").unwrap();
		let mut index = Index::new(root.clone(), Dialect::default());
		index.changed(Changes {
			directories: vec![files(&root, &["Target 字.md", "Source.md"])],
			..Changes::default()
		});
		let initial = drain(&mut index);
		assert_eq!(initial.len(), 1);
		assert_eq!(&*initial[0].target, root.join("Target 字.md"));
		std::fs::write(&source, "No references.").unwrap();
		index.changed(Changes {
			audit: true,
			..Changes::default()
		});
		let updates = drain(&mut index);
		assert_eq!(updates.len(), 1);
		assert!(updates[0].group.is_none());
	}

	proptest! {
		#![proptest_config(ProptestConfig::with_cases(24))]
		#[test]
		fn incremental_backlinks_match_a_fresh_scan(
			edits in prop::collection::vec((0..4usize, 0..4usize), 1..18),
		) {
			let temp = crate::test_support::TestDir::new();
			let root = temp.path().canonicalize().unwrap();
			let left = root.join("left");
			let right = root.join("right");
			std::fs::create_dir(&left).unwrap();
			std::fs::create_dir(&right).unwrap();
			let names = [left.join("Note.md"), left.join("Other.md"), right.join("Note.md"), right.join("Other.md")];
			let bodies = [None, Some("[[Note]]"), Some("[[Other]] [[left/Note#heading]]"), Some("body")];
			let mut index = Index::new(root.clone(), Dialect::default());
			let mut published = BTreeMap::new();
			for (slot, body) in edits {
				let changed = &names[slot];
				if let Some(body) = bodies[body] {
					std::fs::write(changed, body).unwrap();
				} else if changed.exists() {
					std::fs::remove_file(changed).unwrap();
				}
				let directories = [&root, &left, &right].into_iter().map(|dir| (
					dir.clone(), names.iter().filter(|path| path.parent() == Some(dir.as_path()) && path.exists()).cloned().collect(),
				)).collect::<Vec<_>>();
				index.changed(Changes { directories: directories.clone(), files: HashMap::from([(changed.clone(), false)]), audit: false });
				for patch in drain(&mut index) {
					let edge = (patch.target, patch.source);
					if let Some(group) = patch.group { published.insert(edge, group); } else { published.remove(&edge); }
				}
				let mut fresh = Index::new(root.clone(), Dialect::default());
				fresh.changed(Changes { directories, ..Changes::default() });
				let rebuilt = drain(&mut fresh).into_iter().map(|patch| ((patch.target, patch.source), patch.group.unwrap())).collect::<BTreeMap<_, _>>();
				prop_assert_eq!(&published, &rebuilt);
			}
		}
	}

	#[test]
	#[ignore = "manual index timing"]
	fn workspace_backlink_index_performance() {
		let temp = crate::test_support::TestDir::new();
		let root = temp.path().canonicalize().unwrap();
		let target = root.join("Target.md");
		std::fs::write(&target, "# Heading").unwrap();
		let mut paths = HashSet::from([target]);
		for i in 0..10_000 {
			let source = root.join(format!("Note-{i}.md"));
			std::fs::write(
				&source,
				"# Source\n\nA link to [[Target#Heading]].",
			)
			.unwrap();
			paths.insert(source);
		}
		let (send, receive) = mpsc::channel();
		let worker =
			Worker::start(root.clone(), Dialect::default(), move |update| {
				send.send(update).unwrap()
			});
		let start = std::time::Instant::now();
		worker.input.changes(Changes {
			directories: vec![(root, paths)],
			..Changes::default()
		});
		let mut groups = 0;
		loop {
			let update = receive.recv_timeout(Duration::from_secs(10)).unwrap();
			groups += update.patches.len();
			if update.complete {
				break;
			}
		}
		assert_eq!(groups, 10_000);
		eprintln!(
			"10,001 files and {groups} references indexed in {:?}",
			start.elapsed()
		);
	}
}
