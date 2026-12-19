//! Semantic Markdown with embedded HTML5 fragments.
use crate::{
	container::{ContainerHost, ContainerStack, clamp_range, opaque_len},
	html,
	make::{Made, Producer},
	rich::{
		RunStyle as TextStyle, SpannedText, source_link, source_occurrence,
	},
};
use comrak::{
	Arena, Options,
	nodes::{
		AstNode, CalloutFold, GridTableSection, ListType, NodeCallout,
		NodeGridTable, NodeValue, NodeWikiLink, Sourcepos, TableAlignment,
	},
	parse_document,
};
use std::{
	borrow::Cow,
	cell::{Cell, RefCell},
	collections::{BTreeMap, HashMap, HashSet},
	ops::Range,
	rc::Rc,
	sync::Arc,
};

use super::{
	Block, BlockKind, Callout, CalloutKind, CellAlign, CellKind, FootnoteId,
	FootnoteReference, Inline, InlineKind, ListItem, MarkdownParse, RichText,
	Table, TableCell, TableColumn, TableGroup, TableGroupKind, TableRow,
	block_ids, front_matter, incremental, plain_text,
};
use markview_document::{DocumentRevision, SourceSpan};

/// The reading dialect a parse uses: which Markdown extensions are on and
/// how ambiguous source reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dialect {
	/// Single newlines inside a paragraph end their line as a hard break
	/// rather than a space.
	pub hard_breaks: bool,
	/// `==text==` parses as a highlight mark rather than literal text.
	pub highlight_marks: bool,
	/// Grid tables with block content and spanning cells.
	pub grid_tables: bool,
	/// Parse standalone `$$` fences as literal display math blocks.
	pub math_dollars_block: bool,
	/// Obsidian callouts, hidden comments, block IDs and embeds.
	pub ofm: bool,
}

impl Default for Dialect {
	fn default() -> Self {
		Self {
			hard_breaks: false,
			highlight_marks: false,
			grid_tables: true,
			math_dollars_block: true,
			ofm: false,
		}
	}
}

enum InlineStep {
	Emit(InlineKind, TextStyle),
	Descend(TextStyle),
	Skip,
}

/// Opaque content and inline visibility scopes can cross Markdown inline
/// boundaries.
#[derive(Default)]
struct InlineHtml {
	opaque_until: usize,
	hidden_until: usize,
	hidden_tags: Vec<String>,
}

impl InlineHtml {
	fn hidden(&self) -> bool {
		!self.hidden_tags.is_empty()
	}

	/// Whether an opening tag needs a matching end tag to leave hidden state.
	fn opens_hidden_scope(tag: &markview_html::HtmlTag) -> bool {
		!tag.is_void()
			&& !(tag.self_closing() && matches!(tag.name(), "svg" | "math"))
	}

	/// Track nested tags inside a hidden inline element so its matching close
	/// restores visibility.
	fn track_hidden(&mut self, tag: &markview_html::HtmlTag) {
		if let Some(raw) = self.hidden_tags.last().filter(|name| {
			matches!(
				name.as_str(),
				"script"
					| "style"
					| "textarea"
					| "title"
					| "xmp"
					| "iframe"
					| "noembed"
					| "noframes"
			)
		}) {
			if tag.closing() && tag.name().eq_ignore_ascii_case(raw) {
				self.hidden_tags.pop();
			}
			return;
		}
		if tag.closing() {
			if let Some(index) =
				self.hidden_tags.iter().rposition(|name| name == tag.name())
			{
				self.hidden_tags.truncate(index);
			}
		} else if Self::opens_hidden_scope(tag) {
			self.hidden_tags.push(tag.name().to_owned());
		}
	}
}

/// Style scopes and comment spacing belong to one sibling sequence.
struct InlineFrame {
	style: TextStyle,
	scopes: Vec<(String, TextStyle)>,
	after_comment: bool,
}

impl InlineFrame {
	fn new(style: &TextStyle) -> Self {
		Self {
			style: style.clone(),
			scopes: Vec::new(),
			after_comment: false,
		}
	}

	fn html(
		&mut self,
		tag: &markview_html::HtmlTag,
		text: &str,
		at: usize,
		limit: usize,
	) -> InlineStep {
		let name = tag.name();
		if tag.closing() {
			if let Some(i) =
				self.scopes.iter().rposition(|(open, _)| open == name)
			{
				self.style = self.scopes[i].1.clone();
				self.scopes.truncate(i);
			}
			return InlineStep::Skip;
		}
		let mut style = self.style.clone();
		let kind = match name {
			"br" => InlineKind::LineBreak(super::LineBreak::Forced),
			"img" => {
				let dimension = |attr| {
					tag.attr(attr)
						.and_then(|v| v.parse::<u32>().ok())
						.filter(|n| *n > 0)
				};
				InlineKind::Image(Box::new(crate::image::ImageSpec {
					source: crate::image::ImageSource::Resource(
						crate::image::ResourceRef::document(
							tag.attr("src")
								.or_else(|| tag.attr("data-src"))
								.unwrap_or_default()
								.to_owned(),
						),
					),
					alt: tag.attr("alt").unwrap_or_default().into(),
					title: tag.attr("title").unwrap_or_default().into(),
					width: dimension("width"),
					height: dimension("height"),
				}))
			}
			_ => {
				if name != "a"
					&& !markview_html::apply_style(name, &mut style.visual)
				{
					return InlineStep::Skip;
				}
				if self.scopes.len() < limit {
					if name == "a"
						&& let Some(url) = tag
							.attr("href")
							.map(str::trim)
							.filter(|url| !url.is_empty())
					{
						style.link = Some(source_link(url, at));
					}
					self.scopes.push((
						name.to_owned(),
						std::mem::replace(&mut self.style, style),
					));
					return InlineStep::Skip;
				}
				style = self.style.clone();
				style.code = true;
				InlineKind::Text(text.to_owned())
			}
		};
		InlineStep::Emit(kind, style)
	}

	fn emit(
		&mut self,
		mut kind: InlineKind,
		style: TextStyle,
		source: Range<usize>,
		out: &mut SpannedText,
	) {
		// A hidden comment consumes one space from a doubled gap.
		if self.after_comment
			&& let InlineKind::Text(text) = &mut kind
			&& matches!(text.as_bytes().first(), Some(b' ' | b'\t'))
			&& Self::comment_gap_collapses(out)
		{
			text.remove(0);
		}
		self.after_comment = false;
		out.push(kind, style, source);
	}

	fn finish(&self, depth: usize, out: &mut SpannedText) {
		if self.after_comment
			&& depth == 0
			&& let Some((
				Inline {
					kind: InlineKind::Text(text),
					..
				},
				_,
			)) = out.last_mut()
			&& matches!(text.as_bytes().last(), Some(b' ' | b'\t'))
		{
			text.pop();
		}
	}

	/// Whether a leading space after a hidden comment collapses: the run
	/// stands at the paragraph's start or follows another space.
	fn comment_gap_collapses(out: &SpannedText) -> bool {
		out.inlines.last().is_none_or(|inline| {
			matches!(&inline.kind, InlineKind::Text(text)
				if matches!(text.as_bytes().last(), Some(b' ' | b'\t')))
		})
	}
}

struct Reader<'s> {
	/// Opaque HTML content intervals in this source, shared across blocks.
	opaque: RefCell<BTreeMap<usize, usize>>,
	source: &'s str,
	/// The dialect this parse reads: how a soft break reads, and whether
	/// `==` marks a highlight.
	dialect: Dialect,
	lines: Vec<usize>,
	footnotes: HashMap<String, u32>,
	/// Definitions the full parse already owns; snippets only reference them.
	document_footnotes: &'s HashSet<String>,
	/// Definitions kept until every disclosure's references are known.
	footnote_blocks: HashMap<String, Block>,
	/// Appended definitions resolve references but never emit note bodies.
	snippet_end: Option<usize>,
	/// Allocates identities and records source spans for this parse.
	producer: Rc<RefCell<Producer>>,
	/// The document's reference and footnote definitions, which resolve inside
	/// a snippet the same way they do in a full parse.
	definitions: &'s str,
	limits: crate::limits::Limits,
	/// Cumulative snippet bytes whose global definitions were injected. A
	/// document-wide ceiling keeps repeated snippet parses from multiplying
	/// the definitions.
	reparse_used: Rc<Cell<usize>>,
	reparse_limit: usize,
}

impl Reader<'_> {
	fn opaque_until(&self, at: usize) -> usize {
		self.opaque
			.borrow()
			.range(..=at)
			.next_back()
			.map_or(0, |(_, &end)| if at < end { end } else { 0 })
	}

	fn open_opaque(&self, start: usize, tag_len: usize) -> Option<usize> {
		let end = start + opaque_len(&self.source[start..])?;
		self.opaque.borrow_mut().insert(start + tag_len, end);
		Some(end)
	}

	/// Block HTML can open an opaque scope that outlives its Comrak node.
	fn block_opaque(&self, range: Range<usize>) {
		let mut at = range.start;
		while at < range.end {
			at = at.max(self.opaque_until(at));
			if at >= range.end {
				break;
			}
			let Some(open) = self.source[at..range.end].find('<') else {
				break;
			};
			let open = at + open;
			let rest = &self.source[open..];
			if let Some(len) = html::body_non_element_len(rest) {
				at = open + len;
				continue;
			}
			let Some(len) = html::tag_len(rest) else {
				at = open + 1;
				continue;
			};
			at = self.open_opaque(open, len).unwrap_or(open + len);
		}
	}

	/// Discover snippet scopes in original source coordinates.
	fn snippet_opaque<'a>(&self, node: &'a AstNode<'a>, range: Range<usize>) {
		if matches!(node.data.borrow().value, NodeValue::HtmlBlock(_)) {
			self.block_opaque(range);
			return;
		}
		for child in node.descendants() {
			let at = self.range(child).start;
			if range.contains(&at)
				&& self.opaque_until(at) == 0
				&& let NodeValue::HtmlInline(t) = &child.data.borrow().value
				&& let Some(len) = html::tag_len(t)
				&& !child.ancestors().any(|parent| {
					matches!(parent.data.borrow().value, NodeValue::Image(_))
				}) {
				self.open_opaque(at, len);
			}
		}
	}

	fn range(&self, node: &AstNode<'_>) -> Range<usize> {
		node_range(self.source, &self.lines, node.data.borrow().sourcepos)
	}

	fn inlines<'a>(
		&self,
		node: &'a AstNode<'a>,
		style: &TextStyle,
		out: &mut SpannedText,
		depth: usize,
		mut from: usize,
		html_state: &mut InlineHtml,
	) {
		// Comrak builds the AST iteratively but produces recursion as deep as
		// the input demands; past the budget the remaining text is kept flat
		// instead of descending.
		if depth >= self.limits.inline_depth {
			let text = self.flattened_from(node, from, html_state);
			if !text.is_empty() {
				out.push(
					InlineKind::Text(text),
					style.clone(),
					self.range(node).start.max(from)..self.range(node).end,
				);
			}
			return;
		}
		let mut frame = InlineFrame::new(style);
		let end = self.range(node).end;
		for child in node.children() {
			let source = self.range(child);
			// A Markdown wrapper can straddle the end of hidden raw text.
			from = from.max(html_state.hidden_until);
			if from > 0 && source.end <= from {
				continue;
			}
			if !html_state.hidden()
				&& let Some(end) = self.inline_svg(
					child,
					&source,
					end,
					&frame.style,
					out,
					html_state.opaque_until,
				) {
				from = end;
				continue;
			}
			if let NodeValue::HtmlInline(t) = &child.data.borrow().value {
				self.inline_html(t, source, &mut frame, html_state, out);
				continue;
			}
			match self.inline_step(
				child,
				source.clone(),
				&mut frame,
				depth,
				from,
			) {
				InlineStep::Emit(kind, style) => {
					if !html_state.hidden() {
						frame.emit(
							kind,
							style,
							source.start.max(from)..source.end,
							out,
						);
					}
				}
				InlineStep::Descend(style) => self.inlines(
					child,
					&style,
					out,
					depth + 1,
					from,
					html_state,
				),
				InlineStep::Skip => {}
			}
		}
		frame.finish(depth, out);
	}

	#[cfg_attr(
		any(),
		markview::allow_complexity(
			reason = "Keep inline HTML tag handling and hidden/opaque state transitions in one dispatch."
		)
	)]
	fn inline_html(
		&self,
		t: &str,
		source: Range<usize>,
		frame: &mut InlineFrame,
		html_state: &mut InlineHtml,
		out: &mut SpannedText,
	) {
		if let Some(tag) = markview_html::tokenize_tag(t) {
			if html_state.hidden() {
				html_state.track_hidden(&tag);
				return;
			}
			if !tag.closing() && tag.aria_hidden() {
				if InlineHtml::opens_hidden_scope(&tag) {
					html_state.hidden_tags.push(tag.name().to_owned());
				}
				return;
			}
			if !tag.closing()
				&& markview_html::is_skipped_inline(tag.name())
				&& !crate::container::OPAQUE_ELEMENTS.contains(&tag.name())
			{
				if InlineHtml::opens_hidden_scope(&tag) {
					html_state.hidden_tags.push(tag.name().to_owned());
				}
				return;
			}
			if html_state.opaque_until == usize::MAX
				&& crate::container::OPAQUE_ELEMENTS.contains(&tag.name())
			{
				frame.emit(
					InlineKind::Text(t.to_owned()),
					frame.style.clone(),
					source,
					out,
				);
				return;
			}
			if source.start >= html_state.opaque_until {
				for anchor in html::tag_anchors(&tag) {
					out.push(
						InlineKind::Anchor(anchor),
						frame.style.clone(),
						source.clone(),
					);
				}
				if let Some(end) = self.open_opaque(source.start, t.len()) {
					html_state.opaque_until = end;
					if crate::container::RAW_ELEMENTS.contains(&tag.name()) {
						html_state.hidden_until = end;
					}
				}
			}
			if let InlineStep::Emit(kind, style) =
				frame.html(&tag, t, source.start, self.limits.html_scopes)
			{
				frame.emit(kind, style, source, out);
			}
		}
	}

	/// An inline SVG consumes source that can overlap several AST siblings.
	fn inline_svg<'a>(
		&self,
		child: &'a AstNode<'a>,
		source: &Range<usize>,
		parent_end: usize,
		style: &TextStyle,
		out: &mut SpannedText,
		opaque_until: usize,
	) -> Option<usize> {
		if !matches!(child.data.borrow().value, NodeValue::HtmlInline(_)) {
			return None;
		}
		let len = html::svg_len(&self.source[source.start..])?;
		let end = source.start + len;
		if end > parent_end {
			return None;
		}
		let first = html::tag_len(&self.source[source.start..])?;
		if markview_html::tokenize_tag(
			&self.source[source.start..source.start + first],
		)
		.is_some_and(|tag| tag.aria_hidden())
		{
			return Some(end);
		}
		let markers = container_markers(child);
		let raw = HtmlSource::new(&self.source[source.start..end], &markers);
		let (_, image) = html::svg(&raw.text).unwrap();
		for anchor in html::block_anchors(&raw.text)
			.into_iter()
			.filter(|_| source.start >= opaque_until)
		{
			out.push(InlineKind::Anchor(anchor), style.clone(), source.clone());
		}
		out.push(
			InlineKind::Image(Box::new(image)),
			style.clone(),
			source.start..end,
		);
		Some(end)
	}

	#[cfg_attr(
		any(),
		markview::allow_complexity(
			reason = "Keep the Comrak node-to-inline mapping in one dispatch table; source consumption and HTML scopes are handled separately."
		)
	)]
	fn inline_step<'a>(
		&self,
		child: &'a AstNode<'a>,
		source: Range<usize>,
		frame: &mut InlineFrame,
		depth: usize,
		from: usize,
	) -> InlineStep {
		let mut child_style = frame.style.clone();
		let value = child.data.borrow();
		let kind = match &value.value {
			NodeValue::BlockId(_) => return InlineStep::Skip,
			NodeValue::Text(t) => {
				Some(InlineKind::Text(self.text_after(t, source.clone(), from)))
			}
			NodeValue::SoftBreak => Some(if self.dialect.hard_breaks {
				InlineKind::LineBreak(super::LineBreak::Hard)
			} else {
				InlineKind::Text(" ".into())
			}),
			NodeValue::LineBreak => {
				Some(InlineKind::LineBreak(super::LineBreak::Hard))
			}
			NodeValue::Code(c) => {
				child_style.code = true;
				Some(InlineKind::Text(self.text_after(
					&c.literal,
					source.clone(),
					from,
				)))
			}
			NodeValue::Raw(t) => {
				child_style.code = true;
				Some(InlineKind::Text(self.text_after(t, source.clone(), from)))
			}
			// Comrak reads an indented callout title as a code block.
			NodeValue::CodeBlock(c) => Some(InlineKind::Text(self.text_after(
				&c.literal,
				source.clone(),
				from,
			))),
			NodeValue::HtmlInline(_) => unreachable!(),
			NodeValue::Math(m) => Some(InlineKind::Math {
				latex: self.text_after(&m.literal, source.clone(), from),
				display: m.display_math,
			}),
			NodeValue::FootnoteReference(f) => {
				child_style.superscript = true;
				Some(InlineKind::FootnoteRef(FootnoteReference {
					definition: FootnoteId::new(note_key(&f.name)),
					number: f.ix,
					occurrence: source_occurrence(source.start),
				}))
			}
			NodeValue::Strong(_) => {
				child_style.bold = true;
				None
			}
			NodeValue::Emph(_) => {
				child_style.italic = true;
				None
			}
			NodeValue::Strikethrough(_) => {
				child_style.strike = true;
				None
			}
			NodeValue::WikiLink(l) => {
				if self.dialect.ofm && l.embed && wikilink_image(l) {
					let in_table = child.ancestors().any(|parent| {
						matches!(
							parent.data.borrow().value,
							NodeValue::TableCell
						)
					});
					let alt = if wikilink_has_label(
						&self.source[source.clone()],
						in_table,
					) {
						self.alt_text(child, depth + 1, from)
					} else {
						String::new()
					};
					Some(InlineKind::Image(Box::new(crate::image::ImageSpec {
						source: crate::image::ImageSource::Resource(
							crate::image::ResourceRef::vault(
								wikilink_asset_url(l),
							),
						),
						alt,
						title: String::new(),
						width: None,
						height: None,
					})))
				} else {
					let url = wikilink_url(l);
					child_style.link = Some(source_link(url, source.start));
					None
				}
			}
			NodeValue::Highlight => {
				child_style.mark = true;
				None
			}
			// A hidden `%%inline%%` comment contributes no run; inside a
			// code scope it stays visible source instead.
			NodeValue::CommentInline(comment) => {
				if !frame.style.code {
					frame.after_comment = true;
					return InlineStep::Skip;
				}
				Some(InlineKind::Text(format!("%%{}%%", comment.literal)))
			}
			NodeValue::Link(l) => {
				child_style.link =
					Some(source_link(l.url.clone(), source.start));
				None
			}
			NodeValue::Image(link) => {
				Some(InlineKind::Image(Box::new(crate::image::ImageSpec {
					source: crate::image::ImageSource::Resource(
						crate::image::ResourceRef::document(link.url.clone()),
					),
					alt: self.alt_text(child, depth + 1, from),
					title: link.title.clone(),
					width: None,
					height: None,
				})))
			}
			_ => None,
		};
		match kind {
			Some(kind) => InlineStep::Emit(kind, child_style),
			None => InlineStep::Descend(child_style),
		}
	}

	/// Alt text contains no document elements or opaque scopes.
	fn alt_text<'a>(
		&self,
		node: &'a AstNode<'a>,
		depth: usize,
		from: usize,
	) -> String {
		let mut alt = SpannedText::new();
		let mut html_state = InlineHtml {
			opaque_until: usize::MAX,
			..Default::default()
		};
		self.inlines(
			node,
			&TextStyle::default(),
			&mut alt,
			depth,
			from,
			&mut html_state,
		);
		plain_text(&alt.inlines)
	}

	/// The node's source with hidden comments and block IDs cut out, for the
	/// depth-limit fallback that embeds raw Markdown.
	fn visible_source<'a>(&self, node: &'a AstNode<'a>) -> String {
		let whole = self.range(node);
		let mut hidden: Vec<Range<usize>> = node
			.descendants()
			.filter(|descendant| {
				matches!(
					descendant.data.borrow().value,
					NodeValue::CommentInline(_)
						| NodeValue::MultilineComment(_)
						| NodeValue::BlockId(_)
				)
			})
			.filter_map(|descendant| {
				let range = self.range(descendant);
				let covered =
					range.start.max(whole.start)..range.end.min(whole.end);
				(!covered.is_empty()).then_some(covered)
			})
			.collect();
		if hidden.is_empty() {
			return self.source[whole.clone()].to_string();
		}
		hidden.sort_by_key(|range| range.start);
		let mut text = String::new();
		let mut cursor = whole.start;
		for range in hidden {
			if cursor < range.start {
				text.push_str(&self.source[cursor..range.start]);
			}
			cursor = cursor.max(range.end);
		}
		text.push_str(&self.source[cursor..whole.end]);
		text
	}

	fn text_after(
		&self,
		text: &str,
		source: Range<usize>,
		from: usize,
	) -> String {
		if source.start >= from {
			return text.to_string();
		}
		let mut cursor = source.start;
		for (i, ch) in text.char_indices() {
			// Code spans normalize line endings to spaces.
			if let Some(at) = self.source[cursor..source.end].find(|raw| {
				raw == ch || ch == ' ' && matches!(raw, '\r' | '\n')
			}) {
				let at = cursor + at;
				if at >= from {
					return text[i..].to_string();
				}
				cursor =
					at + self.source[at..].chars().next().unwrap().len_utf8();
				if ch == ' ' && self.source[at..].starts_with("\r\n") {
					cursor += 1;
				}
			}
		}
		String::new()
	}

	/// The readable text after `from`, collected without recursion.
	#[cfg_attr(
		any(),
		markview::allow_complexity(
			reason = "Keep depth-fallback text collection and hidden/raw state tracking in one linear walk."
		)
	)]
	fn flattened_from<'a>(
		&self,
		node: &'a AstNode<'a>,
		from: usize,
		html_state: &mut InlineHtml,
	) -> String {
		let mut text = String::new();
		for descendant in node.descendants() {
			let source = self.range(descendant);
			if from > 0 && source.end <= from {
				continue;
			}
			let value = descendant.data.borrow();
			if let NodeValue::HtmlInline(t) = &value.value {
				if let Some(tag) = markview_html::tokenize_tag(t) {
					if html_state.hidden() {
						html_state.track_hidden(&tag);
					} else if !tag.closing()
						&& (tag.aria_hidden()
							|| markview_html::is_skipped_inline(tag.name())
								&& !crate::container::OPAQUE_ELEMENTS
									.contains(&tag.name())
							|| crate::container::RAW_ELEMENTS
								.contains(&tag.name()))
						&& InlineHtml::opens_hidden_scope(&tag)
					{
						html_state.hidden_tags.push(tag.name().to_owned());
					}
				}
				continue;
			}
			if html_state.hidden() {
				continue;
			}
			match &value.value {
				NodeValue::Text(t) => {
					text.push_str(&self.text_after(t, source, from))
				}
				NodeValue::Raw(t) => {
					text.push_str(&self.text_after(t, source, from))
				}
				NodeValue::Code(c) => {
					text.push_str(&self.text_after(&c.literal, source, from))
				}
				NodeValue::CodeBlock(c) => text.push_str(&c.literal),
				NodeValue::MathBlock(m) => text.push_str(&m.literal),
				NodeValue::Math(m) => {
					text.push_str(&self.text_after(&m.literal, source, from))
				}
				NodeValue::SoftBreak => {
					text.push(if self.dialect.hard_breaks { '\n' } else { ' ' })
				}
				NodeValue::LineBreak => text.push('\n'),
				_ => {}
			}
		}
		text
	}

	fn rich<'a>(&self, node: &'a AstNode<'a>) -> SpannedText {
		let mut text = SpannedText::new();
		let mut html_state = InlineHtml {
			opaque_until: self.opaque_until(self.range(node).start),
			..Default::default()
		};
		self.inlines(
			node,
			&TextStyle::default(),
			&mut text,
			0,
			0,
			&mut html_state,
		);
		let text = if block_ids::has_marker(node) {
			text.without_marker_gap(self.source)
		} else {
			text
		};
		// Grid-cell lines are separated by other columns in the source.
		// Keep runs separate so their spans cannot match a neighboring cell.
		if node.ancestors().any(|parent| {
			matches!(parent.data.borrow().value, NodeValue::GridTableCell(_))
		}) {
			text
		} else {
			text.merged()
		}
	}

	fn root_blocks<'a>(
		&mut self,
		root: &'a AstNode<'a>,
		depth: usize,
	) -> Vec<Block> {
		if self.dialect.ofm {
			block_ids::attach_list_markers(root, self.source, &self.lines);
		}
		self.blocks(root, depth)
	}

	fn blocks<'a>(
		&mut self,
		node: &'a AstNode<'a>,
		depth: usize,
	) -> Vec<Block> {
		let children: Vec<&'a AstNode<'a>> = node.children().collect();
		self.sequence(&children, depth)
	}

	/// One sibling list. A raw HTML container may span several siblings, so
	/// the walk keeps a stack of open frames; the Markdown siblings Comrak
	/// already parsed become the body and are never re-parsed.
	fn sequence<'a>(
		&mut self,
		children: &[&'a AstNode<'a>],
		depth: usize,
	) -> Vec<Block> {
		let mut out = Vec::new();
		let mut stack = ContainerStack::default();
		let mut i = 0;
		while i < children.len() {
			if let Some(consumed) =
				self.svg(children, i, depth, stack.target(&mut out))
			{
				i += consumed;
				continue;
			}
			let child = children[i];
			if matches!(&child.data.borrow().value, NodeValue::HtmlBlock(_)) {
				self.html_events(child, depth, &mut stack, &mut out);
			} else {
				let content_depth = depth + stack.len();
				match self.child_block(child, content_depth) {
					Child::Block(block) => stack.push_block(&mut out, block),
					Child::Skip => {}
					Child::Flatten => {
						let blocks = self.blocks(child, content_depth + 1);
						stack.extend_blocks(&mut out, blocks);
					}
				}
			}
			i += 1;
		}
		// An element that never closed keeps the literal fallback.
		stack.pop_unclosed(&mut out, self);
		out
	}

	/// Feed one raw HTML block's container events into the open frames.
	fn html_events<'a>(
		&mut self,
		child: &'a AstNode<'a>,
		depth: usize,
		stack: &mut ContainerStack,
		out: &mut Vec<Block>,
	) {
		let source = self.source;
		let child_range = self.range(child);
		self.block_opaque(child_range.clone());
		let markers = container_markers(child);
		let original = HtmlSource::new(&source[child_range.clone()], &markers);
		let events = html::block_events(&original.text, stack.in_paragraph());
		let block_depth = self.limits.block_depth;
		let events = stack.limit_depth(
			events,
			original.text.len(),
			block_depth.saturating_sub(depth),
		);
		let map = |range| map_source(&original, &child_range, range);
		stack.consume(
			&events,
			&original.text,
			map,
			depth,
			block_depth,
			source,
			self,
			out,
		);
	}

	/// SVG may cross Comrak's blank-line HTML boundaries.
	fn svg<'a>(
		&mut self,
		children: &[&'a AstNode<'a>],
		start: usize,
		depth: usize,
		out: &mut Vec<Block>,
	) -> Option<usize> {
		if depth >= self.limits.block_depth {
			return None;
		}
		let node = children[start];
		let range = self.range(node);
		let begin = match &node.data.borrow().value {
			NodeValue::HtmlBlock(_) => range.start,
			NodeValue::Paragraph => node.children().find_map(|child| {
				if !matches!(
					child.data.borrow().value,
					NodeValue::HtmlInline(_)
				) {
					return None;
				}
				let at = self.range(child).start;
				let len = html::svg_len(&self.source[at..])?;
				(at + len > range.end).then_some(at)
			})?,
			_ => return None,
		};
		let mut end = begin + html::svg_len(&self.source[begin..])?;
		let mut close = (start..children.len())
			.find(|&i| self.range(children[i]).end >= end)?;
		let markers = container_markers(node);
		if begin > range.start {
			self.snippet_opaque(node, range.start..begin);
			let prefix =
				HtmlSource::new(&self.source[range.start..begin], &markers);
			out.extend(self.markdown_blocks_at(
				&prefix.text,
				depth,
				range.start..begin,
			));
		}
		let mut begin = begin;
		loop {
			let raw = HtmlSource::new(&self.source[begin..end], &markers);
			let (_, image) = html::svg(&raw.text)?;
			let source = begin..end;
			let mut text = SpannedText::new();
			text.push(
				InlineKind::Image(Box::new(image)),
				TextStyle::default(),
				source.clone(),
			);
			let (inlines, spans, covers) = text.into_parts(self.source);
			let anchors = html::block_anchors_from(
				&self.source[source.clone()],
				self.opaque_until(source.start).saturating_sub(source.start),
			);
			let block = self.make(
				anchors,
				BlockKind::Paragraph(inlines),
				source,
				vec![spans],
				vec![covers],
			);
			out.push(block);
			let tail_end = self.range(children[close]).end;
			let mut rest = &self.source[end..tail_end];
			loop {
				let next =
					without_markers(rest.trim_start(), &markers).trim_start();
				if next.len() == rest.len() {
					break;
				}
				rest = next;
			}
			let next_begin = tail_end - rest.len();
			if !rest.is_empty()
				&& let Some(len) = html::svg_len(&self.source[next_begin..])
				&& let Some(next_close) = (close..children.len())
					.find(|&i| self.range(children[i]).end >= next_begin + len)
			{
				begin = next_begin;
				end = begin + len;
				close = next_close;
				continue;
			}
			let tail = HtmlSource::new(&self.source[end..tail_end], &markers);
			if !tail.text.trim().is_empty() {
				self.snippet_opaque(children[close], end..tail_end);
				out.extend(self.markdown_blocks_at(
					&tail.text,
					depth,
					end..tail_end,
				));
			}
			break;
		}
		Some(close - start + 1)
	}

	fn unused_footnote(
		&self,
		name: &str,
		references: u32,
		start: usize,
	) -> bool {
		(self.snippet_end.is_none() && references == 0)
			|| self.snippet_end.is_some_and(|end| {
				start >= end
					|| self.document_footnotes.contains(&note_key(name))
			})
	}

	fn callout_fields(
		kind: &BlockKind,
		source: &Range<usize>,
	) -> Vec<SourceSpan> {
		match kind {
			BlockKind::Quote {
				callout: Some(callout),
				..
			} => callout.title.as_ref().map_or_else(Vec::new, |title| {
				uniform_spans(title, source.clone())
			}),
			_ => Vec::new(),
		}
	}

	/// Grid tables share the semantic model used by pipe and HTML tables.
	fn grid_table<'a>(
		&mut self,
		node: &'a AstNode<'a>,
		table: &NodeGridTable,
		depth: usize,
	) -> Table {
		let columns = table
			.columns
			.iter()
			.map(|column| TableColumn {
				align: Some(match column.alignment {
					TableAlignment::Center => CellAlign::Center,
					TableAlignment::Right => CellAlign::Right,
					_ => CellAlign::Left,
				}),
			})
			.collect();
		let mut groups: Vec<TableGroup> = Vec::new();
		for row in node.children() {
			let NodeValue::GridTableRow(section) = row.data.borrow().value
			else {
				unreachable!()
			};
			let kind = match section {
				GridTableSection::Head => TableGroupKind::Head,
				GridTableSection::Body => TableGroupKind::Body,
				GridTableSection::Foot => TableGroupKind::Foot,
			};
			let cells = row
				.children()
				.map(|cell| {
					let NodeValue::GridTableCell(value) =
						&cell.data.borrow().value
					else {
						unreachable!()
					};
					TableCell {
						kind: if kind == TableGroupKind::Head {
							CellKind::Header
						} else {
							CellKind::Data
						},
						rowspan: value.rowspan as u32,
						colspan: value.colspan as u32,
						align: None,
						blocks: self.blocks(cell, depth + 1),
					}
				})
				.collect();
			if let Some(group) = groups.last_mut()
				&& group.kind == kind
			{
				group.rows.push(TableRow { cells });
			} else {
				groups.push(TableGroup {
					kind,
					rows: vec![TableRow { cells }],
				});
			}
		}
		Table {
			caption: None,
			columns,
			groups,
		}
	}

	/// Comrak's callout metadata, inline title and body.
	fn callout_kind<'a>(
		&mut self,
		node: &'a AstNode<'a>,
		metadata: &NodeCallout,
		source: &Range<usize>,
		depth: usize,
	) -> BlockKind {
		let title = node.children().find(|child| {
			matches!(child.data.borrow().value, NodeValue::CalloutTitle)
		});
		let title = title.map_or_else(
			|| plain_rich(metadata.default_title(), source.clone()).inlines,
			|title| self.rich(title).trimmed().inlines,
		);
		let fold = match metadata.fold {
			CalloutFold::None => None,
			CalloutFold::Expanded => Some(true),
			CalloutFold::Collapsed => Some(false),
		};
		let mut blocks = self.blocks(node, depth + 1);
		let title = if let Some(default_open) = fold {
			// A foldable callout's body is one disclosure, so it toggles like
			// a `<details>` element. The disclosure owns the title as its
			// summary; the callout keeps only its type and fold state.
			let fields = vec![uniform_spans(&title, source.clone())];
			let made = Made {
				kind: BlockKind::Details {
					default_open,
					summary: title,
					blocks,
				},
				anchors: Vec::new(),
				source: source.clone(),
				fields: fields.clone(),
				covers: fields,
			};
			blocks = vec![self.producer.borrow_mut().block(made)];
			None
		} else {
			Some(title)
		};
		BlockKind::Quote {
			callout: Some(Callout {
				kind: CalloutKind::parse(&metadata.callout_type),
				name: metadata.callout_type.clone(),
				title,
				fold,
			}),
			blocks,
		}
	}

	#[cfg_attr(
		any(),
		markview::allow_complexity(
			reason = "Keep the block-kind dispatch with the hidden-comment paragraph and block-comment skips in one ordered walk; the same source ranges feed fingerprints and anchors."
		)
	)]
	fn child_block<'a>(
		&mut self,
		child: &'a AstNode<'a>,
		depth: usize,
	) -> Child {
		let source = self.range(child);
		let anchors: Vec<_> = block_ids::anchor(child).into_iter().collect();
		let data = child.data.borrow();
		if matches!(data.value, NodeValue::CalloutTitle) {
			return Child::Skip;
		}
		let (kind, fields, covers) = if depth >= self.limits.block_depth {
			let text = self.visible_source(child);
			(
				BlockKind::Code {
					language: "nested Markdown".into(),
					text: text.clone(),
				},
				vec![vec![SourceSpan {
					semantic: 0..text.len(),
					source: source.clone(),
					exact: false,
				}]],
				vec![vec![SourceSpan {
					semantic: 0..text.len(),
					source: source.clone(),
					exact: false,
				}]],
			)
		} else {
			match &data.value {
				NodeValue::FrontMatter(text) => {
					let Some(yaml) = front_matter::parse(text).into_yaml()
					else {
						return Child::Skip;
					};
					let code_source = source.clone();
					let inner = self.make(
						Vec::new(),
						BlockKind::Code {
							language: front_matter::LANGUAGE.into(),
							text: yaml.clone(),
						},
						code_source.clone(),
						vec![vec![SourceSpan {
							semantic: 0..yaml.len(),
							source: code_source.clone(),
							exact: false,
						}]],
						vec![vec![SourceSpan {
							semantic: 0..yaml.len(),
							source: code_source,
							exact: false,
						}]],
					);
					(
						BlockKind::FrontMatter {
							default_open: false,
							blocks: vec![inner],
						},
						Vec::new(),
						Vec::new(),
					)
				}
				// A line-start `%%` comment is a block of its own whose whole
				// span stays hidden.
				NodeValue::MultilineComment(_) => return Child::Skip,
				NodeValue::Paragraph => {
					let text = self.rich(child);
					// A paragraph can hold only a hidden `%%` comment; the
					// source line then reads as no paragraph at all.
					if text.is_empty()
						&& self.dialect.ofm
						&& !block_ids::has_marker(child)
					{
						return Child::Skip;
					}
					let (inlines, spans, covers) = text.into_parts(self.source);
					(BlockKind::Paragraph(inlines), vec![spans], vec![covers])
				}
				NodeValue::Heading(h) => {
					let text = self.rich(child);
					let (inlines, spans, covers) = text.into_parts(self.source);
					(
						BlockKind::Heading {
							level: h.level,
							text: inlines,
							anchor: String::new(),
						},
						vec![spans],
						vec![covers],
					)
				}
				// The info string's first word is the language; trailing
				// words are metadata, so `mermaid title="x"` still renders.
				NodeValue::CodeBlock(c) => {
					let kind = code_block_kind(c, &source);
					let fields = match &kind {
						BlockKind::Code { text, .. } => {
							vec![code_spans(self.source, &source, text)]
						}
						_ => own_spans(&kind, &source),
					};
					(kind, fields.clone(), fields)
				}
				NodeValue::MathBlock(m) => {
					let kind = BlockKind::Paragraph(vec![Inline {
						link: None,
						kind: InlineKind::Math {
							latex: m.literal.clone(),
							display: true,
						},
						style: markview_document::TextStyle::default(),
					}]);
					let fields = own_spans(&kind, &source);
					(kind, fields.clone(), fields)
				}
				NodeValue::ThematicBreak(_) => {
					(BlockKind::Rule, Vec::new(), Vec::new())
				}
				NodeValue::BlockQuote => (
					BlockKind::Quote {
						callout: None,
						blocks: self.blocks(child, depth + 1),
					},
					Vec::new(),
					Vec::new(),
				),
				NodeValue::Callout(callout) => {
					let kind =
						self.callout_kind(child, callout, &source, depth);
					let fields = Self::callout_fields(&kind, &source);
					(kind, vec![fields.clone()], vec![fields])
				}
				NodeValue::Alert(a) => {
					let kind = BlockKind::Quote {
						callout: Some(Callout {
							name: format!("{:?}", a.alert_type)
								.to_ascii_lowercase(),
							kind: match a.alert_type {
								comrak::nodes::AlertType::Note => {
									CalloutKind::Note
								}
								comrak::nodes::AlertType::Tip => {
									CalloutKind::Tip
								}
								comrak::nodes::AlertType::Important => {
									CalloutKind::Important
								}
								comrak::nodes::AlertType::Warning => {
									CalloutKind::Warning
								}
								comrak::nodes::AlertType::Caution => {
									CalloutKind::Caution
								}
								_ => CalloutKind::Note,
							},
							title: Some(
								plain_rich(
									format!("{:?}", a.alert_type),
									source.clone(),
								)
								.inlines,
							),
							fold: None,
						}),
						blocks: self.blocks(child, depth + 1),
					};
					let fields = Self::callout_fields(&kind, &source);
					(kind, vec![fields.clone()], vec![fields])
				}
				NodeValue::List(l) => (
					BlockKind::List {
						start: (l.list_type == ListType::Ordered)
							.then_some(l.start as isize),
						reversed: false,
						tight: l.tight,
						items: child
							.children()
							.filter(|item| {
								!matches!(
									item.data.borrow().value,
									NodeValue::BlockId(_)
								)
							})
							.map(|item| {
								let checked = match &item.data.borrow().value {
									NodeValue::TaskItem(t) => {
										Some(t.symbol.is_some())
									}
									_ => None,
								};
								let mut blocks = self.blocks(item, depth + 1);
								if let Some(anchor) = block_ids::anchor(item)
									&& let Some(first) = blocks.first_mut()
								{
									first.add_list_item_anchor(anchor);
								}
								ListItem {
									checked,
									number: None,
									blocks,
								}
							})
							.collect(),
					},
					Vec::new(),
					Vec::new(),
				),
				NodeValue::Table(t) => {
					let columns: Vec<TableColumn> = t
						.alignments
						.iter()
						.map(|a| TableColumn {
							align: Some(match a {
								TableAlignment::Center => CellAlign::Center,
								TableAlignment::Right => CellAlign::Right,
								_ => CellAlign::Left,
							}),
						})
						.collect();
					let mut groups: Vec<TableGroup> = Vec::new();
					for (index, row) in child.children().enumerate() {
						let kind = if index == 0 {
							TableGroupKind::Head
						} else {
							TableGroupKind::Body
						};
						let mut cells = Vec::new();
						for cell_node in row.children() {
							let range = self.range(cell_node);
							let text = self.rich(cell_node);
							let (inlines, spans, covers) =
								text.into_parts(self.source);
							let block = self.make(
								block_ids::anchor(cell_node)
									.into_iter()
									.collect(),
								BlockKind::Paragraph(inlines),
								range,
								vec![spans],
								vec![covers],
							);
							cells.push(TableCell {
								kind: if index == 0 {
									CellKind::Header
								} else {
									CellKind::Data
								},
								rowspan: 1,
								colspan: 1,
								align: None,
								blocks: vec![block],
							});
						}
						if let Some(group) = groups.last_mut()
							&& group.kind == kind
						{
							group.rows.push(TableRow { cells });
						} else {
							groups.push(TableGroup {
								kind,
								rows: vec![TableRow { cells }],
							});
						}
					}
					(
						BlockKind::Table(Table {
							caption: None,
							columns,
							groups,
						}),
						Vec::new(),
						Vec::new(),
					)
				}
				NodeValue::GridTable(table) => (
					BlockKind::Table(self.grid_table(child, table, depth)),
					Vec::new(),
					Vec::new(),
				),
				NodeValue::FootnoteDefinition(f) => {
					if self.unused_footnote(
						&f.name,
						f.total_references,
						source.start,
					) {
						return Child::Skip;
					}
					let key = note_key(&f.name);
					(
						BlockKind::Footnote {
							id: FootnoteId::new(key.clone()),
							number: self
								.footnotes
								.get(&key)
								.copied()
								.unwrap_or(0),
							blocks: self.blocks(child, depth + 1),
						},
						Vec::new(),
						Vec::new(),
					)
				}
				_ => {
					return Child::Flatten;
				}
			}
		};
		let embed = if self.dialect.ofm
			&& matches!(kind, BlockKind::Paragraph(_))
			&& matches!(data.value, NodeValue::Paragraph)
		{
			note_embed(child)
		} else {
			None
		};
		let mut block = self.make(anchors, kind, source, fields, covers);
		if let Some(embed) = embed {
			block = block.with_note_embed(embed);
		}
		if let NodeValue::FootnoteDefinition(f) = &data.value {
			// Snippet parses retain duplicates. Keep the first definition.
			self.footnote_blocks
				.entry(note_key(&f.name))
				.or_insert(block);
			Child::Skip
		} else {
			Child::Block(block)
		}
	}

	/// Allocates one built block and records its own field spans.
	fn make(
		&mut self,
		anchors: Vec<String>,
		kind: BlockKind,
		source: Range<usize>,
		fields: Vec<Vec<SourceSpan>>,
		covers: Vec<Vec<SourceSpan>>,
	) -> Block {
		self.producer.borrow_mut().block(Made {
			kind,
			anchors,
			source,
			fields,
			covers,
		})
	}

	/// Restore snippet coordinates after removing disclosure tags and quote prefixes.
	fn markdown_blocks_at(
		&mut self,
		text: &str,
		depth: usize,
		source: Range<usize>,
	) -> Vec<Block> {
		let offsets = source_offsets(text, self.source, source);
		let opaque_until = offsets
			.partition_point(|offset| *offset < self.opaque_until(offsets[0]));
		let mut blocks = self.markdown_blocks(text, depth, opaque_until);
		self.producer.borrow_mut().remap(&mut blocks, &offsets);
		blocks
	}

	/// The block list `text` describes, parsed by the ordinary pipeline. The
	/// shared anchors keep headings inside the snippet unique in the document.
	fn markdown_blocks(
		&mut self,
		text: &str,
		depth: usize,
		opaque_until: usize,
	) -> Vec<Block> {
		if text.trim().is_empty() {
			return Vec::new();
		}
		// A snippet only holds part of the document, so a reference or note it
		// uses may be defined outside it; parsing it together with the
		// document's definitions resolves those, and only the blocks the
		// snippet itself covers are kept. Terminate it the same way even without
		// definitions, so an unused definition cannot change its EOF ranges.
		if !text.contains('[') {
			return self.snippet(text, depth, None, opaque_until);
		}
		let cost = text.len().saturating_add(self.definitions.len());
		if self.reparse_used.get().saturating_add(cost) > self.reparse_limit {
			// Over the document-wide ceiling: keep the snippet readable without
			// the global definitions so repeated parses stay bounded.
			return self.snippet(text, depth, None, opaque_until);
		}
		self.reparse_used
			.set(self.reparse_used.get().saturating_add(cost));
		let definitions =
			incremental::missing_definitions(self.definitions, text);
		let mut joined =
			String::with_capacity(text.len() + definitions.len() + 2);
		joined.push_str(text);
		joined.push_str("\n\n");
		joined.push_str(&definitions);
		let mut blocks = self.snippet(&joined, depth, Some(text), opaque_until);
		// An unclosed fence or HTML block can swallow the appended
		// definitions; then the bare snippet parses to what the full document
		// puts there.
		if blocks.iter().any(|b| {
			self.producer
				.borrow()
				.block_range(b)
				.is_some_and(|r| r.start < text.len() && r.end > text.len())
		}) {
			return self.snippet(text, depth, None, opaque_until);
		}
		blocks.retain(|b| {
			self.producer
				.borrow()
				.block_range(b)
				.is_some_and(|r| r.start < text.len())
		});
		blocks
	}

	/// `text` parsed by the ordinary pipeline, falling back to `bare` when a
	/// literal block absorbs the appended bytes.
	fn snippet(
		&mut self,
		text: &str,
		depth: usize,
		bare: Option<&str>,
		opaque_until: usize,
	) -> Vec<Block> {
		let arena = Arena::new();
		let mut options = markdown_options(self.dialect);
		// Another disclosure may reference a definition this snippet owns.
		options.parse.leave_footnote_definitions = true;
		let root = parse_document(&arena, text, &options);
		let lines = line_starts(text);
		if let Some(bare) = bare
			&& root.descendants().any(|node| {
				let data = node.data.borrow();
				let literal = match &data.value {
					NodeValue::CodeBlock(_) => true,
					NodeValue::HtmlBlock(h) => {
						// Raw HTML can consume synthetic blank lines while its
						// source position excludes them.
						if h.block_type <= 5
							&& text.ends_with("\n\n")
							&& h.literal.ends_with("\n\n")
						{
							return true;
						}
						true
					}
					_ => false,
				};
				let position = |p: comrak::nodes::LineColumn| {
					lines[p.line.saturating_sub(1)] + p.column
				};
				literal
					&& position(data.sourcepos.start).saturating_sub(1)
						< bare.len()
					&& position(data.sourcepos.end) > bare.len()
			}) {
			return self.snippet(bare, depth, None, opaque_until);
		}
		// A note keeps the number the document gave it, so a reference inside
		// a snippet and the note block outside it still agree.
		// Comrak leaves references inside duplicate definitions unnumbered.
		let mut next_footnote =
			self.footnotes.values().copied().max().unwrap_or(0) + 1;
		for node in root.descendants() {
			if let NodeValue::FootnoteReference(f) =
				&mut node.data.borrow_mut().value
				&& f.ix != 0
			{
				f.ix = *self.footnotes.entry(note_key(&f.name)).or_insert_with(
					|| {
						let ix = next_footnote;
						next_footnote += 1;
						ix
					},
				);
			}
		}
		let mut reader = Reader {
			opaque: RefCell::new(if opaque_until == 0 {
				BTreeMap::new()
			} else {
				BTreeMap::from([(0, opaque_until)])
			}),
			source: text,
			dialect: self.dialect,
			lines,
			footnotes: std::mem::take(&mut self.footnotes),
			document_footnotes: self.document_footnotes,
			footnote_blocks: std::mem::take(&mut self.footnote_blocks),
			snippet_end: Some(bare.map_or(text.len(), str::len)),
			producer: Rc::clone(&self.producer),
			definitions: self.definitions,
			limits: self.limits,
			reparse_used: Rc::clone(&self.reparse_used),
			reparse_limit: self.reparse_limit,
		};
		let blocks = reader.root_blocks(root, depth);
		self.footnotes = reader.footnotes;
		self.footnote_blocks = reader.footnote_blocks;
		blocks
	}
}

/// Link origins follow tokenizer order, independent of DOM reordering.
struct Fragment<'a> {
	producer: &'a mut Producer,
	source: Range<usize>,
	link_offsets: Vec<usize>,
	inside_opaque: bool,
}
impl markview_html::Host for Fragment<'_> {
	fn accepts_anchors(&self) -> bool {
		!self.inside_opaque
	}
	fn block(&mut self, anchors: Vec<String>, kind: BlockKind) -> Block {
		let fields = own_spans(&kind, &self.source);
		self.producer.block(Made {
			anchors,
			kind,
			source: self.source.clone(),
			covers: fields.clone(),
			fields,
		})
	}
	fn link(&mut self, url: Arc<str>) -> markview_document::Link {
		source_link(url, self.source.start)
	}
	fn link_at(
		&mut self,
		url: Arc<str>,
		origin: usize,
	) -> markview_document::Link {
		let at = self
			.link_offsets
			.get(origin)
			.copied()
			.unwrap_or(self.source.start);
		source_link(url, at)
	}
}

impl ContainerHost for Reader<'_> {
	fn make(&mut self, made: Made) -> Block {
		Reader::make(
			self,
			made.anchors,
			made.kind,
			made.source,
			made.fields,
			made.covers,
		)
	}

	fn leaf(
		&mut self,
		text: &str,
		range: Range<usize>,
		depth: usize,
	) -> Vec<Block> {
		if text
			.trim_matches(|c: char| c.is_ascii_whitespace())
			.is_empty()
		{
			return vec![];
		}
		let range = clamp_range(self.source, range);
		let trimmed = text.trim_start();
		if html::svg_opener(trimmed).is_some()
			&& html::svg_len(trimmed).is_none()
		{
			return vec![self.literal(text, range)];
		}
		let contiguous = self.source[range.clone()] == *text;
		// A tag inside an earlier opaque scope cannot swallow the suffix.
		let end = self.opaque_until(range.start);
		if end > range.start && end < range.end {
			let split = if contiguous {
				end - range.start
			} else {
				source_offsets(text, self.source, range.clone())
					.partition_point(|at| *at < end)
					.min(text.len())
			};
			let mut blocks = self.leaf(&text[..split], range.start..end, depth);
			blocks.extend(self.leaf(&text[split..], end..range.end, depth));
			return blocks;
		}
		let mut offsets = None;
		let link_offsets = html::link_origins(text)
			.into_iter()
			.map(|at| {
				if contiguous {
					range.start + at
				} else {
					offsets.get_or_insert_with(|| {
						source_offsets(text, self.source, range.clone())
					})[at]
				}
			})
			.collect();
		let result = markview_html::parse_fragment(
			text,
			&mut Fragment {
				producer: &mut self.producer.borrow_mut(),
				source: range.clone(),
				link_offsets,
				inside_opaque: end > range.start,
			},
			depth,
		);
		result.unwrap_or_else(|_| vec![self.literal(text, range)])
	}
	fn literal(&mut self, text: &str, range: Range<usize>) -> Block {
		let range = clamp_range(self.source, range);
		let kind = BlockKind::Code {
			language: "HTML source".into(),
			text: text.to_owned(),
		};
		let fields = own_spans(&kind, &range);
		self.make(
			html::block_anchors(text),
			kind,
			range,
			fields.clone(),
			fields,
		)
	}
	fn summary(&mut self, text: &str, source: &Range<usize>) -> SpannedText {
		let mut out = SpannedText::new();
		for block in self.leaf(text, source.clone(), 0) {
			markview_document::visit_blocks(&block, &mut |block| {
				for id in block.anchors() {
					out.push(
						InlineKind::Anchor(id.clone()),
						TextStyle::default(),
						source.clone(),
					);
				}
			});
			markview_document::visit_fields(
				&block,
				&mut Vec::new(),
				&|| false,
				&mut |_, _, field, _| {
					let non_empty = match field {
						markview_document::FieldText::Rich(rich) => {
							rich.iter().any(|inline| match &inline.kind {
								InlineKind::Text(text) => !text.is_empty(),
								_ => true,
							})
						}
						markview_document::FieldText::Code(code) => {
							!code.is_empty()
						}
					};
					if !non_empty {
						return;
					}
					push_summary_separator(&mut out, source);
					match field {
						markview_document::FieldText::Rich(rich) => {
							for inline in rich {
								out.push_inline(inline.clone(), source.clone());
							}
						}
						markview_document::FieldText::Code(code) => {
							let style = TextStyle {
								visual: markview_document::TextStyle {
									code: true,
									..Default::default()
								},
								link: None,
							};
							out.push(
								InlineKind::Text(code.to_owned()),
								style,
								source.clone(),
							);
						}
					}
				},
			);
		}
		out.merged()
	}
	fn opaque_until(&self, at: usize) -> usize {
		Reader::opaque_until(self, at)
	}
}

/// Separate summary flow fields without introducing a visible break when the
/// previous field already ends with whitespace.
fn push_summary_separator(out: &mut SpannedText, source: &Range<usize>) {
	let previous = out
		.inlines
		.iter()
		.rev()
		.find(|inline| !matches!(inline.kind, InlineKind::Anchor(_)));
	let needs_space = previous.is_some_and(|inline| match &inline.kind {
		InlineKind::Text(text) => !text.ends_with(char::is_whitespace),
		InlineKind::LineBreak(_) => false,
		_ => true,
	});
	if needs_space {
		out.push(
			InlineKind::Text(" ".into()),
			TextStyle::default(),
			source.clone(),
		);
	}
}

fn map_source(
	original: &HtmlSource,
	child: &Range<usize>,
	range: Range<usize>,
) -> Range<usize> {
	let mapped = original.range(range);
	child.start + mapped.start..child.start + mapped.end
}

/// What one AST child contributes to its parent's block list.
enum Child {
	/// A finished block.
	Block(Block),
	/// Nothing readable, such as an empty HTML block.
	Skip,
	/// A container that only groups its children, which take its place.
	Flatten,
}

enum ContainerMarker {
	Indent(usize),
	Quote,
}

/// Continuation prefixes in the order the AST's containers consume them.
fn container_markers<'a>(node: &'a AstNode<'a>) -> Vec<ContainerMarker> {
	let mut markers = Vec::new();
	for parent in node.ancestors().skip(1) {
		match &parent.data.borrow().value {
			NodeValue::Item(list) => markers.push(ContainerMarker::Indent(
				list.marker_offset + list.padding,
			)),
			NodeValue::TaskItem(_) => {
				if let Some(list) = parent.parent()
					&& let NodeValue::List(list) = &list.data.borrow().value
				{
					markers.push(ContainerMarker::Indent(
						list.marker_offset + list.padding,
					));
				}
			}
			NodeValue::FootnoteDefinition(_) => {
				markers.push(ContainerMarker::Indent(4))
			}
			NodeValue::BlockQuote
			| NodeValue::Alert(_)
			| NodeValue::Callout(_) => markers.push(ContainerMarker::Quote),
			_ => {}
		}
	}
	markers.reverse();
	markers
}

/// HTML without container prefixes, mapped to its original byte offsets.
struct HtmlSource<'a> {
	text: Cow<'a, str>,
	lines: Vec<(usize, usize)>,
}

impl<'a> HtmlSource<'a> {
	fn new(source: &'a str, markers: &[ContainerMarker]) -> Self {
		if markers.is_empty() {
			return Self {
				text: Cow::Borrowed(source),
				lines: Vec::new(),
			};
		}
		let mut text = String::with_capacity(source.len());
		let mut lines = Vec::new();
		let mut at = 0;
		for line in source.split_inclusive(['\r', '\n']) {
			let body = without_markers(line, markers);
			lines.push((text.len(), at + line.len() - body.len()));
			text.push_str(body);
			at += line.len();
		}
		Self {
			text: Cow::Owned(text),
			lines,
		}
	}

	fn range(&self, range: Range<usize>) -> Range<usize> {
		let original = |at| {
			if self.lines.is_empty() {
				return at;
			}
			let i = self.lines.partition_point(|(start, _)| *start <= at) - 1;
			let (start, source_start) = self.lines[i];
			source_start + at - start
		};
		original(range.start)..original(range.end)
	}
}

/// One line with its enclosing list indentation and quote markers removed.
fn without_markers<'a>(line: &'a str, markers: &[ContainerMarker]) -> &'a str {
	let mut rest = line;
	for marker in markers {
		let indent = rest.len() - rest.trim_start_matches(' ').len();
		if let ContainerMarker::Indent(width) = marker {
			if indent < *width {
				break;
			}
			rest = &rest[*width..];
			continue;
		}
		// Four spaces already mean code, not a marker.
		if indent > 3 {
			break;
		}
		let Some(after) = rest[indent..].strip_prefix('>') else {
			break;
		};
		rest = match after.as_bytes().first() {
			Some(b' ' | b'\t') => &after[1..],
			_ => after,
		};
	}
	rest
}

/// The byte offset of the start of every line, in the sense comrak counts
/// them. Comrak ends a line at `\n`, `\r`, and `\r\n`; a table built from
/// `\n` alone would point the source ranges at the wrong line wherever a
/// lone carriage return occurs.
fn line_starts(source: &str) -> Vec<usize> {
	let mut lines = vec![0];
	let bytes = source.as_bytes();
	let mut i = 0;
	while i < bytes.len() {
		match bytes[i] {
			b'\n' => {
				i += 1;
				lines.push(i);
			}
			b'\r' => {
				i += 1;
				if i < bytes.len() && bytes[i] == b'\n' {
					i += 1;
				}
				lines.push(i);
			}
			_ => i += 1,
		}
	}
	lines
}

/// The identity of a footnote label: comrak matches labels case-insensitively
/// and collapses whitespace, so every label map is keyed by this.
fn note_key(name: &str) -> String {
	name.split_whitespace()
		.collect::<Vec<_>>()
		.join(" ")
		.to_lowercase()
}

fn node_range(source: &str, lines: &[usize], p: Sourcepos) -> Range<usize> {
	let line_start = lines
		.get(p.start.line.saturating_sub(1))
		.copied()
		.unwrap_or(0);
	let start = line_start + p.start.column.saturating_sub(1);
	let end = lines
		.get(p.end.line.saturating_sub(1))
		.copied()
		.unwrap_or(0)
		+ p.end.column;
	// Comrak columns are byte offsets unless sourcepos_chars is enabled.
	let mut start = start.min(source.len());
	let mut end = end.min(source.len()).max(start);
	while !source.is_char_boundary(start) {
		start -= 1;
	}
	while !source.is_char_boundary(end) {
		end += 1;
	}
	start..end
}

/// One explicit Markdown or wiki link, with its reader URL and source span.
#[doc(hidden)]
pub struct SourceLink {
	pub url: String,
	pub range: Range<usize>,
}

/// Reads links from the same Markdown AST as the reader without constructing a
/// semantic document or composing its note embeds.
#[doc(hidden)]
pub fn source_links(source: &str, dialect: Dialect) -> Vec<SourceLink> {
	if !source.as_bytes().contains(&b'[') {
		return Vec::new();
	}
	let arena = Arena::new();
	let root = parse_document(&arena, source, &markdown_options(dialect));
	let lines = line_starts(source);
	root.descendants()
		.filter_map(|node| {
			let data = node.data.borrow();
			let url = match &data.value {
				NodeValue::Link(link) => link.url.clone(),
				NodeValue::WikiLink(link)
					if !(dialect.ofm && link.embed && wikilink_image(link)) =>
				{
					wikilink_url(link)
				}
				_ => return None,
			};
			if node.ancestors().any(|ancestor| {
				match &ancestor.data.borrow().value {
					NodeValue::Image(_) => true,
					NodeValue::FootnoteDefinition(note) => {
						note.total_references == 0
					}
					_ => false,
				}
			}) {
				return None;
			}
			let range = node_range(source, &lines, data.sourcepos);
			Some(SourceLink { url, range })
		})
		.collect()
}

/// The document `source` describes in the default dialect, reading single
/// newlines inside a paragraph as spaces and `==` as literal text.
pub fn parse(source: impl Into<Arc<str>>) -> MarkdownParse {
	parse_with(source, Dialect::default())
}

/// The document `source` describes when read in `dialect`.
pub fn parse_with(
	source: impl Into<Arc<str>>,
	dialect: Dialect,
) -> MarkdownParse {
	parse_with_seed(source, dialect, None, None)
}

/// [`parse_with`] continuing an existing identity space.
pub(crate) fn parse_with_seed(
	source: impl Into<Arc<str>>,
	dialect: Dialect,
	revision: Option<DocumentRevision>,
	after: Option<markview_document::BlockId>,
) -> MarkdownParse {
	let source = source.into();
	let arena = Arena::new();
	let root = parse_document(&arena, &source, &markdown_options(dialect));
	from_tree(
		source,
		dialect,
		revision.unwrap_or_else(DocumentRevision::fresh),
		after,
		root,
	)
}

/// A bounded prefix must not publish an incomplete formula.
pub(super) fn parse_complete_prefix(
	source: impl Into<Arc<str>>,
	dialect: Dialect,
) -> Option<MarkdownParse> {
	let source = source.into();
	let arena = Arena::new();
	let root = parse_document(&arena, &source, &markdown_options(dialect));
	if root.descendants().any(|node| {
		matches!(&node.data.borrow().value, NodeValue::MathBlock(math) if !math.closed)
	}) {
		return None;
	}
	Some(from_tree(
		source,
		dialect,
		DocumentRevision::fresh(),
		None,
		root,
	))
}

fn from_tree<'a>(
	source: Arc<str>,
	dialect: Dialect,
	revision: DocumentRevision,
	after: Option<markview_document::BlockId>,
	root: &'a AstNode<'a>,
) -> MarkdownParse {
	let (blocks, producer) = {
		let lines = line_starts(&source);
		let footnotes: HashMap<String, u32> = root
			.descendants()
			.filter_map(|n| match &n.data.borrow().value {
				NodeValue::FootnoteReference(f) => {
					Some((note_key(&f.name), f.ix))
				}
				_ => None,
			})
			.collect();
		let document_footnotes: HashSet<String> = root
			.descendants()
			.filter_map(|node| {
				if let NodeValue::FootnoteDefinition(note) =
					&node.data.borrow().value
					&& note.total_references > 0
				{
					Some(note_key(&note.name))
				} else {
					None
				}
			})
			.collect();
		let definitions = document_definitions(&source, root, &lines);
		let mut reader = Reader {
			opaque: RefCell::new(BTreeMap::new()),
			source: &source,
			dialect,
			lines,
			footnotes,
			document_footnotes: &document_footnotes,
			footnote_blocks: HashMap::new(),
			snippet_end: None,
			producer: Rc::new(RefCell::new(match after {
				Some(after) => Producer::continuing(revision, Some(after)),
				None => Producer::new(revision),
			})),
			definitions: &definitions,
			limits: crate::limits::Limits::default(),
			reparse_used: Rc::new(Cell::new(0)),
			reparse_limit: source
				.len()
				.saturating_mul(8)
				.clamp(1 << 20, 64 << 20),
		};
		let mut blocks = reader.root_blocks(root, 0);
		let mut notes: Vec<_> = reader
			.footnote_blocks
			.drain()
			.filter(|(name, _)| {
				reader.footnotes.contains_key(name)
					|| document_footnotes.contains(name)
			})
			.collect();
		notes.sort_by(|(left, _), (right, _)| {
			(reader.footnotes.get(left), left)
				.cmp(&(reader.footnotes.get(right), right))
		});
		for (name, note) in notes {
			let BlockKind::Footnote {
				id,
				number,
				blocks: body,
			} = note.kind().clone()
			else {
				continue;
			};
			let number = reader.footnotes.get(&name).copied().unwrap_or(number);
			let note = note.with_kind(BlockKind::Footnote {
				id,
				number,
				blocks: body,
			});
			blocks.push(note);
		}
		incremental::relabel_headings(&mut blocks);
		let producer = Rc::try_unwrap(reader.producer)
			.ok()
			.expect("snippet readers are dropped")
			.into_inner();
		(blocks, producer)
	};
	let (document, map) = producer.finish(blocks);
	MarkdownParse {
		document,
		source,
		map,
		dialect,
	}
}

/// Reference definitions outside front matter and literal math blocks.
fn document_definitions<'a>(
	source: &str,
	root: &'a AstNode<'a>,
	lines: &[usize],
) -> String {
	if incremental::definition_free(source) {
		return String::new();
	}
	let mut math: Vec<_> = root
		.descendants()
		.filter_map(|node| {
			let data = node.data.borrow();
			if !matches!(data.value, NodeValue::MathBlock(_)) {
				return None;
			}
			let start = lines[data.sourcepos.start.line - 1];
			let end = lines
				.get(data.sourcepos.end.line)
				.copied()
				.unwrap_or(source.len());
			let footnote = node
				.ancestors()
				.any(|parent| {
					let parent = parent.data.borrow();
					matches!(parent.value, NodeValue::FootnoteDefinition(_))
						&& parent.sourcepos.start.line
							== data.sourcepos.start.line
				})
				.then(|| {
					let line_end = lines
						.get(data.sourcepos.start.line)
						.copied()
						.unwrap_or(source.len());
					let (header, _) =
						source[start..line_end].rsplit_once("$$").unwrap();
					format!("{header}x\n")
				});
			Some((start..end, footnote))
		})
		.collect();
	math.sort_by_key(|(range, _)| range.start);
	let mut definitions = String::new();
	let mut start = root.first_child().map_or(0, |node| {
		let data = node.data.borrow();
		match data.value {
			NodeValue::FrontMatter(_) => lines
				.get(data.sourcepos.end.line)
				.copied()
				.unwrap_or(source.len()),
			_ => 0,
		}
	});
	for (range, footnote) in math {
		if start < range.start {
			definitions.push_str(&incremental::definitions(
				&source[start..range.start],
			));
		}
		if let Some(header) = footnote {
			definitions.push_str(&incremental::definitions(&header));
		}
		definitions.push('\n');
		start = start.max(range.end);
	}
	definitions.push_str(&incremental::definitions(&source[start..]));
	definitions
}

/// The comrak configuration every Markdown parse shares, including the body
/// of a `<details>` element. The dialect's extensions are on; the defaults
/// every dialect shares are declared here once.
fn markdown_options(dialect: Dialect) -> Options<'static> {
	let mut options = Options::default();
	options.extension.table = true;
	options.extension.grid_table = dialect.grid_tables;
	options.extension.wikilinks_title_after_pipe = true;
	// A document may open with `---` fenced YAML metadata. Comrak only splits
	// it off: it hands the block back verbatim, delimiters included, and the
	// YAML itself is read in `front_matter`.
	options.extension.front_matter_delimiter =
		Some(front_matter::DELIMITER.into());
	options.extension.strikethrough = true;
	// Only the highlight dialect reads `==` as a mark; otherwise the source
	// stays literal text.
	options.extension.highlight = dialect.highlight_marks;
	options.extension.tasklist = true;
	options.extension.autolink = true;
	options.extension.footnotes = true;
	// OFM callouts and GFM alerts share syntax but have different semantics.
	options.extension.alerts = !dialect.ofm;
	options.extension.ofm_callouts = dialect.ofm;
	// `%%` comments parse as skipped nodes with original source positions.
	options.extension.ofm_comments = dialect.ofm;
	options.extension.ofm_block_ids = dialect.ofm;
	options.extension.math_dollars = true;
	options.extension.math_dollars_block = dialect.math_dollars_block;
	options.extension.math_latex = true;
	options.extension.math_code = true;
	// CommonMark's flanking rules miss emphasis that ends next to CJK text,
	// as in `**重要です。**但`, where the closing run follows punctuation.
	options.extension.cjk_friendly_emphasis = true;
	options
}

/// Image formats an OFM `![[...]]` embed reads as a picture.
const WIKILINK_IMAGE_EXTENSIONS: &[&str] =
	&["bmp", "gif", "ico", "jpeg", "jpg", "png", "svg", "webp"];

/// The Markview URL of an Obsidian wikilink or embed; literal `%` is escaped
/// so the link resolver decodes only the encoding Markview adds itself.
fn wikilink_url(link: &NodeWikiLink) -> String {
	link.url.split_once('#').map_or_else(
		|| link.url.replace('%', "%25"),
		|(path, heading)| {
			let path = path.replace('%', "%25");
			let fragment = heading.rsplit('#').next().unwrap_or(heading);
			let fragment = if fragment.starts_with('^') {
				fragment.replace('%', "%25")
			} else if heading.contains('#') {
				heading.replace('%', "%25")
			} else {
				crate::heading_slug(fragment)
			};
			format!("{path}#{fragment}")
		},
	)
}

/// The note request for a paragraph whose only content is one wikilink embed.
pub(crate) fn note_embed<'a>(
	node: &'a AstNode<'a>,
) -> Option<markview_document::embed::NoteEmbed> {
	use markview_document::embed::{NoteEmbed, Selector};
	if !matches!(node.data.borrow().value, NodeValue::Paragraph) {
		return None;
	}
	let mut children = node.children();
	let child = children.next()?;
	if !children.all(|child| match &child.data.borrow().value {
		NodeValue::BlockId(_) => true,
		NodeValue::Text(text) => text.trim().is_empty(),
		_ => false,
	}) {
		return None;
	}
	let data = child.data.borrow();
	let NodeValue::WikiLink(link) = &data.value else {
		return None;
	};
	if !link.embed || wikilink_image(link) {
		return None;
	}
	let (note, heading) = link.url.split_once('#')?;
	let fragment = heading.rsplit('#').next().unwrap_or(heading);
	let selector = if let Some(id) = fragment.strip_prefix('^') {
		if id.is_empty()
			|| !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
		{
			return None;
		}
		Selector::Block(id.to_owned())
	} else {
		if heading.is_empty() {
			return None;
		}
		Selector::Section(heading.to_owned())
	};
	Some(NoteEmbed {
		note: note.replace('%', "%25"),
		selector,
	})
}

/// Whether an embed names a picture.
fn wikilink_image(link: &NodeWikiLink) -> bool {
	let path = link
		.url
		.split_once('#')
		.map_or(link.url.as_str(), |(p, _)| p);
	path.rsplit_once('.').is_some_and(|(_, extension)| {
		WIKILINK_IMAGE_EXTENSIONS
			.iter()
			.any(|known| extension.trim().eq_ignore_ascii_case(known))
	})
}

/// The vault-relative source of an image embed; a heading is not part of the
/// file name, and literal `%` stays literal after the path decoder runs.
fn wikilink_asset_url(link: &NodeWikiLink) -> String {
	let path = link
		.url
		.split_once('#')
		.map_or(link.url.as_str(), |(p, _)| p);
	path.replace('%', "%25")
}

/// Whether the embed spells an explicit label. A table normalizes `\|` into a
/// plain pipe before the wikilink parser sees it.
fn wikilink_has_label(source: &str, in_table: bool) -> bool {
	let mut escaped = false;
	for ch in source.chars() {
		match ch {
			'\\' if !escaped => escaped = true,
			'|' if !escaped || in_table => return true,
			_ => escaped = false,
		}
	}
	false
}

/// Map snippet bytes to original lines, allowing removed quote prefixes and synthetic breaks.
fn source_offsets(
	text: &str,
	original: &str,
	source: Range<usize>,
) -> Vec<usize> {
	let raw = &original[source.clone()];
	let mut offsets = vec![source.start; text.len() + 1];
	let mut cursor = 0;
	let lines = line_starts(text);
	for (index, &at) in lines.iter().enumerate() {
		let line =
			&text[at..lines.get(index + 1).copied().unwrap_or(text.len())];
		let content = line.trim_end_matches(['\r', '\n']);
		if !content.is_empty()
			&& let Some(found) = raw[cursor..].find(content)
		{
			cursor += found;
			for i in 0..content.len() {
				offsets[at + i] = source.start + cursor + i;
			}
			cursor += content.len();
		}
		for i in content.len()..line.len() {
			offsets[at + i] = source.start + cursor;
			if raw.as_bytes().get(cursor) == Some(&line.as_bytes()[i]) {
				cursor += 1;
			}
		}
	}
	offsets[text.len()] = source.start + cursor;
	offsets
}

fn plain_rich(text: String, source: Range<usize>) -> SpannedText {
	SpannedText::plain(text, source)
}

/// Maps a code block's literal body onto its source range.
fn code_spans(
	source_text: &str,
	source: &Range<usize>,
	text: &str,
) -> Vec<SourceSpan> {
	let raw = source_text.get(source.clone());
	let body = raw.map_or(0, |raw| {
		let trimmed = raw.trim_start();
		if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
			raw.find('\n').map_or(raw.len(), |at| at + 1)
		} else {
			0
		}
	});
	if let Some(raw) = raw
		&& let Some(at) = raw[body..].find(text)
	{
		let at = body + at;
		return vec![SourceSpan {
			semantic: 0..text.len(),
			source: source.start + at..source.start + at + text.len(),
			exact: true,
		}];
	}
	// Indented and normalized code is not a contiguous slice. Align each
	// character with the next matching character in the source, preserving
	// line and column navigation instead of collapsing to one covering span.
	let Some(raw) = source_text.get(source.clone()) else {
		return vec![SourceSpan {
			semantic: 0..text.len(),
			source: source.clone(),
			exact: false,
		}];
	};
	let mut spans: Vec<SourceSpan> = Vec::new();
	let mut cursor = body;
	for (offset, ch) in text.char_indices() {
		let mapped = raw[cursor..].find(ch).map(|found| {
			let start = cursor + found;
			cursor = start + ch.len_utf8();
			source.start + start..source.start + cursor
		});
		let semantic = offset..offset + ch.len_utf8();
		match (mapped, spans.last_mut()) {
			(Some(source), Some(previous))
				if previous.semantic.end == semantic.start
					&& previous.source.end == source.start =>
			{
				previous.semantic.end = semantic.end;
				previous.source.end = source.end;
			}
			(Some(source), _) => spans.push(SourceSpan {
				semantic,
				source,
				exact: true,
			}),
			(None, _) => {
				if let Some(previous) = spans.last_mut() {
					previous.semantic.end = semantic.end;
				} else {
					spans.push(SourceSpan {
						semantic: semantic.clone(),
						source: source.clone(),
						exact: false,
					});
				}
			}
		}
	}
	if spans.is_empty() {
		spans.push(SourceSpan {
			semantic: 0..text.len(),
			source: source.clone(),
			exact: false,
		});
	}
	spans
}

fn uniform_spans(text: &RichText, source: Range<usize>) -> Vec<SourceSpan> {
	let mut spans = Vec::with_capacity(text.len());
	let mut semantic = 0;
	for inline in text {
		let projection = plain_text(std::slice::from_ref(inline));
		let end = semantic + projection.len();
		spans.push(SourceSpan {
			semantic: semantic..end,
			source: source.clone(),
			exact: false,
		});
		semantic = end;
	}
	spans
}

/// The field spans of a block whose fields are all plain rich text or code.
fn own_spans(kind: &BlockKind, source: &Range<usize>) -> Vec<Vec<SourceSpan>> {
	match kind {
		BlockKind::Paragraph(text) | BlockKind::Heading { text, .. } => {
			vec![uniform_spans(text, source.clone())]
		}
		BlockKind::Table(table) => table
			.caption
			.iter()
			.map(|text| uniform_spans(text, source.clone()))
			.collect(),
		BlockKind::Figure { caption, .. } => caption
			.iter()
			.map(|text| uniform_spans(text, source.clone()))
			.collect(),
		BlockKind::DefinitionList(items) => items
			.iter()
			.flat_map(|item| &item.terms)
			.map(|text| uniform_spans(text, source.clone()))
			.collect(),
		BlockKind::Details { summary, .. } => {
			vec![uniform_spans(summary, source.clone())]
		}
		BlockKind::Code { text, .. } => vec![vec![SourceSpan {
			semantic: 0..text.len(),
			source: source.clone(),
			exact: false,
		}]],
		_ => Vec::new(),
	}
}

fn code_block_kind(
	c: &comrak::nodes::NodeCodeBlock,
	_source: &Range<usize>,
) -> BlockKind {
	let language = c.info.split_whitespace().next();
	if language == Some("mermaid") {
		BlockKind::Paragraph(vec![Inline {
			link: None,
			kind: InlineKind::Image(Box::new(crate::image::ImageSpec {
				source: crate::image::ImageSource::Diagram(
					crate::image::Diagram {
						language: "mermaid".into(),
						source: c.literal.clone(),
					},
				),
				// An empty `alt` draws no caption and keeps the
				// fence source out of the reading text, so only
				// the placeholder message is selectable.
				alt: String::new(),
				title: String::new(),
				width: None,
				height: None,
			})),
			style: markview_document::TextStyle::default(),
		}])
	} else if language == Some("math") {
		BlockKind::Paragraph(vec![Inline {
			link: None,
			kind: InlineKind::Math {
				latex: c.literal.clone(),
				display: true,
			},
			style: markview_document::TextStyle::default(),
		}])
	} else {
		BlockKind::Code {
			language: c.info.clone(),
			text: c.literal.clone(),
		}
	}
}
