//! Ratex formulas as self-contained SVG label fragments.

use pele_rs::MathMarkup;
use ratex_layout::FallbackGlyphMetrics;
use ratex_types::{Color, MathStyle};
use ratex_unicode_font as fonts;
use std::sync::OnceLock;
use ttf_parser::Face;

// Reserve an alpha distinct from authored 8-bit colors for the label foreground.
const FOREGROUND: Color = Color::new(0.0, 0.0, 0.0, 0.99999994);

fn glyph_metrics(face: &Face<'_>, ch: char) -> Option<FallbackGlyphMetrics> {
	let glyph = face.glyph_index(ch)?;
	let em = f64::from(face.units_per_em());
	let bounds = face.glyph_bounding_box(glyph)?;
	Some(FallbackGlyphMetrics {
		width: f64::from(face.glyph_hor_advance(glyph)?) / em,
		height: f64::from(bounds.y_max).max(0.) / em,
		depth: (-f64::from(bounds.y_min)).max(0.) / em,
	})
}

// Match `ratex-svg`'s outline scaling for the emoji fallback face.
fn svg_emoji_metrics(
	mut metrics: FallbackGlyphMetrics,
) -> FallbackGlyphMetrics {
	if metrics.width > 1.01 {
		metrics.height /= metrics.width;
		metrics.depth /= metrics.width;
		metrics.width = 1.;
	}
	metrics
}

// Match the strike selection, width cap and axis alignment in
// `ratex_svg::standalone::try_emoji_png_data_url` without copying PNG data.
fn png_metrics(
	face: &Face<'_>,
	glyph: ttf_parser::GlyphId,
	size: f64,
) -> Option<FallbackGlyphMetrics> {
	let request = size as f32 * markview_platform::svg_emoji_strike_scale();
	let strike = request.round().clamp(8., 256.) as u16;
	let image = face
		.glyph_raster_image(glyph, strike)
		.or_else(|| face.glyph_raster_image(glyph, u16::MAX))?;
	if image.format != ttf_parser::RasterImageFormat::PNG {
		return None;
	}
	let ppm = f64::from(image.pixels_per_em.max(1));
	let width = f64::from(image.width);
	let height = f64::from(image.height);
	let y = f64::from(image.y);
	let scale = if width / ppm > 1.01 {
		1. / width
	} else {
		1. / ppm
	};
	let axis = ratex_font::get_global_metrics(0).axis_height;
	let ascent = (y + height) * scale - (y + height / 2.) / ppm + axis;
	Some(FallbackGlyphMetrics {
		width: width * scale,
		height: ascent.max(0.),
		depth: (height * scale - ascent).max(0.),
	})
}

// Standalone SVG embeds outlines from RaTeX's own Unicode faces.
#[derive(Default)]
struct SvgFonts {
	primary: OnceLock<Option<Face<'static>>>,
	emoji: OnceLock<Option<Face<'static>>>,
	fallback: OnceLock<Option<Face<'static>>>,
}

impl SvgFonts {
	fn metrics(&self, ch: char, size: f64) -> Option<FallbackGlyphMetrics> {
		let resolve = |data: &'static fonts::FontData, index| {
			Face::parse(data.as_slice(), index).ok()
		};
		let primary = self.primary.get_or_init(|| {
			resolve(
				fonts::unicode_font_data_ref()?,
				fonts::unicode_font_face_index()?,
			)
		});
		if let Some(metrics) =
			primary.as_ref().and_then(|face| glyph_metrics(face, ch))
		{
			return Some(metrics);
		}
		if fonts::is_emoji_candidate(ch)
			&& let Some(face) = self.emoji.get_or_init(|| {
				resolve(
					fonts::emoji_font_data_ref()?,
					fonts::emoji_font_face_index()?,
				)
			})
			&& let Some(glyph) = face.glyph_index(ch)
		{
			return png_metrics(face, glyph, size)
				.or_else(|| glyph_metrics(face, ch).map(svg_emoji_metrics));
		}
		let fallback = self.fallback.get_or_init(|| {
			resolve(
				fonts::fallback_font_data_ref()?,
				fonts::fallback_font_face_index()?,
			)
		});
		glyph_metrics(fallback.as_ref()?, ch)
	}
}

pub(super) fn render(latex: &str, size: f64) -> Option<MathMarkup> {
	std::panic::catch_unwind(|| {
		let ast = ratex_parser::parse(latex).ok()?;
		let options = ratex_layout::LayoutOptions::default()
			.with_style(MathStyle::Display)
			.with_color(FOREGROUND);
		static FONTS: std::sync::LazyLock<SvgFonts> =
			std::sync::LazyLock::new(SvgFonts::default);
		let layout =
			ratex_layout::layout_with_fallback_provider(&ast, &options, |ch| {
				FONTS.metrics(ch, size)
			});
		ratex_layout::validate_layout(&layout).ok()?;
		let display = ratex_layout::to_display_list(&layout);
		let width = display.width * size;
		let height = (display.height + display.depth) * size;
		if ![width, height]
			.into_iter()
			.all(|value| value.is_finite() && value > 0.0 && value < 1e6)
		{
			return None;
		}
		let svg = ratex_svg::render_to_svg(
			&display,
			&ratex_svg::SvgOptions {
				font_size: size,
				padding: 0.0,
				stroke_width: 0.04 * size,
				embed_glyphs: true,
				..Default::default()
			},
		);
		if svg.len() > super::LIMITS.output {
			return None;
		}
		// Pele supplies the pixel viewport; Ratex's standalone root uses points.
		let (_, body) = svg.split_once('>').expect("Ratex writes an SVG root");
		let body = body.strip_suffix("</svg>").expect("Ratex closes its SVG");
		Some(MathMarkup::Svg {
			svg: body.replace("rgba(0,0,0,0.99999994)", "currentColor"),
			width,
			height,
		})
	})
	.ok()
	.flatten()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn svg_metrics_use_the_embedded_face_advance() {
		let bytes = include_bytes!(
			"../../../crates/markview-layout/tests/fonts/NotoSansCJKsc-Regular-subset.otf"
		);
		let face = Face::parse(bytes, 0).unwrap();
		let metrics = glyph_metrics(&face, '①').unwrap();
		assert_eq!(metrics.width, 1.);
		assert!(metrics.height > 0.);
		assert!(glyph_metrics(&face, '\u{10ffff}').is_none());
	}

	#[test]
	fn svg_bitmap_metrics_fit_the_embedded_png() {
		let data = include_bytes!(
			"../../../crates/markview-layout/tests/fonts/NotoColorEmoji-subset.ttf"
		);
		let face = Face::parse(data, 0).unwrap();
		assert!(glyph_metrics(&face, '✅').is_none());
		let fonts = SvgFonts {
			primary: None.into(),
			emoji: Some(face).into(),
			..Default::default()
		};
		let metrics = fonts.metrics('✅', 48.).unwrap();
		// The 136 × 128 strike is scaled to 48 px wide before axis alignment.
		assert!((metrics.width * 48. - 48.).abs() < 0.001);
		assert!((metrics.height * 48. - 31.35348).abs() < 0.001);
		assert!(
			((metrics.height + metrics.depth) * 48. - 45.17647).abs() < 0.001
		);
	}

	#[test]
	fn wide_svg_emoji_metrics_follow_the_scaled_outline() {
		let wide = FallbackGlyphMetrics {
			width: 1.25,
			height: 1.,
			depth: 0.25,
		};
		let scaled = svg_emoji_metrics(wide);
		assert_eq!((scaled.width, scaled.height, scaled.depth), (1., 0.8, 0.2));
		let narrow = FallbackGlyphMetrics {
			width: 1.01,
			..wide
		};
		assert_eq!(svg_emoji_metrics(narrow), narrow);
	}

	#[test]
	fn cjk_fallback_does_not_load_the_emoji_face() {
		let latin = include_bytes!(
			"../../../crates/markview-layout/tests/fonts/NotoSerif-Regular-subset.otf"
		);
		let cjk = include_bytes!(
			"../../../crates/markview-layout/tests/fonts/NotoSansCJKsc-Regular-subset.otf"
		);
		let primary = Face::parse(latin, 0).unwrap();
		assert!(primary.glyph_index('中').is_none());
		let fonts = SvgFonts {
			primary: Some(primary).into(),
			fallback: Some(Face::parse(cjk, 0).unwrap()).into(),
			..Default::default()
		};
		assert_eq!(fonts.metrics('中', 48.).unwrap().width, 1.);
		assert!(fonts.emoji.get().is_none());
	}

	#[test]
	fn dashed_arrays_respect_the_output_work_budget() {
		let latex = r"\begin{array}{:c}\rule{1em}{30000em}\end{array}";
		let ast = ratex_parser::parse(latex).unwrap();
		let layout = ratex_layout::layout(
			&ast,
			&ratex_layout::LayoutOptions::default()
				.with_style(MathStyle::Display)
				.with_color(FOREGROUND),
		);
		assert!(ratex_layout::validate_layout(&layout).is_err());
		let count = ratex_layout::to_display_list(&layout).items.len();
		assert!(count > ratex_layout::MAX_LAYOUT_OUTPUT_ITEMS);
		assert!(render(latex, 16.).is_none());
	}

	#[test]
	fn formulas_embed_glyphs_and_scale_with_the_label() {
		let MathMarkup::Svg { svg, width, height } =
			render(r"\frac{x_1}{\sqrt{y}}", 16.).unwrap()
		else {
			panic!("expected SVG");
		};
		assert!(svg.contains("<path"), "{svg}");
		assert!(!svg.contains("<text"), "{svg}");
		assert!(!svg.contains("<svg"), "{svg}");
		assert!(svg.contains("currentColor"), "{svg}");
		let larger = render(r"\frac{x_1}{\sqrt{y}}", 32.).unwrap();
		assert_eq!(larger.width(), 2. * width);
		assert_eq!(larger.height(), 2. * height);
	}

	#[test]
	fn authored_colors_are_preserved() {
		let MathMarkup::Svg { svg, .. } =
			render(r"x + \textcolor{red}{y} + \textcolor{black}{z}", 16.)
				.unwrap()
		else {
			panic!("expected SVG");
		};
		for color in ["currentColor", "rgba(255,0,0,1)", "rgba(0,0,0,1)"] {
			assert!(svg.contains(color), "{svg}");
		}
	}

	#[test]
	fn malformed_or_empty_formulas_decline_rendering() {
		for latex in [
			r"\frac{",
			r"\unknowncommand",
			"",
			r"\char9999999999999999999",
		] {
			assert!(render(latex, 16.).is_none(), "{latex}");
		}
	}
}
