//! Bounded image scheduling and versioned snapshot publication.
mod cache;
mod decode;
mod diagram;
mod fonts;
#[cfg(test)]
mod golden;
mod pixels;
mod source;
#[cfg(test)]
mod tests;
use anyhow::Result;
use decode::Decoded;
#[cfg(test)]
use decode::decode;
use fonts::DiagramFonts;
use markview_document::Document;
use markview_layout::{
	fonts::FontConfig,
	image::{ImageInfo, ImageSnapshot, ImageSource, ResourceBase},
	style::Stylesheet,
};
use pixels::cache_pixels;
use source::{Source, fetch, stamp};
use std::{
	collections::{HashMap, HashSet},
	path::{Path, PathBuf},
	sync::{
		Arc,
		atomic::{AtomicU64, Ordering},
		mpsc,
	},
	thread,
	time::{Duration, Instant, SystemTime},
};
use tokio_util::sync::CancellationToken;
const CPU_BUDGET: usize = 256 * 1024 * 1024;
/// Distinct remote sources one document may fetch per revision. Past this the
/// remainder wait as placeholders until the reader chooses to load them.
const MAX_REMOTE_SOURCES: usize = 128;
const REMOTE_LIMIT: &str = "Remote image limit reached (Load all)";
/// How long one image job may go without publishing a result before a waiting
/// caller gives up on it, so a headless render, an export or a PDF cannot be
/// held by a read that no cancellation token reaches.
///
/// A job publishes only when it finishes, so this bounds a whole job rather
/// than a silence inside one, and it must therefore sit above every legitimate
/// duration. A remote transfer is already bounded by `net`, which allows each
/// of its redirect hops its own fifteen-second request budget; the deadline is
/// only here to catch work no other layer bounds, such as a blocking open on a
/// platform or mount that has no non-blocking form.
const WAIT_DEADLINE: Duration = Duration::from_secs(120);
const STALLED: &str = "Image is taking too long; skipped";
static VERSION: AtomicU64 = AtomicU64::new(1);
/// Distinct GPU texture namespaces across concurrent image loaders.
static GENERATION: AtomicU64 = AtomicU64::new(1);

struct Job {
	cancel: CancellationToken,
	pdf: bool,
	ticket: u64,
	source: Source,
	generation: u64,
	target: Option<(u32, u32)>,
	/// A column width for a bitmap whose first decode starts before demand.
	initial_width: Option<f32>,
	/// The diagram theme this job renders with; other sources ignore it.
	theme: Arc<diagram::DiagramTheme>,
	/// The faces the rasterizer draws a diagram with, absent while the
	/// document holds no diagram to load.
	diagram: Option<DiagramRequest>,
}

/// Inputs for preparing the reader's diagram faces. The expensive collection
/// scan stays on the image worker rather than the layout thread.
#[derive(Clone)]
struct DiagramRequest {
	config: FontConfig,
	han: Vec<String>,
	families: Vec<String>,
	generic_families: Vec<(String, Vec<String>)>,
}
impl DiagramRequest {
	fn key(&self) -> u64 {
		crate::document::fingerprint(&(
			self.config.clone(),
			self.han.clone(),
			self.families.clone(),
			self.generic_families.clone(),
		))
	}
}
struct Metadata {
	ticket: u64,
	source: Source,
	generation: u64,
	size: (u32, u32),
	svg: bool,
}

struct Finished {
	ticket: u64,
	source: Source,
	generation: u64,
	result: Result<Loaded>,
}
struct Loaded {
	intrinsic: (u32, u32),
	raster: (u32, u32),
	svg: bool,
	pixels: Option<Arc<markview_layout::image::Pixels>>,
	pdf: Option<markview_pdf::PreparedImage>,
}

impl Loaded {
	fn new(decoded: Decoded, pdf: bool) -> Result<Self> {
		let prepared = if pdf {
			Some(markview_pdf::PreparedImage::new(&decoded.pixels)?)
		} else {
			None
		};
		Ok(Self {
			intrinsic: decoded.intrinsic,
			raster: (decoded.pixels.width, decoded.pixels.height),
			svg: decoded.svg,
			pixels: (!pdf).then_some(decoded.pixels),
			pdf: prepared,
		})
	}
}

struct Entry {
	cancel: CancellationToken,
	target: Option<(u32, u32)>,
	pdf: Option<markview_pdf::PreparedImage>,
	ticket: u64,
	aliases: Vec<String>,
	info: ImageInfo,
	stamp: Option<(u64, Option<SystemTime>)>,
	busy: bool,
	svg: bool,
	raster: Option<(u32, u32)>,
	/// Fingerprint of the diagram theme these pixels were rendered with, so a
	/// stylesheet change redraws a diagram instead of keeping its old colors.
	theme: u64,
}

impl Entry {
	fn cancel_stale_job(
		&mut self,
		stale: bool,
		target: Option<(u32, u32)>,
	) -> bool {
		if self.busy
			&& (stale
				|| (self.svg
					&& self.target.zip(target).is_some_and(
						|(scheduled, wanted)| outgrows(wanted, scheduled),
					))) {
			self.cancel.cancel();
			self.ticket = VERSION.fetch_add(1, Ordering::Relaxed);
			self.busy = false;
			return true;
		}
		false
	}

	fn needs_job(
		&self,
		stale: bool,
		resize: bool,
		requested: Option<markview_layout::image::ImageDemand>,
		resident: bool,
	) -> bool {
		!self.busy
			&& self.info.error.is_none()
			&& (stale
				|| self.info.size.is_none()
				|| self.raster.is_none()
				|| resize
				|| (requested.is_some_and(|d| d.needs_pixels) && !resident))
	}
}

impl Drop for Entry {
	fn drop(&mut self) {
		self.cancel.cancel();
	}
}

fn remote_capped(
	source: &Source,
	remote_seen: usize,
	load_all: bool,
	requested: Option<&Source>,
) -> bool {
	matches!(source, Source::Http(_))
		&& !load_all
		&& remote_seen > MAX_REMOTE_SOURCES
		&& requested != Some(source)
}

/// The initial raster for a bitmap before a frame publishes its display
/// demand. The column width is the largest place the document can show it;
/// twice that covers a 2x display without decoding a full camera image.
pub(super) fn initial_bitmap_target(
	intrinsic: (u32, u32),
	column: f32,
) -> (u32, u32) {
	let scale = (column * 2.0 / intrinsic.0.max(1) as f32).min(1.0);
	(
		((intrinsic.0 as f32 * scale).round().max(1.0)) as u32,
		((intrinsic.1 as f32 * scale).round().max(1.0)) as u32,
	)
}

/// Redraw when proportions change beyond pixel rounding, an axis grows by
/// more than a sixteenth, or one shrinks below half. The tolerance stops a
/// viewer's pixel wobble at a fixed zoom from repeatedly re-rasterizing.
fn outgrows(target: (u32, u32), raster: (u32, u32)) -> bool {
	// Allow one pixel of rounding in each requested axis.
	let skew = (u64::from(target.0) * u64::from(raster.1))
		.abs_diff(u64::from(target.1) * u64::from(raster.0));
	let far = |target: u32, raster: u32| {
		target > raster + raster / 16 || 2 * target < raster
	};
	skew > u64::from(raster.0) + u64::from(raster.1)
		|| far(target.0, raster.0)
		|| far(target.1, raster.1)
}

/// The faces a rasterizer resolves `source` with. Only a diagram is measured
/// and drawn with the reader's own faces; a standalone SVG keeps the system
/// resolver but uses the stylesheet's `[svg.generic_font_family]` mappings.
fn rasterizer_fonts<'a>(
	source: &Source,
	diagram: Option<&'a Arc<DiagramFonts>>,
	theme: &'a diagram::DiagramTheme,
) -> Option<(&'a Arc<DiagramFonts>, &'a str)> {
	match (source, diagram) {
		(Source::Diagram { .. }, Some(diagram)) => {
			Some((diagram, theme.font_family()))
		}
		_ => None,
	}
}

/// The pure inputs one scheduling pass needs for an entry. `requested` is
/// priority: a demanded source sorts first. `theme` and `stale` are
/// invalidation: the generation its pixels must carry and whether they carry
/// an older one. `schedule` sorts on `requested` alone, so invalidation never
/// reorders a pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScheduleKey {
	requested: Option<markview_layout::image::ImageDemand>,
	theme: u64,
	stale: bool,
}

impl ScheduleKey {
	/// `false` sorts before `true`, so a demanded entry wins a free slot.
	fn priority(&self) -> bool {
		self.requested.is_none()
	}
}

/// The theme generation that governs `source` in this pass. A diagram is
/// drawn from the diagram theme; every other source is compared against the
/// standalone-SVG mappings, which only an SVG actually carries.
fn theme_generation(source: &Source, diagram: u64, svg: u64) -> u64 {
	match source {
		Source::Diagram { .. } => diagram,
		_ => svg,
	}
}

/// Whether the generation an entry was drawn under, `rendered`, is out of
/// date. A bitmap carries no theme-drawn pixels, so a theme change never
/// invalidates it.
fn theme_generation_changed(
	source: &Source,
	svg: bool,
	rendered: u64,
	diagram: u64,
	svg_generic: u64,
) -> bool {
	if !matches!(source, Source::Diagram { .. }) && !svg {
		return false;
	}
	theme_generation(source, diagram, svg_generic) != rendered
}

/// Folds published demand and theme invalidation into one pure key. Demand
/// merges in alias order, as the scheduling pass always has.
fn schedule_key(
	source: &Source,
	entry: &Entry,
	demand: &HashMap<String, markview_layout::image::ImageDemand>,
	diagram: u64,
	svg_generic: u64,
) -> ScheduleKey {
	let requested = entry
		.aliases
		.iter()
		.filter_map(|alias| demand.get(alias).copied())
		.reduce(|mut a, b| {
			a.merge(b);
			a
		});
	ScheduleKey {
		requested,
		theme: theme_generation(source, diagram, svg_generic),
		stale: theme_generation_changed(
			source,
			entry.svg,
			entry.theme,
			diagram,
			svg_generic,
		),
	}
}

pub(crate) fn cache_directory() -> Option<PathBuf> {
	cache::directory()
}

type Intrinsic = (Source, Option<(u64, Option<SystemTime>)>, (u32, u32));

#[derive(Clone, Default)]
pub(crate) struct LoadPolicy {
	pub all: bool,
	pub requested: Option<ImageSource>,
}

pub struct Images {
	pub snapshot: ImageSnapshot,
	pub(crate) blocked: HashMap<String, crate::security::Resource>,
	security: crate::security::Security,
	/// Compress PDF resources on the workers instead of caching raw pixels.
	pdf: bool,
	entries: HashMap<Source, Entry>,
	/// Keep bounded intrinsic sizes across tabs, without retaining decoded pixels.
	intrinsic: Vec<Intrinsic>,
	resident: HashMap<String, Arc<markview_layout::image::Pixels>>,
	demand: HashMap<String, markview_layout::image::ImageDemand>,
	done: mpsc::Sender<Finished>,
	metadata: mpsc::Sender<Metadata>,
	metadata_recv: mpsc::Receiver<Metadata>,
	services: crate::services::Handle,
	_owner: Option<Arc<crate::services::Services>>,
	cache: Option<cache::Cache>,
	offline: bool,
	wake: markview_layout::background::Wake,
	pipelines: Arc<tokio::sync::Semaphore>,
	recv: mpsc::Receiver<Finished>,
	generation: u64,
	document: PathBuf,
	workspace: Option<PathBuf>,
	embed_paths: Option<Arc<crate::embed::SourcePaths>>,
	/// The exact file a synthesized one-picture document shows.
	standalone: Option<PathBuf>,
	revision: u64,
	requested_image: Option<ImageSource>,
	poll_at: Instant,
	/// Jobs that have reported a result, success or failure. A headless wait
	/// uses it to tell a pipeline that is working through failures from one
	/// that has stopped producing anything at all.
	completed: u64,
	theme: Arc<diagram::DiagramTheme>,
	/// Identity of the theme together with the faces it draws with, so a new
	/// Han list redraws a diagram whose table did not change.
	theme_key: u64,
	/// Identity of the generic SVG mappings used by standalone SVGs.
	svg_theme_key: u64,
	fonts: FontConfig,
	/// The faces a diagram is measured and drawn with. Built only when the
	/// document holds a diagram, so a document without one never scans the
	/// reader's font collection.
	diagram: Option<DiagramRequest>,
	/// The layout column width, so a fresh bitmap can be decoded at a display
	/// size before the first frame publishes pixel demand.
	initial_width: Option<f32>,
}

impl Images {
	pub(crate) fn shared(
		offline: bool,
		fonts: FontConfig,
		services: &Arc<crate::services::Services>,
	) -> Self {
		Self::with_services(
			offline,
			cache::directory(),
			fonts,
			services.handle.clone(),
			Some(services.clone()),
			Arc::new(|| {}),
		)
	}
	pub(crate) fn shared_pdf(
		offline: bool,
		fonts: FontConfig,
		services: &Arc<crate::services::Services>,
	) -> Self {
		Self {
			pdf: true,
			..Self::shared(offline, fonts, services)
		}
	}

	/// A scheduler with an explicit cache directory, for tests. `None` keeps
	/// every fetch off the user's disk.
	#[cfg(test)]
	pub(super) fn with_cache(offline: bool, root: Option<PathBuf>) -> Self {
		Self::with_cache_and_fonts(offline, root, crate::test_support::fonts())
	}

	/// The same, with the faces a diagram is measured and drawn with.
	#[cfg(test)]
	pub(super) fn with_cache_and_fonts(
		offline: bool,
		root: Option<PathBuf>,
		fonts: FontConfig,
	) -> Self {
		let mut images = Self::build(offline, root, fonts);
		images.set_security(crate::security::Security::local(
			crate::security::Trust::Trusted,
		));
		images
	}

	#[cfg(test)]
	fn build(
		offline: bool,
		cache_root: Option<PathBuf>,
		fonts: FontConfig,
	) -> Self {
		let owner = Arc::new(crate::services::Services::new(4));
		Self::with_services(
			offline,
			cache_root,
			fonts,
			owner.handle.clone(),
			Some(owner),
			Arc::new(|| {}),
		)
	}

	pub(crate) fn with_services(
		offline: bool,
		cache_root: Option<PathBuf>,
		fonts: FontConfig,
		services: crate::services::Handle,
		owner: Option<Arc<crate::services::Services>>,
		wake: markview_layout::background::Wake,
	) -> Self {
		let (done, recv) = mpsc::channel();
		let (metadata, metadata_recv) = mpsc::channel();
		let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
		Self {
			snapshot: ImageSnapshot {
				generation,
				..Default::default()
			},
			blocked: HashMap::new(),
			security: crate::security::Security::default(),
			pdf: false,
			entries: HashMap::new(),
			intrinsic: Vec::new(),
			resident: HashMap::new(),
			demand: HashMap::new(),
			done,
			metadata,
			metadata_recv,
			services,
			_owner: owner,
			cache: cache_root.map(cache::Cache::new),
			offline,
			wake,
			pipelines: Arc::new(tokio::sync::Semaphore::new(4)),
			recv,
			generation,
			document: PathBuf::new(),
			workspace: None,
			embed_paths: None,
			standalone: None,
			revision: 0,
			requested_image: None,
			poll_at: Instant::now(),
			completed: 0,
			theme_key: 0,
			svg_theme_key: 0,
			initial_width: None,
			theme: Arc::new(diagram::resolve(&Stylesheet::default(), None)),
			diagram: None,
			fonts,
		}
	}

	pub(crate) fn set_security(&mut self, security: crate::security::Security) {
		if self.security != security {
			self.release();
			self.security = security;
		}
	}

	pub(crate) fn set_requested_image(&mut self, source: Option<ImageSource>) {
		self.requested_image = source;
	}

	/// The open folder root through which Obsidian vault embeds resolve.
	pub(crate) fn set_workspace(&mut self, workspace: Option<PathBuf>) {
		self.workspace = workspace;
	}

	pub(crate) fn set_embed_paths(
		&mut self,
		paths: Option<Arc<crate::embed::SourcePaths>>,
	) {
		self.embed_paths = paths;
	}

	/// Names the exact file of a synthesized one-picture document. The path is
	/// canonical so it matches the resource grants a CLI exporter recorded.
	/// Returns whether the resolved file changed.
	pub(crate) fn set_standalone_image(
		&mut self,
		path: Option<PathBuf>,
	) -> bool {
		let path = path.map(|path| path.canonicalize().unwrap_or(path));
		let changed = self.standalone != path;
		self.standalone = path;
		changed
	}

	/// `load_all` comes from the tab that asked for this layout, so lifting the
	/// remote cap never leaks into another document or another revision.
	///
	/// `sheet` is the stylesheet whose `[mermaid]` table draws the diagrams,
	/// and `fonts` the faces the request's reader has: a download adds a
	/// directory and bumps the revision, and the diagrams must follow the same
	/// faces the body text now uses. A resolved theme change redraws every
	/// diagram from the source it already parsed; resolving per request also
	/// follows the sheet's font definitions and the CJK variant it selected.
	/// Sets the logical column width used before the first demand arrives.
	pub fn set_initial_width(&mut self, width: f32) {
		if width.is_finite() && width > 0.0 {
			self.initial_width = Some(width);
		}
	}

	pub fn prepare(
		&mut self,
		doc: &Document,
		path: &Path,
		revision: u64,
		load_all: bool,
		sheet: &Stylesheet,
		fonts: &FontConfig,
	) {
		self.prepare_blocks(
			doc.blocks().iter(),
			path,
			revision,
			load_all,
			sheet,
			fonts,
		);
	}

	/// Prepares only the blocks belonging to a rendered excerpt.
	pub(crate) fn prepare_blocks<'a>(
		&mut self,
		blocks: impl Iterator<Item = &'a markview_document::Block>,
		path: &Path,
		revision: u64,
		load_all: bool,
		sheet: &Stylesheet,
		fonts: &FontConfig,
	) {
		if self.fonts != *fonts {
			self.fonts = fonts.clone();
		}
		let mut specs = Vec::new();
		for block in blocks {
			block.images(&mut specs);
		}
		// A document without a diagram never pays for the reader's font
		// collection, which a diagram's measurement and drawing need.
		let has_diagram = specs
			.iter()
			.any(|spec| matches!(spec.source, ImageSource::Diagram(_)));
		let han: Vec<String> = sheet
			.cjk_families()
			.into_iter()
			.map(str::to_owned)
			.collect();
		let mermaid_families = diagram::candidate_families(sheet);
		let svg_generic_families = sheet.svg_generic_font_families();
		self.diagram = has_diagram.then(|| DiagramRequest {
			config: self.fonts.clone(),
			han,
			families: mermaid_families,
			generic_families: svg_generic_families,
		});
		let resolved = diagram::resolve(sheet, None);
		let faces = self.diagram.as_ref().map_or(0, DiagramRequest::key);
		let key =
			crate::document::fingerprint(&(faces, resolved.fingerprint()));
		self.svg_theme_key =
			crate::document::fingerprint(&sheet.svg_generic_font_families());
		if key != self.theme_key {
			self.theme = Arc::new(resolved);
			self.theme_key = key;
		}
		let theme = self.theme_key;
		self.switch_document(path);
		self.snapshot
			.pixels
			.set_wake((!specs.is_empty()).then(|| self.wake.clone()));
		let reload = self.revision != revision;
		if reload {
			self.blocked.clear();
		}
		self.revision = revision;
		if load_all {
			// Clear a cap error recorded by an earlier pass of this revision,
			// so the deferred images are scheduled now.
			for e in self.entries.values_mut() {
				if e.info.error.as_deref() == Some(REMOTE_LIMIT) {
					e.info.error = None;
					e.info.size = None;
				}
			}
		}

		let retained_pixels: HashMap<_, _> = {
			let pixels = &self.resident;
			self.entries
				.iter()
				.filter_map(|(source, e)| {
					e.aliases
						.iter()
						.find_map(|a| pixels.get(a).cloned())
						.map(|p| (source.clone(), p))
				})
				.collect()
		};
		for e in self.entries.values_mut() {
			e.aliases.clear();
		}
		self.snapshot.entries.clear();
		self.snapshot.keys.clear();
		let wanted = self.prepare_sources(specs, path, load_all, reload, theme);
		self.entries.retain(|s, _| wanted.contains(s));
		self.blocked
			.retain(|src, _| self.snapshot.entries.contains_key(src));
		// A new spelling of a retained source shares its pixels immediately.
		// Remove aliases no longer present so old snapshots cannot pin them.
		{
			let pixels = &mut self.resident;
			for (source, e) in &self.entries {
				if let Some(p) = retained_pixels.get(source) {
					for alias in &e.aliases {
						pixels.insert(alias.clone(), p.clone());
					}
				}
			}
			pixels.retain(|alias, _| self.snapshot.entries.contains_key(alias));
		}
		self.publish_pixels();
		self.schedule();
	}

	fn switch_document(&mut self, path: &Path) {
		if self.document != path {
			self.blocked.clear();
			for (source, entry) in self.entries.drain() {
				if let Some(size) = entry.info.size
					&& matches!(source, Source::File(_) | Source::Http(_))
				{
					self.intrinsic.retain(|(key, _, _)| *key != source);
					self.intrinsic.push((source, entry.stamp, size));
				}
			}
			let excess = self.intrinsic.len().saturating_sub(256);
			self.intrinsic.drain(..excess);
			self.snapshot.pixels.replace(HashMap::new());
			self.snapshot = Default::default();
			self.resident.clear();
			self.demand.clear();
			self.generation = GENERATION.fetch_add(1, Ordering::Relaxed);
			self.snapshot.generation = self.generation;
			self.document = path.into();
		}
	}

	fn prepare_sources(
		&mut self,
		specs: Vec<&markview_layout::image::ImageSpec>,
		path: &Path,
		load_all: bool,
		reload: bool,
		theme: u64,
	) -> HashSet<Source> {
		let mut wanted = HashSet::new();
		let paths = self.embed_paths.clone();
		let source_path = |source: &ImageSource| {
			if let Some(resource) = source.resource()
				&& let ResourceBase::Source(id) | ResourceBase::VaultSource(id) =
					resource.base
				&& let Some(origin) =
					paths.as_ref().and_then(|paths| paths.get(&id))
			{
				origin.as_path()
			} else {
				path
			}
		};
		let requested = self.requested_image.as_ref().and_then(|image| {
			source::resolve(
				image,
				source_path(image),
				self.workspace.as_deref(),
				&self.security,
			)
			.ok()
		});
		// Distinct remote sources past the cap stay placeholders; in document
		// order, so the same document always defers the same images.
		let mut remote_seen = 0usize;
		for spec in specs {
			let path = source_path(&spec.source);
			let key = source::key(
				&spec.source,
				path,
				self.workspace.as_deref(),
				&self.security,
			);
			self.snapshot.keys.insert(spec.source.clone(), key.clone());
			let source = match &self.standalone {
				Some(standalone)
					if spec.address()
						== crate::file::STANDALONE_IMAGE_SOURCE =>
				{
					self.security
						.check_file(standalone)
						.map(|()| Source::File(standalone.clone()))
				}
				_ => source::resolve(
					&spec.source,
					path,
					self.workspace.as_deref(),
					&self.security,
				),
			};
			match source {
				Ok(source) => {
					let first = wanted.insert(source.clone());
					let remote = matches!(source, Source::Http(_));
					if remote && first {
						remote_seen += 1;
					}
					let capped = remote_capped(
						&source,
						remote_seen,
						load_all,
						requested.as_ref(),
					);
					let stamp = stamp(&source);
					let size = self
						.intrinsic
						.iter()
						.rev()
						.find(|(key, previous, _)| {
							*key == source && *previous == stamp
						})
						.map(|(_, _, size)| *size);
					let e = self.entries.entry(source.clone()).or_insert_with(
						|| Entry {
							cancel: self.services.cancel.child_token(),
							target: None,
							pdf: None,
							ticket: 0,
							aliases: Vec::new(),
							info: ImageInfo {
								size,
								..Default::default()
							},
							stamp,
							busy: false,
							svg: false,
							raster: None,
							theme,
						},
					);
					if !e.aliases.contains(&key) {
						e.aliases.push(key.clone());
					}
					if (reload && e.info.error.is_some())
						|| (!capped
							&& e.info.error.as_deref() == Some(REMOTE_LIMIT))
					{
						e.info.error = None;
						e.info.size = None;
					}
					if capped {
						if e.busy {
							e.cancel.cancel();
							e.ticket = VERSION.fetch_add(1, Ordering::Relaxed);
							e.busy = false;
						}
						e.info.error = Some(REMOTE_LIMIT.into());
						e.info.size = None;
					}
					self.snapshot.entries.insert(key, e.info.clone());
				}
				Err(e) => {
					if let Some(required) =
						e.downcast_ref::<crate::security::PermissionRequired>()
					{
						self.blocked.insert(key.clone(), required.0.clone());
					}
					self.snapshot.entries.insert(
						key,
						ImageInfo {
							error: Some(e.to_string()),
							..Default::default()
						},
					);
				}
			}
		}
		wanted
	}

	fn publish_pixels(&self) {
		self.snapshot.pixels.replace(
			self.resident
				.iter()
				.filter_map(|(alias, pixels)| {
					self.snapshot.entries.get(alias).map(|info| {
						((alias.clone(), info.version), pixels.clone())
					})
				})
				.collect(),
		);
	}

	fn schedule(&mut self) {
		if let Some(demand) = self.snapshot.pixels.take_demand(self.generation)
		{
			self.demand = demand;
		}
		let mut keys: Vec<_> = self
			.entries
			.iter()
			.map(|(source, entry)| {
				(
					source.clone(),
					schedule_key(
						source,
						entry,
						&self.demand,
						self.theme_key,
						self.svg_theme_key,
					),
				)
			})
			.collect();
		// Priority is demand alone; theme invalidation travels in the key
		// but never reorders a pass.
		keys.sort_by_key(|(_, key)| key.priority());
		let mut running = self.entries.values().filter(|e| e.busy).count();
		for (source, key) in keys {
			self.schedule_entry(source, key, &mut running);
		}
	}

	fn schedule_entry(
		&mut self,
		source: Source,
		key: ScheduleKey,
		running: &mut usize,
	) {
		let pixels = &self.resident;
		let e = self.entries.get_mut(&source).unwrap();
		let requested = key.requested;
		let initial =
			(!self.pdf && !e.svg && requested.is_none() && e.raster.is_none())
				.then_some(self.initial_width)
				.flatten()
				.and_then(|width| {
					e.info.size.map(|intrinsic| {
						initial_bitmap_target(intrinsic, width)
					})
				});
		let target =
			requested.map(|d| d.size).or(initial).filter(|_| !self.pdf);
		let target = target.map(|target| {
			if e.svg {
				target
			} else if let Some(intrinsic) = e.info.size {
				(
					target.0.min(intrinsic.0).max(1),
					target.1.min(intrinsic.1).max(1),
				)
			} else {
				target
			}
		});
		let resident = e.aliases.iter().any(|a| pixels.contains_key(a));
		let resize =
			target.is_some_and(|t| e.raster.is_none_or(|r| outgrows(t, r)));
		// A diagram or SVG drawn under another theme is stale even though
		// its size and pixels are already here. Keeping them lets the old
		// drawing stand until the new one is ready, so nothing reflows
		// through a placeholder.
		if e.cancel_stale_job(key.stale, target) {
			*running -= 1;
		}
		// A failure the old theme caused — a drawing past the pixel limit,
		// say — does not survive it, or the working theme that follows could
		// never bring the diagram back.
		if key.stale && e.info.error.is_some() {
			e.info.error = None;
		}
		let needs = e.needs_job(key.stale, resize, requested, resident);
		// A queued first decode is pending too: a restored page keeps its
		// pixels until the replacement can replace them.
		if needs && e.raster.is_none() && !e.info.loading {
			e.info.loading = true;
			for alias in &e.aliases {
				self.snapshot.entries.insert(alias.clone(), e.info.clone());
			}
		}
		if *running < 4 && needs {
			e.ticket = VERSION.fetch_add(1, Ordering::Relaxed);
			e.busy = true;
			e.theme = key.theme;
			e.target = target;
			*running += 1;
			e.cancel.cancel();
			e.cancel = self.services.cancel.child_token();
			let job = Job {
				cancel: e.cancel.clone(),
				pdf: self.pdf,
				ticket: e.ticket,
				source: source.clone(),
				generation: self.generation,
				target: e.target,
				initial_width: (!self.pdf && !e.svg && e.target.is_none())
					.then_some(self.initial_width)
					.flatten(),
				theme: self.theme.clone(),
				diagram: matches!(source, Source::Diagram { .. })
					.then(|| self.diagram.clone())
					.flatten(),
			};
			self.start(job);
		}
	}

	fn start(&self, job: Job) {
		let services = self.services.clone();
		let done = self.done.clone();
		let metadata = self.metadata.clone();
		let publish_metadata = !job.pdf
			&& self
				.entries
				.get(&job.source)
				.is_none_or(|entry| entry.info.size.is_none());
		let wake = self.wake.clone();
		let cache = self.cache.clone();
		let offline = self.offline;
		let security = self.security.clone();
		let pipelines = self.pipelines.clone();
		let ticket = job.ticket;
		let generation = job.generation;
		let source = job.source.clone();
		let fallback_done = done.clone();
		let fallback_source = source.clone();
		let accepted = self.services.submit(async move {
			use futures_util::FutureExt;
			let operation = async {
				let _pipeline = tokio::select! {
					biased;
					_ = job.cancel.cancelled() => anyhow::bail!("Cancelled"),
					permit = pipelines.acquire_owned() => permit?,
				};
				let bytes = match &job.source {
					Source::Diagram { .. } => None,
					Source::Http(url) => Some(
						cache::fetch_http(
							url,
							offline,
							cache.as_ref(),
							&services,
							&job.cancel,
							&security,
						)
						.await?,
					),
					_ => {
						let source = job.source.clone();
						let theme = job.theme.clone();
						Some(
							tokio::task::spawn_blocking(move || {
								fetch(&source, offline, None, &theme)
							})
							.await??,
						)
					}
				};
				let input_bytes = bytes.as_ref().map_or_else(
					|| match &job.source {
						Source::Diagram { source, .. } => source.len(),
						_ => 0,
					},
					Vec::len,
				);
				let cancel = job.cancel.clone();
				let metadata_wake = wake.clone();
				services
					.compute(input_bytes, &cancel, move || {
						if job.cancel.is_cancelled() {
							anyhow::bail!("Cancelled");
						}
						let diagram = job.diagram.as_ref().map(|request| {
							DiagramFonts::get_for(
								&request.config,
								&request.han,
								&request.families,
								&request.generic_families,
							)
						});
						let theme = diagram.as_ref().map_or_else(
							|| job.theme.clone(),
							|diagram| {
								let metrics: Arc<
									dyn mermaid_rs_renderer::TextMetrics,
								> = diagram.clone();
								Arc::new(job.theme.with_metrics(metrics))
							},
						);
						if job.cancel.is_cancelled() {
							anyhow::bail!("Cancelled");
						}
						let bytes = match bytes {
							Some(bytes) => bytes,
							None => fetch(&job.source, offline, None, &theme)?,
						};
						if job.cancel.is_cancelled() {
							anyhow::bail!("Cancelled");
						}
						let fonts = rasterizer_fonts(
							&job.source,
							diagram.as_ref(),
							&theme,
						);
						let generics = theme.generic_font_families();
						if job.pdf && image::guess_format(&bytes).is_err() {
							return decode::pdf_svg(&bytes, fonts, generics);
						}
						let decoded = decode::decode_with_metadata(
							&bytes,
							job.target,
							job.initial_width,
							fonts,
							generics,
							|size, svg| {
								if publish_metadata
									&& !job.cancel.is_cancelled()
								{
									let _ = metadata.send(Metadata {
										ticket: job.ticket,
										source: job.source.clone(),
										generation: job.generation,
										size,
										svg,
									});
									metadata_wake();
								}
							},
						)?;
						if job.cancel.is_cancelled() {
							anyhow::bail!("Cancelled");
						}
						Loaded::new(decoded, job.pdf)
					})
					.await
			};
			let result = std::panic::AssertUnwindSafe(operation)
				.catch_unwind()
				.await
				.unwrap_or_else(|_| {
					Err(anyhow::anyhow!("Image pipeline failed"))
				});
			let _ = done.send(Finished {
				ticket,
				source,
				generation,
				result,
			});
			wake();
		});
		if !accepted {
			let _ = fallback_done.send(Finished {
				ticket,
				source: fallback_source,
				generation,
				result: Err(anyhow::anyhow!("Image service closed")),
			});
			(self.wake)();
		}
	}

	pub(crate) fn poll_deadline(&self) -> Instant {
		self.poll_at
	}

	pub fn poll(&mut self) -> bool {
		let mut changed = self.reclaim_finished();
		while let Ok(metadata) = self.metadata_recv.try_recv() {
			changed |= self.apply_metadata(metadata);
		}
		changed |= self.expire_stale();
		self.reschedule();
		changed
	}

	fn apply_metadata(&mut self, metadata: Metadata) -> bool {
		if metadata.generation != self.generation {
			return false;
		}
		let Some(entry) = self.entries.get_mut(&metadata.source) else {
			return false;
		};
		if entry.ticket != metadata.ticket || !entry.busy {
			return false;
		}
		entry.info.size = Some(metadata.size);
		entry.info.svg = metadata.svg;
		entry.info.loading = true;
		entry.svg = metadata.svg;
		entry.info.version = VERSION.fetch_add(1, Ordering::Relaxed);
		for alias in &entry.aliases {
			self.snapshot
				.entries
				.insert(alias.clone(), entry.info.clone());
		}
		true
	}

	/// Takes every completion the workers have posted for the current
	/// document and publishes the ones whose ticket still names their job.
	fn reclaim_finished(&mut self) -> bool {
		let mut changed = false;
		while let Ok(done) = self.recv.try_recv() {
			changed |= self.apply_finished(done);
		}
		if changed {
			self.publish_pixels();
		}
		changed
	}

	/// Applies one completion whose document generation and ticket are still
	/// current, publishing its info under every alias.
	fn apply_finished(&mut self, done: Finished) -> bool {
		if done.generation != self.generation {
			return false;
		}
		let Some(e) = self.entries.get_mut(&done.source) else {
			return false;
		};
		if e.ticket != done.ticket {
			return false;
		}
		e.busy = false;
		e.info.loading = false;
		// A failed job is progress too: it frees its pipeline slot for the
		// queue behind it, so only a pipeline that reports nothing at all is
		// jammed.
		self.completed += 1;
		e.info.version = VERSION.fetch_add(1, Ordering::Relaxed);
		match done.result {
			Ok(decoded) => {
				for alias in &e.aliases {
					self.blocked.remove(alias);
				}
				e.info.size = Some(decoded.intrinsic);
				e.info.error = None;
				e.info.svg = decoded.svg;
				e.svg = decoded.svg;
				e.raster = Some(decoded.raster);
				e.pdf = decoded.pdf;
				if let Some(incoming) = decoded.pixels {
					let pixels = &mut self.resident;
					let demand = &self.demand;
					cache_pixels(
						pixels, &e.aliases, incoming, demand, CPU_BUDGET,
					);
				}
			}
			Err(error) => {
				if let Some(required) =
					error.downcast_ref::<crate::security::PermissionRequired>()
				{
					for alias in &e.aliases {
						self.blocked.insert(alias.clone(), required.0.clone());
					}
				}
				e.pdf = None;
				e.info.error = Some(error.to_string());
				e.info.svg = false;
				self.resident.retain(|s, _| !e.aliases.contains(s));
			}
		}
		for alias in &e.aliases {
			self.snapshot.entries.insert(alias.clone(), e.info.clone());
		}
		true
	}

	/// Polls source stamps and invalidates entries whose file changed.
	fn expire_stale(&mut self) -> bool {
		if Instant::now() < self.poll_at {
			return false;
		}
		self.poll_at = Instant::now() + Duration::from_millis(500);
		let mut changed = false;
		for (source, entry) in &mut self.entries {
			let next = stamp(source);
			if next != entry.stamp {
				if entry.busy {
					entry.cancel.cancel();
					entry.ticket = VERSION.fetch_add(1, Ordering::Relaxed);
					entry.busy = false;
				}
				entry.stamp = next;
				entry.info.error = None;
				entry.info.size = None;
				changed = true;
			}
		}
		changed
	}

	/// Runs scheduling after completions and expiry have changed entries.
	fn reschedule(&mut self) {
		self.schedule();
	}

	/// Prepared PDF resources are retained, shared by all source aliases.
	pub fn pdf_images(
		&self,
	) -> HashMap<(String, u64), markview_pdf::PreparedImage> {
		self.entries
			.values()
			.filter_map(|entry| entry.pdf.as_ref().map(|image| (entry, image)))
			.flat_map(|(entry, image)| {
				entry.aliases.iter().map(move |alias| {
					((alias.clone(), entry.info.version), image.clone())
				})
			})
			.collect()
	}

	pub fn wait(&mut self) {
		self.wait_for(WAIT_DEADLINE);
	}

	/// Waits until every entry has settled, giving up only on work that cannot
	/// produce a result.
	///
	/// Progress is any completed job, not a decoded image: a document whose
	/// images fail normally still finishes its jobs and frees their slots, so a
	/// run of failures must never accumulate into a deadline that cancels
	/// healthy jobs scheduled after them. Only a pipeline that reports nothing
	/// at all for `deadline` counts as jammed.
	fn wait_for(&mut self, deadline: Duration) {
		self.wait_with_clock(deadline, Instant::now);
	}

	fn wait_with_clock(
		&mut self,
		deadline: Duration,
		mut now: impl FnMut() -> Instant,
	) {
		let mut completed = self.completed;
		let mut progress = now();
		// The first silent deadline gives up on the jobs that stopped
		// reporting, which is what frees the slots their entries hold, and lets
		// the queue behind them try. A second silent deadline means those slots
		// are not coming back, so there is nothing left to wait for.
		let mut abandoned = false;
		loop {
			// A headless frame can have posted new SVG sizes since the last
			// load.
			self.poll();
			let current = now();
			if self.completed > completed {
				completed = self.completed;
				progress = current;
				abandoned = false;
			}
			if !self.entries.values().any(|e| {
				e.busy || (e.info.size.is_none() && e.info.error.is_none())
			}) {
				break;
			}
			if current.duration_since(progress) >= deadline {
				if abandoned {
					self.fail_unfinished(true);
					break;
				}
				self.fail_unfinished(false);
				abandoned = true;
				progress = current;
			}
			thread::sleep(Duration::from_millis(5));
		}
	}

	/// Fails every entry that has not produced a result, publishing the reason.
	/// A running job keeps its pipeline slot: the permit is released by the
	/// task itself, and a token cannot reach a thread already inside a blocking
	/// read.
	///
	/// `queued_too` decides whether an entry that never attempted a read is
	/// failed as well. It is left alone while the pipeline might recover, so a
	/// job that stopped reporting cannot cost a valid image that was only
	/// waiting for a slot.
	fn fail_unfinished(&mut self, queued_too: bool) {
		let mut changed = false;
		for e in self.entries.values_mut() {
			let waiting = e.info.size.is_none() && e.info.error.is_none();
			if e.busy || (queued_too && waiting) {
				e.cancel.cancel();
				e.busy = false;
				// Moving the ticket makes the abandoned job's own completion
				// stale, so `poll` ignores it rather than replacing the reason
				// with the cancellation it reports on its way out.
				e.ticket = VERSION.fetch_add(1, Ordering::Relaxed);
				e.info.loading = false;
				e.info.error = Some(STALLED.into());
				e.info.version = VERSION.fetch_add(1, Ordering::Relaxed);
				changed = true;
			}
		}
		if changed {
			for e in self.entries.values() {
				for alias in &e.aliases {
					self.snapshot.entries.insert(alias.clone(), e.info.clone());
				}
			}
		}
	}

	/// Remote sources the per-revision cap left unrequested.
	pub fn deferred_remote(&self) -> usize {
		self.entries
			.values()
			.filter(|e| e.info.error.as_deref() == Some(REMOTE_LIMIT))
			.count()
	}

	/// Drops every decoded result of the closed document. `generation` moves so
	/// a load already in flight for it cannot reappear as a current entry.
	pub fn release(&mut self) {
		self.requested_image = None;
		self.blocked.clear();
		self.entries.clear();
		self.intrinsic.clear();
		self.snapshot.pixels.replace(HashMap::new());
		self.snapshot = Default::default();
		self.resident.clear();
		self.demand.clear();
		self.generation = GENERATION.fetch_add(1, Ordering::Relaxed);
		self.snapshot.generation = self.generation;
	}
}
