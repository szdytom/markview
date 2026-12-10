//! Document hit testing and hover, independent of a host's chrome.
#[cfg(test)]
pub(crate) mod proptests;

use crate::Point;
use markview_layout::{
	layout::LayoutSnapshot,
	scene::{
		ImagePlacement, LinkId, LinkRef, LinkTarget, Rect, Scrollbar,
		ScrollbarMetrics, Viewport,
	},
	text::SemanticPosition,
};
use std::collections::HashMap;

pub type Horizontal = HashMap<(usize, usize), f32>;

/// The document geometry currently displayed by a host.
#[derive(Clone, Copy)]
pub struct DocumentInteraction<'a> {
	pub snapshot: &'a LayoutSnapshot,
	pub viewport: Viewport,
	pub horizontal: &'a Horizontal,
	pub revision: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cursor {
	#[default]
	Default,
	Text,
	Pointer,
}
impl Cursor {
	pub fn css(self) -> &'static str {
		match self {
			Self::Default => "default",
			Self::Text => "text",
			Self::Pointer => "pointer",
		}
	}
}

/// One link occurrence under the pointer, owned so the host can keep it
/// across frames.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoveredLink {
	pub url: String,
	pub target: LinkTarget,
	/// The identity of the owning block.
	pub block: markview_layout::document::BlockId,
	pub id: LinkId,
}

impl HoveredLink {
	/// The borrowed view the renderer uses for this occurrence.
	pub fn link_ref(&self) -> LinkRef<'_> {
		LinkRef {
			url: &self.url,
			target: &self.target,
			block: self.block,
			id: self.id,
		}
	}
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hover {
	pub link: Option<HoveredLink>,
	pub image_title: Option<String>,
	pub cursor: Cursor,
}
impl DocumentInteraction<'_> {
	pub fn contains(&self, point: Point) -> bool {
		self.viewport.clip().contains(point.x, point.y)
	}
	pub fn position(&self, point: Point) -> Option<SemanticPosition> {
		let (x, y) = self.viewport.document_point(point.x, point.y);
		self.snapshot
			.hit_test_text(x, y, self.horizontal, self.revision)
	}
	pub fn contains_text(&self, point: Point) -> bool {
		if !self.contains(point) {
			return false;
		}
		let (x, y) = self.viewport.document_point(point.x, point.y);
		self.snapshot.contains_text(x, y, self.horizontal)
	}
	pub fn link(&self, point: Point) -> Option<&str> {
		self.link_ref(point).map(|link| link.url)
	}
	/// The whole link under `point`, including the occurrence identity.
	pub fn link_ref(&self, point: Point) -> Option<LinkRef<'_>> {
		if !self.contains(point) {
			return None;
		}
		let (x, y) = self.viewport.document_point(point.x, point.y);
		self.snapshot.link_ref_at(x, y, self.horizontal)
	}
	/// The visible link fragment under `point`, in window coordinates.
	pub fn link_rect(&self, point: Point) -> Option<Rect> {
		let reference = self.link_ref(point)?;
		let (x, y) = self.viewport.document_point(point.x, point.y);
		let (bi, block) = self
			.snapshot
			.blocks
			.iter()
			.enumerate()
			.find(|(_, b)| b.id == reference.block)?;
		block.links().find_map(|(link, mut rect)| {
			if link.id != reference.id {
				return None;
			}
			let (offset, clip) =
				block.command_view(link.commands.start, bi, self.horizontal);
			rect.x -= offset;
			if let Some(clip) = clip {
				rect = rect.intersect(clip)?;
			}
			if !rect.contains(x, y - block.y) {
				return None;
			}
			rect.y += block.y;
			self.viewport
				.window_rect(rect)
				.intersect(self.viewport.clip())
		})
	}
	pub fn image(&self, point: Point) -> Option<(&str, ImagePlacement, &str)> {
		if !self.contains(point) {
			return None;
		}
		let (x, y) = self.viewport.document_point(point.x, point.y);
		self.snapshot
			.image_at(x, y, self.horizontal)
			.filter(|(src, _, _, _)| !src.is_empty())
			.map(|(src, _, placement, title)| (src, placement, title))
	}
	pub fn overflow_bar(
		&self,
		block: usize,
		overflow: usize,
		metrics: ScrollbarMetrics,
	) -> Option<Scrollbar> {
		self.snapshot.blocks.get(block)?.overflow_scrollbar(
			overflow,
			self.viewport,
			self.horizontal
				.get(&(block, overflow))
				.copied()
				.unwrap_or(0.0),
			metrics,
			true,
		)
	}
	pub fn overflow_bar_at(
		&self,
		point: Point,
		metrics: ScrollbarMetrics,
	) -> Option<(usize, usize, Scrollbar)> {
		let clip = self.viewport.clip();
		if !clip.contains(point.x, point.y) || point.y >= clip.y + clip.h {
			return None;
		}
		let (_, y) = self.viewport.document_point(point.x, point.y);
		let blocks = &self.snapshot.blocks;
		let start =
			blocks.partition_point(|placed| placed.y + placed.height() < y);
		let end = blocks.partition_point(|placed| placed.y <= y);
		for (block, placed) in
			blocks[..end].iter().enumerate().skip(start).rev()
		{
			for overflow in (0..placed.layout.overflow.len()).rev() {
				if let Some(bar) = self.overflow_bar(block, overflow, metrics)
					&& bar
						.track
						.intersect(clip)
						.is_some_and(|track| track.contains(point.x, point.y))
				{
					return Some((block, overflow, bar));
				}
			}
		}
		None
	}
	pub fn overflow_at(&self, point: Point) -> Option<(usize, usize)> {
		if !self.contains(point) {
			return None;
		}
		let (x, y) = self.viewport.document_point(point.x, point.y);
		self.snapshot.blocks.iter().enumerate().find_map(|(bi, b)| {
			b.layout
				.overflow
				.iter()
				.enumerate()
				.find(|(oi, _)| {
					b.overflow_rect(*oi).is_some_and(|r| r.contains(x, y - b.y))
				})
				.map(|(oi, _)| oi)
				.map(|oi| (bi, oi))
		})
	}
	pub fn overflow_pan_target(
		&self,
		point: Point,
		metrics: ScrollbarMetrics,
	) -> Option<(usize, usize)> {
		self.overflow_bar_at(point, metrics)
			.map(|(block, overflow, _)| (block, overflow))
			.or_else(|| self.overflow_at(point))
	}
	/// Resolves document cursor priority for the actions this host supports.
	pub fn cursor(
		&self,
		point: Point,
		links_clickable: bool,
		images_clickable: bool,
	) -> Cursor {
		if (links_clickable && self.link(point).is_some())
			|| (images_clickable && self.image(point).is_some())
		{
			Cursor::Pointer
		} else if self.contains_text(point) {
			Cursor::Text
		} else {
			Cursor::Default
		}
	}

	pub fn hover(
		&self,
		point: Point,
		holding: bool,
		images_clickable: bool,
	) -> Hover {
		if holding {
			return Hover {
				cursor: if self.contains_text(point) {
					Cursor::Text
				} else {
					Cursor::Default
				},
				..Hover::default()
			};
		}
		let link = self.link_ref(point).map(|link| HoveredLink {
			url: link.url.to_owned(),
			target: link.target.clone(),
			block: link.block,
			id: link.id,
		});
		let image = self.image(point);
		let cursor = if link.is_some() || (images_clickable && image.is_some())
		{
			Cursor::Pointer
		} else if self.contains_text(point) {
			Cursor::Text
		} else {
			Cursor::Default
		};
		Hover {
			link,
			image_title: image
				.map(|(_, _, title)| title)
				.filter(|title| !title.is_empty())
				.map(str::to_owned),
			cursor,
		}
	}
}

/// Pans one overflowing block and reports whether a block consumed the input.
pub fn horizontal_by(
	snapshot: &LayoutSnapshot,
	viewport: Viewport,
	horizontal: &mut Horizontal,
	point: Point,
	delta: f32,
) -> bool {
	let context = DocumentInteraction {
		snapshot,
		viewport,
		horizontal,
		revision: 0,
	};
	let Some((block, overflow)) = context.overflow_at(point) else {
		return false;
	};
	let item = &snapshot.blocks[block].layout.overflow[overflow];
	let offset = horizontal.entry((block, overflow)).or_default();
	*offset = (*offset + delta)
		.clamp(0.0, (item.content_width - item.rect.w).max(0.0));
	true
}
