use markview_layout::style::{MediaContext, Stylesheet, StylesheetSource};
use std::{path::Path, sync::Arc};

#[test]
fn named_sheets_match_independent_source_and_media_resolution() {
	let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("styles");
	for id in Stylesheet::bundled_ids() {
		let text =
			std::fs::read_to_string(directory.join(format!("{id}.mvss.toml")))
				.unwrap();
		let expected = Arc::new(StylesheetSource::parse(&text).unwrap());
		let rules = Stylesheet::named_rules(id).unwrap();
		let raw = StylesheetSource::named_rules(id).unwrap();
		assert_eq!(raw, expected, "{id}");
		assert_eq!(*rules, expected.resolve(MediaContext::default()), "{id}");
		assert!(Arc::ptr_eq(&rules, &Stylesheet::named_rules(id).unwrap()));
		assert!(Arc::ptr_eq(
			&raw,
			&StylesheetSource::named_rules(id).unwrap()
		));
	}
	for id in ["", "builtin", "LIGHT", "absent"] {
		assert!(StylesheetSource::named_rules(id).is_none());
		assert!(Stylesheet::named_rules(id).is_none());
	}
}
