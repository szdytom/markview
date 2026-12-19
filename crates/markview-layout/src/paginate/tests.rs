use super::*;

#[test]
fn explicit_widows_and_keep_together_survive_nested_layout() {
	let source = format!(
		"{}\n\n> {}\n",
		"Introduction. ".repeat(20),
		"A quoted paragraph with several lines. ".repeat(12)
	);
	let document = markview_commonmark::parse(source);
	let mut sheet = (*Stylesheet::bundled(false)).clone();
	sheet.merge(&Stylesheet::parse("format_version=4\nversion=1\n[[rule]]\nwhen=['p']\norphans=3\nwidows=3\n[[rule]]\nwhen=['blockquote']\nkeep_together=true").unwrap());
	let options = LayoutOptions {
		width: 350.0,
		stylesheet: std::sync::Arc::new(sheet),
		..Default::default()
	};
	let snapshot = LayoutEngine::new().layout(&document, &options);
	let quote_height = snapshot.blocks[1].height();
	let page = geometry(quote_height + 10.0);
	let pagination = paginate(&document, &snapshot, &page);
	assert_eq!(items_of(&pagination, 1).len(), 1);
	assert!(items_of(&pagination, 1)[0].0 > 0);
	assert_fragments_are_sound(&pagination, &page);
	let small = geometry(120.0);
	let split = paginate(&document, &snapshot, &small);
	assert!(items_of(&split, 1).len() > 1);
	assert_fragments_are_sound(&split, &small);
}
use crate::{
	image::{ImageInfo, ImageSnapshot},
	layout::{LayoutEngine, LayoutOptions},
	shaping::TextShaper,
	style::Stylesheet,
};

fn layout(
	source: &str,
	width: f32,
) -> (markview_commonmark::MarkdownParse, LayoutSnapshot) {
	layout_with(source, width, &Default::default())
}

fn layout_with(
	source: &str,
	width: f32,
	images: &ImageSnapshot,
) -> (markview_commonmark::MarkdownParse, LayoutSnapshot) {
	let document = markview_commonmark::parse(source);
	let options = LayoutOptions {
		width,
		codeblock_wrap: true,
		..Default::default()
	};
	let snapshot =
		LayoutEngine::new().layout_with_images(&document, &options, images);
	(document, snapshot)
}

/// A page whose text area is exactly `height` pixels tall.
fn geometry(height: f32) -> PageGeometry {
	let margin = 40.0;
	PageGeometry {
		width_pt: 500.0,
		height_pt: height * PT_PER_PX + margin * 2.0,
		margin_pt: [margin; 4],
	}
}

/// The items one block occupies, page by page, in reading order.
fn items_of(pagination: &Pagination, block: usize) -> Vec<(usize, PageItem)> {
	pagination
		.pages
		.iter()
		.enumerate()
		.flat_map(|(page, items)| {
			items
				.iter()
				.filter(|item| item.block == block)
				.map(move |item| (page, item.clone()))
		})
		.collect()
}

fn assert_fragments_are_sound(
	pagination: &Pagination,
	geometry: &PageGeometry,
) {
	let (_, content) = geometry.text_px();
	for (page, items) in pagination.pages.iter().enumerate() {
		for item in items {
			assert!(item.bands.start < item.bands.end, "empty fragment");
			let height = (item.bottom - item.top) * item.scale;
			assert!(
				item.y + height <= content + 0.5,
				"page {page} fragment overflows: {:.1} + {:.1} > {content}",
				item.y,
				height
			);
		}
	}
}

#[test]
fn a_long_paragraph_splits_between_lines_without_losing_any() {
	let (document, snapshot) = layout(&"word ".repeat(1_200), 300.0);
	let geometry = geometry(200.0);
	let pagination = paginate(&document, &snapshot, &geometry);
	assert!(pagination.pages.len() > 2, "{}", pagination.pages.len());
	assert_fragments_are_sound(&pagination, &geometry);
	let items = items_of(&pagination, 0);
	let mut expected = 0;
	for (_, item) in &items {
		assert_eq!(item.bands.start, expected, "bands must stay contiguous");
		expected = item.bands.end;
		// Two lines stay together on each side of a break.
		assert!(item.bands.len() >= 2, "{:?}", item.bands);
	}
	let firsts = items.iter().filter(|(_, item)| item.first).count();
	let lasts = items.iter().filter(|(_, item)| item.last).count();
	assert_eq!(firsts, 1, "one fragment starts the block");
	assert_eq!(lasts, 1, "one fragment ends the block");
	let total: usize = items.iter().map(|(_, item)| item.bands.len()).sum();
	assert!(total > 10, "the paragraph should span many lines: {total}");
}

#[test]
fn a_split_paragraph_keeps_two_lines_on_each_side() {
	let source = format!(
		"{}\n\n{}",
		"filler ".repeat(600),
		"one two three four five six seven eight nine ten eleven twelve \
		 thirteen fourteen fifteen sixteen seventeen eighteen"
	);
	let (document, snapshot) = layout(&source, 300.0);
	let geometry = geometry(200.0);
	let pagination = paginate(&document, &snapshot, &geometry);
	assert_fragments_are_sound(&pagination, &geometry);
	for block in 0..document.blocks().len() {
		let items = items_of(&pagination, block);
		if items.len() > 1 {
			assert!(items[0].1.bands.len() >= 2, "{:?}", items[0].1.bands);
			assert!(
				items.last().unwrap().1.bands.len() >= 2,
				"{:?}",
				items.last().unwrap().1.bands
			);
		}
	}
}

#[test]
fn a_heading_reserves_the_spacing_between_it_and_its_paragraph() {
	// The heading's trailing space and the paragraph's leading space belong to
	// the group. Leaving them out lets the heading fit while its paragraph
	// moves on, which is the orphan this rule exists to prevent.
	let source = format!(
		"{}\n\n## Section\n\nA paragraph under the heading.",
		"filler ".repeat(400)
	);
	let (document, snapshot) = layout(&source, 300.0);
	let geometry = geometry(113.0);
	let pagination = paginate(&document, &snapshot, &geometry);
	let heading = items_of(&pagination, 1);
	let body = items_of(&pagination, 2);
	assert_eq!(heading.len(), 1);
	assert!(!body.is_empty());
	assert_eq!(
		heading[0].0, body[0].0,
		"the heading and the paragraph must share a page"
	);
}

#[test]
fn a_padded_heading_keeps_its_anchor() {
	// A heading's anchor is its box's top edge, above the heading's own
	// padding, so it can precede every drawn line of the block.
	let mut sheet = (*Stylesheet::bundled_print()).clone();
	sheet.merge(
		&Stylesheet::parse(
			"format_version=4\nversion=1\n[[rule]]\nwhen=['h2']\npadding=2.0",
		)
		.unwrap(),
	);
	let source = format!("{}\n\n## Section\n\nBody.", "filler ".repeat(200));
	let document = markview_commonmark::parse(source);
	let options = LayoutOptions {
		width: 300.0,
		codeblock_wrap: true,
		stylesheet: std::sync::Arc::new(sheet),
		..Default::default()
	};
	let snapshot = LayoutEngine::new().layout(&document, &options);
	let geometry = geometry(200.0);
	let pagination = paginate(&document, &snapshot, &geometry);
	let (page, y) = pagination.anchors["section"];
	assert!(page < pagination.pages.len());
	assert!(y >= 0.0);
}

#[test]
fn a_heading_travels_with_the_block_it_introduces() {
	let source = format!(
		"{}\n\n## Section\n\nA paragraph under the heading.",
		"filler ".repeat(600)
	);
	let (document, snapshot) = layout(&source, 300.0);
	let geometry = geometry(200.0);
	let pagination = paginate(&document, &snapshot, &geometry);
	let heading = items_of(&pagination, 1);
	let body = items_of(&pagination, 2);
	assert_eq!(heading.len(), 1);
	assert!(!body.is_empty());
	assert_eq!(
		heading[0].0, body[0].0,
		"the heading and the paragraph must share a page"
	);
}

#[test]
fn a_code_block_splits_at_line_boundaries() {
	let code: String = (0..120).map(|i| format!("line {i}\n")).collect();
	let source = format!("```\n{code}```\n");
	let (document, snapshot) = layout(&source, 400.0);
	let geometry = geometry(150.0);
	let pagination = paginate(&document, &snapshot, &geometry);
	assert!(pagination.pages.len() > 2, "{}", pagination.pages.len());
	assert_fragments_are_sound(&pagination, &geometry);
	let items = items_of(&pagination, 0);
	let mut expected = 0;
	for (_, item) in &items {
		assert_eq!(item.bands.start, expected);
		expected = item.bands.end;
	}
	let drawn: f32 = items
		.iter()
		.map(|(_, item)| (item.bottom - item.top) * item.scale)
		.sum();
	assert!(drawn > 0.0);
}

#[test]
fn a_table_wider_than_the_page_is_scaled() {
	// Digits cannot be hyphenated, so the columns keep a minimum that does not
	// fit the narrow page.
	let digits = "1234567890".repeat(8);
	let source = format!(
		"| head a | head b |\n|---|---|\n| {digits} | {digits} |\n| {digits} | {digits} |\n"
	);
	let (document, snapshot) = layout(&source, 240.0);
	assert!(
		!snapshot.blocks[0].layout.overflow.is_empty(),
		"the fixture must overflow"
	);
	let geometry = geometry(400.0);
	let pagination = paginate(&document, &snapshot, &geometry);
	let items = items_of(&pagination, 0);
	assert!(items[0].1.scale < 1.0, "{:?}", items[0].1);
}

#[test]
fn an_image_taller_than_the_page_is_scaled_to_fit() {
	let mut images = ImageSnapshot::default();
	images.keys.insert(
		markview_layout::image::ImageSource::Resource(
			markview_layout::image::ResourceRef::document("big.png"),
		),
		"big.png".into(),
	);
	images.entries.insert(
		"big.png".into(),
		ImageInfo {
			loading: false,
			version: 1,
			size: Some((200, 600)),
			error: None,
			svg: false,
		},
	);
	let (document, snapshot) = layout_with("![](big.png)\n", 300.0, &images);
	let geometry = geometry(300.0);
	let pagination = paginate(&document, &snapshot, &geometry);
	let items = items_of(&pagination, 0);
	assert_eq!(items.len(), 1);
	let item = &items[0].1;
	assert!(item.scale < 1.0, "{:?}", item.scale);
	assert!(item.first && item.last);
	assert_fragments_are_sound(&pagination, &geometry);
}

#[test]
fn pagination_is_deterministic() {
	let source = format!(
		"{}\n\n## H\n\n{}",
		"prose ".repeat(300),
		"code ".repeat(300)
	);
	let (document, snapshot) = layout(&source, 320.0);
	let geometry = geometry(180.0);
	let first = paginate(&document, &snapshot, &geometry);
	let second = paginate(&document, &snapshot, &geometry);
	assert_eq!(first.pages, second.pages);
	assert_eq!(first.anchors, second.anchors);
}

#[test]
fn every_heading_anchor_lands_on_a_page() {
	let source =
		format!("# Title\n\n{}\n\n## Later\n\nEnd.", "prose ".repeat(400));
	let (document, snapshot) = layout(&source, 300.0);
	let geometry = geometry(200.0);
	let pagination = paginate(&document, &snapshot, &geometry);
	let (page, y) = pagination.anchors["title"];
	assert!(page < pagination.pages.len());
	assert!(y >= 0.0);
	let (later, _) = pagination.anchors["later"];
	assert!(later >= page);
}

#[test]
fn geometry_rejects_margins_that_leave_no_room() {
	let mut style = PageStyle::default();
	assert!(PageGeometry::from_style(&style).is_ok());
	style.margin = Some(vec![400.0, 400.0, 400.0, 400.0]);
	assert!(PageGeometry::from_style(&style).is_err());
}

#[test]
fn page_geometry_converts_millimetres() {
	let geometry = PageGeometry::from_style(&PageStyle::default()).unwrap();
	// A4 is 210 by 297 millimetres.
	assert!((geometry.width_pt - 210.0 * MM_TO_PT).abs() < 0.01);
	assert!((geometry.height_pt - 297.0 * MM_TO_PT).abs() < 0.01);
	let expected = (210.0 - 40.0) * MM_TO_PT / PT_PER_PX;
	assert!((geometry.text_px().0 - expected).abs() < 0.01);
}

#[test]
fn templates_accept_only_known_placeholders() {
	assert!(template_is_valid("{page} / {pages}"));
	assert!(template_is_valid("{title}"));
	assert!(!template_is_valid("{date}"));
	assert!(!template_is_valid("{page"));
	let segments = expand_template("{page}/{pages}", 3, 9, "T", "p.md");
	assert_eq!(
		segments,
		vec![
			SlotSegment::Number("3".into()),
			SlotSegment::Text("/".into()),
			SlotSegment::Number("9".into()),
		]
	);
	let segments = expand_template("{title} — {path}", 1, 1, "Doc", "a.md");
	assert_eq!(segments, vec![SlotSegment::Text("Doc — a.md".into())]);
}

#[test]
fn furniture_draws_the_page_number_centred_in_the_margin() {
	let sheet = Stylesheet::bundled_print();
	let mut shaper = TextShaper::new();
	shaper.set_stylesheet(sheet.clone());
	let geometry = PageGeometry::from_style(sheet.page()).unwrap();
	let text = FurnitureText {
		title: "T",
		path: "a.md",
	};
	let draws =
		page_furniture(&sheet, &mut shaper, &geometry, 18.0, 3, 9, &text);
	assert!(!draws.is_empty());
	let draws: Vec<&Draw> =
		draws.iter().flat_map(|piece| piece.draws.iter()).collect();
	let [left, top, width, _] = geometry.text_pt();
	let (min_x, max_x, baseline) = draws.iter().fold(
		(f32::MAX, f32::MIN, f32::MIN),
		|(min_x, max_x, baseline), draw| match draw {
			Draw::Glyph(glyph) => (
				min_x.min(glyph.x),
				max_x.max(glyph.x),
				baseline.max(glyph.y),
			),
			_ => (min_x, max_x, baseline),
		},
	);
	let center = (min_x + max_x) * 0.5;
	assert!(
		(center - (left + width * 0.5)).abs() < 4.0,
		"{center} vs {}",
		left + width * 0.5
	);
	assert!(baseline > geometry.height_pt - geometry.margin_pt[2]);
	assert!(baseline > top);

	let mut plain = (*sheet).clone();
	plain.page.footer_center = Some(String::new());
	let empty =
		page_furniture(&plain, &mut shaper, &geometry, 18.0, 3, 9, &text);
	assert!(empty.is_empty());
}

#[test]
fn widow_reservations_include_the_gaps_between_bands() {
	let bands = [
		Band {
			top: 0.0,
			bottom: 10.0,
		},
		Band {
			top: 20.0,
			bottom: 30.0,
		},
		Band {
			top: 40.0,
			bottom: 50.0,
		},
		Band {
			top: 60.0,
			bottom: 70.0,
		},
	];
	assert_eq!(needs(&bands), vec![30.0, 10.0, 30.0, 10.0]);
	assert_eq!(needs(&bands[..3]), vec![50.0, 30.0, 10.0]);
}

#[test]
fn a_wrapped_heading_and_its_body_fit_without_an_extra_break() {
	let (document, snapshot) = layout(
		"## A heading with enough words to wrap onto multiple lines\n\nBody.",
		200.0,
	);
	let heading = &snapshot.blocks[0].layout;
	assert!(bands(heading).len() > 1);
	let height: f32 = snapshot.blocks.iter().map(|block| block.height()).sum();
	let geometry = geometry(height + 1.0);
	let pagination = paginate(&document, &snapshot, &geometry);
	assert_eq!(pagination.pages.len(), 1, "{pagination:?}");
	assert_fragments_are_sound(&pagination, &geometry);
}

fn footnote_index(
	document: &markview_commonmark::MarkdownParse,
	label: &str,
) -> usize {
	document
		.blocks()
		.iter()
		.position(|block| {
			matches!(
				block.kind(),
				crate::document::BlockKind::Footnote { id, .. }
					if id.as_str() == label
			)
		})
		.expect("the footnote definition")
}

fn assert_page_footnotes_are_sound(
	pagination: &Pagination,
	geometry: &PageGeometry,
	note: usize,
	expected_bands: usize,
) {
	let (_, content) = geometry.text_px();
	assert_eq!(pagination.footnotes.len(), pagination.pages.len());
	let mut next = 0;
	let mut note_pages = 0;
	for (page, (items, notes)) in pagination
		.pages
		.iter()
		.zip(&pagination.footnotes)
		.enumerate()
	{
		let body_bottom = items
			.iter()
			.map(|item| item.y + (item.bottom - item.top) * item.scale)
			.fold(0.0_f32, f32::max);
		let matching: Vec<_> =
			notes.iter().filter(|item| item.block == note).collect();
		if !items.is_empty() && !notes.is_empty() {
			let note_top = notes
				.iter()
				.map(|item| item.y)
				.fold(f32::INFINITY, f32::min);
			assert!(
				body_bottom <= note_top + 0.01,
				"page {page}: body reaches {body_bottom}, footnotes start at {note_top}"
			);
		}
		for item in matching {
			assert_eq!(item.bands.start, next);
			assert_eq!(item.scale, 1.0);
			next = item.bands.end;
			let bottom = item.y + (item.bottom - item.top) * item.scale;
			assert!(
				bottom <= content + 0.5,
				"page {page}: footnote overflows {bottom} > {content}"
			);
			note_pages += 1;
		}
	}
	assert_eq!(next, expected_bands, "every footnote band is kept once");
	assert!(note_pages > 0);
}

#[test]
fn page_bottom_footnotes_are_opt_in_and_leave_endnotes_unchanged() {
	let source = format!(
		"Body cites[^a].\n\n{}\n\n[^a]: Note body text.\n",
		"Filler paragraph text. ".repeat(500)
	);
	let (document, snapshot) = layout(&source, 300.0);
	let geometry = geometry(200.0);
	let endnotes = paginate(&document, &snapshot, &geometry);
	let explicit = paginate_with(
		&document,
		&snapshot,
		&geometry,
		FootnotePlacement::Endnotes,
	);
	assert_eq!(endnotes.pages, explicit.pages);
	assert_eq!(endnotes.anchors, explicit.anchors);
	assert_eq!(endnotes.targets, explicit.targets);
	assert!(endnotes.footnotes.is_empty());
	assert!(endnotes.footnote_targets.is_empty());

	let note = footnote_index(&document, "a");
	let expected = bands(&snapshot.flattened().blocks[note].layout).len();
	let page_bottom = paginate_with(
		&document,
		&snapshot,
		&geometry,
		FootnotePlacement::PageBottom,
	);
	assert!(page_bottom.pages.len() > 1);
	assert!(
		page_bottom
			.pages
			.iter()
			.flatten()
			.all(|item| item.block != note),
		"the definition must leave the endnote flow"
	);
	assert_page_footnotes_are_sound(&page_bottom, &geometry, note, expected);
	let (page, _) = page_bottom
		.footnote_targets
		.get(&crate::document::AnchorId::FootnoteDefinition(
			crate::document::FootnoteId::new("a"),
		))
		.expect("the note destination")
		.first()
		.expect("a placement")
		.to_owned();
	assert!(page < page_bottom.pages.len());
}

#[test]
fn several_footnotes_on_one_page_stack_below_the_body() {
	let source = "First[^a] and second[^b] and first again[^a].\n\n\
		[^a]: Alpha note body.\n\n[^b]: Beta note body.\n";
	let (document, snapshot) = layout(source, 400.0);
	let geometry = geometry(400.0);
	let pagination = paginate_with(
		&document,
		&snapshot,
		&geometry,
		FootnotePlacement::PageBottom,
	);
	assert_eq!(pagination.pages.len(), 1);
	let notes = &pagination.footnotes[0];
	assert_eq!(notes.len(), 2);
	assert!(notes.windows(2).all(|pair| {
		pair[0].y + (pair[0].bottom - pair[0].top) * pair[0].scale
			<= pair[1].y + 0.01
	}));
	for label in ["a", "b"] {
		let note = footnote_index(&document, label);
		let item = notes
			.iter()
			.find(|item| item.block == note)
			.unwrap_or_else(|| panic!("missing note {label}"));
		assert!(item.first && item.last);
		let expected = bands(&snapshot.flattened().blocks[note].layout).len();
		assert_page_footnotes_are_sound(&pagination, &geometry, note, expected);
	}
	let body_bottom = pagination.pages[0]
		.iter()
		.map(|item| item.y + (item.bottom - item.top) * item.scale)
		.fold(0.0_f32, f32::max);
	let notes_top = notes
		.iter()
		.map(|item| item.y)
		.fold(f32::INFINITY, f32::min);
	assert!(body_bottom <= notes_top + 0.01);
}

#[test]
fn a_long_footnote_continues_on_following_pages_without_losing_text() {
	let mut note = String::new();
	for index in 0..90 {
		note.push_str(&format!(
			"Footnote line {index} carries enough words to wrap across several lines. "
		));
	}
	let source = format!("A reference[^long].\n\n[^long]: {note}\n");
	let (document, snapshot) = layout(&source, 300.0);
	let geometry = geometry(150.0);
	let pagination = paginate_with(
		&document,
		&snapshot,
		&geometry,
		FootnotePlacement::PageBottom,
	);
	let block = footnote_index(&document, "long");
	let expected = bands(&snapshot.flattened().blocks[block].layout).len();
	// Start on the citing page and fill continuation pages before advancing.
	assert!(
		pagination.footnotes[0]
			.iter()
			.any(|item| item.block == block),
		"the note must begin on the citing page"
	);
	assert!(
		pagination.footnotes[1][0].bands.len() > 1,
		"a continuation page has room for multiple lines"
	);
	assert!(
		pagination
			.footnotes
			.iter()
			.filter(|notes| notes.iter().any(|item| item.block == block))
			.count()
			> 1,
		"the long note must continue across pages"
	);
	assert_page_footnotes_are_sound(&pagination, &geometry, block, expected);
	// Every body band survives too, and no page has overlapping fragments.
	let body_bands: usize = pagination
		.pages
		.iter()
		.flatten()
		.filter(|item| item.block == 0)
		.map(|item| item.bands.len())
		.sum();
	let expected_body = bands(&snapshot.flattened().blocks[0].layout).len();
	assert_eq!(body_bands, expected_body);
}

#[test]
fn long_footnotes_and_long_body_share_pages_and_both_finish() {
	let source = format!(
		"Start[^a].\n\n{}\n\n[^a]: {}\n",
		"Body words keep filling the column. ".repeat(120),
		"Footnote words keep filling the note area. ".repeat(120)
	);
	let (document, snapshot) = layout(&source, 300.0);
	let geometry = geometry(160.0);
	let pagination = paginate_with(
		&document,
		&snapshot,
		&geometry,
		FootnotePlacement::PageBottom,
	);
	let note = footnote_index(&document, "a");
	let expected = bands(&snapshot.flattened().blocks[note].layout).len();
	assert!(pagination.pages.len() > 2);
	assert_page_footnotes_are_sound(&pagination, &geometry, note, expected);
	let body_bands: usize = pagination
		.pages
		.iter()
		.flatten()
		.filter(|item| item.block == 0)
		.map(|item| item.bands.len())
		.sum();
	let expected_body = bands(&snapshot.flattened().blocks[0].layout).len();
	assert_eq!(body_bands, expected_body);
}

#[test]
fn repeated_references_share_a_note_on_one_page_and_repeat_it_on_later_pages() {
	let filler = "Filler paragraph text. ".repeat(500);
	let source = format!(
		"First[^a].\n\n{filler}\n\nSecond[^a].\n\n[^a]: Shared note body.\n"
	);
	let (document, snapshot) = layout(&source, 300.0);
	let geometry = geometry(200.0);
	let pagination = paginate_with(
		&document,
		&snapshot,
		&geometry,
		FootnotePlacement::PageBottom,
	);
	let note = footnote_index(&document, "a");
	let expected = bands(&snapshot.flattened().blocks[note].layout).len();
	let id = crate::document::AnchorId::FootnoteDefinition(
		crate::document::FootnoteId::new("a"),
	);
	let placements = &pagination.footnote_targets[&id];
	assert_eq!(placements.len(), 2, "{placements:?}");
	assert_ne!(placements[0].0, placements[1].0);
	for (page, _) in placements {
		let items: Vec<_> = pagination.footnotes[*page]
			.iter()
			.filter(|item| item.block == note)
			.collect();
		assert_eq!(items.len(), 1, "one copy per reference page");
		assert_eq!(items[0].bands.len(), expected);
	}
}

fn table_source(with_note: bool) -> String {
	let mut source = String::from("| Key | Value |\n|---|---|\n");
	for row in 0..28 {
		let reference = if with_note && row == 9 { "[^note]" } else { "" };
		source.push_str(&format!("| k{row:02} | v{row:02}{reference} |\n"));
	}
	if with_note {
		source.push_str("\n[^note]: Table note body.\n");
	}
	source
}

#[test]
fn opening_page_bottom_footnotes_does_not_change_table_pagination_without_notes()
 {
	let (document, snapshot) = layout(&table_source(false), 320.0);
	let geometry = geometry(140.0);
	let endnotes = paginate(&document, &snapshot, &geometry);
	let page_bottom = paginate_with(
		&document,
		&snapshot,
		&geometry,
		FootnotePlacement::PageBottom,
	);
	assert!(endnotes.pages.len() > 2);
	assert!(
		endnotes
			.pages
			.iter()
			.any(|items| items.iter().any(|item| item.repeat_header))
	);
	assert_eq!(page_bottom.pages, endnotes.pages);
	assert_eq!(page_bottom.anchors, endnotes.anchors);
	assert_eq!(page_bottom.targets, endnotes.targets);
}

#[test]
fn a_table_reference_keeps_its_footnote_on_the_same_repeated_header_page() {
	let source = table_source(true);
	let (document, snapshot) = layout(&source, 320.0);
	let geometry = geometry(160.0);
	let flat = snapshot.flattened();
	let note = footnote_index(&document, "note");
	let expected = bands(&flat.blocks[note].layout).len();
	let anchor = flat.blocks[0]
		.layout
		.anchors
		.iter()
		.find(|anchor| {
			matches!(
				anchor.anchor,
				crate::document::AnchorId::FootnoteReference { .. }
			)
		})
		.expect("the table footnote reference");
	let band = bands(&flat.blocks[0].layout)
		.iter()
		.position(|band| band.bottom > anchor.y)
		.unwrap_or(0);
	let pagination = paginate_with(
		&document,
		&snapshot,
		&geometry,
		FootnotePlacement::PageBottom,
	);
	assert!(pagination.pages.len() > 2);
	assert!(pagination.pages.iter().skip(1).any(|items| {
		items
			.iter()
			.any(|item| item.block == 0 && item.repeat_header)
	}));
	let reference_page = pagination
		.pages
		.iter()
		.position(|items| {
			items.iter().any(|item| {
				item.block == 0
					&& !item.repeat_header
					&& item.bands.contains(&band)
			})
		})
		.expect("the reference page");
	let note_page = pagination
		.footnotes
		.iter()
		.position(|items| items.iter().any(|item| item.block == note))
		.expect("the footnote page");
	assert_eq!(note_page, reference_page);
	assert_page_footnotes_are_sound(&pagination, &geometry, note, expected);
}

#[test]
fn html_table_and_page_bottom_footnote_share_pagination_without_overlap() {
	let mut source = String::from(
		"See the note[^note].\n\n<table><thead><tr><th>Key</th><th>Value</th></tr></thead><tbody>",
	);
	for row in 0..26 {
		source.push_str(&format!(
			"<tr><td>hk{row:02}</td><td>hv{row:02}</td></tr>"
		));
	}
	source.push_str("</tbody></table>\n\n[^note]: HTML table note body.\n");
	let (document, snapshot) = layout(&source, 320.0);
	let geometry = geometry(140.0);
	let flat = snapshot.flattened();
	let note = footnote_index(&document, "note");
	let expected_note = bands(&flat.blocks[note].layout).len();
	let table = document
		.blocks()
		.iter()
		.position(|block| {
			matches!(block.kind(), crate::document::BlockKind::Table(_))
		})
		.expect("the HTML table block");
	let expected_table = bands(&flat.blocks[table].layout).len();
	let pagination = paginate_with(
		&document,
		&snapshot,
		&geometry,
		FootnotePlacement::PageBottom,
	);
	assert!(pagination.pages.len() > 2);
	assert!(
		pagination
			.footnotes
			.iter()
			.flatten()
			.any(|item| item.block == note)
	);
	let (_, content) = geometry.text_px();
	let mut next_table = 0;
	let mut repeated = false;
	for (page, (items, notes)) in pagination
		.pages
		.iter()
		.zip(&pagination.footnotes)
		.enumerate()
	{
		let body_bottom = items
			.iter()
			.map(|item| item.y + (item.bottom - item.top) * item.scale)
			.fold(0.0_f32, f32::max);
		for item in notes {
			assert!(
				body_bottom <= item.y + 0.01,
				"page {page}: body {body_bottom} overlaps note {}",
				item.y
			);
		}
		for item in items.iter().filter(|item| item.block == table) {
			if item.repeat_header {
				repeated = true;
				assert!(page > 0);
				continue;
			}
			assert_eq!(item.bands.start, next_table);
			next_table = item.bands.end;
			assert!(
				item.y + (item.bottom - item.top) * item.scale <= content + 0.5
			);
		}
	}
	assert_eq!(next_table, expected_table);
	assert!(repeated, "the HTML table header must repeat");
	let reference_page = pagination
		.targets
		.iter()
		.find_map(|(anchor, (page, _))| {
			matches!(
				anchor,
				crate::document::AnchorId::FootnoteReference { .. }
			)
			.then_some(*page)
		})
		.expect("the footnote reference destination");
	let note_page = pagination
		.footnotes
		.iter()
		.position(|items| items.iter().any(|item| item.block == note))
		.expect("the note placement");
	assert_eq!(note_page, reference_page);
	assert_page_footnotes_are_sound(
		&pagination,
		&geometry,
		note,
		expected_note,
	);
}

#[test]
fn a_tall_table_row_with_a_long_page_bottom_footnote_terminates() {
	let long = "word ".repeat(240);
	let note = "Footnote words keep continuing across pages. ".repeat(90);
	let source = format!(
		"| Head | Side |\n|---|---|\n| START {long} END | side[^note] |\n| Tail | Last |\n\n[^note]: {note}\n"
	);
	let (document, snapshot) = layout(&source, 300.0);
	let geometry = geometry(120.0);
	let flat = snapshot.flattened();
	let note_block = footnote_index(&document, "note");
	let expected_note = bands(&flat.blocks[note_block].layout).len();
	let expected_table = bands(&flat.blocks[0].layout).len();
	let pagination = paginate_with(
		&document,
		&snapshot,
		&geometry,
		FootnotePlacement::PageBottom,
	);
	assert!(pagination.pages.len() > 2);
	let mut next_table = 0;
	for items in &pagination.pages {
		for item in items.iter().filter(|item| item.block == 0) {
			if item.repeat_header {
				continue;
			}
			assert_eq!(item.bands.start, next_table);
			next_table = item.bands.end;
		}
	}
	assert_eq!(next_table, expected_table);
	assert_page_footnotes_are_sound(
		&pagination,
		&geometry,
		note_block,
		expected_note,
	);
}

#[test]
fn a_repeated_table_header_carries_its_footnote() {
	let source = table_source(false).replace("Key", "Key[^head]")
		+ "\n[^head]: Short header note.\n";
	let (document, snapshot) = layout(&source, 320.);
	let pagination = paginate_with(
		&document,
		&snapshot,
		&geometry(240.),
		FootnotePlacement::PageBottom,
	);
	let note = footnote_index(&document, "head");
	assert!(pagination.pages.len() > 1);
	for (page, body) in pagination.pages.iter().enumerate() {
		assert!(
			body.iter()
				.any(|item| item.block == 0 && item.bands.contains(&0))
		);
		assert_eq!(
			pagination.footnotes[page]
				.iter()
				.filter(|item| item.block == note)
				.count(),
			1,
			"page {page}"
		);
	}
}
