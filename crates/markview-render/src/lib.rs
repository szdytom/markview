//! Event-driven wgpu renderer. Only visible glyphs and paths are rasterized.
mod frame;
mod geometry;
mod gpu;
mod images;
mod paint;
mod pipeline;
mod raster;
#[cfg(feature = "readback")]
use anyhow::Context;
use anyhow::Result;
use markview_layout::{
	fonts::FontConfig,
	scene::{Paint, Rect, ScrollbarMetrics},
	shaping::TextShaper,
};
pub use raster::RasterStats;
use std::{collections::HashMap, sync::Arc, time::Duration};
use web_time::Instant;

/// A render target the host owns.
///
/// The renderer never names a window. It asks this for a surface when it
/// starts and again whenever the driver reports the surface it holds lost,
/// and for the size to configure that surface to. A native host implements
/// it over its window; a front end that draws into a canvas implements it
/// over the canvas.
pub trait SurfaceSource: 'static {
	/// How the GPU instance is created.
	///
	/// Enabled backends are tried individually, in `WGPU_BACKEND` order when
	/// set, otherwise Vulkan, Metal, DX12, WebGPU, GL, then noop.
	///
	/// A host that has a display handle overrides this to hand it over; one
	/// that has none, such as a browser, keeps the default.
	fn instance_descriptor(&self) -> wgpu::InstanceDescriptor {
		wgpu::InstanceDescriptor::new_without_display_handle_from_env()
	}
	/// Builds the surface. Called for each backend attempt, and after a loss.
	fn create_surface(
		&self,
		instance: &wgpu::Instance,
	) -> Result<wgpu::Surface<'static>>;
	/// The target's size in physical pixels.
	fn size(&self) -> (u32, u32);
}

#[derive(
	Clone,
	Copy,
	Debug,
	Default,
	PartialEq,
	Eq,
	serde::Serialize,
	serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
	#[default]
	Light,
	Dark,
}
impl Theme {
	pub fn color(self, p: Paint) -> [f32; 4] {
		markview_layout::style::Stylesheet::bundled(self == Self::Dark).paint(p)
	}
}

#[derive(Clone)]
pub struct View<'a> {
	pub selection: Option<markview_layout::text::TextSelection>,
	pub revision: u64,
	pub width: u32,
	pub height: u32,
	pub scale: f32,
	pub scroll: f32,
	pub left: f32,
	pub top: f32,
	pub bottom: f32,
	pub right: f32,
	pub theme: Theme,
	pub horizontal: &'a HashMap<(usize, usize), f32>,
	pub hovered_link: Option<markview_layout::scene::LinkRef<'a>>,
	/// The wide block whose horizontal bar the reader is currently dragging.
	pub held_overflow: Option<(usize, usize)>,
}

impl View<'_> {
	pub fn viewport(&self) -> markview_layout::scene::Viewport {
		markview_layout::scene::Viewport {
			width: self.width as f32 / self.scale,
			height: self.height as f32 / self.scale,
			left: self.left,
			top: self.top,
			bottom: self.bottom,
			right: self.right,
			scroll: self.scroll,
		}
	}
}

/// A second document scene composed into part of the frame.
///
/// The source is the scene itself, not a captured image: the host keeps the
/// snapshot it already holds, and the renderer paints the visible slice
/// at device resolution. The GPU viewport transform then maps that
/// rendering into `rect`, so glyphs stay sharp while the thumbnail stays
/// small, and no pixels are copied or cached between frames.
pub struct DocumentScene<'a> {
	pub interaction: Option<SceneInteraction<'a>>,
	pub snapshot: &'a markview_layout::scene::LayoutSnapshot,
	/// The document y the preview's top edge shows.
	pub scroll: f32,
	/// The destination rectangle, in logical UI pixels.
	pub rect: Rect,
	pub theme: Theme,
	/// Horizontal block offsets, so wide code and tables keep their position.
	pub horizontal: &'a HashMap<(usize, usize), f32>,
}

/// Interactive state is supplied by the view owner, independently of the renderer.
#[derive(Clone, Copy)]
pub struct SceneInteraction<'a> {
	pub held_overflow: Option<(usize, usize)>,
	/// The horizontal track metrics of the layout handling this scene's input.
	pub overflow_metrics: ScrollbarMetrics,
	pub selection: Option<markview_layout::text::TextSelection>,
	pub revision: u64,
	pub hovered_link: Option<markview_layout::scene::LinkRef<'a>>,
}

/// Compatibility name for hosts that compose a single thumbnail.
pub type Preview<'a> = DocumentScene<'a>;

pub struct Renderer {
	ui_origin: (f32, f32),
	gpu: gpu::Gpu,
	raster: raster::RasterCache,
	images: images::ImageTextures,
	geometry: geometry::Geometry,
	/// Paint order staged per frame, kept so painting never allocates.
	scratch: frame::FrameScratch,
	pipeline: wgpu::RenderPipeline,
	pointer: Option<(f32, f32)>,
	/// While a prewarm pass runs, the frame it builds is thrown away, so it
	/// must leave the published image demand and every cached texture exactly
	/// as the frame on screen left them.
	prewarming: bool,
	/// While a preview scene prepares, its image demand belongs to the tab the
	/// card shows, not to the frame the reader is looking at.
	guest: bool,
	/// The unchanged preview scene the glyph atlas could not hold; see
	/// [`frame::RejectedPreview`].
	preview_rejected: Option<frame::RejectedPreview>,
	stylesheet: Option<Arc<markview_layout::style::Stylesheet>>,
	/// The reader's font sources, so a formula's fallback glyphs use the same
	/// faces as the document rather than a shaper built from defaults.
	fonts: FontConfig,
	fallback: Option<TextShaper>,
	pub adapter_name: String,
	pub backend: wgpu::Backend,
	/// When a same-position idle repack may run again, and the scroll it ran at.
	repack_at: Option<Instant>,
	repack_scroll: Option<f32>,
}

/// The fill at which an idle prewarm rebuilds the mask atlas around the
/// screen in view, before a scroll frame would have to reset it.
const REPACK_FILL_PERCENT: u8 = 90;
/// A same-position idle repack waits this long before it may run again.
const REPACK_INTERVAL: Duration = Duration::from_secs(2);

/// A rendered texture read back as tightly packed, non-premultiplied sRGB RGBA8.
#[cfg(feature = "readback")]
pub struct Readback {
	pub width: u32,
	pub height: u32,
	pub rgba: Vec<u8>,
}
pub enum FrameStatus {
	Ready(wgpu::SurfaceTexture, bool),
	Retry(Duration),
	Occluded,
}
impl Renderer {
	/// Moves host UI layers into the safe area of a full-window surface.
	pub fn set_ui_origin(&mut self, origin: (f32, f32)) -> (f32, f32) {
		std::mem::replace(&mut self.ui_origin, origin)
	}
	pub fn set_pointer(&mut self, pointer: Option<(f32, f32)>) {
		self.pointer = pointer;
	}

	pub fn set_stylesheet(
		&mut self,
		style: Arc<markview_layout::style::Stylesheet>,
	) {
		if self
			.stylesheet
			.as_ref()
			.is_some_and(|current| Arc::ptr_eq(current, &style))
		{
			return;
		}
		self.stylesheet = Some(style);
		self.fallback = None;
	}
	/// Replaces the font sources formula fallbacks shape with. The reader hands
	/// the same configuration to its layout engine.
	pub fn set_fonts(&mut self, fonts: FontConfig) {
		if self.fonts != fonts {
			self.fonts = fonts;
			self.fallback = None;
		}
	}
	fn color(&self, paint: Paint, theme: Theme) -> [f32; 4] {
		self.stylesheet
			.as_ref()
			.map_or_else(|| theme.color(paint), |s| s.paint(paint))
	}
	/// Hovering adds a condition to the chain, so `["link", "hover"]` can
	/// override every link rule while leaving the rest of the chain intact.
	fn hover_paint(paint: Paint) -> Paint {
		use markview_layout::style::{Condition, chain_push};
		match paint {
			Paint::Styled(Condition::Link, field) => {
				Paint::Styled(Condition::Hover, field)
			}
			Paint::Cascade(chain, field) => {
				Paint::Cascade(chain_push(chain, Condition::Hover), field)
			}
			paint => paint,
		}
	}

	pub async fn new(surface: Option<Box<dyn SurfaceSource>>) -> Result<Self> {
		let gpu = gpu::Gpu::new(surface).await?;
		let (pipeline, image_pipeline) =
			pipeline::create(&gpu.device, gpu.format);
		let raster =
			raster::RasterCache::new(&gpu.device, &gpu.queue, &pipeline);
		let geometry = geometry::Geometry::new(&gpu.device);
		let adapter_name = gpu.adapter_name.clone();
		Ok(Self {
			ui_origin: (0.0, 0.0),
			backend: gpu.backend,
			gpu,
			raster,
			geometry,
			scratch: frame::FrameScratch::default(),
			pipeline,
			adapter_name,
			images: images::ImageTextures::new(image_pipeline),
			pointer: None,
			prewarming: false,
			guest: false,
			preview_rejected: None,
			stylesheet: None,
			fonts: FontConfig::default(),
			fallback: None,
			repack_at: None,
			repack_scroll: None,
		})
	}
	pub fn acquire(&mut self) -> Result<FrameStatus> {
		self.gpu.acquire()
	}
	pub fn resize(&mut self, width: u32, height: u32) {
		self.gpu.resize(width, height);
	}
	/// Reconfigures a suboptimal surface even when its dimensions are unchanged.
	pub fn reconfigure(&mut self) {
		self.gpu.reconfigure();
	}
	pub fn on_device_lost(&self, callback: impl Fn() + Send + 'static) {
		self.gpu.on_device_lost(callback);
	}
	/// Presents a surface frame on the renderer's queue.
	pub fn present(&self, frame: wgpu::SurfaceTexture) {
		self.gpu.queue.present(frame);
	}
	/// Waits for submitted work to complete.
	#[cfg(feature = "readback")]
	pub fn wait(&self, index: Option<wgpu::SubmissionIndex>) -> Result<()> {
		self.gpu.wait(index)
	}
	pub fn offscreen(&self, width: u32, height: u32) -> wgpu::Texture {
		self.gpu.offscreen(width, height)
	}
	/// The largest square offscreen texture the adapter accepts. A document
	/// taller than this is exported in several tiles.
	pub fn max_texture_dimension_2d(&self) -> u32 {
		self.gpu.device.limits().max_texture_dimension_2d
	}
	#[cfg(feature = "readback")]
	pub fn read_pixels(&self, texture: &wgpu::Texture) -> Result<Readback> {
		let (width, height, rgba) = self.gpu.read_pixels(texture)?;
		Ok(Readback {
			width,
			height,
			rgba,
		})
	}
	#[cfg(feature = "readback")]
	pub fn save_png(
		&self,
		texture: &wgpu::Texture,
		path: &std::path::Path,
	) -> Result<()> {
		let readback = self.read_pixels(texture)?;
		let size = tiny_skia::IntSize::from_wh(readback.width, readback.height)
			.context("Screenshot dimensions too large")?;
		let pixmap = tiny_skia::Pixmap::from_vec(readback.rgba, size)
			.context("Screenshot dimensions too large")?;
		pixmap.save_png(path)?;
		Ok(())
	}
	pub fn gpu_bytes(&self) -> u64 {
		self.raster.mask_bytes()
			+ self.raster.color_bytes()
			+ self.geometry.capacity_bytes()
			+ self.images.bytes()
	}
	/// Vertices the last prepared pass emitted. A prewarm pass fills the
	/// atlases for a frame it discards, so it emits none.
	pub fn vertices(&self) -> u32 {
		self.geometry.len()
	}
	pub fn clear_raster_cache(&mut self) {
		self.raster.reset_atlas(&self.gpu.queue);
		self.raster.clear_bitmaps();
	}
	/// Rasterization counters since this renderer was created.
	pub fn raster_stats(&self) -> RasterStats {
		self.raster.stats()
	}
	/// Rasterizes what the next screenful needs, so scrolling into it does not
	/// pay for the glyphs inside the frame the reader is waiting for. Returns
	/// whether the budget ran out first, which means another pass is worth
	/// scheduling while the reader stays put.
	pub fn prewarm(
		&mut self,
		snapshot: &markview_layout::scene::LayoutSnapshot,
		view: &View<'_>,
		budget: Duration,
	) -> bool {
		let height = view.viewport().clip().h.max(1.0);
		let ahead = View {
			scroll: view.scroll + height,
			selection: None,
			..view.clone()
		};
		let before = View {
			scroll: (view.scroll - height).max(0.0),
			selection: None,
			..view.clone()
		};
		// An atlas without room would evict the frame the reader is looking
		// at, so glyph prewarming declines rather than forcing that rebuild.
		// Images are independent of glyph pressure and get their own pass.
		let mut glyph_more = false;
		if self.raster.has_room() {
			self.prewarming = true;
			self.raster.begin_budget(budget);
			self.prepare(
				snapshot,
				&ahead,
				frame::FrameLayers::default(),
				false,
				None,
			);
			if view.scroll > 0.0 {
				self.prepare(
					snapshot,
					&before,
					frame::FrameLayers::default(),
					false,
					None,
				);
			}
			self.prewarming = false;
			glyph_more |= self.raster.finish_budget();
		}
		let image_more = self.images.prewarm(snapshot, view, &self.gpu);
		glyph_more || image_more
	}

	/// Whether the atlas is full enough to benefit from idle maintenance.
	pub fn needs_maintenance(&self) -> bool {
		self.raster.stats().fill_percent >= REPACK_FILL_PERCENT
	}

	/// Rebuilds the mask atlas around the screen in view while the reader is
	/// stationary. The caller supplies the stationarity decision; this only
	/// checks atlas pressure and its own cooldown. The current viewport is
	/// rebuilt without a budget so a partial pass cannot push its glyphs back
	/// into the next foreground frame.
	pub fn maintain(
		&mut self,
		snapshot: &markview_layout::scene::LayoutSnapshot,
		view: &View<'_>,
	) -> bool {
		let now = Instant::now();
		if self.repack_scroll != Some(view.scroll) {
			self.repack_scroll = Some(view.scroll);
			self.repack_at = None;
		}
		if self.repack_at.is_some_and(|at| now < at)
			|| self.raster.stats().fill_percent < REPACK_FILL_PERCENT
		{
			return false;
		}
		self.raster.reset_mask(&self.gpu.queue);
		self.prewarming = true;
		self.prepare(
			snapshot,
			view,
			frame::FrameLayers::default(),
			false,
			None,
		);
		self.prewarming = false;
		self.repack_at = Some(now + REPACK_INTERVAL);
		true
	}
}
fn intersect(a: Rect, b: Rect) -> Option<Rect> {
	let x = a.x.max(b.x);
	let y = a.y.max(b.y);
	let w = (a.x + a.w).min(b.x + b.w) - x;
	let h = (a.y + a.h).min(b.y + b.h) - y;
	(w > 0.0 && h > 0.0).then_some(Rect { x, y, w, h })
}

/// The GPU-free geometry the fuzz targets reach without a device. This is the
/// only consumer of the crate's `fuzz` feature; the default build sees none of
/// it.
#[cfg(feature = "fuzz")]
pub mod fuzz_api {
	use markview_layout::scene::{Rect, Viewport};

	/// The clip the renderer applies before drawing a region.
	pub fn intersect(a: Rect, b: Rect) -> Option<Rect> {
		crate::intersect(a, b)
	}
	pub fn fit_corners(rect: Rect, corners: [f32; 4]) -> [f32; 4] {
		markview_layout::scene::fit_corners(rect, corners)
	}
	pub fn fit_edges(rect: Rect, edges: [f32; 4]) -> [f32; 4] {
		markview_layout::scene::fit_edges(rect, edges)
	}
	pub fn viewport_clip(v: Viewport) -> Rect {
		v.clip()
	}
	pub fn viewport_document_point(v: Viewport, x: f32, y: f32) -> (f32, f32) {
		v.document_point(x, y)
	}
	pub fn viewport_window_rect(v: Viewport, r: Rect) -> Rect {
		v.window_rect(r)
	}
}
