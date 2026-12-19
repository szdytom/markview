use crate::{interval, math::MathBox, scene::LinkId, shaping::Span};
use std::{collections::BTreeMap, ops::Range, sync::Arc};

/// The inline code chip padding of one span, in logical pixels.
#[derive(Clone, Copy, Default)]
pub(super) struct CodePadding {
	/// Canonical top, right, bottom, left values.
	pub(super) sides: [f32; 4],
	/// Whether external opening punctuation on the left halves the left side.
	pub(super) left_half: bool,
	/// Whether external closing punctuation on the right halves the right side.
	pub(super) right_half: bool,
}

impl CodePadding {
	/// The left padding after external punctuation, before line-edge reduction.
	pub(super) fn base_left(self) -> f32 {
		if self.left_half {
			self.sides[3] * 0.5
		} else {
			self.sides[3]
		}
	}

	/// The right padding after external punctuation, before line-edge reduction.
	pub(super) fn base_right(self) -> f32 {
		if self.right_half {
			self.sides[1] * 0.5
		} else {
			self.sides[1]
		}
	}

	/// Static chip padding for measurement and the signed changes when a line
	/// starts or ends on this cluster.
	pub(super) fn measured(
		self,
		span_start: bool,
		span_end: bool,
	) -> ([f32; 4], f32, f32) {
		let left = if span_start { self.base_left() } else { 0.0 };
		let right = if span_end { self.base_right() } else { 0.0 };
		(
			[self.sides[0], right, self.sides[2], left],
			self.sides[3] * 0.5 - left,
			self.sides[1] * 0.5 - right,
		)
	}

	/// Painted chip padding for one cluster on a line.
	pub(super) fn painted(
		self,
		first: bool,
		last: bool,
		line_start: bool,
		line_end: bool,
		span_start: bool,
		span_end: bool,
	) -> [f32; 4] {
		let left = if first {
			if line_start {
				self.sides[3] * 0.5
			} else if span_start {
				self.base_left()
			} else {
				0.0
			}
		} else {
			0.0
		};
		let right = if last {
			if line_end {
				self.sides[1] * 0.5
			} else if span_end {
				self.base_right()
			} else {
				0.0
			}
		} else {
			0.0
		};
		[self.sides[0], right, self.sides[2], left]
	}
}

pub(super) struct Prepared {
	pub(super) anchors: Vec<(usize, String)>,
	pub(super) images: BTreeMap<usize, crate::image::ImageSpec>,
	pub(super) image_indices: BTreeMap<usize, usize>,
	pub(super) reading: String,
	pub(super) search_ranges: Vec<(Range<usize>, Range<usize>)>,
	pub(super) mapping: Vec<(Range<usize>, Range<usize>, bool)>,
	pub(super) text: String,
	pub(super) spans: Vec<Span>,
	/// The occurrence of each span's link, parallel to `spans`.
	pub(super) link_ids: Vec<Option<LinkId>>,
	/// Every inline link occurrence the paragraph prepares, in reading order,
	/// including runs that line breaking discards.
	pub(super) link_occurrences: Vec<markview_document::LinkOccurrenceId>,
	/// The inline code chip padding for each span.
	pub(super) padding: Vec<CodePadding>,
	/// Whether any span in the paragraph is inline code.
	pub(super) has_code: bool,
	pub(super) equation_links: BTreeMap<usize, Arc<str>>,
	pub(super) math: BTreeMap<usize, Arc<MathBox>>,
	/// Footnote references by the offset of their first digit, each with the
	/// offset just past its last one and its link occurrence, so a link covers
	/// every digit.
	pub(super) notes:
		BTreeMap<usize, (markview_document::FootnoteReference, usize, LinkId)>,
	/// A lone reference's whole `[n]` span, keyed by its start.
	pub(super) note_spans:
		BTreeMap<usize, markview_document::FootnoteReference>,
}

impl Prepared {
	/// The reference whose digits cover `offset`, and whether `offset` is their
	/// first one. Only the first digit registers the return anchor; every digit
	/// stays part of the link.
	pub(super) fn note_at(
		&self,
		offset: usize,
	) -> Option<(&markview_document::FootnoteReference, bool)> {
		let (&start, (reference, end, _)) =
			self.notes.range(..=offset).next_back()?;
		(offset < *end).then_some((reference, offset == start))
	}

	/// The link occurrence covering `offset`, if any. `span` is the index of
	/// the containing styled span, so a link that spans several styles still
	/// uses its occurrence's id.
	pub(super) fn link_id(
		&self,
		offset: usize,
		span: Option<usize>,
	) -> Option<LinkId> {
		if let Some(id) =
			span.and_then(|index| self.link_ids.get(index).copied().flatten())
		{
			return Some(id);
		}
		let (&_, &(_, end, id)) = self.notes.range(..=offset).next_back()?;
		(offset < end).then_some(id)
	}

	/// Maps visual bytes to reading bytes. An atomic start returns its entire segment.
	/// Unmapped starts return the reading end; unmapped ends extend to that end.
	/// Ordinary segments preserve byte displacement. Callers supply ordered ranges.
	pub(super) fn reading_range(&self, range: Range<usize>) -> Range<usize> {
		let Some(first) = interval::containing(
			&self.mapping,
			range.start,
			|(visual, _, _)| visual,
		) else {
			return self.reading.len()..self.reading.len();
		};
		let (visual, logical, atomic) = &self.mapping[first];
		if *atomic {
			return logical.clone();
		}
		let start = logical.start + range.start - visual.start;
		let last = self
			.mapping
			.partition_point(|(visual, _, _)| visual.end < range.end);
		let end = self
			.mapping
			.get(last)
			.filter(|(visual, _, _)| {
				visual.start < range.end && visual.end >= range.end
			})
			.map(|(v, l, atomic)| {
				if *atomic {
					l.end
				} else {
					l.start + range.end - v.start
				}
			})
			.unwrap_or(self.reading.len());
		start..end
	}
}
/// Expands tabs to the next positive `size` column stop, counting other scalars
/// as one column. The map has one entry per output byte boundary, including
/// interior UTF-8 bytes; inserted spaces map to the tab until its final boundary.
pub(super) fn expand_tabs_mapped(
	text: &str,
	size: usize,
) -> (String, Vec<usize>) {
	let mut out = String::new();
	let mut offsets = vec![0];
	let mut column = 0;
	for (i, ch) in text.char_indices() {
		if ch == '\t' {
			let count = size - column % size;
			for n in 0..count {
				out.push(' ');
				offsets.push(if n + 1 == count { i + 1 } else { i });
			}
			column += count;
		} else {
			out.push(ch);
			for n in 1..=ch.len_utf8() {
				offsets.push(i + n);
			}
			column += 1;
		}
	}
	(out, offsets)
}

#[cfg(test)]
mod proptests;
