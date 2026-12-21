//! Raster and vector decoding with pixel limits.
mod downscale;
#[cfg(test)]
mod proptests;

use anyhow::{Context, Result, bail};
use image::{AnimationDecoder, ImageDecoder};
use markview_layout::image::Pixels;
use std::{collections::VecDeque, io::Cursor, sync::Arc};
const MAX_PIXELS: u64 = 16_000_000;
const SVG_FONT_CACHE_CAP: usize = 4;

fn dimensions(w: u32, h: u32) -> Result<()> {
	if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PIXELS {
		bail!("Image exceeds 16 million pixels or has invalid dimensions");
	}
	Ok(())
}

/// One decoded image: straight-alpha pixels, the source's intrinsic size, and
/// whether the input was a vector document.
pub struct Decoded {
	pub pixels: Arc<Pixels>,
	pub intrinsic: (u32, u32),
	pub svg: bool,
}

/// Fonts the SVG rasterizer draws text with. The reader passes its diagram
/// faces; a test supplies a fixed database.
pub trait SvgFonts {
	fn apply(&self, options: &mut resvg::usvg::Options<'_>, families: &str);
}

/// The largest PNG-compressed entry of an ICO. Windows renders entries that
/// are not 32-bit RGBA, while `image`'s ICO decoder rejects them.
fn ico_png(bytes: &[u8]) -> Option<&[u8]> {
	const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
	let count = u16::from_le_bytes([*bytes.get(4)?, *bytes.get(5)?]) as usize;
	let mut best: Option<(u32, &[u8])> = None;
	for i in 0..count {
		let entry = bytes.get(6 + i * 16..6 + i * 16 + 16)?;
		let size = u32::from_le_bytes(entry[8..12].try_into().ok()?) as usize;
		let offset =
			u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
		let data = bytes.get(offset..offset.checked_add(size)?)?;
		if !data.starts_with(&SIGNATURE) {
			continue;
		}
		let side = |v: u8| if v == 0 { 256 } else { u32::from(v) };
		let area = side(entry[0]) * side(entry[1]);
		if best.is_none_or(|(best, _)| area > best) {
			best = Some((area, data));
		}
	}
	best.map(|(_, data)| data)
}

/// System fonts are shared: loading them is expensive and SVGs without text
/// do not need them at all.
fn svg_fonts(
	generic_families: &[(String, Vec<String>)],
) -> Arc<resvg::usvg::fontdb::Database> {
	type Cache = std::sync::Mutex<
		VecDeque<(
			Vec<(String, Vec<String>)>,
			Arc<std::sync::OnceLock<Arc<resvg::usvg::fontdb::Database>>>,
		)>,
	>;
	static SYSTEM: std::sync::OnceLock<Arc<resvg::usvg::fontdb::Database>> =
		std::sync::OnceLock::new();
	static CACHE: std::sync::OnceLock<Cache> = std::sync::OnceLock::new();
	let fonts = CACHE.get_or_init(|| std::sync::Mutex::new(VecDeque::new()));
	let slot = {
		let mut fonts = markview_layout::sync::cache(fonts, "SVG font cache");
		if let Some((_, slot)) =
			fonts.iter().find(|(key, _)| key == generic_families)
		{
			slot.clone()
		} else {
			let slot = Arc::new(std::sync::OnceLock::new());
			fonts.push_back((generic_families.to_vec(), slot.clone()));
			if fonts.len() > SVG_FONT_CACHE_CAP {
				fonts.pop_front();
			}
			slot
		}
	};
	slot.get_or_init(|| {
		let system = SYSTEM.get_or_init(|| {
			let mut db = resvg::usvg::fontdb::Database::new();
			#[cfg(not(test))]
			db.load_system_fonts();
			#[cfg(test)]
			for directory in test_fonts().directories {
				db.load_fonts_dir(directory);
			}
			Arc::new(db)
		});
		let mut database = (**system).clone();
		for (generic, candidates) in generic_families {
			if let Some(family) = candidates
				.iter()
				.find_map(|candidate| resolve_svg_family(&database, candidate))
			{
				set_generic(&mut database, generic, family.clone());
			}
		}
		Arc::new(database)
	})
	.clone()
}

/// Resolves a configured SVG candidate to the database's canonical family
/// name, including a candidate that is itself a generic family.
fn resolve_svg_family(
	database: &resvg::usvg::fontdb::Database,
	candidate: &str,
) -> Option<String> {
	use resvg::usvg::fontdb::{FaceInfo, Family};
	let candidate = if candidate.eq_ignore_ascii_case("serif") {
		database.family_name(&Family::Serif)
	} else if candidate.eq_ignore_ascii_case("sans-serif") {
		database.family_name(&Family::SansSerif)
	} else if candidate.eq_ignore_ascii_case("monospace") {
		database.family_name(&Family::Monospace)
	} else if candidate.eq_ignore_ascii_case("cursive") {
		database.family_name(&Family::Cursive)
	} else if candidate.eq_ignore_ascii_case("fantasy") {
		database.family_name(&Family::Fantasy)
	} else {
		candidate
	};
	database.faces().find_map(|face: &FaceInfo| {
		face.families
			.iter()
			.find(|(name, _)| name.eq_ignore_ascii_case(candidate))
			.map(|(name, _)| name.clone())
	})
}

fn has_svg_text(bytes: &[u8]) -> bool {
	[b"<text".as_slice(), b"<tspan", b"<textPath"]
		.iter()
		.any(|tag| {
			bytes
				.windows(tag.len())
				.any(|w| w.eq_ignore_ascii_case(tag))
		})
}

/// Decodes one image. `fonts` is the reader's own face set and the theme's
/// family list, for an SVG that carries text; `None` resolves fonts the way
/// an SVG file outside the reader does.
pub fn decode(
	bytes: &[u8],
	target: Option<(u32, u32)>,
	initial_width: Option<f32>,
	fonts: Option<(&dyn SvgFonts, &str)>,
	generic_families: &[(String, Vec<String>)],
) -> Result<Decoded> {
	decode_with_metadata(
		bytes,
		target,
		initial_width,
		fonts,
		generic_families,
		|_, _| {},
	)
}

/// Reports intrinsic dimensions before decoding pixels.
pub fn decode_with_metadata(
	bytes: &[u8],
	target: Option<(u32, u32)>,
	initial_width: Option<f32>,
	fonts: Option<(&dyn SvgFonts, &str)>,
	generic_families: &[(String, Vec<String>)],
	mut metadata: impl FnMut((u32, u32), bool),
) -> Result<Decoded> {
	let Some(format) = image::guess_format(bytes).ok() else {
		let tree = parse_svg(bytes, fonts, generic_families)?;
		let size = tree.size().to_int_size();
		metadata((size.width(), size.height()), true);
		return rasterize_svg(&tree, target);
	};
	decode_bitmap(bytes, format, target, initial_width, &mut metadata)
}

/// Parses an SVG with the reader's resource, font and intrinsic size policies.
pub fn parse_svg(
	bytes: &[u8],
	fonts: Option<(&dyn SvgFonts, &str)>,
	generic_families: &[(String, Vec<String>)],
) -> Result<resvg::usvg::Tree> {
	let mut options = resvg::usvg::Options::default();
	options.image_href_resolver.resolve_string = Box::new(|_, _| None);
	if has_svg_text(bytes) {
		match fonts {
			Some((fonts, families)) => fonts.apply(&mut options, families),
			None => options.fontdb = svg_fonts(generic_families),
		}
	}
	let tree = resvg::usvg::Tree::from_data(bytes, &options)
		.context("Unsupported or invalid image/SVG")?;
	let intrinsic = tree.size().to_int_size();
	dimensions(intrinsic.width(), intrinsic.height())?;
	Ok(tree)
}

/// Renders a parsed SVG at its intrinsic or requested size.
pub fn rasterize_svg(
	tree: &resvg::usvg::Tree,
	target: Option<(u32, u32)>,
) -> Result<Decoded> {
	let intrinsic = tree.size().to_int_size();
	let (w, h) = target.unwrap_or((intrinsic.width(), intrinsic.height()));
	dimensions(w, h)?;
	let mut pixmap =
		resvg::tiny_skia::Pixmap::new(w, h).context("Cannot allocate SVG")?;
	// `tiny-skia` panics on coordinates its fixed-point rasterizer cannot
	// represent, such as a glyph outline from an extreme `font-size`.
	let rendered =
		std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
			resvg::render(
				tree,
				resvg::tiny_skia::Transform::from_scale(
					w as f32 / tree.size().width(),
					h as f32 / tree.size().height(),
				),
				&mut pixmap.as_mut(),
			);
		}));
	if rendered.is_err() {
		bail!("SVG rasterization failed");
	}
	// tiny-skia stores premultiplied alpha; the image pipeline uses straight alpha.
	let mut rgba = pixmap.take();
	for p in rgba.as_chunks_mut::<4>().0 {
		if p[3] > 0 {
			for i in 0..3 {
				p[i] = ((u32::from(p[i]) * 255 + u32::from(p[3]) / 2)
					/ u32::from(p[3]))
				.min(255) as u8;
			}
		}
	}
	Ok(Decoded {
		pixels: Arc::new(Pixels {
			width: w,
			height: h,
			rgba: rgba.into(),
		}),
		intrinsic: (intrinsic.width(), intrinsic.height()),
		svg: true,
	})
}

/// The initial decode size for a bitmap first seen at a column width.
fn initial_bitmap_target(intrinsic: (u32, u32), column: f32) -> (u32, u32) {
	let scale = (column * 2.0 / intrinsic.0.max(1) as f32).min(1.0);
	(
		((intrinsic.0 as f32 * scale).round().max(1.0)) as u32,
		((intrinsic.1 as f32 * scale).round().max(1.0)) as u32,
	)
}

fn premultiplied_rgba(bitmap: image::DynamicImage) -> image::RgbaImage {
	let has_alpha = bitmap.has_alpha();
	let mut rgba = bitmap.into_rgba8();
	if !has_alpha {
		return rgba;
	}
	for p in rgba.as_mut().as_chunks_mut::<4>().0 {
		let a = u32::from(p[3]);
		if a == 255 {
			continue;
		}
		for c in &mut p[..3] {
			*c = (u32::from(*c) * a / 255) as u8;
		}
	}
	rgba
}

fn unpremultiply(rgba: &mut image::RgbaImage) {
	for p in rgba.as_mut().as_chunks_mut::<4>().0 {
		let a = u32::from(p[3]);
		if a == 255 {
			continue;
		}
		for c in &mut p[..3] {
			*c = ((u32::from(*c) * 255 + a / 2).checked_div(a).unwrap_or(0))
				.min(255) as u8;
		}
	}
}

fn decode_bitmap(
	bytes: &[u8],
	format: image::ImageFormat,
	target: Option<(u32, u32)>,
	initial_width: Option<f32>,
	metadata: &mut dyn FnMut((u32, u32), bool),
) -> Result<Decoded> {
	let mut reader =
		image::ImageReader::with_format(Cursor::new(bytes), format);
	let mut limits = image::Limits::default();
	limits.max_alloc = Some(128 * 1024 * 1024);
	reader.limits(limits.clone());
	let mut decoder = reader.into_decoder()?;
	let (w, h) = decoder.dimensions();
	dimensions(w, h)?;
	let orientation = decoder.orientation()?;
	let size = bitmap_size(bytes, format, (w, h), orientation, limits.clone())?;
	metadata(size, false);
	let mut bitmap = decode_first_frame(bytes, format, limits, decoder)?;
	bitmap.apply_orientation(orientation);
	let intrinsic = (bitmap.width(), bitmap.height());
	let target = target.or_else(|| {
		initial_width.map(|width| initial_bitmap_target(intrinsic, width))
	});
	if let Some(target) = target {
		let width = target.0.min(intrinsic.0).max(1);
		let height = target.1.min(intrinsic.1).max(1);
		if (width, height) != intrinsic {
			// `imageops` filters premultiplied channels. Convert to straight
			// alpha again before the pixels enter the renderer.
			let rgba = premultiplied_rgba(bitmap);
			let mut resized =
				downscale::triangle_downscale_rgba8(&rgba, width, height)
					.unwrap_or_else(|| {
						image::imageops::resize(
							&rgba,
							width,
							height,
							image::imageops::FilterType::Triangle,
						)
					});
			unpremultiply(&mut resized);
			bitmap = image::DynamicImage::ImageRgba8(resized);
		}
	}
	// Stay within the baseline WebGPU 8192-pixel texture dimension.
	if bitmap.width() > 8192 || bitmap.height() > 8192 {
		bitmap =
			bitmap.resize(8192, 8192, image::imageops::FilterType::Lanczos3);
	}
	let rgba = bitmap.into_rgba8();
	Ok(Decoded {
		intrinsic,
		svg: false,
		pixels: Arc::new(Pixels {
			width: rgba.width(),
			height: rgba.height(),
			rgba: rgba.into_raw().into(),
		}),
	})
}

fn bitmap_size(
	bytes: &[u8],
	format: image::ImageFormat,
	size: (u32, u32),
	orientation: image::metadata::Orientation,
	limits: image::Limits,
) -> Result<(u32, u32)> {
	let mut size = oriented_size(size, orientation);
	if format == image::ImageFormat::Ico
		&& let Some(png) = ico_png(bytes)
	{
		size = image::codecs::png::PngDecoder::with_limits(
			Cursor::new(png),
			limits.clone(),
		)?
		.dimensions();
		dimensions(size.0, size.1)?;
	}
	Ok(size)
}

fn oriented_size(
	(w, h): (u32, u32),
	orientation: image::metadata::Orientation,
) -> (u32, u32) {
	use image::metadata::Orientation;
	match orientation {
		Orientation::Rotate90
		| Orientation::Rotate270
		| Orientation::Rotate90FlipH
		| Orientation::Rotate270FlipH => (h, w),
		_ => (w, h),
	}
}

fn decode_first_frame(
	bytes: &[u8],
	format: image::ImageFormat,
	limits: image::Limits,
	decoder: impl ImageDecoder,
) -> Result<image::DynamicImage> {
	Ok(match format {
		image::ImageFormat::Gif => gif_first_frame(bytes, limits)?,
		image::ImageFormat::Png => png_first_frame(bytes, limits, decoder)?,
		image::ImageFormat::WebP => webp_first_frame(bytes, limits, decoder)?,
		image::ImageFormat::Ico => match ico_png(bytes) {
			Some(png) => image::DynamicImage::from_decoder(
				image::codecs::png::PngDecoder::with_limits(
					Cursor::new(png),
					limits,
				)?,
			)?,
			None => image::DynamicImage::from_decoder(decoder)?,
		},
		_ => image::DynamicImage::from_decoder(decoder)?,
	})
}

fn gif_first_frame(
	bytes: &[u8],
	limits: image::Limits,
) -> Result<image::DynamicImage> {
	let mut d = image::codecs::gif::GifDecoder::new(Cursor::new(bytes))?;
	d.set_limits(limits)?;
	Ok(image::DynamicImage::ImageRgba8(
		d.into_frames().next().context("Empty GIF")??.into_buffer(),
	))
}

fn png_first_frame(
	bytes: &[u8],
	limits: image::Limits,
	decoder: impl ImageDecoder,
) -> Result<image::DynamicImage> {
	let d = image::codecs::png::PngDecoder::with_limits(
		Cursor::new(bytes),
		limits,
	)?;
	Ok(if d.is_apng()? {
		image::DynamicImage::ImageRgba8(
			d.apng()?
				.into_frames()
				.next()
				.context("Empty APNG")??
				.into_buffer(),
		)
	} else {
		image::DynamicImage::from_decoder(decoder)?
	})
}

fn webp_first_frame(
	bytes: &[u8],
	limits: image::Limits,
	decoder: impl ImageDecoder,
) -> Result<image::DynamicImage> {
	let mut d = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes))?;
	d.set_limits(limits)?;
	Ok(if d.has_animation() {
		image::DynamicImage::ImageRgba8(
			d.into_frames().next().context("Empty WebP")??.into_buffer(),
		)
	} else {
		image::DynamicImage::from_decoder(decoder)?
	})
}

/// Teaches the database what a generic name means, so text that names one is
/// resolved instead of skipped before character fallback ever runs.
fn set_generic(
	db: &mut resvg::usvg::fontdb::Database,
	generic: &str,
	family: String,
) {
	match generic {
		"serif" => db.set_serif_family(family),
		"sans-serif" => db.set_sans_serif_family(family),
		"monospace" => db.set_monospace_family(family),
		"cursive" => db.set_cursive_family(family),
		"fantasy" => db.set_fantasy_family(family),
		_ => {}
	}
}

#[cfg(test)]
fn test_fonts() -> markview_layout::fonts::FontConfig {
	markview_layout::fonts::FontConfig {
		ignore_system_fonts: true,
		directories: vec![
			std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
				.join("../markview-layout/tests/fonts"),
		],
		..Default::default()
	}
}

#[cfg(test)]
mod tests {
	fn pinned_fonts() -> std::sync::Arc<resvg::usvg::fontdb::Database> {
		let mut database = resvg::usvg::fontdb::Database::new();
		database.load_font_data(
			include_bytes!(
				"../../markview-layout/tests/fonts/NotoSans-Regular-subset.otf"
			)
			.to_vec(),
		);
		database.set_sans_serif_family("Noto Sans");
		database.into()
	}

	struct Fixed(std::sync::Arc<resvg::usvg::fontdb::Database>);
	impl super::SvgFonts for Fixed {
		fn apply(&self, options: &mut resvg::usvg::Options<'_>, _: &str) {
			options.fontdb = self.0.clone();
		}
	}

	#[test]
	fn standalone_svg_text_uses_only_pinned_faces() {
		let mappings = [("sans-serif".into(), vec!["Noto Sans".into()])];
		let fixed = Fixed(pinned_fonts());
		const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="24"><text x="2" y="18" font-family="sans-serif" font-size="16">Ab</text></svg>"#;
		let decoded =
			super::decode(SVG, None, None, Some((&fixed, "")), &mappings)
				.unwrap();
		assert!(decoded.pixels.rgba.chunks(4).any(|pixel| pixel[3] > 0));
	}

	#[test]
	fn an_extreme_svg_font_size_is_an_error_not_a_panic() {
		// `tiny-skia` panics on the glyph outline such a size produces.
		let fixed = Fixed(pinned_fonts());
		const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><text x="1" y="15" font-family="sans-serif" font-size="188888888888">Ab</text><rect width="40" height="20" fill="none"/></svg>"#;
		assert!(
			super::decode(SVG, None, None, Some((&fixed, "")), &[]).is_err()
		);
	}

	#[test]
	fn rejects_invalid_pixel_dimensions() {
		assert!(super::dimensions(0, 10).is_err());
		assert!(super::dimensions(5000, 4000).is_err());
		assert!(super::dimensions(4000, 4000).is_ok());
	}

	#[test]
	fn generic_svg_candidates_resolve_through_the_database() {
		let mut database = resvg::usvg::fontdb::Database::new();
		database.load_font_data(
			include_bytes!(
				"../../markview-layout/tests/fonts/NotoSansMono-Regular-subset.otf"
			)
			.to_vec(),
		);
		database.set_monospace_family("Noto Sans Mono");
		assert!(super::resolve_svg_family(&database, "monospace").is_some());
	}

	fn reference_downscale(bytes: &[u8], width: u32, height: u32) -> Vec<u8> {
		let bitmap = image::load_from_memory(bytes).unwrap();
		let mut rgba = bitmap.to_rgba8();
		for p in rgba.as_mut().as_chunks_mut::<4>().0 {
			let a = u32::from(p[3]);
			for c in &mut p[..3] {
				*c = (u32::from(*c) * a / 255) as u8;
			}
		}
		let mut resized = image::imageops::resize(
			&rgba,
			width,
			height,
			image::imageops::FilterType::Triangle,
		);
		for p in resized.as_mut().as_chunks_mut::<4>().0 {
			let a = u32::from(p[3]);
			for c in &mut p[..3] {
				*c = ((u32::from(*c) * 255 + a / 2).checked_div(a).unwrap_or(0))
					.min(255) as u8;
			}
		}
		resized.into_raw()
	}

	fn encode_png(image: image::DynamicImage) -> Vec<u8> {
		let mut bytes = std::io::Cursor::new(Vec::new());
		image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
		bytes.into_inner()
	}

	#[test]
	fn bitmap_downscale_matches_reference_for_8_and_16_bit_alpha() {
		let alphas8 = [0u8, 1, 127, 128, 254, 255];
		let alphas16 = [0u16, 1, 0x7fff, 0x8000, 0xfffe, 0xffff];
		let mut cases = Vec::new();
		for (w, h, tw, th) in [(7u32, 5u32, 4u32, 3u32), (6, 4, 3, 2)] {
			let alpha8 = |x: u32, y: u32| {
				alphas8[((x + y * w) as usize) % alphas8.len()]
			};
			let alpha16 = |x: u32, y: u32| {
				alphas16[((x + y * w) as usize) % alphas16.len()]
			};
			let rgb8 = |x: u32, y: u32| {
				[
					(x * 37 + y * 11) as u8,
					(x * 13 + y * 53) as u8,
					(x * 71 + y * 29) as u8,
				]
			};
			let rgb16 = |x: u32, y: u32| {
				[
					(x * 17389 + y * 3571) as u16,
					(x * 4099 + y * 23457) as u16,
					(x * 29989 + y * 7919) as u16,
				]
			};
			let transparent8 = image::DynamicImage::ImageRgba8(
				image::RgbaImage::from_fn(w, h, |x, y| {
					let [r, g, b] = rgb8(x, y);
					image::Rgba([r, g, b, alpha8(x, y)])
				}),
			);
			let opaque8 = image::DynamicImage::ImageRgba8(
				image::RgbaImage::from_fn(w, h, |x, y| {
					let [r, g, b] = rgb8(x, y);
					image::Rgba([r, g, b, 255])
				}),
			);
			let rgb_only8 = image::DynamicImage::ImageRgb8(
				image::RgbImage::from_fn(w, h, |x, y| image::Rgb(rgb8(x, y))),
			);
			let transparent16 = image::DynamicImage::ImageRgba16(
				image::ImageBuffer::from_fn(w, h, |x, y| {
					let [r, g, b] = rgb16(x, y);
					image::Rgba([r, g, b, alpha16(x, y)])
				}),
			);
			let opaque16 = image::DynamicImage::ImageRgba16(
				image::ImageBuffer::from_fn(w, h, |x, y| {
					let [r, g, b] = rgb16(x, y);
					image::Rgba([r, g, b, 0xffff])
				}),
			);
			let rgb_only16 = image::DynamicImage::ImageRgb16(
				image::ImageBuffer::from_fn(w, h, |x, y| {
					image::Rgb(rgb16(x, y))
				}),
			);
			for image in [
				transparent8,
				opaque8,
				rgb_only8,
				transparent16,
				opaque16,
				rgb_only16,
			] {
				cases.push((encode_png(image), (w, h), (tw, th)));
			}
		}
		for (bytes, intrinsic, target) in cases {
			let decoded =
				super::decode(&bytes, Some(target), None, None, &[]).unwrap();
			assert_eq!(decoded.intrinsic, intrinsic);
			assert_eq!((decoded.pixels.width, decoded.pixels.height), target);
			let expected = reference_downscale(&bytes, target.0, target.1);
			assert_eq!(&*decoded.pixels.rgba, expected.as_slice());
		}
	}
}
