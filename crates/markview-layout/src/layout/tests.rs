use super::*;
use crate::document;
use crate::document::{Inline, InlineKind, Link, TextStyle};
use crate::style::Condition;

const DETAILS_SCHEME: &str = "details:";

mod proptests {
	use super::*;
	use proptest::prelude::*;

	proptest! {
		#[test]
		fn viewport_prefix_matches_the_start_of_the_full_document(
			paragraphs in prop::collection::vec(1usize..24, 0..10),
			width in 160.0f32..800.0,
			height in 0u16..1600,
		) {
			let source = paragraphs.iter().enumerate().map(|(index, words)| {
				format!("# Section {index}\n\n{}\n\n", "word ".repeat(*words))
			}).collect::<String>();
			let document = markview_commonmark::parse(source);
			let options = LayoutOptions { width, preview: true, ..Default::default() };
			let height = f32::from(height);
			let full = LayoutEngine::new().layout(&document, &options);
			let prefix = LayoutEngine::new().layout_prefix_cancellable(
				&document, &options, &Default::default(), height, || false,
			).unwrap();
			let count = if height == 0.0 {
				0
			} else {
				full.blocks.iter().position(|block| block.y + block.height() >= height)
					.map_or(full.blocks.len(), |index| index + 1)
			};
			prop_assert_eq!(prefix.blocks.len(), count);
			prop_assert_eq!(prefix.width, full.width);
			prop_assert_eq!(prefix.revision, full.revision);
			for (part, whole) in prefix.blocks.iter().zip(&full.blocks) {
				prop_assert_eq!((part.id, part.y, part.height()), (whole.id, whole.y, whole.height()));
				let positions = |block: &PlacedBlock| block.clusters().map(|(_, _, rect)| rect).collect::<Vec<_>>();
				prop_assert_eq!(positions(part), positions(whole));
			}
			if count == full.blocks.len() {
				prop_assert_eq!(prefix.height, full.height);
			} else if height > 0.0 {
				prop_assert!(prefix.height >= height);
			}
			prop_assert!(LayoutEngine::new().layout_prefix_cancellable(
				&document, &options, &Default::default(), height, || true,
			).is_none());
		}
	}
}

fn details_url(id: markview_document::BlockId) -> String {
	format!("{DETAILS_SCHEME}{id}")
}

fn details_id(url: &str) -> Option<markview_document::BlockId> {
	url.strip_prefix(DETAILS_SCHEME)?
		.parse()
		.ok()
		.and_then(markview_document::BlockId::new)
}

#[test]
fn tables_are_truncated_to_the_configured_limits() {
	let mut source =
		String::from("| a | b | c | d | e | f |\n|---|---|---|---|---|---|\n");
	for i in 0..20 {
		source.push_str(&format!("| {i} | x | x | x | x | x |\n"));
	}
	let doc = markview_commonmark::parse(source);
	let small = LayoutOptions {
		limits: crate::limits::Limits {
			table_columns: 2,
			table_rows: 3,
			table_cells: 4,
			..Default::default()
		},
		..Default::default()
	};
	let truncated = LayoutEngine::new().layout(&doc, &small);
	let full = LayoutEngine::new().layout(&doc, &LayoutOptions::default());
	assert!(truncated.height.is_finite());
	assert!(truncated.height > 0.0);
	assert!(
		truncated.height < full.height,
		"truncated {} vs full {}",
		truncated.height,
		full.height
	);
}

#[test]
fn progressive_prefixes_share_final_geometry_and_can_be_cancelled() {
	let doc = markview_commonmark::parse(
		"A paragraph with **bold**, 中文 and $x^2$.\n\n".repeat(40),
	);
	let options = LayoutOptions::default();
	let mut engine = LayoutEngine::new();
	let mut prefix = None;
	let final_layout = engine
		.layout_progressive(&doc, &options, &Default::default(), |p| {
			if p.blocks.len() == 3 {
				prefix = Some(p.clone());
			}
			true
		})
		.unwrap();
	let prefix = prefix.unwrap();
	for (a, b) in prefix.blocks.iter().zip(&final_layout.blocks) {
		assert_eq!(a.y, b.y);
		assert!(Arc::ptr_eq(&a.layout, &b.layout));
	}
	let full = LayoutEngine::new().layout(&doc, &options);
	assert_eq!(full.height, final_layout.height);
	assert!(full.same_reading_text(&final_layout));
	assert_eq!(full.blocks.len(), final_layout.blocks.len());
	for (a, b) in full.blocks.iter().zip(&final_layout.blocks) {
		assert_eq!(
			(a.y, a.height(), a.layout.draws.len()),
			(b.y, b.height(), b.layout.draws.len())
		);
	}
	let mut visited = 0;
	assert!(
		engine
			.layout_progressive(&doc, &options, &Default::default(), |p| {
				visited = p.blocks.len();
				visited < 3
			})
			.is_none()
	);
	assert_eq!(visited, 3);
	assert!(engine.layout(&doc, &options).same_reading_text(&full));
}

/// A pass that stops between blocks must produce exactly what one call would,
/// because a front end draws the prefixes it publishes on the way.
#[test]
fn a_suspended_pass_matches_an_uninterrupted_one() {
	let doc = markview_commonmark::parse(
		"A paragraph with **bold**, 中文 and $x^2$.\n\n".repeat(40),
	);
	let options = LayoutOptions::default();
	let mut engine = LayoutEngine::new();
	let mut layout = engine.begin_layout(&doc, &options, &Default::default());
	let mut prefixes = 0;
	while !layout.is_complete() {
		// Every prefix is drawable: its blocks are the ones laid out so far,
		// its body box exists, and its height is real.
		assert_eq!(layout.snapshot().blocks.len(), layout.blocks());
		assert!(layout.snapshot().document_box.is_some());
		assert!(layout.snapshot().height.is_finite());
		engine.advance(&mut layout, &doc, std::time::Duration::ZERO);
		prefixes += 1;
	}
	let suspended = layout.into_snapshot();
	let full = LayoutEngine::new().layout(&doc, &options);
	assert_eq!(prefixes, full.blocks.len());
	assert_eq!(suspended.blocks.len(), full.blocks.len());
	assert_eq!(suspended.height, full.height);
	assert!(suspended.same_reading_text(&full));
	for (a, b) in suspended.blocks.iter().zip(&full.blocks) {
		assert_eq!((a.id, a.y, a.height()), (b.id, b.y, b.height()));
	}
}

/// A pass visits each block once, so resuming never charges a step for the
/// prefix it already laid out. A pass that restarted would touch the earlier
/// blocks again and report more reuse than the document has blocks.
#[test]
fn a_resumed_pass_never_revisits_a_block() {
	let doc = markview_commonmark::parse(
		"A paragraph with **bold** text.\n\n".repeat(60),
	);
	let options = LayoutOptions::default();
	let mut engine = LayoutEngine::new();
	// The first pass fills the cache with this document's geometry.
	engine.layout(&doc, &options);
	let mut layout = engine.begin_layout(&doc, &options, &Default::default());
	let mut steps = 0;
	while !layout.is_complete() {
		engine.advance(&mut layout, &doc, std::time::Duration::ZERO);
		steps += 1;
	}
	let snapshot = layout.into_snapshot();
	assert_eq!(steps, snapshot.blocks.len());
	assert_eq!(
		snapshot.reused,
		snapshot.blocks.len(),
		"every block of a warm pass is a cache hit, once"
	);
}

/// A zero budget still lays out one block, so a caller driving the pass from an
/// animation frame can never spin without progress.
#[test]
fn a_zero_budget_still_advances_one_block() {
	let doc = markview_commonmark::parse("One.\n\nTwo.\n\nThree.\n");
	let total = doc.blocks().len();
	assert!(total >= 2, "the test needs more than one block");
	let options = LayoutOptions::default();
	let mut engine = LayoutEngine::new();
	let mut layout = engine.begin_layout(&doc, &options, &Default::default());
	assert_eq!(layout.blocks(), 0);
	assert!(!layout.is_complete());
	for expected in 1..total {
		assert!(!engine.advance(&mut layout, &doc, std::time::Duration::ZERO));
		assert_eq!(layout.blocks(), expected);
	}
	assert!(engine.advance(&mut layout, &doc, std::time::Duration::ZERO));
	assert!(layout.is_complete());
	assert_eq!(layout.blocks(), total);
}

/// A document with no blocks closes as soon as it opens, and its body box is
/// the one an uninterrupted pass would have produced.
#[test]
fn a_pass_over_an_empty_document_closes_at_once() {
	let doc = markview_commonmark::parse("");
	let options = LayoutOptions::default();
	let mut engine = LayoutEngine::new();
	let layout = engine.begin_layout(&doc, &options, &Default::default());
	assert!(layout.is_complete());
	assert_eq!(layout.blocks(), 0);
	assert!(layout.snapshot().document_box.is_some());
	let snapshot = layout.into_snapshot();
	assert!(snapshot.blocks.is_empty());
	assert!(snapshot.height.is_finite());
	assert_eq!(snapshot.height, engine.layout(&doc, &options).height);
}

/// A pass is a position in one document's blocks, so advancing it with another
/// must fail loudly rather than read past a shorter document or quietly lay out
/// a mixture of the two.
#[test]
#[should_panic(
	expected = "a pass must be advanced with the document it began on"
)]
fn a_pass_refuses_a_document_it_did_not_begin_on() {
	let begun = markview_commonmark::parse("One.\n\nTwo.\n\nThree.\n");
	let other = markview_commonmark::parse("Alpha.\n\nBeta.\n\nGamma.\n");
	let options = LayoutOptions::default();
	let mut engine = LayoutEngine::new();
	let mut layout = engine.begin_layout(&begun, &options, &Default::default());
	engine.advance(&mut layout, &other, std::time::Duration::ZERO);
}

/// An abandoned pass never closes, so the geometry it filled must not be left
/// to pile up with every document the reader types past.
#[test]
fn abandoned_passes_do_not_accumulate_geometry() {
	let options = LayoutOptions::default();
	let mut engine = LayoutEngine::new();
	for round in 0..20 {
		// Every block of every round is distinct, so nothing is reused across
		// rounds and the cache can only stay small if abandoned passes are
		// dropped.
		let text: String = (0..20)
			.map(|block| {
				format!("Round {round} block {block} with **bold** text.\n\n")
			})
			.collect();
		let doc = markview_commonmark::parse(text);
		let mut layout =
			engine.begin_layout(&doc, &options, &Default::default());
		for _ in 0..10 {
			engine.advance(&mut layout, &doc, std::time::Duration::ZERO);
		}
		// Dropping `layout` here abandons the pass.
	}
	assert!(
		engine.cached_blocks() <= 40,
		"an abandoned pass accumulated geometry: {} entries",
		engine.cached_blocks()
	);
}

/// An abandoned pass touches few blocks, but dropping everything it did not
/// touch must not reach past it into the newest completed pass. Cancelling
/// before the first block touches nothing at all, so only keeping that
/// completed pass leaves the next full layout warm.
#[test]
fn a_cancelled_pass_keeps_the_last_completed_geometry() {
	let first: String = (0..12)
		.map(|i| format!("Paragraph {i} with **bold** text.\n\n"))
		.collect();
	let first = markview_commonmark::parse(first);
	let other: String = (0..12)
		.map(|i| format!("Other {i} with _emphasis_ text.\n\n"))
		.collect();
	let other = markview_commonmark::parse(other);
	let options = LayoutOptions::default();
	let mut engine = LayoutEngine::new();
	assert_eq!(engine.layout(&first, &options).reused, 0);
	// The first cancel stops before any block; the second lays out one block
	// of the other document. Neither may evict the completed geometry.
	for blocks in [0, 1] {
		let mut layout =
			engine.begin_layout(&other, &options, &Default::default());
		for _ in 0..blocks {
			engine.advance(&mut layout, &other, std::time::Duration::ZERO);
		}
		assert_eq!(
			engine.layout(&first, &options).reused,
			first.blocks().len(),
			"cancelling after {blocks} blocks dropped completed geometry"
		);
	}
}

/// Reusing geometry must not erase the stamp that says it belongs to the last
/// completed pass. A pass that reused part of a document and was then
/// abandoned used to re-stamp those entries, so a further cancel evicted them
/// and the next full layout lost half of the warm cache.
#[test]
fn an_abandoned_reuse_does_not_evict_completed_geometry() {
	let source: String = (0..12)
		.map(|i| format!("Paragraph {i} with **bold** text.\n\n"))
		.collect();
	let doc = markview_commonmark::parse(source);
	let options = LayoutOptions::default();
	let mut engine = LayoutEngine::new();
	assert_eq!(engine.layout(&doc, &options).reused, 0);
	// The second pass reuses the first six blocks and is abandoned.
	let mut resumed = engine.begin_layout(&doc, &options, &Default::default());
	for _ in 0..6 {
		engine.advance(&mut resumed, &doc, std::time::Duration::ZERO);
	}
	assert_eq!(resumed.snapshot().reused, 6);
	drop(resumed);
	// The third pass is cancelled before it touches a block.
	let cancelled = engine.begin_layout(&doc, &options, &Default::default());
	drop(cancelled);
	assert_eq!(
		engine.layout(&doc, &options).reused,
		doc.blocks().len(),
		"abandoned reuse erased completed geometry"
	);
}

/// The body box is the document's background, so every prefix must carry one
/// that reaches the last block it published. A box left at the height from
/// before the newest block paints a prefix whose newest block has none.
#[test]
fn a_prefix_body_box_covers_the_blocks_it_published() {
	let doc = markview_commonmark::parse("One.\n\nTwo.\n\nThree.\n");
	let options = LayoutOptions::default();
	let mut engine = LayoutEngine::new();
	let mut layout = engine.begin_layout(&doc, &options, &Default::default());
	let mut prefixes = 0;
	while !layout.is_complete() {
		let snapshot = layout.snapshot();
		let Some(Draw::Box { rect, .. }) = snapshot.document_box else {
			panic!("a prefix always carries the body box");
		};
		assert_eq!(
			rect.h,
			snapshot.height,
			"the box must cover the {} blocks published so far",
			snapshot.blocks.len()
		);
		prefixes += 1;
		engine.advance(&mut layout, &doc, std::time::Duration::ZERO);
	}
	assert_eq!(prefixes, doc.blocks().len());
}

/// A pass carries the stylesheet, fonts and math limits it began with and
/// re-applies none of them per block, so resuming one after another pass
/// replaced them would measure the rest of the document against the new
/// configuration. That is refused rather than silently mixed.
#[test]
#[should_panic(expected = "a pass must be advanced before another pass begins")]
fn a_pass_refuses_to_resume_after_another_pass_replaced_it() {
	let doc = markview_commonmark::parse("One.\n\nTwo.\n\nThree.\n");
	let options = LayoutOptions::default();
	let mut engine = LayoutEngine::new();
	let mut first = engine.begin_layout(&doc, &options, &Default::default());
	engine.advance(&mut first, &doc, std::time::Duration::ZERO);
	// The second pass re-applies its own stylesheet and fonts to the shaper.
	let _second = engine.begin_layout(&doc, &options, &Default::default());
	engine.advance(&mut first, &doc, std::time::Duration::ZERO);
}

#[test]
fn links_are_hit_testable_and_survive_reuse() {
	let d = markview_commonmark::parse(
		"See [the manual](https://example.com/manual) and [mail](mailto:a@b.example).\n",
	);
	let mut engine = LayoutEngine::new();
	let opts = LayoutOptions {
		width: 400.0,
		..Default::default()
	};
	let snapshot = engine.layout(&d, &opts);
	let block = &snapshot.blocks[0];
	assert_eq!(block.layout.links.len(), 2);
	assert_eq!(
		block.layout.links.at(0).url.as_ref(),
		"https://example.com/manual"
	);
	assert_eq!(block.layout.links.at(1).url.as_ref(), "mailto:a@b.example");
	let hit = block.layout.links.at(0).rect;
	let none = HashMap::new();
	assert_eq!(
		snapshot.link_at(hit.x + 1.0, block.y + hit.y + 1.0, &none),
		Some("https://example.com/manual")
	);
	assert_eq!(
		snapshot.link_at(hit.x - 6.0, block.y + hit.y + 1.0, &none),
		None
	);
	assert_eq!(snapshot.link_at(hit.x + 1.0, block.y - 1.0, &none), None);
	let again = engine.layout(&d, &opts);
	assert_eq!(again.reused, 1);
	assert_eq!(again.blocks[0].layout.links.len(), 2);
	// A destination-only edit leaves the geometry alone, so the cached
	// rectangle must still be replaced by one holding the new address rather
	// than served with the old one.
	let edited = markview_commonmark::parse(
		"See [the manual](https://example.com/manual/changed) and [mail](mailto:a@b.example).\n",
	);
	let edited = engine.layout(&edited, &opts);
	assert_eq!(
		edited.blocks[0].layout.links.at(0).url.as_ref(),
		"https://example.com/manual/changed"
	);
	let rect = edited.blocks[0].layout.links.at(0).rect;
	assert_eq!(
		(rect.x, rect.y, rect.w, rect.h),
		(hit.x, hit.y, hit.w, hit.h)
	);
}

/// Two links with one address hit as separate occurrences, even on one line.
#[test]
fn same_address_links_hit_their_own_occurrence() {
	let d = markview_commonmark::parse("[one](target) and [two](target)\n");
	let snapshot = LayoutEngine::new().layout(
		&d,
		&LayoutOptions {
			width: 400.0,
			..Default::default()
		},
	);
	let block = &snapshot.blocks[0];
	let links = &block.layout.links;
	assert_eq!(links.len(), 2);
	assert_ne!(links.at(0).id, links.at(1).id);
	let none = HashMap::new();
	for link in links {
		let hit = snapshot
			.link_ref_at(
				link.rect.x + link.rect.w * 0.5,
				block.y + link.rect.y + link.rect.h * 0.5,
				&none,
			)
			.unwrap();
		assert_eq!(hit.url, "target");
		assert_eq!(hit.block, block.id);
		assert_eq!(hit.id, link.id);
	}
}

#[test]
fn cached_html_links_keep_separate_hit_targets_after_a_prefix_change() {
	let html = "<div><svg width='10' height='10'><foreignObject><section><a href='k'>K</a><a href='m'>M</a></section></foreignObject></svg><a href='x'>One</a><a href='x'>Two</a></div>";
	let mut engine = LayoutEngine::new();
	let opts = LayoutOptions::default();
	let before = engine.layout(&markview_commonmark::parse(html), &opts);
	let doc = markview_commonmark::parse(format!("[first](x)\n\n{html}"));
	let after = engine.layout(&doc, &opts);
	assert!(after.reused > 0);
	let block = &after.blocks[1];
	let links = &block.layout.links;
	assert_eq!(links.len(), 2);
	assert_ne!(links.at(0).id, links.at(1).id);
	assert_ne!(links.at(0).id, before.blocks[0].layout.links.at(0).id);
	for link in links {
		let hit = after
			.link_ref_at(
				link.rect.x + link.rect.w / 2.0,
				block.y + link.rect.y + link.rect.h / 2.0,
				&HashMap::new(),
			)
			.unwrap();
		assert_eq!(hit.id, link.id);
		assert_eq!(hit.url, "x");
	}
}

/// One link split into several paragraphs by display math keeps one hover
/// identity, so every fragment highlights with it.
#[test]
fn a_link_split_across_paragraphs_keeps_one_occurrence() {
	let d = markview_commonmark::parse("prefix [one $$x^2$$ two](target)\n");
	let snapshot = LayoutEngine::new().layout(
		&d,
		&LayoutOptions {
			width: 400.0,
			..Default::default()
		},
	);
	let layout = &snapshot.blocks[0].layout;
	let links = &layout.links;
	assert_eq!(links.len(), 3);
	let id = links.at(0).id;
	assert!(links.iter().all(|link| link.id == id));
	for link in links {
		assert!(layout.link_hovered(link.commands.start, link.url, id));
	}
}

/// Links in separate list items belong to one block but stay separate
/// occurrences, so hovering one never highlights its neighbor.
#[test]
fn links_in_one_container_keep_distinct_occurrences() {
	let d = markview_commonmark::parse("- [one](target)\n- [two](target)\n");
	let snapshot = LayoutEngine::new().layout(
		&d,
		&LayoutOptions {
			width: 400.0,
			..Default::default()
		},
	);
	assert_eq!(snapshot.blocks.len(), 1);
	let layout = &snapshot.blocks[0].layout;
	let links = &layout.links;
	assert_eq!(links.len(), 2);
	assert_ne!(links.at(0).id, links.at(1).id);
	assert!(layout.link_hovered(
		links.at(0).commands.start,
		links.at(0).url,
		links.at(0).id
	));
	assert!(!layout.link_hovered(
		links.at(1).commands.start,
		links.at(1).url,
		links.at(0).id
	));
}

/// Grouping is semantic: three neighboring links cannot share cached geometry
/// with one link over three runs, which draws one fragment instead of three.
#[test]
fn link_grouping_is_part_of_the_semantic_cache_identity() {
	let d = markview_commonmark::parse(
		"> [one](target)[**two**](target)[three](target)\n>\n> [one**two**three](target)\n",
	);
	let snapshot = LayoutEngine::new().layout(
		&d,
		&LayoutOptions {
			width: 600.0,
			..Default::default()
		},
	);
	let layout = &snapshot.blocks[0].layout;
	assert_eq!(layout.links.len(), 4);
}

/// Two identical reused paragraphs must rebind their own occurrences; sharing
/// one cached leaf cannot leave both links with one identity.
#[test]
fn reused_siblings_keep_their_own_link_occurrences() {
	let options = LayoutOptions {
		width: 600.0,
		..Default::default()
	};
	let page = |intro: &str| {
		format!("> {intro}\n>\n> [one](target)\n>\n> [one](target)\n")
	};
	let mut engine = LayoutEngine::new();
	engine.layout(&markview_commonmark::parse(page("intro")), &options);
	let snapshot = engine.layout(
		&markview_commonmark::parse(page("a longer introduction")),
		&options,
	);
	let links = &snapshot.blocks[0].layout.links;
	assert_eq!(links.len(), 2);
	assert_ne!(links.at(0).id, links.at(1).id);
}

/// RTL text paints link fragments right to left, but the occurrence ids follow
/// source order; reusing the block must not swap which fragment they name.
#[test]
fn rtl_links_keep_their_occurrences_across_reuse() {
	let d = markview_commonmark::parse("[אבג](target) [דהו](target)\n");
	let options = LayoutOptions {
		width: 400.0,
		..Default::default()
	};
	let mut engine = LayoutEngine::new();
	let before: Vec<_> = engine.layout(&d, &options).blocks[0]
		.layout
		.links
		.iter()
		.map(|link| (link.commands.start, link.id))
		.collect();
	assert_eq!(before.len(), 2);
	assert_ne!(before[0].1, before[1].1);
	let after: Vec<_> = engine.layout(&d, &options).blocks[0]
		.layout
		.links
		.iter()
		.map(|link| (link.commands.start, link.id))
		.collect();
	assert_eq!(after, before);
}

/// A leading whitespace-only link draws no fragment, yet it still heads the
/// prepared occurrence list; reuse must not let it shift the painted ids.
#[test]
fn discarded_leading_link_does_not_shift_occurrence_remapping() {
	let d = markview_commonmark::parse("[ ](u) [one](u) [two](u)\n");
	let options = LayoutOptions {
		width: 400.0,
		..Default::default()
	};
	let mut engine = LayoutEngine::new();
	let before: Vec<_> = engine.layout(&d, &options).blocks[0]
		.layout
		.links
		.iter()
		.map(|link| (link.commands.start, link.id))
		.collect();
	assert_eq!(before.len(), 2);
	let after: Vec<_> = engine.layout(&d, &options).blocks[0]
		.layout
		.links
		.iter()
		.map(|link| (link.commands.start, link.id))
		.collect();
	assert_eq!(after, before);
}

/// A semantic caller may share one address allocation between two occurrences;
/// their distinct origins still keep the adjacent runs apart.
#[test]
fn semantic_links_with_shared_address_keep_distinct_origins() {
	let first = Link::new(
		"target",
		markview_document::LinkOccurrenceId::new(1).unwrap(),
	);
	let second = Link::new(
		"target",
		markview_document::LinkOccurrenceId::new(4).unwrap(),
	);
	let rich = vec![
		Inline {
			link: Some(first),
			kind: InlineKind::Text("one".into()),
			style: TextStyle::default(),
		},
		Inline {
			link: Some(second),
			kind: InlineKind::Text("two".into()),
			style: TextStyle::default(),
		},
	];
	let kind = document::BlockKind::Paragraph(rich);
	let mut builder =
		document::DocumentBuilder::new(document::DocumentRevision::new(1));
	let block = builder.block(Vec::new(), kind);
	let document = builder.finish(vec![block]);
	let snapshot = LayoutEngine::new().layout(
		&document,
		&LayoutOptions {
			width: 400.0,
			..Default::default()
		},
	);
	let links = &snapshot.blocks[0].layout.links;
	assert_eq!(links.len(), 2);
	assert_ne!(links.at(0).id, links.at(1).id);
}

/// A link run must hit the same box the I-beam hits: the whole line, not the
/// ink height. With leading, the pointer can sit above or below the glyphs
/// and still be on the link.
#[test]
fn a_link_run_hits_the_whole_line_like_the_text_does() {
	let d = markview_commonmark::parse(
		"See [the manual](https://example.com/manual) today.\n",
	);
	let mut engine = LayoutEngine::new();
	let opts = LayoutOptions {
		width: 400.0,
		..Default::default()
	};
	let snapshot = engine.layout(&d, &opts);
	let block = &snapshot.blocks[0];
	let link = &block.layout.links.at(0).rect;
	let cluster = block
		.layout
		.text
		.iter()
		.flat_map(|node| node.clusters.iter())
		.find(|c| c.rect.x < link.x + link.w && c.rect.x + c.rect.w > link.x)
		.unwrap();
	assert_eq!(
		(link.y, link.h),
		(cluster.rect.y, cluster.rect.h),
		"the link must hit where the text does"
	);
	let none = HashMap::new();
	// A point in the leading below the ink is on the link.
	assert_eq!(
		snapshot.link_at(link.x + 1.0, block.y + link.y + link.h - 1.0, &none),
		Some("https://example.com/manual")
	);
}
#[test]
fn heading_anchors_resolve_to_layout_positions() {
	let mut engine = LayoutEngine::new();
	let opts = LayoutOptions::default();
	let doc = markview_commonmark::parse(
		"# First\n\nParagraph.\n\n> ## Nested\n\n# First\n",
	);
	let snapshot = engine.layout(&doc, &opts);
	let first = snapshot.anchor_y("first").unwrap();
	let nested = snapshot.anchor_y("nested").unwrap();
	let repeat = snapshot.anchor_y("first-1").unwrap();
	assert!(first < nested && nested < repeat);
	assert!(snapshot.anchor_y("missing").is_none());
	// The nested heading's anchor belongs to the quote that contains it.
	let quote = &snapshot.blocks[2];
	assert!((quote.y..quote.y + quote.height()).contains(&nested));
	assert!(quote.layout.anchors.iter().any(|a| a.anchor == "nested"));
	// Reused geometry keeps its anchors.
	let again = engine.layout(&doc, &opts);
	assert_eq!(again.reused, snapshot.blocks.len());
	assert_eq!(again.anchor_y("nested"), Some(nested));
}
#[test]
fn every_outline_anchor_resolves_like_a_fragment_link() {
	let doc = markview_commonmark::parse(
		"# First\n\nBody.\n\n> ## Quoted\n\n- ### Listed\n\n# First\n",
	);
	let snapshot = LayoutEngine::new().layout(&doc, &LayoutOptions::default());
	let mut last = f32::NEG_INFINITY;
	for entry in doc.outline() {
		let y = snapshot.anchor_y(&entry.anchor).unwrap_or_else(|| {
			panic!("unresolved outline anchor {}", entry.anchor)
		});
		assert!(y >= last, "outline order is not reading order");
		last = y;
	}
}
#[test]
fn a_quote_bar_is_centered_on_the_text_it_frames() {
	// The quote bar runs down the box's left edge, so a box that kept the
	// outer spacing of its children would hang past the text on one side and
	// stop short on the other.
	for source in [
		"> Quoted paragraph text.\n",
		"> ## Quoted heading\n>\n> Quoted paragraph text.\n",
	] {
		let doc = markview_commonmark::parse(source);
		let snapshot = LayoutEngine::new()
			.layout(&doc, &LayoutOptions::default())
			.flattened();
		let quote = &snapshot.blocks[0];
		let rect = quote
			.layout
			.draws
			.iter()
			.find_map(|d| match d {
				Draw::Box {
					rect,
					condition: Condition::Blockquote,
					..
				} => Some(rect),
				_ => None,
			})
			.expect("blockquote box");
		let (top, bottom) = quote
			.layout
			.text
			.iter()
			.flat_map(|node| &node.clusters)
			.fold((f32::INFINITY, f32::NEG_INFINITY), |(top, bottom), c| {
				(c.rect.y.min(top), (c.rect.y + c.rect.h).max(bottom))
			});
		let (above, below) = (top - rect.y, rect.y + rect.h - bottom);
		assert!(
			(above - below).abs() < 0.5,
			"{source:?}: the quote bar sits {above} above the text and \
			 {below} below it"
		);
	}
}
#[test]
fn list_items_keep_the_paragraph_space_between_them() {
	// An item's own box carries no spacing in the bundled themes, so the
	// paragraph's trailing space is what separates one item from the next. A
	// quote hugs its content; a list item must not.
	let opts = LayoutOptions::default();
	let doc = markview_commonmark::parse("- First item\n- Second item\n");
	let snapshot = LayoutEngine::new().layout(&doc, &opts).flattened();
	// A bullet is a drawn shape, so each item contributes one text node at the
	// indented margin.
	let items: Vec<Rect> = snapshot.blocks[0]
		.layout
		.text
		.iter()
		.map(|node| node.clusters.at(0).rect)
		.collect();
	assert_eq!(items.len(), 2);
	let gap = items[1].y - items[0].y;
	assert!(
		gap > items[0].h + opts.font_size * 0.5,
		"the items are {gap} apart"
	);
}
#[test]
fn footnote_links_reach_the_note_and_its_number_returns() {
	let mut engine = LayoutEngine::new();
	let opts = LayoutOptions {
		width: 400.0,
		..Default::default()
	};
	let doc = markview_commonmark::parse(
		"First[^a], again[^a], and another[^b].\n\n\
		 [^a]: Alpha note.\n\n\
		 [^b]: Beta note.\n",
	);
	let snapshot = engine.layout(&doc, &opts);
	let note_y = |label: &str| {
		snapshot
			.anchor_target_y(&document::AnchorId::FootnoteDefinition(
				document::FootnoteId::new(label),
			))
			.unwrap()
	};
	let first_reference =
		snapshot
			.blocks
			.iter()
			.flat_map(|b| b.anchor_positions())
			.find_map(|(anchor, _)| match anchor {
				document::AnchorId::FootnoteReference {
					definition, ..
				} if definition.as_str() == "a" => Some(anchor.clone()),
				_ => None,
			})
			.expect("the first reference anchor");
	let first_ref = snapshot.anchor_target_y(&first_reference).unwrap();
	let reference_count = snapshot
		.blocks
		.iter()
		.flat_map(|b| b.anchor_positions())
		.filter(|(anchor, _)| {
			matches!(
				anchor,
				document::AnchorId::FootnoteReference {
					definition, ..
				} if definition.as_str() == "a"
			)
		})
		.count();
	assert_eq!(reference_count, 2);
	let note = note_y("a");
	let second_note = note_y("b");
	// The fallback return goes to the first reference, and the notes follow
	// the paragraph that cites them.
	assert!(first_ref < note && note < second_note);
	let links: Vec<&str> = snapshot
		.blocks
		.iter()
		.flat_map(|b| b.layout.links.iter().map(|l| l.url.as_ref()))
		.collect();
	assert_eq!(links.iter().filter(|u| **u == "#fn:a").count(), 2);
	assert!(links.contains(&"#fn:b"));
	assert!(links.contains(&"#fnback:a"));
	assert!(links.contains(&"#fnback:b"));
	// Both the reference and the note's number are hit-testable.
	let empty = HashMap::new();
	let hit = |url: &str| {
		snapshot.blocks.iter().enumerate().find_map(|(bi, b)| {
			let link = b.layout.links.iter().find(|l| l.url.as_ref() == url)?;
			let (offset, _) = b.command_view(link.commands.start, bi, &empty);
			Some((
				link.rect.x - offset + link.rect.w * 0.5,
				b.y + link.rect.y + link.rect.h * 0.5,
			))
		})
	};
	let (x, y) = hit("#fn:a").unwrap();
	assert_eq!(snapshot.link_at(x, y, &empty), Some("#fn:a"));
	let (x, y) = hit("#fnback:a").unwrap();
	assert_eq!(snapshot.link_at(x, y, &empty), Some("#fnback:a"));
}
#[test]
fn consecutive_footnote_references_merge_into_one_clickable_group() {
	let doc = markview_commonmark::parse(
		"Text[^a][^b].\n\n\
		 [^a]: Alpha note.\n\n\
		 [^b]: Beta note.\n",
	);
	let mut engine = LayoutEngine::new();
	let snapshot = engine.layout(
		&doc,
		&LayoutOptions {
			width: 400.0,
			..Default::default()
		},
	);
	let block = &snapshot.blocks[0];
	assert!(block.layout.text[0].text.contains("[1,2]"));
	let links: Vec<&str> =
		block.layout.links.iter().map(|l| l.url.as_ref()).collect();
	assert_eq!(links, ["#fn:a", "#fn:b"]);
	// Both numbers register the anchor a scrolled-to note returns to.
	let references = |label: &str| {
		snapshot
			.blocks
			.iter()
			.flat_map(|b| b.anchor_positions())
			.filter(|(anchor, _)| {
				matches!(
					anchor,
					document::AnchorId::FootnoteReference {
						definition, ..
					} if definition.as_str() == label
				)
			})
			.count()
	};
	assert_eq!(references("a"), 1);
	assert_eq!(references("b"), 1);
	// Only the numbers are hit targets; the brackets and comma are not.
	let reading = &block.layout.text[0].text;
	let clusters = &block.layout.text[0].clusters;
	let point = |glyph: &str| {
		let c = clusters
			.iter()
			.find(|c| &reading[c.range.clone()] == glyph)
			.unwrap_or_else(|| panic!("no {glyph} cluster"));
		(
			c.rect.x + c.rect.w * 0.5,
			block.y + c.rect.y + c.rect.h * 0.5,
		)
	};
	let empty = HashMap::new();
	let hit = |glyph: &str| {
		let (x, y) = point(glyph);
		snapshot.link_at(x, y, &empty)
	};
	assert_eq!(hit("["), None);
	assert_eq!(hit("1"), Some("#fn:a"));
	assert_eq!(hit(","), None);
	assert_eq!(hit("2"), Some("#fn:b"));
	assert_eq!(hit("]"), None);
}
#[test]
fn whitespace_between_footnote_references_still_merges() {
	let doc = markview_commonmark::parse(
		"Text[^a] [^b].\n\n\
		 [^a]: Alpha note.\n\n\
		 [^b]: Beta note.\n",
	);
	let mut engine = LayoutEngine::new();
	let snapshot = engine.layout(
		&doc,
		&LayoutOptions {
			width: 400.0,
			..Default::default()
		},
	);
	// The space between the two references becomes the comma.
	assert!(snapshot.blocks[0].layout.text[0].text.contains("[1,2]"));
}
#[test]
fn every_digit_of_a_grouped_number_is_clickable() {
	let mut source = String::from("Notes");
	for n in 1..=9 {
		source.push_str(&format!(" [^{n}],"));
	}
	source.push_str(" [^10][^11].\n\n");
	for n in 1..=11 {
		source.push_str(&format!("[^{n}]: Note {n}.\n\n"));
	}
	let doc = markview_commonmark::parse(source);
	let mut engine = LayoutEngine::new();
	let snapshot = engine.layout(
		&doc,
		&LayoutOptions {
			width: 760.0,
			..Default::default()
		},
	);
	let block = &snapshot.blocks[0];
	let reading = &block.layout.text[0].text;
	let group = reading.find("[10,11]").expect("the merged group");
	let empty = HashMap::new();
	let hit = |offset: usize| {
		let c = block.layout.text[0]
			.clusters
			.iter()
			.find(|c| c.range.start == offset)
			.unwrap_or_else(|| panic!("no cluster at {offset}"));
		snapshot.link_at(
			c.rect.x + c.rect.w * 0.5,
			block.y + c.rect.y + c.rect.h * 0.5,
			&empty,
		)
	};
	// Both digits of each number are hit targets, not just the first.
	assert_eq!(hit(group + 1), Some("#fn:10"));
	assert_eq!(hit(group + 2), Some("#fn:10"));
	assert_eq!(hit(group + 4), Some("#fn:11"));
	assert_eq!(hit(group + 5), Some("#fn:11"));
	assert_eq!(hit(group), None);
	assert_eq!(hit(group + 3), None);
	assert_eq!(hit(group + 6), None);
	// A number returns to its reference once, from its first digit.
	let anchors = |label: &str| {
		block
			.layout
			.anchors
			.iter()
			.filter(|anchor| {
				matches!(
					&anchor.anchor,
					document::AnchorId::FootnoteReference {
						definition, ..
					} if definition.as_str() == label
				)
			})
			.count()
	};
	assert_eq!(anchors("10"), 1);
	assert_eq!(anchors("11"), 1);
}
#[test]
fn a_lone_footnote_reference_stays_whole_clickable() {
	let doc = markview_commonmark::parse("Text[^a].\n\n[^a]: A note.\n");
	let mut engine = LayoutEngine::new();
	let snapshot = engine.layout(
		&doc,
		&LayoutOptions {
			width: 400.0,
			..Default::default()
		},
	);
	let block = &snapshot.blocks[0];
	assert!(block.layout.text[0].text.contains("[1]"));
	let link = &block.layout.links.at(0);
	let reading = &block.layout.text[0].text;
	let bracket = block.layout.text[0]
		.clusters
		.iter()
		.find(|c| &reading[c.range.clone()] == "[")
		.expect("the opening bracket");
	// A single reference keeps its bracket pair in the hit target.
	assert!(link.rect.x <= bracket.rect.x);
	let y = block.y + link.rect.y + link.rect.h * 0.5;
	let empty = HashMap::new();
	assert_eq!(
		snapshot.link_at(bracket.rect.x + 1.0, y, &empty),
		Some("#fn:a")
	);
}
#[test]
fn a_footnote_body_keeps_the_full_column() {
	let mut engine = LayoutEngine::new();
	let doc = markview_commonmark::parse(
		"Text[^a].\n\n[^a]: A note whose body is long enough to wrap across \
		 the full width of the reading column instead of one word per line.\n",
	);
	let snapshot = engine.layout(
		&doc,
		&LayoutOptions {
			width: 400.0,
			..Default::default()
		},
	);
	// The note's label is only a few pixels wide, so measuring the label must
	// not narrow the body that follows it.
	let right = snapshot.blocks[1]
		.layout
		.text
		.iter()
		.flat_map(|node| &node.clusters)
		.map(|c| c.rect.x + c.rect.w)
		.fold(0.0, f32::max);
	assert!(right > 300.0, "the note body only reached x={right}");
	assert_eq!(snapshot.degraded, 0);
}
#[test]
fn a_footnote_number_is_set_like_the_note_body() {
	let mut engine = LayoutEngine::new();
	let doc =
		markview_commonmark::parse("Text[^a].\n\n[^a]: 字体由系统提供。\n");
	let snapshot = engine
		.layout(
			&doc,
			&LayoutOptions {
				width: 400.0,
				..Default::default()
			},
		)
		.flattened();
	let glyphs = &snapshot.blocks[1].layout.draws;
	let body = glyphs
		.iter()
		.find_map(|d| match d {
			Draw::Glyph(g) => Some(g),
			_ => None,
		})
		.expect("the note body");
	// The number is drawn after the body it leads, but hangs to its left.
	let number = glyphs
		.iter()
		.find_map(|d| match d {
			Draw::Glyph(g) if g.x < body.x => Some(g),
			_ => None,
		})
		.expect("the note's number");
	// It is set at the body's own size and shares the body's first baseline;
	// only an in-text reference is a superscript.
	assert_eq!(number.size, body.size);
	assert!((number.y - body.y).abs() < 0.01);
}
#[test]
fn wrapped_links_produce_one_rect_per_line() {
	let d = markview_commonmark::parse(
		"[an intentionally long linked phrase that wraps](https://example.com)\n",
	);
	let mut engine = LayoutEngine::new();
	let opts = LayoutOptions {
		width: 120.0,
		..Default::default()
	};
	let snapshot = engine.layout(&d, &opts);
	let links = &snapshot.blocks[0].layout.links;
	assert!(links.len() > 1, "expected a wrapped link, got {links:?}");
	assert!(
		links
			.iter()
			.all(|l| l.url.as_ref() == "https://example.com")
	);
	assert!(links.iter().all(|l| l.id == links.at(0).id));
	assert!(
		links
			.iter()
			.collect::<Vec<_>>()
			.windows(2)
			.all(|w| w[0].rect.y < w[1].rect.y)
	);
}
#[test]
fn long_labels_are_trimmed_to_fit() {
	let mut engine = LayoutEngine::new();
	let short = "https://example.com";
	assert_eq!(engine.fit(short, 11.0, 500.0), short);
	let long = "https://example.com/a/very/long/path/that/keeps/going?with=query&more=1";
	let fitted = engine.fit(long, 11.0, 160.0);
	assert!(engine.text_width(&fitted, 11.0) <= 160.0);
	let (head, tail) = fitted.split_once('…').expect("ellipsis");
	assert!(long.starts_with(head) && long.ends_with(tail));
	assert!(!head.is_empty() && !tail.is_empty());
	assert!(fitted.chars().count() < long.chars().count());
}
#[test]
fn mixed_layout_is_finite_and_reused() {
	let mut engine = LayoutEngine::new();
	let d = markview_commonmark::parse(
		"中文标点（不应落在错误的位置），以及 **English typography** 与 $\\frac{x_1}{y}$ 混排。\n\nSecond paragraph.\n",
	);
	let opts = LayoutOptions {
		width: 280.0,
		..Default::default()
	};
	let a = engine.layout(&d, &opts);
	assert!(a.height.is_finite() && a.height > 50.0);
	assert_eq!(a.math_errors, 0);
	assert!(
		a.blocks[0]
			.layout
			.draws
			.iter()
			.any(|d| matches!(d, Draw::Math { .. }))
	);
	let b = engine.layout(&d, &opts);
	assert_eq!(b.reused, 2);
	let c = engine.layout(
		&d,
		&LayoutOptions {
			width: 400.0,
			..opts
		},
	);
	assert_eq!(c.reused, 0);
}
#[test]
fn math_errors_are_visible_and_copyable_when_enabled() {
	let doc = markview_commonmark::parse("$$S_2^\\*$$");
	let mut engine = LayoutEngine::new();
	let shown = engine.layout(&doc, &LayoutOptions::default());
	let selected = shown.select_all(1).unwrap();
	assert_eq!(shown.math_errors, 1);
	assert!(
		shown
			.extract_text(selected, 1)
			.contains("Undefined control sequence: \\*")
	);

	let mut stylesheet = (*crate::style::Stylesheet::bundled(false)).clone();
	stylesheet.merge(
		&crate::style::Stylesheet::parse(
			"format_version=4\nversion=1\n[[rule]]\nwhen=['error']\nshow=false",
		)
		.unwrap(),
	);
	let hidden = engine.layout(
		&doc,
		&LayoutOptions {
			stylesheet: Arc::new(stylesheet),
			..Default::default()
		},
	);
	assert_eq!(hidden.math_errors, 1);
	assert!(
		!hidden
			.extract_text(hidden.select_all(1).unwrap(), 1)
			.contains("Undefined control sequence")
	);
}
#[test]
fn cjk_boundaries_and_hyphenation() {
	let mut e = LayoutEngine::new();
	let mut out = BlockLayout::default();
	let rich = vec![Inline {
		link: None,
		kind: InlineKind::Text("（中文），排版。 extraordinary".into()),
		style: TextStyle::default(),
	}];
	let images = Default::default();
	let mut context = BlockContext {
		nested: None,
		cancelled: &|| false,
		fields: Default::default(),
		shaper: &mut e.shaper,
		math: &mut e.math,
		images: &images,
		highlight_cache: e.highlights.results(),
		marker_depth: 0,
		enum_depth: 0,
		footnote_column: 1,
		table_depth: 0,
	};
	let p = context.prepare(&rich, 18.0, &mut out);
	let units = context.units(&p, 18.0, false, true, 760.0, Default::default());
	for u in &units {
		if u.after.is_some() && u.source.end < p.text.len() {
			assert!(
				!"），。"
					.contains(p.text[u.source.end..].chars().next().unwrap())
			);
			assert_ne!(&p.text[u.source.clone()], "（");
		}
	}
	assert!(
		units
			.iter()
			.any(|u| u.after.is_some_and(|b| b.hyphen_width > 0.0))
	);
}
#[test]
fn content_cache_survives_offsets_but_not_changed_references() {
	let mut e = LayoutEngine::new();
	let opts = LayoutOptions::default();
	let a = markview_commonmark::parse(
		"A [link][id].\n\n[id]: https://one.example\n",
	);
	e.layout(&a, &opts);
	let b = markview_commonmark::parse(
		"Inserted paragraph.\n\nA [link][id].\n\n[id]: https://one.example\n",
	);
	assert_eq!(e.layout(&b, &opts).reused, 1);
	let c = markview_commonmark::parse(
		"Inserted paragraph.\n\nA [link][id].\n\n[id]: https://two.example\n",
	);
	assert_eq!(e.layout(&c, &opts).reused, 1); // Only the inserted paragraph.
}
#[test]
fn anchor_follows_content_and_only_follows_bottom_when_requested() {
	fn snapshot(ids: &[u64]) -> LayoutSnapshot {
		LayoutSnapshot {
			height: ids.len() as f32 * 120.0,
			blocks: ids
				.iter()
				.enumerate()
				.map(|(i, &id)| PlacedBlock {
					flow: Default::default(),
					id: document::BlockId::new(id as u32 + 1).unwrap(),
					content: document::ContentKey::default(),
					y: i as f32 * 120.0,
					layout: Arc::new(BlockLayout {
						height: 120.0,
						..Default::default()
					}),
				})
				.collect(),
			..Default::default()
		}
	}
	let old = snapshot(&[1, 2, 3, 4, 5, 6]);
	let new = snapshot(&[0, 1, 2, 3, 4, 5, 6]);
	assert_eq!(anchored_scroll(&old, &new, 310.0, 200.0, true), 430.0);
	let appended = snapshot(&[1, 2, 3, 4, 5, 6, 7, 8]);
	let end = old.scroll_limit(200.0);
	assert_eq!(
		anchored_scroll(&old, &appended, end, 200.0, true),
		appended.scroll_limit(200.0)
	);
	assert_eq!(anchored_scroll(&old, &appended, end, 200.0, false), end);
}
#[test]
fn wide_blocks_are_scrollable_and_formulas_grow_line_height() {
	let mut e = LayoutEngine::new();
	let opts = LayoutOptions {
		width: 260.0,
		..Default::default()
	};
	let d = markview_commonmark::parse(
		"```\n01234567890123456789012345678901234567890123456789012345678901234567890\n```\n\n| Long column | Another column |\n|--|--|\n| aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa | bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb |\n",
	);
	let layout = e.layout(&d, &opts);
	assert!(layout.blocks.iter().all(|b| !b.layout.overflow.is_empty()));
	let text = e.layout(&markview_commonmark::parse("Plain text."), &opts);
	let math = e.layout(
		&markview_commonmark::parse(
			"Before $\\dfrac{\\dfrac{a}{b}}{\\dfrac{c}{d}}$ after.",
		),
		&opts,
	);
	assert!(math.height > text.height);
	assert_eq!(math.math_errors, 0);
}
#[test]
fn code_blocks_hard_wrap_at_the_column_when_asked() {
	let mut e = LayoutEngine::new();
	let d = markview_commonmark::parse(
		"```\n01234567890123456789012345678901234567890123456789012345678901234567890\n```\n",
	);
	let base = LayoutOptions {
		width: 260.0,
		..Default::default()
	};
	let unwrapped = e.layout(&d, &base);
	assert!(!unwrapped.blocks[0].layout.overflow.is_empty());
	let wrapped = e.layout(
		&d,
		&LayoutOptions {
			codeblock_wrap: true,
			..base
		},
	);
	let block = &wrapped.blocks[0].layout;
	assert!(block.overflow.is_empty());
	let clusters = &block.text[0].clusters;
	let mut rows: Vec<f32> = clusters.iter().map(|c| c.rect.y).collect();
	rows.sort_by(f32::total_cmp);
	rows.dedup_by(|a, b| (*a - *b).abs() < 0.5);
	assert!(rows.len() > 1, "code did not wrap: {rows:?}");
	assert!(clusters.iter().all(|c| c.rect.x + c.rect.w <= 260.01));
	assert!(wrapped.height > unwrapped.height);
}
#[test]
fn overflowing_blocks_reserve_the_configured_scrollbar_gutter() {
	let mut e = LayoutEngine::new();
	let d = markview_commonmark::parse(
		"```\n01234567890123456789012345678901234567890123456789012345678901234567890\n```\n",
	);
	let opts = LayoutOptions {
		width: 260.0,
		..Default::default()
	};
	let base = e.layout(&d, &opts);
	let bundled = crate::style::Stylesheet::bundled(false).scrollbar_gutter();
	assert_eq!(base.blocks[0].layout.overflow[0].gutter, bundled);
	// A wider gutter both reserves more space and grows the block.
	let mut sheet = (*crate::style::Stylesheet::bundled(false)).clone();
	sheet.merge(
		&crate::style::Stylesheet::parse(
			"format_version=4\nversion=1\n[[rule]]\nwhen=['scrollbar']\ngutter=30.0",
		)
		.unwrap(),
	);
	let taller = e.layout(
		&d,
		&LayoutOptions {
			width: 260.0,
			stylesheet: Arc::new(sheet),
			..Default::default()
		},
	);
	assert_eq!(taller.blocks[0].layout.overflow[0].gutter, 30.0);
	let delta = taller.blocks[0].height() - base.blocks[0].height();
	assert!((delta - (30.0 - bundled)).abs() < 0.01, "{delta}");
}
#[test]
fn indent_applies_to_text_leading_paragraphs_and_whole_lists() {
	fn first_x(snapshot: &LayoutSnapshot, block: usize, node: usize) -> f32 {
		snapshot.blocks[block].layout.text[node]
			.clusters
			.at(0)
			.rect
			.x
	}
	fn second_line_x(
		snapshot: &LayoutSnapshot,
		block: usize,
		node: usize,
	) -> f32 {
		let clusters = &snapshot.blocks[block].layout.text[node].clusters;
		let first = clusters.at(0).rect.y;
		clusters
			.iter()
			.find(|c| (c.rect.y - first).abs() > 1.0)
			.expect("wrapped line")
			.rect
			.x
	}
	fn image_x(snapshot: &LayoutSnapshot, block: usize) -> f32 {
		snapshot.blocks[block]
			.layout
			.draws
			.iter()
			.find_map(|d| match d {
				Draw::Image { rect, .. } => Some(rect.x),
				_ => None,
			})
			.expect("image draw")
	}
	fn math_x(snapshot: &LayoutSnapshot, block: usize) -> f32 {
		snapshot.blocks[block]
			.layout
			.draws
			.iter()
			.find_map(|d| match d {
				Draw::Math { x, .. } => Some(x),
				_ => None,
			})
			.expect("math draw")
	}
	let mut e = LayoutEngine::new();
	let doc = markview_commonmark::parse(
		"Alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau upsilon phi.\n\n\
		 ![missing image](absent.png)\n\n\
		 > Quoted paragraph text.\n\n\
		 - bullet item text that is long enough to wrap onto a second line\n\n\
		 1. ordered item text that is long enough to wrap onto a second line\n\n\
		 $$\\frac{a}{b}$$\n\n\
		 Reference[^1].\n\n\
		 [^1]: Footnote body text.\n",
	);
	let width = 320.0;
	let plain = e
		.layout(
			&doc,
			&LayoutOptions {
				width,
				..Default::default()
			},
		)
		.flattened();
	let one = e
		.layout(
			&doc,
			&LayoutOptions {
				width,
				paragraph_indent: 1.0,
				..Default::default()
			},
		)
		.flattened();
	let two = e
		.layout(
			&doc,
			&LayoutOptions {
				width,
				paragraph_indent: 2.0,
				..Default::default()
			},
		)
		.flattened();
	let d1 = first_x(&one, 0, 0) - first_x(&plain, 0, 0);
	let d2 = first_x(&two, 0, 0) - first_x(&plain, 0, 0);
	assert!(d1 > 1.0, "expected an indent, got {d1}");
	assert!((d2 - 2.0 * d1).abs() < 0.05, "{d1} {d2}");
	// Wrapped lines keep the full measure, so the indent only opens the line.
	assert!((second_line_x(&two, 0, 0) - first_x(&two, 0, 0) + d2).abs() < 0.6);
	// A leading image or display formula keeps its own margin.
	assert_eq!(image_x(&plain, 1), image_x(&two, 1));
	assert_eq!(math_x(&plain, 5), math_x(&two, 5));
	// A quoted paragraph is still prose and gains the indent.
	assert!(first_x(&two, 2, 0) > first_x(&plain, 2, 0));
	// A list indents as a whole: the leading marker and the item text move
	// together, and the item's opening and wrapped lines share one margin.
	for block in [3, 4] {
		let last = |s: &LayoutSnapshot| s.blocks[block].layout.text.len() - 1;
		let marker = |s: &LayoutSnapshot| first_x(s, block, 0);
		let text = |s: &LayoutSnapshot| first_x(s, block, last(s));
		assert!((marker(&two) - marker(&plain) - d2).abs() < 0.6);
		assert!((text(&two) - text(&plain) - d2).abs() < 0.6);
		assert!(
			(second_line_x(&two, block, last(&two)) - text(&two)).abs() < 0.6
		);
	}
	// A footnote stays flush behind its own label.
	assert_eq!(first_x(&plain, 7, 0), first_x(&two, 7, 0));
	// The indent is part of the block cache identity.
	let again = e
		.layout(
			&doc,
			&LayoutOptions {
				width,
				paragraph_indent: 2.0,
				..Default::default()
			},
		)
		.flattened();
	assert_eq!(again.reused, doc.blocks().len());
	let changed = e
		.layout(
			&doc,
			&LayoutOptions {
				width,
				paragraph_indent: 3.0,
				..Default::default()
			},
		)
		.flattened();
	assert_eq!(changed.reused, 0);
}

#[test]
fn a_theme_can_inset_bullet_and_ordered_lists_separately() {
	fn markers(
		sheet: &Arc<crate::style::Stylesheet>,
		indent: f32,
	) -> (f32, f32) {
		let doc =
			markview_commonmark::parse("- bullet item\n\n1. ordered item\n");
		let mut e = LayoutEngine::new();
		let s = e
			.layout(
				&doc,
				&LayoutOptions {
					width: 400.0,
					paragraph_indent: indent,
					stylesheet: sheet.clone(),
					..Default::default()
				},
			)
			.flattened();
		let x = |block: usize| {
			s.blocks[block]
				.layout
				.text
				.last()
				.unwrap()
				.clusters
				.at(0)
				.rect
				.x
		};
		(x(0), x(1))
	}
	let base = Arc::new(
		crate::style::Stylesheet::parse("format_version=4\nversion=1").unwrap(),
	);
	let theme = Arc::new(
		crate::style::Stylesheet::parse(
			"format_version=4\nversion=1\n[[rule]]\nwhen=['list']\nindent=0.5\n[[rule]]\nwhen=['enum']\nindent=1.5",
		)
		.unwrap(),
	);
	let (flat_bullet, flat_ordered) = markers(&base, 0.0);
	let (themed_bullet, themed_ordered) = markers(&theme, 0.0);
	assert!((themed_bullet - flat_bullet - 0.5 * 18.0).abs() < 0.6);
	assert!((themed_ordered - flat_ordered - 1.5 * 18.0).abs() < 0.6);
	// The roles are independent: `[list]` alone leaves ordered lists flush.
	let bullets = Arc::new(
		crate::style::Stylesheet::parse(
			"format_version=4\nversion=1\n[[rule]]\nwhen=['list']\nindent=1.0",
		)
		.unwrap(),
	);
	let (bullets_bullet, bullets_ordered) = markers(&bullets, 0.0);
	assert!((bullets_bullet - flat_bullet - 18.0).abs() < 0.6);
	assert!((bullets_ordered - flat_ordered).abs() < 0.6);
	// The reader's paragraph indent stacks on the theme inset.
	let (both_bullet, both_ordered) = markers(&theme, 2.0);
	assert!((both_bullet - flat_bullet - 2.5 * 18.0).abs() < 0.6);
	assert!((both_ordered - flat_ordered - 3.5 * 18.0).abs() < 0.6);
}

#[test]
fn a_theme_aligns_list_markers_in_their_column() {
	fn marker_x(sheet: &crate::style::Stylesheet, task: bool) -> f32 {
		let doc = markview_commonmark::parse(if task {
			"- [x] task item\n"
		} else {
			"- bullet item\n"
		});
		let snapshot = LayoutEngine::new().layout(
			&doc,
			&LayoutOptions {
				width: 400.0,
				stylesheet: Arc::new(sheet.clone()),
				..Default::default()
			},
		);
		// Every marker is drawn as a polygon; its leftmost vertex is the
		// marker's left edge.
		snapshot.blocks[0]
			.layout
			.draws
			.iter()
			.filter_map(|draw| match draw {
				Draw::Polygon { center, points, .. } => Some(
					points
						.iter()
						.map(|p| center[0] + p[0])
						.fold(f32::INFINITY, f32::min),
				),
				_ => None,
			})
			.fold(f32::INFINITY, f32::min)
	}
	let aligned = |condition: &str, align: &str| {
		let mut sheet = (*crate::style::Stylesheet::bundled(false)).clone();
		sheet.merge(
			&crate::style::Stylesheet::parse(&format!(
				"format_version=4\nversion=1\n[[rule]]\nwhen=['{condition}']\nalign=\"{align}\""
			))
			.unwrap(),
		);
		sheet
	};
	for (condition, task) in [("marker", false), ("task_marker", true)] {
		let default = marker_x(&crate::style::Stylesheet::bundled(false), task);
		let left = marker_x(&aligned(condition, "left"), task);
		let center = marker_x(&aligned(condition, "center"), task);
		let right = marker_x(&aligned(condition, "right"), task);
		assert!(
			left < center && center < right,
			"{condition}: {left} {center} {right}"
		);
		assert!(
			(default - center).abs() < 0.01,
			"{condition} should default to centered, got {default} vs {center}"
		);
	}
}

#[test]
fn list_markers_center_on_the_actual_first_line() {
	use skrifa::{GlyphId, MetadataProvider, instance::Size};

	for prefix in ["-", "1.", "- [x]"] {
		for body in [
			"plain text",
			"first $\\dfrac{1}{\\dfrac{2}{3}}$ line  \n   last line",
			"first line  \n   last $\\dfrac{1}{\\dfrac{2}{3}}$ line",
		] {
			let mut engine = LayoutEngine::new();
			let source = format!("{prefix} {body}\n{prefix} tail\n");
			let mut options = LayoutOptions::default();
			Arc::make_mut(&mut options.stylesheet).merge(
				&crate::style::Stylesheet::parse(
					"format_version=4\nversion=1\n[[rule]]\nwhen=['list_item']\npadding=0.3\n[[rule]]\nwhen=['p']\nspace_before=0.4",
				).unwrap(),
			);
			engine
				.layout(&markview_commonmark::parse(source.as_str()), &options);
			// Editing a sibling reuses the first item's paragraph geometry.
			let edited = markview_commonmark::parse(
				source.replace("tail", "edited tail"),
			);
			let cached = engine.layout(&edited, &options);
			assert!(cached.blocks[0].layout.scene.reused_leaves > 0);
			for snapshot in
				[cached, LayoutEngine::new().layout(&edited, &options)]
			{
				assert_eq!(snapshot.math_errors, 0);
				let snapshot = snapshot.flattened();
				let layout = &snapshot.blocks[0].layout;
				let numbered = prefix == "1.";
				let text = &layout.text[usize::from(numbered)];
				let line = text.clusters.at(0).rect;
				let expected = line.y + line.h * 0.5;
				if body.starts_with("first $") {
					assert!(line.h > options.font_size * 2.0);
				}
				if numbered {
					let marker = &layout.text[0];
					let mut top = f32::INFINITY;
					let mut bottom = f32::NEG_INFINITY;
					for cluster in &marker.clusters {
						assert_eq!(cluster.rect.y, line.y);
						assert_eq!(cluster.rect.h, line.h);
						let Draw::Glyph(glyph) =
							&layout.draws.at(cluster.command)
						else {
							panic!("numbering must be a glyph");
						};
						let font = skrifa::FontRef::from_index(
							glyph.font.data.data(),
							glyph.font.index,
						)
						.unwrap();
						let coords: Vec<_> = glyph
							.coords
							.iter()
							.map(|&v| {
								skrifa::instance::NormalizedCoord::from_bits(v)
							})
							.collect();
						let bounds = font
							.glyph_metrics(Size::new(glyph.size), &coords[..])
							.bounds(GlyphId::new(u32::from(glyph.id)))
							.unwrap();
						top = top.min(glyph.y - bounds.y_max);
						bottom = bottom.max(glyph.y - bounds.y_min);
					}
					assert!(((top + bottom) * 0.5 - expected).abs() < 0.01);
				} else {
					let center = layout
						.draws
						.iter()
						.find_map(|draw| match draw {
							Draw::Polygon { center, .. } => Some(center[1]),
							_ => None,
						})
						.unwrap();
					assert!(
						(center - expected).abs() < 0.01,
						"{prefix}: {body}"
					);
				}
			}
		}
	}
}

#[test]
fn list_markers_center_on_an_image_only_first_line() {
	use crate::image::{ImageInfo, ImageSnapshot, ImageSource, ResourceRef};

	let mut images = ImageSnapshot::default();
	images.keys.insert(
		ImageSource::Resource(ResourceRef::document("big.png")),
		"big.png".into(),
	);
	images.entries.insert(
		"big.png".into(),
		ImageInfo {
			loading: false,
			version: 1,
			size: Some((200, 200)),
			error: None,
			svg: false,
		},
	);
	for prefix in ["-", "1."] {
		let source = format!("{prefix} ![](big.png)  \n   continued text\n");
		let snapshot = LayoutEngine::new()
			.layout_with_images(
				&markview_commonmark::parse(source.as_str()),
				&LayoutOptions::default(),
				&images,
			)
			.flattened();
		let layout = &snapshot.blocks[0].layout;
		let text = &layout.text[usize::from(prefix == "1.")];
		let image = text.source_images[0].1.rect;
		let expected = image.y + image.h * 0.5;
		let continued = text.clusters.at(0).rect;
		assert!(expected < continued.y + continued.h * 0.5);
		let center = if prefix == "1." {
			let marker = &layout.text[0].clusters.at(0).rect;
			marker.y + marker.h * 0.5
		} else {
			layout
				.draws
				.iter()
				.find_map(|draw| match draw {
					Draw::Polygon { center, .. } => Some(center[1]),
					_ => None,
				})
				.unwrap()
		};
		assert!(
			(center - expected).abs() < 0.01,
			"{prefix}: {center} {expected}"
		);
		// Text sharing the image's line owns the line geometry, not the
		// smaller image box.
		let source = format!("{prefix} ![alt](big.png) continued text\n");
		let snapshot = LayoutEngine::new()
			.layout_with_images(
				&markview_commonmark::parse(source.as_str()),
				&LayoutOptions::default(),
				&images,
			)
			.flattened();
		let layout = &snapshot.blocks[0].layout;
		let text = &layout.text[usize::from(prefix == "1.")];
		let line = text
			.clusters
			.iter()
			.find(|cluster| {
				matches!(layout.draws.at(cluster.command), Draw::Glyph(_))
			})
			.unwrap()
			.rect;
		let expected = line.y + line.h * 0.5;
		let center = if prefix == "1." {
			let marker = &layout.text[0].clusters.at(0).rect;
			marker.y + marker.h * 0.5
		} else {
			layout
				.draws
				.iter()
				.find_map(|draw| match draw {
					Draw::Polygon { center, .. } => Some(center[1]),
					_ => None,
				})
				.unwrap()
		};
		assert!(
			(center - expected).abs() < 0.01,
			"{prefix}: {center} {expected}"
		);
	}
}

#[test]
fn a_bullet_is_drawn_and_never_copied() {
	let snapshot = LayoutEngine::new().layout(
		&markview_commonmark::parse("- one\n- [x] two\n"),
		&LayoutOptions::default(),
	);
	let layout = &snapshot.blocks[0].layout;
	// Bullets and checkboxes are geometry, not reading text.
	assert!(
		layout
			.draws
			.iter()
			.any(|d| matches!(d, Draw::Polygon { .. }))
	);
	assert!(layout.text.iter().all(|node| !node.text.contains('•')));
	assert!(layout.text.iter().all(|node| !node.text.contains("[x]")));
	let text = snapshot.extract_text(snapshot.select_all(1).unwrap(), 1);
	assert_eq!(text, "one\ntwo");
}

#[test]
fn a_task_checkbox_is_a_drawn_box_a_theme_styles() {
	let mut sheet = (*crate::style::Stylesheet::bundled(false)).clone();
	sheet.merge(
		&crate::style::Stylesheet::parse(
			"format_version=4\nversion=1\n[[rule]]\nwhen=['task_marker']\nsize=1.5\nborder_width=3.0\nradius=5.0\ncolor=\"#FFFFFF\"\nbackground=\"#FFFFFF\"\naccent=\"#C0392B\"\nborder_color=\"#123456\"",
		)
		.unwrap(),
	);
	let snapshot = LayoutEngine::new().layout(
		&markview_commonmark::parse("- [x] done\n- [ ] todo\n"),
		&LayoutOptions {
			width: 400.0,
			stylesheet: Arc::new(sheet.clone()),
			..Default::default()
		},
	);
	use crate::style::ColorField;
	let span = |points: &[[f32; 2]], axis: usize| {
		let (lo, hi) = points
			.iter()
			.fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| {
				(lo.min(p[axis]), hi.max(p[axis]))
			});
		hi - lo
	};
	let mut surface = 0;
	let mut accents = 0;
	let mut rings = 0;
	let mut checks = 0;
	let mut box_geometry = None;
	for draw in &snapshot.blocks[0].layout.draws {
		let Draw::Polygon {
			center,
			points,
			paint,
		} = draw
		else {
			continue;
		};
		match paint {
			// Every box keeps the surface fill; a completed one adds the
			// accent over it.
			Paint::Scoped(_, _, ColorField::Background) => {
				surface += 1;
				assert_eq!(
					sheet.paint(paint),
					crate::style::Color(0xFFFFFFFF).rgba()
				);
			}
			Paint::Scoped(_, _, ColorField::Accent) => {
				accents += 1;
				box_geometry = Some((center, points.clone()));
				assert_eq!(
					sheet.paint(paint),
					crate::style::Color(0xC0392BFF).rgba()
				);
			}
			Paint::Scoped(_, _, ColorField::BorderColor) => {
				rings += 1;
				assert_eq!(
					sheet.paint(paint),
					crate::style::Color(0x123456FF).rgba()
				);
				// The ring is the outer contour plus the inner one cut into
				// it, so both halves are present.
				assert_eq!(points.len() % 2, 0);
			}
			Paint::Cascade(..) => {
				checks += 1;
				assert_eq!(points.len(), 6);
				assert_eq!(
					sheet.paint(paint),
					crate::style::Color(0xFFFFFFFF).rgba()
				);
			}
			other => panic!("unexpected checkbox paint {other:?}"),
		}
	}
	assert_eq!((surface, accents, rings, checks), (2, 1, 2, 1));
	// The theme sets the box's side; the check is centered and stays inside.
	let (center, points) = box_geometry.expect("a filled completed box");
	let side = 18.0 * 1.5 * 0.72;
	assert!(
		(span(&points, 0) - side).abs() < 0.5,
		"{}",
		span(&points, 0)
	);
	assert!((span(&points, 1) - side).abs() < 0.5);
	let check = snapshot.blocks[0]
		.layout
		.draws
		.iter()
		.find_map(|draw| match draw {
			Draw::Polygon { center, points, .. } if points.len() == 6 => {
				Some((center, points.clone()))
			}
			_ => None,
		})
		.expect("a check");
	assert!((check.0[0] - center[0]).abs() < 0.01);
	assert!((check.0[1] - center[1]).abs() < 0.01);
	for point in check.1.iter() {
		assert!(point[0].abs() <= side * 0.5 && point[1].abs() <= side * 0.5);
	}
}

#[test]
fn a_checkbox_outline_is_hollow() {
	// A pending checkbox draws only its outline, so the ring must not fill
	// its own middle.
	let (side, border) = (13.0, 1.5);
	let ring = super::blocks::rounded_square_ring(side, 2.5, border);
	let contains = |p: [f32; 2]| {
		let mut inside = false;
		let mut j = ring.len() - 1;
		for i in 0..ring.len() {
			let (a, b) = (ring[i], ring[j]);
			if (a[1] > p[1]) != (b[1] > p[1])
				&& p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
			{
				inside = !inside;
			}
			j = i;
		}
		inside
	};
	assert!(!contains([0.0, 0.0]), "the middle is hollow");
	// The middle of the bottom band is ink, and a point past the box is not.
	assert!(contains([0.0, side * 0.5 - border * 0.5]));
	assert!(!contains([0.0, side * 0.5 + 1.0]));
}

#[test]
fn a_rounded_box_keeps_its_sides_straight() {
	// Every corner carries both of its endpoints, so the edges between
	// corners are the axis-aligned sides rather than chords across a missing
	// arc. Each extreme of the box therefore holds two vertices.
	let (side, radius) = (13.0, 4.0);
	let points = super::blocks::rounded_square(side, radius);
	let half = side / 2.;
	let at = |value: f32, axis: usize| {
		points
			.iter()
			.filter(|p| (p[axis] - value).abs() < 0.01)
			.count()
	};
	assert_eq!(at(half, 0), 2, "right side");
	assert_eq!(at(-half, 0), 2, "left side");
	assert_eq!(at(half, 1), 2, "bottom side");
	assert_eq!(at(-half, 1), 2, "top side");
}

#[test]
fn a_check_is_the_same_shape_at_any_box_size() {
	// The check is vector geometry, so it scales with its box instead of
	// depending on whether a font happens to carry a check glyph.
	let bounds = |side: f32| {
		let points = super::blocks::check_points(side);
		let span = |axis: usize| {
			let (lo, hi) = points
				.iter()
				.fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| {
					(lo.min(p[axis]), hi.max(p[axis]))
				});
			(lo, hi - lo)
		};
		(span(0), span(1))
	};
	let (x, y) = bounds(13.0);
	// The mark stays inside its box and does not share the box's proportions.
	assert!(x.0 > -6.5 && x.0 + x.1 < 6.5);
	assert!(y.0 > -6.5 && y.0 + y.1 < 6.5);
	assert!(x.1 > y.1, "a check is wider than it is tall");
	let (big_x, big_y) = bounds(26.0);
	assert!((big_x.1 - x.1 * 2.0).abs() < 0.01);
	assert!((big_y.1 - y.1 * 2.0).abs() < 0.01);
}

#[test]
fn a_theme_picks_the_bullet_shape() {
	// The bullet's own vertices and bounding box, in marker-local units.
	let shape_of = |shape: &str| -> (usize, f32, f32) {
		let mut sheet = (*crate::style::Stylesheet::bundled(false)).clone();
		sheet.merge(
			&crate::style::Stylesheet::parse(&format!(
				"format_version=4\nversion=1\n[[rule]]\nwhen=['marker']\nshape=\"{shape}\""
			))
			.unwrap(),
		);
		let snapshot = LayoutEngine::new().layout(
			&markview_commonmark::parse("- item\n"),
			&LayoutOptions {
				width: 400.0,
				stylesheet: Arc::new(sheet),
				..Default::default()
			},
		);
		snapshot.blocks[0]
			.layout
			.draws
			.iter()
			.find_map(|draw| match draw {
				Draw::Polygon { points, .. } => {
					let span = |axis: usize| {
						points.iter().map(|p| p[axis].abs()).fold(0.0, f32::max)
							* 2.0
					};
					Some((points.len(), span(0), span(1)))
				}
				_ => None,
			})
			.expect("bullet polygon")
	};
	assert_eq!(shape_of("disc").0, 64);
	assert_eq!(shape_of("square").0, 4);
	assert_eq!(shape_of("triangle").0, 3);
	assert_eq!(shape_of("diamond").0, 4);
	assert_eq!(shape_of("plus").0, 12);
	let (_, width, height) = shape_of("minus");
	assert!(height < width / 2., "a dash is flat: {width} x {height}");
}

#[test]
fn a_shape_cycle_follows_the_bullet_nesting_depth() {
	let sheet = {
		let mut sheet = (*crate::style::Stylesheet::bundled(false)).clone();
		sheet.merge(
			&crate::style::Stylesheet::parse(
				"format_version=4\nversion=1\n[[rule]]\nwhen=['marker']\nshape=['plus','minus']",
			)
			.unwrap(),
		);
		Arc::new(sheet)
	};
	// One vertex count per bullet, in reading order.
	let shapes = |source: &str| -> Vec<usize> {
		let snapshot = LayoutEngine::new().layout(
			&markview_commonmark::parse(source),
			&LayoutOptions {
				width: 400.0,
				stylesheet: sheet.clone(),
				..Default::default()
			},
		);
		snapshot
			.blocks
			.iter()
			.flat_map(|b| b.layout.draws.iter())
			.filter_map(|draw| match draw {
				Draw::Polygon { points, .. } => Some(points.len()),
				_ => None,
			})
			.collect()
	};
	// Three bullet levels cycle plus, minus, plus.
	assert_eq!(shapes("- one\n  - two\n    - three\n"), [12, 4, 12]);
	// An ordered level is transparent to the cycle.
	assert_eq!(shapes("- one\n  1. two\n     - three\n"), [12, 4]);
}

/// The bundled stylesheet with one `enum` rule merged on top.
fn ordered_sheet(rule: &str) -> Arc<crate::style::Stylesheet> {
	let mut sheet = (*crate::style::Stylesheet::bundled(false)).clone();
	sheet.merge(
		&crate::style::Stylesheet::parse(&format!(
			"format_version=4\nversion=1\n[[rule]]\nwhen=['enum']\n{rule}"
		))
		.unwrap(),
	);
	Arc::new(sheet)
}

#[test]
fn a_theme_numbers_ordered_lists() {
	let snapshot = LayoutEngine::new().layout(
		&markview_commonmark::parse("1. one\n2. two\n"),
		&LayoutOptions {
			width: 400.0,
			stylesheet: ordered_sheet("numbering=\"a)\""),
			..Default::default()
		},
	);
	// A formatted number is reading text, so it copies as the theme writes it.
	assert_eq!(
		snapshot.extract_text(snapshot.select_all(1).unwrap(), 1),
		"a) one\nb) two"
	);
}

#[test]
fn a_numbering_pattern_gives_each_nesting_level_its_symbol() {
	let snapshot = LayoutEngine::new().layout(
		&markview_commonmark::parse("1. outer\n   1. inner\n"),
		&LayoutOptions {
			width: 400.0,
			stylesheet: ordered_sheet("numbering=\"1.a.\""),
			..Default::default()
		},
	);
	assert_eq!(
		snapshot.extract_text(snapshot.select_all(1).unwrap(), 1),
		"1. outer\na. inner"
	);
}

#[test]
fn a_theme_aligns_ordered_numbers_in_their_column() {
	fn number_x(rule: &str) -> f32 {
		let snapshot = LayoutEngine::new().layout(
			&markview_commonmark::parse("1. ordered item\n"),
			&LayoutOptions {
				width: 400.0,
				stylesheet: ordered_sheet(rule),
				..Default::default()
			},
		);
		// The number draws before the item text, so it owns the first glyph.
		snapshot.blocks[0]
			.layout
			.draws
			.iter()
			.find_map(|draw| match draw {
				Draw::Glyph(glyph) => Some(glyph.x),
				_ => None,
			})
			.expect("number glyphs")
	}
	let left = number_x("align=\"left\"");
	let center = number_x("align=\"center\"");
	let right = number_x("align=\"right\"");
	assert!(left < center && center < right, "{left} {center} {right}");
	// A number without an `enum` alignment follows `marker`'s, which the
	// bundled styles center.
	assert!((number_x("numbering=\"1.\"") - center).abs() < 0.01);
}

#[test]
fn a_wide_numbering_format_widens_the_marker_column() {
	// The reserve is in logical pixels, so a large reader size is exactly when
	// a fixed column would let a number run into its item text.
	let layout = |numbering: &str| {
		let source: String = (1..=8).map(|n| format!("{n}. item\n")).collect();
		LayoutEngine::new()
			.layout(
				&markview_commonmark::parse(source.as_str()),
				&LayoutOptions {
					width: 400.0,
					font_size: 30.0,
					stylesheet: ordered_sheet(&format!(
						"numbering=\"{numbering}\""
					)),
					..Default::default()
				},
			)
			.flattened()
	};
	let text_x = |snapshot: &LayoutSnapshot| {
		snapshot.blocks[0].layout.text[1].clusters.at(0).rect.x
	};
	let decimal = layout("1.");
	let roman = layout("I.");
	assert!(
		text_x(&roman) > text_x(&decimal),
		"roman numbers need more room: {} vs {}",
		text_x(&decimal),
		text_x(&roman)
	);
	// Every number stays clear of the text that follows it.
	for snapshot in [&decimal, &roman] {
		for pair in snapshot.blocks[0].layout.text.chunks(2) {
			let (label, text) =
				(pair[0].clusters.at(0).rect, pair[1].clusters.at(0).rect);
			assert!(
				label.x + label.w <= text.x + 0.01,
				"the number {label:?} overlaps the text {text:?}"
			);
		}
	}
}

#[test]
fn a_huge_list_start_cannot_expand_a_symbolic_numbering() {
	// `999999999.` is a valid list start and `*` repeats a symbol every six
	// items, so the marker falls back to decimal instead of building a label
	// hundreds of megabytes long.
	let snapshot = LayoutEngine::new().layout(
		&markview_commonmark::parse("999999999. item\n"),
		&LayoutOptions {
			width: 400.0,
			stylesheet: ordered_sheet("numbering=\"*\""),
			..Default::default()
		},
	);
	assert_eq!(
		snapshot.extract_text(snapshot.select_all(1).unwrap(), 1),
		"999999999 item"
	);
}

#[test]
fn benchmark_corpus_needs_no_emergency_greedy_fallback() {
	let mut e = LayoutEngine::new();
	for source in [
		include_str!("../../../../tests/fixtures/ordinary-10k.md"),
		include_str!("../../../../tests/fixtures/math-10k.md"),
	] {
		assert_eq!(source.len(), 10240);
		let d = markview_commonmark::parse(source);
		for width in [350.0, 760.0] {
			let s = e.layout(
				&d,
				&LayoutOptions {
					width,
					..Default::default()
				},
			);
			assert_eq!(s.math_errors, 0);
			assert_eq!(s.degraded, 0);
			assert!(s.blocks.iter().all(|b| b.layout.overflow.is_empty()));
		}
	}
}

#[test]
fn inline_code_chip_covers_justified_spaces() {
	// A stretched space inside inline code must not leave a hole in its chip.
	let doc = markview_commonmark::parse(
		"如果你在推送前执行了 **`git fetch`**，你的检查就会通过。\n",
	);
	for width in [430.0, 450.0, 470.0] {
		let opts = LayoutOptions {
			width,
			..Default::default()
		};
		let snapshot = LayoutEngine::new().layout(&doc, &opts);
		let block = &snapshot.blocks[0].layout;
		let mut chips: Vec<(f32, f32, f32)> = block
			.draws
			.iter()
			.filter_map(|d| match d {
				crate::scene::Draw::Rect(
					rect,
					crate::scene::Paint::Cascade(
						_,
						crate::style::ColorField::Background,
					),
				) => Some((rect.y, rect.x, rect.w)),
				_ => None,
			})
			.collect();
		assert!(!chips.is_empty(), "width={width}: {chips:?}");
		// The run's clusters share one chip, so the stretched space between its
		// two words is covered rather than left as a hole.
		let node = &block.text[0];
		let start = node.text.find("git fetch").expect("the code text");
		let code = start..start + "git fetch".len();
		let first = node
			.clusters
			.iter()
			.find(|c| c.range.start == code.start)
			.unwrap_or_else(|| panic!("width={width}: no cluster at {start}"));
		let last = node
			.clusters
			.iter()
			.rfind(|c| code.contains(&c.range.start))
			.unwrap_or_else(|| panic!("width={width}: no code clusters"));
		let chip = match &block.draws.at(first.command) {
			crate::scene::Draw::Rect(rect, _) => *rect,
			other => panic!("width={width}: expected a chip, found {other:?}"),
		};
		let covered = last.rect.x + last.rect.w - first.rect.x;
		assert!(
			chip.w >= covered - 0.01,
			"width={width}: chip {chip:?} leaves the run uncovered ({covered})"
		);
		chips.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
		for pair in chips.windows(2) {
			let (y0, x0, w0) = pair[0];
			let (y1, x1, _) = pair[1];
			if (y0 - y1).abs() < 0.01 {
				assert!(
					(x1 - (x0 + w0)).abs() < 0.01,
					"width={width}: chip seam at {x0}+{w0}"
				);
			}
		}
	}
}

#[test]
fn a_highlight_mark_paints_a_background_only_in_the_dialect() {
	let laid_out = |dialect: markview_commonmark::Dialect| {
		let doc = markview_commonmark::parse_with("a ==marked== b\n", dialect);
		LayoutEngine::new().layout(&doc, &LayoutOptions::default())
	};
	let backgrounds = |snapshot: crate::scene::LayoutSnapshot| {
		snapshot.blocks[0]
			.layout
			.draws
			.iter()
			.filter_map(|d| match d {
				Draw::Rect(_, paint) => Some(paint),
				_ => None,
			})
			.collect::<Vec<_>>()
	};
	// Off, `==` is literal text and the plain paragraph paints no box at all.
	assert!(
		backgrounds(laid_out(markview_commonmark::Dialect::default()))
			.is_empty()
	);
	// On, the marked run paints the sheet's highlighter background.
	let on = backgrounds(laid_out(markview_commonmark::Dialect {
		highlight_marks: true,
		..Default::default()
	}));
	let sheet = &LayoutOptions::default().stylesheet;
	let amber = document::Color(0xE9BA4566).rgba();
	assert!(
		on.iter().any(|paint| sheet.paint(*paint) == amber),
		"{on:?}"
	);
	// One translucent amber serves both polarities of theme, so neither
	// bundled sheet replaces it.
	for dark in [false, true] {
		assert_eq!(
			crate::style::Stylesheet::bundled(dark)
				.rule(Condition::Mark)
				.background,
			Some(document::Color(0xE9BA4566))
		);
	}
}

#[test]
fn an_inline_code_chip_pads_its_text_and_pushes_its_neighbours() {
	// `padding` on `code` insets the run's glyphs inside a wider chip, moves
	// the text after the chip along with it, and makes the chip taller, so a
	// code run beside CJK no longer reads cramped.
	let layout = |padding: &str| -> (Rect, Rect, f32, f32, Rect) {
		let mut sheet = (*crate::style::Stylesheet::bundled(false)).clone();
		sheet.merge(&crate::style::Stylesheet::parse(padding).unwrap());
		let doc = markview_commonmark::parse("x `code` y\n");
		let snapshot = LayoutEngine::new().layout(
			&doc,
			&LayoutOptions {
				width: 2000.0,
				stylesheet: Arc::new(sheet),
				..Default::default()
			},
		);
		let block = &snapshot.blocks[0].layout;
		let node = &block.text[0];
		let cluster = |start: usize| {
			node.clusters
				.iter()
				.find(|c| c.range.start == start)
				.unwrap_or_else(|| panic!("no cluster at {start}"))
		};
		let first = cluster(2);
		// The chip is pushed just before the glyphs of the code's first cluster.
		let chip = match &block.draws.at(first.command) {
			Draw::Rect(rect, _) => *rect,
			other => panic!("expected the chip, found {other:?}"),
		};
		let glyph = match &block.draws.at(first.command + 1) {
			Draw::Glyph(glyph) => glyph.x,
			other => panic!("expected a glyph, found {other:?}"),
		};
		(first.rect, cluster(5).rect, glyph, cluster(7).rect.x, chip)
	};

	// The bundled styles pad the chip, so the baseline zeroes it again.
	let bare = layout(
		"format_version=4\nversion=1\n[[rule]]\nwhen=['code']\npadding=[0.0,0.0,0.0,0.0]",
	);
	let (first, last, glyph, after, chip) = layout(
		"format_version=4\nversion=1\n[[rule]]\nwhen=['code']\npadding=[0.1,0.3,0.1,0.3]",
	);
	let side = 0.3 * 18.0;
	// The chip keeps its left edge, widens by one side's padding, insets its
	// glyphs, and carries the following space and word along with it. It covers
	// the whole run, so a later cluster's box is inside the same rectangle.
	assert!((chip.x - first.x).abs() < 0.01, "{chip:?} {first:?}");
	assert!(
		chip.w >= last.x + last.w - first.x - 0.01,
		"{chip:?} {first:?} {last:?}"
	);
	assert!(
		(first.w - (bare.0.w + side)).abs() < 0.01,
		"{first:?} {:?} side={side}",
		bare.0
	);
	assert!(
		(last.w - (bare.1.w + side)).abs() < 0.01,
		"{last:?} {:?}",
		bare.1
	);
	assert!(
		(glyph - (bare.2 + side)).abs() < 0.01,
		"{glyph} {} {side}",
		bare.2
	);
	assert!(
		(after - (bare.3 + 2.0 * side)).abs() < 0.01,
		"{after} {} {side}",
		bare.3
	);
	// Both vertical sides pad the chip without changing the line height.
	assert!(
		(chip.h - (bare.4.h + 2.0 * 0.1 * 18.0)).abs() < 0.01,
		"{chip:?} {:?}",
		bare.4
	);
}

/// The drawn clusters of the first block, grouped into lines by their vertical
/// position and ordered left to right.
fn drawn_lines(snapshot: &LayoutSnapshot) -> Vec<Vec<(String, Rect)>> {
	let mut rows: Vec<Vec<(String, Rect)>> = Vec::new();
	for node in &snapshot.blocks[0].layout.text {
		for cluster in &node.clusters {
			let text = node.text[cluster.range.clone()].to_string();
			let row = rows.iter_mut().find(|row| {
				row.first()
					.is_some_and(|(_, r)| (r.y - cluster.rect.y).abs() < 0.5)
			});
			match row {
				Some(row) => row.push((text, cluster.rect)),
				None => rows.push(vec![(text, cluster.rect)]),
			}
		}
	}
	for row in &mut rows {
		row.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
	}
	rows
}

/// The distinct syntax colors of each code line, in source order.
fn code_line_colors(snapshot: &LayoutSnapshot) -> Vec<Vec<u32>> {
	let mut rows: Vec<(f32, Vec<u32>)> = Vec::new();
	for draw in &snapshot.blocks[0].layout.draws {
		let Draw::Glyph(glyph) = draw else {
			continue;
		};
		let Paint::Color(color) = glyph.paint else {
			continue;
		};
		match rows.iter_mut().find(|(y, _)| (y - glyph.y).abs() < 0.5) {
			Some((_, colors)) => colors.push(color.0),
			None => rows.push((glyph.y, vec![color.0])),
		}
	}
	rows.into_iter()
		.map(|(_, mut colors)| {
			colors.sort_unstable();
			colors.dedup();
			colors
		})
		.collect()
}

#[test]
fn a_codeblock_theme_override_recolors_and_clearing_it_follows_mvss_again() {
	let doc = markview_commonmark::parse(
		"```rust\nfn main() { let value = 42; }\n```\n",
	);
	let base = LayoutOptions::default();
	let mut engine = LayoutEngine::new();
	// A fast worker can finish before the layout pass polls for colors.
	let mut colors = |options: &LayoutOptions| {
		let mut snapshot = engine.layout(&doc, options);
		if engine.wait_highlights() {
			snapshot = engine.layout(&doc, options);
		}
		code_line_colors(&snapshot)
	};
	let mvss = colors(&base);
	let ocean = colors(&LayoutOptions {
		codeblock_theme_override: Some("base16-ocean.dark".into()),
		..base.clone()
	});
	let plain = colors(&LayoutOptions {
		codeblock_theme_override: Some("none".into()),
		..base.clone()
	});
	assert!(mvss[0].len() > 1);
	assert!(ocean[0].len() > 1);
	assert_ne!(ocean, mvss);
	assert!(plain.iter().all(|line| line.len() <= 1));
	assert_eq!(colors(&base), mvss);
}

#[test]
fn a_code_comment_does_not_color_the_lines_after_it() {
	// `syntect` pops a comment scope at the line terminator, so handing it a
	// bare line leaks that comment into every following line of the block.
	let doc = markview_commonmark::parse(
		"```python\nalpha = 1\n# a note\nbeta = 2\n```\n",
	);
	let opts = LayoutOptions::default();
	let mut engine = LayoutEngine::new();
	engine.layout(&doc, &opts);
	assert!(engine.wait_highlights(), "highlight jobs must report");
	let lines = code_line_colors(&engine.layout(&doc, &opts));
	assert_eq!(lines.len(), 3, "one entry per code line: {lines:?}");
	assert_eq!(
		lines[2], lines[0],
		"the line after a comment lost its colors: {lines:?}"
	);
}

#[test]
fn cjk_punctuation_gives_back_its_blank_half_at_a_line_edge() {
	// The full stop closes a wrapped line and the paragraph, and also appears
	// mid-line, so the two can be compared directly.
	// One line, so the first full stop sits inside it and the second one closes
	// it, and the two can be compared directly.
	let source = "甲。乙丙丁戊。\n";
	let doc = markview_commonmark::parse(source);
	let opts = LayoutOptions {
		width: 400.0,
		justify: false,
		..Default::default()
	};
	let snapshot = LayoutEngine::new().layout(&doc, &opts);
	let rows = drawn_lines(&snapshot);
	let mut edge = Vec::new();
	let mut middle = Vec::new();
	for row in &rows {
		for (i, (text, rect)) in row.iter().enumerate() {
			if text == "。" {
				if i + 1 == row.len() {
					edge.push(rect.w);
				} else {
					middle.push(rect.w);
				}
			}
		}
	}
	assert_eq!(rows.len(), 1, "{rows:?}");
	assert_eq!(edge.len(), 1, "{rows:?}");
	assert_eq!(middle.len(), 1, "{rows:?}");
	assert!(
		(edge[0] * 2.0 - middle[0]).abs() < 0.01,
		"edge {} against the full {}",
		edge[0],
		middle[0]
	);
}

#[test]
fn han_next_to_latin_gains_a_quarter_em() {
	let size = 18.0;
	let doc = markview_commonmark::parse("汉字abc汉字\n");
	let opts = LayoutOptions {
		width: 400.0,
		font_size: size,
		justify: false,
		..Default::default()
	};
	let snapshot = LayoutEngine::new().layout(&doc, &opts);
	let rows = drawn_lines(&snapshot);
	let line: &Vec<(String, f32)> = &rows[0]
		.iter()
		.map(|(text, rect)| (text.clone(), rect.w))
		.collect();
	let text: String = line.iter().map(|(t, _)| t.as_str()).collect();
	assert_eq!(text, "汉字abc汉字");
	let plain = line[0].1;
	let gap = size * 0.25;
	// Only the two clusters that face a Latin letter widen.
	assert!((line[1].1 - plain - gap).abs() < 0.01, "{line:?}");
	assert!((line[5].1 - plain - gap).abs() < 0.01, "{line:?}");
	assert!((line[6].1 - plain).abs() < 0.01, "{line:?}");
}

#[test]
fn halfwidth_brackets_gain_mixed_gaps_only_on_their_outer_sides() {
	type ExpectedGap<'a> = (&'a str, (f32, f32));
	let size = 18.0;
	let gap = size * 0.25;
	let cases: &[(&str, &[ExpectedGap<'_>])] = &[
		(
			"浓度(mg/L)增大\n",
			&[("度", (0.0, gap)), ("增", (gap, 0.0))],
		),
		(
			"参考文献[12]和附录[甲]\n",
			&[("献", (0.0, gap)), ("和", (gap, 0.0)), ("录", (0.0, gap))],
		),
		("第(一)章\n", &[("第", (0.0, gap)), ("章", (gap, 0.0))]),
		(
			"调用f(x)获取数组[i]值\n",
			&[
				("用", (0.0, gap)),
				("获", (gap, 0.0)),
				("组", (0.0, gap)),
				("值", (gap, 0.0)),
			],
		),
		("呼(あ)と\n", &[("呼", (0.0, gap)), ("と", (gap, 0.0))]),
		("考[甲]和\n", &[("考", (0.0, gap)), ("和", (gap, 0.0))]),
		(
			"測試(内容)結束\n",
			&[("試", (0.0, gap)), ("結", (gap, 0.0))],
		),
	];
	for (source, expected) in cases {
		let doc = markview_commonmark::parse(*source);
		let snapshot = LayoutEngine::new().layout(
			&doc,
			&LayoutOptions {
				width: 4000.0,
				font_size: size,
				justify: false,
				..Default::default()
			},
		);
		let node = &snapshot.blocks[0].layout.text[0];
		let actual: Vec<(String, (f32, f32))> = node
			.clusters
			.iter()
			.filter(|c| c.mixed_spacing.0 != 0.0 || c.mixed_spacing.1 != 0.0)
			.map(|c| (node.text[c.range.clone()].to_string(), c.mixed_spacing))
			.collect();
		assert_eq!(actual.len(), expected.len(), "{source}: {actual:?}");
		for ((text, spacing), (want_text, want_spacing)) in
			actual.iter().zip(*expected)
		{
			assert_eq!(text, want_text, "{source}: {actual:?}");
			assert!(
				(spacing.0 - want_spacing.0).abs() < 0.01
					&& (spacing.1 - want_spacing.1).abs() < 0.01,
				"{source}: {actual:?}"
			);
		}
	}
}

#[test]
fn halfwidth_bracket_gaps_respect_typographic_exclusions() {
	let size = 18.0;
	let gaps = |source: &str| {
		let doc = markview_commonmark::parse(source);
		let snapshot = LayoutEngine::new().layout(
			&doc,
			&LayoutOptions {
				width: 4000.0,
				font_size: size,
				justify: false,
				..Default::default()
			},
		);
		let node = &snapshot.blocks[0].layout.text[0];
		node.clusters
			.iter()
			.filter(|c| c.mixed_spacing.0 != 0.0 || c.mixed_spacing.1 != 0.0)
			.map(|c| (node.text[c.range.clone()].to_string(), c.mixed_spacing))
			.collect::<Vec<_>>()
	};
	for source in [
		"中（甲）文\n",
		"f(x)[i]\n",
		"中 (甲) 文\n",
		"`中(甲)`\n",
		"中$(x)$文\n",
	] {
		assert!(gaps(source).is_empty(), "{source}: {:?}", gaps(source));
	}

	let ofm = markview_commonmark::Dialect {
		ofm: true,
		..Default::default()
	};
	for source in [
		"中<sup>(a)</sup>\n",
		"中<sub>[a]</sub>\n",
		"<sup>中</sup>(a)\n",
		"<sub>中</sub>[a]\n",
	] {
		let doc = markview_commonmark::parse_with(source, ofm);
		let snapshot = LayoutEngine::new().layout(
			&doc,
			&LayoutOptions {
				width: 4000.0,
				font_size: size,
				justify: false,
				..Default::default()
			},
		);
		let node = &snapshot.blocks[0].layout.text[0];
		assert!(
			node.clusters.iter().all(|c| c.mixed_spacing == (0.0, 0.0)),
			"{source}: {:?}",
			node.clusters
				.iter()
				.map(|c| (
					c.mixed_spacing,
					node.text[c.range.clone()].to_string()
				))
				.collect::<Vec<_>>()
		);
	}

	let note = markview_commonmark::parse("文[^注]\n\n[^注]: 注释\n");
	let snapshot = LayoutEngine::new().layout(
		&note,
		&LayoutOptions {
			width: 4000.0,
			font_size: size,
			justify: false,
			..Default::default()
		},
	);
	let node = &snapshot.blocks[0].layout.text[0];
	assert!(
		node.clusters.iter().all(|c| c.mixed_spacing == (0.0, 0.0)),
		"{:?}",
		node.clusters
			.iter()
			.map(|c| (c.mixed_spacing, node.text[c.range.clone()].to_string()))
			.collect::<Vec<_>>()
	);

	// Existing inline-code outer spacing already covers a code bracket beside
	// Han, so the bracket rule must not add a second quarter em.
	let han_width = |source: &str| {
		let doc = markview_commonmark::parse(source);
		let snapshot = LayoutEngine::new().layout(
			&doc,
			&LayoutOptions {
				width: 4000.0,
				font_size: size,
				justify: false,
				..Default::default()
			},
		);
		let node = &snapshot.blocks[0].layout.text[0];
		node.clusters
			.iter()
			.find(|c| &node.text[c.range.clone()] == "中")
			.unwrap()
			.rect
			.w
	};
	let (bracket, code) = (han_width("中(甲)\n"), han_width("中`(甲)`\n"));
	assert!((bracket - code).abs() < 0.01, "{bracket} versus {code}");
}

#[test]
fn halfwidth_bracket_gaps_compress_and_drop_at_line_breaks() {
	let size = 18.0;
	let gap = size * 0.25;
	let wide = lines_of("中(甲)\n", 4000.0, false);
	let total = right_of(&wide[0]);
	let plain = wide[0][0].1.w - gap;
	let doc = markview_commonmark::parse("中(甲)\n");
	let snapshot = LayoutEngine::new().layout(
		&doc,
		&LayoutOptions {
			width: total - gap * 0.5,
			font_size: size,
			justify: true,
			justification: crate::JustificationLimits {
				tracking_min: 0.0,
				tracking_max: 0.0,
				..Default::default()
			},
			..Default::default()
		},
	);
	let rows = drawn_lines(&snapshot);
	assert_eq!(rows.len(), 1, "{rows:?}");
	let node = &snapshot.blocks[0].layout.text[0];
	let first = node.clusters.at(0);
	assert!(
		(first.mixed_spacing.1 - gap * 0.5).abs() < 0.01,
		"{:?}",
		first.mixed_spacing
	);
	assert!(
		(first.rect.w - (plain + gap * 0.5)).abs() < 0.01,
		"{} against {}",
		first.rect.w,
		plain + gap * 0.5
	);

	let wide = lines_of("甲)乙\n", 4000.0, false);
	let width = wide[0][0].1.w + wide[0][1].1.w + 0.1;
	let doc = markview_commonmark::parse("甲)乙\n");
	let snapshot = LayoutEngine::new().layout(
		&doc,
		&LayoutOptions {
			width,
			font_size: size,
			justify: false,
			..Default::default()
		},
	);
	let rows = drawn_lines(&snapshot);
	assert_eq!(rows.len(), 2, "{rows:?}");
	assert_eq!(rows[0].last().unwrap().0, ")");
	assert_eq!(rows[1][0].0, "乙");
	let node = &snapshot.blocks[0].layout.text[0];
	let last = node.clusters.last().unwrap();
	assert_eq!(last.mixed_spacing, (0.0, 0.0));
	assert!((last.rect.w - wide[0][2].1.w + gap).abs() < 0.01);

	let doc = markview_commonmark::parse("中(甲)\n");
	let snapshot = LayoutEngine::new().layout(
		&doc,
		&LayoutOptions {
			width: total - gap * 0.5,
			font_size: size,
			justify: false,
			..Default::default()
		},
	);
	let rows = drawn_lines(&snapshot);
	assert_eq!(rows.len(), 2, "{rows:?}");
	assert_eq!(rows[0].last().unwrap().0, "中");
	assert_eq!(rows[1][0].0, "(");
	let node = &snapshot.blocks[0].layout.text[0];
	let first = node.clusters.at(0);
	assert_eq!(first.mixed_spacing, (0.0, 0.0));
	assert!((first.rect.w - plain).abs() < 0.01);
}

#[test]
fn a_justified_cjk_line_reaches_the_measure() {
	let doc = markview_commonmark::parse(
		"这是一段用于测试中文排版效果的文字，它应当填满整行并且每个字之间的\
		间距都保持均匀，标点也应当正确处理。\n",
	);
	let width = 300.0;
	let opts = LayoutOptions {
		width,
		..Default::default()
	};
	let snapshot = LayoutEngine::new().layout(&doc, &opts);
	let rows = drawn_lines(&snapshot);
	assert!(rows.len() > 2, "{rows:?}");
	// Only the paragraph's last line is allowed to fall short.
	for row in &rows[..rows.len() - 1] {
		let (_, last) = row.last().unwrap();
		let right = last.x + last.w;
		assert!((right - width).abs() < 1.0, "{right} in {row:?}");
	}
	assert!(snapshot.blocks[0].layout.overflow.is_empty());
}

#[test]
fn a_line_opening_punctuation_hangs_left() {
	let doc = markview_commonmark::parse(
		"（中文）测试行首右对齐标点的悬挂效果，再补一些字凑长度让它换行。\n",
	);
	let opts = LayoutOptions {
		width: 200.0,
		..Default::default()
	};
	let snapshot = LayoutEngine::new().layout(&doc, &opts);
	let block = &snapshot.blocks[0].layout;
	let hang = block.draws.iter().find_map(|draw| match draw {
		crate::scene::Draw::Glyph(g) if g.x < -0.01 => Some(g.x),
		_ => None,
	});
	assert!(hang.is_some_and(|x| x < -1.0), "nothing hangs: {hang:?}");
	assert!(block.overflow.is_empty());
}

#[test]
fn compression_moves_the_ink_with_the_blank_it_spends() {
	// A left-side blank — the quarter em before a Han character after Latin, or
	// the blank left half of an opening bracket — has to leave with the glyph
	// when the line is compressed. Shortening only the advance would drag the
	// following character under the box that was just emptied.
	for text in ["abc汉字\n", "abc（中\n"] {
		let wide = lines_of(text, 4000.0, false);
		let total = right_of(&wide[0]);
		let tight = |row: &[(String, Rect)]| {
			row.iter()
				.position(|(t, _)| t == "汉" || t == "（")
				.unwrap_or_else(|| panic!("{text:?}: {row:?}"))
		};
		let doc = markview_commonmark::parse(text);
		let snapshot = LayoutEngine::new().layout(
			&doc,
			&LayoutOptions {
				width: total - 1.0,
				font_size: 18.0,
				..Default::default()
			},
		);
		let rows = drawn_lines(&snapshot);
		assert_eq!(rows.len(), 1, "{text:?}: {rows:?}");
		let glyphs: Vec<f32> = snapshot.blocks[0]
			.layout
			.draws
			.iter()
			.filter_map(|draw| match draw {
				crate::scene::Draw::Glyph(g) => Some(g.x),
				_ => None,
			})
			.collect();
		// Every cluster holds one glyph, drawn left to right.
		assert_eq!(rows[0].len(), glyphs.len(), "{text:?}");
		let at = tight(&rows[0]);
		let (_, rect) = &rows[0][at];
		// The mark fills its em box from the pen to the right edge, so the box
		// must end by the time the next cluster starts.
		assert!(
			glyphs[at] + 18.0 <= rect.x + rect.w + 0.01,
			"{text:?}: the box runs into what follows: {} against {}",
			glyphs[at] + 18.0,
			rect.x + rect.w
		);
		// The blank really was spent, not just nudged.
		let uncompressed = wide[0][tight(&wide[0])].1.w;
		assert!(
			rect.w < uncompressed - 0.1,
			"{text:?}: {rect:?} was not compressed from {uncompressed}"
		);
	}
}

/// Lay out one paragraph and return its drawn lines.
fn lines_of(
	source: &str,
	width: f32,
	justify: bool,
) -> Vec<Vec<(String, Rect)>> {
	let doc = markview_commonmark::parse(source);
	let opts = LayoutOptions {
		width,
		justify,
		..Default::default()
	};
	drawn_lines(&LayoutEngine::new().layout(&doc, &opts))
}

/// The widths of the first line, in order.
fn widths_of(source: &str, width: f32, justify: bool) -> Vec<f32> {
	lines_of(source, width, justify)[0]
		.iter()
		.map(|(_, rect)| rect.w)
		.collect()
}

/// The right edge of a line.
fn right_of(line: &[(String, Rect)]) -> f32 {
	let (_, rect) = line.last().unwrap();
	rect.x + rect.w
}

// The cases below are borrowed from Typst's inline layout suite, where each one
// is a reference image. Here each asserts a geometric invariant instead, so it
// holds whatever font the machine happens to provide.

#[test]
fn typst_cjk_latin_spacing_covers_digits_and_skips_punctuation() {
	// `tests/suite/layout/inline/cjk.typ`, `text-cjk-latin-spacing`: the gap
	// separates Han from Latin letters and digits, and never from CJK
	// punctuation.
	let gap = LayoutOptions::default().font_size * 0.25;
	let plain = widths_of("中中\n", 4000.0, false)[0];
	let digit = widths_of("中1\n", 4000.0, false)[0];
	let comma = widths_of("中，\n", 4000.0, false)[0];
	assert!((digit - plain - gap).abs() < 0.01, "{plain} {digit}");
	assert!((comma - plain).abs() < 0.01, "{plain} {comma}");

	// `中12文1中，文`: the Han inside the digits faces one on each side.
	let line = widths_of("中12文1中，文\n", 4000.0, false);
	assert_eq!(line.len(), 8, "{line:?}");
	let last = line[7];
	assert!((line[0] - line[5]).abs() < 0.01, "{line:?}");
	assert!((line[3] - last - 2.0 * gap).abs() < 0.01, "{line:?}");
	assert!((line[5] - last - gap).abs() < 0.01, "{line:?}");
}

#[test]
fn typst_cjk_latin_spacing_stops_at_a_line_break() {
	// `cjk.typ`, `issue-2538-cjk-latin-spacing-before-linebreak`: a break
	// between the two scripts drops the gap, so neither line gains a stray
	// quarter em at its edge.
	let gap = LayoutOptions::default().font_size * 0.25;
	let base = widths_of("甲国\n", 4000.0, false)[1];
	// Two trailing spaces are a Markdown hard break.
	let rows = lines_of("甲国  \nT国\n", 400.0, false);
	assert_eq!(rows.len(), 2, "{rows:?}");
	assert!((rows[0][1].1.w - base).abs() < 0.01, "{rows:?}");
	assert!((rows[1][1].1.w - base - gap).abs() < 0.01, "{rows:?}");
}

#[test]
fn typst_adjacent_closing_marks_hug_the_line_edges() {
	// `cjk.typ`, `cjk-punctuation-adjustment-2`: a mark that carries its ink on
	// one side gives back the blank half at a line edge, and only there.
	let padded = widths_of("中《书名〈章节〉》中\n", 4000.0, false);
	let bare = widths_of("《书名〈章节〉》\n", 4000.0, false);
	assert_eq!(bare.len(), 8, "{bare:?}");
	assert_eq!(padded.len(), 10, "{padded:?}");
	assert!(
		(bare[0] * 2.0 - padded[1]).abs() < 0.01,
		"{bare:?} {padded:?}"
	);
	assert!(
		(bare[7] * 2.0 - padded[8]).abs() < 0.01,
		"{bare:?} {padded:?}"
	);
	assert!((bare[3] - padded[4]).abs() < 0.01, "{bare:?} {padded:?}");
	assert!((bare[6] - padded[7]).abs() < 0.01, "{bare:?} {padded:?}");
}

#[test]
fn typst_punctuation_shrinkability_makes_a_line_fit() {
	// `justify.typ`, `justify-punctuation-adjustment`: a run of closing marks
	// can tighten enough to keep a line that would otherwise break earlier.
	let natural = widths_of("中，，，文\n", 4000.0, false);
	let (han, mark) = (natural[0], natural[1]);
	// Just short of the four opening clusters, past what the trailing mark's own
	// half can give back.
	let target = han + 3.0 * mark - 0.9 * mark;
	let rows = lines_of("中，，，文\n", target, true);
	assert_eq!(rows.len(), 2, "{rows:?}");
	assert_eq!(rows[0].len(), 4, "{rows:?}");
	assert!((right_of(&rows[0]) - target).abs() < 0.5, "{rows:?}");
	assert!(rows[0][1].1.w < mark, "nothing compressed: {rows:?}");
}

#[test]
fn typst_a_hard_break_line_is_not_justified() {
	// `justify.typ`, `justify-manual-linebreak`: a line that ends on a hard
	// break keeps its natural width, and is not stretched to the measure.
	let width = 100.0;
	let hard = lines_of("A B C  \nD E F  \nG\n", width, true);
	assert_eq!(hard.len(), 3, "{hard:?}");
	// The same words without hard breaks wrap, and the full line does fill.
	let free = lines_of("A B C D E F G\n", width, true);
	assert!(free.len() > 1, "{free:?}");
	let justified = right_of(&free[0]);
	assert!((justified - width).abs() < 1.0, "{free:?}");
	for row in &hard[..2] {
		assert!(right_of(row) < justified - 20.0, "{row:?}");
	}
}

#[test]
fn typst_cjk_gaps_are_stretched_evenly() {
	// `justify.typ`, `issue-6062-justify-cjk-latin-spacing`: an underfull line
	// is closed by sharing the slack, so every CJK cluster that shares ends up
	// with the same advance rather than one gap taking it all.
	let width = 130.0;
	let rows = lines_of("ああああああああああああ\n", width, true);
	assert!(rows.len() > 1, "{rows:?}");
	for row in &rows[..rows.len() - 1] {
		assert!((right_of(row) - width).abs() < 1.0, "{row:?}");
		let shared: Vec<f32> = row[..row.len() - 1]
			.iter()
			.map(|(_, rect)| rect.w)
			.collect();
		let first = shared[0];
		for advance in &shared {
			assert!((advance - first).abs() < 0.01, "{row:?}");
		}
	}

	// The same holds for the mixed line of the issue once the quarter em that
	// separates a kana from a Latin letter is set aside, so the gap is stretched
	// together with the text around it rather than on its own.
	let gap = LayoutOptions::default().font_size * 0.25;
	let rows = lines_of("ああaa aaああ ああaa aaああ\n", 150.0, true);
	assert!(rows.len() > 1, "{rows:?}");
	for row in &rows[..rows.len() - 1] {
		let texts: Vec<&str> =
			row.iter().map(|(text, _)| text.as_str()).collect();
		let mut base: Option<f32> = None;
		for (i, (text, rect)) in row.iter().enumerate() {
			if i + 1 == row.len()
				|| !text.chars().all(crate::microtype::is_han_kana)
			{
				continue;
			}
			let word_spaced = |t: Option<&str>| {
				t.and_then(|t| t.chars().next())
					.is_some_and(crate::microtype::is_word_spaced)
			};
			let facing = word_spaced(i.checked_sub(1).map(|i| texts[i])) as u8
				+ word_spaced(texts.get(i + 1).copied()) as u8;
			let advance = rect.w - gap * facing as f32;
			match base {
				Some(base) => assert!((advance - base).abs() < 0.01, "{row:?}"),
				None => base = Some(advance),
			}
		}
	}
}

#[test]
fn typst_chinese_prose_justifies_by_sharing_the_slack_evenly() {
	// `justify.typ`, `justify-chinese`. Real prose from Wikipedia, including
	// enumeration commas and a closing full stop.
	let width = 240.0;
	let source = "中文维基百科使用汉字书写，汉字是汉族或华人的共同文字，是中国大陆、\
		新加坡、马来西亚、台湾、香港、澳门的唯一官方文字或官方文字之一。\n";
	let rows = lines_of(source, width, true);
	assert!(rows.len() > 2, "{rows:?}");
	for row in &rows[..rows.len() - 1] {
		assert!((right_of(row) - width).abs() < 1.0, "{row:?}");
		assert!(row[0].1.x.abs() < 0.01, "leading space: {row:?}");
		// Every Han inside the line is set to the same measure; the cluster that
		// closes the line carries no share.
		let han: Vec<f32> = row[..row.len() - 1]
			.iter()
			.filter(|(text, _)| text.chars().all(crate::microtype::is_han_kana))
			.map(|(_, rect)| rect.w)
			.collect();
		if let Some(first) = han.first() {
			for advance in &han {
				assert!((advance - first).abs() < 0.01, "{row:?}");
			}
		}
	}
}

#[test]
fn typst_japanese_prose_justifies_without_overflow() {
	// `justify.typ`, `justify-japanese`. Japanese mixes scripts inside a line,
	// so Typst settles for "at least a bit sensible" here and so does this.
	let width = 240.0;
	let source = "ウィキペディア（英: Wikipedia）は、世界中のボランティアの共同作業に\
		よって執筆及び作成されるフリーの多言語インターネット百科事典である。\n";
	let doc = markview_commonmark::parse(source);
	let opts = LayoutOptions {
		width,
		..Default::default()
	};
	let snapshot = LayoutEngine::new().layout(&doc, &opts);
	assert_eq!(snapshot.degraded, 0);
	assert!(snapshot.blocks.iter().all(|b| b.layout.overflow.is_empty()));
	let rows = drawn_lines(&snapshot);
	assert!(rows.len() > 2, "{rows:?}");
	for row in &rows[..rows.len() - 1] {
		// A justified line reaches the measure, though a closing mark may hang
		// past it by part of its own advance.
		let right = right_of(row);
		let mark = row.last().unwrap().1.w;
		assert!(
			right >= width - 1.0 && right <= width + mark,
			"{right} in {row:?}"
		);
		assert!(row[0].1.x.abs() < 0.01, "leading space: {row:?}");
	}
}

#[test]
fn typst_hyphenation_can_be_turned_off_for_a_passage() {
	// `hyphenate.typ`, `hyphenate-off-temporarily` and `hyphenate-punctuation`:
	// a word is handed to the hyphenator as a word, and a passage that should
	// not hyphenate — inline code or a link — is left whole. Typst reads the
	// same behaviour off a reference image; here the hyphenation points are read
	// straight out of the measured units.
	let points = |styled: Option<(TextStyle, Option<Link>)>| {
		let mut e = LayoutEngine::new();
		let mut out = BlockLayout::default();
		let (style, link) = styled.unwrap_or_default();
		let rich = vec![
			Inline {
				link,
				kind: InlineKind::Text("networks".into()),
				style,
			},
			Inline {
				link: None,
				kind: InlineKind::Text(" networks,".into()),
				style: TextStyle::default(),
			},
		];
		let images = Default::default();
		let mut context = BlockContext {
			nested: None,
			cancelled: &|| false,
			fields: Default::default(),
			shaper: &mut e.shaper,
			math: &mut e.math,
			images: &images,
			highlight_cache: e.highlights.results(),
			marker_depth: 0,
			enum_depth: 0,
			footnote_column: 1,
			table_depth: 0,
		};
		let p = context.prepare(&rich, 18.0, &mut out);
		let units =
			context.units(&p, 18.0, false, true, 760.0, Default::default());
		let mut points = Vec::new();
		for unit in &units {
			if unit.after.is_some_and(|b| b.hyphen_width > 0.0) {
				points.push(unit.source.end);
			}
		}
		(p.text.clone(), points)
	};

	// A plain word hyphenates, and only ever between two letters.
	let (text, plain) = points(None);
	assert!(!plain.is_empty(), "no hyphenation point in {text:?}");
	for end in &plain {
		let before = text[..*end].chars().next_back();
		let after = text[*end..].chars().next();
		assert!(before.is_some_and(|c| c.is_ascii_alphabetic()), "{text:?}");
		assert!(after.is_some_and(|c| c.is_ascii_alphabetic()), "{text:?}");
	}

	// The same word set as a link, or as inline code, keeps its hyphenation.
	for style in [
		(
			TextStyle::default(),
			Some(Link::new(
				"http://example.com",
				markview_document::LinkOccurrenceId::new(1).unwrap(),
			)),
		),
		(
			TextStyle {
				code: true,
				..Default::default()
			},
			None,
		),
	] {
		let (text, styled) = points(Some(style));
		assert!(
			styled.iter().all(|end| *end >= 8),
			"{text:?} hyphenated a styled word: {styled:?}"
		);
		// The plain word after it still hyphenates.
		assert!(styled.iter().any(|end| *end >= 8), "{text:?} {styled:?}");
	}
}

#[test]
fn a_long_inline_code_run_wraps_instead_of_overflowing() {
	// A code run with no spaces is otherwise one unbreakable box, so it would
	// run past the measure and force the block to scroll. Its own break rule
	// lets it wrap at a character instead.
	let doc = markview_commonmark::parse(
		"Take `a_very_long_identifier_without_any_spaces_at_all` here.\n",
	);
	let snapshot = LayoutEngine::new().layout(
		&doc,
		&LayoutOptions {
			width: 320.0,
			..Default::default()
		},
	);
	let block = &snapshot.blocks[0].layout;
	assert_eq!(snapshot.degraded, 0);
	assert!(
		block.overflow.is_empty(),
		"inline code overflowed: {:?}",
		block.overflow
	);
	let rows = drawn_lines(&snapshot);
	assert!(rows.len() > 1, "the code run did not wrap: {rows:?}");
	// A break inside code is not a hyphenation, so no hyphen is drawn.
	assert!(
		rows.iter().flatten().all(|(text, _)| !text.contains('-')),
		"{rows:?}"
	);
}

#[test]
fn inline_code_breaks_for_free_at_word_edges_and_cheaply_inside_a_word() {
	// Every boundary between two code characters is a break, and none draws a
	// hyphen. Word edges — `foo|=|bar()|+|quz(1,|2)` — are where a whole-word
	// selection stops, so they are free; splitting an identifier or a number
	// still costs a little, which keeps a real word space ahead of it.
	let doc = markview_commonmark::parse(
		"Plain `foo=bar()+quz(1,2)` and `code_span`, `baz`) end.\n",
	);
	let rich = match doc.blocks()[0].kind() {
		document::BlockKind::Paragraph(rich) => rich,
		other => panic!("expected a paragraph, found {other:?}"),
	};
	let mut e = LayoutEngine::new();
	let mut out = BlockLayout::default();
	let images = Default::default();
	let mut context = BlockContext {
		nested: None,
		cancelled: &|| false,
		fields: Default::default(),
		shaper: &mut e.shaper,
		math: &mut e.math,
		images: &images,
		highlight_cache: e.highlights.results(),
		marker_depth: 0,
		enum_depth: 0,
		footnote_column: 1,
		table_depth: 0,
	};
	let p = context.prepare(rich, 18.0, &mut out);
	let breaks: Vec<(usize, f64, f32)> = context
		.units(&p, 18.0, false, true, 760.0, Default::default())
		.iter()
		.filter_map(|u| {
			u.after.map(|b| (u.source.end, b.penalty, b.hyphen_width))
		})
		.collect();
	let penalty = |text: &str, start: usize, offset: usize| {
		let end = start + offset;
		let found =
			breaks
				.iter()
				.find(|(at, ..)| *at == end)
				.unwrap_or_else(|| {
					panic!("no break at {text:?}+{offset}: {breaks:?}")
				});
		assert_eq!(found.2, 0.0, "a code break draws no hyphen: {breaks:?}");
		found.1
	};

	let code = "foo=bar()+quz(1,2)";
	let start = p.text.find(code).expect("the code text");
	for offset in 1..code.len() {
		penalty(code, start, offset);
	}
	for offset in [3, 4, 9, 10, 16] {
		assert_eq!(penalty(code, start, offset), 0.0, "free edge in {code:?}");
	}
	for offset in [1, 2, 5, 6, 11, 12] {
		assert_eq!(
			penalty(code, start, offset),
			inline::CODE_BREAK_PENALTY,
			"split inside a word in {code:?}"
		);
	}

	// An identifier has no free edge, so every split of it carries the cost.
	let word = "code_span";
	let start = p.text.find(word).expect("the code text");
	for offset in 1..word.len() {
		assert_eq!(
			penalty(word, start, offset),
			inline::CODE_BREAK_PENALTY,
			"{word:?}"
		);
	}

	// The run's trailing edge is the surrounding text's to decide: a comma or a
	// closing bracket after code keeps the segmenter's prohibition, so it can
	// never be detached onto a line of its own.
	for edge in [word, "baz"] {
		let start = p.text.find(edge).expect("the code text");
		let end = start + edge.len();
		assert!(
			breaks.iter().all(|(at, ..)| *at != end),
			"a break detached {:?}: {breaks:?}",
			&p.text[end..]
		);
	}

	// The plain words keep their ordinary free breaks, and a hyphen still costs
	// more than a code break.
	assert!(
		breaks.iter().any(|(_, penalty, _)| *penalty == 0.0),
		"{breaks:?}"
	);
	assert!(inline::CODE_BREAK_PENALTY < inline::hyphen_penalty(5, 5));
}

#[test]
fn code_never_detaches_following_punctuation() {
	// A code run's trailing edge belongs to the surrounding text, so a comma or
	// a closing bracket after code keeps the segmenter's prohibition and never
	// starts a line, whatever width the column has. Greedy breaking takes the
	// farthest break that fits, so it would detach the mark if one were offered.
	let doc = markview_commonmark::parse(
		"A sentence with `some_identifier`, then `baz`) and more words.\n",
	);
	for greedy in [false, true] {
		for width in (120..=760).step_by(4) {
			let width = width as f32;
			let snapshot = LayoutEngine::new().layout(
				&doc,
				&LayoutOptions {
					width,
					greedy,
					..Default::default()
				},
			);
			for row in drawn_lines(&snapshot) {
				let first =
					row.first().map(|(text, _)| text.as_str()).unwrap_or("");
				assert!(
					!first.starts_with(',') && !first.starts_with(')'),
					"greedy={greedy} width={width}: {row:?}"
				);
			}
		}
	}
}

#[test]
fn typst_curly_quotes_break_like_cjk_brackets() {
	// `inline/cjk.typ` and Typst's custom ICU segmenter: a CJK run must be able
	// to break before an opening curly quote and after a closing one, or a
	// quoted phrase glues the text around it together. The full-width CJK
	// brackets already behave that way, so the two must agree.
	let points = |text: &str| -> Vec<usize> {
		let mut e = LayoutEngine::new();
		let mut out = BlockLayout::default();
		let rich = vec![Inline {
			link: None,
			kind: InlineKind::Text(text.into()),
			style: TextStyle::default(),
		}];
		let images = Default::default();
		let mut context = BlockContext {
			nested: None,
			cancelled: &|| false,
			fields: Default::default(),
			shaper: &mut e.shaper,
			math: &mut e.math,
			images: &images,
			highlight_cache: e.highlights.results(),
			marker_depth: 0,
			enum_depth: 0,
			footnote_column: 1,
			table_depth: 0,
		};
		let p = context.prepare(&rich, 18.0, &mut out);
		context
			.units(&p, 18.0, false, false, 760.0, Default::default())
			.iter()
			.filter(|u| u.after.is_some())
			.map(|u| u.source.end)
			.collect()
	};

	let curly = "中文“引号”测试";
	let bracket = "中文「引号」测试";
	let after = |text: &str, c: char| text.find(c).unwrap();
	let curly_points = points(curly);
	assert!(
		curly_points.contains(&after(curly, '“')),
		"no break before the opening quote: {curly_points:?}"
	);
	assert!(
		curly_points.contains(&(after(curly, '”') + '”'.len_utf8())),
		"no break after the closing quote: {curly_points:?}"
	);
	// The quote still clings to the phrase it belongs to.
	assert!(!curly_points.contains(&(after(curly, '“') + '“'.len_utf8())));
	assert!(!curly_points.contains(&after(curly, '”')));

	// The native brackets reach the same shape from ICU alone, so the override
	// leaves no gap between the two conventions.
	assert_eq!(
		curly_points.len(),
		points(bracket).len(),
		"{curly_points:?}"
	);
}

#[test]
fn a_quote_break_keeps_the_punctuation_prohibition() {
	// Relaxing the quotation-mark rule must not let a break through that the
	// surrounding punctuation forbids on its own.
	let firsts = |source: &str, width: f32| -> Vec<char> {
		lines_of(source, width, false)
			.iter()
			.filter_map(|row| {
				row.iter()
					.map(|(t, _)| t.as_str())
					.collect::<String>()
					.chars()
					.next()
			})
			.collect()
	};
	let lasts = |source: &str, width: f32| -> Vec<char> {
		lines_of(source, width, false)
			.iter()
			.filter_map(|row| {
				row.iter()
					.map(|(t, _)| t.as_str())
					.collect::<String>()
					.chars()
					.next_back()
			})
			.collect()
	};
	// A closing quote may not hand a full stop — or a closing bracket — to the
	// next line.
	let text = "这是一个“中文的测试例子”。这是中文。这是中文。\n";
	let starts = firsts(text, 213.0);
	assert!(
		!starts.iter().any(|c| matches!(c, '。' | '，' | '）' | '”')),
		"{starts:?}"
	);
	// An opening quote may not strand the opening bracket before it.
	let text = "中文（“引言”）测试文字，补充足够的字符以便换行处理。\n";
	for width in [60.0, 108.0, 144.0] {
		let ends = lasts(text, width);
		assert!(!ends.iter().any(|c| matches!(c, '（' | '“')), "{ends:?}");
		let starts = firsts(text, width);
		assert!(
			!starts.iter().any(|c| matches!(c, '）' | '，' | '。' | '”')),
			"{starts:?}"
		);
	}
}

#[test]
fn the_cjk_convention_decides_punctuation_at_a_line_end() {
	// A comma-like mark is left aligned on the mainland and in Japan, so it
	// gives back its blank right half at a line end, and centered in Taiwan,
	// where it does not.
	use crate::style::CjkType;
	// The convention travels inside the stylesheet, which is also what selects
	// the `[cjk]` font definition, so this is the path the reader uses.
	let width = |cjk| {
		let mut sheet = (*crate::style::Stylesheet::bundled(false)).clone();
		sheet.set_cjk_type(cjk);
		let doc = markview_commonmark::parse("甲，\n");
		let opts = LayoutOptions {
			width: 400.0,
			justify: false,
			stylesheet: std::sync::Arc::new(sheet),
			..Default::default()
		};
		let snapshot = LayoutEngine::new().layout(&doc, &opts);
		let rows = drawn_lines(&snapshot);
		rows[0].last().unwrap().1.w
	};
	let mainland = width(CjkType::Sc);
	let japan = width(CjkType::Jp);
	let taiwan = width(CjkType::Tc);
	assert!(
		(mainland * 2.0 - taiwan).abs() < 0.01,
		"{mainland} {taiwan}"
	);
	assert!((mainland - japan).abs() < 0.01, "{mainland} {japan}");
	// Turning the CJK font variant off keeps the common convention.
	assert!((width(CjkType::None) - mainland).abs() < 0.01);
}

#[test]
fn a_hyphen_near_a_word_edge_costs_more_than_one_in_the_middle() {
	// The penalty is graded by the distance from either edge, so a break that
	// leaves a stub is worth avoiding even at a slightly better ratio.
	assert_eq!(inline::hyphen_penalty(5, 5), 50.0);
	assert_eq!(inline::hyphen_penalty(2, 3), 87.5);
	assert_eq!(inline::hyphen_penalty(2, 5), 72.5);
	assert!(inline::hyphen_penalty(1, 1) > inline::hyphen_penalty(2, 3));
	assert!(inline::hyphen_penalty(2, 3) > inline::hyphen_penalty(5, 5));

	// And it reaches the break search. `hy-phen-ation` offers a point three
	// characters in and one in the middle, which must cost less.
	let mut e = LayoutEngine::new();
	let mut out = BlockLayout::default();
	let rich = vec![Inline {
		link: None,
		kind: InlineKind::Text("hyphenation".into()),
		style: TextStyle::default(),
	}];
	let images = Default::default();
	let mut context = BlockContext {
		nested: None,
		cancelled: &|| false,
		fields: Default::default(),
		shaper: &mut e.shaper,
		math: &mut e.math,
		images: &images,
		highlight_cache: e.highlights.results(),
		marker_depth: 0,
		enum_depth: 0,
		footnote_column: 1,
		table_depth: 0,
	};
	let p = context.prepare(&rich, 18.0, &mut out);
	let found: Vec<(usize, f64)> = context
		.units(&p, 18.0, false, true, 760.0, Default::default())
		.iter()
		.filter_map(|u| {
			u.after
				.filter(|b| b.hyphen_width > 0.0)
				.map(|b| (u.source.end, b.penalty))
		})
		.collect();
	assert!(found.len() >= 2, "{found:?}");
	let cheapest = found.iter().min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
	let dearest = found.iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
	assert!(dearest.1 > cheapest.1, "{found:?}");
	// The cheapest break is the one in the middle of the word.
	assert_eq!(cheapest.0, "hyphen".len());
}

#[test]
fn typst_the_last_line_can_be_shrunk() {
	// `justify.typ`, `justify-shrink-last-line`: a closing line that slightly
	// overflows gives back spacing and stays on one line, even though it is not
	// stretched the way the justified lines above it are. The text ends on a
	// letter so that nothing hangs into the margin here.
	let text = "A short line of text here\n";
	let natural = {
		let doc = markview_commonmark::parse(text);
		let opts = LayoutOptions {
			width: 4000.0,
			justify: false,
			..Default::default()
		};
		let rows = drawn_lines(&LayoutEngine::new().layout(&doc, &opts));
		right_of(&rows[0])
	};
	// Less than a pixel of overflow would go unnoticed, so take a full one.
	let width = natural - 0.9;
	assert!(natural > width + 0.5);
	let doc = markview_commonmark::parse(text);
	let snapshot = LayoutEngine::new().layout(
		&doc,
		&LayoutOptions {
			width,
			..Default::default()
		},
	);
	let rows = drawn_lines(&snapshot);
	assert_eq!(rows.len(), 1, "{rows:?}");
	assert!(snapshot.blocks.iter().all(|b| b.layout.overflow.is_empty()));
	assert!((right_of(&rows[0]) - width).abs() < 0.01, "{rows:?}");
}

#[test]
fn typst_a_closing_mark_hangs_into_the_end_margin() {
	// `overhang.typ`: the last glyph of a line gives back the blank side of its
	// own advance, which is what makes a justified line read as flush instead
	// of stopping a notch short of the margin.
	let text = "The first clause ends here, and the second clause carries on for a \
		while, then the third and final clause closes the sentence.\n";
	// Wide enough that the first line reaches its first comma under the pinned
	// test face, so the closing mark is what hangs.
	let width = 220.0;
	let doc = markview_commonmark::parse(text);
	let snapshot = LayoutEngine::new().layout(
		&doc,
		&LayoutOptions {
			width,
			..Default::default()
		},
	);
	let rows = drawn_lines(&snapshot);
	assert!(rows.len() > 1, "{rows:?}");
	// The comma's own advance, measured where nothing is tight. The drawn mark
	// may be compressed with the rest of the line, so it is not the reference.
	let wide = {
		let doc = markview_commonmark::parse(text);
		let opts = LayoutOptions {
			width: 4000.0,
			justify: false,
			..Default::default()
		};
		drawn_lines(&LayoutEngine::new().layout(&doc, &opts))
	};
	let mark = wide[0]
		.iter()
		.find(|(text, _)| text == ",")
		.map(|(_, rect)| rect.w)
		.expect("no comma");
	// The first line closes on that comma, so it reaches past the measure by
	// the blank the mark carries on its right.
	assert_eq!(rows[0].last().unwrap().0, ",");
	assert!(
		(right_of(&rows[0]) - width - 0.8 * mark).abs() < 0.01,
		"right {} width {width} mark {mark}",
		right_of(&rows[0])
	);
	// A line that ends on a letter stays inside it.
	assert!(right_of(&rows[1]) < width + 0.01, "{:?}", rows[1]);
	assert!(snapshot.blocks.iter().all(|b| b.layout.overflow.is_empty()));
}

#[test]
fn explicit_html_breaks_keep_the_same_spacing_as_hard_breaks() {
	for width in [100.0, 200.0, 600.0] {
		for greedy in [false, true] {
			for source in [
				"A B C D<br>E F G H<br>I\n".to_owned(),
				format!(
					"{}<br>Timestamp\n",
					"A few words of ordinary prose. ".repeat(8)
				),
			] {
				let options = LayoutOptions {
					width,
					greedy,
					..Default::default()
				};
				let layout =
					|text: &str| {
						drawn_lines(&LayoutEngine::new().layout(
							&markview_commonmark::parse(text),
							&options,
						))
					};
				let hard = layout(&source.replace("<br>", "  \n"));
				let html = layout(&source);
				assert_eq!(html, hard, "width {width}, greedy {greedy}");
				if source.starts_with("A B C D") {
					assert_eq!(html.len(), 3);
					assert!(
						html.iter().all(|row| right_of(row) < width - 20.0)
					);
				}
			}
		}
	}
}

#[test]
fn footnote_bodies_share_the_same_left_edge() {
	let fixture = include_str!("../../../../tests/fixtures/footnote.md");
	// Ten notes make one- and two-digit numbers, whose glyphs differ in
	// width; every body should still start at the same x.
	let mut many = String::from("Notes[^1]");
	for n in 2..=10 {
		many.push_str(&format!(" [^{n}]"));
	}
	for n in 1..=10 {
		many.push_str(&format!("\n\n[^{n}]: Note {n}.\n"));
	}
	let cases: [(&str, usize); 2] = [(fixture, 4), (many.as_str(), 10)];
	for (source, notes) in cases {
		let doc = markview_commonmark::parse(source);
		let mut engine = LayoutEngine::new();
		let snapshot = engine.layout(
			&doc,
			&LayoutOptions {
				width: 400.0,
				..Default::default()
			},
		);
		let left = |block: usize| {
			snapshot.blocks[block]
				.layout
				.text
				.first()
				.and_then(|n| n.clusters.first())
				.map(|c| c.rect.x)
				.expect("a note body")
		};
		for block in 2..=notes {
			assert!(
				(left(block) - left(1)).abs() < 0.01,
				"note {block} starts at {}",
				left(block)
			);
		}
	}
}

#[test]
fn a_localized_edit_reuses_every_unchanged_block() {
	// More than the old 256-entry cap, with distinct content throughout, so a
	// retained cache is the only thing that can reuse them.
	let mut source = String::new();
	for i in 0..300 {
		source.push_str(&format!(
			"Paragraph number {i} with distinct words.\n\n"
		));
	}
	let opts = LayoutOptions::default();
	let mut engine = LayoutEngine::new();
	let before =
		engine.layout(&markview_commonmark::parse(source.clone()), &opts);
	assert_eq!(before.blocks.len(), 300);
	assert_eq!(before.reused, 0);
	let edited = markview_commonmark::parse(
		source.replace("number 150 ", "number 150 edited "),
	);
	let after = engine.layout(&edited, &opts);
	assert_eq!(after.reused, before.blocks.len() - 1);
}

#[test]
fn syntax_colors_settle_without_thrashing_the_block_cache() {
	use crate::background::{Executor, Task};
	use std::sync::Mutex;

	#[derive(Default)]
	struct Deferred(Mutex<Vec<Task>>);
	impl Executor for Deferred {
		fn try_submit(&self, task: Task) -> Result<(), Task> {
			self.0.lock().unwrap().push(task);
			Ok(())
		}
	}

	// One entry per code block, past the 256-entry point where the highlight
	// cache used to clear itself and re-enqueue all of them forever.
	let mut source = String::new();
	for i in 0..300 {
		source.push_str(&format!("```rust\nlet value_{i} = {i};\n```\n\n"));
	}
	let doc = markview_commonmark::parse(source);
	let opts = LayoutOptions::default();
	let executor = Arc::new(Deferred::default());
	let mut engine =
		LayoutEngine::with_executor(executor.clone(), Arc::new(|| {}));
	assert_eq!(engine.layout(&doc, &opts).reused, 0);
	// Keep colors out of the first pass regardless of worker scheduling.
	let tasks = std::mem::take(&mut *executor.0.lock().unwrap());
	assert_eq!(tasks.len(), doc.blocks().len());
	for task in tasks {
		task.run();
	}
	assert!(engine.wait_highlights(), "highlight jobs must report");
	// Each block gains its colors once, then keeps them across passes.
	assert_eq!(engine.layout(&doc, &opts).reused, 0);
	assert_eq!(engine.layout(&doc, &opts).reused, doc.blocks().len());
	assert!(executor.0.lock().unwrap().is_empty());
}

/// Layout options that force the `<details>` block with `id` to `open`.
fn with_details(
	mut options: LayoutOptions,
	id: document::BlockId,
	open: bool,
) -> LayoutOptions {
	let mut map = std::collections::BTreeMap::new();
	map.insert(id, open);
	options.details_open = Arc::new(map);
	options
}

/// Every reading text node of a snapshot, in document order.
fn reading_text(snapshot: &LayoutSnapshot) -> String {
	let Some(selection) = snapshot.select_all(1) else {
		return String::new();
	};
	snapshot.extract_text(selection, 1)
}

const DETAILS_DOC: &str = "<details>\n<summary>More</summary>\n\nHidden **body** text here.\n\n</details>\n\nAfter.\n";

#[test]
fn collapsed_details_retains_hidden_geometry() {
	let doc = markview_commonmark::parse(DETAILS_DOC);
	let id = doc.blocks()[0].id();
	let mut engine = LayoutEngine::new();
	let collapsed = engine.layout(&doc, &LayoutOptions::default());
	assert!(reading_text(&collapsed).contains("More"));
	assert!(!reading_text(&collapsed).contains("Hidden"));
	assert!(
		collapsed.blocks[0]
			.layout
			.text
			.iter()
			.any(|node| node.text.contains("Hidden"))
	);
	let expanded =
		engine.layout(&doc, &with_details(LayoutOptions::default(), id, true));
	assert!(reading_text(&expanded).contains("Hidden"));
	assert!(expanded.height > collapsed.height);
}

#[test]
fn details_toggle_is_stable_and_reuses_all_geometry() {
	let doc = markview_commonmark::parse(DETAILS_DOC);
	let id = doc.blocks()[0].id();
	let closed = LayoutOptions::default();
	let mut engine = LayoutEngine::new();
	let collapsed = engine.layout(&doc, &closed);
	let expanded = engine.layout(&doc, &with_details(closed.clone(), id, true));
	// Presentation changes reuse the disclosure and the following block.
	assert_eq!(expanded.reused, 2);
	assert!(Arc::ptr_eq(
		&collapsed.blocks[0].layout,
		&expanded.blocks[0].layout
	));
	let again = engine.layout(&doc, &closed);
	assert_eq!(again.height, collapsed.height);
	assert_eq!(reading_text(&again), reading_text(&collapsed));
	let reopened = engine.layout(&doc, &with_details(closed, id, true));
	assert_eq!(reopened.height, expanded.height);
}

#[test]
fn details_summary_is_hit_testable_but_the_body_is_not() {
	let doc = markview_commonmark::parse(DETAILS_DOC);
	let id = doc.blocks()[0].id();
	let url = details_url(id);
	let none = HashMap::new();
	let mut engine = LayoutEngine::new();
	let collapsed = engine.layout(&doc, &LayoutOptions::default());
	let block = &collapsed.blocks[0];
	assert_eq!(collapsed.blocks[0].layout.links.len(), 1);
	let hit = block.layout.links.at(0).rect;
	assert_eq!(
		collapsed.link_at(hit.x + 1.0, block.y + hit.y + 1.0, &none),
		Some(url.as_str())
	);
	// A collapsed element is only its summary line, so nothing below it hits.
	assert_eq!(
		collapsed.link_at(100.0, block.y + block.height() + 4.0, &none),
		None
	);
	let expanded =
		engine.layout(&doc, &with_details(LayoutOptions::default(), id, true));
	let block = &expanded.blocks[0];
	let hit = block.layout.links.at(0).rect;
	assert_eq!(
		expanded.link_at(hit.x + 1.0, block.y + hit.y + 1.0, &none),
		Some(url.as_str())
	);
	assert_eq!(
		expanded.link_at(100.0, block.y + block.height() - 2.0, &none),
		None
	);
}

#[test]
fn anchors_after_a_collapsed_details_resolve() {
	let doc = markview_commonmark::parse(
		"<details>\n<summary>More</summary>\n\nHidden body.\n\n</details>\n\n# Later\n",
	);
	let id = doc.blocks()[0].id();
	let mut engine = LayoutEngine::new();
	let collapsed = engine.layout(&doc, &LayoutOptions::default());
	assert_eq!(collapsed.blocks.len(), 2);
	let at = collapsed.anchor_y("later").expect("the heading follows");
	assert!(at >= collapsed.blocks[1].y);
	let expanded =
		engine.layout(&doc, &with_details(LayoutOptions::default(), id, true));
	assert!(expanded.anchor_y("later").unwrap() > at);
	// The heading sits inside the body it is nested in, not after it.
	assert!(collapsed.blocks.iter().all(|block| {
		block.layout.anchors.iter().all(|a| a.anchor != "nested")
	}));
}

#[test]
fn a_details_open_attribute_starts_expanded() {
	let doc = markview_commonmark::parse(
		"<details open>\n<summary>More</summary>\n\nShown body.\n\n</details>\n",
	);
	let id = doc.blocks()[0].id();
	let mut engine = LayoutEngine::new();
	let snapshot = engine.layout(&doc, &LayoutOptions::default());
	assert!(reading_text(&snapshot).contains("Shown body"));
	// The reader can override the source and collapse it again.
	let collapsed =
		engine.layout(&doc, &with_details(LayoutOptions::default(), id, false));
	assert!(!reading_text(&collapsed).contains("Shown body"));
	assert!(collapsed.height < snapshot.height);
}

#[test]
fn nested_details_toggle_reuses_its_container() {
	let doc = markview_commonmark::parse(
		"<details open>\n<summary>Outer</summary>\n\n<details><summary>Inner</summary>Deep</details>\n\n</details>\n\nAfter.\n",
	);
	let document::BlockKind::Details { blocks, .. } = doc.blocks()[0].kind()
	else {
		panic!("expected the outer details")
	};
	let inner = blocks[0].id();
	let mut engine = LayoutEngine::new();
	let collapsed = engine.layout(&doc, &LayoutOptions::default());
	assert!(!reading_text(&collapsed).contains("Deep"));
	let expanded = engine
		.layout(&doc, &with_details(LayoutOptions::default(), inner, true));
	assert!(reading_text(&expanded).contains("Deep"));
	assert!(expanded.height > collapsed.height);
	// Ancestor geometry survives a nested presentation change.
	assert_eq!(expanded.reused, 2);
	assert!(Arc::ptr_eq(
		&collapsed.blocks[0].layout,
		&expanded.blocks[0].layout
	));
}

#[test]
fn identical_details_toggle_independently() {
	let source = "<details>\n<summary>Same</summary>\n\nBody\n\n</details>\n\n<details>\n<summary>Same</summary>\n\nBody\n\n</details>\n";
	let doc = markview_commonmark::parse(source);
	let first = doc.blocks()[0].id();
	let second = doc.blocks()[1].id();
	assert_ne!(first, second);
	let mut engine = LayoutEngine::new();
	let one = engine
		.layout(&doc, &with_details(LayoutOptions::default(), first, true));
	assert_eq!(reading_text(&one).matches("Body").count(), 1);
	// Matching states no longer share geometry: each element's identity is
	// part of the key, because the placed links bind a summary to its own id.
	let both = LayoutOptions {
		details_open: Arc::new(
			[(first, true), (second, true)].into_iter().collect(),
		),
		..Default::default()
	};
	let same = engine.layout(&doc, &both);
	assert_eq!(reading_text(&same).matches("Body").count(), 2);
	assert_eq!(same.reused, 2);
	// A second pass with the same states reuses both, now that each has its
	// own entry.
	assert_eq!(engine.layout(&doc, &both).reused, 2);
}

#[test]
fn identical_details_links_point_at_the_element_that_was_hit() {
	let source = "<details>\n<summary>Same</summary>\n\nBody\n\n</details>\n\n<details>\n<summary>Same</summary>\n\nBody\n\n</details>\n";
	let doc = markview_commonmark::parse(source);
	let mut engine = LayoutEngine::new();
	let options = LayoutOptions {
		details_open: Arc::new(
			[(doc.blocks()[0].id(), true), (doc.blocks()[1].id(), true)]
				.into_iter()
				.collect(),
		),
		..Default::default()
	};
	let snapshot = engine.layout(&doc, &options);
	let empty = HashMap::new();
	for (i, block) in snapshot.blocks.iter().enumerate() {
		let link = block
			.layout
			.links
			.iter()
			.find(|link| link.url.starts_with(DETAILS_SCHEME))
			.unwrap_or_else(|| panic!("block {i} has no summary link"));
		assert_eq!(details_id(link.url), Some(doc.blocks()[i].id()));
		let rect = link.rect;
		let hit = snapshot.link_at(
			rect.x + rect.w * 0.5,
			block.y + rect.y + rect.h * 0.5,
			&empty,
		);
		assert_eq!(
			hit.and_then(details_id),
			Some(doc.blocks()[i].id()),
			"clicking block {i} must toggle block {i}"
		);
	}
}

#[test]
fn identical_nested_details_bind_their_own_summaries() {
	let source = "<details open>\n<summary>Outer</summary>\n\n<details open><summary>Inner</summary>Deep</details>\n\n</details>\n\n<details open>\n<summary>Outer</summary>\n\n<details open><summary>Inner</summary>Deep</details>\n\n</details>\n";
	let doc = markview_commonmark::parse(source);
	let nested = |i: usize| {
		let document::BlockKind::Details { blocks, .. } =
			doc.blocks()[i].kind()
		else {
			panic!("expected an outer details")
		};
		blocks[0].id()
	};
	let snapshot = LayoutEngine::new().layout(&doc, &LayoutOptions::default());
	for i in [0, 1] {
		let urls: Vec<&str> = snapshot.blocks[i]
			.layout
			.links
			.iter()
			.map(|link| link.url.as_ref())
			.collect();
		let own = details_url(doc.blocks()[i].id());
		let inner = details_url(nested(i));
		let other = details_url(nested(1 - i));
		assert!(urls.contains(&own.as_str()), "{urls:?}");
		assert!(urls.contains(&inner.as_str()), "{urls:?}");
		assert!(!urls.contains(&other.as_str()), "{urls:?}");
	}
}

#[test]
fn a_details_body_does_not_inherit_the_summary_appearance() {
	let mut sheet = (*crate::style::Stylesheet::bundled(false)).clone();
	sheet.merge(
		&crate::style::Stylesheet::parse(
			"format_version=4\nversion=1\n[[rule]]\nwhen=['summary']\nsize=2.0",
		)
		.unwrap(),
	);
	let options = LayoutOptions {
		stylesheet: Arc::new(sheet),
		..Default::default()
	};
	let doc = markview_commonmark::parse(
		"<details open>\n<summary>Head</summary>\n\nBody text.\n\n</details>\n",
	);
	let snapshot = LayoutEngine::new().layout(&doc, &options);
	let sizes: Vec<f32> = snapshot.blocks[0]
		.layout
		.draws
		.iter()
		.filter_map(|draw| match draw {
			Draw::Glyph(glyph) => Some(glyph.size),
			_ => None,
		})
		.collect();
	assert!(sizes.contains(&36.0), "summary size missing: {sizes:?}");
	assert!(sizes.contains(&18.0), "body size missing: {sizes:?}");
}

#[test]
fn disclosure_hover_stops_before_nested_content() {
	/// The draw commands the renderer marks hovered for one occurrence.
	fn hovered(
		layout: &BlockLayout,
		url: &str,
		id: crate::scene::LinkId,
	) -> Vec<usize> {
		(0..layout.draws.len())
			.filter(|&i| layout.link_hovered(i, url, id))
			.collect()
	}
	let doc = markview_commonmark::parse(
		"<details open>\n<summary>Summary <a href=\"https://example.com/s\">inner</a></summary>\n\nBody [link](https://example.com/b).\n\n</details>\n",
	);
	let id = doc.blocks()[0].id();
	let snapshot = LayoutEngine::new()
		.layout(&doc, &with_details(LayoutOptions::default(), id, true));
	let block = &snapshot.blocks[0];
	let summary_url = details_url(id);
	let summary_link = block
		.layout
		.links
		.iter()
		.find(|link| link.url.as_ref() == summary_url.as_str())
		.unwrap();
	let inner_link = block
		.layout
		.links
		.iter()
		.find(|link| link.url.as_ref() == "https://example.com/s")
		.unwrap();
	let body_link = block
		.layout
		.links
		.iter()
		.find(|link| link.url.as_ref() == "https://example.com/b")
		.unwrap();
	let summary = hovered(&block.layout, &summary_url, summary_link.id);
	let inner = hovered(&block.layout, inner_link.url, inner_link.id);
	let body = hovered(&block.layout, body_link.url, body_link.id);
	assert!(!summary.is_empty());
	assert!(!inner.is_empty(), "the summary link never highlights");
	assert!(!body.is_empty(), "the body link never highlights");
	assert_ne!(summary_link.id, inner_link.id);
	// The summary owns only the draws before its first link, so neither the
	// nested link nor the body borrows its hover.
	assert!(summary.iter().all(|i| *i < inner[0]));
	assert!(summary.iter().all(|i| !inner.contains(i)));
	assert!(summary.iter().all(|i| !body.contains(i)));
	assert!(summary_link.commands.end <= inner_link.commands.start);
}

#[test]
fn a_details_body_reference_link_lays_out_as_a_link() {
	// The definition follows the element, so the body only becomes a link when
	// its parse carried the document's reference context.
	let doc = markview_commonmark::parse(
		"<details open>\n<summary>Summary</summary>\n\nBody [link][ref].\n\n</details>\n\n[ref]: https://example.com/b\n",
	);
	let id = doc.blocks()[0].id();
	let snapshot = LayoutEngine::new()
		.layout(&doc, &with_details(LayoutOptions::default(), id, true));
	let urls: Vec<&str> = snapshot.blocks[0]
		.layout
		.links
		.iter()
		.map(|link| link.url.as_ref())
		.collect();
	assert!(urls.contains(&"https://example.com/b"), "{urls:?}");
}

#[test]
fn a_diagram_theme_change_is_a_new_layout_request() {
	let options = |mermaid: &str| LayoutOptions {
		stylesheet: Arc::new(
			crate::style::Stylesheet::parse(&format!(
				"format_version=4\nversion=1\n[mermaid]\n{mermaid}"
			))
			.unwrap(),
		),
		..Default::default()
	};
	let dark = options("theme='dark'");
	assert_eq!(dark, options("theme='dark'"));
	// Colors are not geometry, but the image scheduler keys work by these
	// options, so a new theme must look like a new request.
	assert_ne!(dark, options("theme='dark'\nbackground='#101418'"));
}

#[test]
fn a_named_font_definition_is_part_of_the_diagram_request() {
	let options = |lookfor: &str| LayoutOptions {
		stylesheet: Arc::new(
			crate::style::Stylesheet::parse(&format!(
				"format_version=4\nversion=1\n\
				 [[fontdef]]\nid='reading'\nlookfor=[{lookfor}]\n\
				 [mermaid]\nfont_family=['reading']"
			))
			.unwrap(),
		),
		..Default::default()
	};
	// The rules are identical, so only the definition the diagram names can
	// tell these two requests apart.
	assert_eq!(
		options("'Noto Serif'").stylesheet.layout_key(),
		options("'Source Han Serif'").stylesheet.layout_key()
	);
	assert_eq!(options("'Noto Serif'"), options("'Noto Serif'"));
	assert_ne!(options("'Noto Serif'"), options("'Source Han Serif'"));
}

#[test]
fn a_front_matter_drawn_as_source_is_highlighted() {
	// Front matter is a `yaml` code block, so it colors exactly as the
	// equivalent fenced block does. The layout cache only redraws the block
	// once the highlights land if it counts that block as code, so this fails
	// when the highlighter and the cache disagree about it. The block starts
	// collapsed, so the reader's own state has to open it first.
	let yaml = "title: N\nauthor:\n  name: A";
	let doc = markview_commonmark::parse(
		format!("---\n{yaml}\n---\n\nBody\n").as_str(),
	);
	let options =
		with_details(LayoutOptions::default(), doc.blocks()[0].id(), true);
	let front = glyph_colors_of(&doc, options);
	assert!(!front.is_empty(), "the front matter drew no colors");
	let fence = glyph_colors(&format!("Body\n\n```yaml\n{yaml}\n```\n"));
	assert_eq!(front, fence);
}

#[test]
fn front_matter_is_a_labelled_disclosure() {
	let source = "---\ntitle: N\n---\n\nBody\n";
	let doc = markview_commonmark::parse(source);
	let id = doc.blocks()[0].id();
	let mut engine = LayoutEngine::new();
	let collapsed = engine.layout(&doc, &LayoutOptions::default());
	let text = reading_text(&collapsed);
	assert!(text.contains("Frontmatter"), "{text:?}");
	assert!(!text.contains("title"), "{text:?}");
	let expanded =
		engine.layout(&doc, &with_details(LayoutOptions::default(), id, true));
	let text = reading_text(&expanded);
	assert!(text.contains("title: N"), "{text:?}");
	assert!(expanded.height > collapsed.height);
	// A page carries the document's text, so an export draws none of it.
	let options = LayoutOptions {
		hide_front_matter: true,
		..LayoutOptions::default()
	};
	let exported = engine.layout(&doc, &options);
	let text = reading_text(&exported);
	assert!(!text.contains("Frontmatter"), "{text:?}");
	assert!(!text.contains("title"), "{text:?}");
}

#[test]
fn relabeling_the_front_matter_invalidates_only_its_block() {
	let source = "---\ntitle: N\n---\n\nBody\n";
	let doc = markview_commonmark::parse(source);
	let mut engine = LayoutEngine::new();
	let english = engine.layout(&doc, &LayoutOptions::default());
	assert!(reading_text(&english).contains("Frontmatter"));
	// The interface language changes while the document stays open: only the
	// label is new, the disclosure state is not.
	let chinese = LayoutOptions {
		front_matter_label: "文首元数据".into(),
		..LayoutOptions::default()
	};
	let relabeled = engine.layout(&doc, &chinese);
	let text = reading_text(&relabeled);
	assert!(text.contains("文首元数据"), "{text:?}");
	assert!(!text.contains("Frontmatter"), "{text:?}");
	assert!(!text.contains("title"), "the disclosure opened: {text:?}");
	// Only the front matter reads the label, so only it re-lays out.
	assert_eq!(relabeled.reused, 1);
}

#[test]
fn hiding_the_front_matter_invalidates_only_its_block() {
	let source = "---\ntitle: N\n---\n\nBody\n";
	let doc = markview_commonmark::parse(source);
	let mut engine = LayoutEngine::new();
	let shown = engine.layout(&doc, &LayoutOptions::default());
	assert!(reading_text(&shown).contains("Frontmatter"));
	// An export of the same open document draws none of the metadata.
	let hidden = engine.layout(
		&doc,
		&LayoutOptions {
			hide_front_matter: true,
			..LayoutOptions::default()
		},
	);
	let text = reading_text(&hidden);
	assert!(!text.contains("Frontmatter"), "{text:?}");
	assert!(!text.contains("title"), "{text:?}");
	assert!(hidden.height < shown.height);
	assert_eq!(hidden.reused, 1);
	// And showing it again must not keep the cached empty geometry.
	let restored = engine.layout(&doc, &LayoutOptions::default());
	assert!(reading_text(&restored).contains("Frontmatter"));
	assert_eq!(restored.height, shown.height);
}

/// The colors the glyphs of one document are painted with, after the cosmetic
/// highlighting pass has settled.
fn glyph_colors(source: &str) -> std::collections::BTreeSet<u32> {
	glyph_colors_of(
		&markview_commonmark::parse(source),
		LayoutOptions::default(),
	)
}

/// The same, for a document already parsed and options already chosen.
fn glyph_colors_of(
	doc: &document::Document,
	options: LayoutOptions,
) -> std::collections::BTreeSet<u32> {
	let mut engine = LayoutEngine::new();
	let mut snapshot = engine.layout(doc, &options);
	if engine.wait_highlights() {
		snapshot = engine.layout(doc, &options);
	}
	let mut out = std::collections::BTreeSet::new();
	for block in &snapshot.blocks {
		for draw in &block.layout.draws {
			if let crate::scene::Draw::Glyph(glyph) = draw
				&& let crate::scene::Paint::Color(color) = glyph.paint
			{
				out.insert(color.0);
			}
		}
	}
	out
}

#[test]
fn a_lone_cr_in_a_code_block_cannot_break_the_shaper() {
	let src = "```\n~\u{0}\u{0}\u{0}M\r\u{8e0d}f2I\n```\n";
	let doc = markview_commonmark::parse(src);
	assert_eq!(1, doc.blocks().len());
	let code = match doc.blocks()[0].kind() {
		BlockKind::Code { text, .. } => text.clone(),
		other => panic!("expected code block, got {other:?}"),
	};
	let lines = crate::layout::code::code_lines(&code);
	// The carriage return is a line terminator, not content: the shaper
	// asserts on a newline character inside a run.
	assert_eq!(vec!["~\u{0}\u{0}\u{0}M", "\u{8e0d}f2I"], lines);
}

#[test]
fn code_byte_ranges_survive_repeated_lines_tabs_and_crlf() {
	let mut builder =
		document::DocumentBuilder::new(document::DocumentRevision::new(1));
	let block = builder.block(
		Vec::new(),
		BlockKind::Code {
			language: String::new(),
			text: "\t中\r\n\r\n\t中\ré\n".into(),
		},
	);
	let snapshot = LayoutEngine::new()
		.layout(&builder.finish(vec![block]), &LayoutOptions::default());
	let ranges: Vec<_> = snapshot.blocks[0].layout.text[0]
		.clusters
		.iter()
		.map(|c| c.range)
		.collect();
	for expected in [0..1, 1..4, 8..9, 9..12, 13..15] {
		assert!(ranges.contains(&expected), "{expected:?}: {ranges:?}");
	}
	assert!(
		ranges
			.iter()
			.all(|range| ![4, 5, 6, 7, 12, 15].contains(&range.start))
	);
}

/// An Obsidian callout is a block quote refined by its color family: the box
/// takes the family's border and the header line its color, and a quote rule
/// from the theme still shapes it.
#[test]
fn a_callout_draws_its_family_color_and_header() {
	let dialect = markview_commonmark::Dialect {
		ofm: true,
		..Default::default()
	};
	let doc = markview_commonmark::parse_with(
		"> [!caution] Careful\n> Body.\n\n> Plain.\n",
		dialect,
	);
	let options = LayoutOptions::default();
	let snapshot = LayoutEngine::new().layout(&doc, &options).flattened();
	let sheet = &options.stylesheet;
	let rgba = |hex: u32| {
		[hex >> 16, hex >> 8 & 0xff, hex & 0xff]
			.map(|c| (c & 0xff) as f32 / 255.0)
	};
	let close = |a: [f32; 4], b: [f32; 3]| {
		a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01)
	};
	let boxed = |block: usize| {
		snapshot.blocks[block]
			.layout
			.draws
			.iter()
			.find_map(|d| match d {
				Draw::Box {
					chain,
					condition,
					left_only,
					..
				} => Some((chain, condition, left_only)),
				_ => None,
			})
			.expect("quote box")
	};
	let (chain, condition, left_only) = boxed(0);
	assert_eq!(condition, Condition::CalloutWarning);
	assert!(left_only);
	let border = sheet.paint(crate::scene::Paint::Scoped(
		chain,
		condition,
		crate::style::ColorField::BorderColor,
	));
	assert!(close(border, rgba(0x94621C)), "{border:?}");
	// The header is drawn in the family color, ahead of the body text.
	let header = snapshot.blocks[0].layout.draws.iter().any(|d| {
		matches!(d, Draw::Glyph(g) if close(sheet.paint(g.paint), rgba(0x94621C)))
	});
	assert!(header, "no header glyphs in the callout color");
	// A plain quote keeps the quote box.
	assert_eq!(boxed(1).1, Condition::Blockquote);
}

#[test]
fn ofm_comments_are_absent_from_reading_copy_and_search() {
	let source = "Visible %%SECRET%% text.\n\n%%\n# SECRET\n![SECRET](https://hidden.test/x.png)\n%%\n\n`%%CODEKEEP%%`\n";
	for ofm in [false, true] {
		let doc = markview_commonmark::parse_with(
			source,
			markview_commonmark::Dialect {
				ofm,
				..Default::default()
			},
		);
		let snapshot =
			LayoutEngine::new().layout(&doc, &LayoutOptions::default());
		for text in [snapshot.full_reading_text(), reading_text(&snapshot)] {
			assert_eq!(text.contains("SECRET"), !ofm, "{text}");
			assert!(text.contains("Visible"));
			assert!(text.contains("%%CODEKEEP%%"));
		}
		let index = crate::search::SearchIndex::new(&doc);
		assert_eq!(index.find("SECRET", Default::default()).is_empty(), ofm);
		assert!(!index.find("CODEKEEP", Default::default()).is_empty());
	}
}

#[test]
fn a_reused_definition_body_takes_the_current_field_id() {
	fn rich(text: &str) -> document::RichText {
		vec![document::Inline {
			link: None,
			kind: InlineKind::Text(text.into()),
			style: TextStyle::default(),
		}]
	}
	fn build(terms: &[&str]) -> document::Document {
		let mut builder =
			document::DocumentBuilder::new(document::DocumentRevision::new(1));
		let body = builder
			.block(Vec::new(), document::BlockKind::Paragraph(rich("reused")));
		let list = builder.block(
			Vec::new(),
			document::BlockKind::DefinitionList(vec![
				document::DefinitionItem {
					terms: terms.iter().map(|text| rich(text)).collect(),
					definitions: vec![vec![body]],
				},
			]),
		);
		builder.finish(vec![list])
	}

	let first = build(&["term"]);
	let second = build(&["term", "extra"]);
	let opts = LayoutOptions {
		width: 400.0,
		..Default::default()
	};
	let mut engine = LayoutEngine::new();
	engine.layout(&first, &opts);
	let reused = engine.layout(&second, &opts);
	assert!(
		reused.blocks[0].layout.scene.reused_leaves > 0,
		"the definition body geometry is reused"
	);
	let node = reused
		.blocks
		.iter()
		.flat_map(|block| block.layout.text.iter())
		.find(|node| node.text.as_str() == "reused")
		.expect("the reused body is laid out");
	assert_eq!(
		node.search_field,
		Some(markview_document::FieldId::from_index(2)),
		"the reused leaf binds the current document's field id"
	);
}

#[test]
fn codeblock_bounds_follow_nested_flow_flattening_and_leaf_reuse() {
	let source =
		"> - before\n>\n>   ```sh\n>   \techo 中文\n>   ```\n>\n> - tail\n";
	let edited = markview_commonmark::parse(
		source.replace("before", "before\n>\n>   extra paragraph"),
	);
	let options = LayoutOptions::default();
	let mut engine = LayoutEngine::new();
	engine.layout(&markview_commonmark::parse(source), &options);
	let cached = engine.layout(&edited, &options);
	assert!(cached.blocks[0].layout.scene.reused_leaves > 0);
	let fresh = LayoutEngine::new().layout(&edited, &options);
	let bounds = |snapshot: &LayoutSnapshot| {
		snapshot
			.blocks
			.iter()
			.flat_map(|block| {
				block.layout.text.iter().enumerate().filter_map(
					|(index, text)| {
						block.codeblock_rect(index).map(|rect| {
							(
								text.text.clone(),
								Rect {
									y: rect.y + block.y,
									..rect
								},
							)
						})
					},
				)
			})
			.collect::<Vec<_>>()
	};
	let expected = bounds(&fresh);
	assert_eq!(expected.len(), 1);
	assert_eq!(expected[0].0.as_str(), "\techo 中文\n");
	assert_eq!(bounds(&cached), expected);
	assert_eq!(bounds(&cached.flattened()), expected);
	let block = &cached.blocks[0];
	for (ni, text) in block.layout.text.iter().enumerate() {
		let Some(rect) = block.codeblock_rect(ni) else {
			continue;
		};
		for cluster in text.clusters.iter() {
			let cluster = block.rect(cluster.command, cluster.rect).unwrap();
			assert!(cluster.y >= rect.y && cluster.y < rect.y + rect.h);
			assert!(cluster.x >= rect.x);
		}
	}
}

fn equation_glyphs(snapshot: &LayoutSnapshot) -> Vec<String> {
	use std::collections::HashSet;
	assert_eq!(snapshot.math_errors, 0);
	let glyphs = |math: &crate::math::MathBox| {
		math.display
			.items
			.iter()
			.filter_map(|item| {
				if let ratex_types::DisplayItem::GlyphPath {
					char_code, ..
				} = item
				{
					char::from_u32(*char_code)
				} else {
					None
				}
			})
			.collect::<String>()
	};
	let mut out = Vec::new();
	for block in &snapshot.blocks {
		let mut last = None;
		let roots: HashSet<usize> = block
			.layout
			.text
			.iter()
			.flat_map(|text| {
				text.clusters.iter().map(|cluster| cluster.command)
			})
			.collect();
		for (index, draw) in block.layout.draws.iter().enumerate() {
			let Draw::Math { math, .. } = draw else {
				continue;
			};
			if roots.contains(&index) || last.is_none() {
				out.push(glyphs(&math));
				last = Some(out.len() - 1);
			} else if let Some(last) = last {
				out[last].push_str(&glyphs(&math));
			}
		}
	}
	out
}

#[test]
fn equation_numbers_and_references_survive_incremental_edits() {
	let equation = r"$$\begin{equation}x\end{equation}$$";
	let source = format!(
		"See $\\eqref{{last}}$.\n\n{equation}\n\nKeep $x$.\n\n{equation}\n\n$$\\begin{{equation}}y\\label{{last}}\\end{{equation}}$$"
	);
	let before = markview_commonmark::parse(source.as_str());
	let mut engine = LayoutEngine::new();
	let opts = LayoutOptions::default();
	let one = engine.layout(&before, &opts);
	assert_eq!(equation_glyphs(&one), ["(3)", "x(1)", "x", "x(2)", "y(3)"]);
	let (link, _) = one.blocks[0].links().next().unwrap();
	assert!(
		one.anchor_y(link.url.strip_prefix('#').unwrap()).unwrap()
			>= one.blocks[4].y
	);
	let edited = source.replace("Keep", &format!("{equation}\n\nKeep"));
	let after = markview_commonmark::parse_incremental(
		&before,
		edited.into(),
		Default::default(),
	)
	.unwrap();
	let two = engine.layout(&after, &opts);
	assert_eq!(
		equation_glyphs(&two),
		["(4)", "x(1)", "x(2)", "x", "x(3)", "y(4)"]
	);
	assert!(Arc::ptr_eq(&one.blocks[2].layout, &two.blocks[3].layout));
	assert_eq!(
		equation_glyphs(&engine.layout_subtree(
			&after,
			&after.blocks()[5],
			&opts
		)),
		["y(4)"]
	);
	assert_eq!(
		equation_glyphs(&engine.layout(&before, &opts)),
		equation_glyphs(&one)
	);
}

#[test]
fn equation_rows_tags_and_missing_references() {
	let source = r"$$
\begin{align}
a&=1\label{a}\\
b&=2\notag\\
c&=3\label{c}\\
d&=4\tag{D}\label{d}
\end{align}
$$

$\ref{a}$ $\eqref{c}$ $\ref{d}$ $\ref{undefined}$

$$\begin{equation}e\end{equation}$$";
	let doc = markview_commonmark::parse(source);
	let result = LayoutEngine::new().layout(&doc, &Default::default());
	assert_eq!(
		equation_glyphs(&result),
		["a=1b=2c=3d=4(1)(2)(D)", "1", "(2)", "D", "??", "e(3)"]
	);
}

proptest::proptest! {
	#![proptest_config(proptest::test_runner::Config::with_cases(24))]
	#[test]
	fn equation_edits_match_cold_layout(
		edits in proptest::collection::vec(0usize..14, 2..6),
	) {
		let opts = LayoutOptions::default();
		let mut engine = LayoutEngine::new();
		let mut doc = markview_commonmark::parse("See $\\ref{end}$.");
		for n in edits {
			let equations = "$$\\begin{equation}x\\end{equation}$$\n\n".repeat(n);
			let source = format!("See $\\ref{{end}}$.\n\n{equations}$$\\begin{{equation}}y\\label{{end}}\\end{{equation}}$$");
			doc = markview_commonmark::reparse(&doc, Arc::from(source.as_str()));
			let warm = equation_glyphs(&engine.layout(&doc, &opts));
			let cold = equation_glyphs(&LayoutEngine::new().layout(&markview_commonmark::parse(source), &opts));
			proptest::prop_assert_eq!(&warm, &cold);
			proptest::prop_assert_eq!(&warm[0], &(n+1).to_string());
			proptest::prop_assert_eq!(&warm[n+1], &format!("y({})", n+1));
		}
	}
}

#[test]
fn equation_prefix_and_nested_blocks_refresh_their_dependencies() {
	let mut engine = LayoutEngine::new();
	let opts = LayoutOptions::default();
	let prefix = "> $\\eqref{key}$\n\n> $$\\begin{equation}x\\end{equation}$$";
	let partial = engine.layout(&markview_commonmark::parse(prefix), &opts);
	assert_eq!(equation_glyphs(&partial), ["(??)", "x(1)"]);
	assert!(partial.blocks[0].layout.links.is_empty());
	let source = format!("{prefix}\n\n$$y\\tag{{A}}\\label{{key}}$$");
	let full =
		engine.layout(&markview_commonmark::parse(source.as_str()), &opts);
	assert_eq!(equation_glyphs(&full), ["(A)", "x(1)", "y(A)"]);
	let changed =
		format!("$$\\begin{{equation}}z\\end{{equation}}$$\n\n{source}");
	let new = engine.layout(&markview_commonmark::parse(changed), &opts);
	assert_eq!(equation_glyphs(&new), ["z(1)", "(A)", "x(2)", "y(A)"]);
}

#[test]
fn equation_budget_cannot_reuse_a_previous_number() {
	let source = r"$$\begin{equation}x\end{equation}$$";
	let doc = markview_commonmark::parse(format!("{source}\n\n{source}"));
	let mut engine = LayoutEngine::new();
	let mut opts = LayoutOptions::default();
	let full = engine.layout(&doc, &opts);
	assert_eq!(equation_glyphs(&full), ["x(1)", "x(2)"]);
	opts.limits.math_bytes = source.len();
	assert_eq!(engine.layout(&doc, &opts).math_errors, 1);
	assert_eq!(
		equation_glyphs(&engine.layout(&doc, &Default::default())),
		["x(1)", "x(2)"]
	);
}

#[test]
fn manual_tags_preserve_their_text_and_skip_the_counter() {
	let source = r"$$\begin{equation}x\end{equation}$$

$$
\begin{align}
a&=1\tag{22}\label{a}\\
b&=2\label{b}\\
c&=3\tag*{(C)}\label{c}\\
d&=4\label{d}
\end{align}
$$

$\ref{a}$ $\eqref{b}$ $\ref{c}$ $\eqref{c}$ $\ref{d}$

$$\begin{equation}y\tag{A}\end{equation}$$

$$\begin{equation}z\end{equation}$$";
	let doc = markview_commonmark::parse(source);
	let result = LayoutEngine::new().layout(&doc, &Default::default());
	assert_eq!(
		equation_glyphs(&result),
		[
			"x(1)",
			"a=1b=2c=3d=4(22)(2)(C)(3)",
			"22",
			"(2)",
			"(C)",
			"((C))",
			"3",
			"y(A)",
			"z(4)"
		]
	);
}

fn reviewed_equations(source: &str) -> Vec<String> {
	let doc = markview_commonmark::parse(source);
	equation_glyphs(&LayoutEngine::new().layout(&doc, &Default::default()))
}

#[test]
fn substack_breaks_stay_inside_the_equation_row() {
	let src = r"$$\begin{align}a&=\sum_{\substack{i\\j}}x\label{a}\\b&=2\label{b}\end{align}$$";
	let control = reviewed_equations(
		&src.replace(r"\label{a}", "").replace(r"\label{b}", ""),
	);
	assert!(control[0].contains("(1)") && control[0].ends_with("(2)"));
	let actual =
		reviewed_equations(&format!("{src}\n\n$\\ref{{a}}$ $\\ref{{b}}$"));
	assert_eq!(actual[0], control[0]);
	assert_eq!(actual[1..], ["1", "2"]);
}

#[test]
fn single_token_tags_accept_labels() {
	assert_eq!(reviewed_equations(r"$$x\tag A$$"), ["x(A)"]);
	for tag in ["{A}", " A"] {
		assert_eq!(
			reviewed_equations(&format!(
				"$$x\\tag{tag}\\label{{x}}$$\n\n$\\ref{{x}}$"
			)),
			["x(A)", "A"]
		);
	}
}

#[test]
fn equation_references_keep_the_defining_macro_scope() {
	let src = r"$$\def\mytag{A}x\tag{\mytag}\label{x}$$";
	assert_eq!(reviewed_equations(src), ["x(A)"]);
	for formula in [r"$$x\tag{A}\label{x}$$", src] {
		assert_eq!(
			reviewed_equations(&format!("{formula}\n\n$\\eqref{{x}}$")),
			["x(A)", "(A)"]
		);
	}
}

#[test]
fn grouped_align_keeps_distinct_row_references() {
	let src = r"$${\begin{align}a&=1\label{a}\\b&=2\label{b}\end{align}}$$";
	assert_eq!(
		reviewed_equations(
			&src.replace(r"\label{a}", "").replace(r"\label{b}", "")
		),
		["a=1(1)b=2(2)"]
	);
	assert_eq!(
		reviewed_equations(&format!("{src}\n\n$\\ref{{a}}$ $\\ref{{b}}$")),
		["a=1(1)b=2(2)", "1", "2"]
	);
}

#[test]
fn rich_equation_tags_keep_local_macros() {
	let src = r"$$\def\mytag{A}x\tag{\textbf{\mytag}}\label{x}$$";
	let literal = r"$$x\tag{\textbf{A}}\label{x}$$";
	for tag in [literal, src] {
		assert_eq!(reviewed_equations(tag), ["x(A)"]);
		assert_eq!(
			reviewed_equations(&format!("{tag}\n\n$\\eqref{{x}}$")),
			["x(A)", "(A)"]
		);
	}
}

#[test]
fn embedded_tag_math_uses_the_defining_scope() {
	for tag in [
		r"$$x\tag{$A$}\label{x}$$",
		r"$$\def\mytag{A}x\tag{$\mytag$}\label{x}$$",
	] {
		assert_eq!(reviewed_equations(tag), ["x(A)"]);
		assert_eq!(
			reviewed_equations(&format!(
				"{tag}\n\n$$\\def\\mytag{{B}}\\ref{{x}}$$"
			)),
			["x(A)", "A"]
		);
	}
}

#[test]
fn unused_tag_definition_does_not_override_number() {
	for prefix in ["", r"\def\unused{\tag{Z}}"] {
		let src = format!(
			"$${prefix}\\begin{{equation}}x\\label{{x}}\\end{{equation}}$$\n\n$\\ref{{x}}$"
		);
		assert_eq!(reviewed_equations(&src), ["x(1)", "1"]);
	}
}

#[test]
fn outer_tags_follow_multiline_bodies() {
	for body in [r"a&=1", r"a&=1\\b&=2"] {
		let display =
			format!("$$\\begin{{aligned}}{body}\\end{{aligned}}\\tag{{A}}");
		let control = reviewed_equations(&format!("{display}$$"));
		assert!(control[0].ends_with("(A)"));
		let tagged = reviewed_equations(&format!(
			"{display}\\label{{x}}$$\n\n$\\eqref{{x}}$"
		));
		assert_eq!(tagged[0], control[0]);
		assert_eq!(tagged[1], "(A)");
	}
}

#[test]
fn unused_label_cannot_claim_a_later_definition() {
	for prefix in ["", r"\def\unused{\label{x}}"] {
		let src = format!(
			"$${prefix}\\begin{{equation}}a\\end{{equation}}$$\n\n$$\\begin{{equation}}b\\label{{x}}\\end{{equation}}$$\n\n$\\ref{{x}}$"
		);
		assert_eq!(reviewed_equations(&src), ["a(1)", "b(2)", "2"]);
	}
}

#[test]
fn macro_row_breaks_bind_the_correct_labels() {
	let formula = r"$$\def\nextrow{\\}\begin{align}a&=1\label{a}\nextrow b&=2\label{b}\end{align}$$";
	assert_eq!(
		reviewed_equations(
			&formula.replace(r"\label{a}", "").replace(r"\label{b}", "")
		),
		["a=1b=2(1)(2)"]
	);
	assert_eq!(
		reviewed_equations(&format!("{formula}\n\n$\\ref{{a}}$ $\\ref{{b}}$")),
		["a=1b=2(1)(2)", "1", "2"]
	);
}

#[test]
fn macro_supplied_tags_resolve() {
	for src in [
		r"$$x\tag{A}\label{x}$$",
		r"$$\def\mytag{\tag{A}}x\mytag\label{x}$$",
	] {
		assert_eq!(reviewed_equations(src), ["x(A)"]);
		let doc =
			markview_commonmark::parse(format!("{src}\n\n$\\eqref{{x}}$"));
		let result = LayoutEngine::new().layout(&doc, &Default::default());
		assert_eq!(equation_glyphs(&result), ["x(A)", "(A)"]);
		assert_eq!(result.blocks[1].links().count(), 1);
	}
}

#[test]
fn suppressed_environment_does_not_shift_later_labels() {
	let formula = r"$$\begin{align}a&=1\notag\label{a}\end{align}\begin{equation}b\label{b}\end{equation}$$";
	assert_eq!(
		reviewed_equations(
			&formula.replace(r"\label{a}", "").replace(r"\label{b}", "")
		),
		["a=1b(1)"]
	);
	assert_eq!(
		reviewed_equations(&format!("{formula}\n\n$\\ref{{a}}$ $\\ref{{b}}$")),
		["a=1b(1)", "??", "1"]
	);
}

#[test]
fn sized_equations_share_the_counter() {
	let eq = r"$${\small\begin{equation}b\label{b}\end{equation}}$$";
	assert_eq!(reviewed_equations(&eq.replace(r"\label{b}", "")), ["b(1)"]);
	let source = format!(
		"$$\\begin{{equation}}a\\end{{equation}}$$\n\n{eq}\n\n$$\\begin{{equation}}c\\end{{equation}}$$\n\n$\\ref{{b}}$"
	);
	assert_eq!(reviewed_equations(&source), ["a(1)", "b(2)", "c(3)", "2"]);
}

#[test]
fn local_reference_macro_keeps_its_meaning() {
	assert_eq!(reviewed_equations(r"$$\def\ref#1{R#1}\ref{7}$$"), ["R7"]);
}

#[test]
fn equation_labels_share_whitespace_rules() {
	for key in ["a b", "a  b"] {
		let doc = markview_commonmark::parse(format!(
			"$$\\begin{{equation}}x\\label{{{key}}}\\end{{equation}}$$\n\n$\\ref{{{key}}}$"
		));
		let layout = LayoutEngine::new().layout(&doc, &Default::default());
		assert_eq!(equation_glyphs(&layout), ["x(1)", "1"]);
		let (link, _) = layout.blocks[1].links().next().unwrap();
		let target = link.url.strip_prefix('#').unwrap();
		assert!(layout.anchor_y(target).is_some());
		assert!(doc.anchor_block(target).is_some());
	}
}

#[test]
fn equation_error_keeps_the_link_destination() {
	let doc = markview_commonmark::parse(format!(
		"$$x\\tag{{{}}}\\label{{a}}$$\n\n$$\\begin{{equation}}\\ref{{a}}\\label{{b}}\\end{{equation}}$$\n\n$\\ref{{b}}$",
		"A".repeat(50)
	));
	let mut opts = LayoutOptions::default();
	let mut engine = LayoutEngine::new();
	assert_eq!(engine.layout(&doc, &opts).math_errors, 0);
	opts.limits.math_formula_bytes = 80;
	let layout = engine.layout(&doc, &opts);
	assert_eq!(layout.math_errors, 1);
	let (link, _) = layout.blocks[2].links().next().unwrap();
	assert!(
		layout
			.anchor_y(link.url.strip_prefix('#').unwrap())
			.is_some()
	);
}

#[test]
fn equation_macro_is_local_to_the_cell() {
	assert_eq!(
		reviewed_equations(
			r"$$\def\foo{A}\begin{aligned}\def\foo{B}\foo&=\foo\end{aligned}$$"
		),
		["B=A"]
	);
	for rhs in [r"\text{A}", r"\ref{x}"] {
		let src = format!(
			"$$x\\tag{{A}}\\label{{x}}$$\n\n$$\\begin{{aligned}}\\def\\ref#1{{R#1}}\\ref{{7}}&={rhs}\\end{{aligned}}$$"
		);
		assert_eq!(reviewed_equations(&src), ["x(A)", "R7=A"]);
	}
}

#[test]
fn equation_suppression_applies_to_the_whole_row() {
	for row in [r"a&=1\notag", r"a\notag&=1"] {
		let src = format!(
			"$$\\begin{{align}}{row}\\\\b&=2\\label{{b}}\\end{{align}}$$\n\n$\\ref{{b}}$"
		);
		assert_eq!(reviewed_equations(&src), ["a=1b=2(1)", "1"]);
	}
}

#[test]
fn equation_label_after_newcommand() {
	check_equation_macro(r"\newcommand{\ref}[1]{R#1}", r"\ref{7}");
}

#[test]
fn equation_label_after_unbraced_macro() {
	for call in [r"\ref{7}", r"\ref7"] {
		check_equation_macro(r"\def\ref#1{R#1}", call);
	}
}

fn check_equation_macro(definition: &str, call: &str) {
	let source = format!(
		"$${definition}\\begin{{equation}}{call}\\label{{x}}\\end{{equation}}$$"
	);
	assert_eq!(
		reviewed_equations(&source.replace(r"\label{x}", "")),
		["R7(1)"]
	);
	let doc = markview_commonmark::parse(format!("{source}\n\n$\\ref{{x}}$"));
	let layout = LayoutEngine::new().layout(&doc, &Default::default());
	assert_eq!(equation_glyphs(&layout), ["R7(1)", "1"]);
	let (link, _) = layout.blocks[1].links().next().unwrap();
	let target = link.url.strip_prefix('#').unwrap();
	assert!(layout.anchor_y(target).is_some());
	assert!(doc.anchor_block(target).is_some());
}

#[test]
fn equation_tag_applies_to_the_whole_row() {
	for row in [r"a&=1\tag{A}", r"a\tag{A}&=1"] {
		let src = format!(
			"$$\\begin{{align}}{row}\\label{{a}}\\\\b&=2\\label{{b}}\\end{{align}}$$\n\n$\\ref{{a}}$ $\\ref{{b}}$"
		);
		assert_eq!(reviewed_equations(&src), ["a=1b=2(A)(1)", "A", "1"]);
	}
}

#[test]
fn equation_label_before_script_anchors_the_base() {
	for body in [r"x^2\label{x}", r"x\label{x}^2"] {
		let doc = markview_commonmark::parse(format!(
			"$$\\begin{{equation}}{body}\\end{{equation}}$$\n\n$\\ref{{x}}$"
		));
		let layout = LayoutEngine::new().layout(&doc, &Default::default());
		assert_eq!(equation_glyphs(&layout), ["x2(1)", "1"]);
		let (link, _) = layout.blocks[1].links().next().unwrap();
		assert!(
			layout
				.anchor_y(link.url.strip_prefix('#').unwrap())
				.is_some()
		);
	}
}

#[test]
fn equation_tag_in_starred_alignment() {
	for row in [r"a&=1\tag{A}", r"a\tag{A}&=1"] {
		let src = format!(
			"$$\\begin{{align*}}{row}\\label{{a}}\\\\b&=2\\end{{align*}}$$\n\n$\\ref{{a}}$"
		);
		assert_eq!(reviewed_equations(&src), ["a=1b=2(A)", "A"]);
	}
}

#[test]
fn equation_label_after_let() {
	check_equation_macro(r"\def\foo#1{R#1}\let\ref=\foo", r"\ref{7}");
}

#[test]
fn equation_global_macro_survives_group() {
	for cmd in [r"\gdef", r"\global\def"] {
		let source = format!("$${{{cmd}\\ref#1{{R#1}}}}\\ref{{7}}$$");
		assert_eq!(reviewed_equations(&source), ["R7"]);
	}
}

#[test]
fn equation_nested_suppression_stays_local() {
	let src = r"$$\begin{align}a&=\begin{aligned}x&=1\notag\end{aligned}\label{a}\\b&=2\label{b}\end{align}$$";
	assert_eq!(
		reviewed_equations(
			&src.replace(r"\label{a}", "").replace(r"\label{b}", "")
		),
		["a=x=1b=2(1)(2)"]
	);
	assert_eq!(
		reviewed_equations(&format!("{src}\n\n$\\ref{{a}}$ $\\ref{{b}}$")),
		["a=x=1b=2(1)(2)", "1", "2"]
	);
}

#[test]
fn equation_suppression_before_operand() {
	for row in [r"a&=1\notag", r"a&=\notag 1"] {
		let src = format!(
			"$$\\begin{{align}}{row}\\\\b&=2\\label{{b}}\\end{{align}}$$\n\n$\\ref{{b}}$"
		);
		assert_eq!(reviewed_equations(&src), ["a=1b=2(1)", "1"]);
	}
}

#[test]
fn equation_explicit_tag_overrides_suppression() {
	for row in [
		r"a&=1\tag{A}",
		r"a\notag&=1\tag{A}",
		r"a&=1\notag\tag{A}",
		r"a\tag{A}&=1\notag",
	] {
		let src = format!(
			"$$\\begin{{align}}{row}\\label{{a}}\\end{{align}}$$\n\n$\\ref{{a}}$"
		);
		assert_eq!(reviewed_equations(&src), ["a=1(A)", "A"]);
	}
}

#[test]
fn equation_label_in_radical() {
	for body in [r"\sqrt{x}\label{a}", r"\sqrt{x\label{a}}"] {
		let doc = markview_commonmark::parse(format!(
			"$$\\begin{{equation}}{body}\\end{{equation}}$$\n\n$\\ref{{a}}$"
		));
		let layout = LayoutEngine::new().layout(&doc, &Default::default());
		let glyphs = equation_glyphs(&layout);
		assert!(glyphs[0].ends_with("x(1)"));
		assert_eq!((&*glyphs[1], layout.blocks[1].links().count()), ("1", 1));
	}
}

#[test]
fn equation_label_in_fraction_and_scripts() {
	for (expr, nested) in [
		(r"\frac{x}{y}", r"\frac{x\label{a}}{y}"),
		(r"x^2", r"x^{2\label{a}}"),
	] {
		let baseline = reviewed_equations(&format!(
			"$$\\begin{{equation}}{expr}\\label{{a}}\\end{{equation}}$$\n\n$\\ref{{a}}$"
		));
		assert_eq!(baseline[1], "1");
		let doc = markview_commonmark::parse(format!(
			"$$\\begin{{equation}}{nested}\\end{{equation}}$$\n\n$\\ref{{a}}$"
		));
		let layout = LayoutEngine::new().layout(&doc, &Default::default());
		assert_eq!(equation_glyphs(&layout), baseline);
		assert_eq!(layout.blocks[1].links().count(), 1);
	}
}

#[test]
fn equation_explicit_group_limits_macros() {
	for group in [
		r"{\def\ref#1{R#1}\ref{7}}",
		r"\begingroup\def\ref#1{R#1}\ref{7}\endgroup",
	] {
		assert_eq!(reviewed_equations(&format!("$${group}$$")), ["R7"]);
		assert_eq!(
			reviewed_equations(&format!(
				"$$x\\tag{{A}}\\label{{x}}$$\n\n$${group}+\\ref{{x}}$$"
			)),
			["x(A)", "R7+A"]
		);
	}
}

#[test]
fn equation_duplicate_tags_are_invalid() {
	for row in [
		r"x&=1\tag{A}\tag{B}",
		r"x&=1\notag\tag{A}\tag{B}",
		r"x\tag{A}&=1\tag{B}",
	] {
		let doc = markview_commonmark::parse(format!(
			"$$\\begin{{align}}{row}\\end{{align}}$$"
		));
		let layout = LayoutEngine::new().layout(&doc, &Default::default());
		assert_eq!(layout.math_errors, 1, "{row}");
	}
}

#[test]
fn equation_reference_preserves_tag_formatting_commands() {
	assert_eq!(reviewed_equations(r"$$\def\textbf#1{B}\textbf{A}$$"), ["B"]);
	for prefix in ["", r"\def\textbf#1{B}"] {
		let src = format!(
			"$$x\\tag{{\\textbf{{A}}}}\\label{{x}}$$\n\n$${prefix}\\ref{{x}}$$"
		);
		assert_eq!(reviewed_equations(&src), ["x(A)", "A"]);
	}
}

#[test]
fn equation_label_does_not_add_a_text_space() {
	let gap = |body: &str| {
		let doc = markview_commonmark::parse(format!(
			"$$\\begin{{equation}}{body}\\end{{equation}}$$\n\n$\\ref{{x}}$"
		));
		let layout = LayoutEngine::new().layout(&doc, &Default::default());
		assert_eq!(equation_glyphs(&layout)[1], "1");
		let math = layout.blocks[0]
			.layout
			.draws
			.iter()
			.find_map(|draw| match draw {
				Draw::Math { math, .. } => Some(math),
				_ => None,
			})
			.unwrap();
		let pos = |ch: char| {
			math.display
				.items
				.iter()
				.find_map(|item| match item {
					ratex_types::DisplayItem::GlyphPath {
						x,
						char_code,
						..
					} if *char_code == ch as u32 => Some(*x),
					_ => None,
				})
				.unwrap()
		};
		pos('b') - pos('a')
	};
	let ab = gap(r"\text{ab}\label{x}");
	assert!(gap(r"\text{a b}\label{x}") > ab);
	assert_eq!(gap(r"\text{a\label{x}b}"), ab);
}

#[test]
fn equation_trailing_empty_row_does_not_count() {
	for label in ["", r"\label{empty}"] {
		let source = format!(
			"$$\\begin{{align}}a&=1\\\\{label}\\end{{align}}\\begin{{equation}}b\\label{{b}}\\end{{equation}}$$\n\n$\\ref{{b}}$"
		);
		assert_eq!(reviewed_equations(&source), ["a=1(1)b(2)", "2"]);
	}
}

#[test]
fn formula_punctuation_uses_document_advances_and_respects_font_changes() {
	let mut engine = LayoutEngine::new();
	let mut opts = LayoutOptions::default();
	for source in [r"$〖1〗①、。$", r"$$\text{〖1〗①、。}$$"] {
		let doc = markview_commonmark::parse(source);
		let layout = |engine: &mut LayoutEngine, opts: &LayoutOptions| {
			let snapshot = engine.layout(&doc, opts);
			snapshot.blocks[0]
				.layout
				.draws
				.iter()
				.find_map(|d| match d {
					Draw::Math { math, .. } => Some(math.clone()),
					_ => None,
				})
				.unwrap()
		};
		let formula = layout(&mut engine, &opts);
		let glyphs: Vec<_> = formula
			.display
			.items
			.iter()
			.filter_map(|item| match item {
				ratex_types::DisplayItem::GlyphPath { font, x, .. } => {
					Some((font.as_str(), *x))
				}
				_ => None,
			})
			.collect();
		assert_eq!(glyphs.len(), 6);
		for (i, (font, x)) in glyphs.iter().enumerate() {
			assert_eq!(
				*font,
				if i == 1 {
					"Main-Regular"
				} else {
					"CJK-Regular"
				}
			);
			let expected = if i <= 1 { i as f64 } else { i as f64 - 0.5 };
			assert!((x - expected).abs() < 1e-5, "{glyphs:?}");
		}
		opts.fonts.revision += 1;
		assert!(!Arc::ptr_eq(&formula, &layout(&mut engine, &opts)));
	}
}

#[test]
fn replacing_the_sheet_after_a_cached_pass_remeasures_geometry() {
	let doc = markview_commonmark::parse("A paragraph.");
	let mut engine = LayoutEngine::new();
	let mut options = LayoutOptions::default();
	let original = engine.layout(&doc, &options);
	assert_eq!(engine.layout(&doc, &options).reused, 1);
	let change = crate::style::Stylesheet::parse(
		"format_version=4\nversion=1\n[[rule]]\nwhen=['p']\nsize=2.5",
	)
	.unwrap();
	Arc::make_mut(&mut options.stylesheet).merge(&change);
	let changed = engine.layout(&doc, &options);
	assert_eq!(changed.reused, 0);
	assert_ne!(changed.height, original.height);
	assert_eq!(
		changed.height,
		LayoutEngine::new().layout(&doc, &options).height
	);
	assert_eq!(engine.layout(&doc, &options).reused, 1);
}
