#![cfg(target_os = "linux")]

use anyhow::Result;
#[path = "../../../tests/support/render_goldens.rs"]
mod comparison;
use comparison::{Baselines, capture, compare};
use image::{Rgba, RgbaImage};
#[path = "golden/cases.rs"]
mod cases;
#[path = "golden/paper.rs"]
mod paper;

use markview_document as document;
use markview_layout::{
	background::Direct,
	fonts::FontConfig,
	image::{ImageInfo, ImageSnapshot, ImageSource, Pixels, ResourceRef},
	layout::LayoutEngine,
	scene::LinkRef,
	text::{Affinity, TextSelection},
};
use markview_render::{Renderer, Theme, View};
use std::{collections::HashMap, fs, path::Path, sync::Arc};

#[test]
fn markdown_matches_rendering_baselines() -> Result<()> {
	let root = Path::new(env!("CARGO_MANIFEST_DIR"));
	let mut baselines = Baselines::new(
		root.join("tests/goldens"),
		root.join("../../artifacts/render-goldens"),
	)?;
	let mut files = fs::read_dir(root.join("../markview-layout/tests/fonts"))?
		.chain(fs::read_dir(root.join("tests/fonts"))?)
		.collect::<std::io::Result<Vec<_>>>()?;
	files.sort_by_key(|file| file.file_name());
	let faces = files
		.into_iter()
		.map(|file| {
			fs::read(file.path())
				.map(|data| parley::fontique::Blob::new(Arc::new(data)))
		})
		.collect::<std::io::Result<Vec<_>>>()?;
	let fonts = FontConfig::from_faces(0x676f6c64656e, faces);
	let tiles = image::load_from_memory(include_bytes!("fixtures/tiles.png"))?
		.into_rgba8();
	let mut images = ImageSnapshot::default();
	images.keys.insert(
		ImageSource::Resource(ResourceRef::document("tiles.png")),
		"tiles.png".into(),
	);
	images.entries.insert(
		"tiles.png".into(),
		ImageInfo {
			loading: false,
			version: 1,
			size: Some(tiles.dimensions()),
			error: None,
			svg: false,
		},
	);
	images.pixels.insert(
		"tiles.png".into(),
		1,
		Arc::new(Pixels {
			width: tiles.width(),
			height: tiles.height(),
			rgba: tiles.into_raw().into(),
		}),
	);
	images.keys.insert(
		ImageSource::Resource(ResourceRef::document("failed.png")),
		"failed.png".into(),
	);
	images.entries.insert(
		"failed.png".into(),
		ImageInfo {
			loading: false,
			version: 1,
			error: Some("Image is unavailable".into()),
			svg: false,
			size: None,
		},
	);
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	assert!(
		renderer.adapter_name.starts_with("llvmpipe")
			&& renderer.adapter_name.ends_with("(Vulkan, Cpu)"),
		"Golden tests require Lavapipe; select its ICD with VK_DRIVER_FILES. Got {}",
		renderer.adapter_name
	);
	eprintln!("Golden adapter: {}", renderer.adapter_name);
	let cases = cases::cases();
	let registered: std::collections::BTreeSet<_> =
		cases.iter().map(|case| case.fixture.to_owned()).collect();
	let mut fixtures = std::collections::BTreeSet::new();
	for entry in fs::read_dir(root.join("tests/fixtures"))? {
		let path = entry?.path();
		if path.extension().is_some_and(|ext| ext == "md") {
			fixtures.insert(
				path.file_stem().unwrap().to_string_lossy().into_owned(),
			);
		}
	}
	assert_eq!(registered, fixtures, "Every Markdown fixture must render");
	let mut names = std::collections::HashSet::new();
	for case in cases {
		let name = &case.name;
		assert!(names.insert(name.clone()), "Duplicate case {name}");
		let (width, height, scale) = (case.width, case.height, case.scale);
		let doc = markview_commonmark::parse_with(
			fs::read_to_string(
				root.join(format!("tests/fixtures/{}.md", case.fixture)),
			)?,
			markview_commonmark::Dialect {
				ofm: case.fixture == "callouts",
				..Default::default()
			},
		);
		let mut options = case.options(root)?;
		if let Some(states) = case.disclosures {
			fn disclosures(
				blocks: &[document::Block],
				ids: &mut Vec<document::BlockId>,
			) {
				for block in blocks {
					match &block.kind() {
						document::BlockKind::Details { blocks, .. } => {
							ids.push(block.id());
							disclosures(blocks, ids);
						}
						document::BlockKind::Quote { blocks, .. } => {
							disclosures(blocks, ids)
						}
						document::BlockKind::List { items, .. } => {
							for item in items {
								disclosures(&item.blocks, ids);
							}
						}
						_ => {}
					}
				}
			}
			let mut ids = Vec::new();
			disclosures(doc.blocks(), &mut ids);
			assert_eq!(ids.len(), states.len());
			options.details_open =
				Arc::new(ids.into_iter().zip(states.iter().copied()).collect());
		}
		options.fonts = fonts.clone();
		renderer.set_stylesheet(options.stylesheet.clone());
		renderer.set_fonts(options.fonts.clone());
		let mut engine =
			LayoutEngine::with_executor(Arc::new(Direct), Arc::new(|| {}));
		if matches!(
			case.cjk,
			markview_layout::style::CjkType::Tc
				| markview_layout::style::CjkType::Jp
		) {
			let region = format!("{:?}", case.cjk).to_lowercase();
			let expected = fs::read(root.join(format!(
				"tests/fonts/NotoSansMonoCJK{region}-Regular-subset.otf"
			)))?;
			let probe =
				engine.layout(&markview_commonmark::parse("`中文`"), &options);
			let glyphs: Vec<_> = probe
				.blocks
				.iter()
				.flat_map(|block| &block.layout.draws)
				.filter_map(|draw| match draw {
					markview_layout::scene::Draw::Glyph(glyph) => Some(glyph),
					_ => None,
				})
				.collect();
			assert!(!glyphs.is_empty());
			assert!(
				glyphs
					.iter()
					.all(|glyph| glyph.font.data.data() == expected),
				"{name}: inline code must use the pinned regional monospace face"
			);
		}
		let snapshot = engine.layout_with_images(&doc, &options, &images);
		let snapshot = if engine.wait_highlights() {
			engine.layout_with_images(&doc, &options, &images)
		} else {
			snapshot
		};
		if case.fixture != "overflow" && case.variant != "no-hyphenation" {
			assert_eq!(snapshot.degraded, 0, "{name}: layout degraded");
		}
		if case.fixture != "diagnostics" {
			assert_eq!(
				snapshot.math_errors, 0,
				"{name}: unexpected math errors"
			);
		}
		let mut horizontal = HashMap::new();
		if case.variant == "scrolled" {
			for (bi, block) in snapshot.blocks.iter().enumerate() {
				for (oi, _) in block.layout.overflow.iter().enumerate() {
					horizontal.insert((bi, oi), 90.);
				}
			}
			assert!(!horizontal.is_empty(), "{name}: nothing overflows");
		}
		let selection = if case.fixture == "details-flow"
			&& case.variant == "selected"
		{
			snapshot.select_all(1)
		} else {
			(case.variant == "selected").then(|| TextSelection {
				anchor: snapshot
					.semantic_at(1, 0, 0, Affinity::Before)
					.unwrap(),
				focus: snapshot.semantic_at(2, 0, 10, Affinity::After).unwrap(),
			})
		};
		// Hover one occurrence, not every link carrying this address.
		let hovered_link = if case.variant == "hovered" {
			snapshot.blocks.iter().find_map(|block| {
				block
					.layout
					.links
					.iter()
					.find(|link| link.url.as_ref() == "https://example.invalid")
					.map(|link| LinkRef {
						url: link.url.as_ref(),
						target: link.target,
						block: block.id,
						id: link.id,
					})
			})
		} else {
			None
		};
		let view = View {
			width: (width * scale) as u32,
			height: (height * scale) as u32,
			scale,
			left: 20.,
			top: 20.,
			bottom: 20.,
			right: 0.,
			scroll: 0.,
			theme: if case.theme == "dark" {
				Theme::Dark
			} else {
				Theme::Light
			},
			horizontal: &horizontal,
			selection,
			revision: 1,
			hovered_link,
			held_overflow: None,
		};
		assert!(
			snapshot.height <= height - 40.,
			"{name}: fixture is clipped ({} > {})",
			snapshot.height,
			height - 40.
		);
		let actual = capture(&mut renderer, &snapshot, &view, &[])?;
		let background = actual.get_pixel(0, 0);
		assert!(
			actual.pixels().filter(|pixel| *pixel != background).count() > 1000,
			"{name}: frame is empty"
		);
		baselines.record(name, &actual)?;
		if markview_layout::style::Stylesheet::PDF_THEMES.contains(&case.theme)
			&& case.output != Some(markview_layout::style::StyleTarget::Ui)
			&& case.device == markview_layout::style::Media::Desktop
			&& case.variant != "mvss-media"
		{
			for (name, actual) in paper::frames(
				&case,
				root,
				&fonts,
				&images,
				&baselines.artifacts,
			)? {
				baselines.record(&name, &actual)?;
			}
		}
	}
	baselines.finish()
}

#[test]
fn sticky_overflow_rendering_baselines_keep_the_bar_inside_the_viewport()
-> Result<()> {
	use markview_layout::scene::{
		BlockLayout, Draw, LayoutSnapshot, Overflow, Paint, PlacedBlock, Rect,
	};
	use markview_layout::style::Stylesheet;

	let stylesheet = Arc::new(Stylesheet::parse(
		"format_version=4\nversion=1\n[[rule]]\nwhen=['scrollbar']\nthumb='#FF00FF'\ntrack='#00FF00'\noverflow_thickness=6\ngutter=10",
	)?);
	let snapshot = LayoutSnapshot {
		width: 100.0,
		height: 314.0,
		blocks: vec![PlacedBlock {
			y: 0.0,
			id: document::BlockId::new(1).unwrap(),
			content: Default::default(),
			flow: Default::default(),
			layout: Arc::new(BlockLayout {
				height: 314.0,
				draws: vec![Draw::Rect(
					Rect {
						x: 0.0,
						y: 303.25,
						w: 5.0,
						h: 0.25,
					},
					Paint::Text,
				)]
				.into(),
				overflow: vec![Overflow {
					rect: Rect {
						x: 0.0,
						y: 3.25,
						w: 100.0,
						h: 300.0,
					},
					content_width: 200.0,
					gutter: 10.0,
					commands: 0..0,
				}]
				.into(),
				..Default::default()
			}),
		}],
		..Default::default()
	};
	let horizontal = HashMap::from([((0, 0), 100.0)]);
	let mut view = View {
		width: 120,
		height: 120,
		scale: 1.0,
		scroll: 100.0,
		left: 10.0,
		top: 8.0,
		bottom: 12.0,
		theme: Theme::Light,
		horizontal: &horizontal,
		selection: None,
		revision: 1,
		right: 0.0,
		hovered_link: None,
		held_overflow: None,
	};
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	renderer.set_stylesheet(stylesheet.clone());
	let thumb = Rgba([255, 0, 255, 255]);
	let track = Rgba([0, 255, 0, 255]);
	let frame = capture(&mut renderer, &snapshot, &view, &[])?;
	assert_eq!(*frame.get_pixel(90, 103), thumb);
	assert_eq!(*frame.get_pixel(25, 103), track);
	assert_ne!(*frame.get_pixel(90, 108), thumb);

	let target = renderer.offscreen(view.width, view.height);
	let submission = renderer.render_with_stylesheet(
		&snapshot,
		&view,
		&[],
		&[],
		&target.create_view(&Default::default()),
		stylesheet,
	)?;
	renderer.wait(Some(submission))?;
	let image = renderer.read_pixels(&target)?;
	assert!(!image.rgba.as_chunks::<4>().0.contains(&thumb.0));

	view.scroll = 230.0;
	let frame = capture(&mut renderer, &snapshot, &view, &[])?;
	assert_eq!(*frame.get_pixel(90, 85), thumb);
	assert_ne!(*frame.get_pixel(90, 103), thumb);

	view.scale = 4.0;
	view.width *= 4;
	view.height *= 4;
	let origin = capture(&mut renderer, &snapshot, &view, &[])?;
	let mut translated = snapshot;
	let offset = (1_u32 << 22) as f32;
	translated.blocks[0].y += offset;
	translated.height += offset;
	view.scroll += offset;
	let far = capture(&mut renderer, &translated, &view, &[])?;
	let rows: Vec<_> = origin
		.rows()
		.zip(far.rows())
		.enumerate()
		.filter_map(|(row, (near, far))| {
			near.zip(far).any(|(a, b)| a != b).then_some(row)
		})
		.collect();
	assert!(rows.is_empty(), "scrollbar shifted on device rows {rows:?}");
	Ok(())
}

#[test]
fn comparisons_reject_pixel_changes_dimensions_and_missing_baselines()
-> Result<()> {
	let dir = markview_test_support::TestDir::new();
	let baseline = dir.path().join("baseline.png");
	let expected = RgbaImage::from_pixel(2, 2, Rgba([40, 50, 60, 255]));
	expected.save(&baseline)?;
	let original = fs::read(&baseline)?;
	compare(&baseline, &expected, dir.path(), "identical")?;
	let mut changed = expected.clone();
	changed.get_pixel_mut(1, 0).0[0] += 1;
	compare(&baseline, &changed, dir.path(), "rounding")?;
	changed.get_pixel_mut(1, 0).0 = [42, 48, 62, 253];
	compare(&baseline, &changed, dir.path(), "rounding-limit")?;
	changed.get_pixel_mut(1, 0).0[0] += 1;
	let error = compare(&baseline, &changed, dir.path(), "pixel").unwrap_err();
	assert!(
		error
			.to_string()
			.contains("1 differing pixels, bounds (1, 0, 1, 0)")
	);
	let diff = image::open(dir.path().join("pixel-diff.png"))?.into_rgba8();
	assert_eq!(diff.get_pixel(1, 0).0, [255, 0, 255, 255]);
	assert_eq!(diff.get_pixel(0, 0).0, [0, 0, 0, 255]);
	assert_eq!(
		image::open(dir.path().join("pixel-expected.png"))?.into_rgba8(),
		expected
	);
	let smaller = RgbaImage::from_pixel(1, 2, Rgba([40, 50, 60, 255]));
	assert!(compare(&baseline, &smaller, dir.path(), "dimensions").is_err());
	assert_eq!(fs::read(&baseline)?, original);
	let missing = dir.path().join("missing.png");
	assert!(compare(&missing, &expected, dir.path(), "missing").is_err());
	assert!(!missing.exists());
	Ok(())
}
