//! Line breaking needs advances and cluster boundaries, without paint or ink.
use super::{Cluster, ClusterMetrics, Span, TextShaper};
use std::ops::{Deref, DerefMut};

impl Deref for Cluster {
	type Target = ClusterMetrics;
	fn deref(&self) -> &ClusterMetrics {
		&self.metrics
	}
}
impl DerefMut for Cluster {
	fn deref_mut(&mut self) -> &mut ClusterMetrics {
		&mut self.metrics
	}
}

impl AsRef<ClusterMetrics> for ClusterMetrics {
	fn as_ref(&self) -> &ClusterMetrics {
		self
	}
}
impl AsMut<ClusterMetrics> for ClusterMetrics {
	fn as_mut(&mut self) -> &mut ClusterMetrics {
		self
	}
}
impl AsRef<ClusterMetrics> for Cluster {
	fn as_ref(&self) -> &ClusterMetrics {
		&self.metrics
	}
}
impl AsMut<ClusterMetrics> for Cluster {
	fn as_mut(&mut self) -> &mut ClusterMetrics {
		&mut self.metrics
	}
}

impl TextShaper {
	pub(crate) fn hyphen_width(&mut self, size: f32) -> f32 {
		if let Some((appearance, bits, width)) = &self.hyphen
			&& *bits == size.to_bits()
			&& *appearance == self.appearance
		{
			return *width;
		}
		let width = self.measure("-", &[], size).iter().map(|c| c.width).sum();
		self.hyphen = Some((self.appearance.clone(), size.to_bits(), width));
		width
	}

	pub(crate) fn measure(
		&mut self,
		text: &str,
		spans: &[Span],
		size: f32,
	) -> Vec<ClusterMetrics> {
		let (clusters, measured) = self.measure_with_layout(text, spans, size);
		if let Some(measured) = measured {
			self.discard_measured(measured);
		}
		clusters
	}

	/// Measures a paragraph and keeps its layout for a caller that may paint
	/// the whole paragraph as one line.
	pub(crate) fn measure_with_layout(
		&mut self,
		text: &str,
		spans: &[Span],
		size: f32,
	) -> (Vec<ClusterMetrics>, Option<super::MeasuredLayout>) {
		if text.is_empty() {
			return (Vec::new(), None);
		}
		let base = self.appearance.clone();
		let (layout, appearances, choices) =
			self.build_layout(text, spans, size, &base);
		let mut clusters: Vec<ClusterMetrics> = Vec::new();
		for line in layout.lines() {
			for run in line.runs() {
				let start = clusters.len();
				let mut inked: Option<usize> = None;
				for c in run.clusters() {
					let range = c.text_range();
					if c.is_ligature_continuation() {
						if let Some(index) = inked {
							let first = &mut clusters[index];
							first.range.start =
								first.range.start.min(range.start);
							first.range.end = first.range.end.max(range.end);
							first.width += c.advance();
						}
						continue;
					}
					inked = Some(clusters.len());
					clusters.push(ClusterMetrics {
						range,
						width: c.advance(),
						mixed: (false, false),
						glyph_count: c.glyphs().count(),
					});
				}
				if run.is_rtl() {
					clusters[start..].reverse();
				}
			}
		}
		(
			clusters,
			Some(super::MeasuredLayout {
				layout,
				appearances,
				choices,
				base,
			}),
		)
	}
}

#[cfg(test)]
mod tests;

#[test]
fn hyphen_width_tracks_style_and_size() {
	let mut shaper = TextShaper::new();
	for size in [10., 18., 18., 32.] {
		for weight in [400, 400, 700] {
			shaper.appearance.weight = weight;
			let expected: f32 =
				shaper.measure("-", &[], size).iter().map(|c| c.width).sum();
			assert_eq!(shaper.hyphen_width(size).to_bits(), expected.to_bits());
			assert_eq!(shaper.hyphen_width(size).to_bits(), expected.to_bits());
		}
	}
	shaper.set_stylesheet(shaper.stylesheet.clone());
	assert!(shaper.hyphen.is_none());
}
