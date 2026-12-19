//! Independent layout and decoration edges, measured relative to a baseline.
use super::TextShaper;
use crate::style::{TextAppearance, TextEdge, TextMetric};
use parley::{FontData, FontMetrics};
use skrifa::{
	GlyphId, MetadataProvider,
	instance::{NormalizedCoord, Size},
};
use std::sync::Arc;

pub(super) type BoundsKey = (u64, u32, Arc<[i16]>, u16);

#[derive(Clone, Copy)]
pub(super) struct GlyphBounds {
	pub x_min: f32,
	pub x_max: f32,
	pub y_min: f32,
	pub y_max: f32,
}

pub(super) fn blank(text: &str) -> bool {
	use icu_properties::{
		CodePointSetDataBorrowed, props::DefaultIgnorableCodePoint,
	};
	let ignorable =
		CodePointSetDataBorrowed::new::<DefaultIgnorableCodePoint>();
	text.chars()
		.all(|c| c.is_whitespace() || c.is_control() || ignorable.contains(c))
}

impl TextEdge {
	pub(super) fn position(
		self,
		metrics: &FontMetrics,
		size: f32,
		bounds: (f32, f32),
		top: bool,
	) -> f32 {
		match self {
			Self::Em(v) => v * size,
			Self::Metric(metric) => match metric {
				TextMetric::Ascender => metrics.ascent,
				TextMetric::Descender => -metrics.descent,
				TextMetric::CapHeight => metrics
					.cap_height
					.filter(|v| v.is_finite() && *v > 0.)
					.unwrap_or(metrics.ascent),
				TextMetric::XHeight => metrics
					.x_height
					.filter(|v| v.is_finite() && *v > 0.)
					.unwrap_or(metrics.ascent),
				TextMetric::Baseline => 0.,
				TextMetric::Bounds => {
					if top {
						bounds.1
					} else {
						bounds.0
					}
				}
			},
		}
	}
}

impl TextAppearance {
	pub(super) fn uses_bounds(&self) -> bool {
		[
			self.top_edge,
			self.bottom_edge,
			self.background_top_edge,
			self.background_bottom_edge,
		]
		.into_iter()
		.any(TextEdge::uses_bounds)
	}
}

impl TextShaper {
	/// Match the fallback faces and baseline offsets used by both painters.
	pub(crate) fn math_metrics(
		&mut self,
		ch: char,
		size: f32,
		appearance: &TextAppearance,
	) -> Option<ratex_layout::FallbackGlyphMetrics> {
		if size <= 0. {
			return None;
		}
		let (draws, _, advance) = self.math_fallback(
			ch.encode_utf8(&mut [0; 4]),
			size,
			0.,
			0.,
			appearance,
		);
		let mut height = 0_f64;
		let mut depth = 0_f64;
		let mut measured = ch.is_whitespace() && advance > 0.;
		for draw in draws {
			let crate::scene::Draw::Glyph(g) = draw else {
				continue;
			};
			if g.id == 0 {
				return None;
			}
			let (lo, hi) = match self.glyph_bounds(&g.font, &g.coords, g.id) {
				Some((lo, hi)) => (f64::from(lo), f64::from(hi)),
				None if ch.is_whitespace() || advance <= 0. => continue,
				// Color layers and bitmaps can have an advance without outline bounds.
				// RaTeX uses a shorter box for supplementary emoji in `\sqrt`.
				None => (
					0.,
					match ch {
						'\u{1f000}'..='\u{1faff}' => 0.74,
						_ => 0.92,
					},
				),
			};
			measured = true;
			let scale = f64::from(g.size / size);
			let shift = f64::from(g.y / size);
			height = height.max(hi * scale - shift);
			depth = depth.max(shift - lo * scale);
		}
		measured.then_some(ratex_layout::FallbackGlyphMetrics {
			width: f64::from(advance / size),
			height,
			depth,
		})
	}

	/// Bounds are cached in em units, independent of the requested size.
	pub(super) fn glyph_bounds(
		&mut self,
		font: &FontData,
		coords: &Arc<[i16]>,
		id: u16,
	) -> Option<(f32, f32)> {
		self.glyph_box(font, coords, id)
			.map(|bounds| (bounds.y_min, bounds.y_max))
	}

	/// The full ink box in em units, with the same metrics cache as layout
	/// edges so underline skipping adds no second outline lookup.
	pub(crate) fn glyph_ink(
		&mut self,
		font: &FontData,
		coords: &Arc<[i16]>,
		id: u16,
	) -> Option<(f32, f32, f32, f32)> {
		self.glyph_box(font, coords, id).map(|bounds| {
			(bounds.x_min, bounds.x_max, bounds.y_min, bounds.y_max)
		})
	}

	fn glyph_box(
		&mut self,
		font: &FontData,
		coords: &Arc<[i16]>,
		id: u16,
	) -> Option<GlyphBounds> {
		let key = (font.data.id(), font.index, coords.clone(), id);
		if let Some(bounds) = self.bounds.get(&key) {
			return *bounds;
		}
		let bounds = skrifa::FontRef::from_index(font.data.data(), font.index)
			.ok()
			.and_then(|font| {
				let location: Vec<_> = coords
					.iter()
					.map(|&v| NormalizedCoord::from_bits(v))
					.collect();
				let upem = f32::from(
					font.metrics(Size::unscaled(), &location[..]).units_per_em,
				);
				let bounds = font
					.glyph_metrics(Size::unscaled(), &location[..])
					.bounds(GlyphId::new(u32::from(id)))?;
				(bounds.y_max > bounds.y_min).then_some(GlyphBounds {
					x_min: bounds.x_min / upem,
					x_max: bounds.x_max / upem,
					y_min: bounds.y_min / upem,
					y_max: bounds.y_max / upem,
				})
			});
		if self.bounds.len() < 4096 {
			self.bounds.insert(key, bounds);
		}
		bounds
	}

	/// A blank line keeps the configured font's edges without inventing metrics.
	pub(crate) fn empty_metrics(&mut self, size: f32) -> (f32, f32) {
		let clusters = self.shape(" ", &[], size, false);
		clusters.first().map_or((0., 0.), |c| (c.ascent, c.descent))
	}
}
