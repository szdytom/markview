//! Triangle filtering for premultiplied RGBA8 with a single scratch row.
use image::RgbaImage;
use std::ops::Range;

// Bound the row to 1 MiB and each axis to 1 MiB of weights plus its spans.
// Extreme aspect ratios can still use the general-purpose resizer.
const MAX_KERNEL_OUTPUTS: usize = 1 << 16;
const MAX_KERNEL_WEIGHTS: usize = 1 << 18;

struct AxisKernels {
	spans: Vec<(usize, Range<usize>)>,
	weights: Vec<f32>,
}

impl AxisKernels {
	fn build(
		input: u32,
		output: u32,
		max_outputs: usize,
		max_weights: usize,
	) -> Option<Self> {
		if output == 0 || output > input || output as usize > max_outputs {
			return None;
		}
		let ratio = input as f32 / output as f32;
		let mut spans = Vec::with_capacity(output as usize);
		let mut weights = Vec::new();
		for dest in 0..output {
			let center = (dest as f32 + 0.5) * ratio;
			let left = ((center - ratio).floor() as u32).min(input - 1);
			let right = ((center + ratio).ceil() as u32).clamp(left + 1, input);
			let start = weights.len();
			if start + (right - left) as usize > max_weights {
				return None;
			}
			let mut sum = 0.0;
			for i in left..right {
				let distance = ((i as f32 - (center - 0.5)) / ratio).abs();
				let weight = (1.0 - distance).max(0.0);
				weights.push(weight);
				sum += weight;
			}
			for w in &mut weights[start..] {
				*w /= sum;
			}
			spans.push((left as usize, start..weights.len()));
		}
		Some(Self { spans, weights })
	}

	fn iter(&self) -> impl Iterator<Item = (usize, &[f32])> {
		self.spans
			.iter()
			.map(|(left, span)| (*left, &self.weights[span.clone()]))
	}
}

/// Keep the vertical-then-horizontal accumulation and rounding order of
/// `image::imageops::resize`. The horizontal pass consumes each row immediately.
pub(super) fn triangle_downscale_rgba8(
	src: &RgbaImage,
	width: u32,
	height: u32,
) -> Option<RgbaImage> {
	let (w, h) = src.dimensions();
	if w as usize > MAX_KERNEL_OUTPUTS || (width, height) == (w, h) {
		return None;
	}
	let axis = |input, output| {
		AxisKernels::build(
			input,
			output,
			MAX_KERNEL_OUTPUTS,
			MAX_KERNEL_WEIGHTS,
		)
	};
	let horizontal = axis(w, width)?;
	let vertical = axis(h, height)?;
	let mut dst = RgbaImage::new(width, height);
	dst.set_color_space(src.color_space()).ok()?;
	let mut row = vec![[0.0f32; 4]; w as usize];
	let stride = row.len() * 4;
	let pixels = dst.as_mut().as_chunks_mut::<4>().0;
	for (out, (top, ys)) in
		pixels.chunks_exact_mut(width as usize).zip(vertical.iter())
	{
		row.fill([0.0; 4]);
		let rows = src.as_raw()[top * stride..].chunks_exact(stride);
		for (pixels, &weight) in rows.zip(ys) {
			for (v, &c) in row.as_flattened_mut().iter_mut().zip(pixels) {
				*v += f32::from(c) * weight;
			}
		}
		for (out, (left, xs)) in out.iter_mut().zip(horizontal.iter()) {
			let mut sum = [0.0; 4];
			for (pixel, &weight) in row[left..].iter().zip(xs) {
				for i in 0..4 {
					sum[i] += pixel[i] * weight;
				}
			}
			*out = sum.map(|c| c.round() as u8);
		}
	}
	Some(dst)
}

#[cfg(test)]
mod tests {
	use super::*;
	use image::Rgba;
	use image::imageops::{FilterType, resize};
	use proptest::prelude::*;

	fn assert_matches_reference(src: &RgbaImage, width: u32, height: u32) {
		let got = triangle_downscale_rgba8(src, width, height).unwrap();
		let expected = resize(src, width, height, FilterType::Triangle);
		assert_eq!(got.dimensions(), expected.dimensions());
		assert_eq!(got.as_raw(), expected.as_raw());
		assert_eq!(got.color_space(), expected.color_space());
	}

	#[test]
	fn triangle_downscale_matches_adversarial_shapes_and_edges() {
		let shapes = [
			(2, 1, 1, 1),
			(1, 2, 1, 1),
			(3, 2, 1, 1),
			(2, 3, 1, 1),
			(2, 2, 1, 1),
			(3, 3, 2, 2),
			(4, 1, 1, 1),
			(1, 4, 1, 1),
			(7, 5, 6, 4),
			(7, 5, 7, 4),
			(7, 5, 6, 5),
			(33, 17, 31, 15),
			(65, 33, 64, 32),
			(65, 33, 63, 31),
			(257, 3, 256, 2),
			(5, 257, 3, 255),
			(64, 64, 1, 1),
			(64, 1, 1, 1),
			(1, 64, 1, 1),
			(200, 3, 1, 2),
			(1000, 1, 1, 1),
			(1, 1000, 1, 1),
			(997, 3, 331, 1),
			(9, 9, 8, 8),
			(9, 9, 1, 1),
		];
		for &(src_w, src_h, dst_w, dst_h) in &shapes {
			let raw: Vec<u8> = (0..src_w * src_h * 4)
				.map(|i| {
					let pixel = i / 4;
					let channel = i % 4;
					match channel {
						0 => (pixel % 251) as u8,
						1 => ((pixel * 17 + 3) % 256) as u8,
						2 => ((pixel * 73) % 256) as u8,
						_ => ((pixel * 29 + 127) % 256) as u8,
					}
				})
				.collect();
			let src = RgbaImage::from_raw(src_w, src_h, raw).unwrap();
			assert_matches_reference(&src, dst_w, dst_h);
		}
	}

	#[test]
	fn triangle_downscale_preserves_color_space() {
		let mut src = RgbaImage::from_pixel(8, 6, Rgba([20, 120, 220, 180]));
		src.set_color_space(image::metadata::Cicp::DISPLAY_P3)
			.unwrap();
		let got = triangle_downscale_rgba8(&src, 3, 2).unwrap();
		let expected = resize(&src, 3, 2, FilterType::Triangle);
		assert_eq!(got.as_raw(), expected.as_raw());
		assert_eq!(got.color_space(), expected.color_space());
		assert_eq!(got.color_space(), image::metadata::Cicp::DISPLAY_P3);
	}

	#[test]
	fn triangle_downscale_falls_back_for_unsupported_inputs() {
		let src = RgbaImage::new(3, 2);
		assert!(triangle_downscale_rgba8(&src, 4, 2).is_none());
		assert!(triangle_downscale_rgba8(&src, 3, 3).is_none());
		assert!(triangle_downscale_rgba8(&src, 0, 2).is_none());
		assert!(triangle_downscale_rgba8(&src, 3, 0).is_none());
		assert!(triangle_downscale_rgba8(&src, 3, 2).is_none());
		assert!(
			AxisKernels::build(
				MAX_KERNEL_WEIGHTS as u32 + 1,
				1,
				MAX_KERNEL_OUTPUTS,
				MAX_KERNEL_WEIGHTS,
			)
			.is_none()
		);
	}

	proptest! {
		#![proptest_config(ProptestConfig::with_cases(512))]

		#[test]
		fn triangle_downscale_matches_imageops_resize_for_arbitrary_rgba(
			case in (1u32..=48, 1u32..=48).prop_flat_map(|(w, h)| {
				(
					Just(w),
					Just(h),
					1u32..=w,
					1u32..=h,
					prop::collection::vec(any::<u8>(), w as usize * h as usize * 4),
				)
			})
		) {
			let (src_w, src_h, dst_w, dst_h, raw) = case;
			let src = RgbaImage::from_raw(src_w, src_h, raw).unwrap();
			if (dst_w, dst_h) == (src_w, src_h) {
				prop_assert!(triangle_downscale_rgba8(&src, dst_w, dst_h).is_none());
			} else {
				let got = triangle_downscale_rgba8(&src, dst_w, dst_h).unwrap();
				let expected = resize(&src, dst_w, dst_h, FilterType::Triangle);
				prop_assert_eq!(got.dimensions(), expected.dimensions());
				prop_assert_eq!(got.as_raw(), expected.as_raw());
				prop_assert_eq!(got.color_space(), expected.color_space());
			}
		}
	}
}
