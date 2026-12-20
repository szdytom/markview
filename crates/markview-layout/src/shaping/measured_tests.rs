use super::*;

fn assert_same_shape(left: &ShapedText, right: &ShapedText) {
	assert_eq!(left.clusters.len(), right.clusters.len());
	for (a, b) in left.clusters.iter().zip(&right.clusters) {
		assert_eq!(a.range, b.range);
		assert_eq!(a.width.to_bits(), b.width.to_bits());
		assert_eq!(a.ascent.to_bits(), b.ascent.to_bits());
		assert_eq!(a.descent.to_bits(), b.descent.to_bits());
		assert_eq!(a.rtl, b.rtl);
		assert_eq!(a.glyphs.len(), b.glyphs.len());
		let left_glyphs: Vec<_> = left
			.glyphs
			.iter(a.glyphs.clone())
			.map(|g| (g.id, g.x.to_bits(), g.y.to_bits()))
			.collect();
		let right_glyphs: Vec<_> = right
			.glyphs
			.iter(b.glyphs.clone())
			.map(|g| (g.id, g.x.to_bits(), g.y.to_bits()))
			.collect();
		assert_eq!(left_glyphs, right_glyphs);
	}
}

#[test]
fn measured_layout_survives_intervening_shaping() {
	for text in [
		"one line of plain prose",
		"office ffi fi  e\u{301} a\u{308}",
		"中文 typography，“测试”！",
		"\u{202e}office ab\u{202c}",
		"👩‍💻 ✈️ 🇨🇳",
	] {
		for size in [9., 18., 32.] {
			let mut measured = TextShaper::new();
			let (metrics, layout) =
				measured.measure_with_layout(text, &[], size);
			assert!(!metrics.is_empty());
			let layout = layout.unwrap();
			// The line's own hyphen measurement must not replace the
			// paragraph layout owned by the caller.
			let _ = measured.measure("-", &[], size);
			let reused = measured.finish_measured(text, &[], size, layout);
			let mut fresh = TextShaper::new();
			let shaped = fresh.shape(text, &[], size, false);
			assert_same_shape(&reused, &shaped);
		}
	}
}
