use markview_layout::{
	background::Direct,
	fonts::FontConfig,
	layout::{LayoutEngine, LayoutOptions},
	style::Stylesheet,
};
use markview_render::{Renderer, Theme, View};
use std::{collections::HashMap, sync::Arc, time::Duration};

fn fonts() -> FontConfig {
	FontConfig::from_faces(
		0x72656e646572,
		[
			include_bytes!(
				"../../markview-layout/tests/fonts/NotoSerif-Regular-subset.otf"
			)
			.as_slice(),
			include_bytes!(
				"../../markview-layout/tests/fonts/NotoSans-Bold-subset.otf"
			)
			.as_slice(),
			include_bytes!(
				"../../markview-layout/tests/fonts/NotoSansMono-Regular-subset.otf"
			)
			.as_slice(),
		]
		.into_iter()
		.map(|data| parley::fontique::Blob::new(Arc::new(data)))
		.collect(),
	)
}

fn view<'a>(
	theme: Theme,
	scale: f32,
	horizontal: &'a HashMap<(usize, usize), f32>,
) -> View<'a> {
	View {
		width: (400.0 * scale) as u32,
		height: (500.0 * scale) as u32,
		scale,
		left: 20.0,
		top: 20.0,
		bottom: 20.0,
		scroll: 0.0,
		theme,
		horizontal,
		selection: None,
		revision: 1,
		right: 0.0,
		hovered_link: None,
		held_overflow: None,
	}
}

#[test]
fn markdown_renders_visible_and_identical_cached_frames() -> anyhow::Result<()>
{
	markdown_frames(None)
}

#[test]
#[ignore = "Requires a GLES driver and Vulkan disabled; run explicitly in ARM Linux CI"]
fn gles_renders_markdown() -> anyhow::Result<()> {
	markdown_frames(Some(wgpu::Backend::Gl))
}

fn markdown_frames(
	expected_backend: Option<wgpu::Backend>,
) -> anyhow::Result<()> {
	let doc = markview_commonmark::parse(
		"# Rendering\n\nA paragraph with $x^2$.\n\n- first\n- second\n\n```rust\nlet answer = 42;\n```\n",
	);
	let mut engine =
		LayoutEngine::with_executor(Arc::new(Direct), Arc::new(|| {}));
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	eprintln!("Render test adapter: {}", renderer.adapter_name);
	if let Some(expected) = expected_backend {
		assert_eq!(renderer.backend, expected);
	}
	let horizontal = HashMap::new();
	for (theme, scale) in [(Theme::Light, 1.0), (Theme::Dark, 1.25)] {
		let sheet = Stylesheet::bundled(theme == Theme::Dark);
		renderer.set_stylesheet(sheet.clone());
		let options = LayoutOptions {
			width: 360.0,
			fonts: fonts(),
			stylesheet: sheet,
			..Default::default()
		};
		let snapshot = engine.layout(&doc, &options);
		let snapshot = if engine.wait_highlights() {
			engine.layout(&doc, &options)
		} else {
			snapshot
		};
		let view = view(theme, scale, &horizontal);
		let target = renderer.offscreen(view.width, view.height);
		let submission = renderer.render(
			&snapshot,
			&view,
			&[],
			&target.create_view(&Default::default()),
		)?;
		renderer.wait(Some(submission))?;
		let first = renderer.read_pixels(&target)?;
		assert_eq!((first.width, first.height), (view.width, view.height));
		let background = &first.rgba[..4];
		let visible = first
			.rgba
			.as_chunks::<4>()
			.0
			.iter()
			.filter(|p| p.as_slice() != background)
			.count();
		assert!(visible > 1000, "Markdown frame is empty: {visible} pixels");
		let cached = engine.layout(&doc, &options);
		assert_eq!(cached.reused, cached.blocks.len());
		let submission = renderer.render(
			&cached,
			&view,
			&[],
			&target.create_view(&Default::default()),
		)?;
		renderer.wait(Some(submission))?;
		assert_eq!(first.rgba, renderer.read_pixels(&target)?.rgba);
	}
	Ok(())
}

#[test]
fn small_dark_glyph_edges_gain_contrast_in_linear_light() -> anyhow::Result<()>
{
	fn linear(channel: u8) -> f32 {
		let value = f32::from(channel) / 255.0;
		if value <= 0.04045 {
			value / 12.92
		} else {
			((value + 0.055) / 1.055).powf(2.4)
		}
	}

	let doc = markview_commonmark::parse("Thin strokes and rounded letters.");
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	let horizontal = HashMap::new();
	for (scale, edge_gain) in
		[(1.0, 0.28..0.35), (1.25, 0.23..0.29), (2.0, 0.13..0.19)]
	{
		let view = view(Theme::Light, scale, &horizontal);
		let target = renderer.offscreen(view.width, view.height);
		let mut frames = Vec::new();
		for (fg, bg) in [("283343", "F9FAFC"), ("FFFFFF", "000000")] {
			let mut sheet = (*Stylesheet::bundled(false)).clone();
			sheet.merge(&Stylesheet::parse(&format!(
				"format_version=4\nversion=1\n[[rule]]\nwhen=['body']\ncolor='#{fg}'\nbackground='#{bg}'"
			))?);
			let sheet = Arc::new(sheet);
			let snapshot = LayoutEngine::new().layout(
				&doc,
				&LayoutOptions {
					width: 360.,
					font_size: 18.,
					fonts: fonts(),
					stylesheet: sheet.clone(),
					..Default::default()
				},
			);
			renderer.set_stylesheet(sheet);
			let submission = renderer.render(
				&snapshot,
				&view,
				&[],
				&target.create_view(&Default::default()),
			)?;
			renderer.wait(Some(submission))?;
			frames.push(renderer.read_pixels(&target)?.rgba);
		}
		let mut edge_pixels = 0;
		let paper = linear(0xf9);
		let ink = linear(0x28);
		for (dark, white) in frames[0]
			.as_chunks::<4>()
			.0
			.iter()
			.zip(frames[1].as_chunks::<4>().0)
		{
			// White on black exposes the raw mask. The light reader palette
			// exposes its corrected coverage through the same linear blend.
			let coverage = linear(white[0]);
			let boost = (paper - linear(dark[0])) / (paper - ink) - coverage;
			if white[0] == 0 || white[0] == 255 {
				assert!(boost.abs() < 0.012, "{scale}×: {dark:?} {white:?}");
			} else {
				assert!(boost > -0.012, "{scale}×: {dark:?} {white:?}");
				// A half-covered stroke should gain appreciable contrast at
				// every scale, with a gentler adjustment on denser displays.
				if (0.45..0.55).contains(&coverage) {
					assert!(edge_gain.contains(&boost), "{scale}×: {boost}");
					edge_pixels += 1;
				}
			}
		}
		assert!(edge_pixels > 10, "{scale}×: {edge_pixels} edges");
	}
	Ok(())
}

#[test]
fn merged_table_borders_have_single_stroke_coverage_at_every_scale()
-> anyhow::Result<()> {
	use markview_layout::{scene::Draw, style::Condition};
	let doc = markview_commonmark::parse(concat!(
		"+-------+-------+-------+\n",
		"| Wide          | Tall  |\n",
		"+-------+-------+       +\n",
		"| Left  | Mid   | cell  |\n",
		"+       +-------+-------+\n",
		"| cell  | Wide again    |\n",
		"+-------+-------+-------+\n",
	));
	let mut sheet = (*Stylesheet::bundled(false)).clone();
	sheet.merge(&Stylesheet::parse(concat!(
		"format_version=4\nversion=1\n",
		"[[rule]]\nwhen=['body']\nbackground='#FFFFFF'\n",
		"[[rule]]\nwhen=['table','cell']\nborder_width=2\n",
		"border_color='#00000080'\nbackground='#FFFFFF'\n",
	))?);
	let sheet = Arc::new(sheet);
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	renderer.set_stylesheet(sheet.clone());
	let options = LayoutOptions {
		width: 360.,
		fonts: fonts(),
		stylesheet: sheet,
		..Default::default()
	};
	let snapshot = LayoutEngine::new().layout(&doc, &options).flattened();
	let cells: Vec<_> = snapshot.blocks[0]
		.layout
		.draws
		.iter()
		.filter_map(|draw| match draw {
			Draw::Box {
				rect,
				condition: Condition::Cell,
				..
			} => Some(rect),
			_ => None,
		})
		.collect();
	assert_eq!(cells.len(), 5);
	let horizontal = HashMap::new();
	for scale in [1., 1.25, 1.5, 2.] {
		let view = view(Theme::Light, scale, &horizontal);
		let target = renderer.offscreen(view.width, view.height);
		let submission = renderer.render(
			&snapshot,
			&view,
			&[],
			&target.create_view(&Default::default()),
		)?;
		renderer.wait(Some(submission))?;
		let pixels = renderer.read_pixels(&target)?;
		let x = ((cells[0].x + cells[0].w / 2. + view.left) * scale) as u32;
		let y = ((cells[0].y + 0.5 + view.top) * scale) as u32;
		// The outer edge provides one stroke's sRGB intensity.
		let single = pixels.rgba[(y * pixels.width + x) as usize * 4];
		assert!(single > 0 && single < 255);
		let darkness = f32::from(255 - single);
		let mut checked = 0;
		for a in &cells {
			for b in &cells {
				let overlap_x = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
				let overlap_y = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
				let sample = if (a.y + a.h - b.y).abs() < 0.001
					&& overlap_x > 0.001
				{
					Some((a.x.max(b.x) + overlap_x / 2., b.y, true))
				} else if (a.x + a.w - b.x).abs() < 0.001 && overlap_y > 0.001 {
					Some((b.x, a.y.max(b.y) + overlap_y / 2., false))
				} else {
					None
				};
				let Some((x, y, horizontal)) = sample else {
					continue;
				};
				let x = ((x + view.left) * scale).floor() as u32;
				let y = ((y + view.top) * scale).floor() as u32;
				let mut coverage = 0;
				for offset in -8..=8 {
					let (x, y) = if horizontal {
						(x, y.checked_add_signed(offset).unwrap())
					} else {
						(x.checked_add_signed(offset).unwrap(), y)
					};
					let at = (y * pixels.width + x) as usize * 4;
					let pixel = &pixels.rgba[at..at + 4];
					// A translucent stroke exposes any accidental second paint.
					assert!(
						pixel[0] >= single.saturating_sub(1),
						"border painted twice: {pixel:?}"
					);
					coverage += 255 - u32::from(pixel[0]);
				}
				assert!(
					(coverage as f32 - darkness * 2. * scale).abs() <= darkness,
					"scale={scale}: border coverage {coverage} at ({x}, {y})"
				);
				checked += 1;
			}
		}
		assert_eq!(checked, 8);
	}
	Ok(())
}

#[test]
fn segmented_borders_stay_below_cell_text_with_zero_padding()
-> anyhow::Result<()> {
	let doc = markview_commonmark::parse(concat!(
		"+-------+-------+\n",
		"| HHHH  | Top   |\n",
		"+       +-------+\n",
		"|       | Mid   |\n",
		"+       +-------+\n",
		"|       | Last  |\n",
		"+-------+-------+\n",
	));
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	let mut frames = Vec::new();
	let horizontal = HashMap::new();
	let view = view(Theme::Light, 1., &horizontal);
	let mut tall = Default::default();
	for widths in [[0, 0, 0], [8, 12, 16]] {
		let mut sheet = (*Stylesheet::bundled(false)).clone();
		sheet.merge(&Stylesheet::parse(&format!(concat!(
			"format_version=4\nversion=1\n",
			"[[rule]]\nwhen=['body']\ncolor='#000000'\nbackground='#FFFFFF'\n",
			"[[rule]]\nwhen=['table','cell']\npadding=0\nborder_width={}\nborder_color='#FF0000'\n",
			"[[rule]]\nwhen=['table','first_child','cell']\nborder_width={}\n",
			"[[rule]]\nwhen=['table','last_child','cell']\nborder_width={}\n",
		), widths[0], widths[1], widths[2]))?);
		let sheet = Arc::new(sheet);
		renderer.set_stylesheet(sheet.clone());
		let snapshot = LayoutEngine::new()
			.layout(
				&doc,
				&LayoutOptions {
					width: 360.,
					font_size: 36.,
					fonts: fonts(),
					stylesheet: sheet,
					..Default::default()
				},
			)
			.flattened();
		tall = snapshot.blocks[0]
			.layout
			.draws
			.iter()
			.find_map(|draw| match draw {
				markview_layout::scene::Draw::Box {
					rect,
					condition: markview_layout::style::Condition::Cell,
					..
				} => Some(rect),
				_ => None,
			})
			.unwrap();
		let target = renderer.offscreen(view.width, view.height);
		let submission = renderer.render(
			&snapshot,
			&view,
			&[],
			&target.create_view(&Default::default()),
		)?;
		renderer.wait(Some(submission))?;
		frames.push(renderer.read_pixels(&target)?.rgba);
	}
	let mut checked = 0;
	for y in (tall.y + view.top).ceil() as u32
		..(tall.y + tall.h + view.top).floor() as u32
	{
		for x in (tall.x + view.left).ceil() as u32
			..(tall.x + view.left + 12.).floor() as u32
		{
			let at = (y * view.width + x) as usize * 4;
			if frames[0][at..at + 3].iter().all(|&c| c < 20) {
				assert!(
					frames[1][at] <= frames[0][at].saturating_add(2),
					"a border covered text at ({x}, {y})"
				);
				checked += 1;
			}
		}
	}
	assert!(
		checked > 10,
		"the glyph must overlap the border strip: {checked}, {tall:?}"
	);
	Ok(())
}

/// A prewarm pass prepares the screenful below, which the reader is not
/// looking at. It must still fill the atlases, and it must leave both the
/// frame and the paint order of the next one exactly as they were.
#[test]
fn prewarm_prepares_atlases_without_a_frame() -> anyhow::Result<()> {
	let source = (0..40)
		.map(|i| {
			format!(
				"# Heading {i}\n\nParagraph number {i} with $x^{{{i}}}$.\n\n"
			)
		})
		.collect::<String>();
	let doc = markview_commonmark::parse(source.as_str());
	let mut engine =
		LayoutEngine::with_executor(Arc::new(Direct), Arc::new(|| {}));
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	let sheet = Stylesheet::bundled(false);
	renderer.set_stylesheet(sheet.clone());
	let options = LayoutOptions {
		width: 360.0,
		fonts: fonts(),
		stylesheet: sheet,
		..Default::default()
	};
	let snapshot = engine.layout(&doc, &options);
	let horizontal = HashMap::new();
	let view = view(Theme::Light, 1.0, &horizontal);
	let target = renderer.offscreen(view.width, view.height);
	let submission = renderer.render(
		&snapshot,
		&view,
		&[],
		&target.create_view(&Default::default()),
	)?;
	renderer.wait(Some(submission))?;
	let frame = renderer.read_pixels(&target)?.rgba;
	assert!(renderer.vertices() > 0, "the frame emitted no vertices");
	let rasterized = renderer.raster_stats().rasterized;
	renderer.prewarm(&snapshot, &view, Duration::from_millis(20));
	assert!(
		renderer.raster_stats().rasterized > rasterized,
		"the prewarm pass rasterized nothing"
	);
	assert_eq!(
		renderer.vertices(),
		0,
		"the prewarm pass emitted vertices for a frame it discards"
	);
	let submission = renderer.render(
		&snapshot,
		&view,
		&[],
		&target.create_view(&Default::default()),
	)?;
	renderer.wait(Some(submission))?;
	assert_eq!(frame, renderer.read_pixels(&target)?.rgba);
	Ok(())
}

/// A hover preview is composed from the scene itself, scaled into its card by
/// the pass viewport, and it must leave the frame below it untouched.
#[test]
fn preview_scene_composes_above_the_frame_only_in_its_rect()
-> anyhow::Result<()> {
	let doc = markview_commonmark::parse(
		"# Preview\n\nA paragraph of text the hover card shows small, with enough words to fill the card.\n\n- first\n- second\n",
	);
	let mut engine =
		LayoutEngine::with_executor(Arc::new(Direct), Arc::new(|| {}));
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	let sheet = Stylesheet::bundled(false);
	renderer.set_stylesheet(sheet.clone());
	let options = LayoutOptions {
		width: 360.0,
		fonts: fonts(),
		stylesheet: sheet,
		..Default::default()
	};
	let snapshot = engine.layout(&doc, &options);
	let horizontal = HashMap::new();
	let empty = markview_layout::scene::LayoutSnapshot::default();
	let frame = view(Theme::Light, 1.0, &horizontal);
	let target = renderer.offscreen(frame.width, frame.height);
	let view = target.create_view(&Default::default());
	let rect = markview_layout::scene::Rect {
		x: 40.0,
		y: 300.0,
		w: 200.0,
		h: 125.0,
	};
	let preview = markview_render::Preview {
		interaction: None,
		snapshot: &snapshot,
		scroll: 0.0,
		rect,
		theme: Theme::Light,
		horizontal: &horizontal,
	};
	renderer.render(&empty, &frame, &[], &view)?;
	renderer.wait(None)?;
	let plain = renderer.read_pixels(&target)?.rgba;
	renderer.render_with_preview(&empty, &frame, &[], Some(&preview), &view)?;
	renderer.wait(None)?;
	let composed = renderer.read_pixels(&target)?.rgba;
	let width = frame.width as usize;
	let background = &plain[..4];
	let inside = |i: usize| {
		let x = (i % width) as f32;
		let y = (i / width) as f32;
		rect.contains(x, y)
	};
	let changed = composed
		.as_chunks::<4>()
		.0
		.iter()
		.enumerate()
		.filter(|(i, pixel)| inside(*i) && pixel.as_slice() != background)
		.count();
	assert!(changed > 500, "the preview scene drew nothing: {changed}");
	for (i, (before, after)) in plain
		.as_chunks::<4>()
		.0
		.iter()
		.zip(composed.as_chunks::<4>().0)
		.enumerate()
	{
		if !inside(i) {
			assert_eq!(
				before, after,
				"the preview touched the frame at pixel {i}"
			);
		}
	}
	// Closing the card releases the layer; the next frame is the plain one.
	renderer.render(&empty, &frame, &[], &view)?;
	renderer.wait(None)?;
	assert_eq!(plain, renderer.read_pixels(&target)?.rgba);
	Ok(())
}

fn render_formula(
	source: &str,
	options: &LayoutOptions,
) -> anyhow::Result<(
	markview_layout::scene::LayoutSnapshot,
	markview_render::Readback,
)> {
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	renderer.set_fonts(options.fonts.clone());
	renderer.set_stylesheet(options.stylesheet.clone());
	let snapshot = LayoutEngine::new()
		.layout(&markview_commonmark::parse(source), options);
	assert_eq!(snapshot.math_errors, 0);
	let horizontal = HashMap::new();
	let view = view(Theme::Light, 1., &horizontal);
	let target = renderer.offscreen(view.width, view.height);
	let submission = renderer.render(
		&snapshot,
		&view,
		&[],
		&target.create_view(&Default::default()),
	)?;
	renderer.wait(Some(submission))?;
	Ok((snapshot, renderer.read_pixels(&target)?))
}

#[test]
fn right_aligned_equation_tags_follow_the_view_left_offset()
-> anyhow::Result<()> {
	let rightmost = |aligned| -> anyhow::Result<usize> {
		let mut sheet = (*Stylesheet::bundled(false)).clone();
		if aligned {
			sheet.merge(
				&Stylesheet::named_rules("right-align-equation-numbers")
					.unwrap(),
			);
		}
		let options = LayoutOptions {
			width: 360.,
			font_size: 24.,
			fonts: fonts(),
			stylesheet: Arc::new(sheet),
			..Default::default()
		};
		let (_, frame) = render_formula(r"$$x\tag{A}$$", &options)?;
		Ok(frame
			.rgba
			.as_chunks::<4>()
			.0
			.iter()
			.enumerate()
			.filter(|(_, p)| p[..3].iter().all(|&v| v < 180))
			.map(|(i, _)| i % frame.width as usize)
			.max()
			.unwrap())
	};
	// The test view has a 20px left inset.
	assert!((370..380).contains(&rightmost(true)?));
	assert!((200..260).contains(&rightmost(false)?));
	Ok(())
}

#[test]
fn formula_punctuation_draws_ink() -> anyhow::Result<()> {
	let face = include_bytes!(
		"../../markview-layout/tests/fonts/NotoSansCJKsc-Regular-subset.otf"
	);
	let options = LayoutOptions {
		fonts: FontConfig::from_faces(
			0x201c,
			vec![parley::fontique::Blob::new(Arc::new(face.as_slice()))],
		),
		width: 360.,
		font_size: 36.,
		..Default::default()
	};
	let (_, frame) = render_formula("$①$", &options)?;
	let (pixels, _) = frame.rgba.as_chunks::<4>();
	assert!(pixels.iter().filter(|&&p| p != pixels[0]).count() > 40);
	Ok(())
}

#[test]
fn bitmap_formula_advance() -> anyhow::Result<()> {
	color_formula_advance(
		'😀',
		include_bytes!(
			"../../markview-layout/tests/fonts/NotoColorEmoji-subset.ttf"
		),
		swash::scale::Source::ColorBitmap(swash::scale::StrikeWith::BestFit),
	)
}

#[test]
fn layered_color_formula_advance() -> anyhow::Result<()> {
	// The fixture maps `①` to an empty base with a red COLR v0 circle and digit.
	color_formula_advance(
		'①',
		include_bytes!("fonts/MarkviewColorTest.ttf"),
		swash::scale::Source::ColorOutline(0),
	)
}

fn color_formula_advance(
	ch: char,
	data: &'static [u8],
	source: swash::scale::Source,
) -> anyhow::Result<()> {
	use markview_layout::{scene::Draw, shaping::TextShaper};
	let options = LayoutOptions {
		fonts: FontConfig::from_faces(
			0x201ee + ch as u64,
			vec![parley::fontique::Blob::new(Arc::new(data))],
		),
		width: 360.,
		font_size: 48.,
		..Default::default()
	};
	let (snapshot, frame) =
		render_formula(&format!(r"$\verb|{ch}{ch}|$"), &options)?;
	let formula = snapshot.blocks[0]
		.layout
		.draws
		.iter()
		.find_map(|d| match d {
			Draw::Math { math, .. } => Some(math.clone()),
			_ => None,
		})
		.unwrap();
	let mut shaper = TextShaper::with_fonts(options.fonts.clone());
	shaper.set_stylesheet(options.stylesheet.clone());
	let (draws, _, advance) = shaper.math_fallback(
		&ch.to_string(),
		formula.size,
		0.,
		0.,
		&formula.appearance,
	);
	let Draw::Glyph(g) = &draws[0] else { panic!() };
	assert_ne!(g.id, 0);
	let face = swash::FontRef::from_index(g.font.data.data(), 0).unwrap();
	let mut context = swash::scale::ScaleContext::new();
	let mut scaler = context.builder(face).size(g.size).build();
	assert!(
		scaler
			.scale_outline(g.id)
			.is_none_or(|o| o.points().is_empty())
	);
	if matches!(source, swash::scale::Source::ColorOutline(_)) {
		assert!(!scaler.has_color_bitmaps());
	}
	let bitmap = swash::scale::Render::new(&[source])
		.render(&mut scaler, g.id)
		.unwrap();
	let xs: Vec<_> =
		formula
			.display
			.items
			.iter()
			.filter_map(|i| match i {
				ratex_types::DisplayItem::GlyphPath {
					x, char_code, ..
				} if *char_code == ch as u32 => Some(*x as f32 * formula.size),
				_ => None,
			})
			.collect();
	assert_eq!(xs.len(), 2);
	// Count colored columns against two single-glyph masks, allowing for edge filtering.
	let mut cols = std::collections::BTreeSet::new();
	for (i, p) in frame.rgba.as_chunks::<4>().0.iter().enumerate() {
		if p[0].saturating_sub(p[2]) > 40 {
			cols.insert(i % frame.width as usize);
		}
	}
	let ink: std::collections::BTreeSet<_> = bitmap
		.data
		.as_chunks::<4>()
		.0
		.iter()
		.enumerate()
		.filter(|(_, p)| p[3] > 32)
		.map(|(i, _)| i % bitmap.placement.width as usize)
		.collect();
	assert!(ink.len() as f32 > formula.size * 0.5);
	assert!(cols.len() >= 2 * ink.len() - 6);
	assert!((xs[1] - xs[0] - advance).abs() < 0.05);
	Ok(())
}

#[test]
fn math_spacing_follows_redefined_font_families() {
	use markview_layout::scene::Draw;
	let fonts = FontConfig::from_faces(
		0x201def,
		[
			include_bytes!("fonts/MarkviewColorTest.ttf").as_slice(),
			include_bytes!(
				"../../markview-layout/tests/fonts/NotoSansCJKsc-Regular-subset.otf"
			)
			.as_slice(),
		]
		.into_iter()
		.map(|face| parley::fontique::Blob::new(Arc::new(face)))
		.collect(),
	);
	let options = |family: &str, id: &str, rule: &str| LayoutOptions {
		fonts: fonts.clone(),
		stylesheet: Arc::new(
			Stylesheet::parse(&format!(
				"format_version=4\nversion=1\n\
				 [[fontdef]]\nid='{id}'\nlookfor=['{family}']\n{rule}"
			))
			.unwrap(),
		),
		..Default::default()
	};
	let doc = markview_commonmark::parse(r"$\verb|①①|$");
	let gap = |engine: &mut LayoutEngine, opts: &LayoutOptions| {
		let snapshot = engine.layout(&doc, opts);
		let math = snapshot.blocks[0]
			.layout
			.draws
			.iter()
			.find_map(|d| match d {
				Draw::Math { math, .. } => Some(math),
				_ => None,
			})
			.unwrap();

		let xs: Vec<_> = math
			.display
			.items
			.iter()
			.filter_map(|i| match i {
				ratex_types::DisplayItem::GlyphPath { x, .. } => Some(*x),
				_ => None,
			})
			.collect();
		assert_eq!(xs.len(), 2);
		xs[1] - xs[0]
	};
	for (id, rule) in [
		(
			"numbers",
			"[[rule]]\nwhen=['math']\nfont=[{family='numbers'}]",
		),
		("serif", ""),
	] {
		let first = options("Noto Sans CJK SC", id, rule);
		let second = options("Markview Color Test", id, rule);
		let expected = gap(&mut LayoutEngine::new(), &second);
		assert!((expected - 1.25).abs() < 1e-5, "{expected}");
		for delta in [0., 10.] {
			let mut engine = LayoutEngine::new();
			assert!((gap(&mut engine, &first) - 1.).abs() < 1e-5);
			let mut changed = second.clone();
			changed.width += delta;
			assert_eq!(gap(&mut engine, &changed), expected, "{delta}");
		}
	}
}

#[test]
fn bitmap_checkmark_under_radical() -> anyhow::Result<()> {
	let data = include_bytes!(
		"../../markview-layout/tests/fonts/NotoColorEmoji-subset.ttf"
	);
	let face = swash::FontRef::from_index(data, 0).unwrap();
	let id = face.charmap().map('✅');
	assert_ne!(id, 0);
	let mut cx = swash::scale::ScaleContext::new();
	let mut scaler = cx.builder(face).size(64.).build();
	assert!(scaler.scale_outline(id).is_none());
	assert!(scaler.has_color_bitmaps());
	let options = LayoutOptions {
		fonts: FontConfig::from_faces(
			0x205c,
			vec![parley::fontique::Blob::new(Arc::new(data.as_slice()))],
		),
		width: 360.,
		font_size: 64.,
		..Default::default()
	};
	let (_, frame) = render_formula(r"$\sqrt{✅}$", &options)?;
	assert_radical_gap(&frame, |p| p[1].saturating_sub(p[0]) > 40);
	Ok(())
}

#[test]
fn color_layers_follow_the_math_baseline() -> anyhow::Result<()> {
	use markview_layout::scene::Draw;
	let data = include_bytes!("fonts/MarkviewColorTest.ttf");
	let measure = |shift: f32| -> anyhow::Result<(f32, f32)> {
		let options = LayoutOptions {
			fonts: FontConfig::from_faces(
				0x206c,
				vec![parley::fontique::Blob::new(Arc::new(data.as_slice()))],
			),
			stylesheet: Arc::new(Stylesheet::parse(&format!(
				"format_version=4\nversion=1\n[[rule]]\nwhen=['math']\nbaseline={shift:.2}"
			))?),
			width: 360.,
			font_size: 64.,
			..Default::default()
		};
		let (snapshot, frame) = render_formula(r"$\sqrt{①}$", &options)?;
		assert_radical_gap(&frame, |p| p[0].saturating_sub(p[2]) > 40);
		Ok(snapshot.blocks[0]
			.layout
			.draws
			.iter()
			.find_map(|d| match d {
				Draw::Math { math, .. } => Some((math.ascent, math.descent)),
				_ => None,
			})
			.unwrap())
	};
	let (height, depth) = measure(0.)?;
	assert!(measure(-0.35)?.0 > height);
	assert!(measure(0.35)?.1 > depth);
	Ok(())
}

fn assert_radical_gap(
	frame: &markview_render::Readback,
	colored: impl Fn(&[u8; 4]) -> bool,
) {
	// The horizontal bar spans the glyph. Its stem alone is much narrower.
	let mut bar = None;
	let mut ink = None;
	for (y, row) in frame
		.rgba
		.chunks_exact(frame.width as usize * 4)
		.enumerate()
	{
		let pixels = row.as_chunks::<4>().0;
		if pixels
			.iter()
			.filter(|p| p[0].max(p[1]).max(p[2]) < 120)
			.count()
			> 35
		{
			bar = Some(y);
		}
		if pixels.iter().any(&colored) {
			ink.get_or_insert(y);
		}
	}
	let bottom = bar.expect("radical bar");
	let top = ink.expect("colored glyph");
	assert!(
		top > bottom + 1,
		"bar ends at {bottom}, ink starts at {top}"
	);
}
