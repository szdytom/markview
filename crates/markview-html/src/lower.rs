//! Direct DOM-to-document lowering.
use crate::{Error, Limits, tag::is_skipped_inline};
use dom_query::{NodeId, NodeRef};
use markview_document::{
	Anchors, Block, BlockId, BlockKind, CellAlign, CellKind, DefinitionItem,
	ImageSpec, Inline, InlineKind, LineBreak, Link, ListItem, RichText, Table,
	TableCell, TableColumn, TableGroup, TableGroupKind, TableRow, TextStyle,
	image, plain_text,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The enclosing document owns block and link identities.
pub trait Host {
	/// Markdown can continue an opaque region across fragment boundaries.
	fn accepts_anchors(&self) -> bool {
		true
	}
	fn block(&mut self, anchors: Vec<String>, kind: BlockKind) -> Block;
	fn link(&mut self, url: Arc<str>) -> Link;
	/// Assign one link to a source token, when the front end has token ids.
	fn link_at(&mut self, url: Arc<str>, _origin: usize) -> Link {
		self.link(url)
	}
}

pub struct Output {
	pub blocks: Vec<Block>,
	pub diagnostics: Vec<String>,
	pub title_heading: bool,
}

/// Only an extracted article has a base URL and a synthetic title.
#[derive(Clone, Copy)]
pub enum Context<'a> {
	Fragment,
	Article {
		resolve: &'a dyn Fn(&str) -> Option<String>,
	},
}

impl Context<'_> {
	fn is_fragment(self) -> bool {
		matches!(self, Self::Fragment)
	}
}

pub fn lower_dom(
	root: NodeRef<'_>,
	context: Context<'_>,
	profile: Limits,
	host: &mut dyn Host,
) -> Result<Output, Error> {
	Lower {
		root,
		context,
		profile,
		host,
		anchors: Anchors::default(),
		explicit_ids: HashSet::new(),
		block_wrappers: HashSet::new(),
		fragment_links: HashMap::new(),
		addresses: HashSet::new(),
		inherited: RunStyle::default(),
		title_block: None,
		blocks: 0,
		text_bytes: 0,
		table_rows: 0,
		table_cells: 0,
		diagnostics: Vec::new(),
	}
	.run()
}

struct Lower<'a, 'h> {
	root: NodeRef<'a>,
	context: Context<'h>,
	profile: Limits,
	host: &'h mut dyn Host,
	anchors: Anchors,
	explicit_ids: HashSet<String>,
	block_wrappers: HashSet<NodeId>,
	fragment_links: HashMap<NodeId, Link>,
	addresses: HashSet<Arc<str>>,

	/// The run state an enclosing inline wrapper passes to deferred blocks.
	inherited: RunStyle,
	title_block: Option<BlockId>,
	blocks: usize,
	text_bytes: usize,
	table_rows: usize,
	table_cells: usize,
	diagnostics: Vec<String>,
}

impl<'a> Lower<'a, '_> {
	fn run(mut self) -> Result<Output, Error> {
		let root = self.root;
		let mut origins = HashMap::new();
		// Atomic contents cannot claim document link occurrences.
		for node in crate::elements(
			root,
			&["math", "pre", "svg", "script", "style", "textarea", "title"],
			|node| {
				presentation_only(node) || is_skipped_inline(&local_name(node))
			},
		) {
			if is_block_element(&local_name(&node)) {
				for ancestor in node.ancestors_it(None) {
					if !self.block_wrappers.insert(ancestor.id) {
						break;
					}
				}
			}
			// Assign Markdown source occurrences before reordering table groups.
			if self.context.is_fragment()
				&& is_name(&node, "a")
				&& let Some(url) =
					node.attr("href").and_then(|href| self.link_url(&href))
			{
				let link = if let Some(origin) = node.attr(crate::tag::ORIGIN) {
					let ordinal = origin.parse::<usize>().ok();
					let origin = origin.to_string();
					node.remove_attr(crate::tag::ORIGIN);
					origins
						.entry(origin)
						.or_insert_with(|| self.link_at(url, ordinal))
						.clone()
				} else {
					self.link(url)
				};
				self.fragment_links.insert(node.id, link);
			}
			if let Some(id) = node.attr("id") {
				let id = id.to_string();
				if !id.trim().is_empty() {
					self.explicit_ids.insert(id.clone());
					self.anchors.reserve(id);
				}
			}
		}
		let mut blocks = Vec::new();
		self.blocks(&root, 0, &mut blocks)?;
		// Only a leading title heading replaces the synthetic document title;
		// a marked heading after any body block is content.
		let title_heading = self.title_block.is_some_and(|id| {
			blocks.first().is_some_and(|block| block.id() == id)
		});
		Ok(Output {
			blocks,
			title_heading,
			diagnostics: self.diagnostics,
		})
	}
	fn make(
		&mut self,
		anchors: Vec<String>,
		kind: BlockKind,
	) -> Result<Block, Error> {
		self.blocks += 1;
		if self.blocks > self.profile.max_blocks {
			return Err(Error::TooManyBlocks {
				blocks: self.blocks,
				limit: self.profile.max_blocks,
			});
		}
		Ok(self.host.block(anchors, kind))
	}

	fn count_text(&mut self, text: &str) -> Result<(), Error> {
		self.text_bytes = self.text_bytes.saturating_add(text.len());
		if self.text_bytes > self.profile.max_text_bytes {
			return Err(Error::TooManyText {
				bytes: self.text_bytes,
				limit: self.profile.max_text_bytes,
			});
		}
		Ok(())
	}

	fn blocks(
		&mut self,
		parent: &NodeRef<'a>,
		depth: usize,
		out: &mut Vec<Block>,
	) -> Result<(), Error> {
		if depth > self.profile.max_semantic_depth {
			return Err(Error::DepthExceeded);
		}
		if presentation_only(parent) {
			return Ok(());
		}
		let style = self.inherited.clone();
		let mut pending = RichText::new();
		for child in parent.children_it(false) {
			if child.is_text() {
				let text = child.text().to_string();
				self.append_text(&mut pending, &text, &style)?;
				continue;
			}
			if !child.is_element() {
				continue;
			}
			let name = local_name(&child);
			if self.is_block(&child, &name) {
				self.flush(&mut pending, out)?;
				self.lower_block(&child, &name, depth, out)?;
			} else {
				self.inline_element(
					&child,
					&name,
					&style,
					&mut pending,
					depth,
				)?;
			}
		}
		self.flush(&mut pending, out)
	}

	fn flush(
		&mut self,
		pending: &mut RichText,
		out: &mut Vec<Block>,
	) -> Result<(), Error> {
		if pending.is_empty() {
			return Ok(());
		}
		let text = trim_rich(std::mem::take(pending));
		if !text.is_empty() {
			let block = self.make(Vec::new(), BlockKind::Paragraph(text))?;
			out.push(block);
		}
		Ok(())
	}

	#[cfg_attr(
		any(),
		markview::allow_complexity(
			reason = "Keep the exhaustive HTML block dispatch in one ordered walk; each element owns its semantic lowering."
		)
	)]
	fn lower_block(
		&mut self,
		node: &NodeRef<'a>,
		name: &str,
		depth: usize,
		out: &mut Vec<Block>,
	) -> Result<(), Error> {
		if depth > self.profile.max_semantic_depth {
			return Err(Error::DepthExceeded);
		}
		if presentation_only(node) {
			return Ok(());
		}
		let style = self.inherited.clone();
		let explicit = self.block_anchor(node);
		if !style.code
			&& let Some(kind) = self.block_math(node, name)
		{
			out.push(self.make(explicit.into_iter().collect(), kind)?);
			return Ok(());
		}
		if matches!(name, "h1" | "h2" | "h3" | "h4" | "h5" | "h6") {
			return self.heading(node, name, explicit, depth, out);
		}
		let mut anchors: Vec<_> = explicit.into_iter().collect();
		let kind =
			match name {
				"p" => {
					let text = self.inlines(node, &style, depth + 1)?;
					BlockKind::Paragraph(trim_rich(text))
				}
				"hr" => BlockKind::Rule,
				"pre" => self.code_block(node)?,
				"blockquote" => {
					let mut blocks = Vec::new();
					self.blocks(node, depth + 1, &mut blocks)?;
					BlockKind::Quote {
						callout: None,
						blocks,
					}
				}
				"ul" | "ol" => {
					self.list(node, name == "ol", depth, &mut anchors)?
				}
				"table" => self.table(node, depth, &mut anchors)?,
				"dl" => self.definition_list(node, depth, &mut anchors)?,
				"details" => self.details(node, depth, &mut anchors)?,
				"figure" => self.figure(node, depth, &mut anchors)?,
				_ => {
					// Transparent containers keep the blocks of their children.
					let start = out.len();
					let link = self.element_link(node, name);
					let outer = self.inherited.visual.clone();
					crate::apply_style(name, &mut self.inherited.visual);
					self.blocks(node, depth + 1, out)?;
					self.inherited.visual = outer;
					if let Some(link) = link {
						for block in &mut out[start..] {
							apply_link(block, &link);
						}
					}
					anchors.extend(self.legacy_anchor(node));
					if !anchors.is_empty() {
						if let Some(first) = out.get_mut(start) {
							for id in anchors {
								first.add_anchor(id);
							}
						} else {
							out.push(self.make(
								anchors,
								BlockKind::Paragraph(Vec::new()),
							)?);
						}
					}
					return Ok(());
				}
			};
		let block = self.make(anchors, kind)?;
		out.push(block);
		Ok(())
	}

	fn block_math(
		&mut self,
		node: &NodeRef<'_>,
		name: &str,
	) -> Option<BlockKind> {
		if !is_math_source(node) {
			return None;
		}
		let kind = if let Some((latex, display)) = math_from(node, name) {
			InlineKind::Math { latex, display }
		} else {
			let fallback = visible_text(node);
			if fallback.trim().is_empty() {
				return None;
			}
			self.diagnostics
				.push("MathML without TeX annotation kept as text".into());
			InlineKind::Text(fallback)
		};
		Some(BlockKind::Paragraph(vec![Inline {
			link: self.inherited.link.clone(),
			kind,
			style: self.inherited.visual.clone(),
		}]))
	}

	/// Lowers a heading, keeping any block content nested inside it (a
	/// malformed page can leave a heading open over the rest of the article)
	/// as blocks after the heading instead of flattening it into the text.
	fn heading(
		&mut self,
		node: &NodeRef<'a>,
		name: &str,
		explicit: Option<String>,
		depth: usize,
		out: &mut Vec<Block>,
	) -> Result<(), Error> {
		let title = node.attr("data-mv-title").is_some();
		let level = if title {
			1
		} else {
			name[1..].parse::<u8>().expect("hN")
		};
		let (text, nested) = self.heading_parts(node, depth)?;
		let text = trim_rich(text);
		// Markdown assigns slugs after merging all fragments. Its explicit
		// HTML targets must survive that pass as block anchors.
		let (anchors, anchor) = if self.context.is_fragment() {
			(explicit.into_iter().collect::<Vec<_>>(), String::new())
		} else {
			(
				vec![],
				explicit
					.unwrap_or_else(|| self.anchors.unique(&plain_text(&text))),
			)
		};
		if self.context.is_fragment()
			&& text.iter().all(|i| matches!(i.kind, InlineKind::Anchor(_)))
		{
			if !anchors.is_empty() || !text.is_empty() {
				out.push(self.make(anchors, BlockKind::Paragraph(text))?);
			}
		} else {
			let block = self.make(
				anchors,
				BlockKind::Heading {
					level,
					text,
					anchor,
				},
			)?;
			if title && self.title_block.is_none() {
				self.title_block = Some(block.id());
			}
			out.push(block);
		}
		for (child, style) in nested {
			// The wrapper's link and style enclose the deferred blocks too.
			let outer = std::mem::replace(&mut self.inherited, style);
			let child_name = local_name(&child);
			let result = self.lower_block(&child, &child_name, depth + 1, out);
			self.inherited = outer;
			result?;
		}
		Ok(())
	}

	/// Splits a heading's children into its inline text and the block
	/// elements nested inside it.
	fn heading_parts(
		&mut self,
		node: &NodeRef<'a>,
		depth: usize,
	) -> Result<(RichText, Vec<(NodeRef<'a>, RunStyle)>), Error> {
		let mut text = RichText::new();
		let mut nested = Vec::new();
		let style = self.inherited.clone();
		self.heading_children(node, &style, depth, &mut text, &mut nested)?;
		Ok((text, nested))
	}

	/// Walks one heading level: inline content joins the heading text, with
	/// the style of any enclosing inline wrapper, and block children become
	/// blocks after the heading.
	fn heading_children(
		&mut self,
		node: &NodeRef<'a>,
		style: &RunStyle,
		depth: usize,
		text: &mut RichText,
		nested: &mut Vec<(NodeRef<'a>, RunStyle)>,
	) -> Result<(), Error> {
		if depth > self.profile.max_semantic_depth {
			return Err(Error::DepthExceeded);
		}
		for child in node.children_it(false) {
			if child.is_text() {
				self.append_text(text, child.text().as_ref(), style)?;
			} else if child.is_element() {
				if presentation_only(&child) {
					continue;
				}
				let name = local_name(&child);
				if is_block_element(&name) {
					nested.push((child, style.clone()));
				} else if self.is_block(&child, &name) {
					// A mixed inline wrapper: its text is the heading's,
					// its blocks belong to the body.
					self.inline_anchor(&child, text, style);
					let style = self.run_style(&child, &name, style);
					self.heading_children(
						&child,
						&style,
						depth + 1,
						text,
						nested,
					)?;
				} else {
					self.inline_element(&child, &name, style, text, depth + 1)?;
				}
			}
		}
		Ok(())
	}

	/// Records an inline element's `id` as an invisible fragment target.
	fn inline_anchor(
		&mut self,
		node: &NodeRef<'a>,
		out: &mut RichText,
		style: &RunStyle,
	) {
		if let Some(name) = self.legacy_anchor(node) {
			self.append_inline(out, InlineKind::Anchor(name), style);
		}
		let Some(id) = node.attr("id") else {
			return;
		};
		let id = id.to_string();
		if id.trim().is_empty() || !self.host.accepts_anchors() {
			return;
		}
		if self.explicit_ids.remove(&id) {
			self.append_inline(out, InlineKind::Anchor(id), style);
		} else if !self.anchors.contains(&id) {
			self.anchors.reserve(id.clone());
			self.append_inline(out, InlineKind::Anchor(id), style);
		}
	}

	/// The run state an inline element passes to its children.
	fn run_style(
		&mut self,
		node: &NodeRef<'a>,
		name: &str,
		style: &RunStyle,
	) -> RunStyle {
		let mut style = style.clone();
		crate::apply_style(name, &mut style.visual);
		if let Some(link) = self.element_link(node, name) {
			style.link = Some(link);
		}
		style
	}

	fn element_link(&mut self, node: &NodeRef<'_>, name: &str) -> Option<Link> {
		if name != "a" {
			return None;
		}
		if self.context.is_fragment() {
			return self.fragment_links.remove(&node.id);
		}
		let url = self.link_url(&node.attr("href")?)?;
		Some(self.link(url))
	}

	// HTML5 can reconstruct the same formatting element many times.
	fn link(&mut self, url: String) -> Link {
		self.link_at(url, None)
	}

	fn link_at(&mut self, url: String, origin: Option<usize>) -> Link {
		let address = if let Some(address) = self.addresses.get(url.as_str()) {
			address.clone()
		} else {
			let address: Arc<str> = url.into();
			self.addresses.insert(address.clone());
			address
		};
		match origin {
			Some(origin) => self.host.link_at(address, origin),
			None => self.host.link(address),
		}
	}

	fn is_block(&self, node: &NodeRef<'_>, name: &str) -> bool {
		is_block_element(name)
			|| (self.block_wrappers.contains(&node.id)
				&& !delegated_inline(node, name))
	}

	fn legacy_anchor(&mut self, node: &NodeRef<'_>) -> Option<String> {
		if !self.context.is_fragment()
			|| !self.host.accepts_anchors()
			|| !is_name(node, "a")
			|| presentation_only(node)
		{
			return None;
		}
		let name = node.attr("name")?;
		if name.is_empty() || self.anchors.contains(&name) {
			return None;
		}
		self.anchors.reserve(name.to_string());
		Some(name.to_string())
	}

	fn block_anchor(&mut self, node: &NodeRef<'a>) -> Option<String> {
		if presentation_only(node) {
			return None;
		}
		let id = node.attr("id")?.to_string();
		if id.trim().is_empty() || !self.host.accepts_anchors() {
			return None;
		}
		if self.explicit_ids.remove(&id) {
			return Some(id);
		}
		if self.anchors.contains(&id) {
			self.diagnostics.push(format!("duplicate HTML id: {id}"));
			return None;
		}
		self.anchors.reserve(id.clone());
		Some(id)
	}

	fn code_block(&mut self, node: &NodeRef<'a>) -> Result<BlockKind, Error> {
		let text = visible_text(node);
		self.count_text(&text)?;
		let code = node
			.children_it(false)
			.find(|child| child.is_element() && is_name(child, "code"))
			.unwrap_or(*node);
		let language = code_language(&code)
			.or_else(|| code_language(node))
			.or_else(|| crate::language::shebang(&text).map(str::to_owned))
			.unwrap_or_default();
		// A code wrapper makes its content literal, including a Mermaid block.
		if language == "mermaid" && !self.inherited.code {
			let style = self.inherited.clone();
			return Ok(BlockKind::Paragraph(vec![Inline {
				link: style.link,
				kind: InlineKind::Image(Box::new(ImageSpec {
					source: image::ImageSource::Diagram(image::Diagram {
						language: "mermaid".into(),
						source: text,
					}),
					alt: String::new(),
					title: String::new(),
					width: None,
					height: None,
				})),
				style: style.visual,
			}]));
		}
		Ok(BlockKind::Code { language, text })
	}

	fn list(
		&mut self,
		node: &NodeRef<'a>,
		ordered: bool,
		depth: usize,
		anchors: &mut Vec<String>,
	) -> Result<BlockKind, Error> {
		let explicit_start: Option<isize> =
			node.attr("start").and_then(|value| value.parse().ok());
		let reversed = ordered && node.attr("reversed").is_some();
		let mut loose = false;
		let mut targets = Vec::new();
		let mut items = Vec::new();
		for child in crate::elements(
			*node,
			&[
				"li", "ul", "ol", "script", "style", "template", "svg", "math",
			],
			|node| {
				let name = local_name(node);
				presentation_only(node)
					|| name == "script"
					|| is_skipped_inline(&name)
			},
		) {
			if !is_name(&child, "li") {
				targets.extend(self.block_anchor(&child));
				targets.extend(self.legacy_anchor(&child));
				continue;
			}
			loose |= child.children_it(false).any(|nested| {
				is_name(&nested, "p")
					|| is_name(&nested, "div")
					|| is_name(&nested, "blockquote")
			});
			let item_anchor = self.block_anchor(&child);
			let number =
				child.attr("value").and_then(|value| value.parse().ok());
			// Readability removes `input` elements, so the state has to be on
			// the item already; see `preserve_checkbox`.
			let checked = child
				.attr("data-mv-checked")
				.map(|value| value.as_ref() != "0");
			let mut blocks = Vec::new();
			self.blocks(&child, depth + 1, &mut blocks)?;
			if blocks.is_empty() {
				blocks.push(
					self.make(Vec::new(), BlockKind::Paragraph(Vec::new()))?,
				);
			}
			for anchor in targets.drain(..).chain(item_anchor) {
				blocks[0].add_anchor(anchor);
			}
			items.push(ListItem {
				checked,
				number,
				blocks,
			});
		}
		anchors.extend(targets);
		let start = if ordered {
			Some(explicit_start.unwrap_or(if reversed {
				items.len() as isize
			} else {
				1
			}))
		} else {
			None
		};
		Ok(BlockKind::List {
			start,
			reversed,
			tight: !loose,
			items,
		})
	}

	fn details(
		&mut self,
		node: &NodeRef<'a>,
		depth: usize,
		anchors: &mut Vec<String>,
	) -> Result<BlockKind, Error> {
		let open = node.attr("open").is_some();
		let style = self.inherited.clone();
		let mut summary = None;
		let mut blocks = Vec::new();
		let mut pending = RichText::new();
		for child in node.children_it(false) {
			if summary.is_none()
				&& child.is_element()
				&& is_name(&child, "summary")
			{
				anchors.extend(self.block_anchor(&child));
				self.flush(&mut pending, &mut blocks)?;
				summary = Some(trim_rich(self.summary_inlines(
					&child,
					&style,
					depth + 1,
				)?));
			} else if child.is_text() {
				self.append_text(&mut pending, child.text().as_ref(), &style)?;
			} else if child.is_element() {
				let name = local_name(&child);
				if self.is_block(&child, &name) {
					self.flush(&mut pending, &mut blocks)?;
					self.lower_block(&child, &name, depth + 1, &mut blocks)?;
				} else {
					self.inline_element(
						&child,
						&name,
						&style,
						&mut pending,
						depth + 1,
					)?;
				}
			}
		}
		self.flush(&mut pending, &mut blocks)?;
		Ok(BlockKind::Details {
			default_open: open,
			summary: summary.unwrap_or_default(),
			blocks,
		})
	}

	fn figure(
		&mut self,
		node: &NodeRef<'a>,
		depth: usize,
		anchors: &mut Vec<String>,
	) -> Result<BlockKind, Error> {
		let style = self.inherited.clone();
		let mut blocks = Vec::new();
		let mut caption = None;
		let mut pending = RichText::new();
		for child in node.children_it(false) {
			if child.is_element() && is_name(&child, "figcaption") {
				anchors.extend(self.block_anchor(&child));
				self.flush(&mut pending, &mut blocks)?;
				let text =
					trim_rich(self.inlines(&child, &style, depth + 1)?);
				caption = (!text.is_empty()).then_some(text);
			} else if child.is_text() {
				self.append_text(&mut pending, child.text().as_ref(), &style)?;
			} else if child.is_element() {
				let name = local_name(&child);
				if self.is_block(&child, &name) {
					self.flush(&mut pending, &mut blocks)?;
					self.lower_block(&child, &name, depth + 1, &mut blocks)?;
				} else {
					self.inline_element(
						&child,
						&name,
						&style,
						&mut pending,
						depth + 1,
					)?;
				}
			}
		}
		self.flush(&mut pending, &mut blocks)?;
		Ok(BlockKind::Figure { blocks, caption })
	}

	fn definition_list(
		&mut self,
		node: &NodeRef<'a>,
		depth: usize,
		anchors: &mut Vec<String>,
	) -> Result<BlockKind, Error> {
		let mut items: Vec<DefinitionItem> = Vec::new();
		let mut targets = vec![];
		self.definition_entries(node, depth, &mut items, &mut targets)?;
		anchors.extend(targets);
		Ok(BlockKind::DefinitionList(items))
	}

	/// Collects `<dt>`/`<dd>` in document order, descending through wrappers.
	fn definition_entries(
		&mut self,
		node: &NodeRef<'a>,
		depth: usize,
		items: &mut Vec<DefinitionItem>,
		targets: &mut Vec<String>,
	) -> Result<(), Error> {
		if depth > self.profile.max_semantic_depth {
			return Err(Error::DepthExceeded);
		}
		for child in node.children_it(false) {
			if is_name(&child, "dt") {
				self.definition_term(&child, depth, items, targets)?;
			} else if is_name(&child, "dd") {
				self.definition_body(&child, depth, items, targets)?;
			} else if child.is_element() {
				// A wrapper owns its own visibility, like any other container.
				let name = local_name(&child);
				if presentation_only(&child)
					|| name == "script"
					|| is_skipped_inline(&name)
				{
					continue;
				}
				targets.extend(self.block_anchor(&child));
				targets.extend(self.legacy_anchor(&child));
				self.definition_entries(&child, depth + 1, items, targets)?;
			}
		}
		Ok(())
	}

	/// Appends one `<dt>` term, opening an item when the last one has a body.
	fn definition_term(
		&mut self,
		child: &NodeRef<'a>,
		depth: usize,
		items: &mut Vec<DefinitionItem>,
		targets: &mut Vec<String>,
	) -> Result<(), Error> {
		if presentation_only(child) {
			return Ok(());
		}
		targets.extend(self.block_anchor(child));
		let style = self.inherited.clone();
		let mut term = trim_rich(self.inlines(child, &style, depth + 1)?);
		term.splice(
			0..0,
			targets.drain(..).map(|anchor| Inline {
				link: style.link.clone(),
				kind: InlineKind::Anchor(anchor),
				style: style.visual.clone(),
			}),
		);
		match items.last_mut() {
			Some(item) if item.definitions.is_empty() => item.terms.push(term),
			_ => items.push(DefinitionItem {
				terms: vec![term],
				definitions: Vec::new(),
			}),
		}
		Ok(())
	}

	/// Appends one `<dd>` body to the open item, opening one when needed.
	fn definition_body(
		&mut self,
		child: &NodeRef<'a>,
		depth: usize,
		items: &mut Vec<DefinitionItem>,
		targets: &mut Vec<String>,
	) -> Result<(), Error> {
		if presentation_only(child) {
			return Ok(());
		}
		targets.extend(self.block_anchor(child));
		// A term may carry several definitions, so a second `<dd>` extends the
		// item that owns the term instead of opening a term-less one.
		if items.last().is_none_or(|item| item.terms.is_empty()) {
			items.push(DefinitionItem {
				terms: Vec::new(),
				definitions: Vec::new(),
			});
		}
		let mut blocks = Vec::new();
		self.blocks(child, depth + 1, &mut blocks)?;
		if !targets.is_empty() {
			if blocks.is_empty() {
				blocks.push(
					self.make(Vec::new(), BlockKind::Paragraph(Vec::new()))?,
				);
			}
			for anchor in targets.drain(..) {
				blocks[0].add_anchor(anchor);
			}
		}
		items
			.last_mut()
			.expect("a definition item")
			.definitions
			.push(blocks);
		Ok(())
	}

	#[cfg_attr(
		any(),
		markview::allow_complexity(
			reason = "Keep table grid construction, span clipping and cell lowering in one ordered pass."
		)
	)]
	fn table(
		&mut self,
		node: &NodeRef<'a>,
		depth: usize,
		anchors: &mut Vec<String>,
	) -> Result<BlockKind, Error> {
		let mut caption = None;
		let mut raw_groups: Vec<(TableGroupKind, Vec<NodeRef<'a>>)> =
			Vec::new();
		let style = self.inherited.clone();
		for child in node.children_it(false) {
			let name = local_name(&child);
			match name.as_str() {
				"caption" => {
					anchors.extend(self.block_anchor(&child));
					let text =
						trim_rich(self.inlines(&child, &style, depth + 1)?);
					caption = (!text.is_empty()).then_some(text);
				}
				"colgroup" => {
					if presentation_only(&child) {
						continue;
					}
					anchors.extend(self.block_anchor(&child));
					for col in
						child.children_it(false).filter(|c| is_name(c, "col"))
					{
						anchors.extend(self.block_anchor(&col));
					}
				}
				"thead" | "tbody" | "tfoot" => {
					if presentation_only(&child) {
						continue;
					}
					let kind = match name.as_str() {
						"thead" => TableGroupKind::Head,
						"tfoot" => TableGroupKind::Foot,
						_ => TableGroupKind::Body,
					};
					let rows: Vec<_> = child
						.children_it(false)
						.filter(|row| {
							row.is_element()
								&& is_name(row, "tr")
								&& !presentation_only(row)
						})
						.collect();
					if rows.is_empty() {
						anchors.extend(self.block_anchor(&child));
					}
					raw_groups.push((kind, rows));
				}
				"tr" => {
					if presentation_only(&child) {
						continue;
					}
					let kind = TableGroupKind::Body;
					match raw_groups.last_mut() {
						Some((kind, rows)) if *kind == TableGroupKind::Body => {
							rows.push(child)
						}
						_ => raw_groups.push((kind, vec![child])),
					}
				}
				_ => {}
			}
		}
		let total_rows: usize =
			raw_groups.iter().map(|(_, rows)| rows.len()).sum();
		self.table_rows = self.table_rows.saturating_add(total_rows);
		if self.table_rows > self.profile.max_table_rows {
			return Err(Error::TableTooLarge);
		}
		// HTML renders the head, then every body, then the foot, so the
		// emitted groups follow that order instead of source order.
		raw_groups.sort_by_key(|(kind, _)| match kind {
			TableGroupKind::Head => 0,
			TableGroupKind::Body => 1,
			TableGroupKind::Foot => 2,
		});
		let mut columns = 0usize;
		for (_, rows) in &raw_groups {
			let mut occupied = vec![Vec::<bool>::new(); rows.len()];
			for (row_index, row) in rows.iter().enumerate() {
				let mut col = 0usize;
				for cell in row.children_it(false) {
					if (!is_name(&cell, "td") && !is_name(&cell, "th"))
						|| presentation_only(&cell)
					{
						continue;
					}
					self.table_cells = self.table_cells.saturating_add(1);
					if self.table_cells > self.profile.max_table_cells {
						return Err(Error::TableTooLarge);
					}
					let colspan = span(&cell, "colspan", 1).max(1);
					let raw_rowspan = span_raw(&cell, "rowspan").unwrap_or(1);
					let rowspan = if raw_rowspan == 0 {
						rows.len() - row_index
					} else {
						raw_rowspan.min(rows.len() - row_index).max(1)
					};
					col.checked_add(colspan)
						.filter(|width| {
							*width <= self.profile.max_table_columns
						})
						.ok_or(Error::TableTooLarge)?;
					let Some((start, rowspan, colspan)) = fit_span(
						col,
						rowspan,
						colspan,
						self.profile.max_table_columns,
						|col, rowspan, colspan| {
							(row_index..row_index + rowspan).all(|r| {
								(col..col + colspan).all(|c| {
									!occupied[r]
										.get(c)
										.copied()
										.unwrap_or(false)
								})
							})
						},
					) else {
						return Err(Error::TableTooLarge);
					};
					let width = start + colspan;
					for row in occupied
						.iter_mut()
						.take(row_index + rowspan)
						.skip(row_index)
					{
						if row.len() < width {
							row.resize(width, false);
						}
						for slot in row.iter_mut().take(width).skip(start) {
							*slot = true;
						}
					}
					columns = columns.max(width);
					col = width;
				}
			}
		}
		if columns > self.profile.max_table_columns
			|| columns.saturating_mul(total_rows) > self.profile.max_table_cells
		{
			return Err(Error::TableTooLarge);
		}
		let mut groups = Vec::new();
		let mut column_aligns = vec![None::<CellAlign>; columns];
		let mut column_conflict = vec![false; columns];
		for (kind, rows) in raw_groups {
			let row_count = rows.len();
			let mut grid = vec![vec![None::<usize>; columns]; row_count];
			let mut placed: Vec<(usize, usize, usize, usize, usize)> =
				Vec::new();
			let mut placed_nodes: Vec<NodeRef<'a>> = Vec::new();
			for (row_index, row) in rows.iter().enumerate() {
				let mut col = 0usize;
				for cell in row.children_it(false) {
					let header = is_name(&cell, "th");
					if (!header && !is_name(&cell, "td"))
						|| presentation_only(&cell)
					{
						continue;
					}
					if col >= columns {
						break;
					}
					let colspan =
						span(&cell, "colspan", 1).min(columns - col).max(1);
					let raw_rowspan = span_raw(&cell, "rowspan").unwrap_or(1);
					let rowspan = if raw_rowspan == 0 {
						row_count - row_index
					} else {
						raw_rowspan.min(row_count - row_index).max(1)
					};
					let Some((start, rowspan, colspan)) = fit_span(
						col,
						rowspan,
						colspan,
						columns,
						|col, rowspan, colspan| {
							(row_index..row_index + rowspan).all(|r| {
								(col..col + colspan)
									.all(|c| grid[r][c].is_none())
							})
						},
					) else {
						break;
					};
					let id = placed.len();
					placed.push((row_index, start, rowspan, colspan, id));
					placed_nodes.push(cell);
					for row in grid
						.iter_mut()
						.take(row_index + rowspan)
						.skip(row_index)
					{
						for slot in
							row.iter_mut().take(start + colspan).skip(start)
						{
							*slot = Some(id);
						}
					}
					col = start + colspan;
				}
			}
			let mut by_row = vec![Vec::new(); row_count];
			for (index, cell) in placed.iter().enumerate() {
				by_row[cell.0].push(index);
			}
			let mut table_rows = Vec::new();
			let mut targets = Vec::new();
			if let Some(parent) = rows.first().and_then(NodeRef::parent)
				&& parent.id != node.id
			{
				targets.extend(self.block_anchor(&parent));
			}
			for (row, element) in by_row.iter().zip(rows) {
				targets.extend(self.block_anchor(&element));
				let mut cells = Vec::new();
				for &index in row {
					let (_start_row, start_col, rowspan, colspan, id) =
						placed[index];
					let node = placed_nodes[id];
					let cell_anchor = self.block_anchor(&node);
					let mut blocks = Vec::new();
					self.blocks(&node, depth + 2, &mut blocks)?;
					if blocks.is_empty() {
						blocks.push(self.make(
							Vec::new(),
							BlockKind::Paragraph(Vec::new()),
						)?);
					}
					for anchor in targets.drain(..).chain(cell_anchor) {
						blocks[0].add_anchor(anchor);
					}
					let align = cell_align(&node);
					if let Some(align) = align {
						for column in start_col..start_col + colspan {
							match column_aligns[column] {
								Some(known) if known != align => {
									column_conflict[column] = true;
								}
								None => column_aligns[column] = Some(align),
								_ => {}
							}
						}
					}
					cells.push(TableCell {
						kind: if is_name(&node, "th") {
							CellKind::Header
						} else {
							CellKind::Data
						},
						rowspan: rowspan as u32,
						colspan: colspan as u32,
						align,
						blocks,
					});
				}
				if cells.is_empty() {
					anchors.append(&mut targets);
					let had_cells = element.children_it(false).any(|cell| {
						is_name(&cell, "td") || is_name(&cell, "th")
					});
					if had_cells {
						continue;
					}
				}
				table_rows.push(TableRow { cells });
			}
			anchors.extend(targets);
			groups.push(TableGroup {
				kind,
				rows: table_rows,
			});
		}
		let columns = column_aligns
			.into_iter()
			.zip(column_conflict)
			.map(|(align, conflict)| TableColumn {
				align: if conflict { None } else { align },
			})
			.collect();
		Ok(BlockKind::Table(Table {
			caption,
			columns,
			groups,
		}))
	}

	/// Summary content may contain malformed flow blocks; separate them
	/// instead of concatenating adjacent text.
	#[cfg_attr(
		any(),
		markview::allow_complexity(
			reason = "Keep summary inline lowering and block-boundary separation in one traversal."
		)
	)]
	fn summary_inlines(
		&mut self,
		node: &NodeRef<'a>,
		style: &RunStyle,
		depth: usize,
	) -> Result<RichText, Error> {
		if depth > self.profile.max_semantic_depth {
			return Err(Error::DepthExceeded);
		}
		if presentation_only(node) {
			return Ok(RichText::new());
		}
		let mut out = RichText::new();
		for child in node.children_it(false) {
			if child.is_text() {
				self.append_text(&mut out, child.text().as_ref(), style)?;
			} else if child.is_element() {
				let name = local_name(&child);
				if presentation_only(&child) {
					continue;
				}
				if is_block_element(&name) {
					let inner = trim_rich(self.summary_inlines(
						&child,
						style,
						depth + 1,
					)?);
					if inner.is_empty() {
						continue;
					}
					if !out.is_empty() {
						self.append_text(&mut out, " ", style)?;
					}
					self.inline_anchor(&child, &mut out, style);
					out.extend(inner);
					self.append_text(&mut out, " ", style)?;
				} else if delegated_inline(&child, &name)
					|| matches!(name.as_str(), "br" | "img")
				{
					self.inline_element(
						&child,
						&name,
						style,
						&mut out,
						depth + 1,
					)?;
				} else {
					let inner_style = self.run_style(&child, &name, style);
					let inner =
						self.summary_inlines(&child, &inner_style, depth + 1)?;
					if contains_block(&child) {
						let inner = trim_rich(inner);
						if inner.is_empty() {
							continue;
						}
						if !out.is_empty() {
							self.append_text(&mut out, " ", style)?;
						}
						self.inline_anchor(&child, &mut out, style);
						out.extend(inner);
						self.append_text(&mut out, " ", style)?;
					} else {
						self.inline_anchor(&child, &mut out, style);
						out.extend(inner);
					}
				}
			}
		}
		Ok(out)
	}

	fn inlines(
		&mut self,
		node: &NodeRef<'a>,
		style: &RunStyle,
		depth: usize,
	) -> Result<RichText, Error> {
		if depth > self.profile.max_semantic_depth {
			return Err(Error::DepthExceeded);
		}
		// A caption, summary or term owns its own visibility, so a hidden root
		// must not lower its children as text of their own.
		if presentation_only(node) {
			return Ok(RichText::new());
		}
		let mut out = RichText::new();
		for child in node.children_it(false) {
			if child.is_text() {
				let text = child.text().to_string();
				self.append_text(&mut out, &text, style)?;
			} else if child.is_element() {
				let name = local_name(&child);
				self.inline_element(&child, &name, style, &mut out, depth)?;
			}
		}
		Ok(out)
	}

	fn inline_element(
		&mut self,
		node: &NodeRef<'a>,
		name: &str,
		style: &RunStyle,
		out: &mut RichText,
		depth: usize,
	) -> Result<(), Error> {
		// Inline HTML can be much deeper than the semantic block tree.
		let limit = if !self.context.is_fragment() {
			self.profile.max_semantic_depth
		} else {
			crate::MAX_INLINE_SCOPES
		};
		if depth > limit {
			return Err(Error::DepthExceeded);
		}
		let mut stack = Vec::new();
		if let Some(inner) = self.inline_start(node, name, style, out)? {
			stack.push((node.children_it(false), inner));
		}
		while !stack.is_empty() {
			if depth + stack.len() > limit {
				return Err(Error::DepthExceeded);
			}
			let (children, current) = stack.last_mut().unwrap();
			let Some(child) = children.next() else {
				stack.pop();
				continue;
			};
			if child.is_text() {
				self.append_text(out, &child.text(), current)?;
			} else if child.is_element()
				&& let Some(inner) = self.inline_start(
					&child,
					&local_name(&child),
					current,
					out,
				)? {
				stack.push((child.children_it(false), inner));
			}
		}
		Ok(())
	}

	#[cfg_attr(
		any(),
		markview::allow_complexity(
			reason = "Keep the exhaustive inline HTML dispatch together; style, link and math handling share one traversal."
		)
	)]
	fn inline_start(
		&mut self,
		node: &NodeRef<'a>,
		name: &str,
		style: &RunStyle,
		out: &mut RichText,
	) -> Result<Option<RunStyle>, Error> {
		if presentation_only(node) {
			return Ok(None);
		}
		if is_skipped_inline(name) {
			if matches!(name, "style" | "title" | "textarea") {
				self.inline_anchor(node, out, style);
			}
			return Ok(None);
		}
		self.inline_anchor(node, out, style);
		match name {
			"script" => {
				if !style.code
					&& let Some(math) = tex_script(node)
				{
					self.append_inline(
						out,
						InlineKind::Math {
							latex: math.0,
							display: math.1,
						},
						style,
					);
				}
				return Ok(None);
			}
			"br" => {
				self.append_inline(
					out,
					InlineKind::LineBreak(LineBreak::Forced),
					style,
				);
				return Ok(None);
			}
			"img" => {
				if let Some(image) = self.image(node) {
					self.count_text(&image.alt)?;
					self.count_text(&image.title)?;
					self.append_inline(
						out,
						InlineKind::Image(Box::new(image)),
						style,
					);
				}
				return Ok(None);
			}
			"svg" => {
				if let Some(image) = svg_image(node) {
					self.count_text(image.address())?;
					self.append_inline(
						out,
						InlineKind::Image(Box::new(image)),
						style,
					);
				}
				return Ok(None);
			}
			_ => {}
		}
		if !style.code
			&& (name == "math"
				|| node.has_class("math")
				|| node.attr("data-mv-math").is_some())
		{
			if let Some(math) = math_from(node, name) {
				self.count_text(&math.0)?;
				self.append_inline(
					out,
					InlineKind::Math {
						latex: math.0,
						display: math.1,
					},
					style,
				);
				return Ok(None);
			}
			let fallback = visible_text(node);
			if !fallback.trim().is_empty() {
				self.diagnostics
					.push("MathML without TeX annotation kept as text".into());
				self.append_text(out, &fallback, style)?;
			}
			return Ok(None);
		}
		Ok(Some(self.run_style(node, name, style)))
	}

	fn link_url(&self, href: &str) -> Option<String> {
		let href = href.trim();
		if href.is_empty() {
			return None;
		}
		if let Context::Article { resolve } = self.context
			&& !href.starts_with('#')
			&& let Some(url) = resolve(href)
		{
			return Some(url);
		}
		Some(href.to_owned())
	}

	fn image(&self, node: &NodeRef<'a>) -> Option<ImageSpec> {
		let raw = node
			.attr("src")
			.or_else(|| node.attr("data-src"))
			.or_else(|| self.context.is_fragment().then(Default::default))?
			.to_string();
		let src = if let Context::Article { resolve } = self.context
			&& !raw.starts_with("data:")
		{
			resolve(&raw).unwrap_or(raw)
		} else {
			raw
		};
		let dimension = |name| {
			node.attr(name)
				.and_then(|v| v.parse().ok())
				.filter(|n| *n > 0)
		};
		Some(ImageSpec {
			source: image::ImageSource::Resource(image::ResourceRef::document(
				src,
			)),
			alt: node.attr("alt").map(String::from).unwrap_or_default(),
			title: node.attr("title").map(String::from).unwrap_or_default(),
			width: dimension("width"),
			height: dimension("height"),
		})
	}

	fn append_text(
		&mut self,
		out: &mut RichText,
		text: &str,
		style: &RunStyle,
	) -> Result<(), Error> {
		self.count_text(text)?;
		self.append_inline(
			out,
			InlineKind::Text(collapse_inline_space(text)),
			style,
		);
		Ok(())
	}

	fn append_inline(
		&mut self,
		out: &mut RichText,
		kind: InlineKind,
		style: &RunStyle,
	) {
		let mut kind = kind;
		if let InlineKind::Text(text) = &mut kind {
			if out.last().is_some_and(|inline| {
                matches!(&inline.kind, InlineKind::Text(previous) if previous.ends_with(' '))
            }) {
                *text = text.trim_start_matches(' ').to_owned();
            }
			if text.is_empty() {
				return;
			}
			if let Some(Inline {
				kind: InlineKind::Text(previous),
				style: previous_style,
				link: previous_link,
			}) = out.last_mut()
				&& *previous_style == style.visual
				&& match (previous_link.as_ref(), style.link.as_ref()) {
					(Some(a), Some(b)) => a.same_occurrence(b),
					(None, None) => true,
					_ => false,
				} {
				previous.push_str(text);
				return;
			}
		}
		out.push(Inline {
			kind,
			style: style.visual.clone(),
			link: style.link.clone(),
		});
	}
}

/// Applies an enclosing block-level HTML link to every rich run.
fn apply_link(block: &mut Block, link: &Link) {
	fn rich(text: &mut RichText, link: &Link) {
		for inline in text {
			if inline.link.is_none() {
				inline.link = Some(link.clone());
			}
		}
	}
	fn optional(text: &mut Option<RichText>, link: &Link) {
		if let Some(text) = text {
			rich(text, link);
		}
	}
	fn all(blocks: &mut [Block], link: &Link) {
		for child in blocks {
			apply_link(child, link);
		}
	}
	match block.kind_mut() {
		BlockKind::Paragraph(text) | BlockKind::Heading { text, .. } => {
			rich(text, link)
		}
		BlockKind::Quote { blocks, callout } => {
			if let Some(title) =
				callout.as_mut().and_then(|callout| callout.title.as_mut())
			{
				rich(title, link);
			}
			all(blocks, link);
		}
		BlockKind::Footnote { blocks, .. }
		| BlockKind::FrontMatter { blocks, .. } => all(blocks, link),
		BlockKind::Details {
			summary, blocks, ..
		} => {
			rich(summary, link);
			all(blocks, link);
		}
		BlockKind::Figure { blocks, caption } => {
			optional(caption, link);
			all(blocks, link);
		}
		BlockKind::List { items, .. } => {
			for item in items {
				all(&mut item.blocks, link);
			}
		}
		BlockKind::Table(table) => {
			optional(&mut table.caption, link);
			for child in table.cell_blocks_mut() {
				apply_link(child, link);
			}
		}
		BlockKind::DefinitionList(items) => {
			for item in items {
				for terms in &mut item.terms {
					rich(terms, link);
				}
				for blocks in &mut item.definitions {
					all(blocks, link);
				}
			}
		}
		BlockKind::Code { .. } | BlockKind::Rule => {}
	}
}

fn local_name(node: &NodeRef<'_>) -> String {
	node.node_name()
		.map(|name| name.to_ascii_lowercase())
		.unwrap_or_default()
}

fn is_name(node: &NodeRef<'_>, expected: &str) -> bool {
	node.node_name()
		.is_some_and(|name| name.eq_ignore_ascii_case(expected))
}

/// Whether the element is a visual duplicate for assistive technology.
///
/// Formula markup such as KaTeX and MathJax pairs a MathML copy with an
/// `aria-hidden` rendering of the same formula, so the hidden subtree must
/// not be lowered as text of its own. `role="presentation"` only removes
/// ARIA semantics, so it hides text inside formula markup and nowhere else.
fn presentation_only(node: &NodeRef<'_>) -> bool {
	if aria_hidden(node) {
		return true;
	}
	let attribute = |name: &str, value: &str| {
		node.attr(name)
			.is_some_and(|found| found.trim().eq_ignore_ascii_case(value))
	};
	let presentational = ["presentation", "none"]
		.iter()
		.any(|role| attribute("role", role));
	presentational && !is_math_source(node) && in_math_context(node)
}

/// Whether the element itself carries formula source.
fn is_math_source(node: &NodeRef<'_>) -> bool {
	is_name(node, "math")
		|| node.attr("data-mv-math").is_some()
		|| node.attr("class").is_some_and(|classes| {
			classes.split_whitespace().any(|class| class == "math")
		})
}

/// Whether the element is hidden from assistive technology.
fn aria_hidden(node: &NodeRef<'_>) -> bool {
	node.attr("aria-hidden")
		.is_some_and(|found| found.trim().eq_ignore_ascii_case("true"))
}

/// Whether the element sits inside formula markup.
fn in_math_context(node: &NodeRef<'_>) -> bool {
	std::iter::once(*node)
		.chain(node.ancestors_it(None))
		.any(|node| {
			is_name(&node, "math")
				|| node.attr("data-mv-math").is_some()
				|| node.attr("class").is_some_and(|classes| {
					classes.split_whitespace().any(|class| {
						class == "math"
							|| class.starts_with("katex")
							|| class.to_ascii_lowercase().contains("mathjax")
							|| class.starts_with("mjx")
					})
				})
		})
}

fn is_block_element(name: &str) -> bool {
	matches!(
		name,
		"p" | "div"
			| "section"
			| "article"
			| "main"
			| "header"
			| "footer"
			| "aside"
			| "nav"
			| "h1"
			| "h2"
			| "h3"
			| "h4"
			| "h5"
			| "h6"
			| "ul"
			| "ol"
			| "li"
			| "blockquote"
			| "pre"
			| "table"
			| "thead"
			| "tbody"
			| "tfoot"
			| "tr"
			| "td"
			| "th"
			| "caption"
			| "hr"
			| "figure"
			| "figcaption"
			| "details"
			| "summary"
			| "dl"
			| "dt"
			| "dd"
			| "form"
			| "fieldset"
			| "address"
			| "center"
	)
}

/// Inline elements with their own semantic lowering that a mixed wrapper
/// must not replace with a transparent split.
fn delegated_inline(node: &NodeRef<'_>, name: &str) -> bool {
	matches!(name, "script" | "svg")
		|| is_skipped_inline(name)
		|| name == "math"
		|| node.has_class("math")
		|| node.attr("data-mv-math").is_some()
}

fn trim_rich(mut text: RichText) -> RichText {
	// Targets have zero width. Collapse spaces across them in a single pass.
	let mut space = true;
	text.retain_mut(|inline| {
		#[cfg(test)]
		tests::SCANS.set(tests::SCANS.get() + 1);
		match &mut inline.kind {
			InlineKind::Anchor(_) => return true,
			InlineKind::Text(t) => {
				if space && t.starts_with(' ') {
					t.remove(0);
				}
				if t.is_empty() {
					return false;
				}
				space = t.ends_with(' ');
			}
			_ => space = false,
		}
		true
	});
	if let Some(index) = text
		.iter()
		.rposition(|i| !matches!(i.kind, InlineKind::Anchor(_)))
		&& let InlineKind::Text(t) = &mut text[index].kind
	{
		t.truncate(html_trim_end(t).len());
		if t.is_empty() {
			text.remove(index);
		}
	}
	text
}

fn code_language(node: &NodeRef<'_>) -> Option<String> {
	node.attr("data-mv-language").map(|value| value.to_string())
}

fn html_trim_end(text: &str) -> &str {
	text.trim_end_matches(|c: char| c.is_ascii_whitespace())
}

fn collapse_inline_space(text: &str) -> String {
	let mut out = String::with_capacity(text.len());
	let mut space = false;
	let leading = text
		.chars()
		.next()
		.is_some_and(|c: char| c.is_ascii_whitespace());
	for c in text.chars() {
		if c.is_ascii_whitespace() {
			space = true;
			continue;
		}
		if space && (!out.is_empty() || leading) {
			out.push(' ');
		}
		space = false;
		out.push(c);
	}
	if space {
		out.push(' ');
	}
	out
}

/// The alignment a table cell declares, kept by `preserve_semantics`.
fn cell_align(node: &NodeRef<'_>) -> Option<CellAlign> {
	let value = node.attr("data-mv-align").or_else(|| node.attr("align"))?;
	match value.to_ascii_lowercase().as_str() {
		"center" => Some(CellAlign::Center),
		"right" => Some(CellAlign::Right),
		"left" => Some(CellAlign::Left),
		_ => None,
	}
}

fn span(node: &NodeRef<'_>, attr: &str, default: usize) -> usize {
	span_raw(node, attr)
		.map(|value| value.max(1))
		.unwrap_or(default)
}

fn span_raw(node: &NodeRef<'_>, attr: &str) -> Option<usize> {
	node.attr(attr)?.parse().ok()
}

/// Places a cell at the first free slot at or after the cursor, clipping its
/// declared span to the free rectangle that starts there.
///
/// A collision above the cursor therefore no longer demotes the cell to a
/// plain 1x1: the span is retried at the next free slot, which is where an
/// HTML table places it, and only the part of the span that does not fit is
/// dropped. Starting at the first free slot also keeps a row free of interior
/// holes.
///
/// `free` reports whether a span fits at a column. `None` means the row has
/// no free slot left for the cell.
fn fit_span(
	col: usize,
	rowspan: usize,
	colspan: usize,
	columns: usize,
	mut free: impl FnMut(usize, usize, usize) -> bool,
) -> Option<(usize, usize, usize)> {
	for start in col..columns {
		if !free(start, 1, 1) {
			continue;
		}
		let mut colspan = colspan.min(columns - start);
		while colspan > 1 && !free(start, 1, colspan) {
			colspan -= 1;
		}
		let mut rowspan = rowspan;
		while rowspan > 1 && !free(start, rowspan, colspan) {
			rowspan -= 1;
		}
		return Some((start, rowspan, colspan));
	}
	None
}

/// The TeX source a `math/tex` script carries, and whether it is display.
fn tex_script(node: &NodeRef<'_>) -> Option<(String, bool)> {
	let kind = node.attr("type")?.to_ascii_lowercase();
	if !kind.starts_with("math/tex") {
		return None;
	}
	let latex = node.text().to_string();
	let display =
		kind.contains("mode=display") || has_display_delimiters(&latex);
	Some((strip_delimiters(&latex).to_owned(), display))
}

fn math_from(node: &NodeRef<'_>, name: &str) -> Option<(String, bool)> {
	if name == "script" {
		return tex_script(node);
	}
	let display = node.has_class("display")
		|| node.attr("data-mv-display").is_some()
		|| node
			.attr("display")
			.is_some_and(|value| value.as_ref() == "block");
	// Delimiters state display on their own, so a stripped formula keeps it.
	let display = |latex: &str| display || has_display_delimiters(latex);
	if let Some(latex) = node.attr("data-mv-latex") {
		let latex = latex.to_string();
		return Some((strip_delimiters(&latex).to_owned(), display(&latex)));
	}
	let annotation = node.descendants_it().find(|child| {
		child.is_element()
			&& is_name(child, "annotation")
			&& child.attr("encoding").is_some_and(|encoding| {
				encoding.to_ascii_lowercase().contains("application/x-tex")
			})
	});
	if let Some(annotation) = annotation {
		let latex = annotation.text().to_string();
		return Some((strip_delimiters(&latex).to_owned(), display(&latex)));
	}
	if name == "math" {
		// MathML's own text is the rendered glyphs, not TeX, so only the
		// declared `alttext` may stand in for a missing TeX annotation.
		let alttext = node.attr("alttext").map(|text| text.to_string());
		let alttext = alttext.unwrap_or_default();
		let trimmed = alttext.trim();
		return (!trimmed.is_empty())
			.then(|| (strip_delimiters(trimmed).to_owned(), display(trimmed)));
	}
	let text = node.text().to_string();
	if node.has_class("math") || node.attr("data-mv-math").is_some() {
		let trimmed = text.trim();
		if trimmed.is_empty() {
			return None;
		}
		return Some((strip_delimiters(trimmed).to_owned(), display(trimmed)));
	}
	None
}

/// Whether TeX source is wrapped in display delimiters.
fn has_display_delimiters(text: &str) -> bool {
	let text = text.trim();
	(text.starts_with(r"\[") && text.ends_with(r"\]"))
		|| (text.starts_with("$$") && text.ends_with("$$"))
}

fn strip_delimiters(text: &str) -> &str {
	for (open, close) in
		[(r"\(", r"\)"), (r"\[", r"\]"), ("$$", "$$"), ("$", "$")]
	{
		if let Some(inner) = text.strip_circumfix(open, close) {
			return inner;
		}
	}
	text
}

/// Whether a DOM subtree contains any block-level element.
fn contains_block(node: &NodeRef<'_>) -> bool {
	let mut pending: Vec<_> = node.children_it(false).collect();
	while let Some(child) = pending.pop() {
		if child.is_element() {
			if is_block_element(&local_name(&child)) {
				return true;
			}
			pending.extend(child.children_it(false));
		}
	}
	false
}

/// Text content of a code container, skipping hidden or skipped subtrees.
fn visible_text<'a>(node: &NodeRef<'a>) -> String {
	let mut out = String::new();
	let mut pending: Vec<_> = node.children_it(false).collect();
	pending.reverse();
	while let Some(child) = pending.pop() {
		if child.is_text() {
			out.push_str(child.text().as_ref());
		} else if child.is_element() && !presentation_only(&child) {
			let name = local_name(&child);
			if name != "script" && !is_skipped_inline(&name) {
				let mut children: Vec<_> = child.children_it(false).collect();
				children.reverse();
				pending.extend(children);
			}
		}
	}
	out
}

fn svg_image(node: &NodeRef<'_>) -> Option<ImageSpec> {
	let mut html = node.html().to_string();
	if node.attr("xmlns").is_none() && html.starts_with("<svg") {
		html.insert_str(4, " xmlns=\"http://www.w3.org/2000/svg\"");
	}
	let encoded = percent_encoding::utf8_percent_encode(
		&html,
		percent_encoding::NON_ALPHANUMERIC,
	)
	.to_string();
	Some(ImageSpec {
		source: image::ImageSource::Resource(image::ResourceRef::document(
			format!("data:image/svg+xml,{encoded}"),
		)),
		alt: String::new(),
		title: String::new(),
		width: node.attr("width").and_then(|v| v.parse().ok()),
		height: node.attr("height").and_then(|v| v.parse().ok()),
	})
}

#[cfg(test)]
mod tests {
	#[test]
	fn spaces_between_many_targets_are_linear() {
		struct TestHost(DocumentBuilder);
		impl Host for TestHost {
			fn block(
				&mut self,
				anchors: Vec<String>,
				kind: BlockKind,
			) -> Block {
				self.0.block(anchors, kind)
			}
			fn link(&mut self, _: Arc<str>) -> Link {
				unreachable!()
			}
		}
		let mut inspected = Vec::new();
		for n in [1024, 2048] {
			let ids: String =
				(0..n).map(|i| format!("<a id='{i}'></a> ")).collect();
			let html = format!("<p>X {ids}Y</p>");
			SCANS.set(0);
			let blocks = crate::parse_fragment(
				&html,
				&mut TestHost(DocumentBuilder::new(DocumentRevision::fresh())),
				0,
			)
			.unwrap();
			let BlockKind::Paragraph(text) = blocks[0].kind() else {
				panic!()
			};
			assert_eq!(plain_text(text), "X Y");
			assert_eq!(
				text.iter()
					.filter(|i| matches!(i.kind, InlineKind::Anchor(_)))
					.count(),
				n
			);
			inspected.push(SCANS.get());
		}
		assert!(
			inspected[0] < 1024 * 4 && inspected[1] < 2048 * 4,
			"{inspected:?}"
		);
	}

	#[test]
	fn the_dom_keeps_definition_groups() {
		let doc = dom_query::Document::fragment(
			"<dl><div id='pair'><dt id='term'>Name</dt><dd id='body'>Value</dd></div></dl>",
		);
		assert_eq!(doc.select("dl > div#pair > dt").length(), 1);
	}
	thread_local! {pub(super) static SCANS: std::cell::Cell<usize> = const {std::cell::Cell::new(0)};}
	use super::*;
	use markview_document::{
		Callout, CalloutKind, DocumentBuilder, DocumentRevision,
	};

	fn text(value: &str) -> Inline {
		Inline {
			link: None,
			kind: InlineKind::Text(value.to_owned()),
			style: TextStyle::default(),
		}
	}

	#[test]
	fn a_block_link_reaches_a_callout_title() {
		let mut builder = DocumentBuilder::new(DocumentRevision::new(1));
		let body =
			builder.block(Vec::new(), BlockKind::Paragraph(vec![text("Body")]));
		let mut quote = builder.block(
			Vec::new(),
			BlockKind::Quote {
				callout: Some(Callout {
					kind: CalloutKind::Note,
					name: "note".to_owned(),
					title: Some(vec![text("Title")]),
					fold: None,
				}),
				blocks: vec![body],
			},
		);
		let url = "https://example.org/target";
		apply_link(
			&mut quote,
			&Link::new(
				url,
				markview_document::LinkOccurrenceId::new(1).unwrap(),
			),
		);
		let BlockKind::Quote {
			callout: Some(callout),
			blocks,
		} = quote.kind()
		else {
			panic!("a callout quote");
		};
		let title = callout.title.as_ref().expect("a plain callout title");
		assert!(
			title.iter().all(|inline| inline.link_url() == Some(url)),
			"{title:?}"
		);
		let BlockKind::Paragraph(body) = blocks[0].kind() else {
			panic!("a body paragraph");
		};
		assert!(
			body.iter().all(|inline| inline.link_url() == Some(url)),
			"{body:?}"
		);
	}
}

/// Inherited producer state; navigation is separated when emitting an inline.
#[derive(Clone, Debug, Default)]
struct RunStyle {
	visual: TextStyle,
	link: Option<Link>,
}
impl std::ops::Deref for RunStyle {
	type Target = TextStyle;
	fn deref(&self) -> &TextStyle {
		&self.visual
	}
}
impl std::ops::DerefMut for RunStyle {
	fn deref_mut(&mut self) -> &mut TextStyle {
		&mut self.visual
	}
}

#[cfg(test)]
mod proptests;
