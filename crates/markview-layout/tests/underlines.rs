use markview_layout::{
	fonts::FontConfig,
	layout::{LayoutEngine, LayoutOptions},
	scene::{Draw, Glyph, LayoutSnapshot, Paint, Rect},
	shaping::TextShaper,
	style::{CjkType, Stylesheet},
};
use skrifa::{
	GlyphId, MetadataProvider,
	instance::{NormalizedCoord, Size},
};
use std::sync::Arc;

fn options(rules: &str, size: f32, width: f32) -> LayoutOptions {
	let mut sheet = (*Stylesheet::bundled(false)).clone();
	sheet.set_cjk_type(CjkType::Sc);
	sheet.merge(
		&Stylesheet::parse(&format!("format_version=4\nversion=1\n{rules}"))
			.unwrap(),
	);
	LayoutOptions {
		font_size: size,
		width,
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

fn layout(source: &str, rules: &str, size: f32, width: f32) -> LayoutSnapshot {
	LayoutEngine::new().layout(
		&markview_commonmark::parse(source),
		&options(rules, size, width),
	)
}

fn glyphs(snapshot: &LayoutSnapshot) -> Vec<Glyph> {
	snapshot.blocks[0]
		.layout
		.draws
		.iter()
		.filter_map(|draw| match draw {
			Draw::Glyph(glyph) => Some(glyph),
			_ => None,
		})
		.collect()
}

fn decoration_rects(snapshot: &LayoutSnapshot) -> Vec<Rect> {
	snapshot.blocks[0]
		.layout
		.draws
		.iter()
		.filter_map(|draw| match draw {
			Draw::Rect(rect, _) => Some(rect),
			_ => None,
		})
		.collect()
}

fn ink(glyph: &Glyph) -> Option<Rect> {
	let font =
		skrifa::FontRef::from_index(glyph.font.data.data(), glyph.font.index)
			.unwrap();
	let coords: Vec<_> = glyph
		.coords
		.iter()
		.map(|&v| NormalizedCoord::from_bits(v))
		.collect();
	let bounds = font
		.glyph_metrics(Size::new(glyph.size), &coords[..])
		.bounds(GlyphId::new(u32::from(glyph.id)))?;
	(bounds.x_max > bounds.x_min && bounds.y_max > bounds.y_min).then_some(
		Rect {
			x: glyph.x + bounds.x_min,
			y: glyph.y - bounds.y_max,
			w: bounds.x_max - bounds.x_min,
			h: bounds.y_max - bounds.y_min,
		},
	)
}

#[test]
fn underline_band_follows_font_size_and_baseline() {
	for (size, offset, thickness) in
		[(12.0, 1.2, 1.0), (24.0, 2.4, 1.2), (40.0, 4.0, 2.0)]
	{
		let snapshot = layout(
			"abc",
			"[[rule]]\nwhen=['body']\ndecoration=['underline']",
			size,
			800.0,
		);
		let rects = decoration_rects(&snapshot);
		assert_eq!(rects.len(), 1, "{size}");
		let glyphs = glyphs(&snapshot);
		let glyph = &glyphs[0];
		assert!((rects[0].y - (glyph.y + offset)).abs() < 0.01, "{size}");
		assert!((rects[0].h - thickness).abs() < 0.01, "{size}");
	}
}

#[test]
fn underline_skips_descender_ink_with_a_clearance() {
	let rules = "[[rule]]\nwhen=['body']\ndecoration=['underline']";
	let snapshot = layout("Agyp", rules, 24.0, 800.0);
	let rects = decoration_rects(&snapshot);
	assert!(rects.len() > 1, "the descenders split the underline");
	let glyphs = glyphs(&snapshot);
	let band = rects[0].y..rects[0].y + rects[0].h;
	let mut skipped = 0;
	for glyph in &glyphs {
		let Some(ink) = ink(glyph) else {
			continue;
		};
		if ink.y + ink.h <= band.start || ink.y >= band.end {
			continue;
		}
		skipped += 1;
		for rect in &rects {
			let crossing = Rect {
				y: band.start,
				h: band.end - band.start,
				..ink
			};
			assert!(
				rect.x + rect.w <= crossing.x + 0.01
					|| rect.x >= crossing.x + crossing.w - 0.01,
				"underline {rect:?} crosses glyph ink {crossing:?}"
			);
		}
	}
	assert!(skipped > 0);
	// 'A' still has a rule beneath it; the gaps stay around descenders only.
	let first = &glyphs[0];
	assert!(rects.iter().any(|rect| {
		let x = first.x + first.size * 0.5;
		rect.y > first.y && rect.x <= x && rect.x + rect.w >= x
	}));
}

#[test]
fn plain_text_and_cjk_runs_merge_into_one_continuous_underline() {
	let rules = "[[rule]]\nwhen=['body']\ndecoration=['underline']";
	for source in ["abcde", "中文中文中文中文", "中文API文字中文"]
	{
		let snapshot = layout(source, rules, 24.0, 800.0);
		let rects = decoration_rects(&snapshot);
		assert_eq!(rects.len(), 1, "{source}: {rects:?}");
		let clusters = &snapshot.blocks[0].layout.text[0].clusters;
		let left = clusters
			.iter()
			.map(|c| c.rect.x)
			.fold(f32::INFINITY, f32::min);
		let right = clusters
			.iter()
			.map(|c| c.rect.x + c.rect.w)
			.fold(f32::NEG_INFINITY, f32::max);
		assert!((rects[0].x - left).abs() < 0.01, "{source}");
		assert!(
			(rects[0].x + rects[0].w - right).abs() < 0.05,
			"{source}: {} versus {right}",
			rects[0].x + rects[0].w
		);
	}
}

#[test]
fn cjk_strokes_never_split_the_underline_around_a_descender() {
	let rules = "[[rule]]\nwhen=['body']\ndecoration=['underline']";
	let source = "中文g中文";
	let snapshot = layout(source, rules, 24.0, 800.0);
	let rects = decoration_rects(&snapshot);
	let clusters = &snapshot.blocks[0].layout.text[0].clusters;
	assert_eq!(clusters.len(), 5);
	let g = clusters.at(2).rect;
	for segment in &rects {
		assert!(
			segment.x + segment.w <= g.x + 0.01
				|| segment.x >= g.x + g.w - 0.01,
			"underline stays off the Latin descender: {segment:?} vs {g:?}"
		);
	}
	let left = clusters.at(0).rect.x;
	let left_end = clusters.at(1).rect.x + clusters.at(1).rect.w;
	let right = clusters.at(3).rect.x;
	let right_end = clusters.at(4).rect.x + clusters.at(4).rect.w;
	assert!(rects.len() >= 2);
	assert!((rects[0].x - left).abs() < 0.01);
	assert!((rects[0].x + rects[0].w - left_end).abs() < 0.01);
	let last = rects.last().unwrap();
	assert!((last.x - right).abs() < 0.01);
	assert!((last.x + last.w - right_end).abs() < 0.01);
}

#[test]
fn strikethrough_keeps_its_original_geometry_and_does_not_skip() {
	let rules = "[[rule]]\nwhen=['body']\ndecoration=['line-through']";
	let snapshot = layout("Agyp", rules, 24.0, 800.0);
	let rects = decoration_rects(&snapshot);
	let glyphs = glyphs(&snapshot);
	assert_eq!(rects.len(), glyphs.len());
	let baseline = glyphs[0].y;
	for (rect, glyph) in rects.iter().zip(&glyphs) {
		assert_eq!(rect.h, 1.0);
		assert!((rect.y - (baseline - 24.0 * 0.3)).abs() < 0.01);
		assert!(rect.x <= glyph.x + 0.01);
	}
	let total: f32 = rects.iter().map(|r| r.w).sum();
	let span = rects.last().unwrap().x + rects.last().unwrap().w - rects[0].x;
	assert!((total - span).abs() < 0.01);
}

#[test]
fn combined_decorations_skip_only_the_underline() {
	let rules =
		"[[rule]]\nwhen=['body']\ndecoration=['underline','line-through']";
	let snapshot = layout("Agyp", rules, 24.0, 800.0);
	let rects = decoration_rects(&snapshot);
	let glyphs = glyphs(&snapshot);
	let strikethrough: Vec<_> = rects.iter().filter(|r| r.h == 1.0).collect();
	let underline: Vec<_> = rects.iter().filter(|r| r.h > 1.0).collect();
	assert_eq!(strikethrough.len(), glyphs.len(), "{rects:?}");
	assert!(!underline.is_empty(), "{rects:?}");
	assert!(underline.len() < strikethrough.len(), "{rects:?}");
}

#[test]
fn labels_share_the_same_underline_skipping_and_cjk_continuity() {
	let opts = options(
		"[[rule]]\nwhen=['body']\ndecoration=['underline']",
		24.0,
		800.0,
	);
	let mut shaper = TextShaper::with_fonts(opts.fonts);
	shaper.set_stylesheet(opts.stylesheet);
	let appearance = shaper.appearance.clone();
	let draw = |shaper: &mut TextShaper, text: &str| {
		let (draws, _, _) = shaper.label_runs(
			text,
			24.0,
			10.0,
			100.0,
			&appearance,
			Paint::Text,
			None,
		);
		draws
			.into_iter()
			.filter_map(|draw| match draw {
				Draw::Rect(rect, _) => Some(rect),
				_ => None,
			})
			.collect::<Vec<_>>()
	};
	let latin = draw(&mut shaper, "Agyp");
	assert!(latin.len() > 1);
	assert!(latin.iter().all(|r| (r.y - 102.4).abs() < 0.01));
	let cjk = draw(&mut shaper, "中文中文");
	assert_eq!(cjk.len(), 1);
	assert!((cjk[0].x - 10.0).abs() < 0.01);
}
