use markview_layout::{
	fonts::FontConfig,
	layout::{LayoutEngine, LayoutOptions},
	scene::{Draw, Paint},
	shaping::TextShaper,
	style::{Condition, LinkKind, Stylesheet, chain_set},
};
use std::sync::Arc;

fn options(rules: &str) -> LayoutOptions {
	let mut sheet = (*Stylesheet::bundled(false)).clone();
	sheet.merge(
		&Stylesheet::parse(&format!("format_version=4\nversion=1\n{rules}"))
			.unwrap(),
	);
	LayoutOptions {
		font_size: 18.0,
		width: 800.0,
		stylesheet: Arc::new(sheet),
		fonts: FontConfig::from_faces(
			0x74657874,
			[
				include_bytes!("fonts/NotoSerif-Regular-subset.otf").as_slice(),
				include_bytes!("fonts/NotoSerifCJKsc-Regular-subset.otf")
					.as_slice(),
				include_bytes!("fonts/NotoSansMono-Regular-subset.otf")
					.as_slice(),
				include_bytes!("fonts/NotoSansMonoCJKsc-Regular-subset.otf")
					.as_slice(),
			]
			.into_iter()
			.map(|data| parley::fontique::Blob::new(Arc::new(data)))
			.collect(),
		),
		..Default::default()
	}
}

#[test]
fn document_links_carry_their_target_kind_condition() {
	let source = "\
[web](https://example.com)

[local](notes.md)

[anchor](#section)

[mail](mailto:a@b.example)

[other](ftp://example.com)";
	let doc = markview_commonmark::parse(source);
	let snapshot = LayoutEngine::new().layout(
		&doc,
		&options(
			"[[rule]]\nwhen=['link','link_local']\ndecoration=['dashed-underline']",
		),
	);
	let expected = [
		Condition::LinkWeb,
		Condition::LinkLocal,
		Condition::LinkAnchor,
		Condition::LinkEmail,
		Condition::LinkOther,
	];
	assert_eq!(snapshot.blocks.len(), expected.len());
	for (block, expected) in snapshot.blocks.iter().zip(expected) {
		let mut glyphs = 0;
		for draw in &block.layout.draws {
			if let Draw::Glyph(glyph) = draw {
				let Paint::Cascade(chain, _) = glyph.paint else {
					panic!(
						"link glyph keeps a cascaded paint: {:?}",
						glyph.paint
					);
				};
				let set = chain_set(chain);
				assert!(set.contains(Condition::Link));
				assert!(set.contains(expected), "{expected:?}: {set:?}");
				glyphs += 1;
			}
		}
		assert!(glyphs > 0);
		if expected == Condition::LinkLocal {
			assert!(block.layout.draws.iter().any(
				|draw| matches!(draw, Draw::Rect(rect, _) if rect.h == 1.0)
			));
		}
	}
	// The public classifier agrees with what layout entered into each chain.
	for (url, expected) in [
		("https://example.com", LinkKind::Web),
		("notes.md", LinkKind::Local),
		("#section", LinkKind::Anchor),
		("mailto:a@b.example", LinkKind::Email),
		("ftp://example.com", LinkKind::Other),
	] {
		assert_eq!(LinkKind::classify(url).condition(), expected.condition());
	}
}

const DASH: f32 = 3.0;
const PERIOD: f32 = 5.0;

fn merge_touching(mut spans: Vec<(f32, f32)>) -> Vec<(f32, f32)> {
	spans.sort_by(|a, b| a.0.total_cmp(&b.0));
	let mut out: Vec<(f32, f32)> = Vec::new();
	for (x, width) in spans {
		if let Some((last_x, last_width)) = out.last_mut()
			&& (x - (*last_x + *last_width)).abs() < 0.001
		{
			*last_width = x + width - *last_x;
		} else {
			out.push((x, width));
		}
	}
	out
}

/// The dashed spans expected from intersecting the allowed underline spans
/// with one fixed periodic phase anchored at `origin`.
fn expected_dashes(spans: &[(f32, f32)], origin: f32) -> Vec<(f32, f32)> {
	let mut out = Vec::new();
	for &(span_x, span_width) in spans {
		let left = span_x;
		let right = span_x + span_width;
		let first = ((left - origin) / PERIOD).floor() as i64 - 1;
		let last = ((right - origin) / PERIOD).ceil() as i64 + 1;
		for index in first..=last {
			let dash_left = origin + index as f32 * PERIOD;
			let dash_right = dash_left + DASH;
			let start = dash_left.max(left);
			let end = dash_right.min(right);
			if end > start + 0.0001 {
				out.push((start, end - start));
			}
		}
	}
	merge_touching(out)
}

fn link_underline(
	source: &str,
	decoration: &str,
) -> (markview_layout::scene::LayoutSnapshot, Vec<(f32, f32)>) {
	let snapshot = LayoutEngine::new().layout(
		&markview_commonmark::parse(source),
		&options(&format!(
			"[[rule]]\nwhen=['link']\ncolor='#123456'\ndecoration=['{decoration}']"
		)),
	);
	let spans = snapshot.blocks[0]
		.layout
		.draws
		.iter()
		.filter_map(|draw| match draw {
			Draw::Rect(rect, _) if rect.h == 1.0 => Some((rect.x, rect.w)),
			_ => None,
		})
		.collect();
	(snapshot, merge_touching(spans))
}

fn assert_matches(actual: &[(f32, f32)], expected: &[(f32, f32)]) {
	assert_eq!(actual.len(), expected.len(), "{actual:?} != {expected:?}");
	for ((ax, aw), (ex, ew)) in actual.iter().zip(expected) {
		assert!((ax - ex).abs() < 0.02, "{actual:?} != {expected:?}");
		assert!((aw - ew).abs() < 0.02, "{actual:?} != {expected:?}");
	}
}

#[test]
fn inline_dashed_underlines_keep_one_continuous_phase() {
	let source = "[abcdeabcdeabcdeabcde](https://example.com)";
	let (dashed, dashes) = link_underline(source, "dashed-underline");
	let (_, solid) = link_underline(source, "underline");
	let layout = &dashed.blocks[0].layout;
	assert!(layout.text[0].clusters.len() > 1);
	let origin = layout.text[0].clusters.at(0).rect.x;
	let expected = expected_dashes(&solid, origin);
	assert!(expected.len() >= 4, "{expected:?}");
	assert_matches(&dashes, &expected);
	// No descenders: dashes stay whole and separated by the 2px gap.
	for pair in dashes.windows(2) {
		assert!((pair[0].1 - DASH).abs() < 0.01, "{pair:?}");
		assert!(
			(pair[1].0 - (pair[0].0 + pair[0].1) - (PERIOD - DASH)).abs()
				< 0.01,
			"{pair:?}"
		);
	}
}

#[test]
fn dashed_underlines_skip_descenders_without_restarting_phase() {
	let source = "[Agyp](https://example.com)";
	let (dashed, dashes) = link_underline(source, "dashed-underline");
	let (_, solid) = link_underline(source, "underline");
	assert!(
		solid.len() > 1,
		"the descenders must split the solid underline: {solid:?}"
	);
	let layout = &dashed.blocks[0].layout;
	let origin = layout.text[0].clusters.at(0).rect.x;
	let expected = expected_dashes(&solid, origin);
	assert_matches(&dashes, &expected);
	for (x, width) in &dashes {
		assert!(solid.iter().any(|(sx, sw)| {
			*x >= *sx - 0.01 && *x + *width <= *sx + *sw + 0.01
		}));
	}
}

#[test]
fn solid_underlines_merge_continuous_plain_text() {
	let (_, solids) =
		link_underline("[abcde](https://example.com)", "underline");
	assert_eq!(solids.len(), 1, "{solids:?}");
}

fn label_underline(text: &str, decoration: &str, x: f32) -> Vec<(f32, f32)> {
	let opts = options(&format!(
		"[[rule]]\nwhen=['body']\ndecoration=['{decoration}']"
	));
	let mut shaper = TextShaper::with_fonts(opts.fonts);
	shaper.set_stylesheet(opts.stylesheet);
	let appearance = shaper.appearance.clone();
	let (draws, _, _) =
		shaper.label_runs(text, 18.0, x, 100.0, &appearance, Paint::Text, None);
	let spans = draws
		.into_iter()
		.filter_map(|draw| match draw {
			Draw::Rect(rect, _) if rect.h == 1.0 => Some((rect.x, rect.w)),
			_ => None,
		})
		.collect();
	merge_touching(spans)
}

#[test]
fn label_runs_share_the_continuous_dashed_pattern() {
	let solid = label_underline("abcdeabcdeabcde", "underline", 10.0);
	let dashes = label_underline("abcdeabcdeabcde", "dashed-underline", 10.0);
	let expected = expected_dashes(&solid, 10.0);
	assert!(expected.len() >= 4, "{expected:?}");
	assert_matches(&dashes, &expected);
}

#[test]
fn label_dashes_skip_descenders_without_restarting_phase() {
	let solid = label_underline("Agyp", "underline", 10.0);
	let dashes = label_underline("Agyp", "dashed-underline", 10.0);
	assert!(solid.len() > 1, "{solid:?}");
	let expected = expected_dashes(&solid, 10.0);
	assert_matches(&dashes, &expected);
}
