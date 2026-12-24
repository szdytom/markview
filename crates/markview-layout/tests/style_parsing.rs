use markview_layout::style::StylesheetSource;

#[test]
fn mvss_v3_requires_an_explicit_upgrade() {
	let old = "format_version=3\nversion=1\n[mermaid]\npie_opacity=0.9";
	let error = StylesheetSource::parse(old).unwrap_err().to_string();
	assert!(error.contains("expected 4, found 3"), "{error}");
	assert!(error.contains("mvss-v4-upgrade.md"), "{error}");
}

#[test]
fn mvss_v4_rejects_every_removed_mermaid_field() {
	for field in [
		"tertiary_color",
		"edge_label_background",
		"sequence_note_border",
		"sequence_activation_fill",
		"sequence_activation_border",
		"git_inv_colors",
		"git_branch_label_colors",
		"git_commit_label_color",
		"git_commit_label_background",
		"git_tag_label_color",
		"git_tag_label_background",
		"git_tag_label_border",
		"pie_title_text_size",
		"pie_title_text_color",
		"pie_section_text_size",
		"pie_section_text_color",
		"pie_legend_text_size",
		"pie_legend_text_color",
		"pie_stroke_color",
		"pie_stroke_width",
		"pie_outer_stroke_width",
		"pie_outer_stroke_color",
		"pie_opacity",
	] {
		let source =
			format!("format_version=4\nversion=1\n[mermaid]\n{field}=1");
		let error =
			format!("{:#}", StylesheetSource::parse(&source).unwrap_err());
		assert!(
			error.contains("unknown field") && error.contains(field),
			"{error}"
		);
	}
}

#[test]
fn mvss_v4_series_palettes_require_exactly_eight_colors() {
	for field in ["git_colors", "pie_colors"] {
		for count in [7, 8, 9, 12] {
			let colors = vec!["'#123456'"; count].join(", ");
			let source = format!(
				"format_version=4\nversion=1\n[mermaid]\n{field}=[{colors}]"
			);
			let result = StylesheetSource::parse(&source);
			if count == 8 {
				result.unwrap();
			} else {
				let error = format!("{:#}", result.unwrap_err());
				assert!(
					error.contains(field) && error.contains("eight colors"),
					"{error}"
				);
			}
		}
	}
}

fn parse_rule(
	when: &str,
	declaration: &str,
) -> anyhow::Result<StylesheetSource> {
	StylesheetSource::parse(&format!(
		"format_version=4\nversion=0\n[[rule]]\nwhen=[{when}]\n{declaration}"
	))
}

#[test]
fn restricted_rule_fields_do_not_fall_back() {
	for (when, allowed, rejected) in [
		("'tab_preview'", "radius=2", "color='#123456'"),
		("'scrollbar'", "thickness=2", "radius=2"),
		("'selection'", "background='#123456'", "color='#123456'"),
		("'caption'", "source='alt'", "letter_spacing=0.1"),
		("'placeholder'", "size=12", "line_height=1.5"),
		("'img'", "padding=2", "color='#123456'"),
		("'hr'", "border_width=2", "padding=2"),
		("'math'", "size=12", "background='#123456'"),
		("'page'", "background='#123456'", "color='#123456'"),
		("'page_header'", "size=12", "background='#123456'"),
		("'page_footer'", "size=12", "line_height=1.5"),
		("'page_number'", "size=12", "letter_spacing=0.1"),
		("'error'", "show=true", "letter_spacing=0.1"),
	] {
		parse_rule(when, allowed)
			.unwrap_or_else(|error| panic!("{when}: {allowed}: {error}"));
		assert!(parse_rule(when, rejected).is_err(), "{when}: {rejected}");
	}
}

#[test]
fn restricted_rule_fields_follow_condition_precedence() {
	for (when, allowed, rejected) in [
		("'tab_preview','scrollbar'", "radius=2", "thickness=2"),
		(
			"'scrollbar','selection'",
			"thumb='#123456'",
			"background='#123456'",
		),
		(
			"'selection','caption'",
			"background='#123456'",
			"source='alt'",
		),
		(
			"'caption','placeholder'",
			"source='alt'",
			"letter_spacing=0.1",
		),
		("'placeholder','img'", "color='#123456'", "padding=2"),
		("'img','hr'", "padding=2", "color='#123456'"),
		("'hr','math'", "space_before=2", "size=12"),
		("'math','page'", "size=12", "background='#123456'"),
		("'math','error'", "show=true", "padding=2"),
		("'page','page_header'", "size=12", "background='#123456'"),
		("'page','page_footer'", "size=12", "background='#123456'"),
		("'page','page_number'", "size=12", "background='#123456'"),
		("'page','error'", "background='#123456'", "show=true"),
		("'page_header','error'", "size=12", "show=true"),
		("'ui','error'", "show=true", "shadow='#123456'"),
	] {
		parse_rule(when, allowed)
			.unwrap_or_else(|error| panic!("{when}: {allowed}: {error}"));
		assert!(parse_rule(when, rejected).is_err(), "{when}: {rejected}");
	}
}

#[test]
fn math_tag_align_accepts_compact_or_right_only_on_math() {
	for (when, declaration, valid) in [
		("'math'", "tag_align='compact'", true),
		("'math'", "tag_align='right'", true),
		("'math'", "tag_align='center'", false),
		("'math','error'", "tag_align='right'", false),
		("'p'", "tag_align='right'", false),
		("'body'", "tag_align='right'", false),
	] {
		assert_eq!(
			parse_rule(when, declaration).is_ok(),
			valid,
			"{when}: {declaration}"
		);
	}
}

#[test]
fn generic_rule_fields_preserve_scope() {
	for (when, declaration, valid) in [
		("'enum'", "numbering='1.'", true),
		("'enum','list_item'", "numbering='1.'", false),
		("'enum'", "align='left'", true),
		("'enum','list_item'", "align='left'", false),
		("'front_matter'", "show=true", true),
		("'front_matter','strong'", "show=true", false),
		("'code_block'", "theme='base16-ocean.dark'", true),
		("'code_block','strong'", "theme='base16-ocean.dark'", false),
		("'code_block'", "wrap=true", true),
		("'code_block','label'", "wrap=true", false),
		("'body'", "size=12", false),
		("'p'", "size=12", true),
		("'preview'", "background='#ffeecc'", true),
		("'preview'", "padding=0.75", true),
		("'preview','p'", "line_height=1.5", true),
		("'preview','p'", "color='#123456'", true),
		("'p'", "padding=2", true),
		("'code'", "padding=2", true),
		("'em'", "padding=2", false),
		("'task_marker'", "radius=2", true),
		("'task_marker'", "padding=2", false),
		("'task_marker'", "accent='#123456'", true),
		("'p'", "accent='#123456'", false),
		("'p'", "border_edges=[1,2,3,4]", true),
		("'code'", "border_edges=[1,2,3,4]", false),
		("'p'", "orphans=2", true),
		("'em'", "orphans=2", false),
	] {
		let result = parse_rule(when, declaration);
		assert_eq!(result.is_ok(), valid, "{when}: {declaration}: {result:?}");
	}
}

#[test]
fn unsupported_rule_fields_report_the_requested_name() {
	for condition in
		["tab_preview", "scrollbar", "selection", "img", "hr", "page"]
	{
		for key in [
			"top_edge",
			"bottom_edge",
			"background_top_edge",
			"background_bottom_edge",
			"baseline",
			"unknown_field",
		] {
			let error =
				parse_rule(&format!("'{condition}'"), &format!("{key}=0"))
					.unwrap_err();
			assert_eq!(
				error.to_string(),
				format!("rule [{condition}].{key}: unsupported field")
			);
		}
	}
	assert_eq!(
		parse_rule("'p'", "unknown_field=0")
			.unwrap_err()
			.to_string(),
		"rule [p].unknown_field: unsupported field"
	);
}

#[test]
fn justification_requires_a_paragraph_or_heading() {
	for when in ["'p'", "'h1'", "'h6'", "'blockquote','p','first_child'"] {
		parse_rule(when, "justify=false\ntracking_min=-1.0\ntracking_max=1.0")
			.unwrap();
	}
	for when in [
		"'body'",
		"'code_block'",
		"'p','strong'",
		"'h1','link'",
		"'marker'",
	] {
		for field in ["justify=true", "tracking_min=0", "tracking_max=0"] {
			assert!(parse_rule(when, field).is_err(), "{when} {field}");
		}
	}
	for field in ["justify=1", "tracking_min=nan", "tracking_max=inf"] {
		assert!(parse_rule("'p'", field).is_err(), "{field}");
	}
}

proptest::proptest! {
	#[test]
	fn tracking_bounds_match_reader_settings(min in -1.5f32..0.5, max in -0.5f32..1.5) {
		let limits = markview_layout::JustificationLimits {
			tracking_min: min,
			tracking_max: max,
			..Default::default()
		};
		let fields = format!("tracking_min={min:?}\ntracking_max={max:?}");
		proptest::prop_assert_eq!(parse_rule("'p'", &fields).is_ok(), limits.is_valid());
	}
}
