//! Shared geometry for document layout and native UI.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
	pub x: f32,
	pub y: f32,
	pub w: f32,
	pub h: f32,
}
impl Rect {
	/// Returns only positive-area overlap; touching edges and degenerate boxes have none.
	/// Geometry callers supply finite coordinates and nonnegative sizes without overflow.
	pub fn intersect(self, other: Self) -> Option<Self> {
		let x = self.x.max(other.x);
		let y = self.y.max(other.y);
		let w = (self.x + self.w).min(other.x + other.w) - x;
		let h = (self.y + self.h).min(other.y + other.h) - y;
		(w > 0.0 && h > 0.0).then_some(Self { x, y, w, h })
	}
	/// Tests inclusive edges of a positive-size rectangle; zero or negative sizes miss.
	pub fn contains(self, x: f32, y: f32) -> bool {
		self.w > 0.0
			&& self.h > 0.0
			&& x >= self.x
			&& x <= self.x + self.w
			&& y >= self.y
			&& y <= self.y + self.h
	}
}

/// Returns the horizontal parts of `span` left uncovered by `ink`.
///
/// An ink rectangle blocks the rule only when its vertical extent overlaps the
/// open band `band`; rectangles merely touching a band edge are ignored, like
/// [`Rect::intersect`]. Each blocked interval grows by `gap` on both sides,
/// keeping a rule from grazing a glyph outline. Overlapping blockers merge, and
/// the returned intervals are sorted and disjoint so callers can dash or paint
/// each one directly.
pub fn skip_ink(
	span: std::ops::Range<f32>,
	band: std::ops::Range<f32>,
	ink: impl IntoIterator<Item = Rect>,
	gap: f32,
) -> Vec<std::ops::Range<f32>> {
	if !(span.start.is_finite()
		&& span.end.is_finite()
		&& span.start < span.end
		&& band.start.is_finite()
		&& band.end.is_finite()
		&& band.start < band.end)
	{
		return Vec::new();
	}
	let gap = if gap.is_finite() { gap.max(0.0) } else { 0.0 };
	let mut blocked: Vec<_> = ink
		.into_iter()
		.filter_map(|rect| {
			let finite = rect.x.is_finite()
				&& rect.y.is_finite()
				&& rect.w.is_finite()
				&& rect.h.is_finite();
			if !finite
				|| rect.w <= 0.0
				|| rect.h <= 0.0
				|| rect.y + rect.h <= band.start
				|| rect.y >= band.end
			{
				return None;
			}
			let start = (rect.x - gap).max(span.start);
			let end = (rect.x + rect.w + gap).min(span.end);
			(start < end).then_some(start..end)
		})
		.collect();
	blocked.sort_by(|a, b| a.start.total_cmp(&b.start));
	let mut out = Vec::new();
	let mut cursor = span.start;
	for block in blocked {
		if block.start > cursor {
			out.push(cursor..block.start);
		}
		cursor = cursor.max(block.end);
		if cursor >= span.end {
			break;
		}
	}
	if cursor < span.end {
		out.push(cursor..span.end);
	}
	out
}

#[cfg(test)]
mod proptests;
