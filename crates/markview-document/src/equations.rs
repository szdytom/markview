//! Source-level equation commands shared by the anchor index and layout.
use std::ops::Range;

/// Distinguish a suppressed label from a numbered definition with the same name.
pub fn anchor(name: &str, formula: u64) -> String {
	format!("mv-equation-{:016x}", crate::fingerprint(&(formula, name)))
}

/// Leave comments, escaped commands and verbatim text to RaTeX's lexer.
fn argument(
	lexer: &mut ratex_lexer::Lexer<'_>,
	tag: bool,
) -> Option<Range<usize>> {
	let mut open = lexer.next_span();
	if tag && open.text == "*" {
		open = lexer.next_span();
		if open.text == " " {
			open = lexer.next_span();
		}
	}
	if open.text != "{" {
		return (tag && !open.is_eof && open.text != "}")
			.then_some(open.loc.start..open.loc.end);
	}
	group_end(lexer).map(|end| open.loc.end..end)
}

fn group_end(lexer: &mut ratex_lexer::Lexer<'_>) -> Option<usize> {
	let mut depth = 0;
	loop {
		let token = lexer.next_span();
		match token.text {
			"EOF" => return None,
			"{" => depth += 1,
			"}" if depth == 0 => return Some(token.loc.start),
			"}" => depth -= 1,
			_ => {}
		}
	}
}

/// A definition's replacement text is not an occurrence of its commands.
fn skip_definition<'a>(
	source: &'a str,
	cmd: &str,
	lexer: &mut ratex_lexer::Lexer<'a>,
) -> Option<&'a str> {
	let name = argument(lexer, true)?;
	if cmd == r"\let" {
		let mut token = lexer.next_span();
		if token.text == "=" {
			token = lexer.next_span();
			if token.text == " " {
				lexer.next_span();
			}
		}
		return Some(&source[name]);
	}
	loop {
		match lexer.next_span().text {
			"EOF" => break,
			"{" => {
				group_end(lexer);
				break;
			}
			_ => {}
		}
	}
	Some(source[name].trim())
}

/// Use the same token text as `MacroExpander::consume_arg`.
fn key(source: &str) -> String {
	let mut lexer = ratex_lexer::Lexer::new(source);
	let mut key = String::new();
	loop {
		let token = lexer.next_span();
		if token.is_eof {
			return key;
		}
		key.push_str(token.text);
	}
}

/// Each alignment cell has its own macro scope.
fn end_scope(
	cmd: &str,
	environments: &mut Vec<bool>,
	hidden: &mut [Option<usize>],
) {
	let close = matches!(cmd, "}" | r"\end" | r"\endgroup");
	if !environments.is_empty() && (close || environments.last() == Some(&true))
	{
		for slot in hidden {
			slot.take_if(|at| *at == environments.len());
		}
		if close {
			environments.pop();
		}
	}
}

/// Visit equation commands and return macro names defined by the formula.
pub fn visit(
	source: &str,
	mut visit: impl FnMut(&str, &str, Range<usize>),
) -> Vec<&str> {
	let mut definitions = Vec::new();
	let mut lexer = ratex_lexer::Lexer::new(source);
	// Only the outermost definition of each command affects visibility.
	let mut environments = Vec::new();
	let mut hidden = [None; 3];
	let commands = [r"\label", r"\ref", r"\eqref"];
	let mut global = false;
	loop {
		let token = lexer.next_span();
		match token.text {
			"EOF" => break,
			r"\global" => global = true,
			cmd @ (r"\let" | r"\def" | r"\edef" | r"\gdef" | r"\xdef"
			| r"\newcommand" | r"\renewcommand" | r"\providecommand") => {
				if let Some(name) = skip_definition(source, cmd, &mut lexer) {
					definitions.push(name);
					let Some(i) = commands.iter().position(|c| *c == name)
					else {
						global = false;
						continue;
					};
					if global || matches!(cmd, r"\gdef" | r"\xdef") {
						hidden[i] = Some(0);
					} else {
						hidden[i].get_or_insert(environments.len());
					}
				}
				global = false;
			}
			"{" | r"\begin" | r"\begingroup" => {
				environments.push(token.text == r"\begin")
			}
			"}" | r"\end" | r"\endgroup" | "&" | r"\\" | r"\cr" => {
				end_scope(token.text, &mut environments, &mut hidden);
			}
			cmd @ (r"\label" | r"\ref" | r"\eqref" | r"\tag") => {
				let index = commands.iter().position(|c| *c == cmd);
				if index.is_some_and(|i| hidden[i].is_some()) {
					continue;
				}
				let Some(range) = argument(&mut lexer, cmd == r"\tag") else {
					break;
				};
				if index.is_some() {
					visit(
						cmd,
						&key(&source[range]),
						token.loc.start..lexer.pos(),
					);
				}
			}
			_ => {}
		}
	}
	definitions
}

pub(crate) fn visit_anchors(source: &str, mut register: impl FnMut(String)) {
	if source.contains(r"\label") {
		let formula = crate::fingerprint(&source);
		visit(source, |cmd, name, _| {
			if cmd == r"\label" {
				register(anchor(name, formula));
			}
		});
	}
}

/// Preserve row directives inside groups for a second RaTeX parse.
pub fn group_directives(source: &str) -> String {
	let mut lexer = ratex_lexer::Lexer::new(source);
	let mut grouped = String::with_capacity(source.len());
	let mut pos = 0;
	loop {
		let token = lexer.next_span();
		match token.text {
			"EOF" => break,
			r"\tag" => {
				argument(&mut lexer, true);
			}
			r"\notag" | r"\nonumber" => {}
			_ => continue,
		}
		grouped.push_str(&source[pos..token.loc.start]);
		grouped.push('{');
		pos = lexer.pos();
		grouped.push_str(&source[token.loc.start..pos]);
		grouped.push('}');
	}
	grouped.push_str(&source[pos..]);
	grouped
}
