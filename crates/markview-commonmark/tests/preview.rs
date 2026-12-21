use markview_commonmark::{Dialect, parse_preview_with, parse_with};
use std::sync::Arc;

#[test]
fn a_preview_withholds_partial_containers_and_their_maps() {
	for eol in ["\n", "\r", "\r\n"] {
		for tail in [
			"- first\n\n  continued\n\n- last",
			"~~~rust\nbegin\n\nend\n~~~",
			"    indented\n\n    still indented",
			"- ![here](a.png)\n\n  ![below](b.png)",
		] {
			let text: Arc<str> = format!(
				"# Start\n\n> A [link](local).\n\n{tail}\n\nLater text.\n"
			)
			.replace('\n', eol)
			.into();
			let cut = text.find(tail.lines().next().unwrap()).unwrap() + 2;
			let p = parse_preview_with(&text, cut, Dialect::default()).unwrap();
			let full = parse_with(text.clone(), Dialect::default());
			assert_eq!(p.blocks(), &full.blocks()[..2]);
			assert!(Arc::ptr_eq(&p.source, &text));
			assert_eq!(p.map.revision(), Some(p.document.revision()));
			for entry in p.map.blocks() {
				assert!(p.document.block(entry.block).is_some());
				assert_eq!(full.map.block(entry.block), Some(entry));
			}
		}
	}
}

#[test]
fn a_preview_waits_for_references_resolved_later_in_the_document() {
	for def in [
		"[x]:\n  /here",
		"- [x]: /here",
		"> [x]: /here",
		"<!--\n\n[x]: /ignored\n\n-->",
		"~~~\n\n[x]: /no\n\n~~~",
		"[^x]: note",
	] {
		let text: Arc<str> =
			format!("See [x] and ![item][x].\n\nFollowing.\n\n{def}\n").into();
		let cut = text.find("Following").unwrap();
		assert!(parse_preview_with(&text, cut, Dialect::default()).is_none());
	}
}

#[test]
fn a_preview_skips_a_single_group_and_a_cut_at_the_end() {
	let text: Arc<str> = "long single paragraph\nwith another line\n".into();
	for n in [0, 8, text.len(), text.len() + 1] {
		assert!(parse_preview_with(&text, n, Dialect::default()).is_none());
	}
	let text: Arc<str> = "first paragraph\n\nsecond paragraph\n".into();
	assert!(parse_preview_with(&text, 1, Dialect::default()).is_none());
}
