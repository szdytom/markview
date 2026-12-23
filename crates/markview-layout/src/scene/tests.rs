use super::*;
#[test]
fn scrolled_links_cannot_be_activated_outside_their_clip() {
	let document = markview_commonmark::parse(
		"| Link |\n|---|\n| [abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz](https://example.com) |\n",
	);
	let snapshot = crate::layout::LayoutEngine::new().layout(
		&document,
		&crate::layout::LayoutOptions {
			width: 100.0,
			..Default::default()
		},
	);
	let block = &snapshot.blocks[0];
	let overflow = &block.layout.overflow[0];
	let link = &block.layout.links.at(0);
	let horizontal = HashMap::from([((0, 0), 80.0)]);
	assert_eq!(
		snapshot.link_at(
			overflow.rect.x - 1.0,
			block.y + link.rect.y + 1.0,
			&horizontal
		),
		None
	);
	assert_eq!(
		snapshot.link_at(
			overflow.rect.x + 5.0,
			block.y + link.rect.y + 1.0,
			&horizontal
		),
		Some("https://example.com")
	);
}
#[test]
fn viewport_translation_and_clipping_share_logical_coordinates() {
	let viewport = Viewport {
		width: 800.0,
		height: 600.0,
		right: 0.0,
		left: 20.0,
		top: 68.0,
		bottom: 38.0,
		scroll: 100.0,
	};
	let rect = viewport.window_rect(Rect {
		x: 30.0,
		y: 150.0,
		w: 60.0,
		h: 25.0,
	});
	assert_eq!(viewport.document_point(rect.x, rect.y), (30.0, 150.0));
	assert!(viewport.clip().contains(rect.x, rect.y));
	assert!(!viewport.clip().contains(rect.x, 30.0));
}
#[test]
fn scrollbar_thumb_spans_the_track_and_maps_to_the_scroll_range() {
	let metrics = ScrollbarMetrics::DOCUMENT;
	let track = Rect {
		x: 786.0,
		y: 40.0,
		w: metrics.thickness,
		h: 732.0,
	};
	// A document that fits the viewport shows no scrollbar at all.
	assert!(Scrollbar::vertical(track, 0.0, 100.0, 100.0, metrics).is_none());
	let top = Scrollbar::vertical(track, 0.0, 2000.0, 500.0, metrics).unwrap();
	assert_eq!(top.thumb.y, 40.0);
	assert_eq!(top.thumb.h, track.h * 0.25);
	let travel = track.h - top.thumb.h;
	let bottom =
		Scrollbar::vertical(track, 1500.0, 2000.0, 500.0, metrics).unwrap();
	assert!((bottom.thumb.y - (40.0 + travel)).abs() < 0.01);
	// Grabbing 10 px inside the thumb and dragging by the whole travel
	// moves the document by exactly the scroll maximum.
	let grab = top.grab(800.0, 50.0);
	assert_eq!(grab, 10.0);
	assert!((top.scroll_for(800.0, 50.0 + travel, grab) - 1500.0).abs() < 0.01);
	assert_eq!(top.scroll_for(800.0, -460.0, grab), 0.0);
	// A press on the empty track puts the thumb's start under the pointer.
	assert_eq!(top.scroll_for(800.0, 40.0, 0.0), 0.0);
	assert_eq!(top.scroll_for(800.0, 40.0 + travel, 0.0), 1500.0);
}
#[test]
fn empty_documents_have_no_scrollable_tail() {
	let snapshot = crate::layout::LayoutEngine::new().layout(
		&markview_commonmark::parse(""),
		&crate::layout::LayoutOptions::default(),
	);
	assert_eq!(snapshot.scroll_limit(600.0), 0.0);
}

#[test]
fn scroll_limit_keeps_the_last_visible_line_at_the_top() {
	for source in [
		"First line.  \nSecond line.  \nLast line.",
		"```text\nFirst line.\nSecond line.\nLast line.\n```",
		"| First | Second |\n|---|---|\n| Short | A long final cell that wraps across several lines. |",
		"<details>\n<summary>Last visible line</summary>\n\nHidden text.\n\n</details>",
		"<details open>\n<summary>Summary</summary>\n\nFirst line.  \nLast line.\n\n</details>",
	] {
		let document = markview_commonmark::parse(source);
		for font_size in [12.0, 28.0] {
			let snapshot = crate::layout::LayoutEngine::new().layout(
				&document,
				&crate::layout::LayoutOptions {
					width: 180.0,
					font_size,
					..Default::default()
				},
			);
			let last_line = snapshot
				.blocks
				.iter()
				.flat_map(|block| {
					block.clusters().map(|(_, _, mut rect)| {
						rect.y += block.y;
						rect
					})
				})
				.max_by(|a, b| a.y.total_cmp(&b.y))
				.unwrap();
			for viewport in [300.0, 900.0] {
				assert_eq!(
					snapshot.scroll_limit(viewport),
					last_line.y,
					"{source}"
				);
			}
			assert!(snapshot.height - last_line.y < 100.0);
			// A viewport shorter than the last row must still reach its bottom.
			assert_eq!(
				snapshot.scroll_limit(1.0),
				last_line.y + (last_line.h - 1.0)
			);
		}
	}
}

#[test]
fn scroll_limit_tracks_the_last_line_when_trailing_details_toggle() {
	let document = markview_commonmark::parse(
		"Opening paragraph.\n\n<details>\n<summary>Summary</summary>\n\nFirst hidden line.  \nLast hidden line.\n\n</details>",
	);
	let mut snapshot = crate::layout::LayoutEngine::new()
		.layout(&document, &crate::layout::LayoutOptions::default());
	let last = snapshot.blocks.last().unwrap();
	let id = last.id;
	let retained = last.layout.clone();
	let closed = snapshot.scroll_limit(600.0);
	for open in [true, false, true, false] {
		snapshot.set_disclosures(
			&std::collections::BTreeMap::from([(id, open)]),
			false,
		);
		let last = snapshot.blocks.last().unwrap();
		assert!(Arc::ptr_eq(&retained, &last.layout));
		let final_row = last
			.clusters()
			.map(|(_, _, rect)| last.y + rect.y)
			.max_by(f32::total_cmp)
			.unwrap();
		assert_eq!(snapshot.scroll_limit(600.0), final_row);
		if open {
			assert!(final_row > closed);
		} else {
			assert_eq!(final_row, closed);
		}
	}
}

#[test]
fn document_scrollbar_shrinks_in_the_blank_tail() {
	let track = Rect {
		x: 0.0,
		y: 40.0,
		w: 8.0,
		h: 600.0,
	};
	let bar = |scroll, content| {
		Scrollbar::document(
			track,
			scroll,
			content,
			600.0,
			(content - 20.0).max(0.0),
			ScrollbarMetrics::DOCUMENT,
		)
		.unwrap()
	};
	for (scroll, y, h) in [
		(0.0, 40.0, 180.0),
		(1400.0, 460.0, 180.0),
		(1600.0, 520.0, 120.0),
		(1800.0, 580.0, 60.0),
		(1980.0, 634.0, 6.0),
	] {
		let bar = bar(scroll, 2000.0);
		assert_eq!((bar.thumb.y, bar.thumb.h), (y, h));
		assert_eq!(bar.max_scroll(), 1980.0);
	}
	// A short document starts fully visible and still scrolls into its tail.
	assert_eq!(bar(0.0, 400.0).thumb.h, 600.0);
	assert_eq!(
		(bar(200.0, 400.0).thumb.y, bar(200.0, 400.0).thumb.h),
		(340.0, 300.0)
	);
	// The represented fraction stays exact even for a very long document.
	assert!((bar(0.0, 1_000_000.0).thumb.h - 0.36).abs() < 0.001);
	for (content, max_scroll) in [(0.0, 0.0), (100.0, 0.0), (600.0, 0.0)] {
		assert!(
			Scrollbar::document(
				track,
				0.0,
				content,
				600.0,
				max_scroll,
				ScrollbarMetrics::DOCUMENT
			)
			.is_none()
		);
	}
}

#[test]
fn scrollbar_grab_zone_is_the_band_and_the_thumb_keeps_its_thickness() {
	let metrics = ScrollbarMetrics::DOCUMENT;
	let band = Rect {
		x: 786.0,
		y: 40.0,
		w: metrics.thickness,
		h: 700.0,
	};
	let vertical =
		Scrollbar::vertical(band, 0.0, 2000.0, 500.0, metrics).unwrap();
	assert!(vertical.hit(786.0, 80.0));
	assert!(vertical.hit(786.0 + metrics.thickness - 1.0, 80.0));
	assert!(!vertical.hit(785.0, 80.0));
	assert!(!vertical.hit(790.0, 35.0));
	assert!(!vertical.hit(790.0, 745.0));
	// The track and thumb both fill the interactive band.
	let (track, thumb) = vertical.bars();
	assert_eq!(track.w, metrics.thickness);
	assert_eq!(track.x, band.x);
	assert_eq!(thumb.w, metrics.thickness);
	// Anywhere across the band at the thumb's own extent grabs the thumb,
	// so a press that looks like it landed on the bar never jumps.
	assert!(vertical.on_thumb(band.x, band.y + 1.0));
	assert!(vertical.on_thumb(band.x + band.w, vertical.thumb.y));
	assert!(
		vertical.on_thumb(band.x + band.w, vertical.thumb.y + vertical.thumb.h)
	);
	assert!(
		!vertical.on_thumb(band.x, vertical.thumb.y + vertical.thumb.h + 1.0)
	);
	assert!(!vertical.on_thumb(band.x - 1.0, vertical.thumb.y));
}
#[test]
fn horizontal_scrollbar_uses_the_block_gutter_and_keeps_its_thickness() {
	let metrics = ScrollbarMetrics::OVERFLOW;
	let band = Rect {
		x: 40.0,
		y: 300.0,
		w: 200.0,
		h: SCROLLBAR_GUTTER,
	};
	let bar = Scrollbar::horizontal(band, 0.0, 400.0, 200.0, metrics).unwrap();
	assert_eq!(bar.thumb.w, 100.0);
	assert_eq!(bar.thumb.x, 40.0);
	// The band is the reserved gutter, or the bar itself without one.
	assert_eq!(metrics.overflow_band(SCROLLBAR_GUTTER), SCROLLBAR_GUTTER);
	assert_eq!(metrics.overflow_band(30.0), 30.0);
	assert_eq!(metrics.overflow_band(0.0), metrics.thickness);
	let (track, thumb) = bar.bars();
	assert_eq!(track.h, metrics.thickness);
	assert_eq!(track.y, band.y + (band.h - metrics.thickness) * 0.5);
	assert_eq!(thumb.h, metrics.thickness);
	assert!(bar.hit(100.0, 300.0));
	assert!(bar.hit(100.0, 307.0));
	assert!(!bar.hit(100.0, 309.0));
	assert!(!bar.hit(20.0, 300.0));
	assert!(bar.on_thumb(100.0, 300.0));
	assert!(!bar.on_thumb(150.0, 300.0));
	// A press on the empty track jumps the thumb under the pointer.
	assert_eq!(bar.scroll_for(240.0, 300.0, 0.0), 200.0);
}

#[test]
fn a_zero_extent_edge_fit_keeps_denormals_finite() {
	// A fuzz finding: with a non-positive extent the pair still overflowed
	// the `sum > extent` test, and the `0 / denormal` scale produced NaN
	// border widths.
	let rect = Rect {
		x: 0.0,
		y: 0.0,
		w: 0.0,
		h: -1.7e38,
	};
	let out = fit_edges(rect, [0.0, 0.0, f32::MIN_POSITIVE, 0.0]);
	assert!(
		out.iter().all(|v| v.is_finite()),
		"a zero or negative extent must not scale the edges: {out:?}"
	);
}

fn visual_line_boxes(snapshot: &LayoutSnapshot) -> Vec<Rect> {
	let mut raw: Vec<Rect> = snapshot
		.blocks
		.iter()
		.flat_map(|block| {
			block.clusters().map(move |(_, _, mut rect)| {
				rect.y += block.y;
				rect
			})
		})
		.collect();
	raw.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.h.total_cmp(&b.h)));
	let mut lines: Vec<Rect> = Vec::new();
	for rect in raw {
		if let Some(line) = lines.last_mut()
			&& (rect.y - line.y).abs() <= 0.5
		{
			line.h = line.h.max(rect.h);
			continue;
		}
		lines.push(rect);
	}
	lines
}

#[test]
fn page_scroll_keeps_two_lines_and_reverses_on_interior_pages() {
	let source = format!("{}Last line.", "Scrolling line.  \n".repeat(120));
	let snapshot = crate::layout::LayoutEngine::new().layout(
		&markview_commonmark::parse(source.as_str()),
		&crate::layout::LayoutOptions {
			width: 360.0,
			..Default::default()
		},
	);
	let lines = visual_line_boxes(&snapshot);
	for viewport in [240.0, 600.0] {
		let max = snapshot.scroll_limit(viewport);
		assert!(max > viewport);
		let start = lines[12].y;
		let forward = snapshot.page_scroll_offset(start, viewport, true);
		assert!(
			lines.iter().any(|line| (line.y - forward).abs() <= 0.01),
			"the page lands on a line top"
		);
		assert!(forward - start + 0.01 >= viewport * 0.5);
		assert!(forward <= start + viewport + 0.01);
		let at = lines
			.iter()
			.position(|line| (line.y - forward).abs() <= 0.01)
			.unwrap();
		assert!(at + 1 < lines.len());
		assert!(lines[at].y + lines[at].h <= start + viewport + 0.01);
		assert!(lines[at + 1].y + lines[at + 1].h <= start + viewport + 0.01);
		let backward = snapshot.page_scroll_offset(forward, viewport, false);
		assert!((backward - start).abs() <= 0.02);
	}
}

#[test]
fn page_up_restores_the_space_above_the_first_heading() {
	let source = format!("# Heading\n\n{}", "Body line.\n\n".repeat(80));
	let snapshot = crate::layout::LayoutEngine::new().layout(
		&markview_commonmark::parse(source),
		&crate::layout::LayoutOptions {
			width: 360.,
			..Default::default()
		},
	);
	for viewport in [400., 688., 768.] {
		let next = snapshot.page_scroll_offset(0., viewport, true);
		assert!(next >= viewport * 0.5);
		assert_eq!(snapshot.page_scroll_offset(next, viewport, false), 0.);
	}
}

#[test]
fn page_scroll_falls_back_when_lines_are_taller_than_the_viewport() {
	let snapshot = crate::layout::LayoutEngine::new().layout(
		&markview_commonmark::parse("First.  \nSecond.  \nThird."),
		&crate::layout::LayoutOptions {
			width: 400.0,
			font_size: 160.0,
			..Default::default()
		},
	);
	let viewport = 80.0;
	let max = snapshot.scroll_limit(viewport);
	assert!(max > viewport * 0.9);
	let forward = snapshot.page_scroll_offset(0.0, viewport, true);
	assert!((forward - viewport * 0.9).abs() <= 0.01);
	let backward = snapshot.page_scroll_offset(forward, viewport, false);
	assert_eq!(backward, 0.0);
}

#[test]
fn page_scroll_handles_document_bounds_and_short_remaining_tail() {
	let source = format!("{}Last line.", "Scrolling line.  \n".repeat(120));
	let snapshot = crate::layout::LayoutEngine::new().layout(
		&markview_commonmark::parse(source.as_str()),
		&crate::layout::LayoutOptions {
			width: 360.0,
			..Default::default()
		},
	);
	let viewport = 400.0;
	let max = snapshot.scroll_limit(viewport);
	assert_eq!(snapshot.page_scroll_offset(max, viewport, true), max);
	assert_eq!(snapshot.page_scroll_offset(0.0, viewport, false), 0.0);
	assert_eq!(snapshot.page_scroll_offset(max - 5.0, viewport, true), max);
	assert_eq!(snapshot.page_scroll_offset(5.0, viewport, false), 0.0);
}

#[test]
fn page_queries_only_viewport_rows_in_a_long_code_block() {
	let source = format!("```text\n{}```", "line\n".repeat(4000));
	let snapshot = crate::layout::LayoutEngine::new().layout(
		&markview_commonmark::parse(source),
		&crate::layout::LayoutOptions {
			width: 320.0,
			..Default::default()
		},
	);
	let block = &snapshot.blocks[0];
	let node = block
		.layout
		.text
		.iter()
		.find(|node| node.codeblock.is_some())
		.unwrap();
	assert!(node.clusters.len() > 4000);
	let mut visited = 0;
	node.clusters
		.visit_rows_in(1000.0, 1100.0, |_, _| visited += 1);
	assert!(visited <= 8, "row query visited {visited} rows");
	let lines = snapshot.visual_lines_in(1000.0, 1100.0);
	assert!(
		lines.len() <= 8,
		"visual query collected {} lines",
		lines.len()
	);
	let viewport = 240.0;
	let max = snapshot.scroll_limit(viewport);
	assert!(max > 2000.0);
	let current = max * 0.5;
	let next = snapshot.page_scroll_offset(current, viewport, true);
	assert!(next > current && next <= current + viewport + 0.01);
	let previous = snapshot.page_scroll_offset(next, viewport, false);
	assert!(previous < next);
}

#[test]
fn blocks_at_includes_both_edges_on_inclusive_boundaries_across_many_blocks() {
	let source = (0..128)
		.map(|i| format!("[link {i}](https://example.com/{i})\n\n"))
		.collect::<String>();
	let mut snapshot = crate::layout::LayoutEngine::new().layout(
		&markview_commonmark::parse(source),
		&crate::layout::LayoutOptions {
			width: 600.0,
			..Default::default()
		},
	);
	assert_eq!(snapshot.blocks.len(), 128);
	let mut y = 0.;
	for block in &mut snapshot.blocks {
		block.y = y;
		y += block.height();
	}
	for y in [
		0.,
		snapshot.blocks.last().unwrap().y
			+ snapshot.blocks.last().unwrap().height(),
	] {
		assert!(!snapshot.blocks_at(y).collect::<Vec<_>>().is_empty());
	}
	for (i, block) in snapshot.blocks.iter().enumerate() {
		let top = block.y;
		let bottom = block.y + block.height();
		for y in [top, (top + bottom) * 0.5, bottom] {
			let expected: Vec<_> = snapshot
				.blocks
				.iter()
				.enumerate()
				.filter(|(_, b)| b.y <= y && y <= b.y + b.height())
				.map(|(bi, _)| bi)
				.collect();
			let actual: Vec<_> =
				snapshot.blocks_at(y).map(|(bi, _)| bi).collect();
			assert!(
				expected.iter().all(|bi| actual.contains(bi)),
				"block {i} at y={y}: expected {expected:?}, got {actual:?}"
			);
			assert!(actual.contains(&i));
		}
		let (_, rect) = block.links().next().unwrap();
		let x = rect.x + rect.w * 0.5;
		for edge in [block.y + rect.y, block.y + rect.y + rect.h] {
			for y in [edge.next_down(), edge, edge.next_up()] {
				// Match the original local-coordinate test even when subtraction rounds.
				let full = snapshot.blocks.iter().find_map(|b| {
					let local = y - b.y;
					if local < 0. || local > b.height() {
						return None;
					}
					b.links()
						.find(|(_, rect)| rect.contains(x, local))
						.map(|(link, _)| link.url.as_ref())
				});
				assert_eq!(
					snapshot.link_at(x, y, &HashMap::new()),
					full,
					"block {i} at y={y}"
				);
			}
		}
	}
}

#[test]
fn pointer_queries_match_full_scans_on_the_same_document() {
	let mut engine = crate::layout::LayoutEngine::new();
	let horizontal = HashMap::new();
	for source in [
		include_str!("../../../../README.md"),
		include_str!("../../../../tests/fixtures/long-code-10k.md"),
		include_str!("../../../../tests/fixtures/details-10k.md"),
	] {
		let snapshot = engine
			.layout(&markview_commonmark::parse(source), &Default::default());
		let singles: Vec<_> = snapshot
			.blocks
			.iter()
			.map(|block| {
				let mut block = block.clone();
				let layout = Arc::make_mut(&mut block.layout);
				layout.draws.builder_mut();
				LayoutSnapshot {
					blocks: vec![block],
					..Default::default()
				}
			})
			.collect();
		let mut rects = Vec::new();
		for (bi, block) in snapshot.blocks.iter().enumerate() {
			for (_, cluster, _) in block.clusters() {
				if let Some(rect) =
					snapshot.text_rect(bi, &cluster, &horizontal)
				{
					rects.push((block.y, rect));
				}
			}
		}
		for i in 0..4096 {
			let x = (i * 37 % 960) as f32 - 48.;
			let y = (i * 53 % 672) as f32
				+ (snapshot.height - 672.).max(0.) * (i / 64) as f32 / 63.;
			let expected = rects
				.iter()
				.any(|(top, rect)| *top <= y && rect.contains(x, y));
			assert_eq!(
				snapshot.contains_text(x, y, &horizontal),
				expected,
				"{x}, {y}"
			);
			assert_eq!(
				snapshot.link_ref_at(x, y, &horizontal),
				singles
					.iter()
					.find_map(|s| s.link_ref_at(x, y, &horizontal))
			);
			assert_eq!(
				snapshot.image_title_at(x, y, &horizontal),
				singles
					.iter()
					.find_map(|s| s.image_at(x, y, &horizontal))
					.map(|(_, _, _, title)| title)
					.filter(|title| !title.is_empty())
			);
		}
	}
}
