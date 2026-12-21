use markview_commonmark::{parse, parse_prefix};
use std::sync::Arc;

#[test]
fn complete_prefix_keeps_nested_sources_and_document_identity() {
	for eol in ["\n", "\r", "\r\n"] {
		let head = "# Notes\n\n> - **mixed** 中文\n> - [linked](https://example.org)\n".replace('\n', eol);
		let full =
			Arc::<str>::from(format!("{head}{eol}Later paragraph.{eol}"));
		let prefix = parse_prefix(&full, head.find("linked").unwrap()).unwrap();
		let expected = parse(head);
		assert!(Arc::ptr_eq(&prefix.source, &full));
		assert_eq!(
			prefix.document.content_key(),
			expected.document.content_key()
		);
		assert_eq!(prefix.map.revision(), Some(prefix.document.revision()));
		assert_eq!(prefix.map.blocks(), expected.map.blocks());
		for entry in prefix.map.blocks() {
			assert!(prefix.document.block(entry.block).is_some());
		}
	}
}

#[test]
fn withholding_a_footnote_filters_its_descendants_from_the_map() {
	let s = Arc::<str>::from(
		"See the note[^n].\n\n[^n]: A nested *remark*.\n\nLater paragraph.\n",
	);
	let prefix = parse_prefix(&s, s.find("remark").unwrap()).unwrap();
	assert_eq!(prefix.blocks().len(), 1);
	assert_eq!(prefix.map.revision(), Some(prefix.document.revision()));
	for entry in prefix.map.blocks() {
		assert!(prefix.document.block(entry.block).is_some());
	}
}
