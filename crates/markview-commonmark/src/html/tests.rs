use super::*;

#[test]
fn tag_scanning_skips_html_comments() {
	for comment in ["<!-- <div> -->", "<!-- x > <div> -->", "<!-- </div> -->"] {
		let source = format!("{comment}<p>a</p>");
		let found: Vec<&str> = tags(&source)
			.map(|(start, len)| &source[start..start + len])
			.collect();
		assert_eq!(found, ["<p>", "</p>"], "{comment}");
	}
	// An unclosed comment swallows the rest of the block.
	assert!(tags("<!-- <div>").next().is_none());
}

#[test]
fn tag_scanning_skips_opaque_element_contents() {
	for body in [
		"<script></div></script>",
		"<style><div></style>",
		"<pre></div></pre>",
		"<textarea></div></textarea>",
		"<title></div></title>",
		"<svg></div></svg>",
		"<math></div></math>",
	] {
		let source = format!("{body}<p>a</p>");
		let found: Vec<&str> = tags(&source)
			.map(|(start, len)| &source[start..start + len])
			.collect();
		assert_eq!(found, ["<p>", "</p>"], "{body}");
	}
	// An unclosed opaque element swallows the rest of the block.
	assert!(tags("<pre></div>").next().is_none());
}

#[test]
fn a_stray_close_does_not_close_a_later_container() {
	assert!(!has_open_container("</div>\n"));
	assert!(has_open_container("</div>\n\n<div>\n"));
	assert!(has_open_container("<details>\n"));
}

#[test]
fn attribute_tokenization_preserves_html_whitespace_rules() {
	let tag = tokenize_tag("<details /\u{a0}open>").unwrap();
	assert!(tag.attr("open").is_none());
	assert_eq!(anchors("<a id='a&amp;b' name='c' id='d'>"), ["a&b", "c"]);
}
