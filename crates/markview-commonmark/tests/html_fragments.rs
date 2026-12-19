use markview_commonmark::{parse, reparse};
use markview_document::{BlockKind, InlineKind, plain_text, visit_blocks};
use std::sync::Arc;

const INVOICE: &str =
	include_str!("../../markview-render/tests/fixtures/html-invoice.md");

#[test]
fn invoice_fragment_keeps_all_rows_without_article_extraction() {
	let doc = parse(INVOICE);
	assert_eq!(doc.map.validate(INVOICE, &doc.document), Ok(()));
	assert_eq!(doc.blocks().len(), 2);
	let BlockKind::Table(table) = doc.blocks()[1].kind() else {
		panic!("missing HTML table")
	};
	let rows: Vec<_> = table.groups.iter().flat_map(|g| &g.rows).collect();
	assert_eq!(table.columns.len(), 8);
	assert_eq!(rows.len(), 6);
	let spans: Vec<_> = rows
		.iter()
		.flat_map(|r| &r.cells)
		.map(|c| c.colspan)
		.collect();
	assert_eq!(spans.len(), 34);
	assert_eq!(
		spans.into_iter().filter(|&n| n > 1).collect::<Vec<_>>(),
		[3, 3, 7, 3, 3]
	);
	let cell = |row: usize, col: usize| {
		let BlockKind::Paragraph(rich) = rows[row].cells[col].blocks[0].kind()
		else {
			panic!("missing cell text")
		};
		assert!(
			rich.iter()
				.all(|i| !matches!(i.kind, InlineKind::LineBreak(_)))
		);
		plain_text(rich)
	};
	assert_eq!(cell(0, 1), "Example StudioReference 1024");
	assert_eq!(
		cell(0, 3),
		"12>3-x+4+5++67890-<+12/3456789*1*23/456<7/89>012><34>567*890<+1+2345+67890-12345>6*7*8/901>23*4>5/+-"
	);
	assert_eq!(cell(2, 0), "Color pencils");
	assert_eq!(cell(3, 7), "17.00");
	assert_eq!(cell(5, 1), "Example ShopReference 2048");
	let edited = INVOICE.replace("Box", "Case");
	let next = reparse(&doc, Arc::from(edited.as_str()));
	assert_eq!(next.map.validate(&edited, &next.document), Ok(()));
	assert_eq!(next.blocks(), parse(edited).blocks());
}

#[test]
fn fragments_share_block_ids_anchors_and_link_locations_with_markdown() {
	let src = "# A\n\n> <h2 id='custom'>A</h2><p><a name='old' href='./x'>One</a></p>\n> <table><caption>Caption</caption><tr><td><p><a href='./x'>Two</a></p><ul><li>Item</li></ul></td></tr></table>\n> <dl><dt>Term</dt><dd>Definition</dd></dl><figure><img src='local.png'><figcaption>Caption</figcaption></figure>\n\n# A";
	let doc = parse(src);
	assert_eq!(doc.map.validate(src, &doc.document), Ok(()));
	for anchor in ["custom", "a", "a-1", "a-2", "old"] {
		assert!(doc.anchor_block(anchor).is_some(), "{anchor}");
	}
	let mut ids = std::collections::HashSet::new();
	let mut links = vec![];
	let mut images = vec![];
	for root in doc.blocks() {
		root.images(&mut images);
		visit_blocks(root, &mut |block| {
			assert!(ids.insert(block.id()));
			assert!(src.get(doc.block_source(block).unwrap()).is_some());
			if let BlockKind::Paragraph(rich) = block.kind() {
				for link in rich.iter().filter_map(|i| i.link.as_ref()) {
					links.push(link.occurrence().get() as usize - 1);
				}
			}
		});
	}
	assert_eq!(
		links,
		src.match_indices("<a ")
			.map(|(at, _)| at)
			.collect::<Vec<_>>()
	);
	assert_eq!(images[0].address(), "local.png");
	let BlockKind::Quote { blocks, .. } = doc.blocks()[1].kind() else {
		panic!()
	};
	assert!(matches!(blocks[2].kind(), BlockKind::Table(_)));
	assert!(matches!(blocks[3].kind(), BlockKind::DefinitionList(_)));
	assert!(matches!(blocks[4].kind(), BlockKind::Figure { .. }));
}

#[test]
fn semantics_and_private_attributes_are_isolated() {
	let src = "<p data-mv-math='1' data-mv-latex='fake'><x-tag><mark>**literal**</mark></x-tag><script>hidden</script><style>secret</style></p><pre><code class='language-rust'>a<br>b</code></pre>\n\nA <mark>**bold**</mark> <n>word</n><style>x</style>!";
	let doc = parse(src);
	assert_eq!(doc.map.validate(src, &doc.document), Ok(()));
	let BlockKind::Paragraph(first) = doc.blocks()[0].kind() else {
		panic!()
	};
	assert_eq!(plain_text(first), "**literal**");
	assert!(first[0].style.mark && !first[0].style.bold);
	assert!(
		matches!(doc.blocks()[1].kind(), BlockKind::Code { language, text } if language == "rust" && text == "a\nb")
	);
	let BlockKind::Paragraph(last) = doc.blocks()[2].kind() else {
		panic!()
	};
	assert_eq!(plain_text(last), "A bold word!");
	assert!(last.iter().any(|i| i.style.mark && i.style.bold));
}

#[test]
fn table_overflow_is_local_and_blank_lines_preserve_markdown() {
	let src = "<table><tr><td colspan='99999999'>x</td></tr></table>\n\nAfter\n\n<table>\n\n**normal Markdown**\n\n</table>\n\n```html\n<table></table>\n```";
	let doc = parse(src);
	assert_eq!(doc.map.validate(src, &doc.document), Ok(()));
	assert!(
		matches!(doc.blocks()[0].kind(), BlockKind::Code { language, .. } if language == "HTML source")
	);
	assert!(
		matches!(doc.blocks()[1].kind(), BlockKind::Paragraph(text) if plain_text(text) == "After")
	);
	assert!(doc.blocks().iter().any(|block| {
		matches!(block.kind(), BlockKind::Paragraph(text) if text[0].style.bold)
	}));
	assert!(
		matches!(doc.blocks().last().unwrap().kind(), BlockKind::Code { language, .. } if language == "html")
	);
}

#[test]
fn deeply_nested_fragments_fall_back_without_losing_adjacent_blocks() {
	for open in [
		"<blockquote>".repeat(500),
		"<ul><li>".repeat(500),
		"<dl><dd>".repeat(500),
		"<div>".repeat(500),
		"<table><tr><td>".repeat(500),
		format!("<p>{}", "<span>".repeat(9_000)),
	] {
		let src = format!("{open}text\n\nAfter");
		let doc = parse(src.as_str());
		assert_eq!(doc.map.validate(&src, &doc.document), Ok(()));
		assert!(
			matches!(doc.blocks()[0].kind(), BlockKind::Code { language, .. } if language == "HTML source")
		);
		assert!(
			matches!(doc.blocks().last().unwrap().kind(), BlockKind::Paragraph(text) if plain_text(text) == "After")
		);
	}
}

#[test]
fn html5_closes_nested_links_and_preserves_styled_images() {
	let source =
		"<p><a href='/a'>x<a href='/b'><b><img src='pic.png'></b></a>z</a></p>";
	let doc = parse(source);
	let BlockKind::Paragraph(text) = doc.blocks()[0].kind() else {
		panic!("missing paragraph")
	};
	assert_eq!(text.len(), 3);
	assert_eq!(text[0].link_url(), Some("/a"));
	assert_eq!(text[1].link_url(), Some("/b"));
	assert!(text[1].style.bold);
	assert!(
		matches!(&text[1].kind, InlineKind::Image(image) if image.address() == "pic.png")
	);
	assert_eq!(text[2].link_url(), None);
}

proptest::proptest! {
	#[test]
	fn malformed_fragments_keep_valid_source_ranges(
		pieces in proptest::collection::vec(
			proptest::sample::select(vec![
				"<table>", "<td>", "</table>", "<figure>", "<details>", "<summary>",
				"</summary>", "</details>", "<p>", "</p>", "<svg/>", "<a href='x'>",
				"<pre>", "</pre>", "<style>", "</style>", "<n>", "</4</n>",
				"中文", "&amp;", "🍎", "**bold**", "\n> ", "\n\n", " ",
			]), 1..40
		),
	) {
		let source = format!("> <div>{}</div>\n\nTail", pieces.concat());
		let doc = parse(source.as_str());
		proptest::prop_assert_eq!(doc.map.validate(&source, &doc.document), Ok(()));
	}
}

#[test]
fn cross_block_paragraph_keeps_markdown_and_consumes_the_close() {
	let doc = parse("<p>Lead\n\n**Body**\n\n</p>\n\nAfter");
	let texts: Vec<_> = doc
		.blocks()
		.iter()
		.map(|b| match b.kind() {
			BlockKind::Paragraph(rich) => plain_text(rich),
			other => panic!("unexpected block {other:?}"),
		})
		.collect();
	assert_eq!(texts, ["Lead", "Body", "After"]);
	assert!(
		matches!(doc.blocks()[1].kind(), BlockKind::Paragraph(r) if r[0].style.bold)
	);
}

#[test]
fn table_structural_elements_keep_fragment_targets() {
	let doc = parse(
		"<table id='t'><caption id='c'>Title</caption><tbody id='g'><tr id='r'><td id='d'>Cell</td></tr></tbody></table>",
	);
	let missing: Vec<_> = ["t", "d", "c", "g", "r"]
		.into_iter()
		.filter(|id| doc.anchor_block(*id).is_none())
		.collect();
	assert!(missing.is_empty(), "missing targets {missing:?}");
}

#[test]
fn inherited_language_hints_do_not_multiply_unbounded_strings() {
	let mut totals = Vec::new();
	for count in [256, 512] {
		let s = format!(
			"<div data-language='{}'>{}</div>",
			"a".repeat(32768),
			"<pre>x</pre>".repeat(count)
		);
		let doc = parse(s.as_str());
		assert_eq!(doc.blocks().len(), count);
		totals.push(
			doc.blocks()
				.iter()
				.map(|block| match block.kind() {
					BlockKind::Code { language, text } if text == "x" => {
						language.len()
					}
					_ => panic!("missing preformatted text"),
				})
				.sum::<usize>(),
		);
	}
	assert!(
		totals.iter().all(|n| *n < 65536),
		"retained bytes {totals:?}"
	);
}

#[test]
fn inline_script_closing_within_emphasis_keeps_visible_suffix() {
	use comrak::{Arena, nodes::NodeValue, parse_document};
	let src = "head <script>*hidden</script>visible* tail";
	let arena = Arena::new();
	let root = parse_document(&arena, src, &Default::default());
	let emphasis = root
		.descendants()
		.find(|node| matches!(node.data.borrow().value, NodeValue::Emph(_)))
		.unwrap();
	assert!(emphasis.children().any(|child| {
        matches!(&child.data.borrow().value, NodeValue::HtmlInline(tag) if tag == "</script>")
    }));
	let texts = [false, true].map(|ofm| {
		let d = markview_commonmark::parse_with(
			src,
			markview_commonmark::Dialect {
				ofm,
				..Default::default()
			},
		);
		let BlockKind::Paragraph(rich) = d.blocks()[0].kind() else {
			panic!()
		};
		plain_text(rich)
	});
	assert_eq!(texts, ["head visible tail"; 2]);
}

#[test]
fn disclosures_preserve_complete_figures() {
	let fig =
		"<figure><img src='x.png'><figcaption>Caption</figcaption></figure>";
	let standalone = parse(fig);
	let wrapped =
		parse(format!("<details open><summary>S</summary>{fig}</details>"));
	let BlockKind::Details { blocks, .. } = wrapped.blocks()[0].kind() else {
		panic!()
	};
	assert!(
		matches!(standalone.blocks()[0].kind(), BlockKind::Figure { caption: Some(c), .. } if plain_text(c) == "Caption")
	);
	assert_eq!(blocks[0].kind(), standalone.blocks()[0].kind());
}

#[test]
fn transparent_wrappers_preserve_table_structure() {
	let table = "<table><tr><td>A</td><td>B</td></tr></table>";
	let plain = parse(format!("<div>{table}</div>"));
	let wrapped = parse(format!("<div><x-a><x-b>{table}</x-b></x-a></div>"));
	assert!(
		matches!(plain.blocks()[0].kind(), BlockKind::Table(t) if t.columns.len() == 2)
	);
	assert_eq!(wrapped.blocks()[0].kind(), plain.blocks()[0].kind());
}

#[test]
fn reordered_table_links_keep_source_occurrences() {
	let src = "<table><tfoot><tr><td><a href='x'>Foot</a></td></tr></tfoot><tbody><tr><td><a href='x'>Body</a></td></tr></tbody></table>";
	let doc = parse(src);
	let BlockKind::Table(table) = doc.blocks()[0].kind() else {
		panic!()
	};
	let (labels, offsets): (Vec<_>, Vec<_>) = table
		.cell_blocks()
		.map(|b| {
			let BlockKind::Paragraph(rich) = b.kind() else {
				panic!()
			};
			(
				plain_text(rich),
				rich[0].link.as_ref().unwrap().occurrence().get() as usize - 1,
			)
		})
		.unzip();
	assert_eq!(labels, ["Body", "Foot"]);
	assert_eq!(
		offsets,
		[src.rfind("<a ").unwrap(), src.find("<a ").unwrap()]
	);
}

#[test]
fn nested_structural_targets_are_navigable() {
	let doc = parse(
		"<table><colgroup id='cols'><col id='col'></colgroup><tbody id='empty'></tbody><tr><td><figure><img src='x'><figcaption id='caption'>Cap</figcaption></figure><details><summary id='summary'>S</summary>Body</details><br id='line'></td></tr></table>",
	);
	let missing: Vec<_> =
		["cols", "col", "empty", "caption", "summary", "line"]
			.into_iter()
			.filter(|id| doc.anchor_block(*id).is_none())
			.collect();
	assert!(missing.is_empty(), "missing targets {missing:?}");
}

#[test]
fn a_quotation_preserves_disclosures_across_markdown_blocks() {
	use comrak::{Arena, nodes::NodeValue, parse_document};
	let src = "<blockquote><details><summary>S</summary>\n\n**Body**\n\n</details></blockquote>";
	let arena = Arena::new();
	let ast = parse_document(&arena, src, &Default::default());
	let kinds: Vec<_> = ast
		.children()
		.map(|child| {
			matches!(child.data.borrow().value, NodeValue::HtmlBlock(_))
		})
		.collect();
	assert_eq!(kinds, [true, false, true]);
	let doc = parse(src);
	let mut found = false;
	for root in doc.blocks() {
		visit_blocks(root, &mut |block| {
			if let BlockKind::Details {
				summary, blocks, ..
			} = block.kind()
			{
				assert_eq!(plain_text(summary), "S");
				assert!(blocks.iter().any(|b|matches!(b.kind(), BlockKind::Paragraph(t) if plain_text(t)=="Body" && t[0].style.bold)), "{blocks:?}");
				found = true;
			}
			if let BlockKind::Code { text, .. } = block.kind() {
				assert!(!text.contains("</details>"));
			}
		});
	}
	assert!(found);
}

#[test]
fn a_summary_heading_keeps_its_explicit_id() {
	let doc = parse(
		"<details><summary><h3 id='target'>Title</h3></summary>Body</details>",
	);
	let BlockKind::Details { summary, .. } = doc.blocks()[0].kind() else {
		panic!()
	};
	assert_eq!(plain_text(summary), "Title");
	assert!(doc.anchor_block("target").is_some());
}

#[test]
fn figures_preserve_disclosures_as_children() {
	let fig = "<figure><details open><summary>S</summary><img src='x.png'></details><figcaption>Cap</figcaption></figure>";
	let table = parse(format!("<table><tr><td>{fig}</td></tr></table>"));
	let BlockKind::Table(table) = table.blocks()[0].kind() else {
		panic!()
	};
	let inner = table.cell_blocks().next().unwrap().kind();
	let BlockKind::Figure {
		caption: Some(c),
		blocks,
	} = inner
	else {
		panic!()
	};
	assert_eq!(plain_text(c), "Cap");
	assert!(matches!(
		blocks[0].kind(),
		BlockKind::Details {
			default_open: true,
			..
		}
	));
	assert_eq!(parse(fig).blocks()[0].kind(), inner);
}

#[test]
fn opaque_links_do_not_take_the_next_visible_occurrence() {
	let src = "<p><svg width='10' height='10'><a href='x'><rect width='10' height='10'/></a></svg><a href='x'>Visible</a></p>";
	let doc = parse(src);
	let BlockKind::Paragraph(text) = doc.blocks()[0].kind() else {
		panic!()
	};
	let InlineKind::Image(image) = &text[0].kind else {
		panic!()
	};
	let svg = percent_encoding::percent_decode_str(image.address())
		.decode_utf8()
		.unwrap();
	assert!(svg.contains("<a href="), "{svg}");
	assert!(matches!(&text[1].kind, InlineKind::Text(t) if t=="Visible"));
	assert_eq!(
		text[1].link.as_ref().unwrap().occurrence().get() as usize - 1,
		src.rfind("<a ").unwrap()
	);
}
#[test]
fn deep_suffix_does_not_discard_a_disclosure_close() {
	use comrak::{Arena, nodes::NodeValue, parse_document};
	let suffix = format!("</details>{}", "<div>".repeat(257));
	let src = format!(
		"<details open><summary>S</summary>\n\n**Body**\n\n{suffix}\n\n# After"
	);
	let arena = Arena::new();
	let ast = parse_document(&arena, &src, &Default::default());
	assert!(ast.children().any(|n| matches!(&n.data.borrow().value,NodeValue::HtmlBlock(raw) if raw.literal.trim()==suffix)));
	let doc = parse(src.as_str());
	let BlockKind::Details {
		blocks, summary, ..
	} = doc.blocks()[0].kind()
	else {
		panic!("lost disclosure: {:?}", doc.blocks()[0].kind())
	};
	assert_eq!(plain_text(summary), "S");
	assert_eq!(blocks.len(), 1);
	assert!(
		matches!(blocks[0].kind(), BlockKind::Paragraph(t) if plain_text(t)=="Body" && t[0].style.bold)
	);
	assert!(matches!(doc.blocks()[1].kind(), BlockKind::Code { .. }));
	assert!(
		matches!(doc.blocks().last().unwrap().kind(),BlockKind::Heading{text,..} if plain_text(text)=="After")
	);
}

#[test]
fn named_block_links_keep_both_targets() {
	let doc = parse(
		"<div><a id='new' name='old' href='x'><ul><li>Item</li></ul></a></div>",
	);
	let BlockKind::List { items, .. } = doc.blocks()[0].kind() else {
		panic!()
	};
	assert!(
		matches!(items[0].blocks[0].kind(),BlockKind::Paragraph(t) if t[0].link_url()==Some("x"))
	);
	assert!(doc.anchor_block("new").is_some());
	assert!(doc.anchor_block("old").is_some());
}

#[test]
fn addresses_keep_contact_tables() {
	let table = "<table><tr><td>Name</td><td>Phone</td></tr></table>";
	let control = parse(format!("<div>{table}</div>"));
	let doc = parse(format!("<address>{table}</address>"));
	assert!(
		matches!(control.blocks()[0].kind(),BlockKind::Table(t) if t.columns.len()==2)
	);
	assert_eq!(doc.blocks()[0].kind(), control.blocks()[0].kind());
}

#[test]
fn custom_svg_prefixes_are_transparent() {
	use comrak::{Arena, nodes::NodeValue, parse_document};
	let mut texts = vec![];
	for tag in ["x-icon", "svg-icon"] {
		let src = format!("<{tag}>\n<mark>Label</mark>\n</{tag}>");
		let arena = Arena::new();
		let root = parse_document(&arena, &src, &Default::default());
		assert_eq!(root.children().count(), 1);
		assert!(matches!(
			root.first_child().unwrap().data.borrow().value,
			NodeValue::HtmlBlock(_)
		));
		for ofm in [false, true] {
			let doc = markview_commonmark::parse_with(
				src.as_str(),
				markview_commonmark::Dialect {
					ofm,
					..Default::default()
				},
			);
			texts.push(matches!(doc.blocks()[0].kind(),BlockKind::Paragraph(t) if t[0].style.mark && plain_text(t)=="Label"));
		}
	}
	assert_eq!(texts, [true; 4]);
}

fn parse_preset(src: &str, ofm: bool) -> markview_commonmark::MarkdownParse {
	markview_commonmark::parse_with(
		src,
		markview_commonmark::Dialect {
			ofm,
			..Default::default()
		},
	)
}

#[test]
fn wrapped_items_keep_their_order_and_styles() {
	let raw = "<ul><x-format><li><mark>A</mark></li></x-format><li>B</li></ul>";
	let plain = raw.replace("<x-format>", "").replace("</x-format>", "");
	for ofm in [false, true] {
		let doc = parse_preset(raw, ofm);
		let control = parse_preset(&plain, ofm);
		let BlockKind::List { items, .. } = control.blocks()[0].kind() else {
			panic!()
		};
		assert_eq!(items.len(), 2);
		assert!(
			matches!(items[0].blocks[0].kind(),BlockKind::Paragraph(t) if t[0].style.mark && plain_text(t)=="A")
		);
		assert_eq!(doc.blocks()[0].kind(), control.blocks()[0].kind());
	}
}

#[test]
fn deletion_style_spans_nested_blocks_without_leaking() {
	for ofm in [false, true] {
		let control = parse_preset("<div><del>Before</del> End</div>", ofm);
		assert!(
			matches!(control.blocks()[0].kind(),BlockKind::Paragraph(t) if t[0].style.strike)
		);
		let doc = parse_preset(
			"<div><del>Before<p>Inside</p>After</del> End</div>",
			ofm,
		);
		let words: Vec<_> = doc
			.blocks()
			.iter()
			.flat_map(|b| {
				let BlockKind::Paragraph(r) = b.kind() else {
					panic!()
				};
				r.iter().map(|i| {
					let InlineKind::Text(t) = &i.kind else {
						panic!()
					};
					(t.trim(), i.style.strike)
				})
			})
			.collect();
		assert_eq!(
			words,
			[
				("Before", true),
				("Inside", true),
				("After", true),
				("End", false)
			]
		);
	}
}

#[test]
fn a_nested_disclosure_keeps_the_first_summary_and_the_extra_target() {
	let disclosure = "<details open><summary>First</summary><summary id='extra'>Second</summary>Body</details>";
	for source in [
		disclosure.to_string(),
		format!("<figure>{disclosure}</figure>"),
	] {
		let doc = parse(source);
		let mut found = false;
		visit_blocks(&doc.blocks()[0], &mut |b| {
			if let BlockKind::Details {
				summary, blocks, ..
			} = b.kind()
			{
				assert_eq!(plain_text(summary), "First");
				assert!(
					matches!(blocks[0].kind(),BlockKind::Paragraph(t) if plain_text(t)=="Second")
				);
				assert!(blocks[0].anchors().iter().any(|a| a == "extra"));
				found = true;
			}
		});
		assert!(found);
	}
}
#[test]
fn grouped_definitions_keep_the_wrapper_target() {
	let src = "[jump](#pair)\n\n<dl><div id='pair'><dt id='term'>Name</dt><dd id='body'>Value</dd></div></dl>";
	let targets = [false, true].map(|ofm| {
		let doc = parse_preset(src, ofm);
		["term", "body", "pair"].map(|id| doc.anchor_block(id).is_some())
	});
	assert_eq!(targets, [[true; 3]; 2]);
}

#[test]
fn complete_disclosures_inherit_outer_deletion_styles() {
	use comrak::{Arena, nodes::NodeValue, parse_document};
	let body = "<del>Before<details open><summary>S</summary>Inside</details>After</del> End";
	let mut results = vec![];
	for tag in ["figure", "div"] {
		let src = format!("<{tag}>{body}</{tag}>");
		let arena = Arena::new();
		let root = parse_document(&arena, &src, &Default::default());
		assert_eq!(root.children().count(), 1);
		assert!(matches!(
			root.first_child().unwrap().data.borrow().value,
			NodeValue::HtmlBlock(_)
		));
		for ofm in [false, true] {
			let doc = parse_preset(&src, ofm);
			let mut words = Vec::new();
			for b in doc.blocks() {
				visit_blocks(b, &mut |b| {
					if let BlockKind::Paragraph(r)
					| BlockKind::Details { summary: r, .. } = b.kind()
					{
						for i in r {
							if let InlineKind::Text(t) = &i.kind {
								words.push((
									t.trim().to_owned(),
									i.style.strike,
								));
							}
						}
					}
				});
			}
			results.push(words);
		}
	}
	let expected = vec![
		("Before".to_string(), true),
		("S".to_string(), true),
		("Inside".to_string(), true),
		("After".to_string(), true),
		("End".to_string(), false),
	];
	assert_eq!(results, vec![expected; 4]);
}

#[test]
fn list_group_targets_are_not_lost() {
	let src = "<ul><x-format id='pair'><li>A</li></x-format></ul>";
	assert!(parse(src).anchor_block("pair").is_some());
}

#[test]
fn reconstructed_links_share_the_source_address() {
	let url = "x".repeat(32768);
	let mut retained = vec![];
	for n in [128, 256] {
		let src = format!(
			"<table><tr><td><p><a href='{url}'>X</p>{}</a></td></tr></table>",
			"<p>Y</p>".repeat(n)
		);
		let doc = parse(src);
		let BlockKind::Table(table) = doc.blocks()[0].kind() else {
			panic!()
		};
		let mut addresses = std::collections::HashSet::new();
		assert_eq!(table.cell_blocks().count(), n + 1);
		for b in table.cell_blocks() {
			let BlockKind::Paragraph(rich) = b.kind() else {
				panic!()
			};
			let address = rich[0].link.as_ref().unwrap().as_str();
			assert_eq!(address, url);
			addresses.insert(address.as_ptr());
		}
		retained.push(addresses.len() * url.len());
	}
	assert_eq!(retained, [url.len(); 2]);
}

#[test]
fn optional_paragraph_ends_do_not_consume_nesting_depth() {
	use comrak::{Arena, nodes::NodeValue, parse_document};
	for separator in ["", "\n\n"] {
		let mut counts = vec![];
		for tag in ["<p>Text</p>", "<p>Text"] {
			let src = format!(
				"{}\n\n# After",
				format!("{tag}{separator}").repeat(257)
			);
			let arena = Arena::new();
			let root = parse_document(&arena, &src, &Default::default());
			assert_eq!(
				root.children()
					.filter(|n| matches!(
						n.data.borrow().value,
						NodeValue::HtmlBlock(_)
					))
					.count(),
				if separator.is_empty() { 1 } else { 257 }
			);
			assert!(matches!(
				root.first_child().unwrap().data.borrow().value,
				NodeValue::HtmlBlock(_)
			));
			for ofm in [false, true] {
				let doc = parse_preset(&src, ofm);
				let paragraphs = doc
					.blocks()
					.iter()
					.filter(
						|b| matches!(b.kind(),BlockKind::Paragraph(t) if plain_text(t)=="Text"),
					)
					.count();
				let literals=doc.blocks().iter().filter(|b|matches!(b.kind(),BlockKind::Code{language,..} if language=="HTML source")).count();
				let after = matches!(doc.blocks().last().unwrap().kind(),BlockKind::Heading{text,..} if plain_text(text)=="After");
				counts.push((paragraphs, literals, after));
			}
		}
		assert_eq!(counts, [(257, 0, true); 4]);
	}
}

#[test]
fn hidden_list_groups_are_skipped() {
	let mut labels = vec![];
	for ofm in [false, true] {
		for hidden in [false, true] {
			let src = format!(
				"<ul><x-format aria-hidden='{hidden}'><li>Duplicate</li></x-format><li>Visible</li></ul>"
			);
			let doc = parse_preset(&src, ofm);
			let BlockKind::List { items, .. } = doc.blocks()[0].kind() else {
				panic!()
			};
			labels.push(
				items
					.iter()
					.map(|item| {
						let BlockKind::Paragraph(t) = item.blocks[0].kind()
						else {
							panic!()
						};
						plain_text(t)
					})
					.collect::<Vec<_>>()
					.join(","),
			);
		}
	}
	assert_eq!(
		labels,
		[
			"Duplicate,Visible",
			"Visible",
			"Duplicate,Visible",
			"Visible"
		]
	);
}

#[test]
fn reconstructed_names_are_unique() {
	let name = "x".repeat(32768);
	let mut sizes = Vec::new();
	for n in [128, 256] {
		let doc = parse(format!(
			"<table><tr><td><p><a name='{name}' href='x'>X</p>{}</a></td></tr></table>",
			"<p>Y</p>".repeat(n)
		));
		let BlockKind::Table(table) = doc.blocks()[0].kind() else {
			panic!()
		};
		let mut bytes = 0;
		assert_eq!(table.cell_blocks().count(), n + 1);
		for b in table.cell_blocks() {
			let BlockKind::Paragraph(t) = b.kind() else {
				panic!()
			};
			assert_eq!(t.last().unwrap().link_url(), Some("x"));
			for i in t {
				if let InlineKind::Anchor(id) = &i.kind {
					assert_eq!(id, &name);
					bytes += id.len();
				}
			}
		}
		sizes.push(bytes);
	}
	assert_eq!(sizes, [name.len(); 2]);
}

#[test]
fn reconstructed_links_keep_one_occurrence_per_source_tag() {
	let src = "<table><tr><td><p><a href='x'>X</p><p>Y</p><p>Z</p></a><p><a href='x'>Later</a></p><p><a href='x'>Last</a></p></td></tr></table>";
	let doc = parse(src);
	let BlockKind::Table(table) = doc.blocks()[0].kind() else {
		panic!()
	};
	let (words, positions): (Vec<_>, Vec<_>) = table
		.cell_blocks()
		.map(|b| {
			let BlockKind::Paragraph(t) = b.kind() else {
				panic!()
			};
			(
				plain_text(t),
				t[0].link.as_ref().unwrap().occurrence().get() as usize - 1,
			)
		})
		.unzip();
	assert_eq!(words, ["X", "Y", "Z", "Later", "Last"]);
	let offsets: Vec<_> = src.match_indices("<a ").map(|(at, _)| at).collect();
	assert_eq!(
		positions,
		[offsets[0], offsets[0], offsets[0], offsets[1], offsets[2]]
	);
}

#[test]
fn hidden_groups_suppress_disclosures() {
	for ofm in [false, true] {
		for (tag, hidden) in [("div", false), ("figure", true), ("div", true)] {
			let src = format!(
				"<{tag} aria-hidden='{hidden}'><details open><summary>Duplicate</summary>Secret</details></{tag}><p>Visible</p>"
			);
			let doc = parse_preset(&src, ofm);
			let mut words = vec![];
			for root in doc.blocks() {
				visit_blocks(root, &mut |b| {
					if let BlockKind::Paragraph(t)
					| BlockKind::Details { summary: t, .. } = b.kind()
					{
						words.push(plain_text(t))
					}
				});
			}
			assert_eq!(
				words.join(","),
				if hidden {
					"Visible"
				} else {
					"Duplicate,Secret,Visible"
				},
				"{src}"
			);
		}
	}
}

#[test]
fn summary_keeps_flow_content_text() {
	for (body, expected) in [
		("<ul><li>Item</li></ul>", "Item"),
		("<pre>Important</pre>", "Important"),
	] {
		let src =
			format!("<details open><summary>{body}</summary>Body</details>");
		let doc = parse(src.as_str());
		let BlockKind::Details {
			summary, blocks, ..
		} = doc.blocks()[0].kind()
		else {
			panic!("missing disclosure: {:?}", doc.blocks()[0].kind())
		};
		assert_eq!(plain_text(summary), expected, "{src}");
		assert!(
			blocks.iter().any(
				|b| matches!(b.kind(), BlockKind::Paragraph(t) if plain_text(t) == "Body")
			),
			"{src}"
		);
	}
}

#[test]
fn inline_hidden_html_is_suppressed() {
	let inline = parse("Visible <span aria-hidden='true'>secret</span> done");
	let block =
		parse("<p>Visible <span aria-hidden='true'>secret</span> done</p>");
	let text = |doc: &markview_commonmark::MarkdownParse| {
		let mut words = vec![];
		for root in doc.blocks() {
			visit_blocks(root, &mut |b| {
				if let BlockKind::Paragraph(t) = b.kind() {
					words.push(plain_text(t));
				}
			});
		}
		words.join(" ")
	};
	let inline = text(&inline);
	let block = text(&block);
	assert!(!block.contains("secret"), "{block:?}");
	assert!(!inline.contains("secret"), "{inline:?}");
	assert!(
		inline.contains("Visible") && inline.contains("done"),
		"{inline:?}"
	);
}

#[test]
fn unclosed_hidden_container_is_suppressed() {
	for src in [
		"<div aria-hidden='true'>Secret",
		"<div aria-hidden='true'>Secret</div>",
		"<p aria-hidden='true'>Secret",
	] {
		let doc = parse(src);
		let mut visible = String::new();
		for root in doc.blocks() {
			visit_blocks(root, &mut |b| match b.kind() {
				BlockKind::Paragraph(t)
				| BlockKind::Heading { text: t, .. }
				| BlockKind::Details { summary: t, .. } => visible.push_str(&plain_text(t)),
				BlockKind::Code { text, .. } => visible.push_str(text),
				_ => {}
			});
		}
		assert!(!visible.contains("Secret"), "{src}: {visible:?}");
	}
}

#[test]
fn hidden_details_drops_summary_and_body() {
	let src = "<details open aria-hidden='true'><summary>Secret</summary>Body</details>";
	let doc = parse(src);
	let mut visible = String::new();
	for root in doc.blocks() {
		visit_blocks(root, &mut |b| {
			if let BlockKind::Paragraph(t)
			| BlockKind::Heading { text: t, .. }
			| BlockKind::Details { summary: t, .. } = b.kind()
			{
				visible.push_str(&plain_text(t));
			}
		});
	}
	assert!(!visible.contains("Secret"), "{src}: {visible:?}");
	assert!(!visible.contains("Body"), "{src}: {visible:?}");
}

#[test]
fn summary_separates_multiple_blocks() {
	for body in ["<p>One</p><p>Two</p>", "<ul><li>One</li><li>Two</li></ul>"] {
		let src =
			format!("<details open><summary>{body}</summary>Body</details>");
		let doc = parse(src.as_str());
		let BlockKind::Details { summary, .. } = doc.blocks()[0].kind() else {
			panic!()
		};
		let text = plain_text(summary);
		assert!(
			text.contains("One") && text.contains("Two"),
			"{src}: {text:?}"
		);
		assert!(!text.contains("OneTwo"), "{src}: {text:?}");
	}
}

#[test]
fn template_links_do_not_consume_visible_occurrences() {
	let src = "<p><template><a href='x'>Ghost</a></template><a href='x'>Visible</a></p>";
	let doc = parse(src);
	let BlockKind::Paragraph(rich) = doc.blocks()[0].kind() else {
		panic!("missing paragraph")
	};
	let visible = rich
		.iter()
		.find(|i| matches!(&i.kind, InlineKind::Text(t) if t == "Visible"))
		.expect("visible link text");
	assert_eq!(visible.link_url(), Some("x"));
	let offset = visible.link.as_ref().unwrap().occurrence().get() as usize - 1;
	assert_eq!(offset, src.rfind("<a ").unwrap(), "{src}");
}

#[test]
fn cdata_bogus_comment_links_keep_their_offset() {
	let src = "<p>before<![CDATA[ <x> <a href='x'>One</a> ]]>after</p>";
	let doc = parse(src);
	let BlockKind::Paragraph(rich) = doc.blocks()[0].kind() else {
		panic!("missing paragraph")
	};
	let link = rich
		.iter()
		.find(|i| matches!(&i.kind, InlineKind::Text(t) if t == "One"))
		.expect("rendered link text");
	assert_eq!(link.link_url(), Some("x"));
	let offset = link.link.as_ref().unwrap().occurrence().get() as usize - 1;
	assert_eq!(offset, src.find("<a href").unwrap(), "{src}");
}

#[test]
fn hidden_summary_drops_text_and_anchor() {
	let src = "<details open><summary aria-hidden='true' id='secret'>Secret</summary>Body</details>";
	let doc = parse(src);
	let BlockKind::Details {
		summary, blocks, ..
	} = doc.blocks()[0].kind()
	else {
		panic!("missing disclosure: {:?}", doc.blocks()[0].kind())
	};
	assert!(!plain_text(summary).contains("Secret"), "{src}");
	assert!(doc.anchor_block("secret").is_none(), "{src}");
	assert!(
		blocks.iter().any(
			|b| matches!(b.kind(), BlockKind::Paragraph(t) if plain_text(t) == "Body")
		),
		"{src}"
	);
}

#[test]
fn foster_parented_links_keep_their_own_occurrences() {
	let src = "<table><tr><td><a href='x'>Cell</a></td></tr><a href='x'>Moved</a><tr><td>Second</td></tr></table>";
	let doc = parse(src);
	let mut found = std::collections::HashMap::new();
	for root in doc.blocks() {
		visit_blocks(root, &mut |b| {
			if let BlockKind::Paragraph(rich) = b.kind() {
				for inline in rich {
					if let InlineKind::Text(t) = &inline.kind
						&& matches!(t.as_str(), "Cell" | "Moved")
					{
						let link = inline.link.as_ref().expect("linked text");
						found.insert(
							t.clone(),
							link.occurrence().get() as usize - 1,
						);
					}
				}
			}
		});
	}
	let cell = src.find("Cell").unwrap();
	let cell_offset = src[..cell].rfind("<a ").unwrap();
	let moved = src.find("Moved").unwrap();
	let moved_offset = src[..moved].rfind("<a ").unwrap();
	assert_eq!(found.get("Cell"), Some(&cell_offset), "{src}");
	assert_eq!(found.get("Moved"), Some(&moved_offset), "{src}");
}

#[test]
fn hidden_id_does_not_shadow_visible_legacy_anchor() {
	let src = "<p><span id='x' aria-hidden='true'>Hidden</span><a name='x'>Target</a></p>";
	let doc = parse(src);
	let BlockKind::Paragraph(rich) = doc.blocks()[0].kind() else {
		panic!("missing paragraph")
	};
	assert!(!plain_text(rich).contains("Hidden"), "{src}");
	assert!(plain_text(rich).contains("Target"), "{src}");
	assert!(doc.anchor_block("x").is_some(), "{src}");
}

#[test]
fn hidden_structural_children_do_not_claim_anchors() {
	let hidden = parse(
		"<figure><figcaption aria-hidden='true' id='secret'>Hidden</figcaption></figure>",
	);
	assert!(hidden.anchor_block("secret").is_none());
	let src = "<figure><figcaption aria-hidden='true' id='x'>Hidden</figcaption><p><a id='x'>Visible</a></p></figure>";
	let doc = parse(src);
	let mut visible = None;
	let mut anchors = Vec::new();
	for root in doc.blocks() {
		visit_blocks(root, &mut |b| {
			if let BlockKind::Paragraph(rich) = b.kind()
				&& plain_text(rich).contains("Visible")
			{
				visible = Some(b.id());
				anchors.extend(rich.iter().filter_map(|i| {
					if let InlineKind::Anchor(a) = &i.kind {
						Some(a.clone())
					} else {
						None
					}
				}));
			}
		});
	}
	assert_eq!(doc.anchor_block("x").map(|b| b.id()), visible, "{src}");
	assert!(anchors.iter().any(|a| a == "x"), "{src}: {anchors:?}");
}

#[test]
fn link_origins_match_tricky_html_tokens() {
	for src in [
		"<p><a href='x'/>One</p>",
		"<p><a href='x'/>One<a href='y'/>Two</p>",
		"<p><!--><a href='x'>One</a></p>",
		"<p><!-- x --!><a href='x'>One</a></p>",
	] {
		let doc = parse(src);
		let mut links = Vec::new();
		for root in doc.blocks() {
			visit_blocks(root, &mut |b| {
				if let BlockKind::Paragraph(rich) = b.kind() {
					for inline in rich {
						if let (InlineKind::Text(t), Some(link)) =
							(&inline.kind, &inline.link)
							&& matches!(t.as_str(), "One" | "Two")
						{
							let offset = src[..src.find(t.as_str()).unwrap()]
								.rfind("<a ")
								.unwrap();
							links.push((
								t.clone(),
								link.occurrence().get() as usize - 1,
								offset,
							));
						}
					}
				}
			});
		}
		assert!(!links.is_empty(), "{src}");
		for (text, got, expected) in &links {
			assert_eq!(got, expected, "{src}: {text} -> {got}");
		}
		if links.len() == 2 {
			assert_ne!(links[0].1, links[1].1, "{src}: {links:?}");
		}
	}
}

#[test]
fn inline_hidden_svg_is_suppressed() {
	for src in [
		"Visible <svg aria-hidden='true' id='secret'><text>Secret</text></svg> done",
		"<p>Visible <svg aria-hidden='true' id='secret'><text>Secret</text></svg> done</p>",
	] {
		let doc = parse(src);
		assert!(doc.anchor_block("secret").is_none(), "{src}");
		let mut images = Vec::new();
		let mut words = Vec::new();
		for root in doc.blocks() {
			root.images(&mut images);
			visit_blocks(root, &mut |b| {
				if let BlockKind::Paragraph(rich) = b.kind() {
					words.push(plain_text(rich));
				}
			});
		}
		assert!(images.is_empty(), "{src}: {} images", images.len());
		let words = words.join(" ");
		assert!(
			words.contains("Visible") && words.contains("done"),
			"{src}: {words:?}"
		);
		assert!(!words.contains("Secret"), "{src}: {words:?}");
	}
}

#[test]
fn inline_skipped_content_is_dropped() {
	for tag in ["template", "noscript"] {
		let inline = format!("A <{tag}><b>secret</b></{tag}> B");
		let block = format!("<p>{inline}</p>");
		for src in [inline, block] {
			let doc = parse(src.as_str());
			let mut words = Vec::new();
			for root in doc.blocks() {
				visit_blocks(root, &mut |b| {
					if let BlockKind::Paragraph(rich) = b.kind() {
						words.push(plain_text(rich));
					}
				});
			}
			let words = words.join(" ");
			assert!(
				words.contains('A') && words.contains('B'),
				"{src}: {words:?}"
			);
			assert!(!words.contains("secret"), "{src}: {words:?}");
		}
	}
}

#[test]
fn hidden_close_inside_markdown_wrapper_restores_visibility() {
	let src = "head <span aria-hidden='true'>*hidden</span>visible* tail";
	let doc = parse(src);
	let BlockKind::Paragraph(rich) = doc.blocks()[0].kind() else {
		panic!("missing paragraph")
	};
	let text = plain_text(rich);
	assert!(!text.contains("hidden"), "{src}: {text:?}");
	assert!(text.contains("visible"), "{src}: {text:?}");
	assert!(text.contains("tail"), "{src}: {text:?}");
	let visible_italic = rich.iter().any(|inline| {
		inline.style.italic
			&& matches!(&inline.kind, InlineKind::Text(t) if t.contains("visible"))
	});
	assert!(visible_italic, "{src}: {rich:?}");
}

#[test]
fn nested_html_svg_keeps_xmlns() {
	let decode = |doc: &markview_commonmark::MarkdownParse| {
		let mut images = Vec::new();
		for root in doc.blocks() {
			root.images(&mut images);
		}
		let image = images.first().expect("missing image");
		let encoded = image
			.address()
			.strip_prefix("data:image/svg+xml,")
			.expect("svg data address");
		percent_encoding::percent_decode_str(encoded)
			.decode_utf8()
			.unwrap()
			.into_owned()
	};
	let standalone = parse(
		"<svg width='10' height='10'><rect width='10' height='10'/></svg>",
	);
	let nested = parse(
		"<div>\n<svg width='10' height='10'><rect width='10' height='10'/></svg>\n</div>",
	);
	let namespace = "xmlns=\"http://www.w3.org/2000/svg\"";
	assert!(decode(&standalone).contains(namespace));
	let nested = decode(&nested);
	assert!(nested.contains(namespace), "{nested}");
}

#[test]
fn hidden_colgroup_children_do_not_expose_anchors() {
	let hidden = parse(
		"<table><colgroup aria-hidden='true'><col id='secret'></colgroup><tr><td>x</td></tr></table>",
	);
	assert!(hidden.anchor_block("secret").is_none());
	let visible = parse(
		"<table><colgroup><col id='visible'></colgroup><tr><td>x</td></tr></table>",
	);
	assert!(visible.anchor_block("visible").is_some());
}

fn all_paragraph_text(doc: &markview_commonmark::MarkdownParse) -> String {
	let mut words = Vec::new();
	for root in doc.blocks() {
		visit_blocks(root, &mut |b| match b.kind() {
			BlockKind::Paragraph(t) | BlockKind::Heading { text: t, .. } => {
				words.push(plain_text(t))
			}
			_ => {}
		});
	}
	words.join(" ")
}

#[test]
fn hidden_paragraph_stops_before_following_blocks() {
	for (src, visible) in [
		("<p aria-hidden='true'>Hidden<h2>Visible</h2>", "Visible"),
		(
			"<p aria-hidden='true'>Hidden<ul><li>Visible</li></ul>",
			"Visible",
		),
	] {
		let doc = parse(src);
		let text = all_paragraph_text(&doc);
		assert!(!text.contains("Hidden"), "{src}: {text:?}");
		assert!(text.contains(visible), "{src}: {text:?}");
	}
}

#[test]
fn stray_close_does_not_reset_paragraph_state() {
	let src = "<p aria-hidden='true'>Hidden</div><p>Visible</p>";
	let doc = parse(src);
	let text = all_paragraph_text(&doc);
	assert!(!text.contains("Hidden"), "{src}: {text:?}");
	assert!(text.contains("Visible"), "{src}: {text:?}");
}

#[test]
fn dom_summary_separates_multiple_blocks() {
	let src = "<figure><details open><summary><p>One</p><p>Two</p></summary>Body</details></figure>";
	let doc = parse(src);
	let mut found = false;
	visit_blocks(&doc.blocks()[0], &mut |b| {
		if let BlockKind::Details { summary, .. } = b.kind() {
			let text = plain_text(summary);
			assert!(
				text.contains("One") && text.contains("Two"),
				"{src}: {text:?}"
			);
			assert!(!text.contains("OneTwo"), "{src}: {text:?}");
			found = true;
		}
	});
	assert!(found, "{src}");
}

#[test]
fn unquoted_attribute_quote_keeps_link_offset() {
	let src = "<p>Lead <a href='x' title=it's>One</a></p>";
	let doc = parse(src);
	let BlockKind::Paragraph(rich) = doc.blocks()[0].kind() else {
		panic!("missing paragraph")
	};
	let link = rich
		.iter()
		.find(|i| {
			matches!(&i.kind, InlineKind::Text(t) if t.contains("One"))
				&& i.link.is_some()
		})
		.expect("linked One");
	assert_eq!(
		link.link.as_ref().unwrap().occurrence().get() as usize - 1,
		src.find("<a ").unwrap(),
		"{src}"
	);
}

#[test]
fn summary_keeps_image_and_anchor_only_content() {
	let src = "<details><summary><img src='x.png'></summary>Body</details>";
	let doc = parse(src);
	let BlockKind::Details { summary, .. } = doc.blocks()[0].kind() else {
		panic!("missing disclosure")
	};
	assert!(
		summary.iter().any(|inline| {
			matches!(&inline.kind, InlineKind::Image(image) if image.address() == "x.png")
		}),
		"{src}: {summary:?}"
	);
	let src = "<details><summary><span id='t'></span></summary>Body</details>";
	let doc = parse(src);
	assert!(doc.anchor_block("t").is_some(), "{src}");
}

#[test]
fn block_html_title_is_hidden() {
	let inline = "before <title>Secret</title> after";
	let block = "<p>before <title>Secret</title> after</p>";
	for src in [inline, block] {
		let doc = parse(src);
		let text = all_paragraph_text(&doc);
		assert!(!text.contains("Secret"), "{src}: {text:?}");
		assert!(
			text.contains("before") && text.contains("after"),
			"{src}: {text:?}"
		);
	}
}

#[test]
fn empty_table_row_does_not_share_next_row_anchor_block() {
	let src = "<table><tbody><tr id='empty'></tr><tr><td id='cell'>Cell</td></tr></tbody></table>";
	let doc = parse(src);
	let empty = doc.anchor_block("empty").map(|b| b.id());
	let cell = doc.anchor_block("cell").map(|b| b.id());
	assert!(cell.is_some(), "{src}");
	assert_ne!(empty, cell, "{src}");
}

#[test]
fn dom_summary_separates_block_from_following_text() {
	let src = "<figure><details open><summary><p>One</p>Two</summary>Body</details></figure>";
	let doc = parse(src);
	let mut summary = None;
	visit_blocks(&doc.blocks()[0], &mut |b| {
		if let BlockKind::Details { summary: s, .. } = b.kind() {
			summary = Some(plain_text(s));
		}
	});
	let summary = summary.expect("missing disclosure");
	assert!(
		summary.contains("One") && summary.contains("Two"),
		"{src}: {summary:?}"
	);
	assert!(!summary.contains("OneTwo"), "{src}: {summary:?}");
}

#[test]
fn dom_summary_block_child_id_keeps_target() {
	let src = "<figure><details open><summary><p id='target'>Title</p></summary>Body</details></figure>";
	let doc = parse(src);
	let mut found = false;
	visit_blocks(&doc.blocks()[0], &mut |b| {
		if let BlockKind::Details { summary, .. } = b.kind() {
			assert_eq!(plain_text(summary), "Title", "{src}");
			found = true;
		}
	});
	assert!(found, "{src}");
	assert!(doc.anchor_block("target").is_some(), "{src}");
}

#[test]
fn skipped_inline_id_does_not_shadow_visible_legacy_anchor() {
	let src = "<div><noscript><span id='x'></span></noscript><a name='x'>Visible</a></div>";
	let doc = parse(src);
	let text = all_paragraph_text(&doc);
	assert!(text.contains("Visible"), "{src}: {text:?}");
	assert!(doc.anchor_block("x").is_some(), "{src}: {text:?}");
}

#[test]
fn double_escaped_script_does_not_shift_link_origins() {
	let src = "<div><script><!--<script></script><a href='x'>fake</a></script><a href='x'>Visible</a><a href='y'>Two</a></div>";
	let doc = parse(src);
	let mut found = Vec::new();
	for root in doc.blocks() {
		visit_blocks(root, &mut |b| {
			if let BlockKind::Paragraph(rich) = b.kind() {
				for inline in rich {
					if let InlineKind::Text(t) = &inline.kind
						&& matches!(t.as_str(), "Visible" | "Two")
					{
						let offset = inline
							.link
							.as_ref()
							.expect("linked visible text")
							.occurrence()
							.get()
							as usize
							- 1;
						found.push((t.clone(), offset));
					}
				}
			}
		});
	}
	assert_eq!(
		found,
		vec![
			(
				"Visible".to_string(),
				src[..src.find("Visible").unwrap()].rfind("<a ").unwrap()
			),
			(
				"Two".to_string(),
				src[..src.find("Two").unwrap()].rfind("<a ").unwrap()
			),
		],
		"{src}"
	);
}

#[test]
fn hidden_inline_raw_text_does_not_close_outer_hidden_scope() {
	for tag in ["script", "style"] {
		let src = format!(
			"head <span aria-hidden='true'><{tag}></span>secret</{tag}>tail</span>visible"
		);
		let doc = parse(src.as_str());
		let text = all_paragraph_text(&doc);
		assert!(!text.contains("secret"), "{src}: {text:?}");
		assert!(!text.contains("tail"), "{src}: {text:?}");
		assert!(text.contains("visible"), "{src}: {text:?}");
	}
}

#[test]
fn hidden_pre_content_is_not_code_text() {
	let src = "<pre><span aria-hidden='true'>secret</span>visible</pre>";
	let doc = parse(src);
	let BlockKind::Code { text, .. } = doc.blocks()[0].kind() else {
		panic!("missing code block: {:?}", doc.blocks()[0].kind())
	};
	assert_eq!(text, "visible", "{src}");
}

#[test]
fn hidden_inline_depth_fallback_keeps_text_hidden() {
	let src = format!(
		"<span aria-hidden='true'>{}secret{}</span>visible",
		"**".repeat(260),
		"**".repeat(260)
	);
	let doc = parse(src.as_str());
	let text = all_paragraph_text(&doc);
	assert!(!text.contains("secret"), "{src}: {text:?}");
	assert!(text.contains("visible"), "{src}: {text:?}");
}

#[test]
fn hidden_table_cell_is_omitted_from_grid() {
	let src = "<table><tr><td aria-hidden='true' align='right'>Hidden</td><td>Visible</td></tr></table>";
	let doc = parse(src);
	let BlockKind::Table(table) = doc.blocks()[0].kind() else {
		panic!("missing table")
	};
	assert_eq!(table.columns.len(), 1, "{src}");
	assert!(table.columns[0].align.is_none(), "{src}");
	let cells = &table.groups[0].rows[0].cells;
	assert_eq!(cells.len(), 1, "{src}");
	let BlockKind::Paragraph(rich) = cells[0].blocks[0].kind() else {
		panic!("missing cell paragraph")
	};
	assert_eq!(plain_text(rich), "Visible", "{src}");
}

#[test]
fn hidden_definition_body_is_omitted() {
	let src = "<dl><dt>Term</dt><dd aria-hidden='true'>Hidden</dd><dd>Visible</dd></dl>";
	let doc = parse(src);
	let BlockKind::DefinitionList(items) = doc.blocks()[0].kind() else {
		panic!("missing definition list")
	};
	assert_eq!(items.len(), 1, "{src}");
	assert_eq!(items[0].definitions.len(), 1, "{src}");
	let BlockKind::Paragraph(rich) = items[0].definitions[0][0].kind() else {
		panic!("missing definition paragraph")
	};
	assert_eq!(plain_text(rich), "Visible", "{src}");
}

#[test]
fn explicit_html_id_reserves_heading_slug() {
	let src = "<h1 id='heading'>Title</h1>\n\n# Heading";
	let doc = parse(src);
	let mut later_anchor = None;
	for root in doc.blocks() {
		visit_blocks(root, &mut |b| {
			if let BlockKind::Heading { text, anchor, .. } = b.kind()
				&& plain_text(text) == "Heading"
			{
				later_anchor = Some(anchor.clone());
			}
		});
	}
	assert_eq!(later_anchor.as_deref(), Some("heading-1"), "{src}");
	assert!(doc.anchor_block("heading-1").is_some(), "{src}");
}

#[test]
fn hidden_legacy_void_and_foreign_self_closing_tags_stay_visible_after() {
	for src in [
		"A <keygen aria-hidden='true'>B C",
		"A <basefont aria-hidden='true'>B C",
		"A <bgsound aria-hidden='true'>B C",
		"A <frame aria-hidden='true'>B C",
		"A <math aria-hidden='true'/>B C",
	] {
		let doc = parse(src);
		let text = all_paragraph_text(&doc);
		assert!(text.contains('B') && text.contains('C'), "{src}: {text:?}");
	}
}

#[test]
fn template_scan_ignores_script_literals() {
	let src = "<div><template><script>const s = \"<template>\";</script></template><p>After</p></div>";
	let doc = parse(src);
	let text = all_paragraph_text(&doc);
	assert!(text.contains("After"), "{src}: {text:?}");
	let mut literals = Vec::new();
	for root in doc.blocks() {
		visit_blocks(root, &mut |b| {
			if let BlockKind::Code { language, text } = b.kind()
				&& language == "HTML source"
			{
				literals.push(text.to_owned());
			}
		});
	}
	assert!(literals.is_empty(), "{src}: {literals:?}");
}

#[test]
fn fully_hidden_table_row_is_omitted() {
	let src = "<table><tr><td aria-hidden='true'>Hidden</td></tr><tr><td>Visible</td></tr></table>";
	let doc = parse(src);
	let BlockKind::Table(table) = doc.blocks()[0].kind() else {
		panic!("missing table")
	};
	assert_eq!(table.groups[0].rows.len(), 1, "{src}");
	let cells = &table.groups[0].rows[0].cells;
	assert_eq!(cells.len(), 1, "{src}");
	let BlockKind::Paragraph(rich) = cells[0].blocks[0].kind() else {
		panic!("missing cell paragraph")
	};
	assert_eq!(plain_text(rich), "Visible", "{src}");
}

#[test]
fn inline_self_closing_raw_text_is_still_hidden() {
	for tag in ["script", "style", "title", "textarea"] {
		let src = format!("Before <{tag}/>secret</{tag}> after");
		let doc = parse(src.as_str());
		let text = all_paragraph_text(&doc);
		assert!(!text.contains("secret"), "{src}: {text:?}");
		assert!(
			text.contains("Before") && text.contains("after"),
			"{src}: {text:?}"
		);
	}
}

#[test]
fn dom_summary_separates_blocks_inside_inline_wrapper() {
	let src = "<figure><details open><summary><span><p>One</p><p>Two</p></span></summary>Body</details></figure>";
	let doc = parse(src);
	let mut summary = None;
	visit_blocks(&doc.blocks()[0], &mut |b| {
		if let BlockKind::Details { summary: s, .. } = b.kind() {
			summary = Some(plain_text(s));
		}
	});
	let summary = summary.expect("missing disclosure");
	assert!(
		summary.contains("One") && summary.contains("Two"),
		"{src}: {summary:?}"
	);
	assert!(!summary.contains("OneTwo"), "{src}: {summary:?}");
}

#[test]
fn double_escaped_script_hides_containers() {
	let src = "<div><script><!--<script></script><details><summary>S</summary>Body</details></script></div>";
	let doc = parse(src);
	let mut details = 0;
	let mut words = Vec::new();
	for root in doc.blocks() {
		visit_blocks(root, &mut |b| {
			if let BlockKind::Details {
				summary, blocks, ..
			} = b.kind()
			{
				details += 1;
				words.push(plain_text(summary));
				for child in blocks {
					if let BlockKind::Paragraph(t) = child.kind() {
						words.push(plain_text(t));
					}
				}
			}
		});
	}
	assert_eq!(details, 0, "{src}: {words:?}");
}

#[test]
fn skipped_noscript_id_does_not_shadow_visible_legacy_anchor() {
	let src = "<div><noscript id='x'></noscript><h2>H</h2><a name='x'>Visible</a></div>";
	let doc = parse(src);
	let mut visible = None;
	for root in doc.blocks() {
		visit_blocks(root, &mut |b| {
			if let BlockKind::Paragraph(rich) = b.kind()
				&& plain_text(rich).contains("Visible")
			{
				visible = Some(b.id());
			}
		});
	}
	let visible = visible.expect("visible paragraph");
	assert_eq!(
		doc.anchor_block("x").map(|b| b.id()),
		Some(visible),
		"{src}"
	);
}

#[test]
fn prefix_parse_does_not_invent_slash_container_source() {
	for tag in ["div", "details"] {
		let source: Arc<str> = format!("<{tag}/>\n\nText\n\n</{tag}>").into();
		let cut = source.find('\n').unwrap() + 1;
		let Some(prefix) = markview_commonmark::parse_prefix(&source, cut)
		else {
			continue;
		};
		let mut literals = Vec::new();
		for root in prefix.blocks() {
			visit_blocks(root, &mut |b| {
				if let BlockKind::Code { language, text } = b.kind()
					&& language == "HTML source"
				{
					literals.push(text.to_owned());
				}
			});
		}
		assert!(literals.is_empty(), "{tag}: {literals:?}");
	}
}

#[test]
fn nested_pre_slash_stays_inside_outer_pre() {
	let src = "<pre><pre/></pre><details><summary>S</summary>B</details>";
	let doc = parse(src);
	let mut details = 0;
	let mut code = String::new();
	for root in doc.blocks() {
		visit_blocks(root, &mut |b| match b.kind() {
			BlockKind::Details { .. } => details += 1,
			BlockKind::Code { text, .. } => code.push_str(text),
			_ => {}
		});
	}
	assert_eq!(details, 0, "{src}");
	assert!(code.contains('S') && code.contains('B'), "{src}: {code:?}");
}

#[test]
fn implicit_container_close_does_not_emit_empty_literal() {
	for src in [
		"<div><p>One</div><p>Two</p>",
		"<details><p>One</details><p>Two</p>",
	] {
		let doc = parse(src);
		let mut literals = Vec::new();
		for root in doc.blocks() {
			visit_blocks(root, &mut |b| {
				if let BlockKind::Code { language, text } = b.kind()
					&& language == "HTML source"
				{
					literals.push(text.to_owned());
				}
			});
		}
		assert!(literals.is_empty(), "{src}: {literals:?}");
		let text = all_paragraph_text(&doc);
		assert!(
			text.contains("One") && text.contains("Two"),
			"{src}: {text:?}"
		);
	}
}

#[test]
fn skipped_html_wrappers_hide_nested_blocks() {
	for tag in ["noscript", "iframe", "button", "select"] {
		let src = format!(
			"<div><{tag}><details open><summary>Secret</summary>Body</details></{tag}></div>"
		);
		let doc = parse(src.as_str());
		let mut words = Vec::new();
		for root in doc.blocks() {
			visit_blocks(root, &mut |b| match b.kind() {
				BlockKind::Paragraph(t)
				| BlockKind::Heading { text: t, .. }
				| BlockKind::Details { summary: t, .. } => words.push(plain_text(t)),
				_ => {}
			});
		}
		let words = words.join(" ");
		assert!(!words.contains("Secret"), "{src}: {words:?}");
		assert!(!words.contains("Body"), "{src}: {words:?}");
	}
}

#[test]
fn hidden_content_inside_deep_fallback_stays_hidden() {
	let src = format!(
		"{}<span aria-hidden='true'>Secret</span>Visible{}",
		"**".repeat(260),
		"**".repeat(260)
	);
	let doc = parse(src.as_str());
	let text = all_paragraph_text(&doc);
	assert!(!text.contains("Secret"), "{src}: {text:?}");
	assert!(text.contains("Visible"), "{src}: {text:?}");
}

#[test]
fn hidden_checkbox_does_not_set_task_state() {
	let src = "<ul><li><span aria-hidden='true'><input type='checkbox' checked></span>Visible</li></ul>";
	let doc = parse(src);
	let BlockKind::List { items, .. } = doc.blocks()[0].kind() else {
		panic!("missing list")
	};
	assert_eq!(items[0].checked, None, "{src}");
}

#[test]
fn foreign_breakout_links_keep_their_own_occurrences() {
	let src =
		"<div><svg><p><a href='x'>One</a></p></svg><a href='y'>Two</a></div>";
	let doc = parse(src);
	let mut found = Vec::new();
	for root in doc.blocks() {
		visit_blocks(root, &mut |b| {
			if let BlockKind::Paragraph(rich) = b.kind() {
				for inline in rich {
					if let InlineKind::Text(t) = &inline.kind
						&& matches!(t.as_str(), "One" | "Two")
						&& let Some(link) = &inline.link
					{
						found.push((
							t.clone(),
							link.as_str().to_owned(),
							link.occurrence().get() as usize - 1,
						));
					}
				}
			}
		});
	}
	let one = src[..src.find("One").unwrap()].rfind("<a ").unwrap();
	let two = src[..src.find("Two").unwrap()].rfind("<a ").unwrap();
	assert_eq!(
		found,
		vec![
			("One".to_string(), "x".to_string(), one),
			("Two".to_string(), "y".to_string(), two),
		],
		"{src}"
	);
}

#[test]
fn hidden_script_inside_pre_is_not_code_text() {
	let src = "<pre><script>secret()</script>visible</pre>";
	let doc = parse(src);
	let BlockKind::Code { text, .. } = doc.blocks()[0].kind() else {
		panic!("missing code block")
	};
	assert_eq!(text, "visible", "{src}");
}

#[test]
fn skipped_list_child_does_not_claim_anchor() {
	let src =
		"<ul><style id='ghost'></style><li><a id='ghost'>Visible</a></li></ul>";
	let doc = parse(src);
	let mut visible = None;
	let mut anchors = Vec::new();
	for root in doc.blocks() {
		visit_blocks(root, &mut |b| {
			if let BlockKind::Paragraph(rich) = b.kind()
				&& plain_text(rich).contains("Visible")
			{
				visible = Some(b.id());
				anchors.extend(rich.iter().filter_map(|i| {
					if let InlineKind::Anchor(a) = &i.kind {
						Some(a.clone())
					} else {
						None
					}
				}));
			}
		});
	}
	let visible = visible.expect("visible paragraph");
	assert_eq!(
		doc.anchor_block("ghost").map(|b| b.id()),
		Some(visible),
		"{src}"
	);
	assert!(anchors.iter().any(|a| a == "ghost"), "{src}: {anchors:?}");
	let src = "<ul><style id='ghost'></style><li>Item</li></ul>";
	let doc = parse(src);
	assert!(doc.anchor_block("ghost").is_none(), "{src}");
}

#[test]
fn font_and_closing_foreign_breakouts_keep_link_occurrences() {
	for src in [
		"<div><svg><font color=red><a href='x'>One</a></svg><a href='y'>Two</a></div>",
		"<div><svg></p><a href='x'>One</a></svg><a href='y'>Two</a></div>",
	] {
		let doc = parse(src);
		let mut found = Vec::new();
		for root in doc.blocks() {
			visit_blocks(root, &mut |b| {
				if let BlockKind::Paragraph(rich) = b.kind() {
					for inline in rich {
						if let InlineKind::Text(t) = &inline.kind
							&& matches!(t.as_str(), "One" | "Two")
							&& let Some(link) = &inline.link
						{
							found.push((
								t.clone(),
								link.as_str().to_owned(),
								link.occurrence().get() as usize - 1,
							));
						}
					}
				}
			});
		}
		let one = src[..src.find("One").unwrap()].rfind("<a ").unwrap();
		let two = src[..src.find("Two").unwrap()].rfind("<a ").unwrap();
		assert_eq!(
			found,
			vec![
				("One".to_string(), "x".to_string(), one),
				("Two".to_string(), "y".to_string(), two),
			],
			"{src}"
		);
	}
}

#[test]
fn script_escape_scan_is_bounded() {
	let src = format!("<script><!--{}", "<scriptx".repeat(20_000));
	let start = std::time::Instant::now();
	let _doc = parse(src.as_str());
	let elapsed = start.elapsed();
	assert!(
		elapsed < std::time::Duration::from_secs(5),
		"script scan took {elapsed:?}"
	);
}

#[test]
fn stray_paragraph_close_does_not_emit_html_source() {
	let src = "<p>a<div>b</div></p>";
	let doc = parse(src);
	let mut literals = Vec::new();
	let mut words = Vec::new();
	for root in doc.blocks() {
		visit_blocks(root, &mut |b| match b.kind() {
			BlockKind::Code { language, text } if language == "HTML source" => {
				literals.push(text.to_owned())
			}
			BlockKind::Paragraph(t) | BlockKind::Heading { text: t, .. } => {
				words.push(plain_text(t))
			}
			_ => {}
		});
	}
	assert!(literals.is_empty(), "{src}: {literals:?}");
	let words = words.join(" ");
	assert!(
		words.contains('a') && words.contains('b'),
		"{src}: {words:?}"
	);
}

#[test]
fn non_a_tag_prefix_does_not_shift_link_occurrence() {
	let src = "<div><a.b>x</a.b><a href='y'>V</a></div>";
	let doc = parse(src);
	let mut found = None;
	for root in doc.blocks() {
		visit_blocks(root, &mut |b| {
			if let BlockKind::Paragraph(rich) = b.kind() {
				for inline in rich {
					if let InlineKind::Text(t) = &inline.kind
						&& t == "V"
						&& let Some(link) = &inline.link
					{
						found = Some((
							link.as_str().to_owned(),
							link.occurrence().get() as usize - 1,
						));
					}
				}
			}
		});
	}
	let expected = src.find("<a href='y'>").unwrap();
	assert_eq!(found, Some(("y".to_string(), expected)), "{src}");
}

#[test]
fn foreign_cdata_does_not_shift_link_occurrence() {
	let src = "<div><svg><![CDATA[ x > </svg> <a href='fake'>F</a> ]]></svg><a href='real'>V</a></div>";
	let doc = parse(src);
	let mut found = None;
	for root in doc.blocks() {
		visit_blocks(root, &mut |b| {
			if let BlockKind::Paragraph(rich) = b.kind() {
				for inline in rich {
					if let InlineKind::Text(t) = &inline.kind
						&& t == "V"
						&& let Some(link) = &inline.link
					{
						found = Some((
							link.as_str().to_owned(),
							link.occurrence().get() as usize - 1,
						));
					}
				}
			}
		});
	}
	let expected = src.find("<a href='real'>").unwrap();
	assert_eq!(found, Some(("real".to_string(), expected)), "{src}");
}

#[test]
fn hidden_skipped_checkbox_does_not_control_task_state() {
	let src = "<ul><li><button><input type='checkbox' checked></button><input type='checkbox'>Item</li></ul>";
	let doc = parse(src);
	let BlockKind::List { items, .. } = doc.blocks()[0].kind() else {
		panic!("missing list")
	};
	assert_eq!(items[0].checked, Some(false), "{src}");
	let src = "<ul><li><noscript><input type='checkbox' checked></noscript>Item</li></ul>";
	let doc = parse(src);
	let BlockKind::List { items, .. } = doc.blocks()[0].kind() else {
		panic!("missing list")
	};
	assert_eq!(items[0].checked, None, "{src}");
}

#[test]
fn obsolete_raw_text_elements_do_not_parse_markup() {
	for tag in ["xmp", "noembed", "noframes"] {
		let src = format!(
			"<div><{tag}><details open><summary>S</summary>B</details></{tag}></div>"
		);
		let doc = parse(src.as_str());
		let mut details = 0;
		for root in doc.blocks() {
			visit_blocks(root, &mut |b| {
				if matches!(b.kind(), BlockKind::Details { .. }) {
					details += 1;
				}
			});
		}
		assert_eq!(details, 0, "{src}");
	}
}

#[test]
fn script_id_does_not_shadow_visible_legacy_anchor() {
	let src = "<p><script id='x'></script><a name='x'>Visible</a></p>";
	let doc = parse(src);
	let mut visible = None;
	let mut anchors = Vec::new();
	for root in doc.blocks() {
		visit_blocks(root, &mut |b| {
			if let BlockKind::Paragraph(rich) = b.kind()
				&& plain_text(rich).contains("Visible")
			{
				visible = Some(b.id());
				anchors.extend(rich.iter().filter_map(|i| {
					if let InlineKind::Anchor(a) = &i.kind {
						Some(a.clone())
					} else {
						None
					}
				}));
			}
		});
	}
	let visible = visible.expect("visible paragraph");
	assert_eq!(
		doc.anchor_block("x").map(|b| b.id()),
		Some(visible),
		"{src}"
	);
	assert!(anchors.iter().any(|a| a == "x"), "{src}: {anchors:?}");
}

#[test]
fn nested_foreign_close_keeps_later_link_occurrences() {
	let src = "<p><svg><math></svg><a href='x'>One</a><a href='y'>Two</a></p>";
	let doc = parse(src);
	let mut found = Vec::new();
	for root in doc.blocks() {
		visit_blocks(root, &mut |b| {
			if let BlockKind::Paragraph(rich) = b.kind() {
				for inline in rich {
					if let InlineKind::Text(t) = &inline.kind
						&& matches!(t.as_str(), "One" | "Two")
						&& let Some(link) = &inline.link
					{
						found.push((
							t.clone(),
							link.as_str().to_owned(),
							link.occurrence().get() as usize - 1,
						));
					}
				}
			}
		});
	}
	let one = src[..src.find("One").unwrap()].rfind("<a ").unwrap();
	let two = src[..src.find("Two").unwrap()].rfind("<a ").unwrap();
	assert_eq!(
		found,
		vec![
			("One".to_string(), "x".to_string(), one),
			("Two".to_string(), "y".to_string(), two),
		],
		"{src}"
	);
}

#[test]
fn math_fallback_hides_aria_hidden_text() {
	let src = "<p>Formula <math><mrow><mi>x</mi><mtext aria-hidden='true'>SECRET</mtext></mrow></math> value.</p>";
	let doc = parse(src);
	let text = all_paragraph_text(&doc);
	assert!(!text.contains("SECRET"), "{src}: {text:?}");
	assert!(
		text.contains('x') && text.contains("value"),
		"{src}: {text:?}"
	);
}

#[test]
fn foreign_bogus_declaration_keeps_later_link_occurrence() {
	let src = "<p><svg><?x></svg><a href='x'>One</a></p>";
	let doc = parse(src);
	let mut found = None;
	for root in doc.blocks() {
		visit_blocks(root, &mut |b| {
			if let BlockKind::Paragraph(rich) = b.kind() {
				for inline in rich {
					if let InlineKind::Text(t) = &inline.kind
						&& t == "One"
						&& let Some(link) = &inline.link
					{
						found = Some((
							link.as_str().to_owned(),
							link.occurrence().get() as usize - 1,
						));
					}
				}
			}
		});
	}
	let expected = src.find("<a href='x'>").unwrap();
	assert_eq!(found, Some(("x".to_string(), expected)), "{src}");
}
