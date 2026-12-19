//! HTML5 fragments and processed web DOMs share one semantic conversion.
mod language;
mod lower;
mod tag;
pub use lower::{Context, Host, Output, lower_dom};
use markview_document::Block;
pub use tag::{HtmlTag, apply_style, is_skipped_inline, tokenize_tag};

/// Maximum open inline style scopes in a Markdown fragment.
pub const MAX_INLINE_SCOPES: usize = 8192;

/// Resource limits for one DOM conversion.
#[derive(Clone, Debug)]
pub struct Limits {
	/// Largest accepted HTML input, before DOM parsing.
	pub max_input_bytes: usize,
	/// dom_smoothie's element-scan limit.
	pub max_elements: usize,
	/// Total DOM nodes (elements, text and comments) after extraction.
	pub max_dom_nodes: usize,
	/// Semantic block and inline recursion limit.
	pub max_semantic_depth: usize,
	/// Total semantic text bytes.
	pub max_text_bytes: usize,
	/// Total table rows across all tables.
	pub max_table_rows: usize,
	/// Table columns per table.
	pub max_table_columns: usize,
	/// Table cells per table.
	pub max_table_cells: usize,
	/// Total semantic blocks.
	pub max_blocks: usize,
}
pub const DEFAULT_LIMITS: Limits = Limits {
	max_input_bytes: 32 * 1024 * 1024,
	max_elements: 100_000,
	max_dom_nodes: 400_000,
	max_semantic_depth: 128,
	max_text_bytes: 32 * 1024 * 1024,
	max_table_rows: 16_384,
	max_table_columns: 256,
	max_table_cells: 131_072,
	max_blocks: 100_000,
};
#[derive(Debug)]
pub enum Error {
	InputTooLarge { bytes: usize, limit: usize },
	TooManyElements { elements: usize, limit: usize },
	TooManyDomNodes { nodes: usize, limit: usize },
	TooManyBlocks { blocks: usize, limit: usize },
	TooManyText { bytes: usize, limit: usize },
	TableTooLarge,
	DepthExceeded,
}

/// Validate the DOM before running any semantic walks.
pub fn prepare(
	document: &dom_query::Document,
	limits: &Limits,
) -> Result<(), Error> {
	check_element_budget(document, limits.max_elements)?;
	check_dom_node_budget(document, limits.max_dom_nodes)?;
	clear_internal_attributes(document);
	language::preserve(document);
	preserve_semantics(document);
	Ok(())
}

/// Parse one HTML block without article extraction or synthetic headings.
pub fn parse_fragment(
	html: &str,
	host: &mut dyn Host,
	depth: usize,
) -> Result<Vec<Block>, Error> {
	let mut limits = DEFAULT_LIMITS;
	limits.max_semantic_depth = limits
		.max_semantic_depth
		.checked_sub(depth)
		.ok_or(Error::DepthExceeded)?;
	if html.len() > limits.max_input_bytes {
		return Err(Error::InputTooLarge {
			bytes: html.len(),
			limit: limits.max_input_bytes,
		});
	}
	let document = tag::fragment(html);
	prepare(&document, &limits)?;
	let root = document.root().first_child().expect("HTML5 fragment root");
	Ok(lower_dom(root, Context::Fragment, limits, host)?.blocks)
}

/// Rejects a document above `limit` total DOM nodes before any pre-pass scans
/// it, and again after extraction when cleanup may have changed the count.
pub fn check_dom_node_budget(
	document: &dom_query::Document,
	limit: usize,
) -> Result<(), Error> {
	let nodes = document.tree.len();
	if nodes > limit {
		return Err(Error::TooManyDomNodes { nodes, limit });
	}
	Ok(())
}

/// Rejects a document above `limit` elements before any pre-pass scans it.
///
/// Readability checks the same limit, but only after the pre-passes have
/// already walked the whole DOM, so an oversized page must fail first.
fn check_element_budget(
	document: &dom_query::Document,
	limit: usize,
) -> Result<(), Error> {
	if limit == 0 {
		return Ok(());
	}
	let elements = document
		.root()
		.descendants_it()
		.filter(|node| node.is_element())
		.count();
	if elements > limit {
		return Err(Error::TooManyElements { elements, limit });
	}
	Ok(())
}

/// Removes attributes from the input that would otherwise be trusted as
/// internal markers read back after extraction.
fn clear_internal_attributes(document: &dom_query::Document) {
	const INTERNAL: &[&str] = &[
		"data-mv-title",
		"data-mv-align",
		"data-mv-checked",
		"data-mv-math",
		"data-mv-display",
		"data-mv-latex",
		"data-mv-language",
	];
	for node in document
		.root()
		.descendants()
		.into_iter()
		.filter(dom_query::NodeRef::is_element)
	{
		node.remove_attrs(INTERNAL);
	}
}

/// Keeps a cell's alignment under an attribute Readability preserves.
fn preserve_cell_align(node: &dom_query::NodeRef<'_>, name: &str) {
	if (name == "td" || name == "th")
		&& let Some(align) = node.attr("align")
	{
		node.set_attr("data-mv-align", &align);
	}
}

/// Keeps the checklist state of a checkbox's owning list item.
///
/// Readability removes `input` elements, so the lowering cannot read the
/// checkbox afterwards. One walk over the checkboxes marks every owning item,
/// so nested lists cost their depth instead of a scan per list item.
fn preserve_checkbox(checkbox: &dom_query::NodeRef<'_>) {
	if !checkbox
		.attr("type")
		.is_some_and(|kind| kind.eq_ignore_ascii_case("checkbox"))
	{
		return;
	}
	if std::iter::once(*checkbox)
		.chain(checkbox.ancestors_it(None))
		.any(|node| {
			node.attr("aria-hidden")
				.is_some_and(|value| value.trim().eq_ignore_ascii_case("true"))
				|| node.id != checkbox.id
					&& node.node_name().is_some_and(|name| {
						crate::tag::is_skipped_inline(
							&name.to_ascii_lowercase(),
						)
					})
		}) {
		return;
	}
	let owner = checkbox.ancestors_it(None).find(|ancestor| {
		ancestor
			.node_name()
			.is_some_and(|name| name.eq_ignore_ascii_case("li"))
	});
	let Some(owner) = owner else {
		return;
	};
	// The first checkbox of an item is the one the reader sees.
	if owner.attr("data-mv-checked").is_some() {
		return;
	}
	let checked = if checkbox.attr("checked").is_some() {
		"1"
	} else {
		"0"
	};
	owner.set_attr("data-mv-checked", checked);
}

/// Copies class-driven meaning that Readability otherwise drops.
fn preserve_classes(node: &dom_query::NodeRef<'_>, name: &str, classes: &str) {
	let math = classes.split_whitespace().any(|class| class == "math");
	if math {
		node.set_attr("data-mv-math", "1");
	}
	if math
		&& classes
			.split_whitespace()
			.any(|class| class == "display" || class == "block")
	{
		node.set_attr("data-mv-display", "1");
	}
	// Readability rewrites bare `div`s into paragraphs and drops their
	// attributes, so keep block formulas in a preserved container until
	// lowering.
	if math && name == "div" {
		node.rename("pre");
	}
}

/// Walk elements in document order, treating selected subtrees as atomic.
fn elements<'a>(
	root: dom_query::NodeRef<'a>,
	atomic: &'static [&'static str],
	skip: impl Fn(&dom_query::NodeRef<'a>) -> bool,
) -> impl Iterator<Item = dom_query::NodeRef<'a>> {
	let mut pending: Vec<_> = root
		.children_it(true)
		.filter(dom_query::NodeRef::is_element)
		.collect();
	std::iter::from_fn(move || {
		loop {
			let node = pending.pop()?;
			if skip(&node) {
				continue;
			}
			if !node
				.node_name()
				.is_some_and(|name| atomic.contains(&name.as_ref()))
			{
				pending.extend(
					node.children_it(true)
						.filter(dom_query::NodeRef::is_element),
				);
			}
			return Some(node);
		}
	})
}

/// Copies semantic information into attributes Readability keeps.
fn preserve_semantics(document: &dom_query::Document) {
	// Preserve code line breaks before Readability rewrites consecutive `br`s.
	for br in document.select("pre br").nodes() {
		br.replace_with(&document.tree.new_text("\n"));
	}
	// A single annotation belongs to the outer formula.
	for node in elements(document.root(), &["math"], |_| false) {
		let name = node
			.node_name()
			.map(|name| name.to_ascii_lowercase())
			.unwrap_or_default();
		if let Some(classes) = node.attr("class") {
			preserve_classes(&node, &name, &classes);
		}
		preserve_cell_align(&node, &name);
		if name == "input" {
			preserve_checkbox(&node);
		}
		if name == "math" {
			let latex = node.descendants_it().find(|child| {
				child.is_element()
					&& child.node_name().is_some_and(|name| {
						name.eq_ignore_ascii_case("annotation")
					})
					&& child.attr("encoding").is_some_and(|encoding| {
						encoding
							.to_ascii_lowercase()
							.contains("application/x-tex")
					})
			});
			if let Some(latex) = latex {
				node.set_attr("data-mv-latex", &latex.text());
			}
		}
		if name == "script"
			&& let Some(kind) = node.attr("type")
			&& kind.to_ascii_lowercase().starts_with("math/tex")
		{
			let latex = node.text().to_string();
			node.rename("span");
			node.set_attr("data-mv-math", "1");
			node.set_attr("data-mv-latex", &latex);
			if kind.to_ascii_lowercase().contains("mode=display") {
				node.set_attr("data-mv-display", "1");
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn nested_math_only_preserves_one_copy_of_an_annotation() {
		let latex = "x".repeat(32768);
		let mut totals = vec![];
		for count in [64, 128] {
			let html = format!(
				"<div>{}<annotation encoding='application/x-tex'>{latex}</annotation>{}</div>",
				"<math>".repeat(count),
				"</math>".repeat(count)
			);
			let doc = dom_query::Document::fragment(html.as_str());
			assert_eq!(doc.select("math").length(), count);
			prepare(&doc, &DEFAULT_LIMITS).unwrap();
			let hints: Vec<_> = doc
				.select("math")
				.nodes()
				.iter()
				.filter_map(|node| node.attr("data-mv-latex"))
				.collect();
			assert_eq!(hints[0].as_ref(), latex);
			totals.push(hints.iter().map(|v| v.len()).sum::<usize>());
		}
		assert_eq!(totals, [latex.len(); 2]);
	}

	#[test]
	fn list_wrappers_survive_tree_construction() {
		let doc = dom_query::Document::fragment(
			"<ul><x-format><li><mark>A</mark></li></x-format><li>B</li></ul>",
		);
		assert_eq!(doc.select("li").length(), 2);
		assert_eq!(
			doc.select("ul > x-format > li > mark").text().as_ref(),
			"A"
		);
	}

	#[test]
	fn fragment_tree_repairs_omitted_ends() {
		for n in [128, 256] {
			let src = format!(
				"<table><tr><td><p><a name='{}' href='x'>X</p>{}</a></td></tr></table>",
				"x".repeat(32768),
				"<p>Y</p>".repeat(n)
			);
			let doc = dom_query::Document::fragment(src);
			assert_eq!(doc.select("td > p > a").length(), n + 1);
		}
		let doc = dom_query::Document::fragment("<p>Text".repeat(257));
		assert_eq!(doc.select("p + p").length(), 256);
		let doc = dom_query::Document::fragment(
			"<ul><x-format aria-hidden='true'><li>Duplicate</li></x-format><li>Visible</li></ul>",
		);
		assert_eq!(
			doc.select("ul > x-format[aria-hidden] > li")
				.text()
				.as_ref(),
			"Duplicate"
		);
	}
}
