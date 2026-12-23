use markview_document::{
	Block, BlockKind, CellAlign, CellKind, DocumentBuilder, DocumentRevision,
	Inline, InlineKind, Table, TableCell, TableColumn, TableGroup,
	TableGroupKind, TableRow, TextStyle,
};
use markview_layout::{
	fonts::FontConfig,
	layout::{LayoutEngine, LayoutOptions},
	paginate::{PT_PER_PX, PageGeometry, Pagination, paginate},
	search::{SearchIndex, SearchOptions},
};
use std::sync::{
	Arc,
	atomic::{AtomicU32, Ordering},
};

fn make(kind: BlockKind, anchors: Vec<String>) -> Block {
	static NEXT: AtomicU32 = AtomicU32::new(0);
	let after = NEXT.fetch_add(1, Ordering::Relaxed);
	let mut builder = DocumentBuilder::continuing(
		DocumentRevision::new(1),
		(after > 0).then(|| markview_document::BlockId::new(after).unwrap()),
	);
	builder.block(anchors, kind)
}

fn para(text: &str) -> Block {
	let text = vec![Inline {
		link: None,
		kind: InlineKind::Text(text.into()),
		style: TextStyle::default(),
	}];
	make(BlockKind::Paragraph(text), vec!["cell".into()])
}

fn cell(text: &str, kind: CellKind, rowspan: u32, colspan: u32) -> TableCell {
	TableCell {
		kind,
		rowspan,
		colspan,
		align: None,
		blocks: vec![para(text)],
	}
}

fn table() -> BlockKind {
	let head = TableGroup {
		kind: TableGroupKind::Head,
		rows: vec![
			TableRow {
				cells: vec![
					cell("Kind", CellKind::Header, 2, 1),
					cell("Rates", CellKind::Header, 1, 2),
				],
			},
			TableRow {
				cells: vec![
					cell("A", CellKind::Header, 1, 1),
					cell("B", CellKind::Header, 1, 1),
				],
			},
		],
	};
	let body = TableGroup {
		kind: TableGroupKind::Body,
		rows: vec![TableRow {
			cells: vec![
				cell("x", CellKind::Data, 1, 1),
				cell("one", CellKind::Data, 1, 1),
				cell("two", CellKind::Data, 1, 1),
			],
		}],
	};
	let foot = TableGroup {
		kind: TableGroupKind::Foot,
		rows: vec![TableRow {
			cells: vec![cell("Total", CellKind::Data, 1, 3)],
		}],
	};
	let caption = vec![Inline {
		link: None,
		kind: InlineKind::Text("Coverage".into()),
		style: TextStyle::default(),
	}];
	BlockKind::Table(Table {
		caption: Some(caption),
		columns: vec![
			TableColumn {
				align: Some(CellAlign::Left),
			},
			TableColumn { align: None },
			TableColumn { align: None },
		],
		groups: vec![head, body, foot],
	})
}

fn options() -> LayoutOptions {
	LayoutOptions {
		width: 260.,
		fonts: FontConfig::from_faces(
			0x7461626c65,
			vec![parley::fontique::Blob::new(Arc::new(
				include_bytes!("fonts/NotoSerif-Regular-subset.otf").as_slice(),
			))],
		),
		..Default::default()
	}
}

#[test]
fn the_scrollbar_leaves_a_wide_table_caption_visible() {
	use markview_layout::{scene::Viewport, style::Stylesheet};
	let BlockKind::Table(mut table) = table() else {
		unreachable!()
	};
	table.groups[1].rows[0].cells[0] =
		cell(&"wideword".repeat(100), CellKind::Data, 1, 1);
	let document = DocumentBuilder::new(DocumentRevision::new(1))
		.finish(vec![make(BlockKind::Table(table), Vec::new())]);
	let stylesheet = Arc::new(Stylesheet::parse(
		"format_version=4\nversion=1\n[[rule]]\nwhen=['scrollbar']\noverflow_thickness=6\ngutter=180",
	).unwrap());
	let options = LayoutOptions {
		stylesheet,
		..options()
	};
	let snapshot = LayoutEngine::new().layout(&document, &options);
	let block = &snapshot.blocks[0];
	let grid = block.overflow_rect(0).expect("the grid overflows");
	let caption = block
		.layout
		.text
		.iter()
		.find(|node| node.text.as_str() == "Coverage")
		.unwrap();
	let cluster = caption.clusters.iter().next().unwrap();
	let caption = block.rect(cluster.command, cluster.rect).unwrap();
	let viewport = Viewport {
		width: options.width,
		height: 72.0,
		right: 0.0,
		left: 0.0,
		top: 0.0,
		bottom: 0.0,
		scroll: block.y + grid.y + grid.h - 20.0,
	};
	let metrics = options.stylesheet.overflow_scrollbar_metrics();
	let document_caption = markview_layout::scene::Rect {
		y: caption.y + block.y,
		..caption
	};
	let caption = viewport.window_rect(document_caption);
	let natural = block
		.overflow_scrollbar(0, viewport, 0.0, metrics, false)
		.unwrap()
		.bars()
		.0;
	assert!(natural.intersect(caption).is_none());
	let track = block
		.overflow_scrollbar(0, viewport, 0.0, metrics, true)
		.unwrap()
		.bars()
		.0;
	assert!(track.intersect(viewport.clip()).is_some());
	assert!(
		track.intersect(caption).is_none(),
		"track {track:?}, caption {caption:?}"
	);
	let end = Viewport {
		scroll: snapshot.scroll_limit(viewport.height),
		..viewport
	};
	let caption = end.window_rect(document_caption);
	assert!(end.clip().contains(caption.x, caption.y));
	assert!(
		end.clip()
			.contains(caption.x + caption.w, caption.y + caption.h)
	);

	let pdf_caption = |gutter| {
		let sheet = Stylesheet::parse(&format!(
			"format_version=4\nversion=1\n[[rule]]\nwhen=['scrollbar']\noverflow_thickness=6\ngutter={gutter}",
		)).unwrap().for_media(markview_layout::style::MediaContext::native(markview_layout::style::StyleTarget::Pdf));
		let options = LayoutOptions {
			stylesheet: Arc::new(sheet),
			..options.clone()
		};
		let print = LayoutEngine::new().layout(&document, &options);
		let block = &print.blocks[0];
		let caption = block
			.layout
			.text
			.iter()
			.find(|node| node.text.as_str() == "Coverage")
			.unwrap();
		let cluster = caption.clusters.iter().next().unwrap();
		block.rect(cluster.command, cluster.rect).unwrap().y
	};
	assert_eq!(pdf_caption(180), pdf_caption(0));
}

#[test]
fn overlapping_rowspans_share_height_in_the_middle_row() {
	use markview_layout::{
		scene::{Draw, PlacedBlock},
		style::Condition,
	};
	let tall = "One\nTwo\nThree\nFour";
	let layout = |rows: Vec<TableRow>, columns| {
		let table = make(
			BlockKind::Table(Table {
				caption: None,
				columns: vec![TableColumn { align: None }; columns],
				groups: vec![TableGroup {
					kind: TableGroupKind::Body,
					rows,
				}],
			}),
			Vec::new(),
		);
		let document =
			DocumentBuilder::new(DocumentRevision::new(1)).finish(vec![table]);
		LayoutEngine::new()
			.layout(&document, &options())
			.flattened()
	};
	let cells = |texts: &[(u32, &str)]| TableRow {
		cells: texts
			.iter()
			.map(|&(span, text)| cell(text, CellKind::Data, span, 1))
			.collect(),
	};
	let cell_boxes = |block: &PlacedBlock| {
		block
			.layout
			.draws
			.iter()
			.filter_map(|draw| match draw {
				Draw::Box {
					condition: Condition::Cell,
					rect,
					..
				} => Some(rect),
				_ => None,
			})
			.collect::<Vec<_>>()
	};
	let height =
		|text| cell_boxes(&layout(vec![cells(&[(1, text)])], 1).blocks[0])[0].h;
	let short = height("Small");
	let required = height(tall);
	let snapshot = layout(
		vec![
			cells(&[(2, tall), (1, "Small")]),
			cells(&[(2, tall)]),
			cells(&[(1, "Small")]),
		],
		2,
	);
	let boxes = cell_boxes(&snapshot.blocks[0]);
	assert_eq!(boxes.len(), 4);
	let grid_height = boxes[3].y + boxes[3].h - boxes[0].y;
	assert!(required > 2. * short);
	assert!((grid_height - (required + short)).abs() < 0.001);
	assert!((boxes[0].h - required).abs() < 0.001);
	assert!((boxes[2].h - required).abs() < 0.001);
}

#[test]
fn a_table_without_cells_still_lays_out_its_caption() {
	let caption = vec![Inline {
		link: None,
		kind: InlineKind::Text("Only caption".into()),
		style: TextStyle::default(),
	}];
	let table = make(
		BlockKind::Table(Table {
			caption: Some(caption),
			columns: Vec::new(),
			groups: Vec::new(),
		}),
		Vec::new(),
	);
	let document =
		DocumentBuilder::new(DocumentRevision::new(1)).finish(vec![table]);
	let snapshot = LayoutEngine::new().layout(&document, &options());
	assert!(
		snapshot.full_reading_text().contains("Only caption"),
		"the caption is not lost: {:?}",
		snapshot.full_reading_text()
	);
}

#[test]
fn spans_groups_caption_blocks_and_field_order_layout_once() {
	let table = make(table(), Vec::new());
	let document =
		DocumentBuilder::new(DocumentRevision::new(1)).finish(vec![table]);
	let snapshot = LayoutEngine::new().layout(&document, &options());
	let mut text = snapshot.full_reading_text();
	for expected in ["Kind", "Rates", "A", "B", "x", "one", "two", "Total"] {
		assert_eq!(
			text.matches(expected).count(),
			1,
			"{expected} appears once: {text}"
		);
	}
	assert!(
		text.ends_with("Coverage"),
		"the caption closes the reading text: {text:?}"
	);
	// The caption is a field of the same block, after the cells.
	let index = SearchIndex::new(&document);
	for query in ["Kind", "Rates", "one", "Total", "Coverage"] {
		assert_eq!(
			index.find(query, SearchOptions::default()).len(),
			1,
			"{query}"
		);
	}
	let all = snapshot.select_all(1).unwrap();
	text = snapshot.extract_text(all, 1);
	assert!(text.contains("Kind\tRates"));
	assert!(text.contains("Total"));
	assert!(text.contains("Coverage"));
}

#[test]
fn narrow_tables_overflow_instead_of_shrinking_text() {
	let table = make(table(), Vec::new());
	let document =
		DocumentBuilder::new(DocumentRevision::new(1)).finish(vec![table]);
	let snapshot = LayoutEngine::new().layout(
		&document,
		&LayoutOptions {
			width: 80.,
			..options()
		},
	);
	let block = &snapshot.blocks[0];
	assert!(!block.layout.overflow.is_empty());
	assert!(block.layout.overflow[0].content_width > block.layout.width);
	assert!(snapshot.height.is_finite());
}

#[test]
fn pagination_covers_every_table_band_once_across_pages() {
	let table = make(table(), Vec::new());
	let document =
		DocumentBuilder::new(DocumentRevision::new(1)).finish(vec![table]);
	let snapshot = LayoutEngine::new().layout(&document, &options());
	let geometry = markview_layout::paginate::PageGeometry {
		width_pt: 300.,
		height_pt: 120.,
		margin_pt: [10.; 4],
	};
	let pages =
		markview_layout::paginate::paginate(&document, &snapshot, &geometry);
	assert!(pages.pages.len() > 1, "the table should need several pages");
	let mut seen = std::collections::BTreeMap::new();
	for page in &pages.pages {
		for item in page {
			if item.block != 0 {
				continue;
			}
			for band in item.bands.clone() {
				*seen.entry(band).or_insert(0) += 1;
			}
		}
	}
	let max = seen.keys().copied().max().unwrap_or(0);
	assert_eq!(seen.len(), max + 1, "a band was skipped");
	assert!(seen.values().all(|count| *count == 1), "a band repeated");
}

#[test]
fn ordered_markers_follow_explicit_values_and_reversed_start() {
	use markview_document::ListItem;
	fn list(start: isize, reversed: bool, numbers: &[Option<isize>]) -> Block {
		let items = numbers
			.iter()
			.map(|number| ListItem {
				checked: None,
				number: *number,
				blocks: vec![para("item")],
			})
			.collect();
		make(
			BlockKind::List {
				start: Some(start),
				reversed,
				tight: true,
				items,
			},
			Vec::new(),
		)
	}
	let forward = make(
		BlockKind::List {
			start: Some(1),
			reversed: false,
			tight: true,
			items: vec![
				ListItem {
					checked: None,
					number: Some(5),
					blocks: vec![para("first")],
				},
				ListItem {
					checked: None,
					number: None,
					blocks: vec![para("second")],
				},
			],
		},
		Vec::new(),
	);
	let reverse = list(3, true, &[None, None, None]);
	let negative = list(1, true, &[None, None, None]);
	let document = DocumentBuilder::new(DocumentRevision::new(1))
		.finish(vec![forward, reverse, negative]);
	let snapshot = LayoutEngine::new().layout(&document, &options());
	let text = snapshot.full_reading_text();
	assert!(text.contains("5. first"), "{text}");
	assert!(text.contains("6. second"), "{text}");
	assert!(text.contains("3. item"), "{text}");
	assert!(text.contains("2. item"), "{text}");
	assert!(text.contains("1. item"), "{text}");
	assert!(text.contains("0. item"), "{text}");
	assert!(text.contains("-1. item"), "{text}");
}

#[test]
fn a_collapsed_cell_disclosure_does_not_shift_the_next_cell() {
	let summary = vec![Inline {
		link: None,
		kind: InlineKind::Text("Summary".into()),
		style: TextStyle::default(),
	}];
	let details = make(
		BlockKind::Details {
			default_open: false,
			summary,
			blocks: vec![para(
				"Hidden body that would occupy several lines when expanded.",
			)],
		},
		Vec::new(),
	);
	let right = para("Right cell");
	let cell = |blocks| TableCell {
		kind: CellKind::Data,
		rowspan: 1,
		colspan: 1,
		align: None,
		blocks,
	};
	let table = make(
		BlockKind::Table(Table {
			caption: None,
			columns: vec![TableColumn { align: None }; 2],
			groups: vec![TableGroup {
				kind: TableGroupKind::Body,
				rows: vec![TableRow {
					cells: vec![cell(vec![details]), cell(vec![right])],
				}],
			}],
		}),
		Vec::new(),
	);
	let document =
		DocumentBuilder::new(DocumentRevision::new(1)).finish(vec![table]);
	let snapshot = LayoutEngine::new().layout(&document, &options());
	let block = &snapshot.blocks[0];
	assert!(block.height() > 0.);
	let text = snapshot.full_reading_text();
	assert!(text.contains("Right cell"));
	let y = |needle: &str| {
		block
			.layout
			.text
			.iter()
			.find(|text| text.text.as_str() == needle)
			.and_then(|text| text.clusters.first())
			.map(|cluster| cluster.rect.y)
			.unwrap_or_else(|| panic!("missing {needle}"))
	};
	// The row origin is the summary line the disclosure opens with; the other
	// cell must start on it, not above it and not below the hidden body.
	let (origin, right) = (y("Summary"), y("Right cell"));
	// The two cells use different first-line metrics (summary vs paragraph),
	// so allow less than one line of ascender difference while still rejecting
	// the multi-line shift a collapsed body would cause.
	assert!(
		(right - origin).abs() < 2.0,
		"the collapsed disclosure shifted the right cell to {right} from the row origin {origin}"
	);
}

/// The absolute text band of one node in the first block, from the selection
/// geometry the reader highlights with.
fn text_band(
	snapshot: &markview_layout::layout::LayoutSnapshot,
	node: usize,
) -> (f32, f32) {
	let mut selection = snapshot.select_all(1).unwrap();
	let length = snapshot.blocks[0].layout.text[node].text.len();
	selection.anchor = snapshot
		.semantic_at(0, node, 0, markview_layout::text::Affinity::Before)
		.unwrap();
	selection.focus = snapshot
		.semantic_at(0, node, length, markview_layout::text::Affinity::After)
		.unwrap();
	let rects = snapshot.selection_rects(selection, &Default::default(), 1);
	assert!(!rects.is_empty(), "node {node} has no placed text");
	let top = rects.iter().map(|rect| rect.y).fold(f32::MAX, f32::min);
	let bottom = rects
		.iter()
		.map(|rect| rect.y + rect.h)
		.fold(f32::MIN, f32::max);
	(top, bottom)
}

#[test]
fn nested_tables_in_parallel_cells_stack_inside_the_document_band() {
	// A table nested in a quote nested in a cell: the inner rows must stack by
	// their own heights, and the row's other cell must still start on the same
	// line as the nested content.
	let inner_row = |text| TableRow {
		cells: vec![cell(text, CellKind::Data, 1, 1)],
	};
	let inner = make(
		BlockKind::Table(Table {
			caption: None,
			columns: vec![TableColumn { align: None }],
			groups: vec![TableGroup {
				kind: TableGroupKind::Body,
				rows: vec![inner_row("Nested top"), inner_row("Nested bottom")],
			}],
		}),
		Vec::new(),
	);
	let quote = make(
		BlockKind::Quote {
			callout: None,
			blocks: vec![inner],
		},
		Vec::new(),
	);
	let cell = |blocks| TableCell {
		kind: CellKind::Data,
		rowspan: 1,
		colspan: 1,
		align: None,
		blocks,
	};
	let table = make(
		BlockKind::Table(Table {
			caption: None,
			columns: vec![TableColumn { align: None }; 2],
			groups: vec![TableGroup {
				kind: TableGroupKind::Body,
				rows: vec![TableRow {
					cells: vec![cell(vec![quote]), cell(vec![para("Sibling")])],
				}],
			}],
		}),
		Vec::new(),
	);
	let document =
		DocumentBuilder::new(DocumentRevision::new(1)).finish(vec![table]);
	let snapshot = LayoutEngine::new().layout(&document, &options());
	let block = &snapshot.blocks[0];
	let node = |needle: &str| {
		block
			.layout
			.text
			.iter()
			.position(|text| text.text.as_str() == needle)
			.unwrap_or_else(|| panic!("missing {needle}"))
	};
	let top = text_band(&snapshot, node("Nested top"));
	let bottom = text_band(&snapshot, node("Nested bottom"));
	let sibling = text_band(&snapshot, node("Sibling"));
	// The nested rows stack by their own heights inside the quote's padding.
	assert!(
		bottom.0 >= top.1,
		"nested rows overlap: {top:?} then {bottom:?}"
	);
	// The other cell starts at the row origin, not below the nested content.
	assert!(
		sibling.0 <= top.0,
		"the left cell's nested height pushed the right cell down: {sibling:?} vs {top:?}"
	);
	// Every piece stays inside the block's own band.
	let band = block.y..block.y + block.height();
	for (name, (start, end)) in [
		("nested top", top),
		("nested bottom", bottom),
		("sibling", sibling),
	] {
		assert!(
			band.start <= start && end <= band.end,
			"{name} {start}..{end} escapes the block band {band:?}"
		);
	}
}

#[test]
fn rowspan_does_not_merge_rows_in_reading_text() {
	let cell = |text, rowspan| TableCell {
		kind: CellKind::Data,
		rowspan,
		colspan: 1,
		align: None,
		blocks: vec![para(text)],
	};
	let table = make(
		BlockKind::Table(Table {
			caption: None,
			columns: vec![TableColumn { align: None }; 2],
			groups: vec![TableGroup {
				kind: TableGroupKind::Body,
				rows: vec![
					TableRow {
						cells: vec![cell("A", 2), cell("B", 1)],
					},
					TableRow {
						cells: vec![cell("C", 1)],
					},
				],
			}],
		}),
		Vec::new(),
	);
	let document =
		DocumentBuilder::new(DocumentRevision::new(1)).finish(vec![table]);
	let snapshot = LayoutEngine::new().layout(&document, &options());
	assert!(snapshot.full_reading_text().contains("A\tB\nC"));
}

#[test]
fn parallel_cell_content_keeps_the_same_row_origin() {
	let quote = |text| {
		make(
			BlockKind::Quote {
				callout: None,
				blocks: vec![para(text)],
			},
			Vec::new(),
		)
	};
	let cell = |blocks| TableCell {
		kind: CellKind::Data,
		rowspan: 1,
		colspan: 1,
		align: None,
		blocks,
	};
	let table = make(
		BlockKind::Table(Table {
			caption: None,
			columns: vec![TableColumn { align: None }; 2],
			groups: vec![TableGroup {
				kind: TableGroupKind::Body,
				rows: vec![TableRow {
					cells: vec![
						cell(vec![quote("Left")]),
						cell(vec![quote("Right")]),
					],
				}],
			}],
		}),
		Vec::new(),
	);
	let document =
		DocumentBuilder::new(DocumentRevision::new(1)).finish(vec![table]);
	let snapshot = LayoutEngine::new().layout(&document, &options());
	let block = &snapshot.blocks[0];
	let y = |needle: &str| {
		block
			.layout
			.text
			.iter()
			.find(|text| text.text.as_str() == needle)
			.and_then(|text| text.clusters.first())
			.map(|cluster| cluster.rect.y)
			.unwrap_or_else(|| panic!("missing {needle}"))
	};
	assert!((y("Left") - y("Right")).abs() < 1.0);
}

#[test]
fn overflowing_table_replaces_nested_scroll_regions_in_retained_scene() {
	let mut builder = DocumentBuilder::new(DocumentRevision::new(1));
	let mut rows = Vec::new();
	for _ in 0..3 {
		let code = builder.block(
			Vec::new(),
			BlockKind::Code {
				language: String::new(),
				text: "a long unwrapped code line inside a table cell".into(),
			},
		);
		let sibling = builder.block(
			Vec::new(),
			BlockKind::Paragraph(vec![Inline {
				kind: InlineKind::Text("Sibling".into()),
				style: Default::default(),
				link: None,
			}]),
		);
		rows.push(TableRow {
			cells: vec![
				TableCell {
					kind: CellKind::Data,
					rowspan: 1,
					colspan: 1,
					align: None,
					blocks: vec![code],
				},
				TableCell {
					kind: CellKind::Data,
					rowspan: 1,
					colspan: 1,
					align: None,
					blocks: vec![sibling],
				},
			],
		});
	}
	let table = builder.block(
		Vec::new(),
		BlockKind::Table(Table {
			caption: None,
			columns: vec![TableColumn { align: None }; 2],
			groups: vec![TableGroup {
				kind: TableGroupKind::Body,
				rows,
			}],
		}),
	);
	let document = builder.finish(vec![table]);
	let mut engine = LayoutEngine::new();
	let mut opts = LayoutOptions {
		width: 80.,
		codeblock_wrap: false,
		..options()
	};
	let snapshot = engine.layout(&document, &opts);
	assert_eq!(snapshot.blocks[0].layout.overflow.len(), 1);
	let flat = snapshot.flattened();
	assert_eq!(flat.blocks[0].layout.overflow.len(), 1);
	let cached = engine.layout(&document, &opts);
	assert_eq!(cached.full_reading_text(), snapshot.full_reading_text());
	opts.width = 180.;
	let warm = engine.layout(&document, &opts).flattened();
	let cold = LayoutEngine::new().layout(&document, &opts).flattened();
	assert_eq!(
		format!("{:?}", warm.blocks[0].layout.overflow),
		format!("{:?}", cold.blocks[0].layout.overflow)
	);
}

#[test]
fn parsed_grid_spans_keep_reading_order_selection_and_search() {
	let parsed = markview_commonmark::parse(concat!(
		"+-------+-------+-------+\n",
		"| alpha         | bravo |\n",
		"+-------+-------+       +\n",
		"| delta | echo  |       |\n",
		"+       +-------+-------+\n",
		"|       | charlie       |\n",
		"+-------+-------+-------+\n",
	));
	let snapshot = LayoutEngine::new().layout(&parsed.document, &options());
	assert!(snapshot.height.is_finite());
	let text = snapshot.full_reading_text();
	let selected = snapshot.extract_text(snapshot.select_all(1).unwrap(), 1);
	let index = SearchIndex::new(&parsed.document);
	let mut last = 0;
	for word in ["alpha", "bravo", "delta", "echo", "charlie"] {
		assert_eq!(text.matches(word).count(), 1, "{text:?}");
		assert_eq!(selected.matches(word).count(), 1, "{selected:?}");
		let at = text.find(word).unwrap();
		assert!(at >= last, "{text:?}");
		last = at;
		assert_eq!(index.find(word, SearchOptions::default()).len(), 1);
	}
	assert!(!text.contains("+---"), "{text:?}");
}

#[test]
fn grid_footnote_navigation_math_selection_and_reflow_share_the_visible_layout()
{
	use markview_document::{AnchorId, FieldText, visit_fields};
	use markview_layout::scene::Draw;

	let parsed = markview_commonmark::parse(include_str!(
		"../../markview-render/tests/fixtures/grid-tables-math-footnotes.md"
	));
	assert_eq!(
		parsed.map.validate(&parsed.source, &parsed.document),
		Ok(())
	);
	let mut references = Vec::new();
	for block in parsed.blocks() {
		visit_fields(
			block,
			&mut Vec::new(),
			&|| false,
			&mut |_, _, field, _| {
				if let FieldText::Rich(text) = field {
					references.extend(text.iter().filter_map(|inline| {
						match &inline.kind {
							InlineKind::FootnoteRef(reference) => {
								Some(reference.clone())
							}
							_ => None,
						}
					}));
				}
			},
		);
	}
	assert_eq!(references.len(), 2);
	let mut engine = LayoutEngine::new();
	for width in [560., 260., 560.] {
		let snapshot = engine
			.layout(&parsed.document, &LayoutOptions { width, ..options() });
		assert!(snapshot.height.is_finite());
		assert_eq!(snapshot.math_errors, 0);
		let flat = snapshot.flattened();
		let math: Vec<_> = flat
			.blocks
			.iter()
			.flat_map(|block| &block.layout.draws)
			.filter_map(|draw| match draw {
				Draw::Math { math, x, y, .. } => Some((math, x, y)),
				_ => None,
			})
			.collect();
		assert_eq!(math.len(), 7);
		assert!(math.iter().all(|(math, x, y)| math.width > 0.
			&& math.ascent.is_finite()
			&& x.is_finite()
			&& y.is_finite()));
		for reference in &references {
			let from = snapshot
				.anchor_target_y(&AnchorId::FootnoteReference {
					definition: reference.definition.clone(),
					occurrence: reference.occurrence,
				})
				.unwrap();
			let to = snapshot
				.anchor_target_y(&AnchorId::FootnoteDefinition(
					reference.definition.clone(),
				))
				.unwrap();
			assert!(to > from, "the definition follows its table reference");
		}
		let selected =
			snapshot.extract_text(snapshot.select_all(1).unwrap(), 1);
		for expected in [
			"a+b",
			"a-b",
			"xy",
			r"\sum_{i=1}^{n}",
			r"\int_0^1",
			r"\begin{pmatrix}",
			"Defined inside a cell.",
			"Defined outside the table",
		] {
			assert_eq!(
				selected.matches(expected).count(),
				1,
				"{width}: {expected}: {selected:?}"
			);
		}
		let index = SearchIndex::new(&parsed.document);
		for query in ["a+b", r"\sum_{i=1}^{n}", "Defined inside a cell."] {
			let hits = index.find(query, SearchOptions::default());
			assert_eq!(hits.len(), 1);
			assert!(snapshot.search_selection(&hits[0], 1).is_some());
		}
	}
}

fn table_page(height_px: f32) -> PageGeometry {
	let margin = 10.0;
	PageGeometry {
		width_pt: 400.0,
		height_pt: height_px * PT_PER_PX + margin * 2.0,
		margin_pt: [margin; 4],
	}
}

fn non_repeating_bands(pagination: &Pagination, block: usize) -> Vec<usize> {
	pagination
		.pages
		.iter()
		.flatten()
		.filter(|item| item.block == block && !item.repeat_header)
		.flat_map(|item| item.bands.clone())
		.collect()
}

fn assert_pages_fit(
	pagination: &Pagination,
	geometry: &PageGeometry,
	block: usize,
) {
	let content = geometry.text_px().1;
	for (page, items) in pagination.pages.iter().enumerate() {
		for item in items.iter().filter(|item| item.block == block) {
			assert!(
				item.y >= 0.0
					&& item.y + (item.bottom - item.top) * item.scale
						<= content + 0.5,
				"page {page} item overflows: {item:?}; content {content}"
			);
		}
	}
}

#[test]
fn table_rows_keep_whole_and_repeat_the_header_across_pages() {
	let mut source = String::from("| Head A | Head B |\n|---|---|\n");
	for row in 0..14 {
		if row == 4 {
			source.push_str(&format!(
				"| long cell {} | right |\n",
				"wrapping text ".repeat(4)
			));
		} else {
			source.push_str(&format!("| a{row:02} | b{row:02} |\n"));
		}
	}
	let geometry = table_page(120.0);
	let document = markview_commonmark::parse(source);
	let options = LayoutOptions {
		width: geometry.text_px().0,
		..options()
	};
	let snapshot = LayoutEngine::new().layout(&document, &options);
	let flat = snapshot.flattened();
	let pagination = paginate(&document, &flat, &geometry);
	let rows = &flat.blocks[0].layout.table_rows;
	assert_eq!(rows.len(), 15);
	assert!(pagination.pages.len() > 1);
	assert_pages_fit(&pagination, &geometry, 0);
	let header = rows[0];
	let header_items: Vec<_> = pagination
		.pages
		.iter()
		.enumerate()
		.flat_map(|(page, items)| {
			items
				.iter()
				.filter(|item| item.block == 0 && item.repeat_header)
				.map(move |item| (page, item))
		})
		.collect();
	assert_eq!(
		header_items.len(),
		pagination.pages.len() - 1,
		"every continuation page repeats the header"
	);
	for (page, item) in &header_items {
		assert!(*page > 0);
		assert_eq!(item.y, 0.0);
		assert!((item.top - header.top).abs() < 0.01);
		assert!((item.bottom - header.bottom).abs() < 0.01);
	}
	let mut covered = Vec::new();
	for (page, items) in pagination.pages.iter().enumerate() {
		for item in items
			.iter()
			.filter(|item| item.block == 0 && !item.repeat_header)
		{
			let start = rows
				.iter()
				.position(|row| (item.top - row.top).abs() < 0.01);
			let end = rows
				.iter()
				.position(|row| (item.bottom - row.bottom).abs() < 0.01);
			assert!(
				start.is_some() && end.is_some(),
				"page {page}: fragment {item:?} splits a row"
			);
			let (start, end) = (start.unwrap(), end.unwrap());
			assert!(start <= end);
			covered.extend(start..=end);
		}
	}
	assert_eq!(covered, (0..rows.len()).collect::<Vec<_>>());
	let bands = non_repeating_bands(&pagination, 0);
	let max = bands.iter().copied().max().unwrap_or(0);
	assert_eq!(bands.len(), max + 1);
	assert!(bands.iter().enumerate().all(|(index, band)| index == *band));
}

#[test]
fn a_tall_row_splits_at_line_bands_and_repeats_the_header() {
	let long = "word ".repeat(260);
	let rows = [
		TableRow {
			cells: vec![
				cell("Head", CellKind::Header, 1, 1),
				cell("Side", CellKind::Header, 1, 1),
			],
		},
		TableRow {
			cells: vec![
				cell(&long, CellKind::Data, 1, 1),
				cell("Side one", CellKind::Data, 1, 1),
			],
		},
		TableRow {
			cells: vec![
				cell("Tail", CellKind::Data, 1, 1),
				cell("End", CellKind::Data, 1, 1),
			],
		},
	];
	let groups = vec![
		TableGroup {
			kind: TableGroupKind::Head,
			rows: vec![rows[0].clone()],
		},
		TableGroup {
			kind: TableGroupKind::Body,
			rows: rows[1..].to_vec(),
		},
	];
	let table = make(
		BlockKind::Table(Table {
			caption: None,
			columns: vec![TableColumn { align: None }; 2],
			groups,
		}),
		Vec::new(),
	);
	let document =
		DocumentBuilder::new(DocumentRevision::new(1)).finish(vec![table]);
	let geometry = table_page(110.0);
	let options = LayoutOptions {
		width: geometry.text_px().0,
		..options()
	};
	let snapshot = LayoutEngine::new().layout(&document, &options);
	let flat = snapshot.flattened();
	let pagination = paginate(&document, &flat, &geometry);
	assert!(pagination.pages.len() > 2);
	assert_pages_fit(&pagination, &geometry, 0);
	let rows = &flat.blocks[0].layout.table_rows;
	let tall = rows[1];
	let header = rows[0];
	let mut repeated = 0;
	for page in &pagination.pages {
		for item in page.iter().filter(|item| item.block == 0) {
			if item.repeat_header {
				repeated += 1;
				assert!((item.top - header.top).abs() < 0.01);
			} else {
				let starts_row =
					rows.iter().any(|row| (item.top - row.top).abs() < 0.01);
				let ends_row = rows
					.iter()
					.any(|row| (item.bottom - row.bottom).abs() < 0.01);
				let inside_tall = item.top >= tall.top - 0.01
					&& item.bottom <= tall.bottom + 0.01;
				let starts_and_cuts_tall = starts_row
					&& item.bottom >= tall.top - 0.01
					&& item.bottom <= tall.bottom + 0.01;
				assert!(
					(starts_row && ends_row)
						|| inside_tall
						|| starts_and_cuts_tall,
					"unexpected fragment {item:?}"
				);
			}
		}
	}
	assert!(
		repeated > 0,
		"continuation pages repeat the tall row's header"
	);
	let bands = non_repeating_bands(&pagination, 0);
	let max = bands.iter().copied().max().unwrap_or(0);
	assert_eq!(bands.len(), max + 1);
	assert!(bands.iter().enumerate().all(|(index, band)| index == *band));
}

#[test]
fn an_oversized_header_splits_without_repeating_or_looping() {
	let long = "header ".repeat(300);
	let rows = vec![
		TableRow {
			cells: vec![
				cell(&long, CellKind::Header, 1, 1),
				cell("Side", CellKind::Header, 1, 1),
			],
		},
		TableRow {
			cells: vec![
				cell("Body", CellKind::Data, 1, 1),
				cell("End", CellKind::Data, 1, 1),
			],
		},
	];
	let table = make(
		BlockKind::Table(Table {
			caption: None,
			columns: vec![TableColumn { align: None }; 2],
			groups: vec![TableGroup {
				kind: TableGroupKind::Body,
				rows,
			}],
		}),
		Vec::new(),
	);
	// Mark the first row as a header group so the repeat path is exercised.
	let BlockKind::Table(mut table_data) = table.kind().clone() else {
		unreachable!()
	};
	table_data.groups = vec![
		TableGroup {
			kind: TableGroupKind::Head,
			rows: vec![table_data.groups[0].rows[0].clone()],
		},
		TableGroup {
			kind: TableGroupKind::Body,
			rows: vec![table_data.groups[0].rows[1].clone()],
		},
	];
	let table = make(BlockKind::Table(table_data), Vec::new());
	let document =
		DocumentBuilder::new(DocumentRevision::new(1)).finish(vec![table]);
	let geometry = table_page(110.0);
	let options = LayoutOptions {
		width: geometry.text_px().0,
		..options()
	};
	let snapshot = LayoutEngine::new().layout(&document, &options);
	let flat = snapshot.flattened();
	let pagination = paginate(&document, &flat, &geometry);
	assert!(pagination.pages.len() > 1);
	assert!(
		pagination
			.pages
			.iter()
			.flatten()
			.all(|item| !item.repeat_header),
		"a header taller than the page cannot repeat"
	);
	assert_pages_fit(&pagination, &geometry, 0);
	let bands = non_repeating_bands(&pagination, 0);
	let max = bands.iter().copied().max().unwrap_or(0);
	assert_eq!(bands.len(), max + 1);
	assert!(bands.iter().enumerate().all(|(index, band)| index == *band));
}
