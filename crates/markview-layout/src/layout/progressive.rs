//! A layout pass that can be suspended between blocks.
//!
//! [`LayoutEngine::layout_progressive`] finishes a document in one call and
//! visits each prefix on the way. A front end that must hand a browser a frame
//! cannot spend that long, so it needs the same pass split across calls: a
//! [`ProgressiveLayout`] keeps the state a pass carries and
//! [`LayoutEngine::advance`] lays out the next blocks under a time budget.
//! Because the pass is never restarted, a step pays only for the blocks it has
//! not reached yet, however long the already-laid-out prefix has grown.

#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
pub(super) mod parallel;

use super::{
	BlockContext, CacheEntry, CacheKey, LayoutEngine, LayoutOptions,
	blocks::anchor_only, cache, external_key,
};
use crate::{
	document::{Block, Document, InlineKind},
	image::ImageSnapshot,
	scene::{
		BlockLayout, BoxDecoration, Draw, LayoutSnapshot, PlacedBlock, Rect,
	},
	style::{Condition, TextAppearance},
};
use std::{sync::Arc, time::Duration};
use web_time::Instant;

/// One layout pass, carried between calls.
///
/// The snapshot it publishes is a valid prefix of the document at every point:
/// a caller may draw it while the pass is still running. It is only final once
/// [`Self::is_complete`] reports so, because the closing body padding is added
/// with the last block.
pub struct ProgressiveLayout {
	result: LayoutSnapshot,
	pass: Pass,
	/// The next block to lay out.
	index: usize,
	/// How many blocks the document has, fixed when the pass began.
	count: usize,
	/// Whether the document is one picture alone, which centers in a viewport.
	picture_only: bool,
	/// Positions used by child selectors exclude invisible target blocks.
	visible_index: usize,
	visible_count: usize,
	/// The revision this pass belongs to; the pass must be advanced with it.
	revision: markview_document::DocumentRevision,
	root: Option<markview_document::BlockId>,
	#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
	pending: std::collections::VecDeque<(CacheKey, Arc<BlockLayout>)>,
}

/// What a pass resolves once and uses for every block.
struct Pass {
	equations: super::equations::Index,
	#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
	parallel_start: f32,
	options: LayoutOptions,
	images: ImageSnapshot,
	pad: [f32; 4],
	content_width: f32,
	codeblock_theme: Option<String>,
	codeblock_theme_key: u64,
	style_key: u64,
	/// The body appearance every block's own appearance descends from.
	appearance: TextAppearance,
	/// What the closing body padding and margin add once every block is placed.
	trailing: f32,
	/// The body box, retaken with the height of whatever is laid out so far.
	box_template: Draw,
	/// The pass stamp cache entries carry.
	id: u64,
	/// Digits reserved by the widest footnote number in this document.
	footnote_column: u32,
}

impl ProgressiveLayout {
	/// Changes presentation while continuing the same geometry pass.
	pub fn set_disclosures(
		&mut self,
		open: Arc<std::collections::BTreeMap<markview_document::BlockId, bool>>,
		force_open: bool,
	) {
		self.result.set_disclosures(&open, force_open);
		self.pass.options.details_open = open;
		self.pass.options.force_open = force_open;
	}
	/// The blocks laid out so far, as a snapshot a renderer can draw.
	pub fn snapshot(&self) -> &LayoutSnapshot {
		&self.result
	}
	/// Whether every block has been laid out.
	pub fn is_complete(&self) -> bool {
		self.index >= self.count
	}
	/// How many blocks are laid out so far.
	pub fn blocks(&self) -> usize {
		self.index
	}
	/// The finished snapshot.
	pub fn into_snapshot(self) -> LayoutSnapshot {
		self.result
	}
	/// Identifies this pass. Every pass an engine begins has its own id, so a
	/// caller can tell whether two prefixes belong to the same layout run
	/// rather than merely to the same document.
	pub fn pass_id(&self) -> u64 {
		self.pass.id
	}
}

impl LayoutEngine {
	fn sheet_key(&mut self, sheet: &Arc<crate::style::Stylesheet>) -> u64 {
		if let Some((last, key)) = &self.sheet_key
			&& Arc::ptr_eq(last, sheet)
		{
			return *key;
		}
		let key = sheet.layout_key();
		self.sheet_key = Some((sheet.clone(), key));
		key
	}

	/// Lays out a document prefix covering `height`, with nested cancellation.
	pub fn layout_prefix_cancellable(
		&mut self,
		document: &Document,
		options: &LayoutOptions,
		images: &ImageSnapshot,
		height: f32,
		cancelled: impl Fn() -> bool + Sync,
	) -> Option<LayoutSnapshot> {
		if cancelled() {
			return None;
		}
		let layout =
			self.begin_layout_root(document, None, options, images, &cancelled);
		self.complete_prefix(document, layout, height, &cancelled)
	}

	pub(super) fn complete_prefix(
		&mut self,
		document: &Document,
		mut layout: ProgressiveLayout,
		height: f32,
		cancelled: &(dyn Fn() -> bool + Sync),
	) -> Option<LayoutSnapshot> {
		while !layout.is_complete() && layout.snapshot().height < height {
			if cancelled() {
				return None;
			}
			self.advance_cancellable(
				&mut layout,
				document,
				Duration::ZERO,
				cancelled,
				false,
			);
		}
		(!cancelled()).then(|| layout.into_snapshot())
	}

	/// Starts a pass on `document` without laying out any block.
	///
	/// The document is passed to every [`Self::advance`] rather than stored, so
	/// a caller that owns it pays nothing to hand it over and nothing to take
	/// it back.
	pub fn begin_layout(
		&mut self,
		document: &Document,
		options: &LayoutOptions,
		images: &ImageSnapshot,
	) -> ProgressiveLayout {
		self.begin_layout_root(document, None, options, images, &|| false)
	}

	pub(super) fn begin_layout_root(
		&mut self,
		document: &Document,
		root: Option<&[Block]>,
		options: &LayoutOptions,
		images: &ImageSnapshot,
		cancelled: &impl Fn() -> bool,
	) -> ProgressiveLayout {
		let blocks = root.unwrap_or_else(|| document.blocks());
		self.shaper.set_stylesheet(options.stylesheet.clone());
		self.shaper.set_fonts(&options.fonts);
		self.math.set_limits(options.limits);
		self.poll_highlights();
		if options.preview {
			self.shaper.appearance = options
				.stylesheet
				.text(&self.shaper.appearance, Condition::Preview);
		}
		let (appearance, position) = root.map_or_else(
			|| {
				(
					self.shaper.appearance.clone(),
					(0, blocks.iter().filter(|b| !anchor_only(b)).count()),
				)
			},
			|root| {
				super::subtree::context(
					document,
					&root[0],
					&self.shaper.appearance,
					options,
				)
			},
		);
		let body = if options.preview {
			&crate::style::Rule::default()
		} else {
			options.stylesheet.rule(Condition::Body)
		};
		let pad = body
			.padding
			.as_ref()
			.map(|p| p.sides().map(|v| v * options.font_size))
			.unwrap_or([0.; 4]);
		let content_width = (options.width - pad[1] - pad[3]).max(1.);
		crate::profile::span(crate::profile::Stage::Highlights, || {
			self.highlights.prepare(
				crate::document::fingerprint(&(
					document.content_key(),
					root.map(|blocks| blocks[0].id()),
				)),
				blocks,
				options,
			)
		});
		// A host with no threads colors `prepare`'s jobs in that very call, so
		// their results are already waiting here; a host with threads leaves
		// this a no-op and picks them up on a later pass. Without this the
		// blocks measured below would miss the colors that just arrived, and
		// edited code would stay uncolored until the next update.
		self.poll_highlights();
		let codeblock_theme =
			options.codeblock_theme_override.clone().or_else(|| {
				options.stylesheet.rule(Condition::CodeBlock).theme.clone()
			});
		let codeblock_theme_key =
			crate::document::fingerprint(&codeblock_theme);
		// The stylesheet is immutable for this pass. Its identity belongs to the
		// document request, not to each block's cache lookup. The fonts are part
		// of it: geometry measured with other faces is stale.
		let style_key = document
			.blocks()
			.first()
			.map(|_| {
				crate::document::fingerprint(&(
					self.sheet_key(&options.stylesheet),
					&options.fonts,
					options.limits,
				))
			})
			.unwrap_or_default();
		self.math.set_style_key(style_key);
		let opening =
			pad[0] + body.space_before.unwrap_or(0.) * options.font_size;
		let box_template = Draw::Box {
			rect: Rect {
				x: 0.,
				y: 0.,
				w: options.width,
				h: opening,
			},
			chain: self.shaper.appearance.chain,
			condition: if options.preview {
				Condition::Preview
			} else {
				Condition::Body
			},
			radius: body.radius.unwrap_or(0.),
			border: body.border_width.unwrap_or(0.),
			left_only: false,
			decoration: BoxDecoration::from_rule(body, false),
		};
		self.pass = self.pass.wrapping_add(1);
		// A pass that is abandoned never reaches `close`, so its entries would
		// otherwise pile up. Narrowing the cache here keeps an abandoned pass
		// from accumulating geometry, while the pass before this one and the
		// newest completed one stay reusable: cancelling before the first block
		// must not drop the last document's geometry, and an abandoned pass only
		// touched a few blocks to add.
		let previous = self.pass.wrapping_sub(1);
		// Membership, not last use, says whether an entry belongs to the last
		// completed pass: a pass that only reused geometry and was then
		// abandoned must not evict it. A `None` engine pass matches no entry,
		// so entries that never completed a pass are kept by recency alone.
		let completed = self.completed;
		self.cache.retain(|_, entry| {
			entry.pass == previous
				|| completed.is_some() && entry.completed == completed
		});
		self.nested_cache.retain(|_, entry| {
			entry.pass == previous
				|| completed.is_some() && entry.completed == completed
		});
		let pass = Pass {
			equations: self.equations.index(
				document,
				options.limits,
				cancelled,
			),
			#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
			parallel_start: self.parallel_start,
			options: options.clone(),
			images: images.clone(),
			pad,
			content_width,
			codeblock_theme,
			codeblock_theme_key,
			style_key,
			appearance,
			trailing: pad[2]
				+ body.space_after.unwrap_or(0.) * options.font_size,
			box_template,
			id: self.pass,
			footnote_column: footnote_column(document),
		};
		let presentation = crate::document::fingerprint(&(
			&options.details_open,
			options.force_open,
		));
		let mut result = LayoutSnapshot {
			presentation_key: if root.is_some() || options.preview {
				crate::document::fingerprint(&(
					presentation,
					document.revision(),
					root.map(|blocks| blocks[0].id()),
					options.preview,
				))
			} else {
				presentation
			},
			content_id: document.content_key(),
			revision: document.revision(),
			images: images.clone(),
			width: options.width,
			height: opening,
			..Default::default()
		};
		result.document_box = Some(pass.box_template.clone());
		let mut layout = ProgressiveLayout {
			result,
			pass,
			index: 0,
			count: blocks.len(),
			picture_only: root.is_none() && single_picture(document),
			visible_index: position.0,
			visible_count: position.1,
			revision: document.revision(),
			root: root.map(|blocks| blocks[0].id()),
			#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
			pending: Default::default(),
		};
		// An empty document has nothing to advance, so it closes here.
		if layout.is_complete() {
			self.close(&mut layout);
		}
		layout
	}

	/// Lays out blocks until `budget` is spent, and returns whether the document
	/// is complete.
	///
	/// A zero budget still lays out exactly one block, so a caller can never
	/// spin without progress, and `budget` is honoured to within the block in
	/// flight: the step always stops at a block boundary.
	pub fn advance(
		&mut self,
		layout: &mut ProgressiveLayout,
		document: &Document,
		budget: Duration,
	) -> bool {
		self.advance_cancellable(layout, document, budget, &|| false, false)
	}

	pub(super) fn advance_cancellable(
		&mut self,
		layout: &mut ProgressiveLayout,
		document: &Document,
		budget: Duration,
		cancelled: &(dyn Fn() -> bool + Sync),
		_prefetch: bool,
	) -> bool {
		// A pass is a position in one document's block list, so advancing it
		// with another document would read past the end or silently lay out a
		// mixture of the two. The source `Arc` is the document's identity, and
		// the check holds in release as well as in debug.
		assert_eq!(
			layout.revision,
			document.revision(),
			"a pass must be advanced with the document it began on"
		);
		assert_eq!(
			layout.count,
			layout.selected_blocks(document).len(),
			"a pass must be advanced with the document it began on"
		);
		// The pass also carries the stylesheet, fonts and math limits that were
		// in force when it began, and it re-applies none of them per block: a
		// later pass on this engine would leave the rest of this one measuring
		// against the configuration that replaced it. Only the newest pass owns
		// the engine, and resuming an older one is a caller error rather than a
		// silently mixed layout.
		assert_eq!(
			layout.pass.id, self.pass,
			"a pass must be advanced before another pass begins"
		);
		if layout.is_complete() {
			return true;
		}
		let started = Instant::now();
		loop {
			self.block(layout, document, cancelled, _prefetch);
			if cancelled() {
				return false;
			}
			if layout.is_complete() {
				return true;
			}
			if started.elapsed() >= budget {
				return false;
			}
		}
	}

	/// Measures local geometry, then publishes one block in document order.
	fn block(
		&mut self,
		layout: &mut ProgressiveLayout,
		document: &Document,
		cancelled: &(dyn Fn() -> bool + Sync),
		_prefetch: bool,
	) {
		let block = &layout.selected_blocks(document)[layout.index];
		let job = layout.pass.job(
			block,
			layout.visible_index,
			layout.visible_count,
			self.highlights.results(),
		);
		let cached = self.cache.get_mut(&job.key).map(|entry| {
			entry.pass = layout.pass.id;
			entry.layout.clone()
		});
		let cached = cached.and_then(|geometry| {
			cache::remap_link_ids(geometry, block, &layout.pass.options.limits)
		});
		let geometry = if let Some(cached) = cached {
			layout.result.reused += 1;
			cached
		} else {
			#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
			if _prefetch {
				self.prefetch(layout, document, cancelled);
				if cancelled() {
					return;
				}
			}
			let measured =
				layout.take_prefetched(&job.key).unwrap_or_else(|| {
					Measurement {
						pass: &layout.pass,
						nested: &self.nested_cache,
						highlights: self.highlights.results(),
						cancelled,
					}
					.measure(
						&job,
						&mut self.shaper,
						&mut self.math,
					)
				});
			if cancelled() {
				return;
			}
			self.cache.insert(
				job.key,
				CacheEntry {
					layout: measured.clone(),
					pass: layout.pass.id,
					completed: None,
				},
			);
			measured
		};
		self.retain_children(&geometry, layout.pass.id);
		layout.place(block, geometry);
		if layout.is_complete() {
			self.close(layout);
		}
	}

	/// Adds what only the end of a pass can know.
	fn close(&mut self, layout: &mut ProgressiveLayout) {
		layout.result.height += layout.pass.trailing;
		let viewport = layout.pass.options.viewport_height;
		if layout.picture_only && viewport > 0.0 {
			let block = &mut layout.result.blocks[0];
			if let Some((top, bottom)) = figure_bounds(&block.layout) {
				let height = bottom - top;
				if height <= viewport {
					block.y = (viewport - height) / 2.0 - top;
					layout.result.height = viewport;
					layout.result.centered = true;
				}
			}
		}
		let mut document_box = layout.pass.box_template.clone();
		if let Draw::Box { rect, .. } = &mut document_box {
			rect.h = layout.result.height;
		}
		layout.result.document_box = Some(document_box);
		// A complete pass visited every block, so an entry it did not touch
		// belongs to a superseded document, option set, or highlight state.
		// Dropping those keeps the cache at one document's worth of geometry.
		if layout.root.is_some() {
			return;
		}
		let id = layout.pass.id;
		self.cache.retain(|_, entry| entry.pass == id);
		// Every survivor is part of this completing pass, so stamp that
		// membership now: a later reuse must not erase it.
		for entry in self.cache.values_mut() {
			entry.completed = Some(id);
		}
		self.nested_cache.retain(|_, entry| entry.pass == id);
		for entry in self.nested_cache.values_mut() {
			entry.completed = Some(id);
		}
		self.completed = Some(id);
	}
}

/// The local top and bottom of a picture and its caption, excluding the
/// paragraph's outer spacing.
fn figure_bounds(block: &BlockLayout) -> Option<(f32, f32)> {
	let mut top = f32::INFINITY;
	let mut bottom = f32::NEG_INFINITY;
	let mut extend = |y: f32, h: f32| {
		top = top.min(y);
		bottom = bottom.max(y + h);
	};
	for draw in &block.draws {
		match draw {
			Draw::Image { rect, .. }
			| Draw::Box {
				rect,
				condition: Condition::Image,
				..
			} => extend(rect.y, rect.h),
			_ => {}
		}
	}
	for cluster in block.text.iter().flat_map(|node| &node.clusters) {
		extend(cluster.rect.y, cluster.rect.h);
	}
	top.is_finite().then_some((top, bottom))
}

/// Whether `document` is exactly one paragraph holding one picture and nothing
/// else, which the reader can center on its own.
fn single_picture(document: &Document) -> bool {
	let [block] = document.blocks() else {
		return false;
	};
	let crate::document::BlockKind::Paragraph(rich) = &block.kind() else {
		return false;
	};
	let mut pictures = 0;
	rich.iter().all(|inline| match &inline.kind {
		InlineKind::Image(_) => {
			pictures += 1;
			true
		}
		InlineKind::Anchor(_) => true,
		InlineKind::Text(text) => text.trim().is_empty(),
		_ => false,
	}) && pictures == 1
}

struct BlockJob<'a> {
	block: &'a Block,
	key: CacheKey,
	child_index: usize,
	child_count: usize,
}

impl Pass {
	fn job<'a>(
		&self,
		block: &'a Block,
		child_index: usize,
		child_count: usize,
		highlights: &std::collections::HashMap<
			u64,
			super::highlights::HighlightResult,
		>,
	) -> BlockJob<'a> {
		let visible = !anchor_only(block);
		let options = &self.options;
		let key = CacheKey {
			equations: self.equations.key(block),
			context: self.appearance.key(),
			position: if visible && options.stylesheet.has_child_rules() {
				u8::from(child_index == 0)
					| (u8::from(child_index + 1 == child_count) << 1)
			} else {
				0
			},
			external: external_key(
				block,
				&self.images,
				highlights,
				self.codeblock_theme.as_deref(),
				options,
			),
			content: block.content_key(),
			width: options.width.to_bits(),
			size: options.font_size.to_bits(),
			justify: options.justify,
			hyphenate: options.hyphenate,
			justification: options.justification.bits(),
			paragraph_indent: options.paragraph_indent.to_bits(),
			greedy: options.greedy,
			codeblock_wrap: options.codeblock_wrap,
			codeblock_theme: self.codeblock_theme_key,
			style: self.style_key,
			footnote_column: self.footnote_column,
		};
		BlockJob {
			block,
			key,
			child_index,
			child_count,
		}
	}
}

struct Measurement<'a> {
	pass: &'a Pass,
	nested: &'a std::collections::HashMap<u64, super::cache::NestedEntry>,
	highlights:
		&'a std::collections::HashMap<u64, super::highlights::HighlightResult>,
	cancelled: &'a (dyn Fn() -> bool + Sync),
}

impl Measurement<'_> {
	fn measure(
		&self,
		job: &BlockJob<'_>,
		shaper: &mut super::TextShaper,
		math: &mut crate::math::MathEngine,
	) -> Arc<BlockLayout> {
		crate::profile::measure(crate::profile::Stage::Blocks, || {
			let mut out = BlockLayout::default();
			shaper.appearance = if anchor_only(job.block) {
				self.pass.appearance.clone()
			} else {
				self.pass.options.stylesheet.child(
					&self.pass.appearance,
					job.child_index,
					job.child_count,
				)
			};
			BlockContext {
				nested: Some(super::cache::NestedCache {
					entries: self.nested,
					base: &job.key,
				}),
				cancelled: self.cancelled,
				fields: super::blocks::FieldCursor::with_equations(
					job.block,
					&self.pass.equations,
				),
				shaper,
				math,
				images: &self.pass.images,
				highlight_cache: self.highlights,
				marker_depth: 0,
				enum_depth: 0,
				footnote_column: self.pass.footnote_column,
				table_depth: 0,
			}
			.block(
				job.block,
				self.pass.pad[3],
				0.,
				self.pass.content_width,
				&self.pass.options,
				&mut out,
			);
			out.seal_scene();
			Arc::new(out)
		})
	}
}

impl ProgressiveLayout {
	fn selected_blocks<'a>(&self, document: &'a Document) -> &'a [Block] {
		self.root.map_or_else(
			|| document.blocks(),
			|id| {
				let node = document.block(id).expect(
					"the selected block belongs to the source document",
				);
				if self.count == 1 {
					return std::slice::from_ref(node);
				}
				let siblings = super::subtree::siblings(document, node);
				let start =
					siblings.iter().position(|block| block.id() == id).unwrap();
				&siblings[start..start + self.count]
			},
		)
	}

	fn take_prefetched(&mut self, key: &CacheKey) -> Option<Arc<BlockLayout>> {
		#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
		{
			self.pending.pop_front().map(|(prepared, geometry)| {
				assert!(
					prepared == *key,
					"prefetched geometry must match its block"
				);
				geometry
			})
		}
		#[cfg(not(all(feature = "parallel", not(target_arch = "wasm32"))))]
		{
			let _ = key;
			None
		}
	}

	fn place(&mut self, block: &Block, geometry: Arc<BlockLayout>) {
		let flow = Arc::new(geometry.resolve_flow(
			&self.pass.options.details_open,
			self.pass.options.force_open,
		));
		let result = &mut self.result;
		result.height += flow.height;
		let y = result.height - flow.height;
		result.degraded += geometry.degraded;
		result.math_errors += geometry.math_errors;
		result.blocks.push(PlacedBlock {
			id: block.id(),
			content: block.content_key(),
			y,
			flow,
			layout: geometry,
		});
		if let Some(Draw::Box { rect, .. }) = &mut result.document_box {
			rect.h = result.height;
		}
		self.index += 1;
		self.visible_index += usize::from(!anchor_only(block));
	}
}

/// The digit width of the widest footnote number in `document`.
fn footnote_column(document: &Document) -> u32 {
	let mut widest = 1;
	for block in document.blocks() {
		markview_document::visit_blocks(block, &mut |block| {
			if let markview_document::BlockKind::Footnote { number, .. } =
				block.kind()
			{
				widest = widest.max(number.to_string().chars().count() as u32);
			}
		});
	}
	widest
}
