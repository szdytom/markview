//! Shared inline decoration geometry for document text and labels.
use crate::{
	scene::{Glyph, Rect},
	shaping::TextShaper,
	style::SYNTHETIC_ITALIC_ANGLE_DEG,
};

/// Underline top-edge offset below the baseline, in local em units.
const UNDERLINE_OFFSET_EM: f32 = 0.10;
/// Underline thickness in local em units.
const UNDERLINE_THICKNESS_EM: f32 = 0.05;
/// A hairline still needs a logical pixel on screen and in print.
const MIN_UNDERLINE_THICKNESS: f32 = 1.0;
/// Clearance between a skipped glyph outline and the rule, in em units.
const SKIP_INK_GAP_EM: f32 = 0.05;
/// A synthetic bold outline expands by this fraction of the font size.
const SYNTHETIC_BOLD_RADIUS: f32 = 1.0 / 48.0;

/// The underline's top edge below the cluster baseline and its thickness.
pub(crate) fn underline_band(
	size: f32,
	baseline: f32,
	shift: f32,
) -> (f32, f32) {
	let thickness =
		(size * UNDERLINE_THICKNESS_EM).max(MIN_UNDERLINE_THICKNESS);
	(baseline + shift + size * UNDERLINE_OFFSET_EM, thickness)
}

/// Horizontal clearance reserved around each glyph outline crossing the rule.
pub(crate) fn skip_ink_gap(size: f32) -> f32 {
	size * SKIP_INK_GAP_EM
}

/// CJK runs keep one continuous underline rather than breaking at strokes.
pub(crate) fn continuous_ink(text: &str) -> bool {
	text.chars().any(is_cjk)
}

fn is_cjk(c: char) -> bool {
	matches!(
		c as u32,
		0x2E80..=0x2FFF
			| 0x3000..=0x30FF
			| 0x3100..=0x312F
			| 0x3130..=0x318F
			| 0x31A0..=0x31BF
			| 0x31F0..=0x31FF
			| 0x3400..=0x4DBF
			| 0x4E00..=0x9FFF
			| 0xAC00..=0xD7AF
			| 0xF900..=0xFAFF
			| 0xFE30..=0xFE4F
			| 0xFF00..=0xFFEF
			| 0x20000..=0x2FA1F
			| 0x30000..=0x323AF
	)
}

/// The outline box of `glyph` at `(x, y)` added to its local position.
///
/// Sheared and emboldened faces include the same expansion the painters apply,
/// so the skip distance matches the visible ink in reader and PDF output.
pub(crate) fn glyph_ink(
	shaper: &mut TextShaper,
	glyph: &Glyph,
	x: f32,
	y: f32,
) -> Option<Rect> {
	let (x_min, x_max, y_min, y_max) =
		shaper.glyph_ink(&glyph.font, &glyph.coords, glyph.id)?;
	let slant = if glyph.synthetic_italic {
		SYNTHETIC_ITALIC_ANGLE_DEG.to_radians().tan()
	} else {
		0.0
	};
	let bold = if glyph.synthetic_bold {
		glyph.size * SYNTHETIC_BOLD_RADIUS
	} else {
		0.0
	};
	let left = x + glyph.x + (x_min + slant * y_min) * glyph.size - bold;
	let right = x + glyph.x + (x_max + slant * y_max) * glyph.size + bold;
	let top = y + glyph.y - y_max * glyph.size - bold;
	let bottom = y + glyph.y - y_min * glyph.size + bold;
	(right > left && bottom > top).then_some(Rect {
		x: left,
		y: top,
		w: right - left,
		h: bottom - top,
	})
}

#[cfg(test)]
mod tests;
