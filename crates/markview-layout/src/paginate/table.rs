//! Table page breaking: rows stay whole where possible, continuation pages
//! repeat the header, and fragments end on row boundaries so cell borders and
//! spanning boxes clip cleanly.

use super::{Band, PageFlow, PageItem, Prepared};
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
		|| bands.is_empty()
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
	// Empty rows have no bands to paginate. Keep their vertical space with
	// the preceding row, or with the first populated row for leading gaps.
	rows.dedup_by(|row, previous| {
		if previous.bands.is_empty() {
			previous.bands = row.bands.clone();
			previous.role = row.role;
		} else if !row.bands.is_empty() {
			return false;
		}
		previous.bottom = row.bottom;
		true
	});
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

struct Output<'a, 'b, 'h> {
	flow: &'a mut PageFlow<'b>,
	block: usize,
	scale: f32,
	content: f32,
	header: Option<&'h HeaderPlan>,
	active: Option<usize>,
	first_fragment: bool,
}

impl Output<'_, '_, '_> {
	fn break_page(&mut self) {
		if !self.flow.current.is_empty() {
			self.flow.close_page();
		} else {
			self.flow.used = 0.0;
			self.flow.refs.clear();
		}
		self.active = None;
	}

	fn limit_for(&self, bands: &Range<usize>) -> f32 {
		let refs = self.flow.candidate_for_bands(self.block, bands);
		self.flow.limit(&refs)
	}

	fn extend(&mut self, top: f32, bottom: f32, bands: Range<usize>) {
		let (block, scale) = (self.block, self.scale);
		let candidate = self.flow.candidate_for_bands(block, &bands);
		if let Some(index) = self.active {
			let item = &mut self.flow.current[index];
			if item.bands.start == item.bands.end {
				item.bands = bands;
			} else if bands.start < bands.end {
				item.bands.end = bands.end;
			}
			item.bottom = bottom;
			self.flow.used = item.y + (item.bottom - item.top) * scale;
		} else {
			let y = if self.first_fragment {
				self.flow.used + top * scale
			} else {
				self.flow.used
			};
			let carry_top = !self.first_fragment
				&& !self.flow.current.last().is_some_and(|item| {
					item.block == block && item.repeat_header
				});
			let index = self.flow.current.len();
			self.flow.current.push(PageItem {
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
			self.flow.used = y + (bottom - top) * scale;
		}
		self.flow.refs.extend(candidate);
	}

	fn repeat_header(&mut self, header: &HeaderPlan) {
		let (block, scale) = (self.block, self.scale);
		let height = (header.bottom - header.top) * scale;
		self.flow.current.push(PageItem {
			block,
			bands: header.bands.clone(),
			scale,
			y: self.flow.used,
			top: header.top,
			bottom: header.bottom,
			first: false,
			last: false,
			repeat_header: true,
			carry_top: false,
		});
		self.flow.used += height;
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

impl Output<'_, '_, '_> {
	/// Only repeat a header if the entire next fragment fits below it,
	/// including the cell padding on the first and last bands.
	fn next_page(&mut self, required: f32, bands: &Range<usize>) {
		self.break_page();
		if let Some(header) = self.header
			&& !self.first_fragment
		{
			let mut refs =
				self.flow.candidate_for_bands(self.block, &header.bands);
			let header_count = refs.len();
			refs.extend(self.flow.candidate_for_bands(self.block, bands));
			if (header.bottom - header.top) * self.scale + required
				<= self.flow.limit(&refs) + 0.5
			{
				self.flow.refs.extend_from_slice(&refs[..header_count]);
				self.repeat_header(header);
			}
		}
	}

	fn split_empty_row(&mut self, row: &PlanRow) {
		let mut source = row.top;
		while source < row.bottom {
			let limit = self.limit_for(&row.bands);
			let mut available = limit - self.flow.used;
			if available <= 0.5 {
				if !self.flow.current.is_empty() {
					self.break_page();
					continue;
				}
				available = self.content - self.flow.used;
				if available <= 0.5 {
					break;
				}
			}
			let end = (source + available / self.scale).min(row.bottom);
			self.extend(source, end, row.bands.clone());
			source = end;
			if source < row.bottom {
				self.next_page(1.0, &row.bands);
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
			let band_bands = band..band + 1;
			let limit = self.limit_for(&band_bands);
			if !self.flow.current.is_empty()
				&& (fresh || self.flow.used + first > limit + 0.5)
			{
				self.next_page(first, &band_bands);
			}
			let mut end = band + 1;
			while end < row.bands.end {
				let candidate_bands = band..end + 1;
				let limit = self.limit_for(&candidate_bands);
				if self.flow.used
					+ (row.band_bottom(bands, end) - top) * self.scale
					<= limit + 0.5
				{
					end += 1;
				} else {
					break;
				}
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
	flow: &mut PageFlow<'_>,
) {
	let scale = prepared.scale;
	let content = flow.content;
	let mut out = Output {
		flow,
		block,
		scale,
		content,
		header: None,
		active: None,
		first_fragment: true,
	};
	let rows = &plan.rows;
	let limit = content + 0.5;
	let header_count =
		rows.iter().take_while(|r| r.role == Role::Header).count();
	if let Some(header) = &plan.header {
		let height = (header.bottom - header.top) * scale;
		let first_body = rows
			.get(header_count)
			.filter(|r| matches!(r.role, Role::Body | Role::Foot));
		let combined = first_body
			.map(|r| height + (r.bottom - r.top) * scale)
			.filter(|h| *h <= limit);
		let need = combined.unwrap_or(height);
		let need_bands = if combined.is_some() {
			rows[0].bands.start..rows[header_count].bands.end
		} else {
			plan.header
				.as_ref()
				.map(|header| header.bands.clone())
				.unwrap_or_default()
		};
		let available = out.limit_for(&need_bands);
		if height <= limit && out.flow.used + need > available + 0.5 {
			out.break_page();
		}
	}
	for (i, row) in rows.iter().enumerate() {
		out.header = plan
			.header
			.as_ref()
			.filter(|_| i >= header_count && row.role != Role::Caption);
		let required = row.required_height(&rows[i + 1..], scale, limit);
		let height = (row.bottom - row.top) * scale;
		let required_bands = if required > height + 0.001 {
			let trailing = rows[i + 1..]
				.iter()
				.take_while(|next| {
					matches!(next.role, Role::Foot | Role::Caption)
				})
				.count();
			row.bands.start..rows[i + trailing].bands.end
		} else {
			row.bands.clone()
		};
		if required > limit {
			let follows_header = i == header_count && out.active.is_some();
			out.split_row(row, &prepared.bands, follows_header);
		} else {
			let available = out.limit_for(&required_bands);
			if !out.flow.current.is_empty()
				&& out.flow.used + required > available + 0.5
			{
				out.next_page(required, &required_bands);
			}
			out.extend(row.top, row.bottom, row.bands.clone());
		}
	}
	out.flow.used += plan.trailing * scale;
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		document::{
			DocumentBuilder, DocumentRevision, Table, TableColumn, TableGroup,
			TableGroupKind, TableRow as DocumentTableRow,
		},
		scene::{Draw, Paint, Rect, TableRow},
	};

	fn empty_table(rows: usize) -> Block {
		let mut builder = DocumentBuilder::new(DocumentRevision::new(1));
		builder.block(
			Vec::new(),
			BlockKind::Table(Table {
				caption: None,
				columns: vec![TableColumn { align: None }],
				groups: vec![TableGroup {
					kind: TableGroupKind::Body,
					rows: (0..rows)
						.map(|_| DocumentTableRow { cells: Vec::new() })
						.collect(),
				}],
			}),
		)
	}

	fn synthetic_table() -> (Block, BlockLayout) {
		let block = empty_table(5);
		let mut layout = BlockLayout::default();
		for (top, bottom) in
			[(0., 10.), (10., 20.), (20., 30.), (30., 40.), (40., 50.)]
		{
			layout.table_rows.push(TableRow {
				top,
				bottom,
				kind: TableRowKind::Body,
			});
		}
		for y in [10., 30.] {
			layout.draws.push(Draw::Rect(
				Rect {
					x: 0.,
					y,
					w: 20.,
					h: 5.,
				},
				Paint::Text,
			));
		}
		layout.height = 50.;
		(block, layout)
	}

	#[test]
	fn rows_without_bands_fold_into_their_neighbors() {
		let (block, layout) = synthetic_table();
		let bands = super::super::bands(&layout);
		let plan = plan(Some(&block), &layout, &bands).unwrap();
		assert_eq!(plan.rows.len(), 2);
		assert_eq!(plan.rows[0].top, 0.);
		assert_eq!(plan.rows[0].bottom, 30.);
		assert_eq!(plan.rows[0].bands, 0..1);
		assert_eq!(plan.rows[1].top, 30.);
		assert_eq!(plan.rows[1].bottom, 50.);
		assert_eq!(plan.rows[1].bands, 1..2);
	}

	#[test]
	fn table_without_any_bands_uses_the_generic_paginator() {
		let block = empty_table(2);
		let mut layout = BlockLayout::default();
		for _ in 0..2 {
			layout.table_rows.push(TableRow {
				top: 0.,
				bottom: 0.,
				kind: TableRowKind::Body,
			});
		}
		assert!(super::super::bands(&layout).is_empty());
		assert!(plan(Some(&block), &layout, &[]).is_none());
	}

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
		let snapshot = crate::layout::LayoutSnapshot::default();
		let mut flow = PageFlow::new(
			&snapshot,
			std::slice::from_ref(&prepared),
			100.,
			crate::paginate::FootnotePlacement::Endnotes,
			crate::paginate::BodyPlan::endnotes(1),
		);
		paginate_table(0, &prepared, &plan, &mut flow);
		assert_eq!(flow.pages.len(), 1);
		assert_eq!(flow.pages[0][0].bands, 0..2);
		assert_eq!(flow.current.len(), 1);
		assert_eq!(flow.current[0].bands, 2..3);
		assert_eq!(flow.used, 85. + plan.trailing);
	}
}
