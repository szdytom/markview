use super::*;

#[test]
fn underline_band_scales_and_keeps_a_pixel_floor() {
	let (top, small) = underline_band(8.0, 10.0, 1.0);
	assert_eq!(top, 11.8);
	assert_eq!(small, 1.0);
	let (top, large) = underline_band(40.0, 10.0, 2.0);
	assert_eq!(top, 16.0);
	assert!((large - 2.0).abs() < 0.001);
	assert!(skip_ink_gap(40.0) > skip_ink_gap(20.0));
}

#[test]
fn cjk_ranges_keep_their_underline_while_latin_can_skip() {
	for text in ["中", "文", "ひらがな", "カタカナ", "한글", "，。"]
	{
		assert!(continuous_ink(text), "{text}");
	}
	for text in ["a", "gyp", " ", "é", "😀"] {
		assert!(!continuous_ink(text), "{text}");
	}
}
