//! HTML to semantic document extraction for native web reading.
//!
//! The DOM is lowered directly into [`markview_document::Document`]; no
//! intermediate HTML, Markdown or plain-text serialization is produced for the
//! article body.

mod lower;
mod metadata;
use markview_document::Document;
pub use metadata::ArticleMetadata;

/// Extraction limits and readability configuration for the native reader.
#[derive(Clone, Debug)]
pub struct Profile {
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
	/// Classes preserved through Readability cleanup.
	pub preserved_classes: &'static [&'static str],
}

/// Version of the extraction profile and lowering semantics.
pub const PROFILE_VERSION: u64 = 3;

/// The settings this reader's HTML whitespace, tables and formulas assume.
pub static PROFILE_V1: Profile = Profile {
	max_input_bytes: markview_html::DEFAULT_LIMITS.max_input_bytes,
	max_elements: markview_html::DEFAULT_LIMITS.max_elements,
	max_dom_nodes: markview_html::DEFAULT_LIMITS.max_dom_nodes,
	max_semantic_depth: markview_html::DEFAULT_LIMITS.max_semantic_depth,
	max_text_bytes: markview_html::DEFAULT_LIMITS.max_text_bytes,
	max_table_rows: markview_html::DEFAULT_LIMITS.max_table_rows,
	max_table_columns: markview_html::DEFAULT_LIMITS.max_table_columns,
	max_table_cells: markview_html::DEFAULT_LIMITS.max_table_cells,
	max_blocks: markview_html::DEFAULT_LIMITS.max_blocks,
	preserved_classes: &[
		"math", "inline", "display", "katex", "MathJax", "mathjax",
	],
};

/// Why a page could not be converted into a document.
#[derive(Debug)]
pub enum Error {
	InputTooLarge { bytes: usize, limit: usize },
	TooManyElements { elements: usize, limit: usize },
	TooManyDomNodes { nodes: usize, limit: usize },
	TooManyBlocks { blocks: usize, limit: usize },
	TooManyText { bytes: usize, limit: usize },
	TableTooLarge,
	DepthExceeded,
	NoReadableContent,
	UnsupportedUrl(String),
	Extraction(String),
}

impl std::fmt::Display for Error {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::InputTooLarge { bytes, limit } => write!(
				f,
				"web page is {bytes} bytes, above the {limit}-byte input limit"
			),
			Self::TooManyElements { elements, limit } => write!(
				f,
				"web page has {elements} elements, above the {limit}-element limit"
			),
			Self::TooManyDomNodes { nodes, limit } => write!(
				f,
				"web page has {nodes} DOM nodes, above the {limit}-node limit"
			),
			Self::TooManyBlocks { blocks, limit } => write!(
				f,
				"web page has {blocks} blocks, above the {limit}-block limit"
			),
			Self::TooManyText { bytes, limit } => write!(
				f,
				"web page has {bytes} text bytes, above the {limit}-byte limit"
			),
			Self::TableTooLarge => f.write_str(
				"web page contains a table above the supported size",
			),
			Self::DepthExceeded => {
				f.write_str("web page nesting exceeds the supported depth")
			}
			Self::NoReadableContent => {
				f.write_str("No readable article found on this page")
			}
			Self::UnsupportedUrl(url) => {
				write!(f, "web page base is not an HTTP(S) URL: {url}")
			}
			Self::Extraction(message) => f.write_str(message),
		}
	}
}

impl std::error::Error for Error {}

impl From<dom_smoothie::ReadabilityError> for Error {
	fn from(error: dom_smoothie::ReadabilityError) -> Self {
		Self::Extraction(format!("{error}"))
	}
}

/// A converted web article: the semantic document and its metadata.
#[derive(Clone, Debug)]
pub struct WebArticle {
	pub document: Document,
	pub metadata: ArticleMetadata,
	/// Deterministic digest of the HTML input that produced this article.
	pub input_fingerprint: u64,
}

/// Extracts a readable article from `html` using the default profile.
pub fn extract(html: &str, url: &str) -> Result<WebArticle, Error> {
	extract_with(html, url, &PROFILE_V1)
}

/// Extracts a readable article from `html` with explicit limits.
pub fn extract_with(
	html: &str,
	url: &str,
	profile: &Profile,
) -> Result<WebArticle, Error> {
	if html.len() > profile.max_input_bytes {
		return Err(Error::InputTooLarge {
			bytes: html.len(),
			limit: profile.max_input_bytes,
		});
	}
	let base = url::Url::parse(url)
		.map_err(|_| Error::UnsupportedUrl(url.to_owned()))?;
	if !matches!(base.scheme(), "http" | "https") || base.host_str().is_none() {
		return Err(Error::UnsupportedUrl(url.to_owned()));
	}
	let config = dom_smoothie::Config {
		candidate_select_mode: dom_smoothie::CandidateSelectMode::Readability,
		char_threshold: 500,
		n_top_candidates: 5,
		min_score_to_adjust: 5.0,
		disable_json_ld: false,
		keep_classes: false,
		max_elements_to_parse: profile.max_elements,
		classes_to_preserve: profile
			.preserved_classes
			.iter()
			.map(|class| (*class).to_owned())
			.collect(),
		readable_min_score: 20.0,
		readable_min_content_length: 140,
		text_mode: dom_smoothie::TextMode::Raw,
	};
	let document = dom_smoothie::dom_query::Document::from(html);
	markview_html::prepare(&document, &profile.limits())?;
	let canonical = declared_canonical(&document, &base);
	mark_title_headings(&document);
	let extracted = dom_smoothie::Readability::with_document(
		document,
		Some(url),
		Some(config),
	)?
	.extract()?;
	markview_html::check_dom_node_budget(
		&extracted.document,
		profile.max_dom_nodes,
	)?;
	let metadata =
		ArticleMetadata::from_extracted(&extracted, &base, canonical);

	let (document, diagnostics) = lower::article(
		&extracted,
		base,
		profile,
		&metadata.title,
		&metadata.final_url,
	)?;
	Ok(WebArticle {
		document,
		metadata: metadata.with_diagnostics(diagnostics),
		input_fingerprint: markview_document::stable_fingerprint(
			html.as_bytes(),
		),
	})
}

/// The page's declared canonical URL, resolved against the final URL.
fn declared_canonical(
	document: &dom_smoothie::dom_query::Document,
	base: &url::Url,
) -> Option<String> {
	let link = document.select("link[rel~=\"canonical\"]");
	let href = link.nodes().first()?.attr("href")?;
	base.join(href.trim()).ok().map(|url| url.to_string())
}

/// Marks every top-level heading as an article title candidate.
///
/// Readability may rename or nest the title heading it keeps, so lowering
/// recognizes it by this attribute instead of comparing any text.
fn mark_title_headings(document: &dom_smoothie::dom_query::Document) {
	for node in document.root().descendants() {
		if node.is_element()
			&& node
				.node_name()
				.is_some_and(|name| name.eq_ignore_ascii_case("h1"))
		{
			node.set_attr("data-mv-title", "1");
		}
	}
}

impl Profile {
	fn limits(&self) -> markview_html::Limits {
		markview_html::Limits {
			max_input_bytes: self.max_input_bytes,
			max_elements: self.max_elements,
			max_dom_nodes: self.max_dom_nodes,
			max_semantic_depth: self.max_semantic_depth,
			max_text_bytes: self.max_text_bytes,
			max_table_rows: self.max_table_rows,
			max_table_columns: self.max_table_columns,
			max_table_cells: self.max_table_cells,
			max_blocks: self.max_blocks,
		}
	}
}
impl From<markview_html::Error> for Error {
	fn from(value: markview_html::Error) -> Self {
		use markview_html::Error as Html;
		match value {
			Html::InputTooLarge { bytes, limit } => {
				Self::InputTooLarge { bytes, limit }
			}
			Html::TooManyElements { elements, limit } => {
				Self::TooManyElements { elements, limit }
			}
			Html::TooManyDomNodes { nodes, limit } => {
				Self::TooManyDomNodes { nodes, limit }
			}
			Html::TooManyBlocks { blocks, limit } => {
				Self::TooManyBlocks { blocks, limit }
			}
			Html::TooManyText { bytes, limit } => {
				Self::TooManyText { bytes, limit }
			}
			Html::TableTooLarge => Self::TableTooLarge,
			Html::DepthExceeded => Self::DepthExceeded,
		}
	}
}
