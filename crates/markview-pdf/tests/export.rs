//! End-to-end export tests: the bytes a viewer would open, checked with a PDF
//! reader rather than with the writer's own bookkeeping.
use markview_layout::{
	fonts::FontConfig,
	image::ImageSnapshot,
	layout::{LayoutEngine, LayoutOptions, LayoutSnapshot},
	paginate::{
		FootnotePlacement, PT_PER_PX, PageGeometry, Pagination, paginate,
		paginate_with,
	},
	style::{CjkType, SYNTHETIC_ITALIC_ANGLE_DEG, Stylesheet},
};
use markview_pdf::{Export, Metadata, Renderer};
use std::sync::Arc;

struct Exported {
	bytes: Vec<u8>,
	pages: usize,
	pdf: lopdf::Document,
	geometry: PageGeometry,
	anchors: std::collections::HashMap<String, (usize, f32)>,
	pagination: Pagination,
}

#[test]
fn math_fonts_are_embedded_in_debug_builds() {
	for name in [
		"Main-Regular",
		"Math-Italic",
		"Size1-Regular",
		"Size2-Regular",
	] {
		let bytes =
			ratex_katex_fonts::ttf_bytes(&format!("KaTeX_{name}.ttf")).unwrap();
		assert!(
			matches!(bytes, std::borrow::Cow::Borrowed(_)),
			"{name} must not require the build machine's font directory"
		);
	}
}

/// One document's laid-out inputs, kept so a test can export them more than
/// once, with and without a reused renderer.
struct Inputs {
	outline: Vec<markview_layout::document::OutlineEntry>,
	sheet: Arc<Stylesheet>,
	snapshot: LayoutSnapshot,
	geometry: PageGeometry,
	pagination: Pagination,
	body_size_px: f32,
}

/// The committed subset faces, so an export is the same on every platform.
fn fonts() -> FontConfig {
	FontConfig {
		ignore_system_fonts: true,
		directories: vec![
			std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
				.join("../markview-layout/tests/fonts"),
		],
		..Default::default()
	}
}

fn export(source: &str, sheet: Arc<Stylesheet>, links: bool) -> Exported {
	export_with(
		source,
		sheet,
		links,
		Metadata {
			title: Some("Test".into()),
			..Default::default()
		},
	)
}

fn export_with(
	source: &str,
	sheet: Arc<Stylesheet>,
	links: bool,
	metadata: Metadata,
) -> Exported {
	let geometry = PageGeometry::from_style(sheet.page()).unwrap();
	export_at(source, sheet, links, metadata, geometry)
}

/// Exports onto a caller-chosen page, so a test can force a break.
fn export_at(
	source: &str,
	sheet: Arc<Stylesheet>,
	links: bool,
	metadata: Metadata,
	geometry: PageGeometry,
) -> Exported {
	export_at_with(
		source,
		sheet,
		links,
		metadata,
		geometry,
		FootnotePlacement::Endnotes,
	)
}

fn export_at_with(
	source: &str,
	sheet: Arc<Stylesheet>,
	links: bool,
	metadata: Metadata,
	geometry: PageGeometry,
	footnotes: FootnotePlacement,
) -> Exported {
	let inputs =
		inputs_with(source, sheet, geometry, Default::default(), footnotes);
	let bytes = render(&inputs, links, metadata, None);
	let pdf = lopdf::Document::load_mem(&bytes).expect("the export parses");
	Exported {
		bytes,
		pages: inputs.pagination.pages.len(),
		pdf,
		geometry: inputs.geometry,
		anchors: inputs.pagination.anchors.clone(),
		pagination: inputs.pagination,
	}
}

/// Lays the source out once, so a test can export the same inputs repeatedly.
fn inputs(
	source: &str,
	sheet: Arc<Stylesheet>,
	geometry: PageGeometry,
) -> Inputs {
	inputs_with_dialect(source, sheet, geometry, Default::default())
}

fn inputs_with_dialect(
	source: &str,
	sheet: Arc<Stylesheet>,
	geometry: PageGeometry,
	dialect: markview_commonmark::Dialect,
) -> Inputs {
	inputs_with(
		source,
		sheet,
		geometry,
		dialect,
		FootnotePlacement::Endnotes,
	)
}

fn inputs_with(
	source: &str,
	sheet: Arc<Stylesheet>,
	geometry: PageGeometry,
	dialect: markview_commonmark::Dialect,
	footnotes: FootnotePlacement,
) -> Inputs {
	let document = markview_commonmark::parse_with(source.to_owned(), dialect);
	let options = LayoutOptions {
		width: geometry.text_px().0,
		codeblock_wrap: true,
		stylesheet: sheet.clone(),
		fonts: fonts(),
		..Default::default()
	};
	// Mirrors the export path: the highlighting pass is asynchronous, so wait
	// for it and lay out again, or the code would be drawn uncolored.
	let mut engine = LayoutEngine::new();
	let mut snapshot = engine.layout(&document, &options);
	if engine.wait_highlights() {
		snapshot = engine.layout(&document, &options);
	}
	let pagination = paginate_with(&document, &snapshot, &geometry, footnotes);
	Inputs {
		outline: document.outline(),
		sheet,
		snapshot,
		geometry,
		pagination,
		body_size_px: options.font_size,
	}
}

/// Renders prepared inputs, through `renderer` when one is given.
fn render(
	inputs: &Inputs,
	links: bool,
	metadata: Metadata,
	renderer: Option<&mut Renderer>,
) -> Vec<u8> {
	let export = Export {
		outline: &inputs.outline,
		snapshot: &inputs.snapshot,
		images: &ImageSnapshot::default(),
		prepared_images: None,
		stylesheet: &inputs.sheet,
		geometry: &inputs.geometry,
		pagination: &inputs.pagination,
		metadata,
		path: "test.md".into(),
		body_size_px: inputs.body_size_px,
		links,
		fonts: fonts(),
	};
	match renderer {
		Some(renderer) => renderer.export(&export),
		None => markview_pdf::export(export),
	}
	.unwrap()
}

fn print() -> Arc<Stylesheet> {
	let mut sheet = (*Stylesheet::bundled_print()).clone();
	// The pinned subsets name their Han faces under the `SC` definitions, so
	// the tests select the convention those faces carry.
	sheet.set_cjk_type(CjkType::Sc);
	Arc::new(sheet)
}

/// The base names of the first page's embedded faces.
fn base_font_names(exported: &Exported) -> Vec<String> {
	let page = exported.pdf.get_pages()[&1];
	exported
		.pdf
		.get_page_fonts(page)
		.unwrap()
		.values()
		.filter_map(|font| {
			let name = font.get(b"BaseFont").ok()?.as_name().ok()?;
			Some(String::from_utf8_lossy(name).into_owned())
		})
		.collect()
}

#[test]
fn top_bands_repeat_without_moving_text_or_page_furniture() {
	for (landscape, margin, height) in [(false, 18.0, 4.5), (true, 0.0, 2000.0)]
	{
		let mut sheet = (*print()).clone();
		sheet.page.landscape = Some(landscape);
		sheet.page.margin = Some(vec![margin]);
		let source = long_source();
		let plain = export(&source, Arc::new(sheet.clone()), true);
		sheet.merge(&Stylesheet::parse(&format!("format_version=4\nversion=1\n[page]\nheader.rule_width={height}\nheader.rule_color='#FF0000'")).unwrap());
		sheet.merge(&Stylesheet::parse(&format!("format_version=4\nversion=1\n[page.footer]\nrule_width={height}\nrule_color='#0000FF'")).unwrap());
		let banded = export(&source, Arc::new(sheet.clone()), true);
		assert_eq!(plain.pages, banded.pages);
		assert!(banded.pages > 1);
		assert_eq!(plain.geometry, banded.geometry);
		assert_eq!(plain.anchors, banded.anchors);
		for (number, id) in banded.pdf.get_pages() {
			assert_eq!(text_runs(&plain, number), text_runs(&banded, number));
			let content =
				String::from_utf8_lossy(&banded.pdf.get_page_content(id))
					.into_owned();
			assert_eq!(content.matches("1 0 0 rg").count(), 1, "{content}");
			assert_eq!(content.matches("0 0 1 rg").count(), 1, "{content}");
			assert!(
				content.find("0 0 1 rg").unwrap() < content.find("BT").unwrap()
			);
			assert!(
				content.find("1 0 0 rg").unwrap() < content.find("BT").unwrap()
			);
		}
		sheet.page.header.rule_width = Some(0.0);
		sheet.page.footer.rule_width = Some(0.0);
		assert_eq!(export(&source, Arc::new(sheet), true).bytes, plain.bytes);
	}
}

/// A body of prose long enough to fill more than one A4 page.
fn long_source() -> String {
	let mut source = String::from("# A heading\n\n");
	for index in 0..40 {
		source.push_str(&format!(
			"Paragraph {index} carries enough words to wrap across several lines of the \
			 reading measure, so the page builder has real lines to distribute.\n\n"
		));
	}
	source
}

#[test]
fn pages_carry_selectable_text_and_embedded_subset_fonts() {
	let exported = export(&long_source(), print(), true);
	assert!(exported.pages > 1, "{}", exported.pages);
	assert_eq!(exported.pdf.get_pages().len(), exported.pages);
	let text = exported.pdf.extract_text(&[1]).unwrap();
	assert!(
		text.contains("A heading") && text.contains("Paragraph 0"),
		"{text}"
	);
	// Every page names its characters and embeds its faces.
	let first = exported.pdf.get_pages()[&1];
	let fonts = exported.pdf.get_page_fonts(first).unwrap();
	assert!(!fonts.is_empty(), "the first page embeds a font");
	for font in fonts.values() {
		assert!(font.has(b"ToUnicode"), "a font without a character map");
	}
	let raw = String::from_utf8_lossy(&exported.bytes);
	assert!(raw.contains("/FontFile2") || raw.contains("/FontFile3"));
	// The whole text of the document survives, page by page.
	let all: String = (1..=exported.pages as u32)
		.map(|page| exported.pdf.extract_text(&[page]).unwrap())
		.collect();
	for marker in ["Paragraph 0", "Paragraph 39", "A heading"] {
		assert!(all.contains(marker), "missing {marker}");
	}
}

#[test]
fn a_bullet_list_keeps_its_items_and_drops_the_bullet() {
	// A bullet is a filled path, not a character, so the page carries the item
	// text without a marker glyph. The pinned serif substitutes an `fi`
	// ligature, so the item also guards that a ligature keeps every character
	// in its map.
	let exported = export("- first item\n- second item\n", print(), false);
	let text = exported.pdf.extract_text(&[1]).unwrap();
	assert!(
		text.contains("first item") && text.contains("second item"),
		"{text}"
	);
	assert!(!text.contains('\u{2022}'), "{text}");
	assert!(!text.contains('\u{fffd}'), "{text}");
}

#[test]
fn an_ordered_list_embeds_its_numbering_format() {
	// A number stays text, so the page carries what the theme's pattern
	// spells, not a fixed "1.".
	let mut sheet = (*print()).clone();
	sheet.merge(
		&Stylesheet::parse(
			"format_version=4\nversion=1\n[[rule]]\nwhen=['enum']\nnumbering='a)'",
		)
		.unwrap(),
	);
	let exported =
		export("1. first item\n2. second item\n", Arc::new(sheet), false);
	let text = exported.pdf.extract_text(&[1]).unwrap();
	assert!(text.contains("a)"), "{text}");
	assert!(text.contains("b)"), "{text}");
	// Every marker glyph keeps its own character map entry, so the number
	// copies as its own word instead of trailing an unmapped glyph.
	assert!(text.contains("a) "), "{text}");
	assert!(!text.contains('\u{fffd}'), "{text}");
	assert!(
		text.contains("first item") && text.contains("second item"),
		"{text}"
	);
}

#[test]
fn links_become_annotations_and_headings_become_destinations() {
	let source = "# Top\n\n[web](https://example.com/) and [jump](#later).\n\n\
	              ## Later\n\nBack to [top](#top).\n";
	let exported = export(source, print(), true);
	let first = exported.pdf.get_pages()[&1];
	let annotations = exported.pdf.get_page_annotations(first).unwrap();
	assert_eq!(annotations.len(), 3, "{annotations:?}");
	assert!(
		annotations.iter().any(|a| a.has(b"Dest") && !a.has(b"A")),
		"a fragment link points at a destination in this document"
	);
	assert!(
		annotations.iter().any(|a| a.has(b"A")),
		"a web link carries a URI action"
	);
	let raw = String::from_utf8_lossy(&exported.bytes);
	assert!(raw.contains("/URI") && raw.contains("https://example.com/"));
	assert!(raw.contains("/Dest"), "the fragment link is a destination");

	// Without links the pages stay bare.
	let bare = export(source, print(), false);
	let bare_page = bare.pdf.get_pages()[&1];
	assert!(bare.pdf.get_page_annotations(bare_page).unwrap().is_empty());
}

#[test]
fn the_same_document_exports_identical_bytes() {
	let source = long_source();
	let first = export(&source, print(), true);
	let second = export(&source, print(), true);
	assert_eq!(first.bytes, second.bytes);
}

#[test]
fn a_reused_renderer_matches_a_fresh_export_and_rebuilds_on_a_new_stylesheet() {
	// The second stylesheet resolves `sans-serif`, which page furniture uses,
	// to a different face. A renderer that kept the first stylesheet's
	// resolved faces would draw the second document with the first font.
	let plain = print();
	let mut defined = (*plain).clone();
	defined.merge(
		&Stylesheet::parse(
			"format_version=4\nversion=1\n\
			 [[fontdef]]\nid='sans-serif'\nlookfor=['Noto Sans Mono']",
		)
		.unwrap(),
	);
	let defined = Arc::new(defined);

	// A formula and CJK exercise the caches that only a document fills: the
	// KaTeX faces and the document fonts a formula falls back to.
	let source =
		"# Title\n\n中文 body text with $a_i + \\frac{1}{2}$ inside.\n";
	let geometry = PageGeometry::from_style(plain.page()).unwrap();
	let first = inputs(source, plain, geometry);
	let second = inputs(source, defined, geometry);
	let fresh_first = render(&first, false, Metadata::default(), None);
	let fresh_second = render(&second, false, Metadata::default(), None);
	// A plain `assert!` keeps a failed comparison from dumping two PDFs.
	assert!(
		fresh_first != fresh_second,
		"the two stylesheets must not export alike"
	);

	let mut renderer = Renderer::default();
	for _ in 0..2 {
		let reused_first =
			render(&first, false, Metadata::default(), Some(&mut renderer));
		assert!(
			reused_first == fresh_first,
			"a reused renderer changed the first export"
		);
		let reused_second =
			render(&second, false, Metadata::default(), Some(&mut renderer));
		assert!(
			reused_second == fresh_second,
			"a reused renderer kept the old stylesheet"
		);
	}
}

#[test]
fn page_furniture_is_drawn_and_named() {
	let mut sheet = (*print()).clone();
	sheet.page.footer_center = Some("{page}/{pages}".into());
	sheet.page.header_left = Some("Draft".into());
	let source = format!("{}\n\n{}", "one ".repeat(900), "two ".repeat(900));
	let exported = export(&source, Arc::new(sheet), true);
	assert!(exported.pages > 1);
	for page in 1..=exported.pages as u32 {
		// The extractor writes each text fragment on its own line, so compare
		// without whitespace.
		let text: String = exported
			.pdf
			.extract_text(&[page])
			.unwrap()
			.split_whitespace()
			.collect();
		assert!(text.contains("Draft"), "page {page} header: {text}");
		assert!(
			text.contains(&format!("{page}/{}", exported.pages)),
			"page {page} footer: {text}"
		);
	}
}

#[test]
fn a_page_size_and_margins_come_from_the_stylesheet() {
	let mut sheet = (*print()).clone();
	sheet.page.size = Some("letter".into());
	sheet.page.landscape = Some(true);
	sheet.page.margin = Some(vec![10.0, 12.0]);
	let sheet = Arc::new(sheet);
	let geometry = PageGeometry::from_style(sheet.page()).unwrap();
	assert!((geometry.width_pt - 279.4 * 72.0 / 25.4).abs() < 0.01);
	assert!((geometry.height_pt - 215.9 * 72.0 / 25.4).abs() < 0.01);
	let exported = export("# Land\n\nA short page.\n", sheet, true);
	assert_eq!(exported.pdf.get_pages().len(), 1);
	let page = exported.pdf.get_pages().into_values().next().unwrap();
	let media = exported
		.pdf
		.get_object(page)
		.unwrap()
		.as_dict()
		.unwrap()
		.get(b"MediaBox")
		.unwrap()
		.as_array()
		.unwrap();
	let width: f32 = media[2].as_float().unwrap();
	assert!((width - geometry.width_pt).abs() < 0.5);
}

/// The information dictionary, as a viewer reads it.
fn information(exported: &Exported) -> lopdf::Dictionary {
	let info = exported
		.pdf
		.trailer
		.get(b"Info")
		.expect("an information dictionary");
	let info = exported
		.pdf
		.get_object(info.as_reference().expect("an indirect Info"))
		.expect("resolvable Info");
	info.as_dict().unwrap().clone()
}

/// A text entry of a PDF dictionary: UTF-16 with a byte-order mark, or
/// PDFDocEncoding, which is ASCII-compatible.
fn text_of(dictionary: &lopdf::Dictionary, key: &[u8]) -> String {
	match dictionary.get(key).unwrap() {
		lopdf::Object::String(bytes, _) if bytes.starts_with(&[0xFE, 0xFF]) => {
			String::from_utf16_lossy(
				&bytes[2..]
					.chunks(2)
					.map(|c| {
						u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)])
					})
					.collect::<Vec<_>>(),
			)
		}
		lopdf::Object::String(bytes, _) => {
			String::from_utf8_lossy(bytes).into_owned()
		}
		other => format!("{other:?}"),
	}
}

#[test]
fn a_page_break_never_repeats_the_lines_that_moved_on() {
	// Every token appears exactly once, so a token on two pages is a line
	// painted twice. Widow control moves the last two lines of a paragraph
	// together and leaves room at the foot of the page; the fragment must not
	// paint the lines that moved.
	let source: String =
		(1..=240).map(|index| format!("w{index:03} ")).collect();
	let sheet = print();
	let geometry = PageGeometry::from_style(sheet.page()).unwrap();
	let probe = LayoutEngine::new().layout(
		&markview_commonmark::parse(source.clone()),
		&LayoutOptions {
			width: geometry.text_px().0,
			codeblock_wrap: true,
			stylesheet: sheet.clone(),
			fonts: fonts(),
			..Default::default()
		},
	);
	let paragraph = probe.blocks[0].height();
	// A page that holds a bit more than half the paragraph.
	let short = PageGeometry {
		height_pt: geometry.margin_pt[0]
			+ geometry.margin_pt[2]
			+ paragraph * 0.62 * 0.75,
		..geometry
	};
	let exported = export_at(&source, sheet, false, Metadata::default(), short);
	assert!(exported.pages > 1, "the fixture must split");
	let mut seen: Vec<(String, usize)> = Vec::new();
	for page in 1..=exported.pages as u32 {
		let text = exported.pdf.extract_text(&[page]).unwrap();
		let tokens: Vec<String> = text
			.split_whitespace()
			.filter(|word| {
				word.len() == 4
					&& word.starts_with('w')
					&& word[1..].chars().all(|c| c.is_ascii_digit())
			})
			.map(str::to_owned)
			.collect();
		assert!(!tokens.is_empty(), "page {page} carries no tokens: {text}");
		for token in tokens {
			assert!(
				!seen.iter().any(|(seen, _)| *seen == token),
				"{token} appears on page {page} and again earlier"
			);
			seen.push((token, page as usize));
		}
	}
	assert_eq!(seen.len(), 240, "every token is exported exactly once");
}

/// The fill color and baseline of every text run a page shows.
fn text_runs(exported: &Exported, page: u32) -> Vec<([f32; 3], f32)> {
	let page = exported.pdf.get_pages()[&page];
	let content = exported.pdf.get_page_content(page);
	// `Tm[...]TJ` glues operators to their operands, so make room around the
	// array brackets before tokenizing.
	let text = String::from_utf8_lossy(&content)
		.replace('[', " [ ")
		.replace(']', " ] ");
	let tokens: Vec<&str> = text.split_whitespace().collect();
	let mut out = Vec::new();
	let mut fill = [0.0_f32; 3];
	let mut baseline = 0.0_f32;
	for (index, token) in tokens.iter().enumerate() {
		if *token == "rg" && index >= 3 {
			if let (Ok(r), Ok(g), Ok(b)) = (
				tokens[index - 3].parse::<f32>(),
				tokens[index - 2].parse::<f32>(),
				tokens[index - 1].parse::<f32>(),
			) {
				fill = [r, g, b];
			}
		} else if *token == "Tm" && index >= 1 {
			if let Ok(y) = tokens[index - 1].parse::<f32>() {
				baseline = y;
			}
		} else if token.ends_with("Tj") || token.ends_with("TJ") {
			out.push((fill, baseline));
		}
	}
	out
}

#[test]
fn compact_text_rows_export_once_across_page_breaks() {
	let geometry = PageGeometry {
		width_pt: 200.0,
		height_pt: 70.0,
		margin_pt: [0.0; 4],
	};
	let mut sheet = (*print()).clone();
	sheet.page.footer_center = Some(String::new());
	sheet.merge(&Stylesheet::parse("format_version=4\nversion=1\n[[rule]]\nwhen=['p']\nline_height=1.0\n[[rule]]\nwhen=['code_block']\nline_height=1.0").unwrap());
	let lines: Vec<_> = ('a'..='l').map(|c| c.to_string()).collect();
	for source in [
		lines.join("  \n"),
		format!("```\n{}\n```", lines.join("\n")),
	] {
		let exported = export_at(
			&source,
			Arc::new(sheet.clone()),
			false,
			Metadata::default(),
			geometry,
		);
		assert!(exported.pages > 1);
		let all: String = (1..=exported.pages as u32)
			.map(|page| {
				without_whitespace(&exported.pdf.extract_text(&[page]).unwrap())
			})
			.collect();
		assert_eq!(all, "abcdefghijkl", "{source}");
	}
}

#[test]
fn a_table_exports_every_cell_text_once_across_pages() {
	let columns = 6;
	let rows = 60;
	let mut source = String::from("|");
	for column in 0..columns {
		source.push_str(&format!(" h{column} |"));
	}
	source.push_str("\n|");
	for _ in 0..columns {
		source.push_str("---|");
	}
	source.push('\n');
	for row in 0..rows {
		source.push('|');
		for column in 0..columns {
			source.push_str(&format!(" r{row:02}c{column} |"));
		}
		source.push('\n');
	}
	let geometry = PageGeometry {
		width_pt: 340.0,
		height_pt: 120.0,
		margin_pt: [12.0; 4],
	};
	let exported =
		export_at(&source, print(), false, Metadata::default(), geometry);
	assert!(exported.pages > 1, "the table must cross pages");
	for (number, id) in exported.pdf.get_pages() {
		let content = exported.pdf.get_page_content(id);
		let content = String::from_utf8_lossy(&content);
		let (lines, text) = horizontal_fills_and_text(&content);
		assert!(!lines.is_empty(), "page {number} has no table borders");
		for (left, top, right, bottom) in lines {
			for (x, baseline, size) in &text {
				let overlaps_y = baseline - size < bottom && *baseline > top;
				let overlaps_x = *x < right && *x + size * 6.0 > left;
				assert!(
					!(overlaps_y && overlaps_x),
					"page {number}: a border {left}..{right} x {top}..{bottom} crosses text at {x},{baseline}"
				);
			}
		}
	}
	let all: String = (1..=exported.pages as u32)
		.map(|page| exported.pdf.extract_text(&[page]).unwrap())
		.collect();
	for row in 0..rows {
		for column in 0..columns {
			let token = format!("r{row:02}c{column}");
			assert_eq!(
				all.matches(&token).count(),
				1,
				"{token} must be exported exactly once: {all:?}"
			);
		}
	}
}

#[test]
fn segmented_rowspan_borders_preserve_page_bands_and_copyable_text() {
	for count in [3, 20] {
		let mut source = String::from("+-------+-------+\n");
		for row in 0..count {
			source.push_str(&format!(
				"| {:5} | r{row:02}   |\n",
				if row == 0 { "Tall" } else { "" }
			));
			source.push_str(if row + 1 == count {
				"+-------+-------+\n"
			} else {
				"+       +-------+\n"
			});
		}
		let geometry = PageGeometry {
			width_pt: 300.,
			height_pt: 120.,
			margin_pt: [12.; 4],
		};
		let sheet = |borders| {
			let mut sheet = (*print()).clone();
			let (normal, first, last) =
				if borders { (1, 2, 3) } else { (0, 0, 0) };
			sheet.merge(
				&Stylesheet::parse(&format!(
					concat!(
						"format_version=4\nversion=1\n",
						"[[rule]]\nwhen=['table','cell']\nborder_width={}\n",
						"[[rule]]\nwhen=['table','first_child','cell']\nborder_width={}\n",
						"[[rule]]\nwhen=['table','last_child','cell']\nborder_width={}\n",
					),
					normal, first, last
				))
				.unwrap(),
			);
			Arc::new(sheet)
		};
		let plain = inputs(&source, sheet(false), geometry);
		let bordered = inputs(&source, sheet(true), geometry);
		assert_eq!(plain.pagination.pages.len() > 1, count > 3);
		assert_eq!(
			bordered.pagination.pages, plain.pagination.pages,
			"borders must not become pagination content"
		);
		let bytes = render(&bordered, false, Metadata::default(), None);
		let pdf = lopdf::Document::load_mem(&bytes).unwrap();
		let (clip, borders) = bordered.snapshot.blocks[0]
			.layout
			.draws
			.iter()
			.find_map(|draw| match draw {
				markview_layout::scene::Draw::Box {
					rect,
					decoration: Some(decoration),
					..
				} if !decoration.border_rects.is_empty() => {
					Some((rect, decoration.border_rects.clone()))
				}
				_ => None,
			})
			.expect("the spanning cell has segmented box borders");
		let mut checked_edges = 0;
		for (page, id) in pdf.get_pages() {
			let item = &bordered.pagination.pages[page as usize - 1][0];
			let top = if item.first {
				clip.y
			} else {
				item.top.max(clip.y)
			};
			let bottom = if item.last {
				clip.y + clip.h
			} else {
				item.bottom.min(clip.y + clip.h)
			};
			let factor = item.scale * PT_PER_PX;
			let (fills, _) = horizontal_fills_and_text(
				&String::from_utf8_lossy(&pdf.get_page_content(id)),
			);
			for edge in &borders {
				let rect = markview_layout::scene::Rect {
					x: clip.x + edge.x,
					y: clip.y + edge.y,
					..*edge
				};
				let edge_top = rect.y.max(top);
				let edge_bottom = (rect.y + rect.h).min(bottom);
				if rect.w <= rect.h || edge_bottom <= edge_top {
					continue;
				}
				let edge = [
					geometry.margin_pt[3] + rect.x * factor,
					geometry.margin_pt[0]
						+ item.y * PT_PER_PX
						+ (edge_top - item.top) * factor,
					geometry.margin_pt[3] + (rect.x + rect.w) * factor,
					geometry.margin_pt[0]
						+ item.y * PT_PER_PX
						+ (edge_bottom - item.top) * factor,
				];
				assert!(
					fills.iter().any(|&(a, b, c, d)| [a, b, c, d]
						.iter()
						.zip(edge)
						.all(|(actual, expected)| (actual - expected).abs()
							< 0.001)),
					"page {page}: missing border fill {edge:?}; got {fills:?}"
				);
				checked_edges += 1;
			}
		}
		assert_eq!(
			checked_edges, 2,
			"the spanning cell keeps both outer horizontal borders"
		);
		let all: String = pdf
			.get_pages()
			.keys()
			.map(|&page| pdf.extract_text(&[page]).unwrap())
			.collect();
		assert_eq!(all.matches("Tall").count(), 1);
		for row in 0..count {
			assert_eq!(all.matches(&format!("r{row:02}")).count(), 1);
		}
	}
}

#[test]
fn repeated_table_headers_repeat_text_links_and_borders_and_keep_body_once() {
	let mut source = String::from(
		"| [Head A](https://example.com/head-a) | [Head B](https://example.com/head-b) | H |\n|---|---|---|\n",
	);
	for row in 0..36 {
		source.push_str(&format!(
			"| {} | b{row:02} | x{row:02} |\n",
			if row == 0 {
				"[a00](https://example.com/body)".to_owned()
			} else {
				format!("a{row:02}")
			}
		));
	}
	let geometry = PageGeometry {
		width_pt: 340.0,
		height_pt: 120.0,
		margin_pt: [12.0; 4],
	};
	let exported =
		export_at(&source, print(), true, Metadata::default(), geometry);
	assert!(exported.pages > 2, "the table must cross pages");
	let raw = String::from_utf8_lossy(&exported.bytes);
	assert_eq!(
		raw.matches("https://example.com/head-a").count(),
		exported.pages * 2,
		"the header link's URI and contents repeat on every page"
	);
	assert_eq!(
		raw.matches("https://example.com/head-b").count(),
		exported.pages * 2
	);
	assert_eq!(
		raw.matches("https://example.com/body").count(),
		2,
		"a body link's URI and contents appear once"
	);
	let mut total_annotations = 0;
	for (number, id) in exported.pdf.get_pages() {
		let text =
			without_whitespace(&exported.pdf.extract_text(&[number]).unwrap());
		assert!(
			text.contains("HeadA") && text.contains("HeadB"),
			"page {number}: {text}"
		);
		let annotations = exported.pdf.get_page_annotations(id).unwrap().len();
		assert!(
			annotations >= 2,
			"page {number}: missing repeated header links"
		);
		total_annotations += annotations;
		let bytes = exported.pdf.get_page_content(id);
		let content = String::from_utf8_lossy(&bytes);
		let (lines, baselines) = horizontal_fills_and_text(&content);
		assert!(!lines.is_empty(), "page {number} has no table borders");
		for (left, top, right, bottom) in lines {
			for (x, baseline, size) in &baselines {
				let overlaps_y = baseline - size < bottom && *baseline > top;
				let overlaps_x = *x < right && *x + size * 6.0 > left;
				assert!(
					!(overlaps_y && overlaps_x),
					"page {number}: a border {left}..{right} x {top}..{bottom} crosses text at {x},{baseline}"
				);
			}
		}
	}
	assert_eq!(total_annotations, exported.pages * 2 + 1);
	let all: String = (1..=exported.pages as u32)
		.map(|page| exported.pdf.extract_text(&[page]).unwrap())
		.collect();
	for row in 0..36 {
		for prefix in ["a", "b", "x"] {
			let token = format!("{prefix}{row:02}");
			assert_eq!(
				all.matches(&token).count(),
				1,
				"{token} must be exported once: {all:?}"
			);
		}
	}
}

fn horizontal_rule_levels(content: &str) -> Vec<(f32, f32, f32)> {
	// (vertical center, thickness, total width) per horizontal fill level.
	let (fills, _) = horizontal_fills_and_text(content);
	let mut levels: Vec<(f32, f32, f32)> = Vec::new();
	for (left, top, right, bottom) in fills {
		if right - left <= 20.0 {
			continue;
		}
		let center = (top + bottom) / 2.0;
		let width = right - left;
		let thickness = bottom - top;
		if let Some(level) = levels
			.iter_mut()
			.find(|level| (level.0 - center).abs() <= 0.05)
		{
			level.1 = level.1.max(thickness);
			level.2 += width;
		} else {
			levels.push((center, thickness, width));
		}
	}
	levels.sort_by(|a, b| a.0.total_cmp(&b.0));
	levels
}

fn assert_rules_do_not_cross_text(content: &str) {
	let (lines, baselines) = horizontal_fills_and_text(content);
	for (left, top, right, bottom) in lines {
		for (x, baseline, size) in &baselines {
			let overlaps_y = baseline - size < bottom && *baseline > top;
			let overlaps_x = *x < right && *x + size * 6.0 > left;
			assert!(
				!(overlaps_y && overlaps_x),
				"a border {left}..{right} x {top}..{bottom} crosses text at {x},{baseline}"
			);
		}
	}
}

#[test]
fn three_line_tables_repeat_header_rules_and_keep_the_final_rule() {
	let mut sheet = (*print()).clone();
	sheet.merge(&Stylesheet::named_rules("booktabs").unwrap());
	let mut source = String::from("| Key | Value |\n|---|---|\n");
	for row in 0..24 {
		source.push_str(&format!("| k{row:02} | v{row:02} |\n"));
	}
	let geometry = PageGeometry {
		width_pt: 340.0,
		height_pt: 120.0,
		margin_pt: [12.0; 4],
	};
	let exported = export_at(
		&source,
		Arc::new(sheet),
		false,
		Metadata::default(),
		geometry,
	);
	assert!(exported.pages > 2);
	let table_width = geometry.text_px().0 * PT_PER_PX;
	let mut top_center = None;
	let mut header_center = None;
	for (number, id) in exported.pdf.get_pages() {
		let bytes = exported.pdf.get_page_content(id);
		let content = String::from_utf8_lossy(&bytes);
		assert_rules_do_not_cross_text(&content);
		let levels = horizontal_rule_levels(&content);
		assert_eq!(
			levels.len(),
			3,
			"page {number} must carry top, header and bottom rules: {levels:?}"
		);
		assert!(
			(levels[0].1 - 1.5).abs() < 0.01
				&& (levels[1].1 - 0.75).abs() < 0.01
				&& (levels[2].1 - 1.5).abs() < 0.01,
			"page {number} rule widths: {levels:?}"
		);
		for level in &levels {
			assert!(
				(level.2 - table_width).abs() < 0.5,
				"page {number}: duplicated or incomplete rule at {level:?}; table width {table_width}"
			);
		}
		let top = *top_center.get_or_insert(levels[0].0);
		let header = *header_center.get_or_insert(levels[1].0);
		assert!(
			(levels[0].0 - top).abs() < 0.05,
			"page {number}: {levels:?}"
		);
		assert!(
			(levels[1].0 - header).abs() < 0.05,
			"page {number}: {levels:?}"
		);
		assert!(levels[0].0 < levels[1].0 && levels[1].0 < levels[2].0);
	}
	let all: String = (1..=exported.pages as u32)
		.map(|page| exported.pdf.extract_text(&[page]).unwrap())
		.collect();
	for row in 0..24 {
		assert_eq!(all.matches(&format!("k{row:02}")).count(), 1);
		assert_eq!(all.matches(&format!("v{row:02}")).count(), 1);
	}
}

#[test]
fn html_tables_repeat_merged_headers_and_links_with_booktabs_rules() {
	let mut sheet = (*print()).clone();
	sheet.merge(&Stylesheet::named_rules("booktabs").unwrap());
	let mut source = String::from(
		r#"<table><thead><tr><th colspan="2"><a href="https://example.org/report">Report</a></th></tr></thead><tbody>"#,
	);
	for row in 0..24 {
		source.push_str(&format!(
			"<tr><td>k{row:02}</td><td>v{row:02}</td></tr>"
		));
	}
	source.push_str("</tbody></table>");
	let geometry = PageGeometry {
		width_pt: 340.0,
		height_pt: 120.0,
		margin_pt: [12.0; 4],
	};
	let exported = export_at(
		&source,
		Arc::new(sheet),
		true,
		Metadata::default(),
		geometry,
	);
	assert!(exported.pages > 2);
	let mut body = String::new();
	for (page, id) in exported.pdf.get_pages() {
		let text =
			without_whitespace(&exported.pdf.extract_text(&[page]).unwrap());
		assert_eq!(text.matches("Report").count(), 1, "page {page}");
		assert_eq!(
			exported.pdf.get_page_annotations(id).unwrap().len(),
			1,
			"page {page}"
		);
		let bytes = exported.pdf.get_page_content(id);
		let levels = horizontal_rule_levels(&String::from_utf8_lossy(&bytes));
		assert_eq!(levels.len(), 3, "page {page}: {levels:?}");
		body.push_str(&text);
	}
	for row in 0..24 {
		assert_eq!(body.matches(&format!("k{row:02}v{row:02}")).count(), 1);
	}
}

#[test]
fn a_theme_without_a_bottom_rule_gets_no_invented_fragment_bottom() {
	for (extra, expected) in [
		(
			concat!(
				"[[rule]]\nwhen=['table','cell','first_child']\nborder_edges=[2,0,0,0]\n",
				"[[rule]]\nwhen=['table','header','first_child']\nborder_edges=[2,0,1,0]\n",
			),
			vec![1.5, 0.75],
		),
		("", vec![0.75]),
	] {
		let mut sheet = (*print()).clone();
		sheet.merge(
			&Stylesheet::parse(&format!(
				concat!(
					"format_version=4\nversion=1\n",
					"[[rule]]\nwhen=['table']\nborder_collapse='collapse'\nbackground='#00000000'\n",
					"[[rule]]\nwhen=['table','cell']\nborder_edges=[0,0,0,0]\nbackground='#00000000'\n",
					"[[rule]]\nwhen=['table','header']\nborder_edges=[0,0,1,0]\nbackground='#00000000'\n",
					"{}",
				),
				extra
			))
			.unwrap(),
		);
		let mut source = String::from("| Key | Value |\n|---|---|\n");
		for row in 0..24 {
			source.push_str(&format!("| k{row:02} | v{row:02} |\n"));
		}
		let geometry = PageGeometry {
			width_pt: 340.0,
			height_pt: 120.0,
			margin_pt: [12.0; 4],
		};
		let exported = export_at(
			&source,
			Arc::new(sheet),
			false,
			Metadata::default(),
			geometry,
		);
		assert!(exported.pages > 2);
		for (number, id) in exported.pdf.get_pages() {
			let bytes = exported.pdf.get_page_content(id);
			let content = String::from_utf8_lossy(&bytes);
			let levels = horizontal_rule_levels(&content);
			assert_eq!(
				levels.len(),
				expected.len(),
				"page {number} must not invent undefined rules: {levels:?}"
			);
			for (level, width) in levels.iter().zip(&expected) {
				assert!(
					(level.1 - width).abs() < 0.01,
					"page {number} rule widths: {levels:?}"
				);
			}
		}
	}
}

#[test]
fn ordinary_grid_fragments_have_one_complete_bottom_border() {
	let mut source = String::from("| Head A | Head B |\n|---|---|\n");
	for row in 0..36 {
		source.push_str(&format!("| a{row:02} | b{row:02} |\n"));
	}
	let geometry = PageGeometry {
		width_pt: 340.0,
		height_pt: 120.0,
		margin_pt: [12.0; 4],
	};
	let inputs = inputs(&source, print(), geometry);
	let bytes = render(&inputs, false, Metadata::default(), None);
	let pdf = lopdf::Document::load_mem(&bytes).unwrap();
	let table_width = geometry.text_px().0 * PT_PER_PX;
	for (page, items) in inputs.pagination.pages.iter().enumerate() {
		let id = pdf.get_pages()[&(page as u32 + 1)];
		let bytes = pdf.get_page_content(id);
		let content = String::from_utf8_lossy(&bytes);
		assert_rules_do_not_cross_text(&content);
		let levels = horizontal_rule_levels(&content);
		for level in &levels {
			assert!(
				(level.2 - table_width).abs() < 0.5,
				"page {}: duplicate or incomplete horizontal border at {level:?}",
				page + 1
			);
		}
		let item = items
			.iter()
			.find(|item| item.block == 0 && !item.repeat_header)
			.unwrap();
		let expected_bottom = geometry.margin_pt[0]
			+ item.y * PT_PER_PX
			+ (item.bottom - item.top) * item.scale * PT_PER_PX;
		assert!(
			levels
				.iter()
				.any(|level| (level.0 + level.1 / 2.0 - expected_bottom).abs()
					< 0.1),
			"page {} missing bottom border at {expected_bottom}: {levels:?}",
			page + 1
		);
	}
}

#[test]
fn three_line_tall_row_keeps_all_three_rules_every_page() {
	let mut sheet = (*print()).clone();
	sheet.merge(&Stylesheet::named_rules("booktabs").unwrap());
	let long = "word ".repeat(260);
	let source = format!(
		"| Head | Side |\n|---|---|\n| START {long} END | side |\n| Tail | Last |\n"
	);
	let geometry = PageGeometry {
		width_pt: 340.0,
		height_pt: 120.0,
		margin_pt: [12.0; 4],
	};
	let exported = export_at(
		&source,
		Arc::new(sheet),
		false,
		Metadata::default(),
		geometry,
	);
	assert!(exported.pages > 2);
	let table_width = geometry.text_px().0 * PT_PER_PX;
	let mut words = 0;
	for (number, id) in exported.pdf.get_pages() {
		let bytes = exported.pdf.get_page_content(id);
		let content = String::from_utf8_lossy(&bytes);
		assert_rules_do_not_cross_text(&content);
		let levels = horizontal_rule_levels(&content);
		assert_eq!(
			levels.len(),
			3,
			"page {number} must keep top, header and bottom rules: {levels:?}"
		);
		assert!(
			(levels[0].1 - 1.5).abs() < 0.01
				&& (levels[1].1 - 0.75).abs() < 0.01
				&& (levels[2].1 - 1.5).abs() < 0.01,
			"page {number} rule widths: {levels:?}"
		);
		for level in &levels {
			assert!(
				(level.2 - table_width).abs() < 0.5,
				"page {number}: duplicated or incomplete rule at {level:?}"
			);
		}
		let text =
			without_whitespace(&exported.pdf.extract_text(&[number]).unwrap());
		assert!(text.contains("Head"), "page {number} misses header");
		words += text.matches("word").count();
	}
	assert_eq!(words, 260);
	let all: String = (1..=exported.pages as u32)
		.map(|page| exported.pdf.extract_text(&[page]).unwrap())
		.collect();
	assert_eq!(all.matches("START").count(), 1);
	assert_eq!(all.matches("END").count(), 1);
	assert_eq!(all.matches("Tail").count(), 1);
}

#[test]
fn a_tall_row_exports_each_line_once_with_repeated_headers() {
	let long = "word ".repeat(260);
	let source = format!(
		"| Head | Side |\n|---|---|\n| START {long} END | side |\n| Tail | Last |\n"
	);
	let geometry = PageGeometry {
		width_pt: 340.0,
		height_pt: 120.0,
		margin_pt: [12.0; 4],
	};
	let exported =
		export_at(&source, print(), false, Metadata::default(), geometry);
	assert!(exported.pages > 2);
	let mut words = 0;
	for (number, id) in exported.pdf.get_pages() {
		let text =
			without_whitespace(&exported.pdf.extract_text(&[number]).unwrap());
		assert!(
			text.contains("Head"),
			"page {number} misses the repeated header"
		);
		words += text.matches("word").count();
		let bytes = exported.pdf.get_page_content(id);
		let content = String::from_utf8_lossy(&bytes);
		let (lines, baselines) = horizontal_fills_and_text(&content);
		assert!(!lines.is_empty(), "page {number} has no table borders");
		for (left, top, right, bottom) in lines {
			for (x, baseline, size) in &baselines {
				let overlaps_y = baseline - size < bottom && *baseline > top;
				let overlaps_x = *x < right && *x + size * 6.0 > left;
				assert!(
					!(overlaps_y && overlaps_x),
					"page {number}: a border crosses text"
				);
			}
		}
	}
	let all: String = (1..=exported.pages as u32)
		.map(|page| exported.pdf.extract_text(&[page]).unwrap())
		.collect();
	assert_eq!(words, 260);
	assert_eq!(all.matches("START").count(), 1);
	assert_eq!(all.matches("END").count(), 1);
	assert_eq!(all.matches("Tail").count(), 1);
}

/// A filled rectangle's left, bottom, width and height.
type Fill = (f32, f32, f32, f32);
/// A text baseline's x, y and size.
type Baseline = (f32, f32, f32);

/// Thin filled horizontal rectangles (table borders) and text baselines, in
/// the page coordinate space the content stream writes.
fn horizontal_fills_and_text(content: &str) -> (Vec<Fill>, Vec<Baseline>) {
	let mut fills = Vec::new();
	let mut text = Vec::new();
	let mut numbers = Vec::new();
	let mut points = Vec::new();
	let mut size = 0.0;
	for token in content.split_whitespace() {
		if let Ok(number) = token.parse::<f32>() {
			numbers.push(number);
			continue;
		}
		match token {
			"m" | "l" if numbers.len() >= 2 => {
				let y = numbers.pop().unwrap();
				let x = numbers.pop().unwrap();
				points.push((x, y));
			}
			"f" => {
				if let (Some(min_x), Some(max_x)) = (
					points.iter().map(|p| p.0).reduce(f32::min),
					points.iter().map(|p| p.0).reduce(f32::max),
				) {
					let min_y =
						points.iter().map(|p| p.1).reduce(f32::min).unwrap();
					let max_y =
						points.iter().map(|p| p.1).reduce(f32::max).unwrap();
					if max_y - min_y <= 2.0 && max_x - min_x > 20.0 {
						fills.push((min_x, min_y, max_x, max_y));
					}
				}
				points.clear();
			}
			"n" => points.clear(),
			"Tf" => {
				if let Some(value) = numbers.last() {
					size = *value;
				}
			}
			"Tm" if numbers.len() >= 6 => {
				text.push((
					numbers[numbers.len() - 1],
					numbers[numbers.len() - 2],
					size,
				));
			}
			_ => {}
		}
		numbers.clear();
	}
	(fills, text)
}

#[test]
fn inline_background_padding_keeps_text_and_decorations_on_their_page() {
	let geometry = PageGeometry {
		width_pt: 200.0,
		height_pt: 70.0,
		margin_pt: [0.0; 4],
	};
	let render = |source: &str, padding| {
		let mut sheet = (*print()).clone();
		sheet.page.footer_center = Some(String::new());
		sheet.merge(&Stylesheet::parse(&format!("format_version=4\nversion=1\n[[rule]]\nwhen=['code']\npadding=[{padding},0,{padding},0]\nbackground='#FF0000'")).unwrap());
		export_at(
			source,
			Arc::new(sheet),
			false,
			Metadata::default(),
			geometry,
		)
	};
	// The chip sits on either side of the first page break.
	for (source, code) in [
		("a  \nb  \n`c`  \nd  \ne  \nf  \ng  \nh", 'c'),
		("a  \nb  \nc  \n`d`  \ne  \nf  \ng  \nh", 'd'),
	] {
		let plain = render(source, 0);
		let padded = render(source, 2);
		let all: String = (1..=padded.pages as u32)
			.map(|page| {
				without_whitespace(&padded.pdf.extract_text(&[page]).unwrap())
			})
			.collect();
		assert_eq!(all, "abcdefgh");
		assert!(plain.pages > 1);
		assert_eq!(padded.pages, plain.pages);
		for (number, id) in padded.pdf.get_pages() {
			let text = without_whitespace(
				&padded.pdf.extract_text(&[number]).unwrap(),
			);
			assert_eq!(
				text,
				without_whitespace(&plain.pdf.extract_text(&[number]).unwrap())
			);
			let content =
				String::from_utf8_lossy(&padded.pdf.get_page_content(id))
					.into_owned();
			assert_eq!(
				content.matches("1 0 0 rg").count(),
				usize::from(text.contains(code)),
				"page {number}: {content}"
			);
		}
	}
}

#[test]
fn underline_skip_geometry_matches_pdf_fills() {
	let geometry = PageGeometry {
		width_pt: 300.0,
		height_pt: 120.0,
		margin_pt: [10.0; 4],
	};
	let mut sheet = (*print()).clone();
	sheet.set_cjk_type(CjkType::Sc);
	sheet.page.footer_center = Some(String::new());
	sheet.merge(&Stylesheet::parse(
		"format_version=4\nversion=1\n[[rule]]\nwhen=['body']\ndecoration=['underline']",
	).unwrap());
	let inputs = inputs("Agyp 中文中文中文中文", Arc::new(sheet), geometry);
	let bytes = render(&inputs, false, Metadata::default(), None);
	let pdf = lopdf::Document::load_mem(&bytes).unwrap();
	let page = pdf.get_pages()[&1];
	let raw = pdf.get_page_content(page);
	let content = String::from_utf8_lossy(&raw);
	let mut fills = thin_fills(&content);
	let item = &inputs.pagination.pages[0][0];
	let factor = item.scale * PT_PER_PX;
	let left = geometry.margin_pt[3];
	let top = geometry.margin_pt[0];
	let mut expected = Vec::new();
	for draw in inputs.snapshot.blocks[item.block].layout.draws.iter() {
		if let markview_layout::scene::Draw::Rect(rect, _) = draw {
			let x = left + rect.x * factor;
			let y = top + item.y * PT_PER_PX + (rect.y - item.top) * factor;
			expected.push((x, y, x + rect.w * factor, y + rect.h * factor));
		}
	}
	assert!(expected.len() > 1, "{expected:?}");
	fills.sort_by(|a, b| a.partial_cmp(b).unwrap());
	expected.sort_by(|a, b| a.partial_cmp(b).unwrap());
	assert_eq!(fills.len(), expected.len(), "{fills:?} versus {expected:?}");
	for (actual, expected) in fills.into_iter().zip(expected) {
		let actual = [actual.0, actual.1, actual.2, actual.3];
		let expected = [expected.0, expected.1, expected.2, expected.3];
		for (a, b) in actual.into_iter().zip(expected) {
			assert!((a - b).abs() < 0.01, "{a} versus {b}");
		}
	}
}

/// Every thin filled path in a page content stream, in page points.
fn thin_fills(content: &str) -> Vec<Fill> {
	let mut fills = Vec::new();
	let mut numbers = Vec::new();
	let mut points = Vec::new();
	for token in content.split_whitespace() {
		if let Ok(number) = token.parse::<f32>() {
			numbers.push(number);
			continue;
		}
		match token {
			"m" | "l" if numbers.len() >= 2 => {
				let y = numbers.pop().unwrap();
				let x = numbers.pop().unwrap();
				points.push((x, y));
			}
			"f" => {
				if !points.is_empty() {
					let min_x = points
						.iter()
						.map(|p| p.0)
						.fold(f32::INFINITY, f32::min);
					let max_x = points
						.iter()
						.map(|p| p.0)
						.fold(f32::NEG_INFINITY, f32::max);
					let min_y = points
						.iter()
						.map(|p| p.1)
						.fold(f32::INFINITY, f32::min);
					let max_y = points
						.iter()
						.map(|p| p.1)
						.fold(f32::NEG_INFINITY, f32::max);
					if max_y - min_y <= 2.0
						&& max_x - min_x > 0.01
						&& points.len() >= 4
					{
						fills.push((min_x, min_y, max_x, max_y));
					}
				}
				points.clear();
			}
			"n" => points.clear(),
			_ => {}
		}
		numbers.clear();
	}
	fills
}

#[test]
fn inline_code_edges_and_baseline_keep_selectable_pdf_text() {
	let source = "A `中文API gyp` [link](https://example.com)";
	let render = |baseline| {
		let mut sheet = (*print()).clone();
		sheet.set_cjk_type(CjkType::Sc);
		sheet.merge(&Stylesheet::parse(&format!("format_version=4\nversion=1\n[[rule]]\nwhen=['body']\ntop_edge=2\nbottom_edge=-2\n[[rule]]\nwhen=['code']\ncolor='#FF0000'\nbackground_top_edge='bounds'\nbackground_bottom_edge='bounds'\nbaseline={baseline}")).unwrap());
		export(source, Arc::new(sheet), true)
	};
	let zero = render(0.);
	let raised = render(-0.08);
	assert!(
		without_whitespace(&raised.pdf.extract_text(&[1]).unwrap())
			.contains("中文APIgyp")
	);
	let red = |exported: &Exported| {
		text_runs(exported, 1)
			.into_iter()
			.filter(|(color, _)| *color == [1., 0., 0.])
			.map(|(_, y)| y)
			.collect::<Vec<_>>()
	};
	let a = red(&zero);
	let b = red(&raised);
	assert!(!a.is_empty());
	assert_eq!(a.len(), b.len());
	for (a, b) in a.into_iter().zip(b) {
		assert!(
			(b - a + 0.08 * 18. * 0.9 * PT_PER_PX).abs() < 0.01,
			"{a} {b}"
		);
	}
}

#[test]
#[ignore = "requires Poppler's pdftotext"]
fn code_blocks_keep_text_and_selection_bounds() {
	for language in ["", "rust"] {
		let code = "    let value  =  42;  \n    println!(\"a  b\");";
		let exported =
			export(&format!("```{language}\n{code}\n```\n"), print(), false);
		assert_eq!(
			without_whitespace(
				&poppler_text(&exported, "-raw").replace("1 / 1", "")
			),
			without_whitespace(code)
		);
		assert_selection_bounds(&exported);
	}
	let exported = export(
		"# Whitespace test\n\n    indented   line   with  double  spaces\n\n    second  indented    line\n",
		print(),
		false,
	);
	let text = poppler_text(&exported, "-raw");
	assert!(text.contains("indented line with double spaces"));
	assert!(text.contains("second indented line"));
	assert_selection_bounds(&exported);
}

#[test]
#[ignore = "requires Poppler's pdftotext"]
fn wrapped_code_keeps_text_and_selection_across_pages() {
	let mut sheet = (*print()).clone();
	sheet.page.footer_center = Some(String::new());
	let sheet = Arc::new(sheet);
	let geometry = PageGeometry {
		width_pt: 300.0,
		height_pt: 220.0,
		..PageGeometry::from_style(sheet.page()).unwrap()
	};
	let code = "    let value  =  42;  ".repeat(24);
	let exported = export_at(
		&format!("```rust\n{code}\n```\n"),
		sheet,
		false,
		Metadata::default(),
		geometry,
	);
	assert!(exported.pages > 1);
	let text = poppler_text(&exported, "-raw");
	assert!(text.lines().count() > exported.pages);
	assert_eq!(without_whitespace(&text), without_whitespace(&code));
	assert_selection_bounds(&exported);
}

// PDF viewers infer whitespace from geometry; literal source whitespace is
// not portable. Every visible character must remain in reading order.
fn without_whitespace(text: &str) -> String {
	text.chars().filter(|c| !c.is_whitespace()).collect()
}

fn poppler_text(exported: &Exported, mode: &str) -> String {
	let directory = markview_test_support::TestDir::new();
	let file = tempfile::NamedTempFile::new_in(directory.path()).unwrap();
	std::fs::write(file.path(), &exported.bytes).unwrap();
	let output = std::process::Command::new("pdftotext")
		.args([mode, "-nopgbrk"])
		.arg(file.path())
		.arg("-")
		.output()
		.expect("install poppler-utils to run PDF viewer regressions");
	assert!(output.status.success(), "{:?}", output);
	String::from_utf8(output.stdout).unwrap()
}

fn assert_selection_bounds(exported: &Exported) {
	let tsv = poppler_text(exported, "-tsv");
	let mut words = 0;
	for line in tsv.lines().skip(1) {
		let fields: Vec<_> = line.splitn(12, '\t').collect();
		if fields[0] != "5" {
			continue;
		}
		words += 1;
		let top: f32 = fields[7].parse().unwrap();
		let width: f32 = fields[8].parse().unwrap();
		let height: f32 = fields[9].parse().unwrap();
		assert!(width > 1.0 && height > 1.0, "{line}");
		assert!(
			top >= 0.0 && top + height <= exported.geometry.height_pt,
			"{line}"
		);
	}
	assert!(words > 0);
}

#[test]
fn a_highlighted_line_keeps_every_token_color() {
	// A line of code is one text node with one face and one size, so only the
	// paint tells the tokens apart: a run that ignored it would show the whole
	// line in whatever color its first token had.
	let source = "```rust\nfn main() { let x = \"text\"; /* note */ }\n```\n";
	let exported = export(source, print(), false);
	let mut lines: std::collections::BTreeMap<
		i64,
		std::collections::BTreeSet<[u32; 3]>,
	> = std::collections::BTreeMap::new();
	for (fill, baseline) in text_runs(&exported, 1) {
		let line = (baseline * 4.0).round() as i64;
		lines.entry(line).or_default().insert([
			fill[0].to_bits(),
			fill[1].to_bits(),
			fill[2].to_bits(),
		]);
	}
	let colors = lines.values().map(|line| line.len()).max().unwrap_or(0);
	assert!(
		colors >= 4,
		"one highlighted line keeps its token colors, saw {colors}: {lines:?}"
	);
}

#[test]
fn an_internal_link_points_at_the_heading_in_page_points() {
	// The link sits in a quote, so its own left edge is not the text area's:
	// the destination must come from the target, not from the source link.
	let exported = export(
		"# Top\n\n> [jump](#later)\n\n## Later\n\nBody.\n",
		print(),
		true,
	);
	let (page, y) = exported.anchors["later"];
	assert_eq!(page, 0);
	let [left, top, _, _] = exported.geometry.text_pt();
	// The layout records the anchor in pixels below the text area's top edge;
	// a destination is a page point in PDF space, which measures y upwards.
	let drawn = top + y * PT_PER_PX;
	let expected = [left, exported.geometry.height_pt - drawn];
	let page_id = exported.pdf.get_pages()[&1];
	let annotations = exported.pdf.get_page_annotations(page_id).unwrap();
	let destination = annotations
		.iter()
		.find_map(|annotation| annotation.get(b"Dest").ok())
		.expect("a destination annotation");
	let destination = exported
		.pdf
		.get_object(destination.as_reference().unwrap())
		.unwrap();
	let array = destination.as_array().unwrap();
	assert_eq!(array[1].as_name().unwrap(), b"XYZ");
	let actual = [array[2].as_float().unwrap(), array[3].as_float().unwrap()];
	assert!(
		(actual[0] - expected[0]).abs() < 0.01
			&& (actual[1] - expected[1]).abs() < 0.01,
		"destination {actual:?} should be {expected:?}"
	);
	assert!(drawn > exported.geometry.margin_pt[0]);
}

#[test]
fn the_information_dictionary_carries_what_the_flags_asked_for() {
	let exported = export_with(
		"# Heading\n\nBody.\n",
		print(),
		true,
		Metadata {
			title: Some("A paper".into()),
			authors: vec!["Ada".into(), "Grace".into()],
			subject: Some("Testing".into()),
			keywords: vec!["markdown".into(), "typography".into()],
			language: Some("zh-CN".into()),
			creator: Some("Editor".into()),
		},
	);
	let info = information(&exported);
	assert_eq!(text_of(&info, b"Title"), "A paper");
	assert_eq!(text_of(&info, b"Subject"), "Testing");
	assert_eq!(text_of(&info, b"Creator"), "Editor");
	assert_eq!(
		text_of(&info, b"Producer"),
		concat!("Markview ", env!("CARGO_PKG_VERSION"))
	);
	let authors = text_of(&info, b"Author");
	assert!(
		authors.contains("Ada") && authors.contains("Grace"),
		"{authors}"
	);
	let keywords = text_of(&info, b"Keywords");
	assert!(
		keywords.contains("markdown") && keywords.contains("typography"),
		"{keywords}"
	);
	let catalog = exported.pdf.catalog().expect("a catalog");
	assert_eq!(text_of(catalog, b"Lang"), "zh-CN");
}

#[test]
fn unset_metadata_is_left_out_rather_than_invented() {
	let exported =
		export_with("# Heading\n\nBody.\n", print(), true, Metadata::default());
	let info = information(&exported);
	for key in [
		b"Title".as_slice(),
		b"Author",
		b"Subject",
		b"Keywords",
		b"Creator",
		b"CreationDate",
		b"ModDate",
	] {
		assert!(
			!info.has(key),
			"{} should be absent",
			String::from_utf8_lossy(key)
		);
	}
	assert!(info.has(b"Producer"));
}

#[test]
fn a_document_with_cjk_text_embeds_a_font_that_names_it() {
	let source =
		"中文段落，用于验证字体的嵌入与复制。\n\nA short English tail.\n";
	let exported = export(source, print(), true);
	let text = exported.pdf.extract_text(&[1]).unwrap();
	assert!(text.contains("English"), "{text}");
	assert!(text.contains("中文"), "{text}");
}

/// The horizontal skew of every `cm` a page's content stream sets.
fn cm_skews(content: &str) -> Vec<f32> {
	let tokens: Vec<&str> = content.split_whitespace().collect();
	let mut out = Vec::new();
	for (index, token) in tokens.iter().enumerate() {
		if *token == "cm"
			&& index >= 6
			&& let Ok(kx) = tokens[index - 4].parse::<f32>()
		{
			out.push(kx);
		}
	}
	out
}

#[test]
fn cjk_emphasis_is_sheared_in_the_export() {
	// The bundled print styles opts `serif[cjk]` into a synthetic italic, and
	// the CJK convention has to be selected for that definition to resolve.
	let mut sheet = (*print()).clone();
	sheet.set_cjk_type(CjkType::Sc);
	let exported = export("A *中文强调* tail.\n", Arc::new(sheet), false);
	let page = exported.pdf.get_pages()[&1];
	let content = String::from_utf8_lossy(&exported.pdf.get_page_content(page))
		.into_owned();
	let shear = -SYNTHETIC_ITALIC_ANGLE_DEG.to_radians().tan();
	let skews = cm_skews(&content);
	assert!(
		skews.iter().any(|kx| (kx - shear).abs() < 1e-3),
		"no synthetic shear in {skews:?}"
	);
	// Latin emphasis uses the family's real italic face, so no shear is added.
	let latin = export("*Latin*\n", print(), false);
	let page = latin.pdf.get_pages()[&1];
	let content =
		String::from_utf8_lossy(&latin.pdf.get_page_content(page)).into_owned();
	assert!(cm_skews(&content).iter().all(|kx| kx.abs() < 1e-6));
}

#[test]
fn cjk_inside_a_formula_falls_back_to_the_document_fonts() {
	// A `\text{…}` group with CJK names no KaTeX face, so the export must
	// shape it with the document's fonts instead of dropping the characters.
	let source = "$$\\text{车到达 } a_i \\text{ 的时间} \\le v_i$$\n";
	let exported = export(source, print(), true);
	let text = exported.pdf.extract_text(&[1]).unwrap();
	// Each character is its own text object, so the reader may interleave
	// spaces and form feeds; only the ideographs are under test.
	let cjk: String = text
		.chars()
		.filter(|c| ('\u{4e00}'..='\u{9fff}').contains(c))
		.collect();
	assert_eq!(cjk, "车到达的时间", "extracted {text:?}");
}

#[test]
fn math_rule_selects_the_formula_fallback_face() {
	// A formula does not borrow the UI or body face implicitly; `[math]`
	// names the one it borrows, and a theme can replace it.
	let mut sheet = (*print()).clone();
	sheet.merge(
		&Stylesheet::parse(
			"format_version=4\nversion=1\n[[rule]]\nwhen=['math']\nfont=[{family='serif[cjk]'}]"
		)
		.unwrap(),
	);
	let exported = export("$$\\text{中文}$$\n", Arc::new(sheet), true);
	let names = base_font_names(&exported);
	assert!(
		names.iter().any(|name| name.contains("NotoSerifCJK")),
		"{names:?}"
	);
	assert!(
		!names.iter().any(|name| name.contains("NotoSansCJK")),
		"{names:?}"
	);
}

#[test]
fn scoped_math_keeps_the_formula_block_context() {
	let mut sheet = (*print()).clone();
	sheet.merge(
		&Stylesheet::parse(
			"format_version=4\nversion=1\n[[rule]]\nwhen=['blockquote','math']\nfont=[{family='serif[cjk]'}]"
		)
		.unwrap(),
	);
	let exported = export("> $$\\text{中文}$$\n", Arc::new(sheet), true);
	let names = base_font_names(&exported);
	assert!(
		names.iter().any(|name| name.contains("NotoSerifCJK")),
		"{names:?}"
	);
	assert!(
		!names.iter().any(|name| name.contains("NotoSansCJK")),
		"{names:?}"
	);
}

#[test]
fn percent_encoded_heading_links_keep_their_destinations() {
	let exported = export(
		"# 中文\n\n[encoded](#%E4%B8%AD%E6%96%87) [plain](#中文) [missing](#absent)",
		print(),
		true,
	);
	let first = exported.pdf.get_pages()[&1];
	let annotations = exported.pdf.get_page_annotations(first).unwrap();
	assert_eq!(annotations.len(), 2);
	assert!(annotations.iter().all(|annotation| annotation.has(b"Dest")));
}

#[test]
fn obsidian_heading_paths_export_to_the_correct_page_and_heading() {
	let exported = export(
		&format!(
			"[[#Second#Child|wiki]] [encoded](#Second%23Child) [[#Missing#Child|missing]]\n\n# First\n\n## Child\n\n{}# Second\n\n## Child\n\nSelected branch.\n",
			"Before target.\n\n".repeat(100),
		),
		print(),
		true,
	);
	let (page, y) = exported.anchors["child-1"];
	assert!(page > exported.anchors["child"].0);
	let pdf = &exported.pdf;
	let pages = pdf.get_pages();
	let annotations = pdf.get_page_annotations(pages[&1]).unwrap();
	assert_eq!(annotations.len(), 2);
	let [left, top, _, _] = exported.geometry.text_pt();
	for annotation in annotations {
		assert!(!annotation.has(b"A"));
		let destination = pdf
			.get_object(
				annotation.get(b"Dest").unwrap().as_reference().unwrap(),
			)
			.unwrap();
		let destination = destination.as_array().unwrap();
		assert_eq!(
			destination[0].as_reference().unwrap(),
			pages[&(page as u32 + 1)]
		);
		assert_eq!(destination[1].as_name().unwrap(), b"XYZ");
		assert!((destination[2].as_float().unwrap() - left).abs() < 0.01);
		assert!(
			(destination[3].as_float().unwrap()
				- (exported.geometry.height_pt - top - y * PT_PER_PX))
				.abs()
				< 0.01
		);
	}
}

#[test]
fn obsidian_block_links_export_as_internal_pdf_destinations() {
	let sheet = print();
	let geometry = PageGeometry {
		width_pt: 400.,
		height_pt: 240.,
		margin_pt: [24.; 4],
	};
	let inputs = inputs_with_dialect(
		&format!(
			"[[#^Block-ID|wiki]] [plain](#^Block-ID) [encoded](#%5EBlock-ID) [missing](#^block-id)\n\n{}Target ^Block-ID\n",
			"Before target.\n\n".repeat(20),
		),
		sheet,
		geometry,
		markview_commonmark::Dialect {
			ofm: true,
			..Default::default()
		},
	);
	let (page, y) = inputs.pagination.anchors["^Block-ID"];
	assert!(page > 0, "the target must be on a later page");
	let bytes = render(&inputs, true, Metadata::default(), None);
	let pdf = lopdf::Document::load_mem(&bytes).unwrap();
	let pages = pdf.get_pages();
	let first = pages[&1];
	let annotations = pdf.get_page_annotations(first).unwrap();
	assert_eq!(annotations.len(), 3);
	let [left, top, _, _] = geometry.text_pt();
	let expected = [left, geometry.height_pt - top - y * PT_PER_PX];
	for annotation in annotations {
		assert!(!annotation.has(b"A"));
		let destination = pdf
			.get_object(
				annotation.get(b"Dest").unwrap().as_reference().unwrap(),
			)
			.unwrap();
		let array = destination.as_array().unwrap();
		assert_eq!(array[0].as_reference().unwrap(), pages[&(page as u32 + 1)]);
		assert_eq!(array[1].as_name().unwrap(), b"XYZ");
		let actual =
			[array[2].as_float().unwrap(), array[3].as_float().unwrap()];
		assert!(
			(actual[0] - expected[0]).abs() < 0.01
				&& (actual[1] - expected[1]).abs() < 0.01,
			"destination {actual:?} should be {expected:?}"
		);
	}
}

#[test]
fn link_hitboxes_stay_inside_the_printed_text_area() {
	let source =
		format!("[`{}`](https://example.com/)", "1234567890".repeat(80));
	let exported = export(&source, print(), true);
	let [left, top, width, height] = exported.geometry.text_pt();
	let first = exported.pdf.get_pages()[&1];
	let annotations = exported.pdf.get_page_annotations(first).unwrap();
	assert!(!annotations.is_empty());
	for annotation in annotations {
		let rect: Vec<f32> = annotation
			.get(b"Rect")
			.unwrap()
			.as_array()
			.unwrap()
			.iter()
			.map(|value| value.as_float().unwrap())
			.collect();
		assert!(
			rect[0] >= left - 0.01 && rect[2] <= left + width + 0.01,
			"{rect:?}"
		);
		assert!(
			rect[1] >= exported.geometry.height_pt - top - height - 0.01
				&& rect[3] <= exported.geometry.height_pt - top + 0.01,
			"{rect:?}"
		);
	}
}

#[test]
fn missing_image_pixels_abort_export_with_the_source_and_reason() {
	use markview_layout::image::ImageInfo;
	let sheet = print();
	let geometry = PageGeometry::from_style(sheet.page()).unwrap();
	let document =
		markview_commonmark::parse("![Question 7](Q07.png)".to_owned());
	let mut images = ImageSnapshot::default();
	images.keys.insert(
		markview_layout::image::ImageSource::Resource(
			markview_layout::image::ResourceRef::document("Q07.png"),
		),
		"Q07.png".into(),
	);
	images.entries.insert(
		"Q07.png".into(),
		ImageInfo {
			loading: false,
			version: 7,
			size: Some((200, 100)),
			error: None,
			svg: false,
		},
	);
	let options = LayoutOptions {
		width: geometry.text_px().0,
		stylesheet: sheet.clone(),
		fonts: fonts(),
		..Default::default()
	};
	let snapshot =
		LayoutEngine::new().layout_with_images(&document, &options, &images);
	let pagination = paginate(&document, &snapshot, &geometry);
	let error = markview_pdf::export(Export {
		outline: document.outline_entries(),
		snapshot: &snapshot,
		images: &images,
		prepared_images: None,
		stylesheet: &sheet,
		geometry: &geometry,
		pagination: &pagination,
		metadata: Metadata::default(),
		path: "doc.md".into(),
		body_size_px: options.font_size,
		links: false,
		fonts: fonts(),
	})
	.unwrap_err()
	.to_string();
	assert!(error.contains("PDF export aborted"), "{error}");
	assert!(error.contains("Q07.png"), "{error}");
	assert!(error.contains("version 7"), "{error}");
	assert!(error.contains("evicted or not loaded"), "{error}");
}

#[test]
fn synthetic_bold_export_keeps_searchable_text_and_uses_fill_and_stroke() {
	let sheet = print();
	let geometry = PageGeometry::from_style(sheet.page()).unwrap();
	let mut input = inputs("Bold sample", sheet, geometry);
	for block in &mut input.snapshot.blocks {
		for draw in &mut Arc::make_mut(&mut block.layout).draws {
			if let markview_layout::scene::Draw::Glyph(glyph) = draw {
				glyph.synthetic_bold = true;
			}
		}
	}
	let bytes = render(&input, false, Metadata::default(), None);
	let pdf = lopdf::Document::load_mem(&bytes).unwrap();
	assert!(pdf.extract_text(&[1]).unwrap().contains("Bold sample"));
	let page = pdf.get_pages()[&1];
	let content =
		String::from_utf8_lossy(&pdf.get_page_content(page)).into_owned();
	assert!(
		content.contains("2 Tr"),
		"missing fill-and-stroke text: {content}"
	);
}

#[test]
fn packed_runs_preserve_ligature_text_and_adjacent_link_regions() {
	let exported = export(
		"office affine [one](https://example.com/a)[two](https://example.com/b) final.",
		print(),
		true,
	);
	let reading = without_whitespace(&exported.pdf.extract_text(&[1]).unwrap());
	assert!(reading.contains("officeaffineonetwofinal."), "{reading}");
	let annotations = exported
		.pdf
		.get_page_annotations(exported.pdf.get_pages()[&1])
		.unwrap();
	assert_eq!(annotations.len(), 2);
	let left: Vec<_> = annotations
		.iter()
		.map(|a| {
			a.get(b"Rect").unwrap().as_array().unwrap()[0]
				.as_float()
				.unwrap()
		})
		.collect();
	assert!(left[0] < left[1]);
	let raw = String::from_utf8_lossy(&exported.bytes);
	assert!(
		raw.contains("https://example.com/a")
			&& raw.contains("https://example.com/b")
	);
}

#[test]
#[ignore = "requires MuPDF's mutool"]
fn mupdf_reads_heading_bookmarks_with_correct_hierarchy_and_page_positions() {
	let source = format!(
		"### 开始 *章节*\n\n###### Deep\n\n## Repeat\n\n{}\n## Repeat\n\n### Child `code`\n\n# End\n",
		"A paragraph to force page breaks.\n\n".repeat(80),
	);
	let geometry = PageGeometry {
		width_pt: 350.0,
		height_pt: 300.0,
		margin_pt: [30.0, 25.0, 40.0, 35.0],
	};
	let headings = markview_commonmark::parse(source.clone()).outline();
	for links in [false, true] {
		let exported =
			export_at(&source, print(), links, Metadata::default(), geometry);
		assert!(exported.pages > 1);
		let dir = markview_test_support::TestDir::new();
		let pdf = dir.path().join("bookmarks.pdf");
		std::fs::write(&pdf, &exported.bytes).unwrap();
		let script = dir.path().join("outline.js");
		std::fs::write(
			&script,
			r#"
var doc = Document.openDocument(scriptArgs[0]);
function walk(nodes, depth) {
    for (var i = 0; i < nodes.length; i++) {
        var node = nodes[i];
        print(depth + "\t" + node.title + "\t" + node.uri);
        if (node.down) walk(node.down, depth + 1);
    }
}
walk(doc.loadOutline(), 1);
"#,
		)
		.unwrap();
		let output = std::process::Command::new("mutool")
			.arg("run")
			.arg(&script)
			.arg(&pdf)
			.output()
			.expect("install MuPDF to run the bookmark viewer regression");
		assert!(output.status.success(), "{output:?}");
		let text = String::from_utf8(output.stdout).unwrap();
		let rows: Vec<_> = text.lines().collect();
		assert_eq!(rows.len(), headings.len(), "{text}");
		for ((row, heading), depth) in
			rows.iter().zip(&headings).zip([1, 2, 1, 1, 2, 1])
		{
			let fields: Vec<_> = row.split('\t').collect();
			assert_eq!(fields[0].parse::<usize>().unwrap(), depth, "{text}");
			assert_eq!(fields[1], heading.text);
			let &(page, y) = exported.anchors.get(&heading.anchor).unwrap();
			let uri = fields[2];
			assert!(
				uri.starts_with(&format!("#page={}&zoom=", page + 1)),
				"{uri}"
			);
			let coords: Vec<f32> = uri
				.split_once("zoom=")
				.unwrap()
				.1
				.split(',')
				.map(|number| number.parse().unwrap())
				.collect();
			assert!((coords[1] - 35.0).abs() < 0.01, "{uri}");
			assert!((coords[2] - (30.0 + y * PT_PER_PX)).abs() < 0.01, "{uri}");
		}
	}
}

#[test]
fn documents_without_headings_have_no_bookmarks() {
	let exported =
		export("Plain text\n\n[Link](https://example.com)", print(), true);
	assert!(exported.pdf.catalog().unwrap().get(b"Outlines").is_err());
}

#[test]
fn formula_punctuation_is_selectable_in_pdf() {
	let exported = export(r"$$〖1〗\text{①、。}$$", print(), true);
	let text = exported.pdf.extract_text(&[1]).unwrap();
	let symbols: String =
		text.chars().filter(|&c| "〖〗①、。".contains(c)).collect();
	assert_eq!(symbols, "〖〗①、。", "{text:?}");
}

#[test]
fn dashed_link_underlines_export_the_layout_segments() {
	let mut sheet = (*print()).clone();
	sheet.merge(
		&Stylesheet::parse(
			"format_version=4\nversion=1\n[[rule]]\nwhen=['link']\ncolor='#FF0000'\ndecoration=['dashed-underline']",
		)
		.unwrap(),
	);
	let sheet = Arc::new(sheet);
	let geometry = PageGeometry::from_style(sheet.page()).unwrap();
	let inputs =
		inputs("[abcdefghijklmnop](https://example.com)", sheet, geometry);
	let mut expected: Vec<f32> = inputs.snapshot.blocks[0]
		.layout
		.draws
		.iter()
		.filter_map(|draw| match draw {
			markview_layout::scene::Draw::Rect(rect, _) if rect.h == 1.0 => {
				Some(rect.w * markview_layout::paginate::PT_PER_PX)
			}
			_ => None,
		})
		.collect();
	assert!(expected.len() >= 4, "{expected:?}");
	let bytes = render(&inputs, true, Metadata::default(), None);
	let pdf = lopdf::Document::load_mem(&bytes).unwrap();
	let page = *pdf.get_pages().values().next().unwrap();
	let content =
		String::from_utf8_lossy(&pdf.get_page_content(page)).into_owned();
	let mut actual = Vec::new();
	let mut points: Vec<(f32, f32)> = Vec::new();
	let mut numbers = Vec::new();
	for token in content.split_whitespace() {
		if let Ok(number) = token.parse::<f32>() {
			numbers.push(number);
			continue;
		}
		match token {
			"m" | "l" if numbers.len() >= 2 => {
				let y = numbers.pop().unwrap();
				let x = numbers.pop().unwrap();
				points.push((x, y));
			}
			"f" => {
				if points.len() == 4 {
					let min_x =
						points.iter().map(|p| p.0).reduce(f32::min).unwrap();
					let max_x =
						points.iter().map(|p| p.0).reduce(f32::max).unwrap();
					let min_y =
						points.iter().map(|p| p.1).reduce(f32::min).unwrap();
					let max_y =
						points.iter().map(|p| p.1).reduce(f32::max).unwrap();
					if (max_y - min_y - 0.75).abs() < 0.01 {
						actual.push(max_x - min_x);
					}
				}
				points.clear();
			}
			"n" => points.clear(),
			_ => {}
		}
		numbers.clear();
	}
	expected.sort_by(f32::total_cmp);
	actual.sort_by(f32::total_cmp);
	assert_eq!(actual.len(), expected.len(), "{actual:?} {expected:?}");
	for (actual, expected) in actual.into_iter().zip(expected) {
		assert!((actual - expected).abs() < 0.01, "{actual} {expected}");
	}
}
/// Resolve a link annotation's internal destination to `(page_number, y)`.
fn annotation_destination(
	pdf: &lopdf::Document,
	annotation: &lopdf::Dictionary,
) -> (u32, f32) {
	let resolved = match annotation.get(b"Dest").unwrap() {
		lopdf::Object::Reference(id) => pdf.get_object(*id).unwrap(),
		other => other,
	};
	let array = resolved.as_array().unwrap();
	let page = array[0].as_reference().unwrap();
	let page_number = pdf
		.get_pages()
		.iter()
		.find_map(|(number, id)| (*id == page).then_some(*number))
		.expect("the destination page");
	(page_number, array[3].as_float().unwrap())
}

#[test]
fn page_bottom_footnotes_render_on_the_reference_page_and_keep_every_word() {
	let source = format!(
		"BODYMARK cites alpha[^a] and beta[^b].\n\n{}\n\n\
		 [^a]: ALPHANOTE body text.\n\n[^b]: BETANOTE body text.\n",
		"Filler paragraph words keep the body moving across pages. "
			.repeat(160)
	);
	let geometry = PageGeometry {
		width_pt: 340.0,
		height_pt: 190.0,
		margin_pt: [14.0; 4],
	};
	let exported = export_at_with(
		&source,
		print(),
		true,
		Metadata::default(),
		geometry,
		FootnotePlacement::PageBottom,
	);
	assert!(exported.pages > 1);
	let mut pages = Vec::new();
	for page in 1..=exported.pages as u32 {
		pages.push(exported.pdf.extract_text(&[page]).unwrap());
	}
	let reference_page = pages
		.iter()
		.position(|text| text.contains("BODYMARK"))
		.expect("the referencing paragraph");
	for marker in ["ALPHANOTE", "BETANOTE"] {
		let note_page = pages
			.iter()
			.position(|text| text.contains(marker))
			.unwrap_or_else(|| panic!("missing {marker}"));
		assert_eq!(
			note_page, reference_page,
			"{marker} must sit on the reference page"
		);
		assert_eq!(
			pages
				.iter()
				.map(|text| text.matches(marker).count())
				.sum::<usize>(),
			1,
			"{marker} must appear exactly once"
		);
	}
	// The default remains endnotes: the same source puts notes later.
	let endnotes = export_at_with(
		&source,
		print(),
		false,
		Metadata::default(),
		geometry,
		FootnotePlacement::Endnotes,
	);
	let last = endnotes.pdf.extract_text(&[endnotes.pages as u32]).unwrap();
	assert!(last.contains("ALPHANOTE"), "{last}");
	assert!(endnotes.pagination.footnotes.is_empty());
}

#[test]
fn page_bottom_footnote_links_jump_to_note_and_back_to_the_reference() {
	let source = "One[^a] two[^a].\n\n[^a]: Shared note body.\n";
	let geometry = PageGeometry {
		width_pt: 360.0,
		height_pt: 220.0,
		margin_pt: [20.0; 4],
	};
	let exported = export_at_with(
		source,
		print(),
		true,
		Metadata::default(),
		geometry,
		FootnotePlacement::PageBottom,
	);
	assert_eq!(exported.pages, 1);
	let pdf = &exported.pdf;
	let page = pdf.get_pages()[&1];
	let annotations = pdf.get_page_annotations(page).unwrap();
	assert_eq!(annotations.len(), 3, "{annotations:?}");
	let note = markview_layout::document::AnchorId::FootnoteDefinition(
		markview_layout::document::FootnoteId::new("a"),
	);
	let (note_page, note_y) = exported.pagination.footnote_targets[&note][0];
	let mut destinations: Vec<(u32, f32)> = annotations
		.iter()
		.map(|annotation| annotation_destination(pdf, annotation))
		.collect();
	destinations
		.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
	let left = 20.0;
	let top = 20.0;
	let note_pdf_y = geometry.height_pt - top - note_y * PT_PER_PX;
	assert_eq!(note_page, 0);
	// Two reference links reach the footnote, and its number returns to a
	// reference on the same page.
	let note_hits = destinations
		.iter()
		.filter(|(page, y)| {
			*page == note_page as u32 + 1 && (*y - note_pdf_y).abs() < 0.01
		})
		.count();
	assert_eq!(note_hits, 2, "{destinations:?}");
	let reference_y = destinations
		.iter()
		.find(|(_, y)| (*y - note_pdf_y).abs() >= 0.01)
		.expect("the return destination")
		.1;
	assert!(
		reference_y > note_pdf_y,
		"the return must point above the footnote: {reference_y} vs {note_pdf_y}"
	);
	// Every annotation stays inside the printed text area.
	let [_, _, width, _] = geometry.text_pt();
	for annotation in annotations {
		let rect = annotation.get(b"Rect").unwrap().as_array().unwrap();
		let left_pt = rect[0].as_float().unwrap();
		let right_pt = rect[2].as_float().unwrap();
		assert!(
			left_pt >= left - 0.01 && right_pt <= left + width + 0.01,
			"{rect:?}"
		);
	}
}

#[test]
fn a_long_footnote_continues_across_pdf_pages_without_losing_or_repeating_text()
{
	let mut source = String::from("BODYREF cites the note[^long].\n\n");
	source.push_str("[^long]: ");
	for index in 0..800 {
		source.push_str(&format!("n{index:03} "));
	}
	source.push_str("\n\n");
	for index in 0..120 {
		source.push_str(&format!("b{index:03} "));
		if index % 15 == 14 {
			source.push_str("\n\n");
		}
	}
	source.push('\n');
	let geometry = PageGeometry {
		width_pt: 320.0,
		height_pt: 150.0,
		margin_pt: [12.0; 4],
	};
	let exported = export_at_with(
		&source,
		print(),
		false,
		Metadata::default(),
		geometry,
		FootnotePlacement::PageBottom,
	);
	assert!(exported.pages > 2, "{}", exported.pages);
	let mut seen = std::collections::HashMap::new();
	let mut note_pages = 0;
	for page in 1..=exported.pages as u32 {
		let text = exported.pdf.extract_text(&[page]).unwrap();
		if text.contains("n000") || text.contains("n799") {
			note_pages += 1;
		}
		for token in text.split_whitespace() {
			let is_body = token.len() == 4
				&& token.starts_with('b')
				&& token[1..].chars().all(|c| c.is_ascii_digit());
			let is_note = token.len() == 4
				&& token.starts_with('n')
				&& token[1..].chars().all(|c| c.is_ascii_digit());
			if !is_body && !is_note {
				continue;
			}
			let previous: Option<u32> = seen.insert(token.to_owned(), page);
			assert!(
				previous.is_none(),
				"{token} appears on page {page} and again on {previous:?}"
			);
		}
	}
	assert_eq!(seen.len(), 920, "every body and note token is exported");
	assert!(note_pages >= 2, "the footnote should span pages");
}

#[test]
fn page_bottom_footnotes_keep_three_line_table_headers_links_and_body() {
	let mut sheet = (*print()).clone();
	sheet.merge(
		&Stylesheet::parse(concat!(
			"format_version=4\nversion=1\n",
			"[[rule]]\nwhen=['table']\nborder_collapse='collapse'\nbackground='#00000000'\n",
			"[[rule]]\nwhen=['table','cell']\nborder_edges=[0,0,0,0]\nbackground='#00000000'\n",
			"[[rule]]\nwhen=['table','header']\nborder_edges=[0,0,1,0]\nbackground='#00000000'\n",
			"[[rule]]\nwhen=['table','cell','first_child']\nborder_edges=[2,0,0,0]\n",
			"[[rule]]\nwhen=['table','cell','last_child']\nborder_edges=[0,0,2,0]\n",
			"[[rule]]\nwhen=['table','cell','first_child','last_child']\nborder_edges=[2,0,2,0]\n",
			"[[rule]]\nwhen=['table','header','first_child']\nborder_edges=[2,0,1,0]\n",
			"[[rule]]\nwhen=['table','header','last_child']\nborder_edges=[0,0,2,0]\n",
			"[[rule]]\nwhen=['table','header','first_child','last_child']\nborder_edges=[2,0,2,0]\n",
		))
		.unwrap(),
	);
	let mut source = String::from("| Key | Value |\n|---|---|\n");
	for row in 0..24 {
		let reference = if row == 7 { "[^note]" } else { "" };
		source.push_str(&format!("| k{row:02} | v{row:02}{reference} |\n"));
	}
	source.push_str("\n[^note]: TABLENOTEMARK body text.\n");
	let geometry = PageGeometry {
		width_pt: 340.0,
		height_pt: 150.0,
		margin_pt: [12.0; 4],
	};
	let exported = export_at_with(
		&source,
		Arc::new(sheet),
		true,
		Metadata::default(),
		geometry,
		FootnotePlacement::PageBottom,
	);
	assert!(exported.pages > 2, "{}", exported.pages);
	let table_width = geometry.text_px().0 * PT_PER_PX;
	let mut repeated = false;
	for (page, items) in exported.pagination.pages.iter().enumerate() {
		if items
			.iter()
			.any(|item| item.block == 0 && item.repeat_header)
		{
			repeated = true;
			assert!(page > 0);
		}
		let body_bottom = items
			.iter()
			.map(|item| item.y + (item.bottom - item.top) * item.scale)
			.fold(0.0_f32, f32::max);
		for item in &exported.pagination.footnotes[page] {
			assert!(
				body_bottom <= item.y + 0.01,
				"page {}: body {} overlaps footnote {}",
				page + 1,
				body_bottom,
				item.y
			);
		}
	}
	assert!(repeated, "the table header must repeat on later pages");
	let mut all = String::new();
	let mut compact = Vec::new();
	let mut reference_page = None;
	let mut note_page = None;
	for (number, id) in exported.pdf.get_pages() {
		let text = exported.pdf.extract_text(&[number]).unwrap();
		let page_compact = without_whitespace(&text);
		if page_compact.contains("v07") {
			reference_page = Some(number);
		}
		if page_compact.contains("TABLENOTEMARK") {
			note_page = Some(number);
		}
		let bytes = exported.pdf.get_page_content(id);
		let content = String::from_utf8_lossy(&bytes);
		assert_rules_do_not_cross_text(&content);
		let levels = horizontal_rule_levels(&content);
		assert_eq!(
			levels.len(),
			3,
			"page {number} must keep top, header and bottom rules: {levels:?}"
		);
		assert!(
			(levels[0].1 - 1.5).abs() < 0.01
				&& (levels[1].1 - 0.75).abs() < 0.01
				&& (levels[2].1 - 1.5).abs() < 0.01,
			"page {number} rule widths: {levels:?}"
		);
		for level in &levels {
			assert!(
				(level.2 - table_width).abs() < 0.5,
				"page {number}: duplicated or incomplete rule at {level:?}"
			);
		}
		assert!(
			page_compact.contains("Key") && page_compact.contains("Value"),
			"page {number} is missing the repeated header: {text:?}"
		);
		all.push_str(&page_compact);
		compact.push(page_compact);
	}
	assert_eq!(
		compact
			.iter()
			.map(|text| text.matches("TABLENOTEMARK").count())
			.sum::<usize>(),
		1,
		"the footnote text must appear once"
	);
	for row in 0..24 {
		for prefix in ["k", "v"] {
			let token = format!("{prefix}{row:02}");
			assert_eq!(
				all.matches(&token).count(),
				1,
				"{token} must be exported exactly once: {all:?}"
			);
		}
	}
	let reference_page = reference_page.expect("the reference page");
	let note_page = note_page.expect("the footnote page");
	assert_eq!(
		note_page, reference_page,
		"footnote stays on its table page"
	);
	// The table reference reaches the footnote and the footnote's number
	// returns to the reference on the same page.
	let page_id = exported.pdf.get_pages()[&reference_page];
	let annotations = exported.pdf.get_page_annotations(page_id).unwrap();
	assert_eq!(annotations.len(), 2, "{annotations:?}");
	let note = markview_layout::document::AnchorId::FootnoteDefinition(
		markview_layout::document::FootnoteId::new("note"),
	);
	let (note_target_page, note_y) =
		exported.pagination.footnote_targets[&note][0];
	let note_pdf_y =
		geometry.height_pt - geometry.text_pt()[1] - note_y * PT_PER_PX;
	let destinations: Vec<(u32, f32)> = annotations
		.iter()
		.map(|annotation| annotation_destination(&exported.pdf, annotation))
		.collect();
	assert_eq!(note_target_page as u32 + 1, reference_page);
	let note_hits = destinations
		.iter()
		.filter(|(page, y)| {
			*page == reference_page && (*y - note_pdf_y).abs() < 0.01
		})
		.count();
	assert_eq!(note_hits, 1, "{destinations:?}");
	let return_y = destinations
		.iter()
		.find(|(_, y)| (*y - note_pdf_y).abs() >= 0.01)
		.expect("the return destination")
		.1;
	assert!(
		return_y > note_pdf_y,
		"the return must point above the footnote: {return_y} vs {note_pdf_y}"
	);
}

#[test]
fn html_table_and_markdown_footnote_paginate_together_with_booktabs_rules() {
	let mut sheet = (*print()).clone();
	sheet.merge(&Stylesheet::named_rules("booktabs").unwrap());
	let mut source = String::from("See the note[^note].\n\n");
	source.push_str(
		"<table><thead><tr><th>Key</th><th>Value</th></tr></thead><tbody>",
	);
	for row in 0..24 {
		source.push_str(&format!(
			"<tr><td>hk{row:02}</td><td>hv{row:02}</td></tr>"
		));
	}
	source.push_str("</tbody></table>\n\n[^note]: HTMLTABLENOTE body text.\n");
	let geometry = PageGeometry {
		width_pt: 340.0,
		height_pt: 140.0,
		margin_pt: [12.0; 4],
	};
	let exported = export_at_with(
		&source,
		Arc::new(sheet),
		true,
		Metadata::default(),
		geometry,
		FootnotePlacement::PageBottom,
	);
	assert!(exported.pages > 2, "{}", exported.pages);
	let mut all = String::new();
	let mut note_page = None;
	let mut repeated = false;
	for (page, items) in exported.pagination.pages.iter().enumerate() {
		if items
			.iter()
			.any(|item| item.repeat_header && item.block > 0)
		{
			repeated = true;
			assert!(page > 0);
		}
		let body_bottom = items
			.iter()
			.map(|item| item.y + (item.bottom - item.top) * item.scale)
			.fold(0.0_f32, f32::max);
		for item in &exported.pagination.footnotes[page] {
			assert!(
				body_bottom <= item.y + 0.01,
				"page {}: body {} overlaps footnote {}",
				page + 1,
				body_bottom,
				item.y
			);
		}
	}
	assert!(repeated, "the HTML table header must repeat");
	for (number, id) in exported.pdf.get_pages() {
		let text = exported.pdf.extract_text(&[number]).unwrap();
		let compact = without_whitespace(&text);
		if compact.contains("HTMLTABLENOTE") {
			note_page = Some(number);
		}
		let table_page = exported.pagination.pages[number as usize - 1]
			.iter()
			.any(|item| item.block > 0);
		if table_page {
			let bytes = exported.pdf.get_page_content(id);
			let content = String::from_utf8_lossy(&bytes);
			assert_rules_do_not_cross_text(&content);
			let levels = horizontal_rule_levels(&content);
			assert_eq!(
				levels.len(),
				3,
				"page {number} must carry booktabs rules: {levels:?}"
			);
			assert!(
				compact.contains("Key") && compact.contains("Value"),
				"page {number} is missing the repeated header: {text:?}"
			);
		}
		all.push_str(&compact);
	}
	assert_eq!(
		all.matches("HTMLTABLENOTE").count(),
		1,
		"the footnote text must appear once"
	);
	for row in 0..24 {
		for prefix in ["hk", "hv"] {
			let token = format!("{prefix}{row:02}");
			assert_eq!(
				all.matches(&token).count(),
				1,
				"{token} must be exported exactly once: {all:?}"
			);
		}
	}
	let reference_page = exported
		.pagination
		.targets
		.iter()
		.find_map(|(anchor, (page, _))| {
			matches!(
				anchor,
				markview_layout::document::AnchorId::FootnoteReference { .. }
			)
			.then_some(*page as u32 + 1)
		})
		.expect("the reference destination");

	assert_eq!(
		note_page.expect("the footnote page"),
		reference_page,
		"footnote stays on its reference page"
	);
	let page_id = exported.pdf.get_pages()[&reference_page];
	let annotations = exported.pdf.get_page_annotations(page_id).unwrap();
	assert_eq!(annotations.len(), 2, "{annotations:?}");
	let note = markview_layout::document::AnchorId::FootnoteDefinition(
		markview_layout::document::FootnoteId::new("note"),
	);
	let (note_target_page, note_y) =
		exported.pagination.footnote_targets[&note][0];
	let note_pdf_y =
		geometry.height_pt - geometry.text_pt()[1] - note_y * PT_PER_PX;
	let destinations: Vec<(u32, f32)> = annotations
		.iter()
		.map(|annotation| annotation_destination(&exported.pdf, annotation))
		.collect();
	assert_eq!(note_target_page as u32 + 1, reference_page);
	assert_eq!(
		destinations
			.iter()
			.filter(|(page, y)| {
				*page == reference_page && (*y - note_pdf_y).abs() < 0.01
			})
			.count(),
		1,
		"{destinations:?}"
	);
	let return_y = destinations
		.iter()
		.find(|(_, y)| (*y - note_pdf_y).abs() >= 0.01)
		.expect("the return destination")
		.1;
	assert!(
		return_y > note_pdf_y,
		"the return must point above the footnote: {return_y} vs {note_pdf_y}"
	);
}

#[test]
fn repeated_header_footnote_links_stay_on_the_current_page() {
	let mut source = String::from("| Key[^head] | Value |\n|---|---|\n");
	for row in 0..24 {
		source.push_str(&format!("| k{row} | v{row} |\n"));
	}
	source.push_str("\n[^head]: Header note.\n");
	let exported = export_at_with(
		&source,
		print(),
		true,
		Metadata::default(),
		PageGeometry {
			width_pt: 360.,
			height_pt: 220.,
			margin_pt: [20.; 4],
		},
		FootnotePlacement::PageBottom,
	);
	assert!(exported.pages > 1);
	for (page, id) in exported.pdf.get_pages() {
		let annotations = exported.pdf.get_page_annotations(id).unwrap();
		assert_eq!(annotations.len(), 2);
		for annotation in annotations {
			let (destination, _) =
				annotation_destination(&exported.pdf, annotation);
			assert_eq!(
				destination, page,
				"the note and its reference must link within page {page}"
			);
		}
	}
}

#[test]
fn right_aligned_equation_tags_export_at_the_column_edge_in_pdf() {
	let mut aligned = (*print()).clone();
	aligned.merge(
		&Stylesheet::named_rules("right-align-equation-numbers").unwrap(),
	);
	let source = concat!(
		"$$x\\tag{A}$$\n\n",
		"$$\\begin{align}a&=1\\\\b&=2\\tag{B}\\end{align}$$\n\n",
		"After.\n",
	);
	let geometry = PageGeometry {
		width_pt: 420.0,
		height_pt: 240.0,
		margin_pt: [18.0; 4],
	};
	let right = export_at(
		source,
		Arc::new(aligned.clone()),
		false,
		Metadata::default(),
		geometry,
	);
	let compact =
		export_at(source, print(), false, Metadata::default(), geometry);
	assert_eq!(right.pages, 1);
	let rightmost = |pdf: &lopdf::Document| {
		let bytes = pdf.get_page_content(pdf.get_pages()[&1]);
		let content = String::from_utf8_lossy(&bytes)
			.replace("Tm(", "Tm (")
			.replace("Tm[", "Tm [");
		horizontal_fills_and_text(&content)
			.1
			.into_iter()
			.map(|(_, x, _)| x)
			.reduce(f32::max)
			.unwrap()
	};
	let max_right = rightmost(&right.pdf);
	let max_compact = rightmost(&compact.pdf);
	assert!(
		max_right > max_compact + 10.0,
		"right-aligned tag ends at {max_right}, compact at {max_compact}; \
		 text area ends near {}",
		geometry.width_pt - 18.0
	);
	assert!((max_right - (geometry.width_pt - 18.0)).abs() < 25.0);
	let narrow = PageGeometry {
		width_pt: 130.0,
		height_pt: 240.0,
		margin_pt: [10.0; 4],
	};
	let squeeze =
		export_at(source, print(), false, Metadata::default(), narrow);
	let squeezed = export_at(
		source,
		Arc::new(aligned),
		false,
		Metadata::default(),
		narrow,
	);
	assert_eq!(squeezed.pages, squeeze.pages);
}
