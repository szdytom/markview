//! Page-bottom footnote placement for the PDF paginator.
//!
//! The body shares the normal paginator and table row planner. Cited
//! definitions leave the document tail and are placed into the bottom area of
//! the page carrying each reference; a note taller than the remaining page
//! space continues on following pages without changing body text.

use super::*;
use crate::document::{AnchorId, BlockKind, FootnoteId};
use std::collections::{HashMap, HashSet, VecDeque};

/// Space between the body and the page's footnote area, in layout pixels.
const FOOTNOTE_GAP: f32 = 12.0;
/// The largest share of a page a continuing footnote may reserve from body.
const CONTINUATION_RESERVE_SHARE: f32 = 0.5;

fn fragment_height(
	prepared: &Prepared,
	start: usize,
	end: usize,
) -> (f32, f32, f32) {
	let lead = if start == 0 {
		prepared.lead * prepared.scale
	} else {
		0.0
	};
	let span = (prepared.bands[end - 1].bottom - prepared.bands[start].top)
		* prepared.scale;
	let trail = if end == prepared.bands.len() {
		prepared.trail * prepared.scale
	} else {
		0.0
	};
	(lead, span, trail)
}

fn remaining_height(cursor: &NoteCursor, prepared: &[Prepared]) -> f32 {
	let note = &prepared[cursor.block];
	if cursor.next_band >= note.bands.len() {
		return 0.0;
	}
	let (lead, span, trail) =
		fragment_height(note, cursor.next_band, note.bands.len());
	lead + span + trail
}

fn record_footnote_anchors(
	snapshot: &LayoutSnapshot,
	prepared: &[Prepared],
	placed: &PageItem,
	page: usize,
	anchors: &mut HashMap<String, (usize, f32)>,
	targets: &mut HashMap<AnchorId, (usize, f32)>,
	footnote_targets: &mut HashMap<AnchorId, Vec<(usize, f32)>>,
) {
	let layout = &snapshot.blocks[placed.block].layout;
	for anchor in &layout.anchors {
		if placed.repeat_header
			&& !matches!(anchor.anchor, AnchorId::FootnoteReference { .. })
		{
			continue;
		}
		let note = &prepared[placed.block];
		let band = note_band(note, anchor.y);
		if !placed.bands.contains(&band) {
			continue;
		}
		let y = placed.y
			+ (note.bands[band].top - note.bands[placed.bands.start].top)
				* note.scale;
		match &anchor.anchor {
			AnchorId::FootnoteDefinition(_)
			| AnchorId::FootnoteReference { .. } => {
				footnote_targets
					.entry(anchor.anchor.clone())
					.or_default()
					.push((page, y));
				targets.entry(anchor.anchor.clone()).or_insert((page, y));
			}
			AnchorId::Fragment(fragment) => {
				anchors.entry(fragment.clone()).or_insert((page, y));
				targets.entry(anchor.anchor.clone()).or_insert((page, y));
			}
		}
	}
}

fn note_band(prepared: &Prepared, y: f32) -> usize {
	prepared
		.bands
		.iter()
		.position(|band| band.bottom > y)
		.unwrap_or_else(|| prepared.bands.len().saturating_sub(1))
}

/// Splits a page-bottom document into its body blocks and the notes cited by
/// their bands. Unreferenced definitions stay in the body so no content is
/// dropped.
pub(super) fn plan_body(
	document: &Document,
	snapshot: &LayoutSnapshot,
	prepared: &[Prepared],
) -> BodyPlan {
	let mut footnote_block = HashMap::<FootnoteId, usize>::new();
	for (index, block) in document.blocks().iter().enumerate() {
		if let BlockKind::Footnote { id, .. } = block.kind() {
			footnote_block.insert(id.clone(), index);
		}
	}
	let footnote_indices: HashSet<usize> =
		footnote_block.values().copied().collect();
	let mut band_refs: Vec<Vec<Vec<usize>>> =
		(0..prepared.len()).map(|_| Vec::new()).collect();
	let mut referenced = HashSet::new();
	for (index, placed) in snapshot.blocks.iter().enumerate() {
		if footnote_indices.contains(&index) || prepared[index].bands.is_empty()
		{
			continue;
		}
		band_refs[index] = vec![Vec::new(); prepared[index].bands.len()];
		for anchor in &placed.layout.anchors {
			let AnchorId::FootnoteReference { definition, .. } = &anchor.anchor
			else {
				continue;
			};
			let Some(&note) = footnote_block.get(definition) else {
				continue;
			};
			if prepared[note].bands.is_empty() {
				continue;
			}
			let band = note_band(&prepared[index], anchor.y);
			band_refs[index][band].push(note);
			referenced.insert(note);
		}
	}
	if referenced.is_empty() {
		return BodyPlan::endnotes(prepared.len());
	}
	let body_indices: Vec<usize> = (0..prepared.len())
		.filter(|index| !referenced.contains(index))
		.collect();
	let mut next_body = vec![None; prepared.len()];
	for pair in body_indices.windows(2) {
		next_body[pair[0]] = Some(pair[1]);
	}
	BodyPlan {
		band_refs,
		body_indices,
		next_body,
	}
}

/// Consume the longest prefix that fits. On a note-only page, advance even
/// when a single band is taller than the entire text area.
fn place_page_footnotes(
	prepared: &[Prepared],
	queue: &mut VecDeque<NoteCursor>,
	has_body: bool,
	available: f32,
	content_height: f32,
) -> Vec<PageItem> {
	let mut used = 0.;
	let mut items = Vec::new();
	while let Some(cursor) = queue.front_mut() {
		let note = &prepared[cursor.block];
		let start = cursor.next_band;
		let mut end = start;
		while end < note.bands.len() {
			let (lead, span, trail) = fragment_height(note, start, end + 1);
			if used + lead + span + trail > available + 0.05
				&& (has_body || !items.is_empty() || end > start)
			{
				break;
			}
			end += 1;
		}
		if end == start {
			break;
		}
		let (lead, span, trail) = fragment_height(note, start, end);
		items.push(PageItem {
			block: cursor.block,
			bands: start..end,
			scale: note.scale,
			y: used + lead,
			top: note.bands[start].top,
			bottom: note.bands[end - 1].bottom,
			first: start == 0,
			last: end == note.bands.len(),
			repeat_header: false,
			carry_top: false,
		});
		used += lead + span + trail;
		if end < note.bands.len() {
			cursor.next_band = end;
			break;
		}
		queue.pop_front();
	}
	if has_body {
		for item in &mut items {
			item.y += content_height - used;
		}
	}
	items
}

impl PageFlow<'_> {
	/// Space the current page must keep free for its pending and newly cited
	/// footnotes. With no footnotes this is exactly zero, leaving ordinary
	/// pagination and table breaks untouched.
	pub(super) fn reserved_bottom(&self, candidate: &[usize]) -> f32 {
		let mut fresh = self.refs.clone();
		for &note in candidate {
			if !self.pending.iter().any(|cursor| cursor.block == note)
				&& !fresh.contains(&note)
			{
				fresh.push(note);
			}
		}
		if self.pending.is_empty() && fresh.is_empty() {
			return 0.0;
		}
		let continuing: f32 = self
			.pending
			.iter()
			.map(|cursor| remaining_height(cursor, self.prepared))
			.sum();
		let pending_reserve =
			continuing.min(self.content * CONTINUATION_RESERVE_SHARE);
		let new_reserve: f32 = fresh
			.iter()
			.map(|&block| {
				remaining_height(
					&NoteCursor {
						block,
						next_band: 0,
					},
					self.prepared,
				)
			})
			.sum();
		pending_reserve + new_reserve + FOOTNOTE_GAP
	}

	/// Finalizes the current page's notes, advances continuation cursors and
	/// records every placed definition destination.
	pub(super) fn place_footnotes_page(
		&mut self,
		page_index: usize,
		body: &[PageItem],
	) -> Vec<PageItem> {
		let has_body = !body.is_empty();
		let queue = &mut self.pending;
		for note in std::mem::take(&mut self.refs) {
			if !queue.iter().any(|cursor| cursor.block == note) {
				queue.push_back(NoteCursor {
					block: note,
					next_band: 0,
				});
			}
		}
		let gap = if has_body && !queue.is_empty() {
			FOOTNOTE_GAP
		} else {
			0.0
		};
		// Inter-block spacing after the last row is not printed material.
		let bottom = body
			.last()
			.map_or(0., |item| item.y + (item.bottom - item.top) * item.scale);
		let available = (self.content - bottom - gap).max(0.);
		let items = place_page_footnotes(
			self.prepared,
			queue,
			has_body,
			available,
			self.content,
		);
		for placed in items.iter().chain(
			body.iter()
				.filter(|item| item.repeat_header && !items.is_empty()),
		) {
			record_footnote_anchors(
				self.snapshot,
				self.prepared,
				placed,
				page_index,
				&mut self.extra_anchors,
				&mut self.extra_targets,
				&mut self.footnote_targets,
			);
		}
		items
	}
}
