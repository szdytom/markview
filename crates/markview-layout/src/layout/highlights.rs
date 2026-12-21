//! The layout owner retains pending inputs and accepts only its current epoch.
use super::{LayoutOptions, expand_tabs_mapped};
use crate::{
	background::{Executor, Task, Wake},
	document::{Block, BlockId},
	style::Condition,
};
use std::{
	collections::{HashMap, HashSet, VecDeque},
	ops::Range,
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
		mpsc,
	},
	time::Duration,
};
use web_time::Instant;
pub(super) type HighlightLines =
	Vec<Vec<(Range<usize>, Option<crate::style::Color>)>>;
pub(super) type HighlightResult = Arc<HighlightLines>;
type Message = (u64, u64, Option<HighlightResult>);

pub(super) struct Highlights {
	cache: HashMap<u64, HighlightResult>,
	tx: mpsc::Sender<Message>,
	rx: mpsc::Receiver<Message>,
	current: HashSet<u64>,
	inflight: HashSet<u64>,
	finished: HashSet<u64>,
	/// Synchronous jobs wait for the first top-level block that uses them.
	deferred: HashMap<BlockId, Vec<(u64, Task)>>,
	pending: VecDeque<(u64, Task)>,
	pending_keys: HashSet<u64>,
	epoch: u64,
	identity: Option<(u64, Option<Arc<str>>, usize, usize)>,
	cancel: Arc<AtomicBool>,
	executor: Arc<dyn Executor>,
	wake: Wake,
}
impl Highlights {
	pub(super) fn new(executor: Arc<dyn Executor>, wake: Wake) -> Self {
		let (tx, rx) = mpsc::channel();
		executor.on_available(wake.clone());
		Self {
			cache: HashMap::new(),
			tx,
			rx,
			current: HashSet::new(),
			inflight: HashSet::new(),
			finished: HashSet::new(),
			deferred: HashMap::new(),
			pending: VecDeque::new(),
			pending_keys: HashSet::new(),
			epoch: 0,
			identity: None,
			cancel: Arc::new(AtomicBool::new(false)),
			executor,
			wake,
		}
	}
	pub(super) fn results(&self) -> &HashMap<u64, HighlightResult> {
		&self.cache
	}
	pub(super) fn clear(&mut self) {
		self.cancel.store(true, Ordering::Relaxed);
		self.cancel = Arc::new(AtomicBool::new(false));
		self.epoch += 1;
		self.identity = None;
		self.deferred.clear();
		self.pending.clear();
		self.pending_keys.clear();
		self.inflight.clear();
		self.finished.clear();
		self.current.clear();
		self.cache.clear();
		while self.rx.try_recv().is_ok() {}
	}
	pub(super) fn prepare(
		&mut self,
		document: u64,
		blocks: &[Block],
		options: &LayoutOptions,
	) {
		let theme = resolved_theme(options);
		let line_bytes = options.limits.highlight_line_bytes;
		let identity = (
			document,
			theme.clone(),
			line_bytes,
			options.limits.highlight_bytes,
		);
		if self.identity.as_ref() != Some(&identity) {
			let cache = std::mem::take(&mut self.cache);
			self.clear();
			self.cache = cache;
			self.identity = Some(identity);
		}
		self.deferred.clear();
		let synchronous = self.executor.synchronous();
		let mut candidates = Vec::new();
		collect(blocks, theme.as_deref(), line_bytes, &mut candidates);
		let mut seen = HashSet::new();
		candidates.retain(|(key, ..)| seen.insert(*key));
		let mut bytes = 0usize;
		self.current = candidates
			.iter()
			.filter_map(|(key, _, text, _)| {
				bytes = bytes.saturating_add(text.len());
				(bytes <= options.limits.highlight_bytes).then_some(*key)
			})
			.collect();
		self.cache.retain(|key, _| self.current.contains(key));
		for (key, language, text, block) in candidates {
			if !self.current.contains(&key)
				|| self.cache.contains_key(&key)
				|| self.finished.contains(&key)
				|| self.inflight.contains(&key)
				|| self.pending_keys.contains(&key)
			{
				continue;
			}
			let language = language.to_owned();
			let text = text.to_owned();
			let theme = theme.clone();
			let cancel = self.cancel.clone();
			let epoch = self.epoch;
			let tx = self.tx.clone();
			let wake = self.wake.clone();
			let task = Task::new(text.len(), move || {
				let result = std::panic::catch_unwind(
					std::panic::AssertUnwindSafe(|| {
						if cancel.load(Ordering::Relaxed) {
							return None;
						}
						let mut highlighter =
							crate::highlight::Highlighter::new(
								&language,
								theme.as_deref(),
							);
						// No line can receive a color without a syntax and a theme.
						if !highlighter.colors_enabled() {
							return None;
						}
						let mut colored = Vec::new();
						for line in super::code::code_lines(&text) {
							if cancel.load(Ordering::Relaxed) {
								return None;
							}
							colored.push(highlighter.highlight(
								&expand_tabs_mapped(line, 4).0,
								line_bytes,
							));
						}
						(!cancel.load(Ordering::Relaxed)
							&& colored
								.iter()
								.flatten()
								.any(|(_, color)| color.is_some()))
						.then(|| Arc::new(colored))
					}),
				)
				.ok()
				.flatten();
				let _ = tx.send((epoch, key, result));
				wake();
			});
			if synchronous {
				self.deferred.entry(block).or_default().push((key, task));
			} else {
				self.pending_keys.insert(key);
				self.pending.push_back((key, task));
			}
		}
		self.submit();
	}
	pub(super) fn activate(&mut self, block: &Block) {
		if let Some(tasks) = self.deferred.remove(&block.id()) {
			self.pending.extend(tasks);
			self.submit();
			self.poll();
		}
	}
	fn submit(&mut self) {
		while let Some((key, task)) = self.pending.pop_front() {
			match self.executor.try_submit(task) {
				Ok(()) => {
					self.pending_keys.remove(&key);
					self.inflight.insert(key);
				}
				Err(task) => {
					self.pending.push_front((key, task));
					break;
				}
			}
		}
	}
	pub(super) fn poll(&mut self) -> bool {
		let mut changed = false;
		while let Ok(message) = self.rx.try_recv() {
			changed |= self.store(message);
		}
		self.submit();
		changed
	}
	pub(super) fn settle(&mut self) -> bool {
		let mut changed = self.poll();
		let deadline = Instant::now() + HIGHLIGHT_WAIT;
		while !self.inflight.is_empty() || !self.pending.is_empty() {
			let Some(remaining) =
				deadline.checked_duration_since(Instant::now())
			else {
				log::warn!(
					"Highlights: current work exceeded the export deadline"
				);
				self.cancel.store(true, Ordering::Relaxed);
				self.pending.clear();
				self.pending_keys.clear();
				self.inflight.clear();
				break;
			};
			match self
				.rx
				.recv_timeout(remaining.min(Duration::from_millis(50)))
			{
				Ok(message) => {
					changed |= self.store(message);
				}
				Err(mpsc::RecvTimeoutError::Timeout) => {}
				Err(mpsc::RecvTimeoutError::Disconnected) => break,
			}
			self.submit();
		}
		changed
	}
	fn store(&mut self, (epoch, key, result): Message) -> bool {
		if epoch != self.epoch || !self.current.contains(&key) {
			return false;
		}
		self.inflight.remove(&key);
		self.finished.insert(key);
		if let Some(result) = result {
			self.cache.insert(key, result);
			true
		} else {
			false
		}
	}
}
impl Drop for Highlights {
	fn drop(&mut self) {
		self.cancel.store(true, Ordering::Relaxed);
	}
}

fn resolved_theme(options: &LayoutOptions) -> Option<Arc<str>> {
	options
		.codeblock_theme_override
		.as_deref()
		.or(options
			.stylesheet
			.rule(Condition::CodeBlock)
			.theme
			.as_deref())
		.map(Arc::from)
}
pub(super) fn key(
	block: &Block,
	theme: Option<&str>,
	line_bytes: usize,
) -> u64 {
	// Sealing already hashed the language and source. Anchors and embeds
	// affect geometry identity but must not consume a second highlight budget.
	let code = if block.anchors().is_empty() && block.note_embed().is_none() {
		block.content_key()
	} else {
		crate::document::semantic_key(block.kind())
	};
	crate::document::fingerprint(&(code, theme, line_bytes))
}
fn collect<'a>(
	blocks: &'a [Block],
	theme: Option<&str>,
	line_bytes: usize,
	out: &mut Vec<(u64, &'a str, &'a str, BlockId)>,
) {
	for block in blocks {
		block.for_each_code_leaf(&mut |leaf, language, text| {
			out.push((key(leaf, theme, line_bytes), language, text, block.id()))
		});
	}
}
const HIGHLIGHT_WAIT: Duration = Duration::from_secs(30);

#[cfg(test)]
mod tests {
	use super::*;
	use std::sync::Mutex;
	#[derive(Default)]
	struct Controlled {
		tasks: Mutex<Vec<Task>>,
		full: AtomicBool,
	}
	impl Executor for Controlled {
		fn try_submit(&self, task: Task) -> Result<(), Task> {
			if self.full.load(Ordering::Relaxed) {
				return Err(task);
			}
			self.tasks.lock().unwrap().push(task);
			Ok(())
		}
	}
	#[test]
	fn many_backpressured_blocks_are_queued_once_across_reflows() {
		for count in [2_000, 16_000] {
			let text: String = (0..count)
				.map(|index| format!("```rust\nlet n = {index};\n```\n\n"))
				.collect();
			let document = markview_commonmark::parse(text);
			let executor = Arc::new(Controlled::default());
			executor.full.store(true, Ordering::Relaxed);
			let mut highlights =
				Highlights::new(executor.clone(), Arc::new(|| {}));
			let start = Instant::now();
			highlights.prepare(
				document.content_key().get(),
				document.blocks(),
				&LayoutOptions::default(),
			);
			eprintln!(
				"highlight preparation: {count} blocks in {:?}",
				start.elapsed()
			);
			assert_eq!(highlights.pending.len(), count);
			assert_eq!(highlights.pending_keys.len(), count);
			highlights.prepare(
				document.content_key().get(),
				document.blocks(),
				&LayoutOptions {
					width: 100.,
					..LayoutOptions::default()
				},
			);
			assert_eq!(highlights.pending.len(), count);
			assert_eq!(highlights.pending_keys.len(), count);
			executor.full.store(false, Ordering::Relaxed);
			highlights.poll();
			assert!(highlights.pending.is_empty());
			assert!(highlights.pending_keys.is_empty());
			assert_eq!(executor.tasks.lock().unwrap().len(), count);
			assert_eq!(highlights.inflight.len(), count);
			highlights.clear();
			assert!(highlights.inflight.is_empty());
		}
	}

	#[test]
	fn epochs_reject_late_results_and_reflow_does_not_duplicate_jobs() {
		let executor = Arc::new(Controlled::default());
		let mut highlights = Highlights::new(executor.clone(), Arc::new(|| {}));
		let doc = markview_commonmark::parse(
			"---\ntitle: N\n---\n\n```rust\nlet n = 1;\n```\n",
		);
		let options = LayoutOptions::default();
		highlights.prepare(
			doc.document.content_key().get(),
			doc.blocks(),
			&options,
		);
		assert_eq!(executor.tasks.lock().unwrap().len(), 2);
		highlights.prepare(
			doc.document.content_key().get(),
			doc.blocks(),
			&LayoutOptions {
				width: 100.,
				..options.clone()
			},
		);
		assert_eq!(executor.tasks.lock().unwrap().len(), 2);
		let old_epoch = highlights.epoch;
		let old_key = *highlights.current.iter().next().unwrap();
		highlights.clear();
		highlights.prepare(
			doc.document.content_key().get(),
			doc.blocks(),
			&options,
		);
		highlights
			.tx
			.send((old_epoch, old_key, Some(Arc::new(Vec::new()))))
			.unwrap();
		assert!(!highlights.poll());
		assert!(highlights.cache.is_empty());
		let tasks = std::mem::take(&mut *executor.tasks.lock().unwrap());
		for task in tasks {
			task.run();
		}
		assert!(highlights.poll());
		assert!(highlights.inflight.is_empty());
		assert_eq!(highlights.cache.len(), 2);
		let theme = LayoutOptions {
			codeblock_theme_override: Some("none".into()),
			..options.clone()
		};
		highlights.prepare(
			doc.document.content_key().get(),
			doc.blocks(),
			&theme,
		);
		assert!(highlights.cache.is_empty());
		highlights.prepare(
			doc.document.content_key().get(),
			doc.blocks(),
			&LayoutOptions {
				limits: crate::limits::Limits {
					highlight_line_bytes: 1,
					..theme.limits
				},
				..theme
			},
		);
		assert!(highlights.cache.is_empty());
	}
	#[test]
	fn unpainted_highlights_skip_reflow_and_resubmission_across_edits() {
		let woke = Arc::new(AtomicBool::new(false));
		let flag = woke.clone();
		let executor = Arc::new(Controlled::default());
		let mut highlights = Highlights::new(
			executor.clone(),
			Arc::new(move || flag.store(true, Ordering::Relaxed)),
		);
		let options = LayoutOptions::default();
		let doc =
			markview_commonmark::parse("```unknownlang\nplain source\n```\n");
		highlights.prepare(
			doc.document.content_key().get(),
			doc.blocks(),
			&options,
		);
		let key = *highlights.current.iter().next().unwrap();
		let mut tasks = std::mem::take(&mut *executor.tasks.lock().unwrap());
		assert_eq!(tasks.len(), 1);
		tasks.remove(0).run();
		assert!(woke.load(Ordering::Relaxed));
		assert!(!highlights.settle());
		assert!(highlights.cache.is_empty());
		assert!(highlights.finished.contains(&key));
		assert!(highlights.inflight.is_empty());
		highlights.prepare(
			doc.document.content_key().get(),
			doc.blocks(),
			&options,
		);
		assert!(executor.tasks.lock().unwrap().is_empty());
		assert!(highlights.pending.is_empty());
		assert!(highlights.cache.is_empty());

		let edited =
			markview_commonmark::parse("```unknownlang\nedited source\n```\n");
		highlights.prepare(
			edited.document.content_key().get(),
			edited.blocks(),
			&options,
		);
		let new_key = *highlights.current.iter().next().unwrap();
		assert_ne!(new_key, key);
		let mut tasks = std::mem::take(&mut *executor.tasks.lock().unwrap());
		assert_eq!(tasks.len(), 1);
		tasks.remove(0).run();
		assert!(!highlights.poll());
		assert!(highlights.cache.is_empty());
		assert!(highlights.finished.contains(&new_key));
	}

	#[test]
	fn mixed_painted_and_overlong_lines_keep_their_regions() {
		let executor = Arc::new(Controlled::default());
		let mut highlights = Highlights::new(executor.clone(), Arc::new(|| {}));
		let source = "```rust\nlet x = 1;\nlet y = 222222222222222222222222222222;\n```\n";
		let doc = markview_commonmark::parse(source);
		let options = LayoutOptions {
			limits: crate::limits::Limits {
				highlight_line_bytes: 12,
				..Default::default()
			},
			..Default::default()
		};
		highlights.prepare(
			doc.document.content_key().get(),
			doc.blocks(),
			&options,
		);
		let key = *highlights.current.iter().next().unwrap();
		let mut tasks = std::mem::take(&mut *executor.tasks.lock().unwrap());
		assert_eq!(tasks.len(), 1);
		tasks.remove(0).run();
		assert!(highlights.poll());
		let result = highlights.cache.get(&key).unwrap();
		assert_eq!(result.len(), 2);
		assert!(
			result[0].iter().any(|(_, color)| color.is_some()),
			"the short line keeps its syntax colors"
		);
		assert_eq!(result[1], vec![(0..39, None)]);
		highlights.prepare(
			doc.document.content_key().get(),
			doc.blocks(),
			&options,
		);
		assert!(executor.tasks.lock().unwrap().is_empty());
		assert_eq!(highlights.cache.len(), 1);
	}

	#[test]
	fn unknown_language_budget_then_rust_does_not_resubmit_or_starve() {
		let executor = Arc::new(Controlled::default());
		let mut highlights = Highlights::new(executor.clone(), Arc::new(|| {}));
		let doc = markview_commonmark::parse(
			"```unknownlang\nplain source\n```\n\n```rust\nlet y = 2;\n```\n",
		);
		let base = LayoutOptions::default();
		let mut candidates = Vec::new();
		collect(
			doc.blocks(),
			resolved_theme(&base).as_deref(),
			base.limits.highlight_line_bytes,
			&mut candidates,
		);
		assert_eq!(candidates.len(), 2);
		let options = LayoutOptions {
			limits: crate::limits::Limits {
				highlight_bytes: candidates[0].2.len(),
				..base.limits
			},
			..base
		};
		highlights.prepare(
			doc.document.content_key().get(),
			doc.blocks(),
			&options,
		);
		assert_eq!(highlights.current.len(), 1);
		let unknown_key = *highlights.current.iter().next().unwrap();
		let mut tasks = std::mem::take(&mut *executor.tasks.lock().unwrap());
		assert_eq!(tasks.len(), 1);
		tasks.remove(0).run();
		assert!(!highlights.poll());
		assert!(highlights.cache.is_empty());
		assert!(highlights.finished.contains(&unknown_key));
		highlights.prepare(
			doc.document.content_key().get(),
			doc.blocks(),
			&options,
		);
		assert!(executor.tasks.lock().unwrap().is_empty());
		assert!(highlights.pending.is_empty());

		let edited = markview_commonmark::parse("```rust\nlet y = 2;\n```\n");
		highlights.prepare(
			edited.document.content_key().get(),
			edited.blocks(),
			&options,
		);
		let rust_key = *highlights.current.iter().next().unwrap();
		let mut tasks = std::mem::take(&mut *executor.tasks.lock().unwrap());
		assert_eq!(tasks.len(), 1);
		tasks.remove(0).run();
		assert!(highlights.poll());
		assert!(highlights.cache.contains_key(&rust_key));
		assert_eq!(highlights.cache.len(), 1);
	}

	#[test]
	fn backpressure_retains_inputs_and_failed_work_settles() {
		let executor = Arc::new(Controlled::default());
		executor.full.store(true, Ordering::Relaxed);
		let mut highlights = Highlights::new(executor.clone(), Arc::new(|| {}));
		let doc = markview_commonmark::parse("```rust\nfn main() {}\n```\n");
		highlights.prepare(
			doc.document.content_key().get(),
			doc.blocks(),
			&LayoutOptions::default(),
		);
		assert_eq!(highlights.pending.len(), 1);
		assert!(highlights.inflight.is_empty());
		executor.full.store(false, Ordering::Relaxed);
		highlights.poll();
		let key = *highlights.current.iter().next().unwrap();
		highlights.tx.send((highlights.epoch, key, None)).unwrap();
		assert!(!highlights.poll());
		assert!(highlights.inflight.is_empty());
		highlights.prepare(
			doc.document.content_key().get(),
			doc.blocks(),
			&LayoutOptions::default(),
		);
		assert_eq!(executor.tasks.lock().unwrap().len(), 1);
		highlights.clear();
		assert!(highlights.pending.is_empty());
	}
}

#[cfg(test)]
mod key_tests {
	use super::*;
	use crate::document::{BlockKind, DocumentBuilder, DocumentRevision};
	#[test]
	fn highlight_identity_ignores_anchors_but_tracks_language_and_syntax_inputs()
	 {
		let mut builder = DocumentBuilder::new(DocumentRevision::new(1));
		let mut blocks = Vec::new();
		for (anchors, language, text) in [
			(vec![], "rust", "code"),
			(vec!["fragment".to_owned()], "rust", "code"),
			(vec![], "python", "code"),
			(vec![], "rust", "edit"),
		] {
			blocks.push(builder.block(
				anchors,
				BlockKind::Code {
					language: language.into(),
					text: text.into(),
				},
			));
		}
		let doc = builder.finish(blocks);
		let mut found = Vec::new();
		collect(doc.blocks(), None, 100, &mut found);
		let first = found[0].0;
		assert_eq!(first, found[1].0);
		assert_ne!(first, found[2].0);
		assert_ne!(first, found[3].0);
		assert_ne!(first, key(&doc.blocks()[0], Some("dark"), 100));
		assert_ne!(first, key(&doc.blocks()[0], None, 99));
	}
}
