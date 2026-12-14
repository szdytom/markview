//! Equation numbering follows semantic reading order, independent of measurement.
use crate::{limits::Limits, math};
use markview_document::{
	Block, BlockId, Document, FieldText, Inline, InlineKind, fingerprint,
	visit_blocks, visit_fields,
};
use ratex_lexer::Token;
use ratex_parser::{
	ParseNode,
	macro_expander::{MacroDefinition, MacroExpander},
};
use std::{
	collections::HashMap,
	ops::Range,
	sync::{Arc, LazyLock},
};

#[derive(Default)]
pub(super) struct Cache(HashMap<Arc<str>, Arc<Analysis>>);

#[derive(Default)]
struct Analysis {
	formula: u64,
	count: usize,
	labels: Vec<(String, Value)>,
	edits: Vec<(Range<usize>, Edit)>,
	definitions: Vec<String>,
}

struct Label {
	text: Arc<str>,
	formula: u64,
}

#[derive(Clone)]
enum Value {
	Number(usize),
	Tag(Arc<str>),
}

enum Edit {
	Label,
	Reference(String, bool),
}

#[derive(Default, Hash)]
pub(super) struct Resolution {
	pub start: usize,
	pub over_limit: bool,
	pub latex: Option<String>,
	pub anchors: Vec<String>,
	pub link: Option<Arc<str>>,
}

#[derive(Default)]
pub(super) struct Index {
	owners: HashMap<BlockId, Vec<Arc<Resolution>>>,
}

use markview_document::equations::anchor;

fn candidate(inline: &Inline) -> Option<&str> {
	let InlineKind::Math { latex, .. } = &inline.kind else {
		return None;
	};
	["\\begin", "\\label", "\\ref", "\\eqref"]
		.iter()
		.any(|s| latex.contains(s))
		.then_some(latex)
}

impl Cache {
	/// Keep only the current revision's formulas, including duplicates once.
	fn lookup(
		&mut self,
		previous: &mut Self,
		latex: &str,
	) -> (Arc<str>, Arc<Analysis>) {
		if let Some((source, analysis)) = self.0.get_key_value(latex) {
			return (source.clone(), analysis.clone());
		}
		let (source, analysis) = previous
			.0
			.remove_entry(latex)
			.unwrap_or_else(|| (Arc::from(latex), Arc::new(analyze(latex))));
		self.0.insert(source.clone(), analysis.clone());
		(source, analysis)
	}

	pub fn index(
		&mut self,
		document: &Document,
		limits: Limits,
		cancelled: &impl Fn() -> bool,
	) -> Index {
		let mut previous = std::mem::take(self);
		let mut pending = Vec::new();
		let mut labels = HashMap::new();
		let mut counter = 0;
		let mut budget = limits.math_bytes;
		for block in document.blocks() {
			if cancelled() {
				return Index::default();
			}
			visit_fields(
				block,
				&mut Vec::new(),
				cancelled,
				&mut |owner, _, field, _| {
					let FieldText::Rich(rich) = field else { return };
					for latex in rich.iter().filter_map(candidate) {
						if cancelled() {
							return;
						}
						if latex.len() > limits.math_formula_bytes
							|| latex.len() > budget
						{
							pending.push((owner, None));
							continue;
						}
						budget -= latex.len();
						let (source, analysis) =
							self.lookup(&mut previous, latex);
						for (name, value) in &analysis.labels {
							labels.entry(name.clone()).or_insert_with(|| {
								Label {
									formula: analysis.formula,
									text: match value {
										Value::Number(offset) => Arc::from(
											(counter + offset).to_string(),
										),
										Value::Tag(tag) => tag.clone(),
									},
								}
							});
						}
						let start =
							if analysis.count > 0 { counter } else { 0 };
						counter += analysis.count;
						pending.push((owner, Some((source, analysis, start))));
					}
				},
			);
		}
		let mut index = Index::default();
		// A short reference can repeat a long tag many times.
		let mut remaining = limits.math_bytes;
		for (owner, item) in pending {
			if cancelled() {
				return Index::default();
			}
			let resolution = item.map_or_else(
				|| Resolution {
					over_limit: true,
					..Default::default()
				},
				|(source, analysis, start)| {
					analysis.resolve(
						&source,
						start,
						&labels,
						&mut remaining,
						limits.math_formula_bytes,
					)
				},
			);
			index
				.owners
				.entry(owner)
				.or_default()
				.push(Arc::new(resolution));
		}
		index
	}
}

impl Index {
	pub fn key(&self, block: &Block) -> u64 {
		if self.owners.is_empty() {
			return 0;
		}
		let mut key = 0;
		visit_blocks(block, &mut |b| {
			if let Some(values) = self.owners.get(&b.id()) {
				key = fingerprint(&(key, values));
			}
		});
		key
	}
}
#[derive(Default)]
pub(super) struct Bindings {
	by_inline: HashMap<usize, Arc<Resolution>>,
	owners: HashMap<BlockId, (usize, u64)>,
}

impl Bindings {
	/// Addresses are local to this measurement. Neither the reusable analysis
	/// nor the pass index depends on a particular document allocation.
	pub fn bind(
		&mut self,
		index: &Index,
		owner: BlockId,
		field: FieldText<'_>,
	) {
		let (Some(values), FieldText::Rich(rich)) =
			(index.owners.get(&owner), field)
		else {
			return;
		};
		let (offset, _) = self
			.owners
			.entry(owner)
			.or_insert_with(|| (0, fingerprint(values)));
		for inline in rich.iter().filter(|i| candidate(i).is_some()) {
			self.by_inline.insert(
				std::ptr::from_ref(inline).addr(),
				values[*offset].clone(),
			);
			*offset += 1;
		}
	}

	pub fn get(&self, inline: &Inline) -> &Resolution {
		static EMPTY: LazyLock<Resolution> = LazyLock::new(Resolution::default);
		self.by_inline
			.get(&std::ptr::from_ref(inline).addr())
			.map_or(&EMPTY, AsRef::as_ref)
	}

	pub fn leaf_key(&self, id: BlockId) -> u64 {
		self.owners.get(&id).map_or(0, |&(_, key)| key)
	}
}

#[cfg(test)]
thread_local! {static TAG_TOKENS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };}

impl Analysis {
	fn resolve(
		&self,
		source: &str,
		start: usize,
		labels: &HashMap<String, Label>,
		remaining: &mut usize,
		max: usize,
	) -> Resolution {
		let latex = self.rewrite(source, labels, (*remaining).min(max), false);
		if let Some(s) = &latex {
			*remaining -= s.len();
		}
		let link = match self.edits.as_slice() {
			[(range, Edit::Reference(name, _))]
				if source.trim() == &source[range.clone()]
					&& let Some(label) = labels.get(name) =>
			{
				Some(Arc::from(format!("#{}", anchor(name, label.formula))))
			}
			_ => None,
		};
		let anchors = self
			.labels
			.iter()
			.map(|(name, _)| anchor(name, self.formula))
			.collect();
		Resolution {
			over_limit: !self.edits.is_empty() && latex.is_none(),
			start,
			latex,
			anchors,
			link,
		}
	}

	/// Save built-ins before a referring formula can shadow them. Restore
	/// them only inside the group emitted for a reference.
	fn reference_scope(
		&self,
		source: &str,
		labels: &HashMap<String, Label>,
	) -> (String, String) {
		use std::fmt::Write;
		let mut prefix = String::new();
		let mut restore = String::new();
		if self.definitions.is_empty() {
			return (prefix, restore);
		}
		let mut names = std::collections::BTreeSet::new();
		let mut seen = std::collections::HashSet::new();
		for (_, edit) in &self.edits {
			let Edit::Reference(key, _) = edit else {
				continue;
			};
			names.insert(r"\text");
			if seen.insert(key)
				&& let Some(label) = labels.get(key)
			{
				let mut lexer = ratex_lexer::Lexer::new(&label.text);
				loop {
					#[cfg(test)]
					TAG_TOKENS.set(TAG_TOKENS.get() + 1);
					let token = lexer.next_span();
					if token.is_eof {
						break;
					}
					if token.text.starts_with('\\') {
						names.insert(token.text);
					}
				}
			}
		}
		for name in names {
			if !self.definitions.iter().any(|d| d == name) {
				continue;
			}
			let Some(word) = name
				.strip_prefix('\\')
				.filter(|s| s.bytes().all(|b| b.is_ascii_alphabetic()))
			else {
				continue;
			};
			let mut alias = format!(r"\mvSaved{word}");
			while source.contains(&alias) {
				alias.push('X');
			}
			write!(prefix, r"\let{alias}={name} ").unwrap();
			write!(restore, r"\let{name}={alias} ").unwrap();
		}
		(prefix, restore)
	}

	fn rewrite(
		&self,
		source: &str,
		labels: &HashMap<String, Label>,
		limit: usize,
		keep_labels: bool,
	) -> Option<String> {
		if self.edits.is_empty() {
			return None;
		}
		// Bound expansion before lexing any tags for macro conflicts.
		if !self.definitions.is_empty() {
			self.edits.iter().try_fold(
				limit,
				|remaining, (_, edit)| match edit {
					Edit::Reference(key, _) => remaining.checked_sub(
						labels.get(key).map_or(2, |label| label.text.len()),
					),
					Edit::Label => Some(remaining),
				},
			)?;
		}
		let (prefix, restore) = self.reference_scope(source, labels);
		let mut result = prefix;
		let mut pos = 0;
		for (range, edit) in &self.edits {
			result.push_str(&source[pos..range.start]);
			pos = range.end;
			match edit {
				Edit::Label if keep_labels => {
					result.push_str(&source[range.clone()])
				}
				Edit::Label => {
					// Separate a control word from the next letter without adding text spaces.
					let prefix = source[..range.start]
						.trim_end_matches(|c: char| c.is_ascii_alphabetic());
					if prefix.ends_with('\\') && prefix.len() < range.start {
						result.push(' ');
					}
				}
				Edit::Reference(name, parentheses) => {
					let value = labels
						.get(name)
						.map_or("??", |label| label.text.as_ref());
					if result.len() + value.len() > limit {
						return None;
					}
					result.push('{');
					result.push_str(&restore);
					result.push_str(if *parentheses {
						r"\text{({"
					} else {
						r"\text{"
					});
					result.push_str(value);
					result.push_str(if *parentheses { "})}}" } else { "}}" });
				}
			}
		}
		result.push_str(&source[pos..]);
		(result.len() <= limit).then_some(result)
	}
}

/// Analysis-only markers stay in the cells where RaTeX expands the commands.
/// A real verbatim token always has a nonempty source range.
fn marker(kind: &str, body: &str) -> Vec<Token> {
	vec![Token::new(format!(r"\verb|{kind}{body}|"), 0, 0)]
}

fn capture_tag(
	gullet: &mut MacroExpander,
) -> ratex_parser::ParseResult<Vec<Token>> {
	gullet.consume_spaces();
	if gullet.future().text == "*" {
		gullet.pop_token();
	}
	let arg = gullet.consume_arg(None)?;
	let mode = gullet.mode;
	gullet.switch_mode(ratex_parser::Mode::Text);
	let expanded = gullet.expand_tokens(arg.tokens.into_iter().rev().collect());
	gullet.switch_mode(mode);
	let mut text = String::new();
	for token in expanded? {
		text.push_str(&token.text);
		if token.text.starts_with('\\')
			&& token
				.text
				.as_bytes()
				.last()
				.is_some_and(u8::is_ascii_alphabetic)
		{
			text.push(' ');
		}
	}
	Ok(marker("T", &text))
}

#[derive(Default)]
struct Row {
	names: Vec<String>,
	tag: Option<Arc<str>>,
	suppressed: bool,
}

impl Row {
	fn collect(&mut self, nodes: &mut [ParseNode]) {
		for node in nodes {
			match node {
				ParseNode::Verb {
					body,
					loc: Some(loc),
					..
				} if loc.start == loc.end => {
					if let Some(name) = body.strip_prefix('L') {
						self.names.push(name.to_owned());
					} else if let Some(tag) = body.strip_prefix('T') {
						self.tag = Some(Arc::from(tag));
					} else {
						self.suppressed = true;
					}
				}
				ParseNode::Array { body, .. } => {
					let mut nested = Row::default();
					for cells in body {
						nested.collect(cells);
					}
					self.names.extend(nested.names);
				}
				_ => {
					for body in math::groups(node) {
						self.collect(body);
					}
				}
			}
		}
	}

	fn bind(self, number: Option<usize>, labels: &mut Vec<(String, Value)>) {
		if let Some(value) = self
			.tag
			.map(Value::Tag)
			.or_else(|| number.map(Value::Number))
		{
			labels.extend(
				self.names.into_iter().map(|name| (name, value.clone())),
			);
		}
	}
}

fn bind_rows(
	nodes: &mut [ParseNode],
	counter: &mut usize,
	array_sizes: &mut impl Iterator<Item = usize>,
	outer: &mut Row,
	labels: &mut Vec<(String, Value)>,
) {
	for node in nodes {
		match node {
			ParseNode::Array { body, tags, .. } => {
				// A label marker can keep an otherwise empty trailing row alive.
				let displayed = array_sizes.next().unwrap_or_default();
				for cells in body.iter_mut().take(displayed) {
					let mut row = Row::default();
					row.collect(cells);
					if row.tag.is_some() {
						row.bind(None, labels);
					} else if tags.is_some() && !row.suppressed {
						*counter += 1;
						row.bind(Some(*counter), labels);
					} else if tags.is_none() {
						outer.names.extend(row.names);
					}
				}
			}
			ParseNode::Verb { .. } => outer.collect(std::slice::from_mut(node)),
			_ => {
				for body in math::groups(node) {
					bind_rows(body, counter, array_sizes, outer, labels)
				}
			}
		}
	}
}

fn bind_labels(
	source: &str,
	array_sizes: Vec<usize>,
) -> ratex_parser::ParseResult<Vec<(String, Value)>> {
	let mut parser = ratex_parser::Parser::new(source);
	let gullet = &mut parser.gullet;
	gullet.set_macro(r"\tag".into(), MacroDefinition::Function(capture_tag));
	for cmd in [r"\notag", r"\nonumber"] {
		gullet.set_macro(
			cmd.into(),
			MacroDefinition::Function(|_| Ok(marker("S", ""))),
		);
	}
	gullet.set_macro(
		r"\label".into(),
		MacroDefinition::Function(|g| {
			let arg = g.consume_arg(None)?;
			let name: String =
				arg.tokens.iter().rev().map(|t| t.text.as_str()).collect();
			Ok(marker("L", &name))
		}),
	);
	let mut nodes = parser.parse()?;
	let mut outer = Row::default();
	let mut labels = Vec::new();
	bind_rows(
		&mut nodes,
		&mut 0,
		&mut array_sizes.into_iter(),
		&mut outer,
		&mut labels,
	);
	outer.bind(None, &mut labels);
	Ok(labels)
}

fn analyze(source: &str) -> Analysis {
	let mut result = Analysis::default();
	let mut has_labels = false;
	if source.contains("\\label")
		|| source.contains("\\ref")
		|| source.contains("\\eqref")
	{
		result.definitions =
			markview_document::equations::visit(source, |cmd, value, range| {
				let edit = match cmd {
					r"\label" => {
						has_labels = true;
						Edit::Label
					}
					_ => Edit::Reference(value.to_owned(), cmd == r"\eqref"),
				};
				result.edits.push((range, edit));
			})
			.into_iter()
			.map(str::to_owned)
			.collect();
	}
	if !source.contains("\\begin") && !has_labels {
		return result;
	}
	let cleaned = result.rewrite(source, &HashMap::new(), usize::MAX, false);
	let Ok(Ok(mut ast)) = std::panic::catch_unwind(|| {
		math::parse(cleaned.as_deref().unwrap_or(source))
	}) else {
		return result;
	};
	let mut count = 0;
	let mut sizes = Vec::new();
	if math::equation_rows(
		&mut ast,
		&mut |n| {
			if has_labels {
				sizes.push(n)
			}
		},
		&mut |_| count += 1,
	)
	.is_err()
	{
		return result;
	}
	result.count = count;
	if has_labels
		&& let Some(labeled) =
			result.rewrite(source, &HashMap::new(), usize::MAX, true)
		&& let Ok(Ok(labels)) =
			std::panic::catch_unwind(|| bind_labels(&labeled, sizes))
	{
		result.formula = fingerprint(&source);
		result.labels = labels;
	}
	result
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn only_live_formulas_survive_a_full_reparse() {
		let mut cache = Cache::default();
		let x = r"\begin{equation}x\end{equation}";
		let y = r"\begin{equation}y\end{equation}";
		let before =
			markview_commonmark::parse(format!("$$\n{x}\n$$\n\n$$\n{y}\n$$"));
		cache.index(&before, Limits::default(), &|| false);
		assert_eq!(cache.0.len(), 2);
		let original = cache
			.0
			.iter()
			.find(|(s, _)| s.trim() == x)
			.unwrap()
			.1
			.clone();
		let after = markview_commonmark::parse(format!(
			"Start\n\n$$\n{x}\n$$\n\n$$\n{x}\n$$"
		));
		cache.index(&after, Limits::default(), &|| false);
		assert_eq!(cache.0.len(), 1);
		assert!(Arc::ptr_eq(&original, cache.0.values().next().unwrap()));
	}

	#[test]
	fn repeated_equation_references_bound_tag_scanning() {
		let scans = [2, 128, 256].map(|n| {
			let source = format!(
				"$$x\\tag{{{}}}\\label{{x}}$$\n\n$$\\def\\unused{{Z}}{}$$",
				"A".repeat(4096),
				r"\ref{x}".repeat(n)
			);
			let doc = markview_commonmark::parse(source);
			TAG_TOKENS.set(0);
			let mut cache = Cache::default();
			let index = cache.index(&doc, Limits::default(), &|| false);
			assert!(cache.0.values().any(|a| !a.labels.is_empty()));
			assert_eq!(
				index
					.owners
					.values()
					.flatten()
					.filter(|r| r.over_limit)
					.count(),
				usize::from(n >= 128)
			);
			TAG_TOKENS.get()
		});
		assert_eq!(scans, [4097, 0, 0]);
	}

	#[test]
	fn references_respect_tex_tokens() {
		let source = r"\verb|\ref{literal}| % \label{comment}
\eqref {式} + \ref{式}";
		let analysis = analyze(source);
		assert_eq!(analysis.edits.len(), 2);
		let labels = HashMap::from([(
			"式".into(),
			Label {
				text: Arc::from("12"),
				formula: 0,
			},
		)]);
		assert_eq!(
			analysis.rewrite(source, &labels, 100, false).unwrap(),
			r"\verb|\ref{literal}| % \label{comment}
{\text{({12})}} + {\text{12}}"
		);
		assert!(analysis.rewrite(source, &labels, 10, false).is_none());
	}
}
