//! Source boundaries for Markdown containers and atomic SVG images.
use markview_html::{HtmlTag, tokenize_tag};
use std::collections::HashMap;

use crate::container::opaque_end;

/// Block-level HTML tags whose multi-block form only groups Markdown
/// content. The group has no visual semantics of its own, so its children
/// render in place.
pub(crate) const TRANSPARENT_TAGS: &[&str] = &[
	"address",
	"article",
	"aside",
	"div",
	"figcaption",
	"figure",
	"footer",
	"header",
	"main",
	"nav",
	"p",
	"section",
];

/// The name, remaining attributes and closing flag of one `<...>` tag.
pub(crate) fn tag_parts(tag: &str) -> Option<(String, &str, bool)> {
	let body = tag.strip_circumfix('<', '>')?.trim();
	let closing = body.starts_with('/');
	let body = if closing {
		body[1..].trim_start()
	} else {
		body
	};
	let name = tag_name(body);
	if name.is_empty() {
		return None;
	}
	Some((name.to_ascii_lowercase(), &body[name.len()..], closing))
}

/// Whether the slash closes an HTML element immediately. HTML ignores it on
/// ordinary elements; only foreign elements honor it.
fn self_closing(name: &str, attrs: &str) -> bool {
	attrs.trim_end().ends_with('/') && matches!(name, "svg" | "math")
}

/// Length of a non-element HTML region in foreign content, including its
/// closing delimiter.
pub(crate) fn non_element_len(source: &str) -> Option<usize> {
	for (open, close) in [("<!--", "-->"), ("<![CDATA[", "]]>")] {
		if let Some(body) = source.strip_prefix(open) {
			return Some(
				body.find(close)
					.map_or(source.len(), |at| open.len() + at + close.len()),
			);
		}
	}
	if source.starts_with("<?") {
		return Some(source.find('>').map_or(source.len(), |at| at + 1));
	}
	source
		.starts_with("<!")
		.then(|| tag_len(source).unwrap_or(source.len()))
}

/// Length of a non-element HTML region in body context. CDATA and processing
/// instructions are bogus comments that end at the first `>`.
pub(crate) fn body_non_element_len(source: &str) -> Option<usize> {
	if let Some(body) = source.strip_prefix("<!--") {
		if body.starts_with('>') {
			return Some(5);
		}
		if body.starts_with("->") {
			return Some(6);
		}
		let close =
			|needle: &str, len: usize| body.find(needle).map(|at| 4 + at + len);
		return Some(
			close("-->", 3)
				.into_iter()
				.chain(close("--!>", 4))
				.min()
				.unwrap_or(source.len()),
		);
	}
	(source.starts_with("<!") || source.starts_with("<?"))
		.then(|| source.find('>').map_or(source.len(), |at| at + 1))
}

/// Every `<...>` tag in `source`, as `(start, length)`. A tag written
/// inside an HTML comment is not markup and is skipped.
fn tags(source: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
	let mut at = 0;
	std::iter::from_fn(move || {
		while at < source.len() {
			let open = source[at..].find('<')? + at;
			let rest = &source[open..];
			if let Some(len) = body_non_element_len(rest) {
				at = open + len;
				continue;
			}
			match tag_len(rest) {
				Some(len) => {
					if let Some((name, attrs, closing)) =
						tag_parts(&rest[..len])
						&& !closing
						&& !self_closing(&name, attrs)
						&& let Some(end) =
							skipped_content(source, open + len, &name)
					{
						at = end;
						continue;
					}
					at = open + len;
					return Some((open, len));
				}
				None => at = open + 1,
			}
		}
		None
	})
}

/// Elements whose contents the reader never interprets from the raw source.
fn skipped_content(source: &str, start: usize, name: &str) -> Option<usize> {
	if name == "template" {
		return Some(element_end(source, start, name));
	}
	if let Some(end) = opaque_end(source, start, name) {
		return Some(end);
	}
	if markview_html::is_skipped_inline(name) {
		if matches!(name, "embed" | "input") {
			return None;
		}
		if matches!(name, "iframe" | "xmp" | "noembed" | "noframes") {
			return Some(raw_element_end(source, start, name));
		}
		return Some(element_end(source, start, name));
	}
	None
}

fn element_end(source: &str, mut at: usize, target: &str) -> usize {
	let mut depth = 1usize;
	while at < source.len() {
		let Some(open) = source[at..].find('<').map(|i| at + i) else {
			break;
		};
		let rest = &source[open..];
		if let Some(len) = body_non_element_len(rest) {
			at = open + len;
			continue;
		}
		let Some(len) = tag_len(rest) else {
			at = open + 1;
			continue;
		};
		let end = open + len;
		if let Some((name, attrs, closing)) = tag_parts(&rest[..len])
			&& !self_closing(&name, attrs)
		{
			if name == target {
				if closing {
					depth -= 1;
					if depth == 0 {
						return end;
					}
				} else {
					depth += 1;
				}
			} else if !closing
				&& matches!(
					name.as_str(),
					"script"
						| "style"
						| "textarea"
						| "title"
						| "xmp"
						| "iframe"
						| "noembed"
						| "noframes"
				) {
				at = raw_element_end(source, end, &name);
				continue;
			} else if !closing && matches!(name.as_str(), "svg" | "math") {
				at = enclosed_end(source, end, &name).unwrap_or(source.len());
				continue;
			}
		}
		at = end;
	}
	source.len()
}

/// One container-level event in a raw HTML block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BlockEvent {
	/// A supported container opens.
	Open {
		name: String,
		open: bool,
		range: std::ops::Range<usize>,
	},
	/// A supported container closes.
	Close {
		name: String,
		range: std::ops::Range<usize>,
	},
	/// The raw inner text of a `<summary>` element.
	Summary {
		text: String,
		range: std::ops::Range<usize>,
	},
	/// A standalone fragment, in source coordinates.
	Text { range: std::ops::Range<usize> },
	/// A container subtree over the nesting budget.
	Literal { range: std::ops::Range<usize> },
}

/// Whether `name` opens a supported block container.
fn is_container(name: &str) -> bool {
	name == "details" || TRANSPARENT_TAGS.contains(&name)
}

/// Start tags that implicitly close an open HTML paragraph.
fn closes_paragraph(name: &str) -> bool {
	matches!(
		name,
		"address"
			| "article"
			| "aside"
			| "blockquote"
			| "center"
			| "dd"
			| "details"
			| "dialog"
			| "dir"
			| "div"
			| "dl"
			| "dt"
			| "fieldset"
			| "figcaption"
			| "figure"
			| "footer"
			| "form"
			| "h1"
			| "h2"
			| "h3"
			| "h4"
			| "h5"
			| "h6"
			| "header"
			| "hgroup"
			| "hr"
			| "li"
			| "main"
			| "menu"
			| "nav"
			| "ol"
			| "p"
			| "pre"
			| "section"
			| "summary"
			| "table"
			| "tbody"
			| "td"
			| "tfoot"
			| "th"
			| "thead"
			| "tr"
			| "ul"
	)
}

/// Complete structural elements belong to the DOM. Inside a structure
/// split by a blank line, disclosures can still span Markdown blocks.
#[cfg_attr(
	any(),
	markview::allow_complexity(
		reason = "Keep container candidate classification, structural nesting and paragraph-closing markers in one ordered scan."
	)
)]
fn container_tags(source: &str) -> impl Iterator<Item = (usize, usize)> {
	let mut structure = Vec::new();
	let mut candidates = Vec::new();
	for (start, len) in tags(source) {
		let Some((name, attrs, closing)) =
			tag_parts(&source[start..start + len])
		else {
			continue;
		};
		if matches!(
			name.as_str(),
			"table" | "ul" | "ol" | "dl" | "blockquote" | "figure" | "a"
		) || markview_html::apply_style(&name, &mut Default::default())
		{
			if closing && structure.last().is_some_and(|(tag, _)| tag == &name)
			{
				let (_, index) = structure.pop().unwrap();
				candidates.truncate(index);
				continue;
			}
			if !closing && !self_closing(&name, attrs) {
				if closes_paragraph(&name)
					&& !is_container(&name)
					&& name != "summary"
				{
					candidates.push((start, len));
					structure.push((name.clone(), candidates.len()));
					continue;
				}
				structure.push((name.clone(), candidates.len()));
			}
		}
		if is_container(&name)
			|| name == "summary"
			|| !closing
				&& !self_closing(&name, attrs)
				&& closes_paragraph(&name)
		{
			candidates.push((start, len));
		}
	}
	candidates.into_iter()
}

/// Scan one raw HTML block for container events. Comments and the contents
/// of opaque elements are left out, and tags that are not containers stay in
/// the surrounding `Text`.
#[cfg_attr(
	any(),
	markview::allow_complexity(
		reason = "Keep container event ordering, paragraph state and summary consumption in one ordered walk."
	)
)]
pub(crate) fn block_events(
	source: &str,
	mut paragraph: bool,
) -> Vec<BlockEvent> {
	let mut events = Vec::new();
	let mut text_start = 0usize;
	let mut open_containers = Vec::new();
	let mut it = container_tags(source);
	while let Some((start, len)) = it.next() {
		let fragment = &source[start..start + len];
		let Some((name, attrs, closing)) = tag_parts(fragment) else {
			continue;
		};

		let summary = name == "summary" && !closing;
		if (name == "summary" && closing)
			|| (!closing && self_closing(&name, attrs))
		{
			continue;
		}
		let container = is_container(&name) || name == "summary";
		if !container && closes_paragraph(&name) {
			if paragraph {
				if start > text_start {
					events.push(BlockEvent::Text {
						range: text_start..start,
					});
				}
				events.push(BlockEvent::Close {
					name: "p".to_owned(),
					range: start..start,
				});
				paragraph = false;
				text_start = start;
			}
			continue;
		}
		if start > text_start {
			events.push(BlockEvent::Text {
				range: text_start..start,
			});
		}
		// An incoming block implicitly ends an open paragraph.
		if paragraph && !closing {
			events.push(BlockEvent::Close {
				name: "p".to_owned(),
				range: start..start,
			});
		}
		if name == "p" {
			paragraph = !closing;
		} else if closing {
			// A stray close leaves an open paragraph untouched; a close that
			// matches a local container implicitly closes its paragraph.
			if open_containers.iter().any(|open| open == &name) {
				paragraph = false;
			}
		} else {
			paragraph = false;
		}
		if !closing && container && !summary {
			open_containers.push(name.clone());
		}
		if closing
			&& let Some(index) =
				open_containers.iter().rposition(|open| open == &name)
		{
			open_containers.truncate(index);
		}
		if summary {
			let hidden =
				tokenize_tag(fragment).is_some_and(|tag| tag.aria_hidden());
			// Consume the summary's own tags in the same pass, so an unclosed
			// opener cannot rescan the suffix once per opener.
			let content_start = start + len;
			let close = consume_summary_close(source, &mut it);
			match close {
				Some((next, next_len)) => {
					if !hidden {
						events.push(BlockEvent::Summary {
							text: source[content_start..next].to_string(),
							range: start..next + next_len,
						});
					}
					text_start = next + next_len;
				}
				None => {
					// Keep the opener and the rest as one text run.
					text_start = start;
				}
			}
			continue;
		}
		let range = start..start + len;
		if closing {
			events.push(BlockEvent::Close { name, range });
		} else {
			events.push(BlockEvent::Open {
				open: name == "details"
					&& tokenize_tag(fragment)
						.is_some_and(|t| t.attr("open").is_some()),
				name,
				range,
			});
		}
		text_start = start + len;
	}
	if text_start < source.len() {
		events.push(BlockEvent::Text {
			range: text_start..source.len(),
		});
	}
	coalesce_fragments(events)
}

// Keep balanced HTML subtrees intact even between disclosure boundaries.
fn coalesce_fragments(events: Vec<BlockEvent>) -> Vec<BlockEvent> {
	let mut out = Vec::new();
	let mut open = Vec::new();
	for mut event in events {
		match &event {
			BlockEvent::Open { name, .. } if name != "details" => {
				open.push(out.len())
			}
			BlockEvent::Close { name, range } => {
				if let Some(index) = open.pop()
					&& let BlockEvent::Open {
						name: tag,
						range: start,
						..
					} = &out[index]
					&& tag == name
				{
					event = BlockEvent::Text {
						range: start.start..range.end,
					};
					out.truncate(index);
				} else {
					open.clear();
				}
			}
			BlockEvent::Text { .. } => {}
			_ => open.clear(),
		}
		if let BlockEvent::Text { range } = &event
			&& let Some(BlockEvent::Text { range: last }) = out.last_mut()
		{
			last.end = range.end;
		} else {
			out.push(event);
		}
	}
	out
}

fn consume_summary_close(
	source: &str,
	tags: &mut impl Iterator<Item = (usize, usize)>,
) -> Option<(usize, usize)> {
	for (start, len) in tags.by_ref() {
		if let Some((name, _, closing)) = tag_parts(&source[start..start + len])
			&& closing
			&& name == "summary"
		{
			return Some((start, len));
		}
	}
	None
}

/// Whether `source` leaves a supported block container open. `<details>`
/// and the transparent grouping tags both span ordinary Markdown blocks,
/// so a prefix that cuts one open cannot be parsed on its own.
pub(crate) fn has_open_container(source: &str) -> bool {
	let mut open: HashMap<String, u32> = HashMap::new();
	for (start, len) in tags(source) {
		let Some((name, attrs, closing)) =
			tag_parts(&source[start..start + len])
		else {
			continue;
		};
		if self_closing(&name, attrs)
			|| name != "details" && !TRANSPARENT_TAGS.contains(&name.as_str())
		{
			continue;
		}
		let depth = open.entry(name).or_insert(0);
		*depth = if closing {
			depth.saturating_sub(1)
		} else {
			depth.saturating_add(1)
		};
	}
	open.values().any(|depth| *depth > 0)
}

fn tag_name(body: &str) -> &str {
	if !body.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) {
		return "";
	}
	let end = body
		.find(|c: char| c.is_whitespace() || c == '/' || c == '>')
		.unwrap_or(body.len());
	&body[..end]
}

pub(crate) fn tag_anchors(tag: &HtmlTag) -> impl Iterator<Item = String> + '_ {
	[
		tag.attr("id"),
		(tag.name() == "a").then(|| tag.attr("name")).flatten(),
	]
	.into_iter()
	.flatten()
	.filter(|a| !tag.closing() && !a.is_empty())
	.map(str::to_owned)
}

pub(crate) fn anchors(fragment: &str) -> Vec<String> {
	tokenize_tag(fragment)
		.iter()
		.flat_map(tag_anchors)
		.collect()
}

/// Start offsets of every HTML `<a>` token, in tokenizer order.
#[cfg_attr(
	any(),
	markview::allow_complexity(
		reason = "Keep HTML5 foreign-content and raw-text scanning in one ordered pass."
	)
)]
pub(crate) fn link_origins(source: &str) -> Vec<usize> {
	let mut out = Vec::new();
	let mut foreign = Vec::new();
	let mut at = 0;
	while at < source.len() {
		let Some(open) = source[at..].find('<').map(|i| at + i) else {
			break;
		};
		let rest = &source[open..];
		let non_element = if foreign.is_empty() {
			body_non_element_len(rest)
		} else {
			non_element_len(rest)
		};
		if let Some(len) = non_element {
			at = open + len;
			continue;
		}
		let Some(len) = tag_len(rest) else {
			at = open + 1;
			continue;
		};
		let end = open + len;
		let Some((name, attrs, closing)) = tag_parts(&rest[..len]) else {
			at = end;
			continue;
		};
		if !foreign.is_empty() {
			if closing {
				if matches!(name.as_str(), "br" | "p") {
					foreign.clear();
					at = end;
					continue;
				}
				if let Some(index) =
					foreign.iter().rposition(|tag| tag == &name)
				{
					foreign.truncate(index);
				}
				at = end;
				continue;
			}
			let breakout = if name == "font" {
				tokenize_tag(&rest[..len]).is_some_and(|tag| {
					tag.attr("color").is_some()
						|| tag.attr("face").is_some()
						|| tag.attr("size").is_some()
				})
			} else {
				breaks_foreign(&name)
			};
			if breakout {
				foreign.clear();
			} else {
				if !self_closing(&name, attrs)
					&& (name == "svg" || name == "math")
				{
					foreign.push(name);
				}
				at = end;
				continue;
			}
		}
		if !closing {
			if name == "a" {
				out.push(open);
			}
			if matches!(
				name.as_str(),
				"script"
					| "style"
					| "textarea"
					| "title"
					| "xmp"
					| "iframe"
					| "noembed"
					| "noframes"
			) {
				at = raw_element_end(source, end, &name);
				continue;
			}
			if !self_closing(&name, attrs) && (name == "svg" || name == "math")
			{
				foreign.push(name);
			}
		}
		at = end;
	}
	out
}

fn breaks_foreign(name: &str) -> bool {
	matches!(
		name,
		"b" | "big"
			| "blockquote"
			| "body"
			| "br"
			| "center"
			| "code"
			| "dd"
			| "div"
			| "dl"
			| "dt"
			| "em"
			| "embed"
			| "h1"
			| "h2"
			| "h3"
			| "h4"
			| "h5"
			| "h6"
			| "head"
			| "hr"
			| "i"
			| "img"
			| "li"
			| "listing"
			| "menu"
			| "meta"
			| "nobr"
			| "ol"
			| "p"
			| "pre"
			| "ruby"
			| "s"
			| "small"
			| "span"
			| "strong"
			| "strike"
			| "sub"
			| "sup"
			| "table"
			| "tt"
			| "u"
			| "ul"
			| "var"
	)
}

fn raw_element_end(source: &str, at: usize, name: &str) -> usize {
	if name == "script" {
		return script_element_end(source, at);
	}
	let mut at = at;
	while let Some(found) = source[at..].find("</") {
		let found = at + found;
		let rest = &source[found..];
		if let Some(len) = tag_len(rest)
			&& let Some((tag, _, true)) = tag_parts(&rest[..len])
			&& tag == name
		{
			return found + len;
		}
		at = found + 2;
	}
	source.len()
}

fn tag_delimiter(bytes: &[u8], at: usize) -> bool {
	bytes.get(at).is_some_and(|b| {
		matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c | b'/' | b'>')
	})
}

fn tag_end_at(source: &str, start: usize) -> usize {
	let rest = &source[start..];
	tag_len(rest).map_or(source.len(), |len| start + len)
}

/// Find the real `</script>` token, honoring HTML5 script-data escaping.
#[cfg_attr(
	any(),
	markview::allow_complexity(
		reason = "Keep the HTML5 script-data state machine in one bounded scanner."
	)
)]
pub(crate) fn script_element_end(source: &str, mut at: usize) -> usize {
	enum State {
		Data,
		Escaped,
		DoubleEscaped,
	}
	let bytes = source.as_bytes();
	let mut state = State::Data;
	loop {
		if at >= source.len() {
			return source.len();
		}
		match state {
			State::Data => {
				let Some(found) = source[at..].find('<') else {
					return source.len();
				};
				let open = at + found;
				let rest = &source[open..];
				if rest.starts_with("<!--") {
					state = State::Escaped;
					at = open + 4;
					continue;
				}
				if starts_with_ci(rest, "</script")
					&& tag_delimiter(bytes, open + 8)
				{
					return tag_end_at(source, open);
				}
				at = open + 1;
			}
			State::Escaped => {
				let Some(found) = source[at..].find(['<', '-']) else {
					return source.len();
				};
				let pos = at + found;
				let rest = &source[pos..];
				if rest.starts_with("-->") {
					state = State::Data;
					at = pos + 3;
					continue;
				}
				if rest.starts_with('<') {
					if starts_with_ci(rest, "</script")
						&& tag_delimiter(bytes, pos + 8)
					{
						return tag_end_at(source, pos);
					}
					if starts_with_ci(rest, "<script")
						&& tag_delimiter(bytes, pos + 7)
					{
						state = State::DoubleEscaped;
						at = tag_end_at(source, pos);
						continue;
					}
				}
				at = pos + 1;
			}
			State::DoubleEscaped => {
				let Some(found) = source[at..].find(['<', '-']) else {
					return source.len();
				};
				let pos = at + found;
				let rest = &source[pos..];
				if rest.starts_with("-->") {
					state = State::Data;
					at = pos + 3;
					continue;
				}
				if rest.starts_with('<')
					&& starts_with_ci(rest, "</script")
					&& tag_delimiter(bytes, pos + 8)
				{
					state = State::Escaped;
					at = tag_end_at(source, pos);
					continue;
				}
				at = pos + 1;
			}
		}
	}
}

fn starts_with_ci(source: &str, needle: &str) -> bool {
	source
		.as_bytes()
		.get(..needle.len())
		.is_some_and(|bytes| bytes.eq_ignore_ascii_case(needle.as_bytes()))
}

/// Targets in raw HTML, excluding comments and opaque element contents.
pub(crate) fn block_anchors(source: &str) -> Vec<String> {
	block_anchors_from(source, 0)
}

pub(crate) fn block_anchors_from(source: &str, from: usize) -> Vec<String> {
	let mut out = Vec::new();
	let mut at = from.min(source.len());
	while let Some(open) = source[at..].find('<').map(|i| at + i) {
		let rest = &source[open..];
		if let Some(len) = body_non_element_len(rest) {
			at = open + len;
			continue;
		}
		let Some(len) = tag_len(rest) else {
			at = open + 1;
			continue;
		};
		if open >= from {
			out.extend(anchors(&rest[..len]));
		}
		at = open + len;
		if let Some((name, attrs, false)) = tag_parts(&rest[..len])
			&& !self_closing(&name, attrs)
			&& let Some(end) = skipped_content(source, at, &name)
		{
			at = end;
		}
	}
	out
}

pub(crate) fn enclosed_end(
	source: &str,
	start: usize,
	name: &str,
) -> Option<usize> {
	let mut depth = 1usize;
	let mut at = start;
	while depth > 0 {
		let open = source[at..].find('<')? + at;
		let rest = &source[open..];
		if let Some(len) = non_element_len(rest) {
			at = open + len;
			continue;
		}
		let Some(len) = tag_len(rest) else {
			at = open + 1;
			continue;
		};
		let end = open + len;
		if let Some((tag, attrs, closing)) = tag_parts(&source[open..end])
			&& tag == name
			&& !self_closing(&tag, attrs)
		{
			if closing {
				depth -= 1;
			} else {
				depth += 1;
			}
		}
		at = end;
	}
	Some(at)
}

pub(crate) fn svg_opener(source: &str) -> Option<(usize, bool)> {
	if !source.starts_with('<') {
		return None;
	}
	let first = tag_len(source)?;
	let (name, attrs, closing) = tag_parts(&source[..first])?;
	if name != "svg" || closing {
		return None;
	}
	Some((first, attrs.trim_end().ends_with('/')))
}

pub(crate) fn svg_len(source: &str) -> Option<usize> {
	let (first, closed) = svg_opener(source)?;
	if closed {
		return Some(first);
	}
	enclosed_end(source, first, "svg")
}

pub(crate) fn svg(source: &str) -> Option<(usize, crate::image::ImageSpec)> {
	let end = svg_len(source)?;
	let first = tag_len(source)?;
	let tag = tokenize_tag(&source[..first])?;
	let mut xml = source[..end].to_string();
	if tag.attr("xmlns").is_none() {
		xml.insert_str(4, " xmlns=\"http://www.w3.org/2000/svg\"");
	}
	Some((
		end,
		crate::image::ImageSpec {
			source: crate::image::ImageSource::Resource(
				crate::image::ResourceRef::document(format!(
					"data:image/svg+xml,{}",
					percent_encoding::utf8_percent_encode(
						&xml,
						percent_encoding::NON_ALPHANUMERIC
					)
				)),
			),
			alt: String::new(),
			title: String::new(),
			width: tag.attr("width").and_then(|v| v.parse().ok()),
			height: tag.attr("height").and_then(|v| v.parse().ok()),
		},
	))
}

/// Byte length of a `<...>` candidate, honoring HTML attribute quoting.
#[cfg_attr(
	any(),
	markview::allow_complexity(
		reason = "Keep HTML attribute quoting rules in one linear tag scanner."
	)
)]
pub(crate) fn tag_len(source: &str) -> Option<usize> {
	let bytes = source.as_bytes();
	let second = *bytes.get(1)?;
	if !(second.is_ascii_alphabetic()
		|| second == b'/'
		|| second == b'!'
		|| second == b'?')
	{
		return None;
	}
	let whitespace = |b: u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c);
	if second == b'!' || second == b'?' {
		return source.find('>').map(|at| at + 1);
	}
	let mut at = 1usize;
	while at < bytes.len()
		&& !whitespace(bytes[at])
		&& !matches!(bytes[at], b'/' | b'>')
	{
		at += 1;
	}
	loop {
		while at < bytes.len() && (whitespace(bytes[at]) || bytes[at] == b'/') {
			at += 1;
		}
		if at >= bytes.len() {
			return None;
		}
		match bytes[at] {
			b'>' => return Some(at + 1),
			b'<' => return None,
			_ => {}
		}
		while at < bytes.len()
			&& !whitespace(bytes[at])
			&& !matches!(bytes[at], b'=' | b'>' | b'/' | b'<')
		{
			at += 1;
		}
		while at < bytes.len() && whitespace(bytes[at]) {
			at += 1;
		}
		if at < bytes.len() && bytes[at] == b'=' {
			at += 1;
			while at < bytes.len() && whitespace(bytes[at]) {
				at += 1;
			}
			if at >= bytes.len() {
				return None;
			}
			if matches!(bytes[at], b'"' | b'\'') {
				let quote = bytes[at];
				at += 1;
				while at < bytes.len() && bytes[at] != quote {
					at += 1;
				}
				if at >= bytes.len() {
					return None;
				}
				at += 1;
			} else {
				while at < bytes.len()
					&& !whitespace(bytes[at])
					&& bytes[at] != b'>'
				{
					at += 1;
				}
			}
		}
	}
}

#[cfg(test)]
mod tests;
