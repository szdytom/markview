//! Complex table geometry: spans, row groups, widths and shared borders.
mod borders;
#[cfg(test)]
mod proptests;
mod widths;

use borders::{BorderRun, collapse_borders};

use super::{BlockContext, LayoutOptions};
use crate::{
	document::{BlockKind, CellAlign, CellKind, Table, TableCell},
	scene::{
		BlockLayout, BoxDecoration, Draw, HeadingAnchor, Overflow,
		PageConstraint, Rect, TableRowKind,
	},
	style::{BorderCollapse, Condition, Rule, TextAppearance},
};

/// One cell placed in the grid, with the span it actually occupies.
struct PlacedCell {
	group: usize,
	row: usize,
	cell: usize,
	rowspan: usize,
	colspan: usize,
	/// Global row of the cell's first row.
	row_start: usize,
	col: usize,
	draw: usize,
	min_width: f32,
	text_width: f32,
	preferred_width: f32,
	border_runs: Vec<BorderRun>,
	decoration: Option<std::sync::Arc<BoxDecoration>>,
}

impl BlockContext<'_> {
	/// Lays out a caption for a table whose grid has no laid-out rows.
	fn table_caption(
		&mut self,
		owner: markview_document::BlockId,
		table: &Table,
		position: [f32; 2],
		width: f32,
		opts: &LayoutOptions,
		out: &mut BlockLayout,
	) -> f32 {
		let Some(caption) = &table.caption else {
			return 0.;
		};
		let table_appearance = self.shaper.appearance.clone();
		self.shaper.appearance =
			opts.stylesheet.text(&table_appearance, Condition::Caption);
		let size = opts.font_size * self.shaper.appearance.size;
		let gap = size * 0.6;
		let [x, y] = position;
		let height = self.rich(
			Some(owner),
			caption,
			x,
			y + gap,
			width,
			size,
			false,
			CellAlign::Center,
			opts.paragraph_style(false),
			false,
			opts,
			out,
		);
		self.shaper.appearance = table_appearance.clone();
		gap + height
	}

	#[cfg_attr(
		any(),
		markview::allow_complexity(
			reason = "Keep grid construction, span constraints, two-dimensional layout and shared borders in one ordered table pass; each phase consumes the grid the previous one produced."
		)
	)]
	pub(super) fn table(
		&mut self,
		owner: markview_document::BlockId,
		table: &Table,
		position: [f32; 2],
		width: f32,
		opts: &LayoutOptions,
		out: &mut BlockLayout,
	) -> f32 {
		let [x, y] = position;
		let table_appearance = self.shaper.appearance.clone();
		let collapse = opts
			.stylesheet
			.element_rule(table_appearance.chain, Condition::Table)
			.border_collapse
			== Some(BorderCollapse::Collapse);
		let columns = table.columns.len().min(opts.limits.table_columns);
		let table_rows =
			table.groups.iter().map(|group| group.rows.len()).sum();
		if columns == 0 {
			return self.table_caption(owner, table, [x, y], width, opts, out);
		}
		let (mut placed, rows) =
			self.build_grid(table, columns, opts, &table_appearance, collapse);
		if placed.is_empty() {
			return self.table_caption(owner, table, [x, y], width, opts, out);
		}
		let mut minima = vec![0_f32; columns];
		let mut text_widths = vec![0_f32; columns];
		let mut preferred = vec![0_f32; columns];
		for cell in &mut placed {
			let (min, text, pref) = self.cell_intrinsic(
				table,
				cell,
				table_rows,
				opts,
				&table_appearance,
			);
			cell.min_width = min;
			cell.text_width = text;
			cell.preferred_width = pref;
			if cell.colspan == 1 {
				minima[cell.col] = minima[cell.col].max(min);
				text_widths[cell.col] = text_widths[cell.col].max(text);
				preferred[cell.col] = preferred[cell.col].max(pref);
			}
		}
		// Multi-column cells constrain the sum of their columns. Process the
		// narrowest spans first so a later wide span sees settled columns.
		let mut order: Vec<usize> = (0..placed.len()).collect();
		order.sort_by_key(|&i| placed[i].colspan);
		for &index in &order {
			let cell = &placed[index];
			if cell.colspan > 1 {
				let range = cell.col..cell.col + cell.colspan;
				grow(&mut minima, range.clone(), cell.min_width);
				for i in range.clone() {
					text_widths[i] = text_widths[i].max(minima[i]);
				}
				grow(&mut text_widths, range.clone(), cell.text_width);
				for i in range.clone() {
					preferred[i] = preferred[i].max(text_widths[i]);
				}
				grow(&mut preferred, range, cell.preferred_width);
			}
		}
		let min: f32 = minima.iter().sum();
		let total = width.max(min);
		let widths =
			distribute_widths(&minima, &text_widths, &preferred, total);
		let mut row_cells = vec![Vec::new(); rows];
		for (index, cell) in placed.iter().enumerate() {
			row_cells[cell.row_start].push(index);
		}
		let probe = widths::TableProbe {
			table,
			cells: &placed,
			rows: &row_cells,
			table_rows,
			appearance: &table_appearance,
			opts,
		};
		let widths = probe.optimize(self, widths, &minima, &preferred, total);
		let starts: Vec<f32> =
			boundaries(&widths).map(|offset| x + offset).collect();
		let mut row_tops = vec![0_f32; rows + 1];
		let start_draws = out.draws.len();
		let overflow_start = out.overflow.len();
		let outer_table = self.table_depth == 0;
		let mut row_kinds = Vec::with_capacity(rows);
		for group in &table.groups {
			let kind = match group.kind {
				markview_document::TableGroupKind::Head => TableRowKind::Header,
				markview_document::TableGroupKind::Body => TableRowKind::Body,
				markview_document::TableGroupKind::Foot => TableRowKind::Foot,
			};
			for _ in &group.rows {
				if row_kinds.len() == rows {
					break;
				}
				row_kinds.push(kind);
			}
			if row_kinds.len() == rows {
				break;
			}
		}
		self.table_depth += 1;
		for row in 0..rows {
			let top = y + row_tops[row];
			self.shaper.appearance = table_appearance.clone();
			row_tops[row + 1] = row_tops[row + 1].max(row_tops[row]);
			let mut emitted = false;
			for &index in &row_cells[row] {
				let cell = &placed[index];
				self.shaper.appearance = cell_appearance(
					&table_appearance,
					table,
					cell,
					table_rows,
					opts,
				);
				let rule =
					cell_rule(&self.shaper.appearance.chain, opts, cell, table);
				let pad = super::blocks::block_padding(&rule, opts.font_size);
				let before = rule.space_before.unwrap_or(0.) * opts.font_size;
				let after = rule.space_after.unwrap_or(0.) * opts.font_size;
				let size = opts.font_size * self.shaper.appearance.size;
				let cell_x = starts[cell.col];
				let cell_w = starts[cell.col + cell.colspan] - cell_x;
				let content_x = cell_x + pad[3];
				let content_y = top + before + pad[0];
				let inner = (cell_w - pad[1] - pad[3]).max(1.);
				let first_text = out.text.len();
				let align = cell_data(table, cell).align.unwrap_or_else(|| {
					table.columns[cell.col].align.unwrap_or(CellAlign::Left)
				});
				let draw = out.draws.len();
				out.draws.push(Draw::Box {
					rect: Rect::default(),
					chain: self.shaper.appearance.chain,
					condition: if cell_data(table, cell).kind
						== CellKind::Header
					{
						Condition::Header
					} else {
						Condition::Cell
					},
					radius: rule.radius.unwrap_or(0.),
					border: rule.border_width.unwrap_or(0.),
					left_only: false,
					decoration: None,
				});
				let framed =
					cell_data(table, cell).blocks.iter().any(|block| {
						!matches!(block.kind(), BlockKind::Paragraph(_))
					});
				if framed {
					out.begin_parallel_scene();
				}
				let h = self.cell_children(
					cell_data(table, cell),
					content_x,
					content_y,
					inner,
					size,
					align,
					opts,
					out,
				);
				if framed {
					out.end_scene(h, f32::NEG_INFINITY);
				}
				if let Some(node) = out.text.get_mut(first_text) {
					node.separator = if emitted {
						"\t"
					} else if row > 0 {
						"\n"
					} else {
						"\n\n"
					};
				}
				emitted = true;
				let required = h + pad[0] + pad[2] + before + after;
				let entry = &mut placed[index];
				entry.draw = draw;
				require_height(&mut row_tops, row, entry.rowspan, required);
			}
		}
		self.table_depth -= 1;
		let grid_height = row_tops[rows];
		for top in &mut row_tops {
			*top += y;
		}
		if outer_table {
			for row in 0..rows {
				out.table_rows.push(crate::scene::TableRow {
					top: row_tops[row],
					bottom: row_tops[row + 1],
					kind: row_kinds[row],
				});
			}
		}
		// Fill the cell boxes now that every row height is final.
		for cell in &placed {
			let cell_top = row_tops[cell.row_start];
			let cell_height =
				row_tops[cell.row_start + cell.rowspan] - cell_top;
			let cell_x = starts[cell.col];
			let cell_w = starts[cell.col + cell.colspan] - cell_x;
			let condition = if cell_data(table, cell).kind == CellKind::Header {
				Condition::Header
			} else {
				Condition::Cell
			};
			let appearance = cell_appearance(
				&table_appearance,
				table,
				cell,
				table_rows,
				opts,
			);
			let rule = cell_rule(&appearance.chain, opts, cell, table);
			let before = rule.space_before.unwrap_or(0.) * opts.font_size;
			let after = rule.space_after.unwrap_or(0.) * opts.font_size;
			let rect = Rect {
				x: cell_x,
				y: cell_top + before,
				w: cell_w,
				h: (cell_height - before - after).max(0.),
			};
			let mut decoration = cell.decoration.clone();
			if !cell.border_runs.is_empty() {
				let rects = borders::rectangles(
					&cell.border_runs,
					rect,
					&starts,
					&row_tops,
				)
				.into_iter()
				.map(|edge| Rect {
					x: edge.x - rect.x,
					y: edge.y - rect.y,
					..edge
				})
				.collect();
				std::sync::Arc::make_mut(decoration.as_mut().unwrap())
					.border_rects = rects;
			}
			*out.draws.get_mut(cell.draw).unwrap() = Draw::Box {
				rect,
				chain: appearance.chain,
				condition,
				radius: rule.radius.unwrap_or(0.),
				border: rule.border_width.unwrap_or(0.),
				left_only: false,
				decoration,
			};
			if cell.rowspan > 1 {
				out.page_constraints.push(PageConstraint {
					top: cell_top,
					bottom: cell_top + cell_height,
					orphans: None,
					widows: None,
					keep_together: true,
				});
			}
		}
		let overflowing = total > width + 0.5;
		let gutter = if overflowing {
			opts.stylesheet.scrollbar_gutter()
		} else {
			0.0
		};
		let mut height = grid_height + gutter;
		let overflow_end = out.draws.len();
		if let Some(caption) = &table.caption {
			self.shaper.appearance =
				opts.stylesheet.text(&table_appearance, Condition::Caption);
			let size = opts.font_size * self.shaper.appearance.size;
			let gap = size * 0.6;
			let caption_top = if opts.stylesheet.media().is_pdf() {
				grid_height
			} else {
				height
			};
			let h = self.rich(
				Some(owner),
				caption,
				x,
				y + caption_top + gap,
				width,
				size,
				false,
				CellAlign::Center,
				opts.paragraph_style(false),
				false,
				opts,
				out,
			);
			height += gap + h;
		}
		if overflowing {
			out.truncate_overflow(overflow_start);
			out.overflow.push(Overflow {
				rect: Rect {
					x,
					y,
					w: width,
					h: grid_height,
				},
				content_width: total,
				commands: start_draws..overflow_end,
				gutter,
			});
		}
		self.shaper.appearance = table_appearance;
		height
	}

	#[expect(
		clippy::too_many_arguments,
		reason = "Cell content needs its box origin, measure, appearance and output streams"
	)]
	fn cell_children(
		&mut self,
		cell: &TableCell,
		x: f32,
		y: f32,
		width: f32,
		size: f32,
		align: CellAlign,
		opts: &LayoutOptions,
		out: &mut BlockLayout,
	) -> f32 {
		let mut height = 0.;
		for block in &cell.blocks {
			if (self.cancelled)() {
				break;
			}
			let cursor = y + height;
			for anchor in block.anchors() {
				out.anchors.push(HeadingAnchor {
					anchor: crate::document::AnchorId::Fragment(anchor.clone()),
					y: cursor,
				});
			}
			if let BlockKind::Heading { anchor, .. } = block.kind() {
				out.anchors.push(HeadingAnchor {
					anchor: crate::document::AnchorId::Fragment(anchor.clone()),
					y: cursor,
				});
			}
			let h = match block.kind() {
				BlockKind::Paragraph(text) => self.rich(
					Some(block.id()),
					text,
					x,
					cursor,
					width,
					size,
					false,
					align,
					opts.paragraph_style(false),
					false,
					opts,
					out,
				),
				_ => self.cached_child(block, [x, cursor], width, opts, out),
			};
			height += h;
		}
		height
	}

	fn cell_intrinsic(
		&mut self,
		table: &Table,
		cell: &PlacedCell,
		table_rows: usize,
		opts: &LayoutOptions,
		table_appearance: &TextAppearance,
	) -> (f32, f32, f32) {
		self.shaper.appearance =
			cell_appearance(table_appearance, table, cell, table_rows, opts);
		let rule = cell_rule(&self.shaper.appearance.chain, opts, cell, table);
		let pad = super::blocks::block_padding(&rule, opts.font_size);
		let inset = pad[1] + pad[3];
		let size = opts.font_size * self.shaper.appearance.size;
		let mut min = 0_f32;
		let mut text_width = 0_f32;
		let mut preferred = 0_f32;
		let mut scratch = BlockLayout::default();
		for block in &cell_data(table, cell).blocks {
			match block.kind() {
				BlockKind::Paragraph(text)
				| BlockKind::Heading { text, .. } => {
					let prepared = self.prepare(text, size, &mut scratch);
					let units = self.units(
						&prepared,
						size,
						false,
						false,
						f32::MAX,
						opts.typography(),
					);
					let mut segment = 0_f32;
					let mut block_min = 0_f32;
					let mut block_text = 0_f32;
					let mut block_preferred = 0_f32;
					for unit in &units {
						// Leave an inline-sized slot for a shrinkable image.
						let compact =
							if prepared.images.contains_key(&unit.source.start)
							{
								unit.width.min(size)
							} else {
								unit.width
							};
						segment += compact;
						block_text += compact;
						block_preferred += unit.width;
						if unit.after.is_some() {
							block_min = block_min.max(segment);
							segment = 0.;
						}
					}
					block_min = block_min.max(segment);
					min = min.max(block_min + inset);
					text_width = text_width.max(block_text + inset);
					preferred = preferred.max(block_preferred + inset);
				}
				BlockKind::Code { text, .. } => {
					let widest = text
						.lines()
						.map(|line| line.chars().count() as f32)
						.fold(0_f32, f32::max);
					min = min.max((widest * size * 0.5).min(48.) + inset);
					let ideal = widest * size * 0.6 + inset;
					text_width = text_width.max(ideal);
					preferred = preferred.max(ideal);
				}
				_ => {
					min = min.max(48. + inset);
					text_width = text_width.max(160. + inset);
					preferred = preferred.max(160. + inset);
				}
			}
		}
		(min, text_width.max(min), preferred.max(min))
	}

	#[cfg_attr(
		any(),
		markview::allow_complexity(
			reason = "Keep grid construction, span clipping and shared-border resolution in one ordered pass; each decision consumes the occupancy grid."
		)
	)]
	fn build_grid(
		&self,
		table: &Table,
		columns: usize,
		opts: &LayoutOptions,
		table_appearance: &TextAppearance,
		collapse: bool,
	) -> (Vec<PlacedCell>, usize) {
		let table_rows: usize =
			table.groups.iter().map(|group| group.rows.len()).sum();
		let capacity = table_rows.min(opts.limits.table_rows);
		let cell_limit = opts.limits.table_cells.max(1);
		let mut grid = vec![vec![None::<usize>; columns]; capacity];
		let mut cells = Vec::new();
		let mut total_rows = 0usize;
		for (group_index, group) in table.groups.iter().enumerate() {
			if total_rows >= capacity || cells.len() >= cell_limit {
				break;
			}
			let rows = group.rows.len().min(capacity - total_rows);
			if rows == 0 {
				continue;
			}
			for (row, entry) in group.rows.iter().take(rows).enumerate() {
				let global_row = total_rows + row;
				let mut col = 0;
				for (index, cell) in entry.cells.iter().enumerate() {
					while col < columns && grid[global_row][col].is_some() {
						col += 1;
					}
					if col >= columns {
						break;
					}
					let colspan =
						(cell.colspan.max(1) as usize).min(columns - col);
					let rowspan =
						(cell.rowspan.max(1) as usize).min(rows - row);
					let free = (global_row..global_row + rowspan).all(|r| {
						(col..col + colspan).all(|c| grid[r][c].is_none())
					});
					if !free {
						col += 1;
						continue;
					}
					if cells.len() >= cell_limit {
						break;
					}
					let id = cells.len();
					cells.push(PlacedCell {
						group: group_index,
						row,
						cell: index,
						rowspan,
						colspan,
						row_start: global_row,
						col,
						draw: 0,
						min_width: 0.,
						text_width: 0.,
						preferred_width: 0.,
						border_runs: Vec::new(),
						decoration: None,
					});
					for row in grid
						.iter_mut()
						.take(global_row + rowspan)
						.skip(global_row)
					{
						for slot in row.iter_mut().take(col + colspan).skip(col)
						{
							*slot = Some(id);
						}
					}
					col += colspan;
				}
			}
			total_rows += rows;
		}
		let mut base_edges = vec![[0_f32; 4]; cells.len()];
		let mut gap_before = vec![0.; cells.len()];
		let mut gap_after = vec![0.; cells.len()];
		for (id, cell) in cells.iter().enumerate() {
			let appearance = cell_appearance(
				table_appearance,
				table,
				cell,
				table_rows,
				opts,
			);
			let rule = cell_rule(&appearance.chain, opts, cell, table);
			base_edges[id] = rule
				.border_edges
				.unwrap_or([rule.border_width.unwrap_or(0.); 4]);
			gap_before[id] = rule.space_before.unwrap_or(0.) * opts.font_size;
			gap_after[id] = rule.space_after.unwrap_or(0.) * opts.font_size;
		}
		for id in 0..cells.len() {
			let cell = &cells[id];
			let appearance = cell_appearance(
				table_appearance,
				table,
				cell,
				table_rows,
				opts,
			);
			let rule = cell_rule(&appearance.chain, opts, cell, table);
			let (edges, runs) = if collapse {
				collapse_borders(
					&cells,
					&grid[..total_rows],
					&base_edges,
					&gap_before,
					&gap_after,
					id,
				)
			} else {
				(base_edges[id], Vec::new())
			};
			let cell = &mut cells[id];
			cell.border_runs = runs;
			cell.decoration = if collapse {
				Some(std::sync::Arc::new(BoxDecoration {
					edges,
					corners: [0.0; 4],
					border_rects: Box::default(),
				}))
			} else {
				BoxDecoration::from_rule(&rule, false)
			};
		}
		(cells, total_rows)
	}
}

fn boundaries(widths: &[f32]) -> impl Iterator<Item = f32> {
	std::iter::once(0.).chain(widths.iter().scan(0., |sum, width| {
		*sum += width;
		Some(*sum)
	}))
}

/// A cell constrains its ending boundary once its starting boundary is final.
fn require_height(
	tops: &mut [f32],
	row: usize,
	span: usize,
	height: f32,
) -> bool {
	let end = row + span;
	let required = tops[row] + height;
	if required <= tops[end] {
		return false;
	}
	tops[end] = required;
	true
}

fn distribute_widths(
	minima: &[f32],
	text: &[f32],
	preferred: &[f32],
	total: f32,
) -> Vec<f32> {
	let min = minima.iter().sum::<f32>();
	let text_total = text.iter().sum::<f32>();
	let preferred_total = preferred.iter().sum::<f32>();
	let text_growth = text_total - min;
	let image_growth = preferred_total - text_total;
	// Satisfy text before growing images, then share any unused width.
	let (text_space, image_space, extra) = if image_growth > 0. {
		(
			total.min(text_total) - min,
			(total.min(preferred_total) - text_total).max(0.),
			(total - preferred_total).max(0.),
		)
	} else if text_growth > 0. {
		(total - min, 0., 0.)
	} else {
		(0., 0., total - min)
	};
	let portion = |space: f32, want: f32, growth: f32| {
		if growth > 0. {
			space * want / growth
		} else {
			0.
		}
	};
	let share = extra / minima.len() as f32;
	(0..minima.len())
		.map(|i| {
			minima[i]
				+ portion(text_space, text[i] - minima[i], text_growth)
				+ portion(image_space, preferred[i] - text[i], image_growth)
				+ share
		})
		.collect()
}

fn grow(values: &mut [f32], range: std::ops::Range<usize>, need: f32) {
	let current: f32 = values[range.clone()].iter().sum();
	if current >= need {
		return;
	}
	let deficit = need - current;
	let count = range.len() as f32;
	for value in &mut values[range] {
		*value += deficit / count;
	}
}

fn cell_data<'a>(table: &'a Table, cell: &PlacedCell) -> &'a TableCell {
	&table.groups[cell.group].rows[cell.row].cells[cell.cell]
}

fn cell_appearance(
	table_appearance: &TextAppearance,
	table: &Table,
	cell: &PlacedCell,
	rows: usize,
	opts: &LayoutOptions,
) -> TextAppearance {
	let parent = opts
		.stylesheet
		.child(table_appearance, cell.row_start, rows);
	let base = opts.stylesheet.text(&parent, Condition::Cell);
	if cell_data(table, cell).kind == CellKind::Header {
		opts.stylesheet.text(&base, Condition::Header)
	} else {
		base
	}
}

fn cell_rule(
	chain: &u128,
	opts: &LayoutOptions,
	cell: &PlacedCell,
	table: &Table,
) -> Rule {
	let mut rule = opts.stylesheet.element_rule(*chain, Condition::Cell);
	if cell_data(table, cell).kind == CellKind::Header {
		rule.overlay(&opts.stylesheet.element_rule(*chain, Condition::Header));
	}
	rule
}
