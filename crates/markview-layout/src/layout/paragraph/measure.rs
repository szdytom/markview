use super::{
	BlockContext, LayoutOptions, ParagraphLayout, Prepared, figure_alignment,
};
use crate::{
	document::{CellAlign, Inline, InlineKind, TextStyle},
	linebreak::Unit,
	scene::{BlockLayout, Rect},
};
use std::{
	borrow::Cow,
	collections::{HashMap, VecDeque},
	ops::Range,
};

#[derive(Clone, Copy, Default)]
pub(in crate::layout) struct ParagraphMetrics {
	pub height: f32,
	pub image_gain: f32,
	pub overflows: usize,
}

impl std::ops::AddAssign for ParagraphMetrics {
	fn add_assign(&mut self, other: Self) {
		self.height += other.height;
		self.image_gain += other.image_gain;
		self.overflows += other.overflows;
	}
}

/// A table search revisits the same paragraph parts at different widths.
#[derive(Default)]
pub(in crate::layout) struct CellProbes {
	parts: HashMap<(usize, usize), Box<CellPart>>,
	units: usize,
}

struct CellPart {
	prepared: Prepared,
	units: Vec<Unit>,
	lines: Vec<LineHeight>,
}

struct LineHeight {
	units: Range<usize>,
	hyphen: bool,
	natural: f32,
	overhang: f32,
	height: f32,
}

impl CellProbes {
	pub(in crate::layout) fn measure<const N: usize>(
		&mut self,
		context: &mut BlockContext<'_>,
		key: (usize, usize),
		rich: &[Inline],
		widths: [f32; N],
		size: f32,
		opts: &LayoutOptions,
	) -> [ParagraphMetrics; N] {
		if let Some(part) = self.parts.get_mut(&key) {
			return context.measure_part(part, rich, widths, size, opts);
		}
		let mut part = context.cell_part(rich, size, opts);
		let metrics = context.measure_part(&mut part, rich, widths, size, opts);
		// Limit retention across the whole table. Images fit each width separately.
		if self.parts.len() < 256
			&& self.units + part.units.len() <= 16_384
			&& rich.len() <= 32
			&& part.prepared.text.len() <= 4096
			&& rich.iter().all(|i| {
				matches!(i.kind, InlineKind::Text(_) | InlineKind::LineBreak(_))
			}) {
			self.units += part.units.len();
			self.parts.insert(key, Box::new(part));
		}
		metrics
	}
}

impl BlockContext<'_> {
	pub(in crate::layout) fn measure_cell_paragraph<const N: usize>(
		&mut self,
		rich: &[Inline],
		widths: [f32; N],
		size: f32,
		opts: &LayoutOptions,
	) -> [ParagraphMetrics; N] {
		let mut part = self.cell_part(rich, size, opts);
		self.measure_part(&mut part, rich, widths, size, opts)
	}

	fn cell_part(
		&mut self,
		rich: &[Inline],
		size: f32,
		opts: &LayoutOptions,
	) -> CellPart {
		let prepared = self.prepare(rich, size, &mut BlockLayout::default());
		let units = if prepared.text.is_empty() {
			Vec::new()
		} else {
			self.units(
				&prepared,
				size,
				false,
				opts.hyphenate,
				f32::MAX,
				opts.typography(),
			)
		};
		CellPart {
			prepared,
			units,
			lines: Vec::new(),
		}
	}

	fn measure_part<const N: usize>(
		&mut self,
		part: &mut CellPart,
		rich: &[Inline],
		widths: [f32; N],
		size: f32,
		opts: &LayoutOptions,
	) -> [ParagraphMetrics; N] {
		let CellPart {
			prepared,
			units,
			lines: heights,
		} = part;
		if prepared.text.is_empty() {
			let height =
				if rich.iter().all(|i| matches!(i.kind, InlineKind::Anchor(_)))
				{
					0.
				} else {
					size * self.shaper.appearance.line_height
				};
			return [ParagraphMetrics {
				height,
				..Default::default()
			}; N];
		}
		let images: Vec<_> = units
			.iter()
			.enumerate()
			.filter_map(|(i, unit)| {
				let image = prepared.images.get(&unit.source.start)?;
				Some((i, image, self.image_size(image, f32::MAX, size).0))
			})
			.collect();
		let mut result = widths.map(|width| {
			let mut fitted_units = Cow::Borrowed(units.as_slice());
			for &(i, image, natural) in &images {
				let fitted = self.image_size(image, width, size).0;
				if fitted != natural {
					fitted_units.to_mut()[i].width =
						fitted + (units[i].width - natural);
				}
			}
			let paragraph = ParagraphLayout {
				prepared,
				size,
				sans: false,
				width,
				style: opts.paragraph_style(false),
				opts,
			};
			let mut lines: VecDeque<_> =
				paragraph.break_lines(&fitted_units, width).lines.into();
			let mut metrics = ParagraphMetrics::default();
			while let Some(mut line) = lines.pop_front() {
				if line.units.is_empty() {
					metrics.height += size * self.shaper.appearance.line_height;
					continue;
				}
				// A text line that fits without compression cannot move the
				// break, overflow, or change its height. Always break anew.
				if let Some(hit) = heights.iter().find(|h| {
					h.units == line.units
						&& h.hyphen == line.hyphen
						&& h.natural <= width + h.overhang
				}) {
					metrics.height += hit.height;
					continue;
				}
				let shaped = paragraph.reshape_to_fit(
					self,
					&fitted_units,
					&mut line,
					&mut lines,
					width,
				);
				let geometry = paragraph.geometry(
					self,
					&shaped,
					Rect {
						w: width,
						..Rect::default()
					},
					line.last,
					CellAlign::Left,
				);
				if heights.len() < 32
					&& prepared.images.is_empty()
					&& !line.units.is_empty()
					&& shaped.natural <= geometry.target
				{
					heights.push(LineHeight {
						units: line.units,
						hyphen: line.hyphen,
						natural: shaped.natural,
						overhang: shaped.overhang,
						height: geometry.rect.h,
					});
				}
				metrics.height += geometry.rect.h;
				if geometry.overflows() {
					metrics.height += opts.stylesheet.scrollbar_gutter();
					metrics.overflows += 1;
				}
				for cluster in shaped.clusters.iter() {
					if prepared.images.contains_key(&cluster.range.start) {
						let inset = self.image_insets(size, cluster.width);
						// A constant per image leaves zero for text-only cells.
						metrics.image_gain += 1.
							+ (cluster.width - inset[1] - inset[3])
								.max(1.)
								.ln();
					}
				}
			}
			metrics
		});
		if prepared.images.len() == 1
			&& figure_alignment(rich, CellAlign::Left, opts).0
		{
			let (appearance, rule) = self.image_caption_style(opts);
			let image = prepared.images.values().next().unwrap();
			if let Some(caption) = rule.source.unwrap_or_default().text(image) {
				let old =
					std::mem::replace(&mut self.shaper.appearance, appearance);
				let caption_size = opts.font_size * self.shaper.appearance.size;
				let captions = self.measure_cell_paragraph(
					&[Inline {
						link: None,
						kind: InlineKind::Text(caption.to_owned()),
						style: TextStyle::default(),
					}],
					widths,
					caption_size,
					opts,
				);
				for (metrics, caption) in result.iter_mut().zip(captions) {
					metrics.height +=
						rule.space_before.unwrap_or(0.) * opts.font_size;
					*metrics += caption;
					metrics.height +=
						rule.space_after.unwrap_or(0.) * opts.font_size;
				}
				self.shaper.appearance = old;
			}
		}
		result
	}
}
