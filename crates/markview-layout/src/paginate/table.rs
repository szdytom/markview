//! Table page breaking: rows stay whole where possible, continuation pages
//! repeat the header, and fragments end on row boundaries so cell borders and
//! spanning boxes clip cleanly.

use super::{Band, PageItem, Prepared};
use crate::{
	document::{Block, BlockKind},
	layout::BlockLayout,
	scene::TableRowKind,
};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
	Header,
	Body,
	Foot,
	Caption,
}

struct PlanRow {
	top: f32,
	bottom: f32,
	bands: Range<usize>,
	role: Role,
}

pub(super) struct TablePlan {
	/// Gap between the final row or caption and the next block.
	trailing: f32,
	rows: Vec<PlanRow>,
	/// Leading header rows: source span and bands to redraw on continuations.
	header: Option<HeaderPlan>,
}

struct HeaderPlan {
	top: f32,
	bottom: f32,
	bands: Range<usize>,
}

/// Builds a row plan when a block is a table with laid-out row geometry.
/// Returns `None` for synthetic layouts or bands that span rows, which keep
/// the generic band paginator.
pub(super) fn plan(
	block: Option<&Block>,
	layout: &BlockLayout,
	bands: &[Band],
) -> Option<TablePlan> {
	if !matches!(block?.kind(), BlockKind::Table(_))
		|| layout.table_rows.is_empty()
	{
		return None;
	}
	let meta = &layout.table_rows;
	let grid_bottom =
		meta.iter().map(|row| row.bottom).fold(f32::MIN, f32::max);
	let mut row = 0;
	let mut row_of_band = Vec::with_capacity(bands.len());
	let mut grid_band_end = bands.len();
	for (index, band) in bands.iter().enumerate() {
		let center = (band.top + band.bottom) / 2.0;
		if center >= grid_bottom - 0.01 {
			grid_band_end = index;
			break;
		}
		// A band belongs to the row containing its lines. A band that crosses
		// rows (a degenerate fallback band) keeps the generic paginator.
		row += meta[row..].iter().position(|row| {
			band.top >= row.top - 0.5 && band.bottom <= row.bottom + 0.5
		})?;
		row_of_band.push(row);
	}
	let mut ranges: Vec<Range<usize>> = vec![0..0; meta.len()];
	let mut cursor = 0;
	for (row, range) in ranges.iter_mut().enumerate() {
		let start = cursor;
		while cursor < row_of_band.len() && row_of_band[cursor] == row {
			cursor += 1;
		}
		*range = start..cursor;
	}
	// Bands not assigned to a row and not after the grid indicate an
	// unexpected layout; let the generic paginator preserve every band.
	if cursor != grid_band_end {
		return None;
	}
	let mut rows: Vec<PlanRow> = meta
		.iter()
		.zip(ranges)
		.map(|(row, bands)| PlanRow {
			top: row.top,
			bottom: row.bottom,
			bands,
			role: match row.kind {
				TableRowKind::Header => Role::Header,
				TableRowKind::Body => Role::Body,
				TableRowKind::Foot => Role::Foot,
			},
		})
		.collect();
	if grid_band_end < bands.len() {
		let caption = &bands[grid_band_end..];
		rows.push(PlanRow {
			top: caption[0].top,
			bottom: caption[caption.len() - 1].bottom,
			bands: grid_band_end..bands.len(),
			role: Role::Caption,
		});
	}
	let header_count = rows
		.iter()
		.take_while(|row| row.role == Role::Header)
		.count();
	let header = (header_count > 0).then(|| {
		let end = rows[..header_count]
			.iter()
			.map(|row| row.bands.end)
			.max()
			.unwrap_or(0);
		HeaderPlan {
			top: rows[0].top,
			bottom: rows[header_count - 1].bottom,
			bands: rows[0].bands.start..end,
		}
	});
	let trailing = (layout.height - rows.last().unwrap().bottom).max(0.0);
	Some(TablePlan {
		rows,
		header,
		trailing,
	})
}

struct Output<'a> {
	block: usize,
	scale: f32,
	content: f32,
	header: Option<&'a HeaderPlan>,
	pages: &'a mut Vec<Vec<PageItem>>,
	current: &'a mut Vec<PageItem>,
	used: &'a mut f32,
	active: Option<usize>,
	first_fragment: bool,
}

impl Output<'_> {
	fn break_page(&mut self) {
		if !self.current.is_empty() {
			self.pages.push(std::mem::take(self.current));
		}
		*self.used = 0.0;
		self.active = None;
	}

	fn extend(&mut self, top: f32, bottom: f32, bands: Range<usize>) {
		let (block, scale) = (self.block, self.scale);
		if let Some(index) = self.active {
			let item = &mut self.current[index];
			if item.bands.start == item.bands.end {
				item.bands = bands;
			} else if bands.start < bands.end {
				item.bands.end = bands.end;
			}
			item.bottom = bottom;
			*self.used = item.y + (item.bottom - item.top) * scale;
			return;
		}
		let y = if self.first_fragment {
			*self.used + top * scale
		} else {
			*self.used
		};
		let carry_top = !self.first_fragment
			&& !self
				.current
				.last()
				.is_some_and(|item| item.block == block && item.repeat_header);
		let index = self.current.len();
		self.current.push(PageItem {
			block,
			bands,
			scale,
			y,
			top,
			bottom,
			first: false,
			last: false,
			repeat_header: false,
			carry_top,
		});
		self.active = Some(index);
		self.first_fragment = false;
		*self.used = y + (bottom - top) * scale;
	}

	fn repeat_header(&mut self, header: &HeaderPlan) {
		let (block, scale) = (self.block, self.scale);
		let height = (header.bottom - header.top) * scale;
		self.current.push(PageItem {
			block,
			bands: header.bands.clone(),
			scale,
			y: *self.used,
			top: header.top,
			bottom: header.bottom,
			first: false,
			last: false,
			repeat_header: true,
			carry_top: false,
		});
		*self.used += height;
		self.active = None;
	}
}

impl PlanRow {
	fn band_top(&self, bands: &[Band], band: usize) -> f32 {
		if band == self.bands.start {
			self.top
		} else {
			bands[band].top
		}
	}

	fn band_bottom(&self, bands: &[Band], band: usize) -> f32 {
		if band + 1 == self.bands.end {
			self.bottom
		} else {
			bands[band].bottom
		}
	}

	/// Avoid stranding the table footer or caption when it fits with this row.
	fn required_height(
		&self,
		following: &[PlanRow],
		scale: f32,
		limit: f32,
	) -> f32 {
		let height = (self.bottom - self.top) * scale;
		if !matches!(self.role, Role::Header | Role::Body) {
			return height;
		}
		let trailing: f32 = following
			.iter()
			.take_while(|next| matches!(next.role, Role::Foot | Role::Caption))
			.map(|next| (next.bottom - next.top) * scale)
			.sum();
		if height + trailing <= limit {
			height + trailing
		} else {
			height
		}
	}
}

impl Output<'_> {
	/// Only repeat a header if the entire next fragment fits below it,
	/// including the cell padding on the first and last bands.
	fn next_page(&mut self, required: f32) {
		self.break_page();
		if let Some(header) = self.header
			&& !self.first_fragment
			&& (header.bottom - header.top) * self.scale + required
				<= self.content + 0.5
		{
			self.repeat_header(header);
		}
	}

	fn split_empty_row(&mut self, row: &PlanRow) {
		let mut source = row.top;
		while source < row.bottom {
			let available = self.content - *self.used;
			if available <= 0.5 {
				self.break_page();
				continue;
			}
			let end = (source + available / self.scale).min(row.bottom);
			self.extend(source, end, row.bands.clone());
			source = end;
			if source < row.bottom {
				self.next_page(1.0);
			}
		}
	}

	/// Split a tall row at line bands. An oversized single band must still
	/// advance the cursor on an otherwise empty page.
	fn split_row(
		&mut self,
		row: &PlanRow,
		bands: &[Band],
		follows_header: bool,
	) {
		if row.bands.is_empty() {
			self.split_empty_row(row);
			return;
		}
		let mut band = row.bands.start;
		while band < row.bands.end {
			let top = row.band_top(bands, band);
			let first = (row.band_bottom(bands, band) - top) * self.scale;
			let fresh = band != row.bands.start || !follows_header;
			if !self.current.is_empty()
				&& (fresh || *self.used + first > self.content + 0.5)
			{
				self.next_page(first);
			}
			let mut end = band + 1;
			while end < row.bands.end
				&& *self.used + (row.band_bottom(bands, end) - top) * self.scale
					<= self.content + 0.5
			{
				end += 1;
			}
			self.extend(top, row.band_bottom(bands, end - 1), band..end);
			band = end;
		}
	}
}

pub(super) fn paginate_table(
	block: usize,
	prepared: &Prepared,
	plan: &TablePlan,
	content: f32,
	pages: &mut Vec<Vec<PageItem>>,
	current: &mut Vec<PageItem>,
	used: &mut f32,
) {
	let scale = prepared.scale;
	let mut out = Output {
		pages,
		current,
		used,
		active: None,
		first_fragment: true,
		block,
		scale,
		content,
		header: None,
	};
	let rows = &plan.rows;
	let limit = content + 0.5;
	let header_count =
		rows.iter().take_while(|r| r.role == Role::Header).count();
	if let Some(header) = &plan.header {
		let height = (header.bottom - header.top) * scale;
		let need = rows
			.get(header_count)
			.filter(|r| matches!(r.role, Role::Body | Role::Foot))
			.map(|r| height + (r.bottom - r.top) * scale)
			.filter(|h| *h <= limit)
			.unwrap_or(height);
		if height <= limit && *out.used + need > limit {
			out.break_page();
		}
	}
	for (i, row) in rows.iter().enumerate() {
		out.header = plan
			.header
			.as_ref()
			.filter(|_| i >= header_count && row.role != Role::Caption);
		let required = row.required_height(&rows[i + 1..], scale, limit);
		if required > limit {
			let follows_header = i == header_count && out.active.is_some();
			out.split_row(row, &prepared.bands, follows_header);
		} else {
			if !out.current.is_empty() && *out.used + required > limit {
				out.next_page(required);
			}
			out.extend(row.top, row.bottom, row.bands.clone());
		}
	}
	*out.used += plan.trailing * scale;
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn tall_row_skips_repeated_header_when_only_the_unpadded_band_fits() {
		let plan = TablePlan {
			trailing: 7.,
			rows: vec![
				PlanRow {
					top: 0.,
					bottom: 20.,
					bands: 0..1,
					role: Role::Header,
				},
				PlanRow {
					top: 20.,
					bottom: 170.,
					bands: 1..3,
					role: Role::Body,
				},
			],
			header: Some(HeaderPlan {
				top: 0.,
				bottom: 20.,
				bands: 0..1,
			}),
		};
		let prepared = Prepared {
			bands: vec![
				Band {
					top: 0.,
					bottom: 20.,
				},
				Band {
					top: 30.,
					bottom: 85.,
				},
				Band {
					top: 85.,
					bottom: 160.,
				},
			],
			lead: 0.,
			trail: 0.,
			need: vec![],
			scale: 1.,
			keep_with_next: false,
			table: None,
		};
		let mut pages = Vec::new();
		let mut current = Vec::new();
		let mut used = 0.;
		paginate_table(
			0,
			&prepared,
			&plan,
			100.,
			&mut pages,
			&mut current,
			&mut used,
		);
		assert_eq!(pages.len(), 1);
		assert_eq!(pages[0][0].bands, 0..2);
		assert_eq!(current.len(), 1);
		assert_eq!(current[0].bands, 2..3);
		assert_eq!(used, 85. + plan.trailing);
	}
}
