//! Page breaking for the PDF export.
//!
//! Layout produces one continuous column. Paper needs pages, so this module
//! collects each block's drawn lines into *bands* and distributes the bands
//! over fixed-height regions. The model follows Typst's flow layout: a band
//! records the space it needs together with the lines widow and orphan control
//! refuses to separate from it, and a region is only finished when that need
//! fits nowhere in the current page.
//!
//! Everything here is window- and GPU-independent, and every distance is a
//! layout pixel unless a name says `pt`.
mod footnotes;
mod furniture;
#[cfg(test)]
mod proptests;
mod table;
#[cfg(test)]
mod tests;
use crate::{
	document::{Block, BlockKind, Document, InlineKind},
	layout::{BlockLayout, Draw, LayoutSnapshot},
	style::PageStyle,
};
use std::collections::{HashMap, VecDeque};
/// Millimetres to PDF points.
const MM_TO_PT: f32 = 72.0 / 25.4;
/// A layout pixel is a ninety-sixth of an inch; a PDF point a seventy-second.
pub const PT_PER_PX: f32 = 0.75;
/// A printed page never shrinks a block below this much.
const MIN_SCALE: f32 = 0.25;
/// Below this, a scaled block is reported as unreadable rather than merely
/// smaller than the measure it was laid out for.
const READABLE_SCALE: f32 = 0.6;

/// The physical page, in PDF points, with the margins already applied.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageGeometry {
	pub width_pt: f32,
	pub height_pt: f32,
	/// Top, right, bottom, left.
	pub margin_pt: [f32; 4],
}
impl PageGeometry {
	pub fn from_style(style: &PageStyle) -> anyhow::Result<Self> {
		let (width_mm, height_mm) = style
			.paper_mm()
			.ok_or_else(|| anyhow::anyhow!("page.size: unsupported paper"))?;
		let margin_mm =
			style.margin_mm().unwrap_or(PageStyle::DEFAULT_MARGIN_MM);
		let geometry = Self {
			width_pt: width_mm * MM_TO_PT,
			height_pt: height_mm * MM_TO_PT,
			margin_pt: margin_mm.map(|value| value * MM_TO_PT),
		};
		let [top, right, bottom, left] = geometry.margin_pt;
		if geometry.width_pt - left - right < 60.0
			|| geometry.height_pt - top - bottom < 60.0
		{
			anyhow::bail!("page.margin: leaves no room for text");
		}
		Ok(geometry)
	}

	/// The text area as `[left, top, width, height]`, in points.
	pub fn text_pt(&self) -> [f32; 4] {
		let [top, right, bottom, left] = self.margin_pt;
		[
			left,
			top,
			self.width_pt - left - right,
			self.height_pt - top - bottom,
		]
	}

	/// The text area's width and height in layout pixels.
	pub fn text_px(&self) -> (f32, f32) {
		let [_, _, width, height] = self.text_pt();
		(width / PT_PER_PX, height / PT_PER_PX)
	}

	pub fn px_to_pt(px: f32) -> f32 {
		px * PT_PER_PX
	}
}

/// One indivisible run of drawn lines inside a block, in block-local y.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Band {
	top: f32,
	bottom: f32,
}
impl Band {
	fn height(self) -> f32 {
		(self.bottom - self.top).max(0.0)
	}
	fn overlap(self, top: f32, bottom: f32) -> f32 {
		self.bottom.min(bottom) - self.top.max(top)
	}
}

/// One block, ready to be distributed over pages.
struct Prepared {
	bands: Vec<Band>,
	/// Space between the block's own top edge and its first line: its leading
	/// gap and its container's top padding.
	lead: f32,
	/// Space between the block's last line and its bottom edge: the container's
	/// bottom padding and the block's trailing gap.
	trail: f32,
	/// Per band, the height that has to fit for the band to be placed: its own
	/// lines plus whatever widow and orphan control groups with it.
	need: Vec<f32>,
	/// Uniform shrink factor for a block too wide or too tall for the page.
	scale: f32,
	/// A heading travels with the block that follows it.
	keep_with_next: bool,
	/// Row-based pagination for a block-level table.
	table: Option<table::TablePlan>,
}

/// A run of one block's bands placed on one page.
#[derive(Clone, Debug, PartialEq)]
pub struct PageItem {
	pub block: usize,
	/// The block's bands this item covers.
	pub bands: std::ops::Range<usize>,
	/// Uniform shrink factor the item is drawn with.
	pub scale: f32,
	/// Page-local y of the first covered band's top, in layout pixels.
	pub y: f32,
	/// The block-local y span this fragment covers.
	pub top: f32,
	pub bottom: f32,
	/// Whether the item starts, or ends, its block: only these fragments paint
	/// the container's horizontal edges and rounded corners.
	pub first: bool,
	pub last: bool,
	/// This item redraws a repeated table header above a continuation page.
	pub repeat_header: bool,
	/// A continuation table fragment opens a page without a repeated header
	/// and may need the table's defined top border.
	pub carry_top: bool,
}

/// Where PDF footnotes are printed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FootnotePlacement {
	/// Keep footnote definitions in the document flow as endnotes.
	#[default]
	Endnotes,
	/// Print each referenced note at the bottom of the page that cites it.
	PageBottom,
}

/// The pages a document breaks into.
#[derive(Clone, Debug, Default)]
pub struct Pagination {
	pub pages: Vec<Vec<PageItem>>,
	/// HTML fragment destinations, in page and page-local layout pixels.
	pub anchors: HashMap<String, (usize, f32)>,
	/// Typed internal destinations, including footnote anchors.
	pub targets: HashMap<markview_document::AnchorId, (usize, f32)>,
	/// Page-bottom footnote fragments, one list per page in page order.
	pub footnotes: Vec<Vec<PageItem>>,
	/// Page-local destinations for notes and references in repeated headers.
	pub footnote_targets:
		HashMap<markview_document::AnchorId, Vec<(usize, f32)>>,
}

/// Adds one drawn line to the band list, joining the line it sits in or
/// starting a band of its own.
fn join(bands: &mut Vec<Band>, top: f32, bottom: f32) {
	if !(top.is_finite() && bottom.is_finite()) || bottom <= top {
		return;
	}
	// Bands stay sorted by `top`, so only the neighbors of the insertion point
	// can overlap this interval.
	let at = bands.partition_point(|band| band.top <= top);
	let from = at.saturating_sub(2);
	let to = (at + 2).min(bands.len());
	let best = (from..to)
		.filter(|index| bands[*index].overlap(top, bottom) > 0.0)
		.max_by(|a, b| {
			bands[*a]
				.overlap(top, bottom)
				.total_cmp(&bands[*b].overlap(top, bottom))
		});
	match best {
		Some(index) => {
			bands[index].top = bands[index].top.min(top);
			bands[index].bottom = bands[index].bottom.max(bottom);
		}
		None => bands.insert(at, Band { top, bottom }),
	}
}

/// The drawn lines of one block. Text clusters carry the line boxes, so the
/// bands follow the lines the paragraph optimizer chose; images, rules and
/// formulas join the line they overlap, or become a band of their own.
///
/// Inline decorations follow their text rows without enlarging them. Container
/// boxes are skipped: the painter clips them to each page fragment instead.
fn bands(layout: &BlockLayout) -> Vec<Band> {
	let mut bands: Vec<Band> = Vec::new();
	let mut mapped_glyphs = vec![false; layout.draws.len()];
	for (span, _, _) in layout.text_draw_spans() {
		for command in span {
			mapped_glyphs[command] =
				matches!(layout.draws.at(command), Draw::Glyph(_));
		}
	}
	let vertical = |draw: &Draw| -> Option<(f32, f32)> {
		match draw {
			Draw::Box { .. } | Draw::Clipped { .. } => None,
			// A label's glyphs have no text cluster; use the em box.
			Draw::Glyph(glyph) => {
				Some((glyph.y - glyph.size * 0.9, glyph.y + glyph.size * 0.25))
			}
			Draw::Rect(rect, _) | Draw::FadedRect { rect, .. } => {
				Some((rect.y, rect.y + rect.h))
			}
			Draw::Polygon { center, points, .. } => {
				let top =
					points.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
				let bottom = points
					.iter()
					.map(|p| p[1])
					.fold(f32::NEG_INFINITY, f32::max);
				Some((center[1] + top, center[1] + bottom))
			}
			Draw::Image { rect, .. } => Some((rect.y, rect.y + rect.h)),
			Draw::Math { math, y, .. } => {
				Some((*y, *y + math.ascent + math.descent))
			}
			Draw::Icon { y, size, .. } => Some((*y, *y + *size)),
		}
	};
	for node in &layout.text {
		for cluster in &node.clusters {
			join(&mut bands, cluster.rect.y, cluster.rect.y + cluster.rect.h);
		}
	}
	let mut decorations = layout.inline_decorations.iter().peekable();
	for (index, draw) in layout.draws.iter().enumerate() {
		// Mapped glyphs already contribute their owning rows above.
		if mapped_glyphs[index] {
			continue;
		}
		if decorations
			.peek()
			.is_some_and(|(command, _)| *command == index)
		{
			decorations.next();
			continue;
		}
		if let Some((top, bottom)) = vertical(&draw) {
			join(&mut bands, top, bottom);
		}
	}
	bands.sort_by(|a, b| a.top.total_cmp(&b.top));
	if bands.is_empty() && layout.height > 0.5 {
		bands.push(Band {
			top: 0.0,
			bottom: layout.height,
		});
	}
	bands
}

/// The space each band needs together with the lines widow and orphan control
/// groups with it.
///
/// A two-band block never splits, a three-band block moves as a whole rather
/// than leaving one line behind, and a longer block always keeps two lines on
/// each side of a break.
fn needs(bands: &[Band]) -> Vec<f32> {
	let count = bands.len();
	(0..count)
		.map(|index| {
			let last = match (count, index) {
				(3, 0) => 2,
				(_, 0) if count > 1 => 1,
				(_, at) if at + 2 == count => count - 1,
				(_, at) => at,
			};
			bands[last].bottom - bands[index].top
		})
		.collect()
}

/// The shrink factor of a wide block: a table wider than the measure is scaled
/// until it fits, so no cell is silently cut off.
fn table_scale(block: Option<&Block>, layout: &BlockLayout) -> f32 {
	let width = block
		.map(|block| matches!(block.kind(), BlockKind::Table { .. }))
		.unwrap_or(false);
	if !width {
		return 1.0;
	}
	layout
		.overflow
		.iter()
		.filter(|overflow| overflow.content_width > overflow.rect.w)
		.map(|overflow| overflow.rect.w / overflow.content_width)
		.fold(1.0_f32, f32::min)
}

/// Whether a paragraph is nothing but one image, which is then centred and
/// scaled to the page rather than cut.
fn only_image(block: Option<&Block>) -> bool {
	block
		.map(|block| match &block.kind() {
			BlockKind::Paragraph(rich) => {
				let mut images = 0;
				for inline in rich {
					match &inline.kind {
						InlineKind::Image(_) => images += 1,
						InlineKind::Text(text) if text.trim().is_empty() => {}
						InlineKind::LineBreak { .. }
						| InlineKind::Anchor(_) => {}
						_ => return false,
					}
				}
				images == 1
			}
			_ => false,
		})
		.unwrap_or(false)
}

fn prepare(
	block: Option<&Block>,
	layout: &BlockLayout,
	content: (f32, f32),
) -> Prepared {
	let bands = bands(layout);
	let mut need = needs(&bands);
	apply_page_constraints(layout, &bands, &mut need, content.1);
	let mut scale = table_scale(block, layout);
	// A lone image taller than the page is scaled down instead of losing its
	// bottom half. Its caption, if any, follows at the same scale.
	if only_image(block)
		&& bands.first().is_some_and(|band| band.bottom > content.1)
	{
		scale = scale.min(content.1 / bands[0].bottom);
	}
	if scale < MIN_SCALE {
		scale = MIN_SCALE;
	}
	if scale < 1.0 {
		let at = block
			.map(|block| block.id().to_string())
			.unwrap_or_default();
		log::warn!(
			"Page: block {at} scaled to {:.0}% to fit the page",
			scale * 100.0
		);
		if scale < READABLE_SCALE {
			log::warn!(
				"Page: block {at} is below the readable size after scaling; \
				 split or restyle the source to print it"
			);
		}
	}
	let table = table::plan(block, layout, &bands);
	let lead = bands.first().map(|band| band.top).unwrap_or(0.0);
	let trail = bands
		.last()
		.map(|band| (layout.height - band.bottom).max(0.0))
		.unwrap_or(0.0);
	Prepared {
		bands,
		lead,
		trail,
		need,
		scale,
		keep_with_next: block
			.map(|block| matches!(block.kind(), BlockKind::Heading { .. }))
			.unwrap_or(false),
		table,
	}
}

fn apply_page_constraints(
	layout: &BlockLayout,
	bands: &[Band],
	need: &mut [f32],
	content_height: f32,
) {
	for constraint in &layout.page_constraints {
		let start = bands.partition_point(|b| b.bottom <= constraint.top);
		let end = bands.partition_point(|b| b.top < constraint.bottom);
		let count = end.saturating_sub(start);
		if count == 0 {
			continue;
		}
		let keep = constraint.keep_together
			&& constraint.bottom - constraint.top <= content_height;
		let orphans = usize::from(constraint.orphans.unwrap_or(2));
		let widows = usize::from(constraint.widows.unwrap_or(2));
		for index in start..end {
			let last = if keep
				|| count < orphans.saturating_add(widows)
				|| end - index <= widows
			{
				end - 1
			} else if index == start {
				(start + orphans - 1).min(end - 1)
			} else {
				index
			};
			if constraint.orphans.is_some() || constraint.widows.is_some() {
				need[index] = bands[last].bottom - bands[index].top;
			} else if keep {
				need[index] =
					need[index].max(bands[last].bottom - bands[index].top);
			}
		}
	}
}

/// The body blocks and per-band footnote references used by the paginator.
struct BodyPlan {
	band_refs: Vec<Vec<Vec<usize>>>,
	body_indices: Vec<usize>,
	next_body: Vec<Option<usize>>,
}

impl BodyPlan {
	fn endnotes(count: usize) -> Self {
		let mut next_body = vec![None; count];
		for (index, next) in next_body
			.iter_mut()
			.enumerate()
			.take(count.saturating_sub(1))
		{
			*next = Some(index + 1);
		}
		Self {
			band_refs: Vec::new(),
			body_indices: (0..count).collect(),
			next_body,
		}
	}
}

/// A footnote definition whose remaining bands continue on later pages.
pub(super) struct NoteCursor {
	pub(super) block: usize,
	pub(super) next_band: usize,
}

/// One pagination pass, shared by endnotes and page-bottom footnotes as well
/// as generic blocks and table plans.
pub(super) struct PageFlow<'a> {
	snapshot: &'a LayoutSnapshot,
	prepared: &'a [Prepared],
	content: f32,
	placement: FootnotePlacement,
	plan: BodyPlan,
	pages: Vec<Vec<PageItem>>,
	footnote_pages: Vec<Vec<PageItem>>,
	current: Vec<PageItem>,
	used: f32,
	refs: Vec<usize>,
	pending: VecDeque<NoteCursor>,
	extra_anchors: HashMap<String, (usize, f32)>,
	extra_targets: HashMap<markview_document::AnchorId, (usize, f32)>,
	footnote_targets: HashMap<markview_document::AnchorId, Vec<(usize, f32)>>,
}

impl<'a> PageFlow<'a> {
	fn new(
		snapshot: &'a LayoutSnapshot,
		prepared: &'a [Prepared],
		content: f32,
		placement: FootnotePlacement,
		plan: BodyPlan,
	) -> Self {
		Self {
			snapshot,
			prepared,
			content,
			placement,
			plan,
			pages: Vec::new(),
			footnote_pages: Vec::new(),
			current: Vec::new(),
			used: 0.0,
			refs: Vec::new(),
			pending: VecDeque::new(),
			extra_anchors: HashMap::new(),
			extra_targets: HashMap::new(),
			footnote_targets: HashMap::new(),
		}
	}

	fn candidate_for_bands(
		&self,
		block: usize,
		bands: &std::ops::Range<usize>,
	) -> Vec<usize> {
		if self.plan.band_refs.is_empty() {
			return Vec::new();
		}
		let Some(block_refs) = self.plan.band_refs.get(block) else {
			return Vec::new();
		};
		let mut out = Vec::new();
		for band in bands.clone() {
			let Some(refs) = block_refs.get(band) else {
				continue;
			};
			for &note in refs {
				if !self.pending.iter().any(|cursor| cursor.block == note)
					&& !self.refs.contains(&note)
					&& !out.contains(&note)
				{
					out.push(note);
				}
			}
		}
		out
	}

	fn candidate_for_band(&self, block: usize, band: usize) -> Vec<usize> {
		self.candidate_for_bands(block, &(band..band + 1))
	}

	fn limit(&self, candidate: &[usize]) -> f32 {
		self.content - self.reserved_bottom(candidate)
	}

	fn close_page(&mut self) {
		let body = std::mem::take(&mut self.current);
		let page_index = self.pages.len();
		let notes = if self.placement == FootnotePlacement::PageBottom {
			self.place_footnotes_page(page_index, &body)
		} else {
			self.refs.clear();
			Vec::new()
		};
		self.used = 0.0;
		self.refs.clear();
		self.pages.push(body);
		if self.placement == FootnotePlacement::PageBottom {
			self.footnote_pages.push(notes);
		}
	}
}

fn band_y(
	block: usize,
	band: usize,
	prepared: &Prepared,
	current: &[PageItem],
	used: f32,
) -> f32 {
	let lead = if band == 0 {
		prepared.lead * prepared.scale
	} else {
		0.0
	};
	current
		.last()
		.filter(|item| item.block == block && item.bands.end == band)
		.map(|item| {
			item.y
				+ (prepared.bands[band].top
					- prepared.bands[item.bands.start].top)
					* item.scale
		})
		.unwrap_or(used + lead)
}

fn followed_height(
	block: usize,
	band: usize,
	prepared: &[Prepared],
	next_body: &[Option<usize>],
) -> f32 {
	let block_prepared = &prepared[block];
	if !block_prepared.keep_with_next {
		return 0.0;
	}
	let remaining = block_prepared.bands.last().unwrap().bottom
		- block_prepared.bands[band].top
		+ block_prepared.trail;
	remaining * block_prepared.scale
		+ next_body[block].map_or(0.0, |next| {
			(prepared[next].lead
				+ prepared[next].need.first().copied().unwrap_or(0.0))
				* prepared[next].scale
		})
}

fn commit_band(
	block: usize,
	band: usize,
	y: f32,
	prepared: &Prepared,
	flow: &mut PageFlow<'_>,
) {
	match flow.current.last_mut() {
		Some(item) if item.block == block && item.bands.end == band => {
			item.bands.end = band + 1;
			item.bottom = prepared.bands[band].bottom;
		}
		_ => {
			let first = prepared.bands[band].top;
			let last = prepared.bands[band].bottom;
			flow.current.push(PageItem {
				block,
				bands: band..band + 1,
				scale: prepared.scale,
				y,
				top: first,
				bottom: last,
				first: false,
				last: false,
				repeat_header: false,
				carry_top: false,
			});
		}
	}
}

fn paginate_block(
	block: usize,
	prepared: &[Prepared],
	flow: &mut PageFlow<'_>,
) {
	let block_prepared = &prepared[block];
	if let Some(table) = &block_prepared.table {
		table::paginate_table(block, block_prepared, table, flow);
		return;
	}
	let mut band = 0;
	while band < block_prepared.bands.len() {
		let trail = if band + 1 == block_prepared.bands.len() {
			block_prepared.trail * block_prepared.scale
		} else {
			0.0
		};
		let y = band_y(block, band, block_prepared, &flow.current, flow.used);
		let height = block_prepared.bands[band].height() * block_prepared.scale;
		let needed = block_prepared.need[band] * block_prepared.scale;
		let followed =
			followed_height(block, band, prepared, &flow.plan.next_body);
		let candidate = flow.candidate_for_band(block, band);
		let after_body = flow.used.max(y + height + trail);
		let base = y + needed.max(followed);
		let reserved = flow.reserved_bottom(&candidate);
		let required = if reserved > 0.0 {
			base.max(after_body)
		} else {
			base
		};
		if required + reserved > flow.content + 0.5 && !flow.current.is_empty()
		{
			flow.close_page();
			continue;
		}
		if y + height > flow.content + 0.5 {
			log::warn!(
				"Page: a band taller than the text area is cut at the page edge"
			);
		}
		flow.used = after_body;
		commit_band(block, band, y, block_prepared, flow);
		flow.refs.extend(candidate);
		band += 1;
	}
}

/// Breaks a laid-out document into pages.
pub fn paginate(
	document: &Document,
	snapshot: &LayoutSnapshot,
	geometry: &PageGeometry,
) -> Pagination {
	paginate_with(document, snapshot, geometry, FootnotePlacement::Endnotes)
}

/// Breaks a laid-out document into pages with the requested footnote placement.
pub fn paginate_with(
	document: &Document,
	snapshot: &LayoutSnapshot,
	geometry: &PageGeometry,
	footnotes: FootnotePlacement,
) -> Pagination {
	let flat = snapshot.flattened();
	let snapshot = &flat;
	let content = geometry.text_px();
	let prepared: Vec<Prepared> = snapshot
		.blocks
		.iter()
		.enumerate()
		.map(|(index, placed)| {
			prepare(document.blocks().get(index), &placed.layout, content)
		})
		.collect();
	let plan = match footnotes {
		FootnotePlacement::Endnotes => BodyPlan::endnotes(prepared.len()),
		FootnotePlacement::PageBottom => {
			footnotes::plan_body(document, snapshot, &prepared)
		}
	};
	let mut flow =
		PageFlow::new(snapshot, &prepared, content.1, footnotes, plan);
	for position in 0..flow.plan.body_indices.len() {
		let block = flow.plan.body_indices[position];
		paginate_block(block, &prepared, &mut flow);
	}
	if !flow.current.is_empty() || flow.pages.is_empty() {
		flow.close_page();
	}
	while footnotes == FootnotePlacement::PageBottom && !flow.pending.is_empty()
	{
		flow.close_page();
	}
	let mut pages = std::mem::take(&mut flow.pages);
	let mut footnote_pages = std::mem::take(&mut flow.footnote_pages);
	mark_fragment_edges(&mut pages, &prepared);
	for page in &mut footnote_pages {
		for item in page {
			let count = prepared[item.block].bands.len();
			item.first = item.bands.start == 0;
			item.last = item.bands.end == count;
		}
	}
	let (mut anchors, mut targets) =
		collect_anchors(snapshot, &prepared, &pages);
	for (key, value) in std::mem::take(&mut flow.extra_anchors) {
		anchors.entry(key).or_insert(value);
	}
	for (key, value) in std::mem::take(&mut flow.extra_targets) {
		targets.entry(key).or_insert(value);
	}
	Pagination {
		pages,
		anchors,
		targets,
		footnotes: footnote_pages,
		footnote_targets: std::mem::take(&mut flow.footnote_targets),
	}
}

fn mark_fragment_edges(pages: &mut [Vec<PageItem>], prepared: &[Prepared]) {
	for page in pages {
		for item in page {
			if item.repeat_header {
				continue;
			}
			let count = prepared[item.block].bands.len();
			item.first = item.bands.start == 0;
			item.last = item.bands.end == count;
		}
	}
}

/// An anchor's page and page-local y.
type AnchorPages = HashMap<markview_document::AnchorId, (usize, f32)>;

/// Maps every heading anchor to the page and page-local y a link reaches.
fn collect_anchors(
	snapshot: &LayoutSnapshot,
	prepared: &[Prepared],
	pages: &[Vec<PageItem>],
) -> (HashMap<String, (usize, f32)>, AnchorPages) {
	let mut out = HashMap::new();
	let mut targets = HashMap::new();
	for (index, placed) in snapshot.blocks.iter().enumerate() {
		for anchor in &placed.layout.anchors {
			// An anchor sits at its container's top edge, which can be above
			// the first drawn line when the heading's own padding is above it;
			// such an anchor belongs to the band that follows it.
			let band = prepared[index]
				.bands
				.iter()
				.position(|band| band.bottom > anchor.y)
				.unwrap_or_else(|| {
					prepared[index].bands.len().saturating_sub(1)
				});
			if prepared[index].bands.is_empty() {
				let items = || {
					pages.iter().enumerate().flat_map(|(page, items)| {
						items.iter().map(move |item| (page, item))
					})
				};
				let target = items()
					.find(|(_, item)| item.block > index)
					.map(|(page, item)| (page, item.y))
					.or_else(|| {
						items().last().map(|(page, item)| {
							(
								page,
								item.y + (item.bottom - item.top) * item.scale,
							)
						})
					});
				if let Some(target) = target {
					record_anchor(&mut out, &mut targets, anchor, target);
				}
				continue;
			}
			for (page, items) in pages.iter().enumerate() {
				let Some(item) = items.iter().find(|item| {
					item.block == index
						&& !item.repeat_header
						&& item.bands.contains(&band)
				}) else {
					continue;
				};
				let y = item.y
					+ (prepared[index].bands[band].top
						- prepared[index].bands[item.bands.start].top)
						* item.scale;
				record_anchor(&mut out, &mut targets, anchor, (page, y));
				break;
			}
		}
	}
	(out, targets)
}

fn record_anchor(
	anchors: &mut HashMap<String, (usize, f32)>,
	targets: &mut HashMap<markview_document::AnchorId, (usize, f32)>,
	anchor: &crate::scene::HeadingAnchor,
	target: (usize, f32),
) {
	if let markview_document::AnchorId::Fragment(fragment) = &anchor.anchor {
		anchors.entry(fragment.clone()).or_insert(target);
	}
	targets.entry(anchor.anchor.clone()).or_insert(target);
}

/// Re-exported so the painter and the stylesheet validator agree on what a
/// page-furniture slot may say.
pub use furniture::{
	Furniture, FurnitureText, SlotSegment, expand_template, page_furniture,
	template_is_valid,
};
