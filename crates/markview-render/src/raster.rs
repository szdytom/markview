//! Bounded glyph/path atlas and reusable rasterization resources.
use markview_document::fingerprint;
use markview_layout::{scene::Glyph, style::SYNTHETIC_ITALIC_ANGLE_DEG};
use parley::FontData;
use serde::Serialize;
use std::{
	collections::{HashMap, VecDeque},
	sync::Arc,
	time::Duration,
};
use swash::{
	FontRef,
	scale::{Render, ScaleContext, Source},
	zeno::{Angle, Format, Transform, Vector},
};
use web_time::Instant;
pub(super) const ATLAS_SIZE: u32 = 2048;
mod color;
pub(super) const COLOR_ATLAS_SIZE: u32 = color::SIZE;
const LARGE_ATLAS_SIZE: u32 = 4096;
const LARGE_COLOR_ATLAS_SIZE: u32 = 1024;

/// The atlas sizes a view at `scale` needs, bounded by the adapter.
pub(super) fn atlas_sizes(scale: f32, max_texture: u32) -> (u32, u32) {
	if scale >= 1.5 && max_texture >= LARGE_ATLAS_SIZE {
		(LARGE_ATLAS_SIZE, LARGE_COLOR_ATLAS_SIZE.min(max_texture))
	} else {
		(ATLAS_SIZE, COLOR_ATLAS_SIZE.min(max_texture))
	}
}

/// Keep layout advances fractional, but bake horizontal subpixel coverage into
/// the raster itself. Atlas texels must land on physical pixels one-to-one:
/// translating an antialiased bitmap fractionally filters its edges twice.
/// Four phases bound the cache cost and position error to 1/8 physical pixel.
#[derive(Debug)]
pub(super) struct GlyphOrigin {
	pub(super) x: f32,
	pub(super) y: f32,
	pub(super) phase: u8,
}

impl GlyphOrigin {
	pub(super) fn new(x: f32, y: f32, scale: f32) -> Self {
		let phased_x = (x * scale * 4.0).round();
		Self {
			x: (phased_x / 4.0).floor(),
			y: (y * scale).round(),
			phase: phased_x.rem_euclid(4.0) as u8,
		}
	}
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
enum RasterKey {
	Glyph {
		font: u64,
		index: u32,
		id: u16,
		size: u32,
		phase: u8,
		coords: u64,
		synthetic: bool,
		synthetic_bold: bool,
	},
	Path {
		path: u64,
		size: u32,
		tx: i32,
		ty: i32,
		w: u32,
		h: u32,
	},
}

#[derive(Clone)]
struct CachedBitmap {
	entry: Entry,
	data: Arc<[u8]>,
	bytes: usize,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Entry {
	pub(super) color: bool,
	pub(super) x: u32,
	pub(super) y: u32,
	pub(super) w: u32,
	pub(super) h: u32,
	pub(super) left: f32,
	pub(super) top: f32,
}

/// What the rasterizer has done so far, for the benchmark report.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct RasterStats {
	/// Glyphs and paths rasterized, whether or not the atlas had room.
	pub rasterized: u64,
	/// Atlas evictions; each one rebuilds the current frame.
	pub resets: u64,
	/// Entries cached now.
	pub entries: usize,
	/// Share of the mask atlas the shelf allocator has consumed.
	pub fill_percent: u8,
}

pub(super) struct RasterCache {
	atlas: wgpu::Texture,
	/// Nearest sampler for device-aligned main-frame quads.
	bind_group: wgpu::BindGroup,
	/// Linear sampler for scaled preview viewports.
	preview_bind_group: wgpu::BindGroup,
	mask_size: u32,
	color_size: u32,
	cache: HashMap<RasterKey, Entry>,
	shelf: (u32, u32, u32),
	scaler: ScaleContext,
	math_fonts: HashMap<String, FontData>,
	mask_full: bool,
	color_full: bool,
	color_atlas: Option<color::ColorAtlas>,
	rasterized: u64,
	resets: u64,
	/// While a prewarm pass is running, the instant past which a new
	/// rasterization is left for a later frame.
	budget: Option<Instant>,
	/// Rasterizations a prewarm pass left undone.
	skipped: u64,
	/// Rasterized bitmaps kept across atlas resets, bounded by bytes.
	bitmaps: HashMap<RasterKey, CachedBitmap>,
	bitmap_order: VecDeque<RasterKey>,
	bitmap_bytes: usize,
}
fn mask_bind_group(
	device: &wgpu::Device,
	pipeline: &wgpu::RenderPipeline,
	atlas: &wgpu::Texture,
	filter: wgpu::FilterMode,
) -> wgpu::BindGroup {
	let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
		label: None,
		mag_filter: filter,
		min_filter: filter,
		..Default::default()
	});
	device.create_bind_group(&wgpu::BindGroupDescriptor {
		label: None,
		layout: &pipeline.get_bind_group_layout(0),
		entries: &[
			wgpu::BindGroupEntry {
				binding: 0,
				resource: wgpu::BindingResource::TextureView(
					&atlas.create_view(&Default::default()),
				),
			},
			wgpu::BindGroupEntry {
				binding: 1,
				resource: wgpu::BindingResource::Sampler(&sampler),
			},
		],
	})
}

fn atlas_texture(
	device: &wgpu::Device,
	pipeline: &wgpu::RenderPipeline,
	size: u32,
) -> (wgpu::Texture, wgpu::BindGroup, wgpu::BindGroup) {
	let atlas = device.create_texture(&wgpu::TextureDescriptor {
		label: Some("glyph mask atlas"),
		size: wgpu::Extent3d {
			width: size,
			height: size,
			depth_or_array_layers: 1,
		},
		mip_level_count: 1,
		sample_count: 1,
		dimension: wgpu::TextureDimension::D2,
		format: wgpu::TextureFormat::R8Unorm,
		usage: wgpu::TextureUsages::TEXTURE_BINDING
			| wgpu::TextureUsages::COPY_DST,
		view_formats: &[],
	});
	// Main-frame quads land on whole device pixels, so each fragment samples
	// one texel center and nearest filtering returns the exact stored mask.
	let bind_group =
		mask_bind_group(device, pipeline, &atlas, wgpu::FilterMode::Nearest);
	let preview_bind_group =
		mask_bind_group(device, pipeline, &atlas, wgpu::FilterMode::Linear);
	(atlas, bind_group, preview_bind_group)
}
impl RasterCache {
	pub(super) fn new(
		device: &wgpu::Device,
		queue: &wgpu::Queue,
		pipeline: &wgpu::RenderPipeline,
	) -> Self {
		let (atlas, bind_group, preview_bind_group) =
			atlas_texture(device, pipeline, ATLAS_SIZE);
		let cache = Self {
			atlas,
			bind_group,
			preview_bind_group,
			mask_size: ATLAS_SIZE,
			color_size: COLOR_ATLAS_SIZE,
			cache: HashMap::new(),
			shelf: (2, 0, 2),
			scaler: ScaleContext::new(),
			math_fonts: HashMap::new(),
			mask_full: false,
			color_full: false,
			color_atlas: None,
			rasterized: 0,
			resets: 0,
			budget: None,
			skipped: 0,
			bitmaps: HashMap::new(),
			bitmap_order: VecDeque::new(),
			bitmap_bytes: 0,
		};
		cache.upload(queue, 0, 0, 1, 1, &[255]);
		cache
	}
	/// Rebuilds the atlas when the view's DPR asks for another size.
	pub(super) fn ensure_size(
		&mut self,
		device: &wgpu::Device,
		queue: &wgpu::Queue,
		pipeline: &wgpu::RenderPipeline,
		mask: u32,
		color: u32,
	) {
		if self.mask_size == mask && self.color_size == color {
			return;
		}
		// A replaced atlas invalidates preview rejection keys, which use this
		// counter as their generation. The first frame has nothing cached, so
		// its size selection is not an eviction.
		if !self.cache.is_empty() {
			self.resets += 1;
		}
		self.mask_size = mask;
		self.color_size = color;
		(self.atlas, self.bind_group, self.preview_bind_group) =
			atlas_texture(device, pipeline, mask);
		self.cache.clear();
		self.shelf = (2, 0, 2);
		self.mask_full = false;
		self.color_full = false;
		self.color_atlas = None;
		self.upload(queue, 0, 0, 1, 1, &[255]);
	}
	pub(super) fn mask_size(&self) -> u32 {
		self.mask_size
	}
	pub(super) fn color_size(&self) -> u32 {
		self.color_size
	}
	pub(super) fn full(&self) -> bool {
		self.mask_full || self.color_full
	}
	pub(super) fn mask_full(&self) -> bool {
		self.mask_full
	}
	pub(super) fn color_full(&self) -> bool {
		self.color_full
	}
	/// Forgets an exhaustion an earlier pass reported, so a frame that only
	/// reuses cached entries never evicts them for another pass's content.
	pub(super) fn begin_frame(&mut self) {
		self.mask_full = false;
		self.color_full = false;
	}
	/// True while new entries still fit without evicting the atlas.
	pub(super) fn has_room(&self) -> bool {
		!self.mask_full
			&& !self.color_full
			&& self.shelf.1 + self.shelf.2 < self.mask_size * 3 / 4
	}
	/// Rasterizes only until `budget` elapses, so a pass that prepares a
	/// screenful the reader has not reached yet cannot spend a whole frame.
	pub(super) fn begin_budget(&mut self, budget: Duration) {
		self.budget = Some(Instant::now() + budget);
		self.skipped = 0;
	}
	/// Ends a budgeted pass; `true` means it ran out of time with work left,
	/// so another pass is worth scheduling. Work it declined for want of
	/// atlas room reports `false`: that room comes back on its own, and
	/// asking again every frame would spin the event loop.
	pub(super) fn finish_budget(&mut self) -> bool {
		self.budget = None;
		std::mem::take(&mut self.skipped) > 0
	}
	/// True when a budgeted pass must leave this rasterization to a later
	/// frame, either because its time is up or because the atlas is too full
	/// to take it without evicting what is on screen. Only a budgeted pass is
	/// bounded: the frame the reader is waiting for still gets whatever it
	/// needs, and evicts the atlas if it must.
	pub(super) fn prewarm_declines(&mut self) -> bool {
		let Some(deadline) = self.budget else {
			return false;
		};
		if !self.has_room() {
			return true;
		}
		if Instant::now() >= deadline {
			self.skipped += 1;
			return true;
		}
		false
	}
	pub(super) fn stats(&self) -> RasterStats {
		RasterStats {
			rasterized: self.rasterized,
			resets: self.resets,
			entries: self.cache.len(),
			fill_percent: ((self.shelf.1 + self.shelf.2) * 100 / self.mask_size)
				.min(100) as u8,
		}
	}
	/// Main-frame masks sample at exact texel centers.
	pub(super) fn bind_group(&self) -> &wgpu::BindGroup {
		&self.bind_group
	}
	/// Preview viewports scale the scene, so masks need linear minification.
	pub(super) fn preview_bind_group(&self) -> &wgpu::BindGroup {
		&self.preview_bind_group
	}
	pub(super) fn color_bind_group(&self) -> &wgpu::BindGroup {
		&self
			.color_atlas
			.as_ref()
			.expect("prepared color glyph atlas")
			.bind_group
	}
	pub(super) fn mask_bytes(&self) -> u64 {
		u64::from(self.mask_size).pow(2)
	}
	pub(super) fn color_bytes(&self) -> u64 {
		if self.color_atlas.is_some() {
			u64::from(self.color_size).pow(2) * 4
		} else {
			0
		}
	}
	/// Drops the CPU-side glyph bitmaps, as a cold benchmark requests.
	pub(super) fn clear_bitmaps(&mut self) {
		self.bitmaps.clear();
		self.bitmap_order.clear();
		self.bitmap_bytes = 0;
	}

	pub(super) fn reset_atlas(&mut self, queue: &wgpu::Queue) {
		self.resets += 1;
		self.cache.clear();
		self.shelf = (2, 0, 2);
		self.mask_full = false;
		self.color_full = false;
		if let Some(atlas) = &mut self.color_atlas {
			atlas.reset();
		}
		self.upload(queue, 0, 0, 1, 1, &[255]);
	}
	/// Evicts mask entries only, keeping color glyphs and their atlas intact.
	pub(super) fn reset_mask(&mut self, queue: &wgpu::Queue) {
		self.resets += 1;
		self.cache.retain(|_, entry| entry.color);
		self.shelf = (2, 0, 2);
		self.mask_full = false;
		self.upload(queue, 0, 0, 1, 1, &[255]);
	}
	/// Evicts color entries only, keeping ordinary text glyphs intact.
	pub(super) fn reset_color(&mut self) {
		self.resets += 1;
		self.cache.retain(|_, entry| !entry.color);
		self.color_full = false;
		if let Some(atlas) = &mut self.color_atlas {
			atlas.reset();
		}
	}
	fn upload(
		&self,
		queue: &wgpu::Queue,
		x: u32,
		y: u32,
		w: u32,
		h: u32,
		data: &[u8],
	) {
		queue.write_texture(
			wgpu::TexelCopyTextureInfo {
				texture: &self.atlas,
				mip_level: 0,
				origin: wgpu::Origin3d { x, y, z: 0 },
				aspect: wgpu::TextureAspect::All,
			},
			data,
			wgpu::TexelCopyBufferLayout {
				offset: 0,
				bytes_per_row: Some(w),
				rows_per_image: Some(h),
			},
			wgpu::Extent3d {
				width: w,
				height: h,
				depth_or_array_layers: 1,
			},
		);
	}
	fn insert(
		&mut self,
		queue: &wgpu::Queue,
		key: RasterKey,
		entry: Entry,
		data: &[u8],
	) -> Option<Entry> {
		self.rasterized += 1;
		self.insert_uncounted(queue, key, entry, data)
	}

	fn insert_uncounted(
		&mut self,
		queue: &wgpu::Queue,
		key: RasterKey,
		mut entry: Entry,
		data: &[u8],
	) -> Option<Entry> {
		if entry.w == 0 || entry.h == 0 {
			self.cache.insert(key, entry);
			return Some(entry);
		}
		let w = entry.w + 2;
		let h = entry.h + 2;
		if self.shelf.0 + w > self.mask_size {
			self.shelf.0 = 0;
			self.shelf.1 += self.shelf.2;
			self.shelf.2 = 0;
		}
		if w > self.mask_size || self.shelf.1 + h > self.mask_size {
			self.mask_full = true;
			return None;
		}
		entry.x = self.shelf.0 + 1;
		entry.y = self.shelf.1 + 1;
		// Clear the one-pixel border as well: atlas resets may leave old texels.
		let mut padded = vec![0u8; (w * h) as usize];
		for row in 0..entry.h as usize {
			padded[(row + 1) * w as usize + 1
				..(row + 1) * w as usize + 1 + entry.w as usize]
				.copy_from_slice(
					&data[row * entry.w as usize..(row + 1) * entry.w as usize],
				);
		}
		self.upload(queue, self.shelf.0, self.shelf.1, w, h, &padded);
		self.shelf.0 += w;
		self.shelf.2 = self.shelf.2.max(h);
		self.cache.insert(key, entry);
		Some(entry)
	}

	fn remember(&mut self, key: RasterKey, entry: Entry, data: &[u8]) {
		const BITMAP_BUDGET: usize = 8 * 1024 * 1024;
		let bytes = data.len();
		if bytes > BITMAP_BUDGET {
			return;
		}
		let replaced = if let Some(old) = self.bitmaps.remove(&key) {
			self.bitmap_bytes = self.bitmap_bytes.saturating_sub(old.bytes);
			true
		} else {
			false
		};
		if replaced {
			self.bitmap_order.retain(|queued| queued != &key);
		}
		self.bitmaps.insert(
			key.clone(),
			CachedBitmap {
				entry,
				data: Arc::from(data),
				bytes,
			},
		);
		self.bitmap_order.push_back(key);
		self.bitmap_bytes += bytes;
		while self.bitmap_bytes > BITMAP_BUDGET {
			let Some(old) = self.bitmap_order.pop_front() else {
				break;
			};
			if let Some(bitmap) = self.bitmaps.remove(&old) {
				self.bitmap_bytes -= bitmap.bytes;
			}
		}
	}

	fn cached_glyph(
		&mut self,
		queue: &wgpu::Queue,
		key: &RasterKey,
	) -> Option<Entry> {
		let cached = self.bitmaps.get(key)?.clone();
		if cached.entry.color {
			let atlas = self.color_atlas.as_mut()?;
			let entry = atlas.insert(queue, cached.entry, &cached.data)?;
			self.cache.insert(key.clone(), entry);
			Some(entry)
		} else {
			let entry = self.insert_uncounted(
				queue,
				key.clone(),
				cached.entry,
				&cached.data,
			)?;
			Some(entry)
		}
	}

	pub(super) fn glyph(
		&mut self,
		device: &wgpu::Device,
		color_pipeline: &wgpu::RenderPipeline,
		queue: &wgpu::Queue,
		g: &Glyph,
		scale: f32,
		phase: u8,
	) -> Option<Entry> {
		let size = (g.size * scale * 4.0).round().max(1.0) as u32;
		let key = RasterKey::Glyph {
			font: g.font.data.id(),
			index: g.font.index,
			id: g.id,
			size,
			phase,
			coords: fingerprint(&g.coords),
			synthetic: g.synthetic_italic,
			synthetic_bold: g.synthetic_bold,
		};
		if let Some(entry) = self.cache.get(&key) {
			return Some(*entry);
		}
		if self.prewarm_declines() {
			return None;
		}
		if let Some(entry) = self.cached_glyph(queue, &key) {
			return Some(entry);
		}
		let font =
			FontRef::from_index(g.font.data.data(), g.font.index as usize)?;
		let mut scaler = self
			.scaler
			.builder_with_id(font, [g.font.data.id(), g.font.index as u64])
			.size(size as f32 / 4.0)
			.hint(true)
			.normalized_coords(g.coords.iter())
			.build();
		let mut render = Render::new(&[
			Source::ColorOutline(0),
			Source::ColorBitmap(swash::scale::StrikeWith::BestFit),
			Source::Outline,
		]);
		render
			.format(Format::Alpha)
			.offset(Vector::new(phase as f32 / 4.0, 0.0));
		if g.synthetic_bold {
			render.embolden(size as f32 / 4.0 / 48.0);
		}
		if g.synthetic_italic {
			// Shear about the baseline in font units, where y grows upward.
			render.transform(Some(Transform::skew(
				Angle::from_degrees(SYNTHETIC_ITALIC_ANGLE_DEG),
				Angle::from_degrees(0.0),
			)));
		}
		let image = render.render(&mut scaler, g.id);
		let Some(mut image) = image else {
			let e = Entry::default();
			self.cache.insert(key, e);
			return Some(e);
		};
		let entry = Entry {
			w: image.placement.width,
			h: image.placement.height,
			left: image.placement.left as f32,
			top: -image.placement.top as f32,
			..Default::default()
		};
		let data = match image.content {
			swash::scale::image::Content::Mask => image.data,
			swash::scale::image::Content::Color => {
				if matches!(image.source, Source::ColorOutline(_)) {
					color::unpremultiply(&mut image.data);
				}
				let mut cached = entry;
				cached.color = true;
				self.remember(key.clone(), cached, &image.data);
				self.rasterized += 1;
				let atlas = self.color_atlas.get_or_insert_with(|| {
					color::ColorAtlas::new(
						device,
						color_pipeline,
						self.color_size,
					)
				});
				let Some(entry) = atlas.insert(queue, entry, &image.data)
				else {
					self.color_full = true;
					return None;
				};
				self.cache.insert(key, entry);
				return Some(entry);
			}
			swash::scale::image::Content::SubpixelMask => image
				.data
				.as_chunks::<4>()
				.0
				.iter()
				.map(|p| p[0].max(p[1]).max(p[2]))
				.collect(),
		};
		self.remember(key.clone(), entry, &data);
		self.insert(queue, key, entry, &data)
	}

	pub(super) fn math_font(&mut self, name: &str) -> Option<FontData> {
		if let Some(f) = self.math_fonts.get(name) {
			return Some(f.clone());
		}
		let bytes = ratex_katex_fonts::ttf_bytes(&format!("KaTeX_{name}.ttf"))?;
		let font = FontData::new(bytes.into_owned().into(), 0);
		self.math_fonts.insert(name.into(), font.clone());
		Some(font)
	}
}
mod path;
#[cfg(test)]
mod tests;
