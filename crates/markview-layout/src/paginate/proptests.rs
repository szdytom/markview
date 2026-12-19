use super::*;
use crate::{
	document::{
		AnchorId, BlockKind, DocumentBuilder, DocumentRevision, Table,
		TableGroup, TableGroupKind, TableRow as DocumentTableRow,
	},
	scene::{HeadingAnchor, Paint, PlacedBlock, Rect, TableRow, TableRowKind},
};
use proptest::prelude::*;
use std::sync::Arc;

fn geometry(height: f32) -> PageGeometry {
	PageGeometry {
		width_pt: 300.0,
		height_pt: height * PT_PER_PX,
		margin_pt: [0.0; 4],
	}
}

fn place(id: crate::document::BlockId, layout: BlockLayout) -> PlacedBlock {
	PlacedBlock {
		id,
		content: Default::default(),
		y: 0.0,
		layout: Arc::new(layout),
		flow: Arc::default(),
	}
}

fn lines(
	spec: &[(u16, u16)],
	lead: u16,
	trail: u16,
) -> (BlockLayout, Vec<(f32, f32)>) {
	let mut layout = BlockLayout::default();
	let mut declared = Vec::new();
	let mut y = f32::from(lead);
	for &(height, gap) in spec {
		let bottom = y + f32::from(height);
		declared.push((y, bottom));
		layout.draws.push(Draw::Rect(
			Rect {
				x: 0.0,
				y,
				w: 20.0,
				h: f32::from(height),
			},
			Paint::Text,
		));
		y = bottom + f32::from(gap);
	}
	layout.height = declared
		.last()
		.map_or(0.0, |(_, bottom)| bottom + f32::from(trail));
	(layout, declared)
}

proptest! {
	#[test]
	fn impossible_widow_and_orphan_constraints_make_progress_until_the_suffix_fits(count in 3usize..9) {
		let mut builder = DocumentBuilder::new(DocumentRevision::new(1));
		let block = builder.block(Vec::new(), BlockKind::Code { language: String::new(), text: String::new() });
		let (mut layout, _) = lines(&vec![(16, 4); count], 0, 0);
		layout.page_constraints.push(crate::scene::PageConstraint { top: 0.0, bottom: layout.height, orphans: Some(count as u16), widows: Some(count as u16), keep_together: true });
		let snapshot = LayoutSnapshot { blocks: vec![place(block.id(), layout)], ..Default::default() };
		let pagination = paginate(&builder.finish(vec![block]), &snapshot, &geometry(36.0));
		// Two bands fit; an unsatisfiable suffix advances by one band on an empty page.
		let expected: Vec<_> = (0..count - 2).map(|i| i..i + 1).chain(std::iter::once(count - 2..count)).collect();
		let actual: Vec<_> = pagination.pages.iter().map(|page| {
			assert_eq!(page.len(), 1);
			assert_eq!(page[0].scale, 1.0);
			assert!(page[0].y + page[0].bottom - page[0].top <= 36.0);
			page[0].bands.clone()
		}).collect();
		prop_assert_eq!(actual, expected);
	}

	#[test]
	fn indivisible_images_at_and_beyond_the_scale_floor_keep_one_fragment(
		height in 80u16..161, delta in -2i16..3, beyond in any::<bool>(),
	) {
		let height = f32::from(height);
		let image_height = height * if beyond { 4.0 } else { 1.0 } + f32::from(delta) / 4.0;
		let mut builder = DocumentBuilder::new(DocumentRevision::new(1));
		let image = builder.block(Vec::new(), BlockKind::Paragraph(vec![crate::document::Inline {
			kind: InlineKind::Image(Box::new(crate::document::ImageSpec { source: crate::document::ImageSource::Resource(crate::document::ResourceRef::document("image")), alt: String::new(), title: String::new(), width: None, height: None })), style: Default::default(), link: None,
		}]));
		let layout = BlockLayout { draws: vec![Draw::Image { src: "image".to_owned(), version: 1, rect: Rect { x: 0.0, y: 0.0, w: 8.0, h: image_height }, title: String::new(), dimensions: None }].into(), height: image_height, ..Default::default() };
		let snapshot = LayoutSnapshot { blocks: vec![place(image.id(), layout)], ..Default::default() };
		let pagination = paginate(&builder.finish(vec![image]), &snapshot, &geometry(height));
		prop_assert_eq!(pagination.pages.len(), 1);
		prop_assert_eq!(pagination.pages[0].len(), 1);
		let item = &pagination.pages[0][0];
		prop_assert_eq!(item.bands.clone(), 0..1);
		prop_assert!(item.first && item.last);
		prop_assert_eq!((item.y, item.top, item.bottom), (0.0, 0.0, image_height));
		let expected = (f64::from(height) / f64::from(image_height)).clamp(0.25, 1.0);
		prop_assert!((f64::from(item.scale) - expected).abs() < 0.000001);
		// At the floor, an oversized band is retained and the page painter clips it.
		if image_height > height * 4.0 { prop_assert_eq!(item.scale, 0.25); }
	}

	#[test]
	fn lone_images_scale_as_one_band_and_keep_their_anchor_on_the_same_page(
		height in 80u16..161, raw_image in any::<u16>(), lead in 0u16..8, trail in 0u16..8, filler in 1u16..80, width in 1u16..301,
	) {
		let image_height = 1 + raw_image % (height * 4 - lead);
		let bottom = f32::from(lead + image_height);
		let expected_scale = if bottom > f32::from(height) { f32::from(height) / bottom } else { 1.0 };
		let mut builder = DocumentBuilder::new(DocumentRevision::new(1));
		let first = builder.block(Vec::new(), BlockKind::Rule);
		let image = builder.block(Vec::new(), BlockKind::Paragraph(vec![crate::document::Inline {
			kind: InlineKind::Image(Box::new(crate::document::ImageSpec { source: crate::document::ImageSource::Resource(crate::document::ResourceRef::document("image")), alt: String::new(), title: String::new(), width: None, height: None })), style: Default::default(), link: None,
		}]));
		let first_layout = lines(&[(filler, 1)], 0, 0).0;
		let image_layout = BlockLayout { draws: vec![Draw::Image { src: "image".to_owned(), version: 1, rect: Rect { x: 0.0, y: f32::from(lead), w: f32::from(width), h: f32::from(image_height) }, title: String::new(), dimensions: None }].into(), height: bottom + f32::from(trail), anchors: vec![HeadingAnchor { anchor: AnchorId::Fragment("picture".to_owned()), y: f32::from(lead) }], ..Default::default() };
		let snapshot = LayoutSnapshot { blocks: vec![place(first.id(), first_layout), place(image.id(), image_layout)], ..Default::default() };
		let pagination = paginate(&builder.finish(vec![first, image]), &snapshot, &geometry(f32::from(height)));
		let items: Vec<_> = pagination.pages.iter().enumerate().flat_map(|(page, items)| items.iter().filter(|item| item.block == 1).map(move |item| (page, item))).collect();
		prop_assert_eq!(items.len(), 1);
		let (page, item) = items[0];
		prop_assert_eq!(item.bands.clone(), 0..1);
		prop_assert!(item.first && item.last);
		prop_assert_eq!((item.top, item.bottom), (f32::from(lead), bottom));
		prop_assert!((item.scale - expected_scale).abs() <= 0.000001);
		prop_assert!(item.scale >= 0.25 && item.scale <= 1.0);
		prop_assert!(item.y + (item.bottom - item.top) * item.scale <= f32::from(height) + 0.001);
		prop_assert_eq!(pagination.anchors["picture"], (page, item.y));
	}

	#[test]
	fn wide_tables_apply_one_uniform_scale_and_conserve_every_row_band(
		spec in prop::collection::vec((1u16..17, 1u16..5), 1..20),
		overflows in prop::collection::vec((1u16..257, 0u16..1025), 0..5), height in 80u16..161,
	) {
		let mut builder = DocumentBuilder::new(DocumentRevision::new(1));
		let table = builder.block(Vec::new(), BlockKind::Table(crate::document::Table { caption: None, columns: Vec::new(), groups: Vec::new() }));
		let (mut layout, declared) = lines(&spec, 0, 0);
		let mut stretch = 1.0f64;
		for &(visible, extra) in &overflows {
			stretch = stretch.max(f64::from(visible + extra) / f64::from(visible));
			layout.overflow.push(crate::scene::Overflow { rect: Rect { x: 0.0, y: 0.0, w: f32::from(visible), h: layout.height }, content_width: f32::from(visible + extra), commands: 0..layout.draws.len(), gutter: 0.0 });
		}
		let expected_scale = if stretch > 4.0 { 0.25 } else { 1.0 / stretch };
		for (row, &(top, _)) in declared.iter().enumerate() { layout.anchors.push(HeadingAnchor { anchor: AnchorId::Fragment(format!("row-{row}")), y: top }); }
		let snapshot = LayoutSnapshot { blocks: vec![place(table.id(), layout)], ..Default::default() };
		let pagination = paginate(&builder.finish(vec![table]), &snapshot, &geometry(f32::from(height)));
		let mut rows = Vec::new();
		for (page, items) in pagination.pages.iter().enumerate() {
			for item in items {
				prop_assert_eq!(item.block, 0);
				prop_assert!((f64::from(item.scale) - expected_scale).abs() <= 0.000001);
				prop_assert_eq!((item.top, item.bottom), (declared[item.bands.start].0, declared[item.bands.end - 1].1));
				prop_assert!(item.y + (item.bottom - item.top) * item.scale <= f32::from(height) + 0.5);
				for row in item.bands.clone() {
					rows.push(row);
					let y = item.y + (declared[row].0 - item.top) * item.scale;
					prop_assert_eq!(pagination.anchors[&format!("row-{row}")], (page, y));
				}
			}
		}
		prop_assert_eq!(rows, (0..declared.len()).collect::<Vec<_>>());
		let items: Vec<_> = pagination.pages.iter().flatten().collect();
		prop_assert!(items.first().unwrap().first && items.last().unwrap().last);
	}

	#[test]
	fn headings_share_a_page_with_the_first_body_lines(
		filler in 1u16..80, heading_height in 1u16..17, body_lines in 4usize..13,
		lead in 0u16..7, trail in 0u16..7, height in 80u16..161,
	) {
		let mut builder = DocumentBuilder::new(DocumentRevision::new(1));
		let blocks = vec![
			builder.block(Vec::new(), BlockKind::Rule),
			builder.block(Vec::new(), BlockKind::Heading { level: 2, text: Vec::new(), anchor: "heading".to_owned() }),
			builder.block(Vec::new(), BlockKind::Code { language: String::new(), text: String::new() }),
		];
		let layouts = [lines(&[(filler, 1)], 0, 0).0, lines(&[(heading_height, 1)], lead, trail).0, lines(&vec![(12, 2); body_lines], lead, 0).0];
		let snapshot = LayoutSnapshot { blocks: layouts.into_iter().zip(&blocks).map(|(layout, block)| place(block.id(), layout)).collect(), ..Default::default() };
		let pagination = paginate(&builder.finish(blocks), &snapshot, &geometry(f32::from(height)));
		let heading: Vec<_> = pagination.pages.iter().enumerate().flat_map(|(page, items)| items.iter().filter(|item| item.block == 1).map(move |item| (page, item))).collect();
		let body = pagination.pages.iter().enumerate().find(|(_, items)| items.iter().any(|item| item.block == 2)).unwrap().0;
		prop_assert_eq!(heading.len(), 1);
		prop_assert_eq!(heading[0].0, body);
	}

	#[test]
	fn pagination_conserves_ordered_bands_and_anchor_destinations(
		specs in prop::collection::vec((prop::collection::vec((1u16..17, 1u16..5), 0..20), 0u16..7, 0u16..7), 0..7),
		height in 80u16..161,
	) {
		let mut builder = DocumentBuilder::new(DocumentRevision::new(1));
		let mut blocks = Vec::new();
		let mut snapshot = LayoutSnapshot::default();
		let mut declared = Vec::new();
		for (bi, (spec, lead, trail)) in specs.iter().enumerate() {
			let block = builder.block(Vec::new(), BlockKind::Code { language: String::new(), text: "line\n".repeat(spec.len()) });
			let (mut layout, bands) = lines(spec, *lead, *trail);
			for (i, &(top, _)) in bands.iter().enumerate() {
				layout.anchors.push(HeadingAnchor { anchor: AnchorId::Fragment(format!("{bi}-{i}")), y: top });
				layout.anchors.push(HeadingAnchor { anchor: AnchorId::FootnoteDefinition(crate::document::FootnoteId::new(format!("{bi}-{i}"))), y: top });
			}
			snapshot.blocks.push(place(block.id(), layout));
			blocks.push(block);
			declared.push(bands);
		}
		let document = builder.finish(blocks);
		let pagination = paginate(&document, &snapshot, &geometry(f32::from(height)));
		let expected: Vec<_> = declared.iter().enumerate().flat_map(|(block, bands)| (0..bands.len()).map(move |band| (block, band))).collect();
		let mut actual = Vec::new();
		for (page, items) in pagination.pages.iter().enumerate() {
			prop_assert!(!items.is_empty() || expected.is_empty());
			let mut previous_bottom = 0.0;
			for item in items {
				let bands = &declared[item.block];
				prop_assert!(item.bands.start < item.bands.end && item.bands.end <= bands.len());
				prop_assert_eq!(item.scale, 1.0);
				prop_assert_eq!(item.top, bands[item.bands.start].0);
				prop_assert_eq!(item.bottom, bands[item.bands.end - 1].1);
				prop_assert_eq!(item.first, item.bands.start == 0);
				prop_assert_eq!(item.last, item.bands.end == bands.len());
				prop_assert!(item.y >= previous_bottom);
				previous_bottom = item.y + item.bottom - item.top;
				prop_assert!(previous_bottom <= f32::from(height) + 0.5);
				for band in item.bands.clone() {
					actual.push((item.block, band));
					let destination = (page, item.y + bands[band].0 - item.top);
					let name = format!("{}-{band}", item.block);
					prop_assert_eq!(pagination.anchors.get(&name), Some(&destination));
					prop_assert_eq!(pagination.targets.get(&AnchorId::FootnoteDefinition(crate::document::FootnoteId::new(name))), Some(&destination));
				}
			}
		}
		prop_assert_eq!(actual, expected);
		prop_assert_eq!(pagination.anchors.len(), declared.iter().map(Vec::len).sum::<usize>());
		if declared.iter().all(Vec::is_empty) { prop_assert_eq!(pagination.pages.len(), 1); }
		for (block, bands) in declared.iter().enumerate() {
			let fragments: Vec<_> = pagination.pages.iter().flatten().filter(|item| item.block == block).collect();
			if bands.len() >= 4 && fragments.len() > 1 {
				prop_assert!(fragments[0].bands.len() >= 2);
				prop_assert!(fragments.last().unwrap().bands.len() >= 2);
			}
		}
	}

	#[test]
	fn explicit_orphans_widows_and_keep_together_constrain_page_breaks(
		count in 1usize..25, orphans in 1u16..5, widows in 1u16..5, keep in any::<bool>(),
		height in 80u16..161, filler in 1u16..80,
	) {
		let mut builder = DocumentBuilder::new(DocumentRevision::new(1));
		let blocks: Vec<_> = (0..2).map(|_| builder.block(Vec::new(), BlockKind::Code { language: String::new(), text: String::new() })).collect();
		let (filler, _) = lines(&[(filler, 1)], 0, 0);
		let (mut target, _) = lines(&vec![(8, 2); count], 0, 0);
		let target_height = target.height;
		target.page_constraints.push(crate::scene::PageConstraint { top: 0.0, bottom: target_height, orphans: Some(orphans), widows: Some(widows), keep_together: keep });
		let snapshot = LayoutSnapshot { blocks: vec![place(blocks[0].id(), filler), place(blocks[1].id(), target)], ..Default::default() };
		let pagination = paginate(&builder.finish(blocks), &snapshot, &geometry(f32::from(height)));
		let fragments: Vec<_> = pagination.pages.iter().flatten().filter(|item| item.block == 1).collect();
		prop_assert_eq!(fragments.iter().map(|item| item.bands.len()).sum::<usize>(), count);
		if (keep && target_height <= f32::from(height)) || count < usize::from(orphans + widows) {
			prop_assert_eq!(fragments.len(), 1);
		}
		if fragments.len() > 1 {
			prop_assert!(fragments[0].bands.len() >= usize::from(orphans));
			prop_assert!(fragments.last().unwrap().bands.len() >= usize::from(widows));
		}
		for item in pagination.pages.iter().flatten() {
			prop_assert!(item.y + item.bottom - item.top <= f32::from(height) + 0.5);
		}
	}
}

proptest! {
	#[test]
	fn table_rows_break_cleanly_repeat_only_the_header_and_conserve_bands(
		row_specs in prop::collection::vec(
			prop::collection::vec(4u16..14, 1..3),
			1..12,
		),
		header_rows in 1usize..4,
		height in 70u16..141,
	) {
		let header_rows = header_rows.min(row_specs.len());
		let mut builder = DocumentBuilder::new(DocumentRevision::new(1));
		let table = builder.block(
			Vec::new(),
			BlockKind::Table(Table {
				caption: None,
				columns: Vec::new(),
				groups: vec![TableGroup {
					kind: TableGroupKind::Body,
					rows: (0..row_specs.len())
						.map(|_| DocumentTableRow { cells: Vec::new() })
						.collect(),
				}],
			}),
		);
		let mut layout = BlockLayout::default();
		let mut y = 0.0_f32;
		let mut header_bottom = 0.0_f32;
		let mut band_count = 0usize;
		for (row, spec) in row_specs.iter().enumerate() {
			let top = y;
			let mut band_y = top + 1.0;
			for band in spec {
				let bottom = band_y + f32::from(*band);
				layout.draws.push(Draw::Rect(
					Rect { x: 0.0, y: band_y, w: 20.0, h: f32::from(*band) },
					Paint::Text,
				));
				band_count += 1;
				band_y = bottom + 1.0;
			}
			y = band_y;
			layout.table_rows.push(TableRow {
				top,
				bottom: y,
				kind: if row < header_rows {
					TableRowKind::Header
				} else {
					TableRowKind::Body
				},
			});
			if row + 1 == header_rows {
				header_bottom = y;
			}
		}
		layout.height = y;
		let content_height = f32::from(height);
		let snapshot = LayoutSnapshot {
			blocks: vec![place(table.id(), layout)],
			..Default::default()
		};
		let document = builder.finish(vec![table]);
		let pagination = paginate(&document, &snapshot, &geometry(content_height));
		prop_assert!(!pagination.pages.is_empty());
		prop_assert!(pagination.pages.len() <= band_count + 2);
		let mut seen_bands = Vec::new();
		let mut seen_non_repeat = false;
		for (page, items) in pagination.pages.iter().enumerate() {
			let mut repeated = 0;
			for item in items {
				prop_assert_eq!(item.block, 0);
				if item.repeat_header {
					repeated += 1;
					prop_assert!(seen_non_repeat, "a header repeated before any table content");
					prop_assert!(page > 0);
					prop_assert_eq!(item.y, 0.0);
					prop_assert!(item.top.abs() <= 0.001);
					prop_assert!((item.bottom - header_bottom).abs() <= 0.001);
					prop_assert!(item.bands.start == 0);
					continue;
				}
				seen_non_repeat = true;
				prop_assert!(item.bands.start < item.bands.end);
				prop_assert!(
					item.y >= -0.001
						&& item.y + (item.bottom - item.top) * item.scale
							<= content_height + 0.5
				);
				seen_bands.extend(item.bands.clone());
			}
			prop_assert!(repeated <= 1);
		}
		prop_assert_eq!(seen_bands, (0..band_count).collect::<Vec<_>>());
	}
}

proptest! {
	#![proptest_config(ProptestConfig::with_cases(24))]

	#[test]
	fn page_bottom_footnotes_conserve_bands_and_never_overlap_body(
		pre in 0usize..12, post in 0usize..12, words_a in 1usize..260,
		words_b in 1usize..140, width in 220u16..380, height in 130u16..300,
	) {
		let filler = |count: usize| {
			(0..count)
				.map(|index| format!("Filler paragraph {index} carries enough words to wrap across several lines. "))
				.collect::<String>()
		};
		let source = format!(
			"Lead cites alpha[^a].\n\n{}\n\nTail cites beta[^b].\n\n{}\n\n{}\n\n[^a]: {}\n\n[^b]: {}\n",
			filler(pre),
			filler(post),
			"Trailing sentence after both references. ",
			"Alpha note words wrap onto several lines. ".repeat(words_a),
			"Beta note words wrap onto several lines. ".repeat(words_b),
		);
		let document = markview_commonmark::parse(source);
		use crate::layout::{LayoutEngine, LayoutOptions};
		let options = LayoutOptions {
			width: f32::from(width),
			codeblock_wrap: true,
			..Default::default()
		};
		let snapshot = LayoutEngine::new().layout(&document, &options);
		let geometry = geometry(f32::from(height));
		let pagination = paginate_with(
			&document,
			&snapshot,
			&geometry,
			FootnotePlacement::PageBottom,
		);
		let flat = snapshot.flattened();
		let (_, content) = geometry.text_px();
		let expected: Vec<usize> = flat
			.blocks
			.iter()
			.map(|placed| bands(&placed.layout).len())
			.collect();
		let note_blocks: Vec<usize> = document
			.blocks()
			.iter()
			.enumerate()
			.filter_map(|(index, block)| {
				matches!(block.kind(), crate::document::BlockKind::Footnote { .. })
					.then_some(index)
			})
			.collect();
		let mut seen = vec![0usize; expected.len()];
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
			let notes_top = notes
				.iter()
				.map(|item| item.y)
				.fold(f32::INFINITY, f32::min);
			if !items.is_empty() && !notes.is_empty() {
				prop_assert!(
					body_bottom <= notes_top + 0.01,
					"page {} body {} overlaps notes {}",
					page,
					body_bottom,
					notes_top
				);
			}
			for item in items.iter().chain(notes) {
				prop_assert!(item.bands.start < item.bands.end);
				prop_assert_eq!(seen[item.block], item.bands.start);
				prop_assert_eq!(item.scale, 1.0);
				seen[item.block] = item.bands.end;
				let bottom = item.y + (item.bottom - item.top) * item.scale;
				prop_assert!(bottom <= content + 0.5, "page {} overflows {}", page, bottom);
			}
			for item in notes {
				prop_assert!(note_blocks.contains(&item.block));
			}
			for item in items {
				prop_assert!(!note_blocks.contains(&item.block));
			}
		}
		prop_assert_eq!(seen, expected);
		prop_assert!(!pagination.pages.is_empty());
	}
}
