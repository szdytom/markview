use super::*;
use proptest::prelude::*;

fn rect(v: (i16, i16, u8, u8)) -> Rect {
	Rect {
		x: v.0 as f32,
		y: v.1 as f32,
		w: v.2 as f32,
		h: v.3 as f32,
	}
}
proptest! {
	#[test]
	fn integer_rectangles_match_interval_model(a in (-100i16..100,-100i16..100,0u8..50,0u8..50), b in (-100i16..100,-100i16..100,0u8..50,0u8..50), point in (-150i16..150,-150i16..150)) {
		let (a, b) = (rect(a), rect(b));
		let left = (a.x as i32).max(b.x as i32);
		let right = (a.x as i32 + a.w as i32).min(b.x as i32 + b.w as i32);
		let top = (a.y as i32).max(b.y as i32);
		let bottom = (a.y as i32 + a.h as i32).min(b.y as i32 + b.h as i32);
		let expected = (right > left && bottom > top).then_some(Rect {
			x: left as f32,
			y: top as f32,
			w: (right - left) as f32,
			h: (bottom - top) as f32,
		});
		prop_assert_eq!(a.intersect(b), expected);
		prop_assert_eq!(b.intersect(a), expected);
		let (x, y) = (point.0 as f32, point.1 as f32);
		prop_assert_eq!(
			a.contains(x, y),
			a.w > 0.
				&& a.h > 0.
				&& (a.x..=a.x + a.w).contains(&x)
				&& (a.y..=a.y + a.h).contains(&y)
		);
		prop_assert_eq!(a.contains(a.x + a.w, a.y + a.h), a.w > 0. && a.h > 0.);
	}
	#[test]
	fn bounded_floats_intersection_bounds(a in (-1000f32..1000.,-1000f32..1000.,0f32..1000.,0f32..1000.), b in (-1000f32..1000.,-1000f32..1000.,0f32..1000.,0f32..1000.)) {
		let a = Rect {
			x: a.0,
			y: a.1,
			w: a.2,
			h: a.3,
		};
		let b = Rect {
			x: b.0,
			y: b.1,
			w: b.2,
			h: b.3,
		};
		prop_assert_eq!(a.intersect(b), b.intersect(a));
		if let Some(r) = a.intersect(b) {
			for outer in [a, b] {
				prop_assert!(r.x >= outer.x && r.y >= outer.y);
				// Four additions/subtractions at coordinates below 2000: 0.001 logical pixels exceeds four ULPs.
				prop_assert!(
					r.x + r.w <= outer.x + outer.w + 0.001
						&& r.y + r.h <= outer.y + outer.h + 0.001
				);
			}
		}
	}
}
#[test]
fn geometric_categories() {
	let a = Rect {
		x: 0.,
		y: 0.,
		w: 4.,
		h: 4.,
	};
	for (b, expected) in [
		(Rect { x: 5., ..a }, None),
		(Rect { x: 4., ..a }, None),
		(Rect { x: 2., ..a }, Some(Rect { x: 2., w: 2., ..a })),
		(a, Some(a)),
		(Rect { w: 0., ..a }, None),
		(Rect { w: -1., ..a }, None),
	] {
		assert_eq!(a.intersect(b), expected);
	}
}

fn skip_rect(v: (i16, i16, u8, u8)) -> Rect {
	Rect {
		x: v.0 as f32,
		y: v.1 as f32,
		w: v.2 as f32,
		h: v.3 as f32,
	}
}
proptest! {
	#[test]
	fn skip_ink_returns_only_uncovered_sorted_span_parts(
		x0 in -100i16..100,
		length in 1u8..120,
		band_y in -100i16..100,
		band_h in 1u8..20,
		gap in 0u8..8,
		ink in proptest::collection::vec((-120i16..120, -120i16..120, 0u8..40, 0u8..40), 0..12),
	) {
		let span = x0 as f32..x0 as f32 + length as f32;
		let band = band_y as f32..band_y as f32 + band_h as f32;
		let ink: Vec<_> = ink.into_iter().map(skip_rect).collect();
		let parts = skip_ink(span.clone(), band.clone(), ink.clone(), gap as f32);
		let mut cursor = span.start;
		for part in &parts {
			prop_assert!(part.start >= cursor && part.start < part.end && part.end <= span.end);
			prop_assert!(part.start >= span.start && part.end <= span.end);
			cursor = part.end;
			for rect in &ink {
				if rect.w <= 0. || rect.h <= 0. || rect.y + rect.h <= band.start || rect.y >= band.end {
					continue;
				}
				let blocked = (rect.x - gap as f32).max(span.start)..(rect.x + rect.w + gap as f32).min(span.end);
				prop_assert!(
					part.end <= blocked.start || part.start >= blocked.end,
					"part {:?} overlaps blocked {:?}", part, blocked
				);
			}
		}
		// A centered probe inside each uncovered stretch is not blocked.
		let probes = parts.iter().map(|p| (p.start + p.end) / 2.0);
		for probe in probes {
			for rect in &ink {
				let overlaps_band = rect.w > 0. && rect.h > 0.
					&& rect.y + rect.h > band.start && rect.y < band.end;
				let inside = probe >= rect.x - gap as f32 && probe <= rect.x + rect.w + gap as f32;
				prop_assert!(!(overlaps_band && inside));
			}
		}
	}
}
