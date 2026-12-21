use crate::style::Color;
use std::{ops::Range, sync::OnceLock};
#[cfg(test)]
use syntect::highlighting::ThemeSet;
use syntect::{easy::HighlightLines, parsing::SyntaxSet};
use two_face::theme::LazyThemeSet;

fn syntax_set() -> &'static SyntaxSet {
	static SET: OnceLock<SyntaxSet> = OnceLock::new();
	SET.get_or_init(two_face::syntax::extra_newlines)
}

fn lazy_theme_set() -> &'static LazyThemeSet {
	static SET: OnceLock<LazyThemeSet> = OnceLock::new();
	SET.get_or_init(|| LazyThemeSet::from(two_face::theme::extra()))
}

#[cfg(test)]
fn theme_set() -> &'static ThemeSet {
	static SET: OnceLock<ThemeSet> = OnceLock::new();
	SET.get_or_init(|| ThemeSet::from(&two_face::theme::extra()))
}

/// The bundled syntax-highlighting themes a reader may choose by name.
///
/// Themes are listed in `two_face`'s order.
/// The special value `"none"` disables syntax colors and is not in this list.
pub fn codeblock_themes() -> impl Iterator<Item = &'static str> {
	two_face::theme::EmbeddedLazyThemeSet::theme_names()
		.iter()
		.map(|name| name.as_name())
}

pub(crate) struct Highlighter {
	inner: Option<HighlightLines<'static>>,
}

impl Highlighter {
	pub(crate) fn new(language: &str, theme: Option<&str>) -> Self {
		if theme == Some("none") {
			return Self { inner: None };
		}
		let language = language.split(',').next().unwrap_or(language).trim();
		// The embedded set has no syntax for an unlabelled fence.
		if language.is_empty() {
			return Self { inner: None };
		}
		let syntax = syntax_set()
			.find_syntax_by_token(language)
			.or_else(|| syntax_set().find_syntax_by_name(language));
		let Some(syntax) = syntax else {
			return Self { inner: None };
		};
		let themes = lazy_theme_set();
		let theme = theme
			.and_then(|name| themes.get(name))
			.or_else(|| themes.get("InspiredGitHub"));
		Self {
			inner: theme.map(|theme| HighlightLines::new(syntax, theme)),
		}
	}

	pub(crate) fn colors_enabled(&self) -> bool {
		self.inner.is_some()
	}

	pub(crate) fn highlight(
		&mut self,
		line: &str,
		max_bytes: usize,
	) -> Vec<(Range<usize>, Option<Color>)> {
		// Regex backtracking is the risk here, and it grows with the input, so
		// an over-long line keeps its text and loses only its colors.
		if line.len() > max_bytes {
			return vec![(0..line.len(), None)];
		}
		let Some(highlighter) = &mut self.inner else {
			return vec![(0..line.len(), None)];
		};
		// A line comment's scope pops at the line terminator, so syntect must
		// see one: without it, the comment swallows every following line.
		let terminated = line.ends_with('\n');
		let buffer;
		let line = if terminated {
			line
		} else {
			buffer = format!("{line}\n");
			&buffer
		};
		let Ok(regions) = highlighter.highlight_line(line, syntax_set()) else {
			return vec![(0..line.len(), None)];
		};
		let end = line.len() - usize::from(!terminated);
		regions
			.into_iter()
			.scan(0, |offset, (style, text)| {
				let start = *offset;
				*offset += text.len();
				Some((
					start..*offset,
					Some(Color(
						(u32::from(style.foreground.r) << 24)
							| (u32::from(style.foreground.g) << 16)
							| (u32::from(style.foreground.b) << 8)
							| u32::from(style.foreground.a),
					)),
				))
			})
			.take_while(|(range, _)| range.start < end)
			.map(|(range, color)| (range.start..range.end.min(end), color))
			.collect()
	}
}

/// The fuzz harness runs this once per process so the first input of a
/// campaign does not pay each syntax's one-time parse-state build inside
/// the highlight worker, where the input budget would see it. Only the
/// `fuzz` feature builds this.
#[cfg(feature = "fuzz")]
pub fn prewarm_highlight() {
	let set = syntax_set();
	let themes = lazy_theme_set();
	// A campaign may select any theme, so warm every one before input timing.
	for name in themes.theme_names() {
		let _ = themes.get(name);
	}
	let theme = themes
		.get("InspiredGitHub")
		.or_else(|| themes.theme_names().find_map(|name| themes.get(name)))
		.expect("the theme set is non-empty");
	for syntax in set.syntaxes() {
		let mut lines = HighlightLines::new(syntax, theme);
		let _ = lines.highlight_line("x\n", set);
	}
}

#[cfg(test)]
mod tests {
	#[test]
	fn offered_themes_cover_the_embedded_theme_set() {
		let themes: Vec<_> = super::codeblock_themes().collect();
		let set = super::theme_set();
		assert_eq!(themes.len(), set.themes.len());
		assert_eq!(
			themes
				.iter()
				.copied()
				.collect::<std::collections::HashSet<_>>()
				.len(),
			themes.len()
		);
		assert!(themes.contains(&"InspiredGitHub"));
		for name in themes {
			assert!(set.themes.contains_key(name), "missing theme {name}");
		}
	}

	#[test]
	fn lazy_themes_match_eager_colors_and_fallbacks() {
		let eager = &super::theme_set().themes;
		let lazy = super::lazy_theme_set();
		assert!(lazy.theme_names().eq(eager.keys().map(String::as_str)));
		let rust = super::syntax_set().find_syntax_by_token("rust").unwrap();
		let themes = super::codeblock_themes().map(Some).chain([
			None,
			Some(""),
			Some("inspiredgithub"),
			Some("unknown"),
			Some("NONE"),
		]);
		for key in themes {
			assert_eq!(
				key.and_then(|k| lazy.get(k)),
				key.and_then(|k| eager.get(k))
			);
			let theme = key
				.and_then(|name| eager.get(name))
				.unwrap_or(&eager["InspiredGitHub"]);
			let mut expected = super::Highlighter {
				inner: Some(super::HighlightLines::new(rust, theme)),
			};
			let mut actual = super::Highlighter::new("rust", key);
			for line in ["fn x() { /* comment", "*/ let a = 1; }"] {
				assert_eq!(
					actual.highlight(line, 1024),
					expected.highlight(line, 1024),
					"{key:?}"
				);
			}
		}
	}

	#[test]
	fn disabling_syntax_colors_preserves_code_text() {
		let line = "let ink = 42; // black and white";
		let mut highlighter = super::Highlighter::new("rust", Some("none"));
		assert_eq!(
			highlighter.highlight(line, 1024),
			vec![(0..line.len(), None)]
		);
		assert!(
			super::Highlighter::new("rust", None)
				.highlight(line, 1024)
				.iter()
				.any(|(_, color)| color.is_some())
		);
	}

	#[test]
	fn only_known_syntax_tokens_with_a_theme_need_color_work() {
		use super::{Highlighter, syntax_set};
		assert!(syntax_set().find_syntax_by_token("").is_none());
		assert!(syntax_set().find_syntax_by_name("").is_none());
		for language in ["", " ", ",ignore", "absent-mv-language"] {
			assert!(!Highlighter::new(language, None).colors_enabled());
		}
		assert!(!Highlighter::new("rust", Some("none")).colors_enabled());
		assert!(
			Highlighter::new("rust,ignore", Some("missing")).colors_enabled()
		);
	}
}
