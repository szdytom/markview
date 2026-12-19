//! HTML tokens embedded between Markdown siblings.
use html5ever::tokenizer::{
	BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer,
};
use markview_document::TextStyle;
use std::cell::Cell;

#[derive(Default)]
struct SingleTag(Cell<Option<Tag>>);
impl TokenSink for SingleTag {
	type Handle = ();
	fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
		if let Token::TagToken(tag) = token {
			self.0.set(Some(tag));
		}
		TokenSinkResult::Continue
	}
}

/// A single Comrak tag, without HTML tree construction or implied elements.
pub struct HtmlTag(Tag);

impl HtmlTag {
	pub fn name(&self) -> &str {
		&self.0.name
	}
	pub fn aria_hidden(&self) -> bool {
		self.attr("aria-hidden")
			.is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
	}

	pub fn closing(&self) -> bool {
		self.0.kind == TagKind::EndTag
	}
	pub fn self_closing(&self) -> bool {
		self.0.self_closing
	}
	pub fn is_void(&self) -> bool {
		matches!(
			self.name(),
			"area"
				| "base"
				| "basefont"
				| "bgsound"
				| "br"
				| "col"
				| "embed"
				| "frame"
				| "hr"
				| "img"
				| "input"
				| "keygen"
				| "link"
				| "meta"
				| "param"
				| "source"
				| "track"
				| "wbr"
		)
	}
	pub fn attr(&self, name: &str) -> Option<&str> {
		self.0
			.attrs
			.iter()
			.find(|a| &*a.name.local == name)
			.map(|a| a.value.as_ref())
	}
}

pub fn tokenize_tag(text: &str) -> Option<HtmlTag> {
	let input = BufferQueue::default();
	input.push_back(text.into());
	let tokenizer = Tokenizer::new(SingleTag::default(), Default::default());
	let _ = tokenizer.feed(&input);
	tokenizer.end();
	tokenizer.sink.0.take().map(HtmlTag)
}

/// Elements whose content the reader never lowers as text.
pub fn is_skipped_inline(name: &str) -> bool {
	matches!(
		name,
		"style"
			| "title"
			| "template"
			| "noscript"
			| "iframe"
			| "xmp"
			| "noembed"
			| "noframes"
			| "object"
			| "embed"
			| "video"
			| "audio"
			| "input"
			| "button"
			| "select"
			| "textarea"
	)
}

/// Apply a visual style and report whether a matching end tag restores it.
pub fn apply_style(name: &str, style: &mut TextStyle) -> bool {
	match name {
		"strong" | "b" => style.bold = true,
		"em" | "i" | "cite" | "dfn" | "var" => style.italic = true,
		"del" | "s" | "strike" => style.strike = true,
		"mark" => style.mark = true,
		"code" | "kbd" | "samp" | "tt" => style.code = true,
		"sup" => style.superscript = true,
		"sub" => style.subscript = true,
		_ => return false,
	}
	true
}

/// HTML5 copies formatting attributes when it reconstructs an unclosed link.
/// Mark source tokens before tree construction so all copies share one origin.
pub(crate) const ORIGIN: &str = "data-mv-link-origin";

struct LinkOrigins<S> {
	tree: S,
	next: Cell<usize>,
}

impl<S: TokenSink> TokenSink for LinkOrigins<S> {
	type Handle = S::Handle;

	fn process_token(
		&self,
		mut token: Token,
		line: u64,
	) -> TokenSinkResult<Self::Handle> {
		if let Token::TagToken(tag) = &mut token
			&& tag.kind == TagKind::StartTag
			&& tag.name == html5ever::local_name!("a")
			&& !self.adjusted_current_node_present_but_not_in_html_namespace()
		{
			tag.attrs.retain(|a| &*a.name.local != ORIGIN);
			let index = self.next.get();
			self.next.set(index + 1);
			tag.attrs.push(html5ever::Attribute {
				name: html5ever::QualName::new(
					None,
					html5ever::ns!(),
					ORIGIN.into(),
				),
				value: index.to_string().into(),
			});
		}
		self.tree.process_token(token, line)
	}

	fn end(&self) {
		self.tree.end()
	}

	fn adjusted_current_node_present_but_not_in_html_namespace(&self) -> bool {
		self.tree
			.adjusted_current_node_present_but_not_in_html_namespace()
	}
}

/// Use the same body context and options as `dom_query::Document::fragment`.
pub(crate) fn fragment(html: &str) -> dom_query::Document {
	use html5ever::{QualName, TokenizerResult, local_name, ns};
	let mut options = html5ever::ParseOpts::default();
	options.tree_builder.scripting_enabled = false;
	options.tree_builder.drop_doctype = true;
	let parser = html5ever::parse_fragment(
		dom_query::Document::fragment_sink(),
		options,
		QualName::new(None, ns!(html), local_name!("body")),
		Vec::new(),
		false,
	);
	let sink = LinkOrigins {
		tree: parser.tokenizer.sink,
		next: Cell::new(0),
	};
	let tokenizer = Tokenizer::new(sink, Default::default());
	let input = parser.input_buffer;
	input.push_back(html.into());
	while !matches!(tokenizer.feed(&input), TokenizerResult::Done) {}
	tokenizer.end();
	tokenizer.sink.tree.sink
}
