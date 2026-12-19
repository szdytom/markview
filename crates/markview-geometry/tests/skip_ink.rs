use markview_geometry::{Rect, skip_ink};

fn ink(x: f32, y: f32, w: f32, h: f32) -> Rect {
	Rect { x, y, w, h }
}

#[test]
fn skip_ink_splits_a_rule_around_overlapping_ink_with_a_gap() {
	let parts = skip_ink(
		0.0..100.0,
		10.0..12.0,
		[ink(30.0, 9.0, 10.0, 4.0), ink(70.0, 11.0, 5.0, 1.0)],
		2.0,
	);
	assert_eq!(parts, vec![0.0..28.0, 42.0..68.0, 77.0..100.0]);
}

#[test]
fn skip_ink_ignores_ink_outside_the_band_and_merges_overlaps() {
	let parts = skip_ink(
		0.0..50.0,
		10.0..12.0,
		[
			ink(5.0, 0.0, 40.0, 10.0),
			ink(5.0, 12.0, 40.0, 10.0),
			ink(20.0, 10.0, 10.0, 2.0),
			ink(24.0, 10.0, 2.0, 2.0),
		],
		3.0,
	);
	assert_eq!(parts, vec![0.0..17.0, 33.0..50.0]);
}

#[test]
fn skip_ink_handles_blockers_covering_the_span_and_invalid_input() {
	assert_eq!(
		skip_ink(0.0..20.0, 10.0..12.0, [ink(0.0, 10.0, 20.0, 2.0)], 4.0),
		Vec::<std::ops::Range<f32>>::new()
	);
	assert_eq!(skip_ink(0.0..20.0, 10.0..12.0, [], 4.0), vec![0.0..20.0]);
	assert!(skip_ink(20.0..20.0, 10.0..12.0, [], 0.0).is_empty());
	assert!(skip_ink(0.0..20.0, 12.0..10.0, [], 0.0).is_empty());
	assert_eq!(
		skip_ink(0.0..20.0, 10.0..12.0, [ink(5.0, 10.0, 5.0, 2.0)], f32::NAN),
		vec![0.0..5.0, 10.0..20.0]
	);
}
