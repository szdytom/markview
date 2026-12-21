//! Bounded column search using measured cell geometry and the row constraints.
use super::{
	BlockContext, LayoutOptions, PlacedCell, Table, TextAppearance, boundaries,
	cell_appearance, cell_data, cell_rule, require_height,
};
use crate::{
	document::{BlockKind, Inline, InlineKind},
	layout::paragraph::{CellProbes, ParagraphMetrics},
};
use std::{
	collections::HashMap,
	hash::{DefaultHasher, Hash, Hasher},
};

/// Image benefit in body line heights per unit of log display scale.
const IMAGE_WEIGHT: f32 = 3.5;
const STEPS: [f32; 3] = [3.5, 1.75, 0.875];
/// Bound the number of distinct cell widths shaped in one table search.
const MEASUREMENT_BUDGET: usize = 4096;

pub(super) struct TableProbe<'a> {
	pub table: &'a Table,
	pub cells: &'a [PlacedCell],
	pub rows: &'a [Vec<usize>],
	pub table_rows: usize,
	pub appearance: &'a TextAppearance,
	pub opts: &'a LayoutOptions,
}

struct Measurements {
	content: Vec<u64>,
	values: HashMap<(u64, u32), ParagraphMetrics>,
	paragraphs: CellProbes,
}

impl Measurements {
	fn new(probe: &TableProbe<'_>, context: &BlockContext<'_>) -> Self {
		let content = probe
			.cells
			.iter()
			.map(|cell| {
				let appearance = cell_appearance(
					probe.appearance,
					probe.table,
					cell,
					probe.table_rows,
					probe.opts,
				);
				let mut key = DefaultHasher::new();
				appearance.key().hash(&mut key);
				for block in &cell_data(probe.table, cell).blocks {
					block.content_key().hash(&mut key);
					context
						.fields
						.equations
						.leaf_key(block.id())
						.hash(&mut key);
				}
				key.finish()
			})
			.collect();
		Self {
			content,
			values: HashMap::new(),
			paragraphs: CellProbes::default(),
		}
	}

	fn measure<const N: usize>(
		&mut self,
		probe: &TableProbe<'_>,
		context: &mut BlockContext<'_>,
		cell: usize,
		widths: [f32; N],
	) -> Option<[ParagraphMetrics; N]> {
		let keys = widths.map(|width| (self.content[cell], width.to_bits()));
		let cached = keys.map(|key| self.values.get(&key).copied());
		let misses = cached.iter().filter(|metric| metric.is_none()).count();
		if misses == 0 {
			return Some(cached.map(Option::unwrap));
		}
		if self.values.len() + misses > MEASUREMENT_BUDGET {
			return None;
		}
		let metrics = if misses == N {
			probe.measure(context, &mut self.paragraphs, cell, widths)
		} else {
			std::array::from_fn(|i| {
				cached[i].unwrap_or_else(|| {
					probe.measure(
						context,
						&mut self.paragraphs,
						cell,
						[widths[i]],
					)[0]
				})
			})
		};
		for (key, metric) in keys.into_iter().zip(metrics) {
			self.values.insert(key, metric);
		}
		Some(metrics)
	}
}

struct Evaluation {
	starts: Vec<f32>,
	metrics: Vec<ParagraphMetrics>,
	critical: Vec<bool>,
	overflows: usize,
	cost: f32,
}

fn display_math(inline: &Inline) -> bool {
	matches!(inline.kind, InlineKind::Math { display: true, .. })
}

impl TableProbe<'_> {
	pub(super) fn optimize(
		&self,
		context: &mut BlockContext<'_>,
		mut widths: Vec<f32>,
		minima: &[f32],
		preferred: &[f32],
		total: f32,
	) -> Vec<f32> {
		let slack = (total - minima.iter().sum::<f32>()).max(0.);
		if widths.len() <= 1
			|| slack < 1.
			|| widths.iter().zip(preferred).all(|(&w, &p)| w >= p - 0.01)
			|| self.cells.iter().any(|cell| {
				cell_data(self.table, cell).blocks.iter().any(|block| {
					!matches!(block.kind(), BlockKind::Paragraph(_))
				})
			}) {
			return widths;
		}
		let mut measurements = Measurements::new(self, context);
		let Some(mut best) =
			self.evaluate(context, &mut measurements, &widths, None)
		else {
			return widths;
		};
		for step in STEPS {
			let step = step * self.opts.font_size.max(1.);
			let Some(slopes) =
				self.slopes(context, &mut measurements, &best, step, total)
			else {
				break;
			};
			let high = slopes.iter().copied().fold(f32::NEG_INFINITY, f32::max);
			let low = slopes.iter().copied().fold(f32::INFINITY, f32::min);
			if (high - low).abs() < f32::EPSILON {
				continue;
			}
			for scale in [2., 1.] {
				let proposed = widths.iter().zip(&slopes).map(|(&w, &s)| {
					w - scale * step * (s - low) / (high - low)
				});
				let trial = project(proposed, minima, slack);
				if trial == widths {
					continue;
				}
				let Some(result) = self.evaluate(
					context,
					&mut measurements,
					&trial,
					Some(&best),
				) else {
					return widths;
				};
				if result.overflows < best.overflows
					|| (result.overflows == best.overflows
						&& result.cost < best.cost)
				{
					widths = trial;
					best = result;
					break;
				}
			}
		}
		widths
	}

	fn line_height(&self) -> f32 {
		(self.opts.font_size
			* self.appearance.size
			* self.appearance.line_height)
			.max(1.)
	}

	fn measure<const N: usize>(
		&self,
		context: &mut BlockContext<'_>,
		paragraphs: &mut CellProbes,
		index: usize,
		widths: [f32; N],
	) -> [ParagraphMetrics; N] {
		let cell = &self.cells[index];
		let mut part_index = 0;
		let opts = self.opts;
		context.shaper.appearance = cell_appearance(
			self.appearance,
			self.table,
			cell,
			self.table_rows,
			opts,
		);
		let rule =
			cell_rule(&context.shaper.appearance.chain, opts, cell, self.table);
		let pad = super::super::blocks::block_padding(&rule, opts.font_size);
		let size = opts.font_size * context.shaper.appearance.size;
		let widths = widths.map(|width| (width - pad[1] - pad[3]).max(1.));
		let mut metrics = [ParagraphMetrics::default(); N];
		for block in &cell_data(self.table, cell).blocks {
			let BlockKind::Paragraph(text) = block.kind() else {
				unreachable!(
					"only paragraph cells participate in the width search"
				)
			};
			let mut paragraph = [ParagraphMetrics::default(); N];
			for part in
				text.chunk_by(|a, b| !display_math(a) && !display_math(b))
			{
				let display = display_math(&part[0]);
				part_index += 1;
				for (measure, part) in
					paragraph.iter_mut().zip(paragraphs.measure(
						context,
						(index, part_index),
						part,
						widths,
						size,
						opts,
					)) {
					if display {
						measure.height += size * 0.5;
					}
					*measure += part;
					if display {
						measure.height += size * 0.5;
					}
				}
			}
			for (total, measure) in metrics.iter_mut().zip(paragraph) {
				*total += measure;
			}
		}
		for measure in &mut metrics {
			measure.height = measure.height
				+ pad[0]
				+ pad[2]
				+ rule.space_before.unwrap_or(0.) * opts.font_size
				+ rule.space_after.unwrap_or(0.) * opts.font_size;
		}
		metrics
	}

	fn evaluate(
		&self,
		context: &mut BlockContext<'_>,
		measurements: &mut Measurements,
		widths: &[f32],
		previous: Option<&Evaluation>,
	) -> Option<Evaluation> {
		let starts: Vec<_> = boundaries(widths).collect();
		let mut metrics = Vec::with_capacity(self.cells.len());
		let mut image_gain = 0.;
		let mut overflows = 0;
		for (i, cell) in self.cells.iter().enumerate() {
			if (context.cancelled)() {
				return None;
			}
			let width = cell_width(&starts, cell);
			let metric = if let Some(last) =
				previous.filter(|last| width == cell_width(&last.starts, cell))
			{
				last.metrics[i]
			} else {
				measurements.measure(self, context, i, [width])?[0]
			};
			image_gain += metric.image_gain;
			overflows += metric.overflows;
			metrics.push(metric);
		}
		let mut tops = vec![0.; self.rows.len() + 1];
		let mut source = vec![None; tops.len()];
		for (row, cells) in self.rows.iter().enumerate() {
			if require_height(&mut tops, row, 1, 0.) {
				source[row + 1] = None;
			}
			for &i in cells {
				let span = self.cells[i].rowspan;
				if require_height(&mut tops, row, span, metrics[i].height) {
					source[row + span] = Some(i);
				}
			}
		}
		let mut end = self.rows.len();
		let cost = tops[end] / self.line_height() - IMAGE_WEIGHT * image_gain;
		let mut critical = vec![false; self.cells.len()];
		while end > 0 {
			if let Some(i) = source[end] {
				critical[i] = true;
				end = self.cells[i].row_start;
			} else {
				end -= 1;
			}
		}
		Some(Evaluation {
			starts,
			metrics,
			critical,
			overflows,
			cost,
		})
	}

	fn slopes(
		&self,
		context: &mut BlockContext<'_>,
		measurements: &mut Measurements,
		current: &Evaluation,
		step: f32,
		total: f32,
	) -> Option<Vec<f32>> {
		let mut slopes = vec![0.; current.starts.len()];
		let line = self.line_height();
		for (i, cell) in self.cells.iter().enumerate() {
			if (context.cancelled)() {
				return None;
			}
			if !current.critical[i] && current.metrics[i].image_gain == 0. {
				continue;
			}
			let w = cell_width(&current.starts, cell);
			let low = (w - step).max(cell.min_width).min(w);
			let high = (w + step).min(total);
			if low >= high {
				continue;
			}
			let [a, b] = measurements.measure(self, context, i, [low, high])?;
			let height = if current.critical[i] {
				(b.height - a.height) / line
			} else {
				0.
			};
			let slope = (height - IMAGE_WEIGHT * (b.image_gain - a.image_gain))
				/ (high - low);
			// A spanning cell has the same derivative for each covered column.
			slopes[cell.col] += slope;
			slopes[cell.col + cell.colspan] -= slope;
		}
		slopes.pop();
		let mut sum = 0.;
		for slope in &mut slopes {
			sum += *slope;
			*slope = sum;
		}
		Some(slopes)
	}
}

fn cell_width(starts: &[f32], cell: &PlacedCell) -> f32 {
	starts[cell.col + cell.colspan] - starts[cell.col]
}

/// Euclidean projection onto the available width above the column minima.
pub(super) fn project(
	proposed: impl Iterator<Item = f32>,
	minima: &[f32],
	slack: f32,
) -> Vec<f32> {
	let extra: Vec<_> = proposed
		.zip(minima)
		.map(|(w, &min)| f64::from(w - min))
		.collect();
	let mut sorted = extra.clone();
	sorted.sort_unstable_by(|a, b| b.total_cmp(a));
	let mut prefix = 0.;
	let mut threshold = 0.;
	for (i, &value) in sorted.iter().enumerate() {
		prefix += value;
		threshold = (prefix - f64::from(slack)) / (i + 1) as f64;
		if sorted.get(i + 1).is_none_or(|&next| next <= threshold) {
			break;
		}
	}
	extra
		.into_iter()
		.zip(minima)
		.map(|(value, &min)| min + (value - threshold).max(0.) as f32)
		.collect()
}
