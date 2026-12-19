//! HTML container-stack semantics.
//!
//! `html.rs` identifies Markdown container boundaries and emits
//! [`html::BlockEvent`]s. This module owns what those events mean: which
//! elements open a container, how an end tag pairs with the nearest open one,
//! which element contents are opaque, and how a closed frame becomes blocks.
//! `parse.rs` tracks source coordinates and the reader cursor. It maps an
//! event's range back to the original text and implements [`ContainerHost`]
//! for leaf rendering and summary text.

use std::ops::Range;

use crate::html;

use super::{Block, BlockKind};
use crate::{make::Made, rich::SpannedText};

/// Elements whose content is not markup for the reader: raw text, RCDATA,
/// foreign content, and `<pre>`, which preserves whitespace.
pub(crate) const OPAQUE_ELEMENTS: &[&str] =
	&["math", "pre", "script", "style", "svg", "textarea", "title"];

/// Opaque elements whose content ends at the first matching close tag.
pub(crate) const RAW_ELEMENTS: &[&str] =
	&["script", "style", "textarea", "title"];

/// The offset just past the opaque element `name` whose opening tag ends at
/// `start`, when `name` is opaque. An unclosed element is skipped to the end
/// of `source`.
pub(crate) fn opaque_end(
	source: &str,
	start: usize,
	name: &str,
) -> Option<usize> {
	if RAW_ELEMENTS.contains(&name) {
		return Some(raw_end(source, start, name));
	}
	if OPAQUE_ELEMENTS.contains(&name) {
		return Some(
			html::enclosed_end(source, start, name).unwrap_or(source.len()),
		);
	}
	None
}

/// The offset just past the first `</name>` at or after `start`, or the end
/// of `source` when the element never closes.
fn raw_end(source: &str, start: usize, name: &str) -> usize {
	if name == "script" {
		return html::script_element_end(source, start);
	}
	let mut at = start;
	while let Some(found) = source[at..].find("</") {
		let found = at + found;
		let rest = &source[found..];
		if let Some(len) = html::tag_len(rest)
			&& let Some((tag, _, closing)) = html::tag_parts(&rest[..len])
			&& closing
			&& tag == name
		{
			return found + len;
		}
		at = found + 2;
	}
	source.len()
}

/// The end of an opaque element starting at this opening tag.
pub(crate) fn opaque_len(source: &str) -> Option<usize> {
	let len = html::tag_len(source)?;
	let (name, attrs, closing) = html::tag_parts(&source[..len])?;
	if closing
		|| attrs.trim_end().ends_with('/')
			&& matches!(name.as_str(), "svg" | "math")
	{
		return None;
	}
	opaque_end(source, len, &name)
}

/// One open raw-HTML container while a sibling list is walked.
struct Frame {
	anchors: Vec<String>,
	kind: FrameKind,
	blocks: Vec<Block>,
	/// The opener's HTML literal, used when the element never closes.
	raw: String,
	/// Source offset where the opener begins.
	start: usize,
	hidden: bool,
}

impl Frame {
	/// Whether a closing tag `name` closes this frame.
	fn matches(&self, name: &str) -> bool {
		match &self.kind {
			FrameKind::Transparent { name: open } => name == open,
			FrameKind::Details { .. } => name == "details",
		}
	}
}

enum FrameKind {
	Transparent {
		name: String,
	},
	Details {
		open: bool,
		summary: Option<(String, Range<usize>)>,
	},
}

/// The parser operations the stack calls back into.
pub(crate) trait ContainerHost {
	/// Render one raw-HTML leaf at its original `range`.
	fn leaf(
		&mut self,
		text: &str,
		range: Range<usize>,
		depth: usize,
	) -> Vec<Block>;
	fn literal(&mut self, text: &str, range: Range<usize>) -> Block;
	/// Build one block from semantic input.
	fn make(&mut self, made: Made) -> Block;
	/// Render one `<summary>` body.
	fn summary(&mut self, text: &str, source: &Range<usize>) -> SpannedText;
	/// The end of the opaque interval containing `at`, or `0`.
	fn opaque_until(&self, at: usize) -> usize;
}

/// The open raw-HTML containers of one sibling list.
#[derive(Default)]
pub(crate) struct ContainerStack {
	frames: Vec<Frame>,
}

impl ContainerStack {
	pub(crate) fn in_paragraph(&self) -> bool {
		self.frames.last().is_some_and(|frame| frame.matches("p"))
	}

	pub(crate) fn len(&self) -> usize {
		self.frames.len()
	}
	/// The block list the next block belongs to: the innermost frame, or the
	/// sibling list when no container is open.
	pub(crate) fn target<'a>(
		&'a mut self,
		out: &'a mut Vec<Block>,
	) -> &'a mut Vec<Block> {
		self.frames
			.last_mut()
			.map_or(out, |frame| &mut frame.blocks)
	}

	pub(crate) fn push_block(&mut self, out: &mut Vec<Block>, block: Block) {
		self.target(out).push(block);
	}

	pub(crate) fn extend_blocks(
		&mut self,
		out: &mut Vec<Block>,
		blocks: Vec<Block>,
	) {
		self.target(out).extend(blocks);
	}
	fn open(
		&mut self,
		name: &str,
		open: bool,
		anchors: Vec<String>,
		raw: String,
		start: usize,
	) {
		let kind = if name == "details" {
			FrameKind::Details {
				open,
				summary: None,
			}
		} else {
			FrameKind::Transparent {
				name: name.to_owned(),
			}
		};
		let hidden = markview_html::tokenize_tag(&raw)
			.is_some_and(|tag| tag.aria_hidden());
		self.frames.push(Frame {
			anchors,
			kind,
			blocks: Vec::new(),
			raw,
			start,
			hidden,
		});
	}

	/// Pop the frame a closing tag names, or report that none matches so the
	/// caller can keep the literal fallback.
	fn close<H: ContainerHost>(
		&mut self,
		name: &str,
		end: usize,
		source: &str,
		out: &mut Vec<Block>,
		host: &mut H,
	) -> bool {
		// An end tag closes the nearest matching frame and implicitly closes
		// anything still open inside it.
		let Some(index) =
			self.frames.iter().rposition(|frame| frame.matches(name))
		else {
			return false;
		};
		while self.frames.len() > index {
			let frame = self.frames.pop().expect("index is in range");
			self.finish(frame, end, source, out, host);
		}
		true
	}

	/// Close one frame into its parent: a transparent frame flattens and a
	/// details frame becomes one block.
	fn finish<H: ContainerHost>(
		&mut self,
		mut frame: Frame,
		end: usize,
		source: &str,
		out: &mut Vec<Block>,
		host: &mut H,
	) {
		if frame.hidden {
			return;
		}
		match frame.kind {
			FrameKind::Transparent { .. } => {
				let anchors = frame.anchors;
				if !anchors.is_empty() {
					let block = host.make(Made {
						kind: BlockKind::Paragraph(Vec::new()),
						anchors: anchors.clone(),
						source: frame.start..frame.start + frame.raw.len(),
						fields: vec![Vec::new()],
						covers: vec![Vec::new()],
					});
					if let Some(first) = frame.blocks.first_mut() {
						let mut merged = anchors;
						merged.extend(first.anchors().iter().cloned());
						first.relabel(merged);
					} else {
						frame.blocks.push(block);
					}
				}
				self.extend_blocks(out, frame.blocks);
			}
			FrameKind::Details { open, summary } => {
				let span = frame.start..end.max(frame.start);
				let summary = summary
					.as_ref()
					.map_or_else(SpannedText::new, |(text, source)| {
						host.summary(text, source)
					});
				let (summary, fields, covers) = summary.into_parts(source);
				let block = host.make(Made {
					kind: BlockKind::Details {
						default_open: open,
						summary,
						blocks: frame.blocks,
					},
					anchors: frame.anchors,
					source: span,
					fields: vec![fields],
					covers: vec![covers],
				});
				self.push_block(out, block);
			}
		}
	}

	/// Limit each new subtree independently. A previous block's frames
	/// still own their closing tags on either side of a literal fallback.
	pub(crate) fn limit_depth(
		&self,
		events: Vec<html::BlockEvent>,
		end: usize,
		limit: usize,
	) -> Vec<html::BlockEvent> {
		if self.len() + events.len() <= limit {
			return events;
		}
		let mut retained = self.len();
		let mut open = Vec::new();
		let mut counts = std::collections::HashMap::new();
		let mut start = 0;
		let mut checkpoint = 0;
		let mut overflow = false;
		let mut out = Vec::new();
		for event in events {
			match &event {
				html::BlockEvent::Open { name, range, .. } => {
					if open.is_empty() {
						start = range.start;
						checkpoint = out.len();
					}
					*counts.entry(name.clone()).or_insert(0usize) += 1;
					open.push(name.clone());
					overflow |= retained + open.len() > limit;
				}
				html::BlockEvent::Close { name, range } => {
					// Never scan the overflow stack for an unmatched close.
					if counts.get(name).copied().unwrap_or_default() > 0 {
						while let Some(tag) = open.pop() {
							*counts.get_mut(&tag).unwrap() -= 1;
							#[cfg(test)]
							tests::PROBES.set(tests::PROBES.get() + 1);
							if tag == *name {
								break;
							}
						}
						if overflow && open.is_empty() {
							out.push(html::BlockEvent::Literal {
								range: start..range.end,
							});
							overflow = false;
							continue;
						}
					} else if let Some(index) = self.frames[..retained]
						.iter()
						.rposition(|frame| frame.matches(name))
					{
						if overflow {
							out.push(html::BlockEvent::Literal {
								range: start..range.start,
							});
							overflow = false;
						}
						retained = index;
						counts.clear();
						open.clear();
					}
				}
				_ => {}
			}
			if overflow {
				out.truncate(checkpoint);
			} else {
				out.push(event);
			}
		}
		if overflow {
			out.push(html::BlockEvent::Literal { range: start..end });
		}
		out
	}

	/// Feed one raw HTML block's container events into the open frames.
	#[expect(clippy::too_many_arguments, reason = "one HTML block's inputs")]
	pub(crate) fn consume<H: ContainerHost>(
		&mut self,
		events: &[html::BlockEvent],
		text: &str,
		map: impl Fn(Range<usize>) -> Range<usize>,
		depth: usize,
		block_depth: usize,
		source: &str,
		host: &mut H,
		out: &mut Vec<Block>,
	) {
		for event in events {
			match event {
				html::BlockEvent::Literal { range } => {
					self.push_block(
						out,
						host.literal(&text[range.clone()], map(range.clone())),
					);
				}
				html::BlockEvent::Text { range } => {
					let leaf = &text[range.clone()];
					let at = map(range.clone());
					self.extend_blocks(
						out,
						host.leaf(leaf, at, depth + self.len()),
					);
				}
				html::BlockEvent::Summary { text: body, range } => {
					if !self.attach_summary(text, &map, body, range, host) {
						let html = &text[range.clone()];
						let at = map(range.clone());
						self.extend_blocks(
							out,
							host.leaf(html, at, depth + self.len()),
						);
					}
				}
				html::BlockEvent::Open { name, open, range } => {
					let at = map(range.clone());
					if depth + self.len() >= block_depth {
						// Too deep: keep the tag as source instead of nesting.
						self.push_block(
							out,
							host.literal(&text[range.clone()], at),
						);
						continue;
					}
					let anchors = if host.opaque_until(at.start) == 0 {
						html::anchors(&text[range.clone()])
					} else {
						Vec::new()
					};
					self.open(
						name,
						*open,
						anchors,
						text[range.clone()].to_owned(),
						at.start,
					);
				}
				html::BlockEvent::Close { name, range } => {
					let at = map(range.clone());
					if !self.close(name, at.end, source, out, host)
						&& name != "p"
						&& !text[range.clone()].is_empty()
					{
						// A stray close keeps only its own fragment as source.
						self.push_block(
							out,
							host.literal(&text[range.clone()], at),
						);
					}
				}
			}
		}
	}

	/// Attach a `<summary>` to the innermost open disclosure.
	fn attach_summary<H: ContainerHost>(
		&mut self,
		source_text: &str,
		map: &impl Fn(Range<usize>) -> Range<usize>,
		body: &str,
		range: &Range<usize>,
		host: &mut H,
	) -> bool {
		let Some(frame) = self.frames.last_mut() else {
			return false;
		};
		let FrameKind::Details { summary, .. } = &mut frame.kind else {
			return false;
		};
		if summary.is_some() {
			return false;
		}
		let fragment = &source_text[range.clone()];
		let opener_len =
			html::tag_len(fragment).expect("summary event holds a tag");
		let body_start = range.start + opener_len;
		let body_source = map(body_start..body_start + body.len());
		*summary = Some((body.to_owned(), body_source));
		let at = map(range.clone()).start;
		if host.opaque_until(at) == 0 {
			frame.anchors.extend(html::anchors(&fragment[..opener_len]));
		}
		frame.raw.push_str(fragment);
		true
	}

	/// Unclosed containers keep the literal fallback: the opener is shown as
	/// HTML source and its collected content follows it.
	pub(crate) fn pop_unclosed<H: ContainerHost>(
		&mut self,
		out: &mut Vec<Block>,
		host: &mut H,
	) {
		let hidden_from = self.frames.iter().position(|frame| frame.hidden);
		while let Some(frame) = self.frames.pop() {
			let index = self.frames.len();
			if hidden_from.is_some_and(|start| index >= start) {
				continue;
			}
			// Paragraph end tags are optional in HTML.
			if frame.matches("p") {
				self.finish(frame, 0, "", out, host);
				continue;
			}
			let mut blocks = vec![host.literal(
				&frame.raw,
				frame.start..frame.start.saturating_add(frame.raw.len()),
			)];
			blocks.extend(frame.blocks);
			self.extend_blocks(out, blocks);
		}
	}
}

pub(crate) fn clamp_range(source: &str, range: Range<usize>) -> Range<usize> {
	let mut start = range.start.min(source.len());
	let mut end = range.end.min(source.len());
	while !source.is_char_boundary(start) {
		start -= 1;
	}
	while !source.is_char_boundary(end) {
		end -= 1;
	}
	start..end.max(start)
}

#[cfg(test)]
mod tests;
