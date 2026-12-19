//! Direct DOM-to-document lowering.
#[cfg(test)]
mod proptests;
use crate::{Error, Profile};

use markview_document::{
	Anchors, Block, BlockKind, Document, DocumentBuilder, DocumentLimit,
	DocumentLimits, DocumentRevision, Inline, InlineKind, Link,
	LinkOccurrenceId, RichText, TextStyle,
};

fn document_limits(profile: &Profile) -> DocumentLimits {
	DocumentLimits {
		max_blocks: profile.max_blocks,
		max_depth: profile.max_semantic_depth,
		max_text_bytes: profile.max_text_bytes,
		max_table_cells: profile.max_table_cells,
	}
}

fn limit_error(limit: DocumentLimit) -> Error {
	match limit {
		DocumentLimit::Blocks { blocks, limit } => {
			Error::TooManyBlocks { blocks, limit }
		}
		DocumentLimit::Depth { .. } => Error::DepthExceeded,
		DocumentLimit::Text { bytes, limit } => {
			Error::TooManyText { bytes, limit }
		}
		DocumentLimit::Table { .. } => Error::TableTooLarge,
	}
}

/// One link occurrence allocated from the lowering's own counter.
fn allocated_link(url: impl Into<std::sync::Arc<str>>, counter: usize) -> Link {
	let id = u32::try_from(counter.saturating_add(1))
		.ok()
		.and_then(LinkOccurrenceId::new)
		.expect("the link counter exceeds the occurrence space");
	Link::new(url, id)
}

struct ArticleHost {
	builder: DocumentBuilder,
	next_link: usize,
}
impl markview_html::Host for ArticleHost {
	fn block(&mut self, anchors: Vec<String>, kind: BlockKind) -> Block {
		self.builder.block(anchors, kind)
	}
	fn link(&mut self, url: std::sync::Arc<str>) -> Link {
		let link = allocated_link(url, self.next_link);
		self.next_link += 1;
		link
	}
}
pub(crate) fn article(
	extracted: &dom_smoothie::Extracted,
	base: url::Url,
	profile: &Profile,
	title: &str,
	url: &str,
) -> Result<(Document, Vec<String>), Error> {
	let mut host = ArticleHost {
		builder: DocumentBuilder::new(DocumentRevision::fresh())
			.with_limits(document_limits(profile)),
		next_link: 0,
	};
	let base = effective_base(extracted, base);
	let output = markview_html::lower_dom(
		extracted.root(),
		markview_html::Context::Article {
			resolve: &|href| base.join(href).ok().map(String::from),
		},
		profile.limits(),
		&mut host,
	)?;
	has_readable_content(&output.blocks).ok_or(Error::NoReadableContent)?;
	let document = with_title_and_source(
		output.blocks,
		host.builder,
		title,
		url,
		output.title_heading,
		host.next_link,
	)?;
	Ok((document, output.diagnostics))
}

fn effective_base(
	extracted: &dom_smoothie::Extracted,
	mut base: url::Url,
) -> url::Url {
	let selection = extracted.document.select_single("base[href]");
	if let Some(node) = selection.nodes().first()
		&& let Some(href) = node.attr("href")
		&& let Ok(resolved) = base.join(href.as_ref())
	{
		base = resolved;
	}
	base
}

/// Whether the lowered body contains anything a reader would call content.
pub(crate) fn has_readable_content(blocks: &[Block]) -> bool {
	fn block_has(block: &Block) -> bool {
		match block.kind() {
			BlockKind::Paragraph(text) | BlockKind::Heading { text, .. } => {
				rich_has(text)
			}
			BlockKind::Code { text, .. } => !text.trim().is_empty(),
			BlockKind::Rule => false,
			BlockKind::Quote { blocks, .. }
			| BlockKind::Footnote { blocks, .. }
			| BlockKind::Details { blocks, .. }
			| BlockKind::FrontMatter { blocks, .. }
			| BlockKind::Figure { blocks, .. } => {
				blocks.iter().any(block_has)
					|| matches!(block.kind(), BlockKind::Details { summary, .. } if rich_has(summary))
					|| matches!(block.kind(), BlockKind::Figure { caption: Some(c), .. } if rich_has(c))
			}
			BlockKind::List { items, .. } => {
				items.iter().any(|item| item.blocks.iter().any(block_has))
			}
			BlockKind::Table(table) => {
				table.caption.as_ref().is_some_and(rich_has)
					|| table.cell_blocks().any(block_has)
			}
			BlockKind::DefinitionList(items) => items.iter().any(|item| {
				item.terms.iter().any(rich_has)
					|| item
						.definitions
						.iter()
						.any(|blocks| blocks.iter().any(block_has))
			}),
		}
	}
	fn rich_has(text: &RichText) -> bool {
		text.iter().any(|inline| match &inline.kind {
			InlineKind::Text(text) => !text.trim().is_empty(),
			InlineKind::Image(_)
			| InlineKind::Math { .. }
			| InlineKind::FootnoteRef(_) => true,
			InlineKind::LineBreak(_) | InlineKind::Anchor(_) => false,
		})
	}
	blocks.iter().any(block_has)
}

/// Prepends the visible title and source line when the body lacks them.
pub(crate) fn with_title_and_source(
	mut body: Vec<Block>,
	mut builder: DocumentBuilder,
	title: &str,
	url: &str,
	title_heading: bool,
	next_link: usize,
) -> Result<Document, Error> {
	let mut anchors = Anchors::default();
	reserve_document_anchors(&body, &mut anchors);
	let mut out = Vec::new();
	if !title_heading {
		let anchor = anchors.unique(title);
		out.push(builder.block(
			Vec::new(),
			BlockKind::Heading {
				level: 1,
				text: vec![Inline {
					link: None,
					kind: InlineKind::Text(title.to_owned()),
					style: TextStyle::default(),
				}],
				anchor,
			},
		));
	}
	// The source line follows every body link, so its occurrence cannot
	// collide with one from the article.
	let link = allocated_link(url.to_owned(), next_link);
	out.push(builder.block(
		Vec::new(),
		BlockKind::Paragraph(vec![
			Inline {
				link: None,
				kind: InlineKind::Text("Source: ".into()),
				style: TextStyle::default(),
			},
			Inline {
				link: Some(link),
				kind: InlineKind::Text(url.to_owned()),
				style: TextStyle {
					..TextStyle::default()
				},
			},
		]),
	));
	out.append(&mut body);
	builder.try_finish(out).map_err(limit_error)
}

fn reserve_document_anchors(blocks: &[Block], anchors: &mut Anchors) {
	for root in blocks {
		markview_document::visit_blocks(root, &mut |block| {
			for anchor in block.anchors() {
				anchors.reserve(anchor.clone());
			}
			if let BlockKind::Heading { anchor, .. } = block.kind() {
				anchors.reserve(anchor.clone());
			}
		});
		let mut enclosing = Vec::new();
		markview_document::visit_fields(
			root,
			&mut enclosing,
			&|| false,
			&mut |_, _, field, _| {
				if let markview_document::FieldText::Rich(text) = field {
					for inline in text {
						if let InlineKind::Anchor(anchor) = &inline.kind {
							anchors.reserve(anchor.clone());
						}
					}
				}
			},
		);
	}
}
