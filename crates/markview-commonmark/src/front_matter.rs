//! YAML front matter: the body between the delimiters, kept as source.
//!
//! Nothing here reads the YAML. A reader shows it as a `yaml` code block, as
//! the honest rendering of text whose structure is the author's, and parsing
//! it would put a whole map expansion between a document and the reader for a
//! result the page does not draw.

/// The language the front-matter source is drawn and highlighted as.
pub(crate) const LANGUAGE: &str = "yaml";
pub(super) const DELIMITER: &str = "---";

pub(super) fn is_delimiter_line(line: &str) -> bool {
	line.trim_end_matches([' ', '\t']) == DELIMITER
}

/// What a front-matter block holds.
pub(super) enum Content {
	/// No entries, so there is nothing to draw.
	Empty,
	/// The YAML between the delimiters, as source.
	Source(String),
}

/// Read the payload comrak hands over, delimiters included.
impl Content {
	/// The YAML payload, if there is one.
	pub(super) fn into_yaml(self) -> Option<String> {
		match self {
			Self::Empty => None,
			Self::Source(yaml) => Some(yaml),
		}
	}
}

pub(super) fn parse(source: &str) -> Content {
	let yaml = strip(source).trim_end();
	if yaml.trim().is_empty() {
		Content::Empty
	} else {
		Content::Source(yaml.to_owned())
	}
}

/// The YAML between the first and last lines of Comrak's front matter node.
fn strip(source: &str) -> &str {
	let opening_end = source.find(['\r', '\n']).unwrap();
	let body = &source[opening_end..];
	let body = body.strip_prefix("\r\n").unwrap_or(&body[1..]);
	body.trim_end_matches(['\r', '\n'])
		.rsplit_once(['\r', '\n'])
		.map_or("", |(yaml, _)| yaml)
}
