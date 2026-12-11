//! Ratex formulas as self-contained SVG label fragments.

use pele_rs::MathMarkup;
use ratex_types::{Color, MathStyle};

// Reserve an alpha distinct from authored 8-bit colors for the label foreground.
const FOREGROUND: Color = Color::new(0.0, 0.0, 0.0, 0.99999994);

pub(super) fn render(latex: &str, size: f64) -> Option<MathMarkup> {
	std::panic::catch_unwind(|| {
		let ast = ratex_parser::parse(latex).ok()?;
		let options = ratex_layout::LayoutOptions::default()
			.with_style(MathStyle::Display)
			.with_color(FOREGROUND);
		let layout = ratex_layout::layout(&ast, &options);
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
