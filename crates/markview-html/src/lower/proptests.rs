use super::*;
use proptest::prelude::*;
use std::collections::HashSet;
proptest! {
	#[test]
	fn colliding_table_spans_clip_to_the_first_free_slot(
		columns in 1usize..9, height in 1usize..6, start in any::<usize>(), rows in any::<usize>(), span in any::<usize>(), occupied in prop::collection::vec(any::<bool>(), 40),
	) {
		let start = start % (columns + 1);
		let rows = 1 + rows % height;
		let span = 1 + span % columns;
		let blocked: HashSet<_> = (0..height).flat_map(|row| (0..columns).map(move |column| (row, column))).filter(|&(row, column)| occupied[row * columns + column]).collect();
		let free = |column, rows, span| column + span <= columns && (0..rows).all(|row| (column..column + span).all(|column| !blocked.contains(&(row, column))));
		let expected = (start..columns).find(|&column| !blocked.contains(&(0, column))).map(|column| {
			let width = (column..columns).take_while(|&column| !blocked.contains(&(0, column))).count();
			let colspan = width.min(span).min(columns - column);
			let rowspan = (0..rows).take_while(|&row| (column..column + colspan).all(|column| !blocked.contains(&(row, column)))).count();
			(column, rowspan, colspan)
		});
		prop_assert_eq!(fit_span(start, rows, span, columns, free), expected);
	}
	#[test]
	fn html_whitespace_models_preserve_nonbreaking_and_non_ascii_spaces(
		parts in prop::collection::vec(0usize..15, 0..64),
	) {
		let alphabet = ['\t', '\n', '\u{c}', '\r', ' ', 'a', '中', '😀', '\u{a0}', '\u{2003}', '|', '&', '<', '>', '\u{b}'];
		let text: String = parts.into_iter().map(|index| alphabet[index]).collect();
		let blank = |ch: char| ch.is_ascii_whitespace();
		let expected = text.split(blank).filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ");
		let mut inline = expected;
		if text.chars().next().is_some_and(blank) && !inline.is_empty() { inline.insert(0, ' '); }
		if text.chars().next_back().is_some_and(blank) { inline.push(' '); }
		prop_assert_eq!(collapse_inline_space(&text), inline);
	}
}

#[test]
fn math_delimiters_require_two_non_overlapping_ends_and_strip_only_once() {
	for (source, expected) in [
		("$", "$"),
		("$$", ""),
		("$$$", "$"),
		("$$$$", ""),
		("$中$", "中"),
		(r"\(é\)", "é"),
		(r"\[x\]", "x"),
		(r"\(x\]", r"\(x\]"),
		(r"\[", r"\["),
		("$$x$", "$x"),
		("$$$x$$$", "$x$"),
	] {
		assert_eq!(strip_delimiters(source), expected, "{source:?}");
	}
}
