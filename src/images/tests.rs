use super::source::source;
use super::*;
use super::{
	decode::decode as decode_image, pixels::pixel_bytes, source::fetch,
};
use base64::Engine;
use image::{Rgb, RgbImage, Rgba, RgbaImage};
use std::{fs, io::Cursor};

/// Decodes with the pinned SVG font database, as a standalone image does.
fn decode(bytes: &[u8], target: Option<(u32, u32)>) -> Result<Decoded> {
	decode_image(bytes, target, None, None, &[])
}

/// The diagram theme a test that never switches stylesheets renders with.
fn diagram_theme() -> diagram::DiagramTheme {
	diagram::resolve(&Stylesheet::default())
}

fn png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
	let mut bytes = Vec::new();
	image::DynamicImage::ImageRgba8(RgbaImage::from_pixel(
		width,
		height,
		Rgba(color),
	))
	.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
	.unwrap();
	bytes
}
fn rgb_png(width: u32, height: u32, color: [u8; 3]) -> Vec<u8> {
	let mut bytes = Vec::new();
	image::DynamicImage::ImageRgb8(RgbImage::from_pixel(
		width,
		height,
		Rgb(color),
	))
	.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
	.unwrap();
	bytes
}
fn data_uri(mime: &str, bytes: &[u8]) -> String {
	format!(
		"data:{mime};base64,{}",
		base64::engine::general_purpose::STANDARD.encode(bytes)
	)
}

fn images(offline: bool) -> Images {
	// Tests never touch the user's cache directory.
	Images::with_cache(offline, None)
}

fn key_for(images: &Images, address: &str) -> String {
	images
		.snapshot
		.keys
		.iter()
		.find(|(source, _)| {
			source
				.resource()
				.is_some_and(|resource| resource.address == address)
		})
		.map(|(_, key)| key.clone())
		.expect("a resource key")
}

fn resource_key(
	spec: &markview_layout::image::ImageSpec,
	path: &Path,
) -> String {
	source::key(
		&spec.source,
		path,
		None,
		&crate::security::Security::local(crate::security::Trust::Trusted),
	)
}

/// One scheduler entry drawn under `theme`, as the pure scheduling inputs see
/// it.
fn themed_entry(aliases: &[&str], svg: bool, theme: u64) -> Entry {
	Entry {
		cancel: CancellationToken::new(),
		target: None,
		pdf: None,
		ticket: 0,
		aliases: aliases.iter().map(|alias| (*alias).to_owned()).collect(),
		info: ImageInfo::default(),
		stamp: None,
		busy: false,
		svg,
		raster: None,
		theme,
	}
}

impl Images {
	pub(crate) fn failure_after_metadata_for_test(
		bytes: &[u8],
	) -> ImageSnapshot {
		let mut images = images(true);
		let source = Source::File(PathBuf::from("picture.bmp"));
		let mut entry = themed_entry(&["picture"], false, 0);
		entry.busy = true;
		entry.ticket = 17;
		images.entries.insert(source.clone(), entry);
		images.snapshot.keys.insert(
			markview_layout::image::ImageSource::Resource(
				markview_layout::image::ResourceRef::document(
					crate::file::STANDALONE_IMAGE_SOURCE,
				),
			),
			"picture".into(),
		);
		let result = super::decode::decode_with_metadata(
			bytes,
			None,
			None,
			None,
			&[],
			|size, svg| {
				assert!(images.apply_metadata(Metadata {
					ticket: 17,
					generation: images.generation,
					source: source.clone(),
					size,
					svg
				}));
			},
		);
		assert!(images.snapshot.entries["picture"].loading);
		assert!(
			result.is_err(),
			"the fixture must fail after publishing dimensions"
		);
		assert!(images.apply_finished(Finished {
			ticket: 17,
			generation: images.generation,
			source,
			result: result.and_then(|decoded| Loaded::new(decoded, false)),
		}));
		images.snapshot.clone()
	}
}

/// Renders one Mermaid fence through the image scheduler and returns the
/// scheduler with the fence's image source key.
fn fence_images(code: &str) -> (Images, String) {
	let doc = markview_commonmark::parse(format!("```mermaid\n{code}\n```\n"));
	let mut specs = Vec::new();
	for block in doc.blocks() {
		block.images(&mut specs);
	}
	let src = resource_key(specs[0], Path::new("note.md"));
	let mut images = images(true);
	images.prepare(
		&doc,
		Path::new("note.md"),
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	images.wait();
	(images, src)
}

#[test]
fn sources_cover_local_network_and_inline_images() {
	let dir = crate::test_support::TestDir::new();
	let document = dir.path().join("docs/note.md");
	let document_dir = document.parent().unwrap();
	let at = |src: &str| source(src, &document).unwrap();
	assert_eq!(
		at("images/a b.png"),
		Source::File(document_dir.join("images/a b.png"))
	);
	assert_eq!(at("a%20b.png"), Source::File(document_dir.join("a b.png")));
	assert_eq!(
		at("../up.png"),
		Source::File(document_dir.join("../up.png"))
	);
	let absolute = dir.path().join("absolute/x.png");
	// Only relative paths are reachable: absolute paths and `file:` URLs are
	// refused, while `..` still names another relative location.
	let file_url = url::Url::from_file_path(&absolute).unwrap().to_string();
	assert!(source(absolute.to_str().unwrap(), &document).is_err());
	assert!(source(&file_url, &document).is_err());
	assert!(source("/etc/passwd", &document).is_err());
	assert!(!source::rooted(std::path::Path::new("images/a.png")));
	assert!(!source::rooted(std::path::Path::new("../up.png")));
	assert!(source::rooted(std::path::Path::new("/etc/passwd")));
	// A remote source resolves whether or not the run is offline; `--offline`
	// is applied when the body is read, so a cached image can still be served.
	assert_eq!(
		at("https://example.com/a.png"),
		Source::Http("https://example.com/a.png".into())
	);
	assert_eq!(
		at("data:image/png;base64,AA=="),
		Source::Data("data:image/png;base64,AA==".into())
	);
	assert!(source("", &document).is_err());
	assert!(source("ftp://example.com/a.png", &document).is_err());
	assert!(source("a%FF.png", &document).is_err());
}

#[test]
fn obsidian_image_embeds_resolve_from_the_open_folder() {
	let dir = crate::test_support::TestDir::new();
	let root = dir.path().to_owned();
	fs::create_dir_all(root.join("assets")).unwrap();
	fs::create_dir_all(root.join("notes")).unwrap();
	let bytes = png(3, 2, [1, 2, 3, 255]);
	fs::write(root.join("assets/picture.png"), &bytes).unwrap();
	let doc = markview_commonmark::parse_with(
		"![[assets/picture.png]]\n",
		markview_commonmark::Dialect {
			ofm: true,
			..Default::default()
		},
	);
	let mut images = images(true);
	images.set_workspace(Some(root.clone()));
	images.prepare(
		&doc,
		&root.join("notes/note.md"),
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	images.wait();
	let key = "vault:assets/picture.png";
	let entry = &images.snapshot.entries[key];
	assert!(entry.error.is_none(), "{entry:?}");
	assert_eq!(images.snapshot.decoded()[key].width, 3);
}

#[test]
fn document_and_vault_images_with_the_same_source_stay_separate() {
	let dir = crate::test_support::TestDir::new();
	let root = dir.path().to_owned();
	fs::create_dir_all(root.join("notes")).unwrap();
	fs::write(root.join("picture.png"), png(3, 2, [1, 2, 3, 255])).unwrap();
	fs::write(root.join("notes/picture.png"), png(5, 4, [4, 3, 2, 255]))
		.unwrap();
	let doc = markview_commonmark::parse_with(
		"![](picture.png)\n\n![[picture.png]]\n",
		markview_commonmark::Dialect {
			ofm: true,
			..Default::default()
		},
	);
	let mut specs = Vec::new();
	for block in doc.blocks() {
		block.images(&mut specs);
	}
	let keys: Vec<_> = specs
		.iter()
		.map(|spec| resource_key(spec, Path::new("note.md")))
		.collect();
	assert_eq!(keys, ["picture.png", "vault:picture.png"]);
	let mut images = images(true);
	images.set_workspace(Some(root.clone()));
	images.prepare(
		&doc,
		&root.join("notes/note.md"),
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	images.wait();
	let decoded = images.snapshot.decoded();
	assert_eq!(decoded["picture.png"].width, 5);
	assert_eq!(decoded["vault:picture.png"].width, 3);
}

#[test]
fn data_uris_decode_base64_and_percent_escapes() {
	let bytes = png(4, 2, [1, 2, 3, 255]);
	let encoded = data_uri("image/png", &bytes);
	assert_eq!(
		fetch(&Source::Data(encoded), false, None, &diagram_theme()).unwrap(),
		bytes
	);
	let plain = "data:image/svg+xml,%3Csvg%3E%3C/svg%3E";
	assert_eq!(
		fetch(&Source::Data(plain.into()), false, None, &diagram_theme())
			.unwrap(),
		b"<svg></svg>"
	);
	assert!(
		fetch(
			&Source::Data("data:text/plain,hello".into()),
			false,
			None,
			&diagram_theme(),
		)
		.is_err()
	);
	assert!(
		fetch(
			&Source::Data("data:image/png;base64,!!".into()),
			false,
			None,
			&diagram_theme(),
		)
		.is_err()
	);
}

#[test]
fn bitmap_and_animation_formats_use_their_first_frame() {
	let (w, h) = (12, 8);
	let mut formats =
		vec![png(w, h, [10, 20, 30, 255]), rgb_png(w, h, [10, 20, 30])];
	for format in [image::ImageFormat::Bmp, image::ImageFormat::Jpeg] {
		let mut bytes = Vec::new();
		image::DynamicImage::ImageRgb8(RgbImage::from_pixel(
			w,
			h,
			Rgb([10, 20, 30]),
		))
		.write_to(&mut Cursor::new(&mut bytes), format)
		.unwrap();
		formats.push(bytes);
	}
	// An ICO whose entry is a PNG that is not 32-bit RGBA.
	let payload = rgb_png(w, h, [10, 20, 30]);
	let mut ico = vec![0, 0, 1, 0, 1, 0];
	ico.extend([w as u8, h as u8, 0, 0, 1, 0, 32, 0]);
	ico.extend((payload.len() as u32).to_le_bytes());
	ico.extend(22u32.to_le_bytes());
	ico.extend(&payload);
	formats.push(ico);
	for bytes in formats {
		let mut metadata = None;
		let decoded = super::decode::decode_with_metadata(
			&bytes,
			None,
			None,
			None,
			&[],
			|size, svg| {
				assert!(!svg);
				metadata = Some(size);
			},
		)
		.unwrap();
		assert_eq!(metadata, Some((w, h)));
		assert_eq!(decoded.intrinsic, (w, h));
		assert_eq!(decoded.pixels.width, w);
		assert_eq!(&decoded.pixels.rgba[..4], &[10, 20, 30, 255]);
		assert!(!decoded.svg);
	}
	let mut gif = Vec::new();
	{
		let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
		for color in [[1u8, 0, 0, 255], [0, 2, 0, 255]] {
			encoder
				.encode_frame(image::Frame::new(RgbaImage::from_pixel(
					4,
					4,
					Rgba(color),
				)))
				.unwrap();
		}
	}
	let decoded = decode(&gif, None).unwrap();
	assert_eq!(decoded.intrinsic, (4, 4));
	assert_eq!(&decoded.pixels.rgba[..4], &[1, 0, 0, 255]);
}

#[test]
fn mermaid_fences_render_through_the_image_scheduler() {
	// `--offline` still renders diagrams: they are local computation.
	let source = "```mermaid\ngraph TD\n A[Start] --> B[End]\n```\n";
	let doc = markview_commonmark::parse(source);
	let mut specs = Vec::new();
	for block in doc.blocks() {
		block.images(&mut specs);
	}
	let src = resource_key(specs[0], Path::new("note.md"));
	assert!(specs[0].source.diagram().is_some());
	let mut images = images(true);
	images.prepare(
		&doc,
		Path::new("note.md"),
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	images.wait();
	let entry = &images.snapshot.entries[&src];
	assert!(entry.error.is_none());
	let (width, height) = entry.size.expect("diagram size");
	assert!(width > 0 && height > 0);
	let pixels = images.snapshot.decoded();
	let pixels = &pixels[&src];
	assert!(pixels.rgba.chunks(4).any(|p| p[3] > 0), "blank diagram");
}

/// Small proportional changes and pixel rounding keep the last raster.
#[test]
fn a_wobbling_demand_keeps_the_raster() {
	let (mut images, src) = fence_images("graph TD\n A[Start] --> B[End]");
	let raster = images.snapshot.decoded()[&src].clone();
	let mut demand = |size| {
		images.snapshot.pixels.publish_demand(
			images.snapshot.generation,
			HashMap::from([(
				src.clone(),
				markview_layout::image::ImageDemand {
					size,
					needs_pixels: false,
				},
			)]),
		);
		images.schedule();
		images.wait();
		let pixels = images.snapshot.decoded()[&src].clone();
		(pixels.width, pixels.height)
	};
	let (w, h) = (raster.width, raster.height);
	// A pixel of wobble, or proportional growth by a sixteenth, keeps the raster.
	assert_eq!(demand((w + 1, h)), (w, h));
	assert_eq!(demand((w + 1, h - 1)), (w, h));
	assert_eq!(demand((w + w / 16, h + h / 16)), (w, h));
	// Growth past a sixteenth, or a demand under half the raster, redraws.
	assert_eq!(
		demand((w + w / 16 + 1, h + h / 16)),
		(w + w / 16 + 1, h + h / 16)
	);
	assert_eq!(demand((w / 4, h / 4)), (w / 4, h / 4));
	assert_eq!(demand((2 * w, 2 * h)), (2 * w, 2 * h));
}

#[test]
fn the_readers_own_faces_measure_a_diagram() {
	// The provider resolves through the shaper's collection, so a diagram is
	// measured with the faces the stylesheet selected, Han text included.
	let config = crate::test_support::fonts();
	let fonts = DiagramFonts::get(&config, &[]);
	let families: Vec<String> =
		fonts.faces().into_iter().map(|face| face.family).collect();
	let family = families
		.iter()
		.find(|family| family.contains("Sans"))
		.expect("a sans face in the test collection");
	let latin = fonts
		.measure_text_width("Hello", 16.0, family)
		.expect("the collection measures Latin");
	assert!(latin > 16.0, "{family}: {latin}");
	// A family that draws no Han falls back to the stylesheet's Han faces, and
	// an unserved family is declined rather than guessed.
	let han = families
		.iter()
		.find(|family| family.contains("CJK"))
		.expect("a CJK face in the test collection");
	assert!(fonts.cover(han, '\u{6c49}').is_some());
	assert!(
		fonts
			.measure_text_width("Hello", 16.0, "No Such Family")
			.is_none()
	);
	// A generic resolves to a face rather than being taken as a literal
	// family, so a theme that names `monospace` still measures.
	let mono = fonts
		.generics()
		.into_iter()
		.find(|(generic, _)| *generic == "monospace")
		.map(|(_, family)| family)
		.expect("a mono face in the test collection");
	assert_eq!(
		fonts.measure_text_width("Hello", 16.0, "monospace"),
		fonts.measure_text_width("Hello", 16.0, &mono)
	);
}

#[test]
fn configured_generic_mapping_is_used_for_measurement() {
	let config = crate::test_support::fonts();
	let policy = DiagramFonts::get(&config, &[]);
	let family = policy
		.faces()
		.into_iter()
		.find(|face| face.family.contains("Sans"))
		.expect("a sans face in the test collection")
		.family;
	let mapped = DiagramFonts::get_for(
		&config,
		&[],
		std::slice::from_ref(&family),
		&[("serif".into(), vec![family.clone()])],
	);
	assert_eq!(
		mapped.measure_text_width("Hello", 16.0, "serif"),
		mapped.measure_text_width("Hello", 16.0, &family)
	);
}

#[test]
fn only_a_diagram_uses_the_readers_faces() {
	// A standalone SVG's missing glyphs must fall back through the system
	// resolver, not through an unrelated `[mermaid] font_family`.
	let theme = diagram_theme();
	let fonts = DiagramFonts::get(&crate::test_support::fonts(), &[]);
	for source in [
		Source::File("a.svg".into()),
		Source::Http("https://example.com/a.svg".into()),
		Source::Data("data:image/svg+xml,%3Csvg%3E%3C/svg%3E".into()),
	] {
		assert!(
			rasterizer_fonts(&source, Some(&fonts), &theme).is_none(),
			"{source:?}"
		);
	}
	let diagram = Source::Diagram {
		language: "mermaid".into(),
		source: "graph TD\n A-->B\n".into(),
	};
	assert!(
		rasterizer_fonts(&diagram, Some(&fonts), &theme).is_some(),
		"a diagram kept the system resolver"
	);
}

#[test]
fn diagram_fonts_are_built_only_for_a_diagram() {
	// A document without a diagram never scans the reader's font collection.
	let mut plain = images(true);
	plain.prepare(
		&markview_commonmark::parse("plain **text** and ![a](a.svg)"),
		Path::new("note.md"),
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	assert!(plain.diagram.is_none(), "an SVG loaded the diagram faces");
	// A document with a diagram builds them.
	let mut diagram = images(true);
	diagram.prepare(
		&markview_commonmark::parse("```mermaid\ngraph TD\n A-->B\n```\n"),
		Path::new("note.md"),
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	assert!(
		diagram.diagram.is_some(),
		"the diagram faces were not built"
	);
}

#[test]
fn a_private_font_directory_draws_a_diagram() {
	// The face comes from `--fonts` alone: with the system set off, a diagram
	// still measures and draws, which is what the reader's own collection is
	// shared with the renderer and the rasterizer for.
	let config = crate::test_support::fonts();
	let sheet = Stylesheet::parse(
		"format_version=4\nversion=1\n\
		 [mermaid]\ntheme='default'\nfont_family=['Noto Serif']",
	)
	.unwrap();
	let doc = markview_commonmark::parse(
		"```mermaid\ngraph TD\n A[Wide label] --> B[Serif test]\n```\n",
	);
	let mut specs = Vec::new();
	for block in doc.blocks() {
		block.images(&mut specs);
	}
	let src = resource_key(specs[0], Path::new("note.md"));
	let mut images = Images::with_cache_and_fonts(true, None, config.clone());
	images.prepare(&doc, Path::new("note.md"), 1, false, &sheet, &config);
	images.wait();
	let entry = &images.snapshot.entries[&src];
	assert!(entry.error.is_none(), "{entry:?}");
	assert!(entry.size.is_some());
	let pixels = images.snapshot.decoded();
	assert!(
		pixels[&src].rgba.chunks(4).any(|pixel| pixel[3] > 0),
		"blank diagram"
	);
}

#[test]
fn a_generic_family_still_draws_in_a_diagram() {
	// A database built face by face has no generic mappings, so text that
	// names `sans-serif` would be skipped before character fallback runs.
	const SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="24"><text x="2" y="18" font-family="sans-serif" font-size="16" fill="#000000">Ab</text></svg>"##;
	let config = crate::test_support::fonts();
	let fonts = DiagramFonts::get(&config, &[]);
	let decoded =
		decode_image(SVG, None, None, Some((&fonts, "sans-serif")), &[])
			.unwrap();
	assert!(
		decoded.pixels.rgba.chunks(4).any(|pixel| pixel[3] > 0),
		"no ink for {config:?}"
	);
}

#[test]
fn android_variable_font_draws_mermaid_labels() {
	// Roboto Flex glyphs have more than 32 variation tuples. Counting only
	// the diagram's shapes would pass even when every label was missing.
	let config = FontConfig {
		ignore_system_fonts: true,
		directories: vec![
			Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fonts"),
		],
		..Default::default()
	};
	let sheet = Stylesheet::parse(
		"format_version=4\nversion=1\n\
		 [svg.generic_font_family]\nsans-serif=['Roboto Flex']\n\
		 [mermaid]\ntheme='dark'\nprimary_text_color='#ff0000'",
	)
	.unwrap();
	let doc = markview_commonmark::parse(
		"```mermaid\nflowchart LR\n Markdown --> Layout --> GPU\n```\n",
	);
	let mut images = Images::with_cache_and_fonts(true, None, config.clone());
	images.prepare(&doc, Path::new("note.md"), 1, false, &sheet, &config);
	images.wait();
	let (src, info) = images.snapshot.entries.iter().next().unwrap();
	assert!(info.error.is_none(), "{info:?}");
	let pixels = images.snapshot.decoded();
	assert!(
		pixels[src]
			.rgba
			.as_chunks::<4>()
			.0
			.iter()
			.any(|p| p[0] > 200 && p[1] < 50 && p[2] < 50 && p[3] > 200),
		"the diagram's red labels have no ink"
	);
}

#[test]
fn a_new_font_configuration_reaches_the_diagrams() {
	let initial = FontConfig {
		ignore_system_fonts: true,
		..Default::default()
	};
	// A download adds the pinned directory at a new revision.
	let downloaded = FontConfig {
		revision: 1,
		..crate::test_support::fonts()
	};
	let doc = markview_commonmark::parse(
		"```mermaid\ngraph TD\n A[Start] --> B[End]\n```\n",
	);
	let mut specs = Vec::new();
	for block in doc.blocks() {
		block.images(&mut specs);
	}
	let path = Path::new("note.md");
	let src = resource_key(specs[0], path);
	let sheet = Stylesheet::default();
	let mut images = Images::with_cache_and_fonts(true, None, initial.clone());
	images.prepare(&doc, path, 1, false, &sheet, &initial);
	images.wait();
	let painted = |images: &Images| {
		let pixels = images.snapshot.decoded();
		crate::document::fingerprint(&pixels[&src].rgba.to_vec())
	};
	let before = painted(&images);
	let key = super::source::resolve(
		&specs[0].source,
		path,
		None,
		&crate::security::Security::local(crate::security::Trust::Trusted),
	)
	.unwrap();
	let faces = images
		.diagram
		.as_ref()
		.expect("a diagram built the faces")
		.key();
	images.prepare(&doc, path, 2, false, &sheet, &downloaded);
	assert_eq!(images.fonts, downloaded);
	assert_ne!(
		images
			.diagram
			.as_ref()
			.expect("a diagram built the faces")
			.key(),
		faces
	);
	assert!(
		images.entries[&key].busy,
		"the diagram was not scheduled again"
	);
	images.wait();
	assert!(
		images.entries[&key].info.error.is_none(),
		"{:?}",
		images.entries[&key].info.error
	);
	assert_ne!(painted(&images), before, "diagrams kept the old faces");
}

#[test]
fn a_new_diagram_theme_redraws_the_diagram() {
	let doc = markview_commonmark::parse(
		"```mermaid\ngraph TD\n A[Start] --> B[End]\n```\n",
	);
	let mut specs = Vec::new();
	for block in doc.blocks() {
		block.images(&mut specs);
	}
	let src = resource_key(specs[0], Path::new("note.md"));
	let mut images = images(true);
	images.prepare(
		&doc,
		Path::new("note.md"),
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	images.wait();
	let painted = |images: &Images| {
		let pixels = images.snapshot.decoded();
		pixels[&src].rgba.to_vec()
	};
	let light = painted(&images);
	for background in ["#f9fafc", "#fff8e7"] {
		let sheet = Stylesheet::parse(&format!(
			"format_version=4\nversion=1\n[[rule]]\nwhen=['body']\nbackground='{background}'"
		))
		.unwrap();
		images.prepare(
			&doc,
			Path::new("note.md"),
			1,
			false,
			&sheet,
			&crate::test_support::fonts(),
		);
		images.wait();
		let expected = sheet.diagram_background().unwrap().0.to_be_bytes();
		assert_eq!(&painted(&images)[..4], &expected);
	}
	// The same revision and the same source, only the stylesheet differs.
	let dark = Stylesheet::parse(
		"format_version=4\nversion=1\n[mermaid]\ntheme='dark'\nbackground='#101820'",
	)
	.unwrap();
	images.prepare(
		&doc,
		Path::new("note.md"),
		1,
		false,
		&dark,
		&crate::test_support::fonts(),
	);
	images.wait();
	let dark = painted(&images);
	assert_ne!(light, dark);
	// The diagram paints its own background over the whole canvas.
	assert_eq!(&dark[..4], &[0x10, 0x18, 0x20, 255]);
}

#[test]
fn a_theme_generation_change_invalidates_only_the_affected_entries() {
	let diagram = Source::Diagram {
		language: "mermaid".into(),
		source: "graph TD\n A-->B\n".into(),
	};
	let svg = Source::File("a.svg".into());
	let bitmap = Source::File("a.png".into());
	let (diagram_theme, svg_theme) = (10, 20);
	let changed = |source: &Source, svg: bool, rendered: u64| {
		theme_generation_changed(
			source,
			svg,
			rendered,
			diagram_theme,
			svg_theme,
		)
	};
	// A diagram follows the diagram generation alone.
	assert!(changed(&diagram, false, 9));
	assert!(!changed(&diagram, false, 10));
	assert!(changed(&diagram, false, svg_theme));
	// A standalone SVG follows the generic SVG generation alone.
	assert!(changed(&svg, true, 19));
	assert!(!changed(&svg, true, 20));
	assert!(changed(&svg, true, diagram_theme));
	// Neither generation invalidates a bitmap.
	assert!(!changed(&bitmap, false, 0));
	assert!(!changed(&bitmap, false, diagram_theme));
	assert!(!changed(&bitmap, false, svg_theme));
	// A source that has not decoded as an SVG carries no themed pixels.
	assert!(!changed(&svg, false, 0));
}

#[test]
fn schedule_key_keeps_demand_priority_apart_from_theme_invalidation() {
	use markview_layout::image::ImageDemand;
	let source = Source::File("a.svg".into());
	let demand = HashMap::from([(
		"a.svg".into(),
		ImageDemand {
			size: (40, 20),
			needs_pixels: false,
		},
	)]);
	let requested = |rendered| {
		schedule_key(
			&source,
			&themed_entry(&["a.svg"], true, rendered),
			&demand,
			3,
			7,
		)
	};
	let current = requested(7);
	assert_eq!(current.requested, demand.get("a.svg").copied());
	assert_eq!(current.theme, 7);
	assert!(!current.stale);
	assert!(!current.priority(), "a demanded entry sorts first");
	// Staleness is independent of priority: the same demand keeps its rank
	// while only `stale` flips.
	let stale = requested(6);
	assert_eq!(stale.requested, current.requested);
	assert_eq!(stale.priority(), current.priority());
	assert!(stale.stale);
	// Without demand the same stale entry sorts last.
	let undemanded = schedule_key(
		&source,
		&themed_entry(&["a.svg"], true, 6),
		&HashMap::new(),
		3,
		7,
	);
	assert_ne!(undemanded.requested, current.requested);
	assert!(undemanded.priority());
}

#[test]
fn a_diagram_failure_does_not_outlive_its_theme() {
	// A text size far past the pixel limit makes the drawing fail.
	let doc = markview_commonmark::parse(
		"```mermaid\ngraph TD\n A[Start] --> B[End]\n```\n",
	);
	let mut specs = Vec::new();
	for block in doc.blocks() {
		block.images(&mut specs);
	}
	let src = resource_key(specs[0], Path::new("note.md"));
	let mut images = images(true);
	let huge = Stylesheet::parse(
		"format_version=4\nversion=1\n[mermaid]\nfont_size=4000",
	)
	.unwrap();
	images.prepare(
		&doc,
		Path::new("note.md"),
		1,
		false,
		&huge,
		&crate::test_support::fonts(),
	);
	images.wait();
	assert!(images.snapshot.entries[&src].error.is_some());
	// The next theme draws a size that fits, and must get its own chance.
	let dark = Stylesheet::parse(
		"format_version=4\nversion=1\n[mermaid]\ntheme='dark'",
	)
	.unwrap();
	images.prepare(
		&doc,
		Path::new("note.md"),
		1,
		false,
		&dark,
		&crate::test_support::fonts(),
	);
	images.wait();
	let entry = &images.snapshot.entries[&src];
	assert!(entry.error.is_none(), "{entry:?}");
	assert!(entry.size.is_some());
}

#[test]
fn a_failure_from_the_previous_theme_is_retried() {
	let mut images = images(true);
	// The test delivers completions itself, so no real job can race it.
	let (send, recv) = mpsc::channel();
	images.recv = recv;
	let doc = markview_commonmark::parse("```mermaid\ngraph TD\n A-->B\n```\n");
	let mut specs = Vec::new();
	for block in doc.blocks() {
		block.images(&mut specs);
	}
	let path = Path::new("note.md");
	let src = super::source::resolve(
		&specs[0].source,
		path,
		None,
		&crate::security::Security::local(crate::security::Trust::Trusted),
	)
	.unwrap();
	images.prepare(
		&doc,
		path,
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	// A job under the current theme is still in flight when the reader
	// switches, and it is about to fail.
	let old_ticket = {
		let e = images.entries.get_mut(&src).unwrap();
		e.busy = true;
		e.ticket = VERSION.fetch_add(1, Ordering::Relaxed);
		e.ticket
	};
	let dark = Stylesheet::parse(
		"format_version=4\nversion=1\n[mermaid]\ntheme='dark'",
	)
	.unwrap();
	images.prepare(&doc, path, 1, false, &dark, &crate::test_support::fonts());
	assert!(images.entries[&src].busy);
	send.send(Finished {
		source: src.clone(),
		generation: images.generation,
		ticket: old_ticket,
		result: Err(anyhow::Error::msg(
			"Image exceeds 16 million pixels or has invalid dimensions",
		)),
	})
	.unwrap();
	images.poll();
	// The failure belonged to the old theme: the new one was scheduled.
	let entry = &images.entries[&src];
	assert!(entry.info.error.is_none(), "{:?}", entry.info.error);
	assert!(entry.busy, "the diagram was not scheduled again");
	assert_ne!(entry.ticket, old_ticket);
}

#[test]
fn compatibility_fixtures_render_every_diagram() {
	let fonts = crate::test_support::fonts();
	let sheet = Stylesheet::default();
	for (source, count) in [
		(include_str!("../../tests/fixtures/diagrams/math.md"), 2),
		(include_str!("../../tests/fixtures/diagrams/subgraph.md"), 1),
		(
			include_str!("../../tests/fixtures/diagrams/compatibility.md"),
			5,
		),
	] {
		let doc = markview_commonmark::parse(source);
		let mut images =
			Images::with_cache_and_fonts(true, None, fonts.clone());
		images.prepare(&doc, Path::new("note.md"), 1, false, &sheet, &fonts);
		images.wait();
		assert_eq!(images.snapshot.entries.len(), count);
		let pixels = images.snapshot.decoded();
		assert_eq!(pixels.len(), count);
		for (key, info) in &images.snapshot.entries {
			assert!(info.error.is_none(), "{key}: {info:?}");
			let (colors, _) = pixels[key].rgba.as_chunks::<4>();
			assert!(
				colors.iter().any(|pixel| *pixel != colors[0]),
				"{key}: blank diagram"
			);
		}
	}
}

#[test]
fn broken_mermaid_diagram_becomes_an_error_placeholder() {
	// An unclosed subgraph is invalid; it must not panic or blank the reader.
	let source = "```mermaid\nflowchart LR\n subgraph S\n  A-->B\n```\n";
	let doc = markview_commonmark::parse(source);
	let mut specs = Vec::new();
	for block in doc.blocks() {
		block.images(&mut specs);
	}
	let src = resource_key(specs[0], Path::new("note.md"));
	let mut images = images(false);
	images.prepare(
		&doc,
		Path::new("note.md"),
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	images.wait();
	let entry = &images.snapshot.entries[&src];
	assert!(entry.error.is_some());
	assert_eq!(entry.size, None);
	assert!(!images.snapshot.decoded().contains_key(&src));
	let doc =
		markview_commonmark::parse("```mermaid\nflowchart LR\n A-->B\n```\n");
	let mut specs = Vec::new();
	for block in doc.blocks() {
		block.images(&mut specs);
	}
	images.prepare(
		&doc,
		Path::new("note.md"),
		2,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	images.wait();
	let key = resource_key(specs[0], Path::new("note.md"));
	assert!(images.snapshot.entries[&key].error.is_none());
	assert!(images.snapshot.decoded().contains_key(&key));
}

#[test]
fn diagram_nesting_budget_accepts_the_limit_and_rejects_one_more() {
	let nested = |groups: usize| {
		format!("A[\"$${}x{}$$\"]", "^{".repeat(groups), "}".repeat(groups))
	};
	assert!(diagram::within_nesting_budget(&nested(
		diagram::MAX_LABEL_NESTING
	)));
	assert!(!diagram::within_nesting_budget(&nested(
		diagram::MAX_LABEL_NESTING + 1
	)));
}

#[test]
fn pathological_mermaid_label_nesting_becomes_an_error_placeholder() {
	// The reproduction from the review: one node whose quoted label nests
	// 2,600 `^{` groups inside `$$` math. At 7,823 bytes it passes the source
	// and graph budgets, but the text normalizer recurses once per group and
	// overflows a worker's default stack in a debug build. A stack overflow
	// aborts the process, so the nesting bound must reject it before layout.
	// Completing this test at all is the no-abort assertion.
	let code = format!(
		"flowchart TD\nA[\"$${}x{}$$\"]",
		"^{".repeat(2600),
		"}".repeat(2600)
	);
	assert!(
		code.len() < diagram::MAX_SOURCE_BYTES,
		"the reproduction must pass the source cap: {} bytes",
		code.len()
	);
	let (images, src) = fence_images(&code);
	let entry = &images.snapshot.entries[&src];
	assert!(
		entry.error.as_deref().is_some_and(|e| e.contains("nest")),
		"{entry:?}"
	);
	assert_eq!(entry.size, None);
	assert!(!images.snapshot.decoded().contains_key(&src));
}

#[test]
fn pathological_mermaid_chain_becomes_an_error_placeholder() {
	// The reproduction from the review: a 20,000-edge chain, about 298 KiB.
	// The layout's recursive traversal overflows a default worker stack on
	// this, and a stack overflow aborts the process, so the bound must reject
	// the source before the renderer is called.
	let mut code = String::from("flowchart TD\n");
	for i in 0..20_000 {
		code.push_str(&format!("N{i}-->N{}\n", i + 1));
	}
	let (images, src) = fence_images(&code);
	let entry = &images.snapshot.entries[&src];
	assert!(
		entry
			.error
			.as_deref()
			.is_some_and(|e| e.contains("exceeds")),
		"{entry:?}"
	);
	assert_eq!(entry.size, None);
	assert!(!images.snapshot.decoded().contains_key(&src));
}

#[test]
fn mermaid_chain_at_the_flowchart_edge_limit_renders() {
	let edges = diagram::MAX_FLOWCHART_EDGES;
	let mut code = String::from("flowchart TD\n");
	for i in 0..edges {
		code.push_str(&format!("N{i}-->N{}\n", i + 1));
	}
	let (images, src) = fence_images(&code);
	let entry = &images.snapshot.entries[&src];
	assert!(entry.error.is_none(), "{entry:?}");
	let (width, height) = entry.size.expect("diagram size");
	assert!(width > 0 && height > 0);
	let pixels = images.snapshot.decoded();
	assert!(
		pixels[&src].rgba.chunks(4).any(|p| p[3] > 0),
		"blank diagram"
	);
}

#[test]
fn svg_renders_at_the_intrinsic_and_requested_size() {
	let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="#ff0000"/></svg>"##;
	let decoded = decode(svg, None).unwrap();
	assert!(decoded.svg);
	assert_eq!(decoded.intrinsic, (40, 20));
	assert_eq!((decoded.pixels.width, decoded.pixels.height), (40, 20));
	assert_eq!(&decoded.pixels.rgba[..4], &[255, 0, 0, 255]);
	let scaled = decode(svg, Some((80, 40))).unwrap();
	assert_eq!(scaled.intrinsic, (40, 20));
	assert_eq!((scaled.pixels.width, scaled.pixels.height), (80, 40));
	assert!(decode(b"not an image", None).is_err());
}

#[test]
fn downsampling_transparency_keeps_straight_alpha_color() {
	let mut bytes = Vec::new();
	image::DynamicImage::ImageRgba8(
		RgbaImage::from_raw(2, 1, vec![255, 255, 255, 255, 0, 0, 0, 0])
			.unwrap(),
	)
	.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
	.unwrap();
	let decoded = decode(&bytes, Some((1, 1))).unwrap();
	let pixel = &decoded.pixels.rgba[..4];
	assert_eq!(&pixel[..3], &[255, 255, 255]);
	assert!(pixel[3] == 127 || pixel[3] == 128, "{pixel:?}");
}

#[test]
fn an_initial_bitmap_raster_fits_the_column_at_a_two_x_display() {
	assert_eq!(
		super::initial_bitmap_target((4000, 3000), 760.),
		(1520, 1140)
	);
	assert_eq!(super::initial_bitmap_target((320, 200), 760.), (320, 200));
}

#[test]
fn bitmap_rasters_follow_the_requested_size_without_upscaling() {
	let bytes = png(40, 20, [1, 2, 3, 255]);
	let decoded = decode(&bytes, Some((20, 10))).unwrap();
	assert_eq!(decoded.intrinsic, (40, 20));
	assert_eq!((decoded.pixels.width, decoded.pixels.height), (20, 10));
	let not_upscaled = decode(&bytes, Some((80, 40))).unwrap();
	assert_eq!(not_upscaled.intrinsic, (40, 20));
	assert_eq!(
		(not_upscaled.pixels.width, not_upscaled.pixels.height),
		(40, 20)
	);
}

#[test]
fn gpu_frame_draws_decoded_images() -> Result<()> {
	use crate::{
		layout::{LayoutEngine, LayoutOptions},
		render::{Renderer, View},
	};
	let dir = crate::test_support::TestDir::new();
	let path = dir.path().join("note.md");
	let source =
		"![png](a.png)\n\n<img src=\"b.svg\" width=\"80\">\n\n![svg](b.svg)\n";
	fs::write(&path, source)?;
	fs::write(dir.path().join("a.png"), png(40, 30, [255, 0, 255, 255]))?;
	fs::write(
		dir.path().join("b.svg"),
		br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="40" height="30" fill="#00ffff"/></svg>"##,
	)?;
	let doc = markview_commonmark::parse(source.to_string());
	let mut images = images(true);
	images.prepare(
		&doc,
		&path,
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	images.wait();
	let mut snapshot = LayoutEngine::new().layout_with_images(
		&doc,
		&LayoutOptions {
			width: 400.,
			fonts: crate::test_support::fonts(),
			..Default::default()
		},
		&images.snapshot,
	);
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	let target = renderer.offscreen(400, 300);
	let horizontal = HashMap::new();
	let view = View {
		selection: None,
		revision: 1,
		width: 400,
		height: 300,
		scale: 1.,
		scroll: 0.,
		left: 0.,
		top: 0.,
		bottom: 0.,
		theme: crate::render::Theme::Light,
		horizontal: &horizontal,
		right: 0.0,
		hovered_link: None,
		held_overflow: None,
	};
	// A frame republishes demand and reloads pixels after interrupted cache updates.
	images.resident.clear();
	images.publish_pixels();

	let submission = renderer.render(
		&snapshot,
		&view,
		&[],
		&target.create_view(&Default::default()),
	)?;
	renderer.wait(Some(submission))?;
	assert_eq!(
		images.snapshot.pixels.demand(images.snapshot.generation)["b.svg"].size,
		(80, 60)
	);
	images.wait();
	assert_eq!(images.snapshot.decoded()["b.svg"].width, 80);
	// Updating the resource metadata through layout also updates Draw versions.
	snapshot = LayoutEngine::new().layout_with_images(
		&doc,
		&LayoutOptions {
			width: 400.,
			fonts: crate::test_support::fonts(),
			..Default::default()
		},
		&images.snapshot,
	);
	let submission = renderer.render(
		&snapshot,
		&view,
		&[],
		&target.create_view(&Default::default()),
	)?;
	renderer.wait(Some(submission))?;
	let output = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
		.join("artifacts/images.png");
	fs::create_dir_all(output.parent().unwrap())?;
	renderer.save_png(&target, &output)?;
	let frame = image::open(&output)?.to_rgb8();
	let count = |want: [u8; 3]| {
		frame
			.pixels()
			.filter(|p| {
				let p = p.0;
				(0..3).all(|i| p[i].abs_diff(want[i]) <= 6)
			})
			.count()
	};
	assert!(count([255, 0, 255]) > 800, "PNG pixels missing");
	assert!(count([0, 255, 255]) > 800, "SVG pixels missing");
	Ok(())
}

#[test]
fn loader_publishes_pixels_and_reports_failures() {
	let dir = crate::test_support::TestDir::new();
	let path = dir.path().join("note.md");
	let source = "![a](a.png) ![b](missing.png)";
	fs::write(&path, source).unwrap();
	fs::write(dir.path().join("a.png"), png(6, 4, [9, 8, 7, 255])).unwrap();
	let doc = markview_commonmark::parse(source.to_string());
	let mut images = images(true);
	images.prepare(
		&doc,
		&path,
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	images.wait();
	assert_eq!(images.snapshot.entries["a.png"].size, Some((6, 4)));
	assert!(images.snapshot.entries["a.png"].error.is_none());
	assert!(images.snapshot.entries["missing.png"].error.is_some());
	let pixels = images.snapshot.decoded();
	assert_eq!(pixels["a.png"].width, 6);
	assert!(!pixels.contains_key("missing.png"));
}

/// A FIFO with no writer is refused instead of holding an image pipeline.
#[test]
fn a_fifo_image_is_refused_without_blocking_the_scheduler() {
	if !markview_platform::test_support::special_files() {
		return;
	}
	let dir = crate::test_support::TestDir::new();
	let path = dir.path().join("note.md");
	let source = "![a](pipe.png) ![b](b.png)";
	fs::write(&path, source).unwrap();
	fs::write(dir.path().join("b.png"), png(6, 4, [9, 8, 7, 255])).unwrap();
	markview_platform::test_support::fifo(dir.path().join("pipe.png"));
	let doc = markview_commonmark::parse(source.to_string());
	let mut images = images(true);
	images.prepare(
		&doc,
		&path,
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	let (send, recv) = std::sync::mpsc::channel();
	std::thread::spawn(move || {
		images.wait();
		let _ = send.send(images);
	});
	let images = recv
		.recv_timeout(std::time::Duration::from_secs(30))
		.expect("a FIFO image wedged the scheduler");
	// The FIFO fails, and the four slots stay free for the regular image.
	assert!(images.snapshot.entries["pipe.png"].error.is_some());
	assert_eq!(images.snapshot.entries["b.png"].size, Some((6, 4)));
}

#[test]
fn a_changed_local_image_reloads_without_pixel_demand() {
	let dir = crate::test_support::TestDir::new();
	let path = dir.path().join("note.md");
	let file = dir.path().join("a.png");
	fs::write(&file, png(2, 2, [1, 2, 3, 255])).unwrap();
	let mut images = images(true);
	images.prepare(
		&markview_commonmark::parse("![a](a.png)"),
		&path,
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	images.wait();
	assert_eq!(images.snapshot.entries["a.png"].size, Some((2, 2)));
	let version = images.snapshot.entries["a.png"].version;
	fs::write(&file, png(7, 5, [9, 8, 7, 255])).unwrap();
	let modified = images
		.entries
		.values()
		.next()
		.unwrap()
		.stamp
		.unwrap()
		.1
		.unwrap()
		+ Duration::from_secs(1);
	fs::File::options()
		.write(true)
		.open(&file)
		.unwrap()
		.set_times(fs::FileTimes::new().set_modified(modified))
		.unwrap();
	images.poll_at = Instant::now();
	assert!(images.poll());
	assert!(images.entries.values().next().unwrap().busy);
	images.wait();
	assert_eq!(images.snapshot.entries["a.png"].size, Some((7, 5)));
	assert_ne!(images.snapshot.entries["a.png"].version, version);
	let pixels = images.snapshot.decoded();
	assert_eq!((pixels["a.png"].width, pixels["a.png"].height), (7, 5));
	assert_eq!(&pixels["a.png"].rgba[..4], &[9, 8, 7, 255]);
}

#[test]
fn a_changed_svg_aspect_updates_the_viewers_raster() {
	let dir = crate::test_support::TestDir::new();
	let path = dir.path().join("note.md");
	let file = dir.path().join("a.svg");
	let svg = |w, h| {
		format!(
			"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\"><rect width=\"{w}\" height=\"{h}\" fill=\"red\"/></svg>"
		)
	};
	fs::write(&file, svg(40, 30)).unwrap();
	let mut images = images(true);
	images.prepare(
		&markview_commonmark::parse("![a](a.svg)"),
		&path,
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	images.wait();
	let demand = |images: &mut Images, size| {
		images.snapshot.pixels.publish_demand(
			images.snapshot.generation,
			HashMap::from([(
				"a.svg".into(),
				markview_layout::image::ImageDemand {
					size,
					needs_pixels: false,
				},
			)]),
		);
		images.wait();
	};
	demand(&mut images, (40, 30));
	for size in [(40, 20), (30, 20)] {
		fs::write(&file, svg(size.0, size.1)).unwrap();
		let modified = images
			.entries
			.values()
			.next()
			.unwrap()
			.stamp
			.unwrap()
			.1
			.unwrap()
			+ Duration::from_secs(1);
		fs::File::options()
			.write(true)
			.open(&file)
			.unwrap()
			.set_times(fs::FileTimes::new().set_modified(modified))
			.unwrap();
		images.poll_at = Instant::now();
		assert!(images.poll());
		images.wait();
		assert_eq!(images.snapshot.entries["a.svg"].size, Some(size));
		// The new layout requests the updated intrinsic proportions.
		demand(&mut images, size);
		let pixels = images.snapshot.decoded()["a.svg"].clone();
		assert_eq!((pixels.width, pixels.height), size);
	}
}

#[test]
fn renamed_alias_reuses_pixels_and_removed_aliases_are_released() {
	let dir = crate::test_support::TestDir::new();
	let path = dir.path().join("note.md");
	fs::write(dir.path().join("a.png"), png(6, 4, [1, 2, 3, 255])).unwrap();
	let mut images = images(true);
	images.prepare(
		&markview_commonmark::parse("![a](a.png)"),
		&path,
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	images.wait();
	let first = images.snapshot.decoded()["a.png"].clone();
	let version = images.snapshot.entries["a.png"].version;
	images.prepare(
		&markview_commonmark::parse("![a](./a.png)"),
		&path,
		2,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	assert_eq!(images.snapshot.entries["./a.png"].version, version);
	let pixels = images.snapshot.decoded();
	assert!(!pixels.contains_key("a.png"));
	assert!(Arc::ptr_eq(&first, &pixels["./a.png"]));
}

#[test]
fn obsolete_completion_cannot_replace_a_readded_resource() {
	let mut images = images(true);
	let (send, recv) = mpsc::channel();
	images.recv = recv;
	let path = Path::new("/unused/note.md");
	let doc = markview_commonmark::parse("![a](a.png)");
	images.prepare(
		&doc,
		path,
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	let src = source("a.png", path).unwrap();
	let old_ticket = images.entries[&src].ticket;
	images.prepare(
		&markview_commonmark::parse("no image"),
		path,
		2,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	images.prepare(
		&doc,
		path,
		3,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	assert_ne!(images.entries[&src].ticket, old_ticket);
	send.send(Finished {
		source: src.clone(),
		generation: images.generation,
		ticket: old_ticket,
		result: decode(&png(2, 2, [0, 0, 0, 255]), None)
			.and_then(|decoded| Loaded::new(decoded, false)),
	})
	.unwrap();
	images.poll();
	assert!(images.entries[&src].busy);
	assert_eq!(images.snapshot.entries["a.png"].size, None);
}

#[test]
fn pixel_budget_counts_allocations_and_evicts_even_when_all_are_visible() {
	use markview_layout::image::ImageDemand;
	let a = decode(&png(2, 2, [1, 0, 0, 255]), None).unwrap().pixels;
	let b = decode(&png(2, 2, [2, 0, 0, 255]), None).unwrap().pixels;
	let mut pixels =
		HashMap::from([("a".into(), a.clone()), ("alias".into(), a)]);
	assert_eq!(pixel_bytes(&pixels), 16);
	let demand = HashMap::from([
		(
			"a".into(),
			ImageDemand {
				size: (2, 2),
				needs_pixels: false,
			},
		),
		(
			"alias".into(),
			ImageDemand {
				size: (2, 2),
				needs_pixels: false,
			},
		),
	]);
	cache_pixels(&mut pixels, &["b".into()], b, &demand, 16);
	assert_eq!(pixel_bytes(&pixels), 16);
	assert_eq!(pixels.len(), 1);
	assert!(pixels.contains_key("b"));
}

#[test]
fn vector_demand_merges_alias_sizes_and_gpu_residency_avoids_refetch() {
	use markview_layout::image::ImageDemand;
	let dir = crate::test_support::TestDir::new();
	let path = dir.path().join("note.md");
	fs::write(
		dir.path().join("a.svg"),
		br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"/>"#,
	)
	.unwrap();
	let mut images = images(true);
	images.prepare(
		&markview_commonmark::parse("![a](a.svg) ![b](./a.svg)"),
		&path,
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	images.wait();
	images.snapshot.pixels.publish_demand(
		images.snapshot.generation,
		HashMap::from([
			(
				"a.svg".into(),
				ImageDemand {
					size: (160, 80),
					needs_pixels: false,
				},
			),
			(
				"./a.svg".into(),
				ImageDemand {
					size: (80, 40),
					needs_pixels: false,
				},
			),
		]),
	);
	images.wait();
	let version = images.snapshot.entries["a.svg"].version;
	assert_eq!(
		images.entries.values().next().unwrap().raster,
		Some((160, 80))
	);
	images.resident.clear();
	images.publish_pixels();
	images.poll();
	assert!(!images.entries.values().next().unwrap().busy);
	assert_eq!(images.snapshot.entries["a.svg"].version, version);
}

#[test]
fn private_and_local_addresses_are_refused() {
	use std::net::IpAddr;
	for ip in [
		"127.0.0.1",
		"10.0.0.1",
		"172.16.0.1",
		"192.168.1.1",
		"169.254.1.1",
		"0.0.0.0",
		"100.64.0.1",
		"240.0.0.1",
		"192.0.2.5",
		"224.0.0.1",
		"::1",
		"fe80::1",
		"fd00::1",
		"::ffff:127.0.0.1",
	] {
		let ip: IpAddr = ip.parse().unwrap();
		assert!(!crate::net::permitted(ip), "{ip}");
	}
	for ip in ["8.8.8.8", "1.1.1.1", "93.184.216.34", "2606:4700::1111"] {
		let ip: IpAddr = ip.parse().unwrap();
		assert!(crate::net::permitted(ip), "{ip}");
	}
}

#[test]
fn bracketed_ipv6_hosts_are_parsed_and_refused_before_connecting() {
	// `Url::host_str` keeps the brackets; a lookup on "[::1]" fails, which
	// used to report a resolution error instead of the address policy.
	for url in [
		"http://[::1]:8080/x.png",
		"http://[fe80::1]:8080/x.png",
		"http://[fd00::1]:8080/x.png",
	] {
		let error = tokio::runtime::Builder::new_current_thread()
			.enable_all()
			.build()
			.unwrap()
			.block_on(crate::net::get(
				url,
				&crate::net::Validators::default(),
				super::source::MAX_BYTES as u64,
				"Image",
				&reqwest::header::HeaderMap::new(),
				&crate::security::Security::default(),
			))
			.err()
			.unwrap()
			.to_string();
		assert!(error.contains("Permission required"), "{url}: {error}");
	}
}

#[test]
fn remote_images_are_capped_per_document_and_revision() {
	// The documentation range is refused without a connection, so this test
	// exercises the cap and the address policy without touching the network.
	let many = |count: usize| {
		let mut source = String::new();
		for i in 0..count {
			source.push_str(&format!("![a](http://192.0.2.1/{i}.png)\n\n"));
		}
		markview_commonmark::parse(source)
	};
	let doc = many(130);
	let path = std::path::Path::new("note.md");
	let mut images = images(false);
	images.prepare(
		&doc,
		path,
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	assert_eq!(images.deferred_remote(), 2);
	// Reloading the same revision does not change which images were deferred.
	images.prepare(
		&doc,
		path,
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	assert_eq!(images.deferred_remote(), 2);
	// Lifting the cap schedules the remainder for this revision only.
	images.prepare(
		&doc,
		path,
		1,
		true,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	assert_eq!(images.deferred_remote(), 0);
	// The next revision is capped again.
	images.prepare(
		&doc,
		path,
		2,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	assert_eq!(images.deferred_remote(), 2);
	// A different document is never affected by another tab's exemption, even
	// when its own preparation asks for the cap.
	images.prepare(
		&doc,
		std::path::Path::new("other.md"),
		1,
		true,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	assert_eq!(images.deferred_remote(), 0);
	let other = many(131);
	images.prepare(
		&other,
		std::path::Path::new("other.md"),
		2,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	assert_eq!(images.deferred_remote(), 3);
	images.prepare(
		&doc,
		path,
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	assert_eq!(images.deferred_remote(), 2);
}

#[test]
fn offline_serves_a_cached_remote_image_and_fails_without_one() {
	let dir = crate::test_support::TestDir::new();
	let root = dir.path().join("cache");
	let url = "https://example.com/cached.png";
	let bytes = png(5, 3, [4, 5, 6, 255]);
	// A stored entry with no expiry is stale; offline reading still wants it.
	super::cache::Cache::new(root.clone())
		.with_security(&crate::security::Security::local(
			crate::security::Trust::Trusted,
		))
		.put(url, Default::default(), &bytes);
	let path = dir.path().join("note.md");
	let document = format!("![a]({url})");
	fs::write(&path, &document).unwrap();
	let doc = markview_commonmark::parse(document);
	let mut images = Images::with_cache(true, Some(root));
	images.prepare(
		&doc,
		&path,
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	images.wait();
	let entry = &images.snapshot.entries[url];
	assert!(entry.error.is_none(), "{entry:?}");
	assert_eq!(entry.size, Some((5, 3)));
	assert_eq!(images.snapshot.decoded()[url].width, 5);
	// With nothing cached, `--offline` fails with the reader's usual message.
	let missing = "https://example.com/missing.png";
	let document = format!("![a]({missing})");
	fs::write(&path, &document).unwrap();
	let doc = markview_commonmark::parse(document);
	let mut images = Images::with_cache(true, None);
	images.prepare(
		&doc,
		&path,
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	images.wait();
	assert_eq!(
		images.snapshot.entries[missing].error.as_deref(),
		Some("Network images disabled (--offline)")
	);
}

#[test]
fn non_utf8_grants_preserve_remote_image_loading_and_cache_isolation() {
	if !markview_platform::test_support::special_files() {
		return;
	}
	use crate::security::{Resource, Security};

	let dir = crate::test_support::TestDir::new();
	let root = dir.path().join("cache");
	let file = dir
		.path()
		.join(markview_platform::test_support::raw_os_string(
			b"image-\xff.png".to_vec(),
		));
	let other =
		dir.path()
			.join(markview_platform::test_support::raw_os_string(
				b"image-\xfe.png".to_vec(),
			));
	let bytes = png(5, 3, [4, 5, 6, 255]);
	assert_eq!(file.to_string_lossy(), other.to_string_lossy());
	let url = "https://example.com/cached.png";
	let doc = markview_commonmark::parse(format!("![remote]({url})"));
	for selected in [false, true] {
		let grant = |path| {
			if selected {
				Resource::SelectedImage {
					source: "local.png".into(),
					path,
				}
			} else {
				Resource::File(path)
			}
		};
		let mut security = Security::default();
		security.grant(grant(file.clone()));
		super::cache::Cache::new(root.clone())
			.with_security(&security)
			.put(url, Default::default(), &bytes);
		let mut images = Images::with_cache(true, Some(root.clone()));
		images.set_security(security);
		images.prepare(
			&doc,
			&dir.path().join("note.md"),
			1,
			false,
			&Stylesheet::default(),
			&crate::test_support::fonts(),
		);
		images.wait();
		let key = key_for(&images, url);
		assert!(images.snapshot.entries[&key].error.is_none());
		assert_eq!(images.snapshot.decoded()[&key].width, 5);
		let mut security = Security::default();
		security.grant(grant(other.clone()));
		images.set_security(security);
		images.prepare(
			&doc,
			&dir.path().join("note.md"),
			1,
			false,
			&Stylesheet::default(),
			&crate::test_support::fonts(),
		);
		images.wait();
		let key = key_for(&images, url);
		assert!(images.snapshot.decoded().is_empty());
		assert!(images.snapshot.entries[&key].error.is_some());
	}
}

#[test]
fn resource_keys_include_resolution_and_authority_context() {
	let doc = markview_commonmark::parse("![a](pictures/a.png)");
	let mut specs = Vec::new();
	for block in doc.blocks() {
		block.images(&mut specs);
	}
	let image = &specs[0].source;
	let key = |document: &Path, security| {
		source::key(image, document, None, security)
	};
	let path = Path::new("/notes/note.md");
	let first = crate::security::Security::web(
		"https://first.example/posts/one".into(),
	);
	let second = crate::security::Security::web(
		"https://second.example/posts/one".into(),
	);
	assert_ne!(key(path, &first), key(path, &second));
	// Two web pages can show the same relative address; their cache keys stay
	// apart because each page's synthetic path participates.
	assert_ne!(
		key(Path::new("web:first"), &first),
		key(Path::new("web:second"), &first)
	);
	let mut allowed = first.clone();
	allowed.grant(crate::security::Resource::File(PathBuf::from(
		"/notes/pictures/a.png",
	)));
	assert_ne!(key(path, &first), key(path, &allowed));
	let untrusted =
		crate::security::Security::local(crate::security::Trust::Untrusted);
	assert_ne!(
		key(Path::new("/first/note.md"), &untrusted),
		key(Path::new("/second/note.md"), &untrusted)
	);
}

#[test]
fn evicted_image_pixels_reload_on_frame_demand() {
	let src = data_uri("image/png", &png(4, 3, [255, 0, 0, 255]));
	let doc = markview_commonmark::parse(format!("![image]({src})"));
	let mut loader = images(true);
	loader.prepare(
		&doc,
		Path::new("note.md"),
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	loader.wait();
	assert!(loader.snapshot.decoded().contains_key(&src));
	loader.resident.clear();
	loader.publish_pixels();

	assert!(loader.snapshot.decoded().is_empty());
	loader.snapshot.pixels.publish_demand(
		loader.snapshot.generation,
		HashMap::from([(
			src.clone(),
			markview_layout::image::ImageDemand {
				size: (4, 3),
				needs_pixels: true,
			},
		)]),
	);
	loader.schedule();
	loader.wait();
	assert!(loader.snapshot.decoded().contains_key(&src));
}

#[test]
fn released_image_jobs_cannot_publish_into_a_reopened_document() {
	struct Controlled(
		std::sync::mpsc::Sender<markview_layout::background::Task>,
	);
	impl markview_layout::background::Executor for Controlled {
		fn try_submit(
			&self,
			task: markview_layout::background::Task,
		) -> std::result::Result<(), markview_layout::background::Task>
		{
			self.0.send(task).map_err(|error| error.0)
		}
	}
	let services = Arc::new(crate::services::Services::new(4));
	let mut handle = services.handle.clone();
	let (tasks, recv) = std::sync::mpsc::channel();
	handle.cpu = Arc::new(Controlled(tasks));
	let (wake, woke) = std::sync::mpsc::channel();
	let mut images = Images::with_services(
		true,
		None,
		crate::test_support::fonts(),
		handle,
		Some(services),
		Arc::new(move || {
			let _ = wake.send(());
		}),
	);
	let src = data_uri("image/png", &png(2, 1, [20, 30, 40, 255]));
	let doc = markview_commonmark::parse(format!("![test]({src})"));
	let prepare = |images: &mut Images| {
		images.prepare(
			&doc,
			Path::new("note.md"),
			1,
			false,
			&Stylesheet::default(),
			&crate::test_support::fonts(),
		)
	};
	prepare(&mut images);
	let key = key_for(&images, &src);
	let old = recv.recv_timeout(Duration::from_secs(5)).unwrap();
	let generation = images.snapshot.generation;
	images.release();
	prepare(&mut images);
	assert_ne!(images.snapshot.generation, generation);
	let current = recv.recv_timeout(Duration::from_secs(5)).unwrap();
	old.run();
	woke.recv_timeout(Duration::from_secs(5)).unwrap();
	images.poll();
	assert!(images.snapshot.decoded().is_empty());
	current.run();
	while images.snapshot.decoded().is_empty() {
		woke.recv_timeout(Duration::from_secs(5)).unwrap();
		images.poll();
	}
	assert_eq!(images.snapshot.decoded()[&key].width, 2);
	let snapshot = images.snapshot.clone();
	let released = Arc::downgrade(&snapshot.decoded()[&key]);
	images.release();
	assert!(snapshot.decoded().is_empty());
	assert!(released.upgrade().is_none());
	assert!(images.resident.is_empty());
}

#[test]
fn repeated_document_release_reclaims_pixels_with_shared_services() {
	let services = Arc::new(crate::services::Services::new(4));
	let fonts = crate::test_support::fonts();
	let src = data_uri("image/png", &png(64, 48, [20, 30, 40, 255]));
	let doc = markview_commonmark::parse(format!("![test]({src})"));
	let mut images = Images::shared(true, fonts.clone(), &services);
	for index in 0..24 {
		images.prepare(
			&doc,
			&PathBuf::from(format!("document-{index}.md")),
			index,
			false,
			&Stylesheet::default(),
			&fonts,
		);
		images.wait();
		let snapshot = images.snapshot.clone();
		let key = key_for(&images, &src);
		let weak = Arc::downgrade(&snapshot.decoded()[&key]);
		images.release();
		assert!(weak.upgrade().is_none());
		assert!(snapshot.decoded().is_empty());
		assert!(images.entries.is_empty() && images.resident.is_empty());
	}
	drop(images);
	drop(services);
}

/// A job that stops reporting must not hold a headless wait forever.
#[test]
fn a_stalled_job_is_abandoned_instead_of_waited_on() {
	let mut images = images(true);
	let source = Source::File(PathBuf::from("never.png"));
	images.entries.insert(
		source.clone(),
		Entry {
			cancel: images.services.cancel.child_token(),
			target: None,
			pdf: None,
			ticket: 0,
			aliases: vec!["never.png".into()],
			info: ImageInfo::default(),
			stamp: None,
			busy: true,
			svg: false,
			raster: None,
			theme: 0,
		},
	);
	let started = std::time::Instant::now();
	images.wait_for(Duration::from_millis(50));
	assert!(
		started.elapsed() < Duration::from_secs(5),
		"the wait did not give up on a stalled job"
	);
	let entry = &images.snapshot.entries["never.png"];
	assert_eq!(entry.error.as_deref(), Some(STALLED));
	assert!(entry.size.is_none());
}

/// A failed job is pipeline progress: it freed its slot, so a run of normal
/// failures must not read as a jam.
///
/// This is the shape the reviewer described: batches that fail without ever
/// decoding must not accumulate into a deadline that cancels a healthy job
/// which only just started.
#[test]
fn failing_batches_do_not_cancel_a_later_healthy_job() {
	let mut images = images(true);
	let deadline = Duration::from_millis(60);
	let cancel = images.services.cancel.child_token();
	let entry = |busy: bool, alias: &str, ticket: u64| Entry {
		cancel: cancel.clone(),
		target: None,
		pdf: None,
		ticket,
		aliases: vec![alias.into()],
		info: ImageInfo::default(),
		stamp: None,
		busy,
		svg: false,
		raster: None,
		theme: 0,
	};
	let sources: Vec<Source> = (0..4)
		.map(|index| {
			Source::Http(format!("https://example.invalid/{index}.png"))
		})
		.collect();
	for (ticket, source) in sources.iter().enumerate() {
		images
			.entries
			.insert(source.clone(), entry(true, "failed.png", ticket as u64));
	}
	// A healthy image whose job is running the whole time.
	let healthy = Source::File(PathBuf::from("healthy.png"));
	images
		.entries
		.insert(healthy.clone(), entry(true, "healthy.png", 99));
	let healthy_cancel = images.entries[&healthy].cancel.clone();
	let done = images.done.clone();

	// Advance time and report one job per poll. Total time exceeds the
	// deadline, but every completion must reset it regardless of its result.
	let start = Instant::now();
	let generation = images.generation;
	let mut tick = 0;
	images.wait_with_clock(deadline, || {
		if tick < sources.len() {
			done.send(Finished {
				ticket: tick as u64,
				source: sources[tick].clone(),
				generation,
				result: Err(anyhow::anyhow!("Cannot open image")),
			})
			.unwrap();
		} else if tick == sources.len() {
			done.send(Finished {
				ticket: 99,
				source: healthy.clone(),
				generation,
				result: Ok(Loaded {
					intrinsic: (4, 3),
					raster: (4, 3),
					svg: false,
					pixels: None,
					pdf: None,
				}),
			})
			.unwrap();
		}
		let now = start + deadline / 2 * tick as u32;
		tick += 1;
		now
	});
	assert!(
		!healthy_cancel.is_cancelled(),
		"a healthy job was cancelled because earlier requests failed"
	);
	let healthy = &images.entries[&healthy];
	assert_eq!(healthy.info.size, Some((4, 3)), "a healthy image was lost");
	assert!(healthy.info.error.is_none(), "{:?}", healthy.info.error);
}

/// A failed job is pipeline progress: it freed its slot, so a run of normal
/// failures must not read as a jam.
#[test]
fn a_failed_job_counts_as_pipeline_progress() {
	let mut images = images(true);
	let source = Source::Http("https://example.invalid/a.png".into());
	let cancel = images.services.cancel.child_token();
	images.entries.insert(
		source.clone(),
		Entry {
			cancel,
			target: None,
			pdf: None,
			ticket: 7,
			aliases: vec!["a.png".into()],
			info: ImageInfo::default(),
			stamp: None,
			busy: true,
			svg: false,
			raster: None,
			theme: 0,
		},
	);
	let before = images.completed;
	images
		.done
		.send(Finished {
			ticket: 7,
			source: source.clone(),
			generation: images.generation,
			result: Err(anyhow::anyhow!("Cannot open image")),
		})
		.unwrap();
	images.poll();
	assert_eq!(
		images.completed,
		before + 1,
		"a failed job did not count as progress"
	);
	// Its own reason stands; a wait must not overwrite it as a stall.
	let entry = &images.entries[&source];
	assert_eq!(entry.info.error.as_deref(), Some("Cannot open image"));
	assert!(!entry.busy);
}

/// Abandoning a job that stopped reporting must leave the entries queued
/// behind it loadable.
#[test]
fn abandoning_a_stalled_job_keeps_queued_images_loadable() {
	let mut images = images(true);
	let cancel = images.services.cancel.child_token();
	let entry = |busy: bool, alias: &str| Entry {
		cancel: cancel.clone(),
		target: None,
		pdf: None,
		ticket: 0,
		aliases: vec![alias.into()],
		info: ImageInfo::default(),
		stamp: None,
		busy,
		svg: false,
		raster: None,
		theme: 0,
	};
	let running = Source::File(PathBuf::from("running.png"));
	let queued = Source::File(PathBuf::from("queued.png"));
	images
		.entries
		.insert(running.clone(), entry(true, "running.png"));
	images
		.entries
		.insert(queued.clone(), entry(false, "queued.png"));
	// The first deadline only gives up on jobs that stopped reporting.
	images.fail_unfinished(false);
	assert_eq!(
		images.snapshot.entries["running.png"].error.as_deref(),
		Some(STALLED)
	);
	// A queued entry never attempted a read, so it must stay schedulable: a
	// recorded error would stop `schedule` from ever starting it.
	let queued = &images.entries[&queued];
	assert!(queued.info.error.is_none(), "{:?}", queued.info.error);
	assert!(!queued.busy);
}

/// A queue behind pipelines that never free still settles, bounded by two
/// deadlines: the first frees the slots their jobs held, and the second gives up
/// on the queue when those slots never come back.
#[test]
fn a_queue_behind_held_pipelines_settles_boundedly() {
	let dir = crate::test_support::TestDir::new();
	let path = dir.path().join("note.md");
	let mut markdown = String::new();
	for index in 0..8 {
		let name = format!("img{index}.png");
		fs::write(dir.path().join(&name), png(4, 3, [1, 2, 3, 255])).unwrap();
		markdown.push_str(&format!("![{index}]({name})\n\n"));
	}
	fs::write(&path, &markdown).unwrap();
	let doc = markview_commonmark::parse(markdown);
	let mut images = images(true);
	// Every pipeline is held elsewhere, so no scheduled job can ever read.
	let _held: Vec<_> = (0..4)
		.filter_map(|_| images.pipelines.clone().try_acquire_owned().ok())
		.collect();
	assert_eq!(_held.len(), 4, "the pipelines were not full");
	images.prepare(
		&doc,
		&path,
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	let started = std::time::Instant::now();
	images.wait_for(Duration::from_millis(50));
	assert!(
		started.elapsed() < Duration::from_secs(5),
		"the wait did not settle the queue behind held pipelines"
	);
	assert!(
		images
			.entries
			.values()
			.all(|e| !e.busy && e.info.error.as_deref() == Some(STALLED)),
		"a queued image was left unsettled"
	);
}

/// A restored document queues first decodes behind the four pipelines. Every
/// one of them is pending, or a cached page would swap in pixels it lacks.
#[test]
fn queued_first_decodes_stay_loading_behind_full_pipelines() {
	let dir = crate::test_support::TestDir::new();
	let path = dir.path().join("note.md");
	let mut markdown = String::new();
	for index in 0..8 {
		let name = format!("img{index}.png");
		fs::write(dir.path().join(&name), png(4, 3, [1, 2, 3, 255])).unwrap();
		markdown.push_str(&format!("![{index}]({name})\n\n"));
	}
	let doc = markview_commonmark::parse(markdown);
	let mut images = images(true);
	let _held: Vec<_> = (0..4)
		.filter_map(|_| images.pipelines.clone().try_acquire_owned().ok())
		.collect();
	assert_eq!(_held.len(), 4, "the pipelines were not full");
	images.prepare(
		&doc,
		&path,
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	assert_eq!(
		images
			.snapshot
			.entries
			.values()
			.filter(|info| info.loading)
			.count(),
		8
	);
}

#[test]
fn standalone_pictures_canonicalize_before_matching_grants() {
	use crate::security::{Resource, Security, Trust};
	let dir = crate::test_support::TestDir::new();
	let file = dir.path().join("picture.png");
	fs::write(&file, png(5, 3, [1, 2, 3, 255])).unwrap();
	let file = fs::canonicalize(&file).unwrap();
	fs::create_dir(dir.path().join("unused")).unwrap();
	let spelling = dir.path().join("unused/../picture.png");
	let document = markview_commonmark::parse(format!(
		"![]({})",
		crate::file::STANDALONE_IMAGE_SOURCE
	));
	let mut security = Security::local(Trust::Untrusted);
	security.grant(Resource::File(file.clone()));
	let mut images = images(true);
	images.set_security(security);
	images.set_standalone_image(Some(spelling));
	images.prepare(
		&document,
		&file,
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	images.wait();
	let key = key_for(&images, crate::file::STANDALONE_IMAGE_SOURCE);
	let entry = &images.snapshot.entries[&key];
	assert!(entry.error.is_none(), "{entry:?}");
	assert_eq!(entry.size, Some((5, 3)));
}

#[test]
fn resource_authority_controls_local_reads_and_cached_bodies_including_offline()
{
	use crate::security::{Origin, Resource, Security, Trust};
	let dir = crate::test_support::TestDir::new();
	let path = dir.path().join("staged.md");
	let file = dir.path().join("picture.png");
	let bytes = png(5, 3, [1, 2, 3, 255]);
	fs::write(&file, &bytes).unwrap();
	let file = fs::canonicalize(file).unwrap();
	let mut untrusted = Security::local(Trust::Untrusted);
	assert!(
		super::source::resolve_at("picture.png", &path, &untrusted).is_err()
	);
	untrusted.grant(Resource::File(file));
	assert!(matches!(
		super::source::resolve_at("picture.png", &path, &untrusted),
		Ok(Source::File(_))
	));
	assert!(
		super::source::resolve_at("picture.png", &path, &Security::default())
			.is_err()
	);
	let web = Security::web("https://example.org/articles/intro".into());
	assert!(
		matches!(super::source::resolve_at("../picture.png", &path, &web), Ok(Source::Http(url)) if url == "https://example.org/picture.png")
	);
	assert_eq!(web.origin.trust(), Trust::Untrusted);

	let root = dir.path().join("cache");
	let url = "http://127.0.0.1:8080/picture.png";
	let trusted = Security::local(Trust::Trusted);
	super::cache::Cache::new(root.clone())
		.with_security(&trusted)
		.put(url, Default::default(), &bytes);
	let document = markview_commonmark::parse(format!("![image]({url})"));
	let mut images = Images::with_cache(true, Some(root.clone()));
	images.prepare(
		&document,
		&path,
		1,
		false,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	images.wait();
	let key = key_for(&images, url);
	assert_eq!(images.snapshot.entries[&key].size, Some((5, 3)));
	images.set_security(Security::default());
	images.prepare(
		&document,
		&path,
		1,
		true,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	images.wait();
	let key = key_for(&images, url);
	assert!(images.snapshot.decoded().is_empty());
	assert!(images.snapshot.entries[&key].error.is_some());
	let mut granted = Security::default();
	granted.grant(Resource::Network {
		origin: "http://127.0.0.1:8080".into(),
		class: crate::security::AddressClass::Loopback,
	});
	super::cache::Cache::new(root).with_security(&granted).put(
		url,
		Default::default(),
		&bytes,
	);
	images.set_security(granted);
	images.prepare(
		&document,
		&path,
		1,
		true,
		&Stylesheet::default(),
		&crate::test_support::fonts(),
	);
	images.wait();
	let key = key_for(&images, url);
	assert_eq!(images.snapshot.entries[&key].size, Some((5, 3)));
	assert_eq!(images.security.origin, Origin::Clipboard);
}

#[test]
fn dimensions_arrive_before_pixels_with_correct_orientation() {
	let mut jpeg = Vec::new();
	image::DynamicImage::ImageRgb8(RgbImage::from_pixel(
		6,
		2,
		Rgb([20, 30, 40]),
	))
	.write_to(&mut Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
	.unwrap();
	let exif=b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
	let mut rotated = vec![0xff, 0xd8, 0xff, 0xe1];
	rotated.extend(((exif.len() + 2) as u16).to_be_bytes());
	rotated.extend(exif);
	rotated.extend(&jpeg[2..]);
	let svg=br#"<svg xmlns="http://www.w3.org/2000/svg" width="6" height="2"><rect width="6" height="2"/></svg>"#.to_vec();
	for (bytes, size, svg) in [
		(png(6, 2, [1, 2, 3, 255]), (6, 2), false),
		(rotated, (2, 6), false),
		(svg, (6, 2), true),
	] {
		let (metadata_tx, metadata_rx) = mpsc::channel();
		let (resume_tx, resume_rx) = mpsc::channel();
		let job = thread::spawn(move || {
			super::decode::decode_with_metadata(
				&bytes,
				None,
				None,
				None,
				&[],
				|size, svg| {
					metadata_tx.send((size, svg)).unwrap();
					resume_rx.recv().unwrap();
				},
			)
		});
		assert_eq!(
			metadata_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
			(size, svg)
		);
		assert!(!job.is_finished());
		resume_tx.send(()).unwrap();
		let decoded = job.join().unwrap().unwrap();
		assert_eq!(decoded.intrinsic, size);
		assert_eq!(decoded.svg, svg);
	}
}

#[test]
fn metadata_keeps_the_job_busy_and_cannot_overwrite_completed_pixels() {
	let mut images = images(true);
	let source = Source::File(PathBuf::from("picture.png"));
	let mut entry = themed_entry(&["picture.png"], false, 0);
	entry.busy = true;
	entry.ticket = 17;
	images.entries.insert(source.clone(), entry);
	let event = |ticket, generation| Metadata {
		ticket,
		generation,
		source: source.clone(),
		size: (4, 2),
		svg: false,
	};
	assert!(!images.apply_metadata(event(16, images.generation)));
	assert!(images.apply_metadata(event(17, images.generation)));
	images.schedule();
	assert_eq!(images.entries[&source].ticket, 17);
	assert!(!images.entries[&source].cancel.is_cancelled());
	assert!(images.entries[&source].busy);
	assert!(images.snapshot.entries["picture.png"].loading);
	assert_eq!(images.snapshot.entries["picture.png"].size, Some((4, 2)));
	assert!(images.snapshot.decoded().is_empty());
	let decoded = decode(&png(4, 2, [10, 20, 30, 255]), None).unwrap();
	assert!(images.apply_finished(Finished {
		ticket: 17,
		generation: images.generation,
		source: source.clone(),
		result: Loaded::new(decoded, false)
	}));
	assert!(!images.snapshot.entries["picture.png"].loading);
	images.publish_pixels();
	assert_eq!(images.snapshot.decoded().len(), 1);
	assert!(!images.apply_metadata(event(17, images.generation)));
	images.release();
	assert!(!images.apply_metadata(event(17, images.generation - 1)));
}

#[test]
fn requesting_one_capped_image_preserves_the_cap_for_other_sources() {
	use markview_layout::image::{ImageSource, ResourceRef};
	let mut text = String::new();
	for index in 0..130 {
		text.push_str(&format!("![Image](http://192.0.2.1/{index}.png)\n\n"));
	}
	text.push_str("![Alias](http://192.0.2.1/./128.png)\n");
	let document = markview_commonmark::parse(text);
	let mut images = images(true);
	let prepare = |images: &mut Images| {
		images.prepare(
			&document,
			Path::new("note.md"),
			1,
			false,
			&Stylesheet::default(),
			&crate::test_support::fonts(),
		)
	};
	prepare(&mut images);
	assert_eq!(images.deferred_remote(), 2);
	images.set_requested_image(Some(ImageSource::Resource(
		ResourceRef::document("http://192.0.2.1/128.png"),
	)));
	prepare(&mut images);
	assert_eq!(images.deferred_remote(), 1);
	assert_ne!(
		images.snapshot.entries["http://192.0.2.1/128.png"]
			.error
			.as_deref(),
		Some(REMOTE_LIMIT)
	);
	assert_eq!(
		images.snapshot.entries["http://192.0.2.1/129.png"]
			.error
			.as_deref(),
		Some(REMOTE_LIMIT)
	);
	images.set_requested_image(None);
	prepare(&mut images);
	assert_eq!(images.deferred_remote(), 2);
}
