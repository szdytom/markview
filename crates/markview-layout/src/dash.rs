//! Dash geometry for dashed decorations, shared by layout and PDF output.
//!
//! Every segment is a horizontal span in layout pixels. Keeping the pattern
//! here means screen rendering and PDF export consume the same rectangles.

pub(crate) const DASH: f32 = 3.0;
pub(crate) const GAP: f32 = 2.0;
const PERIOD: f32 = DASH + GAP;

/// The dash spans intersecting `[start, start + width)`.
///
/// `origin` anchors the phase, so adjacent clusters sharing an origin keep a
/// continuous pattern instead of restarting at each cluster.
pub(crate) fn segments(start: f32, width: f32, origin: f32) -> Segments {
	let end = start + width;
	let valid = start.is_finite()
		&& width.is_finite()
		&& origin.is_finite()
		&& width > 0.0
		&& end.is_finite();
	if !valid {
		return Segments {
			start: 0.0,
			width: 0.0,
			next: 0.0,
			done: true,
		};
	}
	let relative = start - origin;
	let phase = if relative.is_finite() {
		relative.rem_euclid(PERIOD)
	} else {
		start.rem_euclid(PERIOD)
	};
	let next = if phase < DASH { -phase } else { PERIOD - phase };
	Segments {
		start,
		width,
		next,
		done: false,
	}
}

pub(crate) struct Segments {
	start: f32,
	width: f32,
	/// Offset from `start` to the next dash, kept local so large absolute
	/// coordinates cannot stall the period step.
	next: f32,
	done: bool,
}

impl Iterator for Segments {
	type Item = (f32, f32);

	fn next(&mut self) -> Option<Self::Item> {
		loop {
			if self.done {
				return None;
			}
			let offset = self.next;
			if !offset.is_finite() || offset >= self.width {
				self.done = true;
				return None;
			}
			let left = offset.max(0.0);
			let right = (offset + DASH).min(self.width);
			let advance = offset + PERIOD;
			if !advance.is_finite() || advance <= offset {
				self.done = true;
			} else {
				self.next = advance;
			}
			if right > left {
				return Some((self.start + left, right - left));
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn spans(start: f32, width: f32, origin: f32) -> Vec<(f32, f32)> {
		segments(start, width, origin).collect()
	}

	#[test]
	fn segments_clip_to_the_requested_range() {
		assert_eq!(
			spans(0.0, 12.0, 0.0),
			[(0.0, 3.0), (5.0, 3.0), (10.0, 2.0)]
		);
		assert_eq!(
			spans(2.0, 10.0, 0.0),
			[(2.0, 1.0), (5.0, 3.0), (10.0, 2.0)]
		);
		assert_eq!(spans(4.0, 6.0, 0.0), [(5.0, 3.0)]);
	}

	#[test]
	fn split_clusters_keep_one_phase() {
		let whole = spans(0.0, 14.0, 0.0);
		let mut split = Vec::new();
		for (start, width) in [(0.0, 3.5), (3.5, 1.5), (5.0, 4.0), (9.0, 5.0)] {
			split.extend(spans(start, width, 0.0));
		}
		assert_eq!(split, whole);
	}

	#[test]
	fn origin_anchors_the_phase_and_invalid_input_is_empty() {
		assert_eq!(spans(10.0, 6.0, 10.0), [(10.0, 3.0), (15.0, 1.0)]);
		assert_eq!(spans(10.0, 6.0, 12.0), [(12.0, 3.0)]);
		for (start, width, origin) in [
			(0.0, 0.0, 0.0),
			(0.0, -1.0, 0.0),
			(0.0, f32::NAN, 0.0),
			(0.0, 5.0, f32::INFINITY),
		] {
			assert!(spans(start, width, origin).is_empty());
		}
	}

	#[test]
	fn huge_absolute_coordinates_still_advance() {
		for (start, origin) in [(1.0e12, 1.0e12), (3.0e38, -3.0e38)] {
			let spans = spans(start, 12.0, origin);
			assert!(!spans.is_empty());
			assert!(spans.len() <= 4, "{spans:?}");
			assert!(
				spans.iter().all(|(x, width)| x.is_finite() && *width > 0.0)
			);
		}
	}
}
