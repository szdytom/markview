//! Page rendering: layout draws in, PDF content streams out.
//!
//! The painter is a projection of the settled layout. It never re-measures
//! text: every glyph, rule, box and image arrives with its final geometry, in
//! layout pixels measured down from the block's top-left corner. A `Frame`
//! maps one page fragment of one block into page points.
#[cfg(test)]
mod proptests;

use crate::{
	Export,
	image::Images,
	link,
	text::{self, Fonts, RunGlyph},
};
use anyhow::{Context, Result};
use krilla::{
	Document,
	color::rgb,
	geom::{Path, PathBuilder, Point, Rect, Size, Transform},
	metadata::Metadata,
	num::NormalizedF32,
	page::PageSettings,
	paint::{Fill, FillRule, LineCap, LineJoin, Paint as KrillaPaint, Stroke},
	surface::Surface,
	text::{Font, GlyphId, KrillaGlyph},
};
use markview_layout::{
	layout::{BlockLayout, Draw, LayoutSnapshot, Paint, PlacedBlock},
	math::{MathBox, katex_glyph},
	paginate::{
		FurnitureText, PT_PER_PX, PageGeometry, PageItem, Pagination,
		page_furniture,
	},
	scene::Rect as LocalRect,
	shaping::TextShaper,
	style::{ColorField, Condition, Stylesheet, TextAppearance},
};
use parley::FontData;
use ratex_types::{Color as MathColor, DisplayItem, PathCommand};
use std::{collections::HashMap, ops::Range, sync::Arc};

/// Quarter-circle handle length for a rounded rectangle.
const KAPPA: f32 = 0.552_284_8;

/// Where one block fragment is drawn on the page.
#[derive(Clone, Copy)]
pub struct Frame {
	/// Page-point x of the block's content origin.
	origin_x: f32,
	/// Page-point y of the fragment's first band top.
	origin_y: f32,
	/// Block-local y of the fragment's first band top.
	top: f32,
	scale: f32,
}
impl Frame {
	fn x(&self, x: f32) -> f32 {
		self.origin_x + x * self.scale * PT_PER_PX
	}
	fn y(&self, y: f32) -> f32 {
		self.origin_y + (y - self.top) * self.scale * PT_PER_PX
	}
	fn size(&self, size: f32) -> f32 {
		self.scale * PT_PER_PX * size
	}
	/// A path vertex of a formula item, in page points: the item's own origin
	/// inside the formula box, then the vertex in em units. Dropping `origin`
	/// would draw radicals and large delimiters at the column's left edge.
	fn math_point(
		&self,
		origin: (f32, f32),
		size: f32,
		vertex: (f64, f64),
	) -> (f32, f32) {
		(
			self.x(origin.0 + vertex.0 as f32 * size),
			self.y(origin.1 + vertex.1 as f32 * size),
		)
	}

	/// A block-local rectangle in page points, or `None` when it is empty.
	fn rect(&self, rect: LocalRect) -> Option<Rect> {
		Rect::from_xywh(
			self.x(rect.x),
			self.y(rect.y),
			self.size(rect.w),
			self.size(rect.h),
		)
	}
}

/// A KaTeX math face: the same bytes swash maps character codes with, and the
/// krilla font they are embedded through.
#[derive(Clone)]
struct MathFont {
	data: FontData,
	font: Font,
}

/// Formula glyphs that share a face, a size, a colour and a baseline, collected
/// so they leave as one text object instead of one per glyph. A formula is the
/// densest text a document holds, and a text object per glyph was the largest
/// remaining cost of an export.
#[derive(Default)]
struct MathRun {
	name: String,
	font: Option<MathFont>,
	size: f32,
	color: rgb::Color,
	alpha: f32,
	baseline: f32,
	glyphs: Vec<(u32, Point)>,
}

impl MathRun {
	/// Appends a glyph when it can share the run, and reports whether it did.
	fn push(
		&mut self,
		name: &str,
		size: f32,
		color: rgb::Color,
		alpha: f32,
		id: u32,
		point: Point,
	) -> bool {
		if self.glyphs.is_empty() {
			return false;
		}
		let ordered =
			self.glyphs.last().is_none_or(|(_, last)| point.x >= last.x);
		let fits = self.name == name
			&& self.size == size
			&& self.color == color
			&& self.alpha == alpha
			&& self.baseline == point.y
			&& ordered;
		if fits {
			self.glyphs.push((id, point));
		}
		fits
	}
}

struct Painter<'a> {
	outline: &'a [markview_layout::document::OutlineEntry],
	stylesheet: &'a Stylesheet,
	snapshot: &'a LayoutSnapshot,
	images: Images<'a>,
	image_error: Option<anyhow::Error>,
	geometry: &'a PageGeometry,
	pagination: &'a Pagination,
	fonts: &'a mut Fonts,
	math_fonts: &'a mut HashMap<String, MathFont>,
	shaper: &'a mut TextShaper,
	/// Body text size in points, which page furniture sizes against.
	body_pt: f32,
	links: bool,
	/// The document title, which `{title}` names in page furniture.
	title: Option<String>,
	path: String,
}

/// One export's worth of drawing state that outlives it.
///
/// A process that exports once pays for resolving the shaper's faces and for
/// embedding every face it draws; a watch session exports the same document
/// over and over, so it keeps that work here instead. The stylesheet the
/// caches were built against is kept as well, and a changed one rebuilds them,
/// so a new theme can never draw through the old faces.
#[derive(Default)]
pub struct Renderer {
	fonts: Fonts,
	math_fonts: HashMap<String, MathFont>,
	shaper: TextShaper,
	stylesheet: Option<Arc<Stylesheet>>,
}

impl Renderer {
	pub fn export(&mut self, input: &Export<'_>) -> Result<Vec<u8>> {
		self.shaper.set_fonts(&input.fonts);
		if self.stylesheet.as_deref() != Some(input.stylesheet) {
			let stylesheet = Arc::new(input.stylesheet.clone());
			self.shaper.set_stylesheet(stylesheet.clone());
			self.stylesheet = Some(stylesheet);
		}
		let mut document = Document::new();
		document.set_metadata(information(&input.metadata));
		if let Some(outline) = crate::outline::build(
			input.outline,
			input.pagination,
			input.geometry,
		) {
			document.set_outline(outline);
		}
		let snapshot = input.snapshot.flattened();
		let mut painter = Painter {
			outline: input.outline,
			stylesheet: input.stylesheet,
			snapshot: &snapshot,
			images: Images::new(input.images, input.prepared_images),
			image_error: None,
			geometry: input.geometry,
			pagination: input.pagination,
			fonts: &mut self.fonts,
			math_fonts: &mut self.math_fonts,
			shaper: &mut self.shaper,
			body_pt: input.body_size_px * PT_PER_PX,
			links: input.links,
			title: input.metadata.title.clone(),
			path: input.path.clone(),
		};
		for (index, items) in input.pagination.pages.iter().enumerate() {
			let size = Size::from_wh(
				input.geometry.width_pt,
				input.geometry.height_pt,
			)
			.context("page size")?;
			let mut page = document.start_page_with(PageSettings::new(size));
			let footnotes = input
				.pagination
				.footnotes
				.get(index)
				.map_or(&[][..], Vec::as_slice);
			{
				let mut surface = page.surface();
				painter.page(&mut surface, index, items, footnotes);
			}
			if painter.links {
				for item in items.iter().chain(footnotes) {
					for annotation in painter.annotations(item, index) {
						page.add_annotation(annotation);
					}
				}
			}
		}
		if let Some(error) = painter.image_error {
			return Err(error);
		}
		document
			.finish()
			.map_err(|error| anyhow::anyhow!("PDF: {error}"))
	}
}

impl Painter<'_> {
	fn decorated_box(
		&self,
		surface: &mut Surface<'_>,
		rect: Rect,
		corners: [f32; 4],
		edges: [f32; 4],
		chain: u128,
		condition: Condition,
	) {
		let corners = markview_layout::scene::fit_corners(
			LocalRect {
				x: 0.0,
				y: 0.0,
				w: rect.width(),
				h: rect.height(),
			},
			corners,
		);
		let mut builder = PathBuilder::new();
		rounded_contour(&mut builder, rect, corners);
		let background =
			Paint::Scoped(chain, condition, ColorField::Background);
		if !self.invisible(background) {
			surface.set_fill(Some(self.fill(background)));
			let mut background_path = PathBuilder::new();
			rounded_contour(&mut background_path, rect, corners);
			if let Some(path) = background_path.finish() {
				surface.draw_path(&path);
			}
		}
		if edges == [0.0; 4] {
			return;
		}
		let [t, r, b, l] = markview_layout::scene::fit_edges(
			LocalRect {
				x: 0.0,
				y: 0.0,
				w: rect.width(),
				h: rect.height(),
			},
			edges,
		);
		// Straight edges avoid coincident contours, which PDF viewers can antialias into hairlines.
		if [
			(t, corners[0].max(corners[1])),
			(r, corners[1].max(corners[2])),
			(b, corners[2].max(corners[3])),
			(l, corners[3].max(corners[0])),
		]
		.iter()
		.all(|(w, r)| *w == 0.0 || *r == 0.0)
		{
			let paint =
				Paint::Scoped(chain, condition, ColorField::BorderColor);
			for (x, y, w, h) in [
				(rect.left(), rect.top(), rect.width(), t.min(rect.height())),
				(
					rect.left(),
					rect.bottom() - b,
					rect.width(),
					b.min(rect.height()),
				),
				(
					rect.left(),
					rect.top() + t,
					l.min(rect.width()),
					rect.height() - t - b,
				),
				(
					rect.right() - r,
					rect.top() + t,
					r.min(rect.width()),
					rect.height() - t - b,
				),
			] {
				if let Some(edge) = Rect::from_xywh(x, y, w, h) {
					self.solid(surface, edge, paint);
				}
			}
			return;
		}
		if let Some(inner) = Rect::from_xywh(
			rect.left() + l,
			rect.top() + t,
			rect.width() - l - r,
			rect.height() - t - b,
		) {
			let inner_corners = [
				(corners[0] - t.max(l)).max(0.0),
				(corners[1] - t.max(r)).max(0.0),
				(corners[2] - b.max(r)).max(0.0),
				(corners[3] - b.max(l)).max(0.0),
			];
			rounded_contour(&mut builder, inner, inner_corners);
		}
		let paint = Paint::Scoped(chain, condition, ColorField::BorderColor);
		if !self.invisible(paint) {
			let mut fill = self.fill(paint);
			fill.rule = FillRule::EvenOdd;
			surface.set_fill(Some(fill));
			if let Some(path) = builder.finish() {
				surface.draw_path(&path);
			}
		}
	}

	fn fill(&self, paint: Paint) -> Fill {
		let (color, alpha) = self.color(paint);
		Fill {
			paint: KrillaPaint::from(color),
			opacity: NormalizedF32::new(alpha).unwrap_or(NormalizedF32::ONE),
			rule: FillRule::NonZero,
		}
	}

	fn color(&self, paint: Paint) -> (rgb::Color, f32) {
		let [r, g, b, a] = self.stylesheet.paint(paint);
		let channel =
			|value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
		(
			rgb::Color::new(channel(r), channel(g), channel(b)),
			a.clamp(0.0, 1.0),
		)
	}

	/// Whether a paint resolves to a fully transparent fill.
	///
	/// The layout gives every styled inline run a background, and a run whose
	/// condition defines none resolves to a transparent colour: the paint is how
	/// a container background is stopped from reaching an inline run. Drawing it
	/// costs a page-space rectangle and its PDF operators per cluster, and shows
	/// nothing, so the export skips it.
	fn invisible(&self, paint: Paint) -> bool {
		self.stylesheet.paint(paint)[3] == 0.0
	}

	fn solid(&self, surface: &mut Surface<'_>, rect: Rect, paint: Paint) {
		if self.invisible(paint) {
			return;
		}
		if let Some(path) = rect_path(rect) {
			surface.set_fill(Some(self.fill(paint)));
			surface.draw_path(&path);
		}
	}

	fn solid_color(
		&self,
		surface: &mut Surface<'_>,
		rect: Rect,
		color: rgb::Color,
		alpha: f32,
	) {
		if alpha <= 0.0 {
			return;
		}
		if let Some(path) = rect_path(rect) {
			surface.set_fill(Some(Fill {
				paint: KrillaPaint::from(color),
				opacity: NormalizedF32::new(alpha)
					.unwrap_or(NormalizedF32::ONE),
				rule: FillRule::NonZero,
			}));
			surface.draw_path(&path);
		}
	}

	fn page(
		&mut self,
		surface: &mut Surface<'_>,
		index: usize,
		items: &[PageItem],
		footnotes: &[PageItem],
	) {
		let [left, top, width, height] = self.geometry.text_pt();
		// The sheet first, then everything clipped to the text area, so a wide
		// table or an unbreakable token cannot leak into the margins.
		self.solid(
			surface,
			Rect::from_xywh(
				0.0,
				0.0,
				self.geometry.width_pt,
				self.geometry.height_pt,
			)
			.unwrap_or_else(fallback_rect),
			Paint::Styled(Condition::Page, ColorField::Background),
		);
		for (bottom, edge) in [
			(false, &self.stylesheet.page().header),
			(true, &self.stylesheet.page().footer),
		] {
			let Some((height, color)) = edge.rule(self.geometry.height_pt)
			else {
				continue;
			};
			let y = if bottom {
				self.geometry.height_pt - height
			} else {
				0.0
			};
			self.solid(
				surface,
				Rect::from_xywh(0.0, y, self.geometry.width_pt, height)
					.unwrap(),
				Paint::Color(color),
			);
		}
		surface.push_clip_path(
			&rect_path(
				Rect::from_xywh(left, top, width, height)
					.unwrap_or_else(fallback_rect),
			)
			.expect("text area path"),
			&FillRule::NonZero,
		);
		for item in items {
			self.item(surface, item);
		}
		for item in footnotes {
			self.item(surface, item);
		}
		surface.pop();
		self.furniture(surface, index);
	}

	fn furniture(&mut self, surface: &mut Surface<'_>, index: usize) {
		let text = FurnitureText {
			title: self.title.as_deref().unwrap_or_default(),
			path: &self.path,
		};
		let pieces = page_furniture(
			self.stylesheet,
			self.shaper,
			self.geometry,
			self.body_pt,
			index + 1,
			self.pagination.pages.len(),
			&text,
		);
		for piece in &pieces {
			// The ranges belong to the glyph draws in order; the other draws
			// are backgrounds and rules and carry none.
			let mut ranges = piece.ranges.iter();
			let mut index = 0;
			let draws = &piece.draws;
			while index < draws.len() {
				match &draws[index] {
					Draw::Glyph(first) => {
						let mut end = index + 1;
						while end < draws.len() {
							let Draw::Glyph(next) = &draws[end] else {
								break;
							};
							if !text::same_face(first, next) {
								break;
							}
							end += 1;
						}
						let run: Vec<RunGlyph> = draws[index..end]
							.iter()
							.filter_map(|draw| match draw {
								Draw::Glyph(glyph) => Some(RunGlyph {
									id: glyph.id,
									x: glyph.x,
									y: glyph.y,
									range: ranges
										.next()
										.cloned()
										.unwrap_or(0..0),
									synthetic_italic: glyph.synthetic_italic,
									synthetic_bold: glyph.synthetic_bold,
								}),
								_ => None,
							})
							.collect();
						surface.set_fill(Some(self.fill(first.paint)));
						text::emit(
							surface,
							self.fonts,
							&first.font,
							&first.coords,
							first.size,
							&piece.text,
							&run,
						);
						index = end;
					}
					Draw::Rect(rect, paint) => {
						if let Some(rect) =
							Rect::from_xywh(rect.x, rect.y, rect.w, rect.h)
						{
							self.solid(surface, rect, *paint);
						}
						index += 1;
					}
					_ => index += 1,
				}
			}
		}
	}

	fn frame(&self, item: &PageItem) -> Frame {
		let [left, top, _, _] = self.geometry.text_pt();
		Frame {
			origin_x: left,
			origin_y: top + item.y * PT_PER_PX,
			top: item.top,
			scale: item.scale,
		}
	}

	fn item(&mut self, surface: &mut Surface<'_>, item: &PageItem) {
		let frame = self.frame(item);
		let layout = &self.snapshot.blocks[item.block].layout;
		let clusters = cluster_map(layout);
		let draws = &layout.draws;
		let mut index = 0;
		while index < draws.len() {
			match &draws.at(index) {
				Draw::Glyph(_) => {
					index = self.text_run(
						surface, layout, &clusters, index, frame, item,
					);
				}
				_ => {
					self.draw(
						surface,
						&draws.at(index),
						frame,
						item,
						Some(&clusters[index]),
					);
					index += 1;
				}
			}
		}
		self.table_fragment_borders(surface, layout, frame, item);
	}

	/// Paints the theme-defined top and bottom rules of a table fragment
	/// whose own cells do not already draw that boundary.
	fn table_fragment_borders(
		&self,
		surface: &mut Surface<'_>,
		layout: &BlockLayout,
		frame: Frame,
		item: &PageItem,
	) {
		if item.repeat_header || layout.table_rows.is_empty() {
			return;
		}
		let first = layout.table_rows[0];
		let last = *layout.table_rows.last().unwrap();
		if item.carry_top
			&& item.top >= first.top - 0.5
			&& item.top <= last.bottom + 0.5
		{
			for edge in table_edge_segments(layout, item, true) {
				self.table_edge_segment(surface, frame, item, &edge);
			}
		}
		if item.bottom >= first.top - 0.5 && item.bottom <= last.bottom + 0.5 {
			for edge in table_edge_segments(layout, item, false) {
				self.table_edge_segment(surface, frame, item, &edge);
			}
		}
	}

	fn table_edge_segment(
		&self,
		surface: &mut Surface<'_>,
		frame: Frame,
		item: &PageItem,
		edge: &TableBorderSegment,
	) {
		let bottom = if edge.top { item.top } else { item.bottom };
		let y = if edge.top {
			bottom + edge.offset
		} else {
			bottom + edge.offset - edge.width
		};
		let Some(rect) = frame.rect(LocalRect {
			x: edge.x,
			y,
			w: edge.w,
			h: edge.width,
		}) else {
			return;
		};
		self.solid(
			surface,
			rect,
			Paint::Scoped(edge.chain, edge.condition, ColorField::BorderColor),
		);
	}

	/// Shows one run of glyph draws as a single string. The run ends where the
	/// face or the text node changes, or where something visible is painted
	/// between two glyphs.
	fn text_run(
		&mut self,
		surface: &mut Surface<'_>,
		layout: &BlockLayout,
		clusters: &[Cluster],
		start: usize,
		frame: Frame,
		item: &PageItem,
	) -> usize {
		let Draw::Glyph(first) = &layout.draws.at(start) else {
			return start + 1;
		};
		let node = clusters[start].node;
		let mut end = start + 1;
		while end < layout.draws.len() {
			match &layout.draws.at(end) {
				Draw::Glyph(next) => {
					if clusters[end].node != node
						|| !text::same_face(first, next)
					{
						break;
					}
					end += 1;
				}
				// An inline run's background resolves to a transparent colour
				// far more often than not, and the layout emits one per cluster.
				// Such a rectangle draws nothing, so it must not end the run
				// either: a text object per cluster is what makes the export
				// slow and the file large.
				Draw::Rect(_, paint) if self.invisible(*paint) => end += 1,
				_ => break,
			}
		}
		let text = layout
			.text
			.get(node)
			.map(|text| text.text.as_str())
			.unwrap_or("");
		let glyphs: Vec<RunGlyph> = (start..end)
			.filter(|at| {
				visible(Some(&clusters[*at]), &layout.draws.at(*at), item)
			})
			.filter_map(|at| {
				let Draw::Glyph(glyph) = &layout.draws.at(at) else {
					return None;
				};
				Some(RunGlyph {
					id: glyph.id,
					x: frame.x(glyph.x),
					y: frame.y(glyph.y),
					range: clusters[at].range.clone(),
					synthetic_italic: glyph.synthetic_italic,
					synthetic_bold: glyph.synthetic_bold,
				})
			})
			.collect();
		if glyphs.is_empty() {
			return end;
		}
		surface.set_fill(Some(self.fill(first.paint)));
		text::emit(
			surface,
			self.fonts,
			&first.font,
			&first.coords,
			frame.size(first.size),
			text,
			&glyphs,
		);
		end
	}

	#[cfg_attr(
		any(),
		markview::allow_complexity(
			reason = "Keep exhaustive Draw dispatch beside page visibility, clipping and frame transforms so every vector primitive follows the same page-fragment contract."
		)
	)]
	fn draw(
		&mut self,
		surface: &mut Surface<'_>,
		draw: &Draw,
		frame: Frame,
		item: &PageItem,
		cluster: Option<&Cluster>,
	) {
		if !visible(cluster, draw, item) {
			return;
		}
		match draw {
			Draw::Clipped { rect, draws } => {
				if let Some(path) = frame.rect(*rect).and_then(rect_path) {
					surface.push_clip_path(&path, &FillRule::NonZero);
					for draw in draws {
						self.draw(surface, draw, frame, item, None);
					}
					surface.pop();
				}
			}
			Draw::Glyph(_) => {}
			Draw::Icon {
				paths,
				paint,
				x,
				y,
				size,
				rotation,
			} => {
				let (sin, cos) = f64::from(*rotation).sin_cos();
				for figure in *paths {
					let Some(path) = vector_path(figure.commands, |dx, dy| {
						let (dx, dy) = (dx - 0.5, dy - 0.5);
						frame.math_point(
							(*x, *y),
							*size,
							(
								dx * cos - dy * sin + 0.5,
								dx * sin + dy * cos + 0.5,
							),
						)
					}) else {
						continue;
					};
					let fill = self.fill(*paint);
					if figure.fill {
						surface.set_fill(Some(fill));
					} else {
						surface.set_fill(None);
						surface.set_stroke(Some(Stroke {
							paint: fill.paint,
							opacity: fill.opacity,
							width: frame.size(*size * figure.stroke_width),
							line_cap: LineCap::Round,
							line_join: LineJoin::Round,
							..Stroke::default()
						}));
					}
					surface.draw_path(&path);
					surface.set_stroke(None);
				}
			}
			Draw::Rect(rect, paint) | Draw::FadedRect { rect, paint, .. } => {
				if let Some(rect) = frame.rect(*rect) {
					self.solid(surface, rect, *paint);
				}
			}
			Draw::Image {
				src, version, rect, ..
			} => {
				let image = match self.images.get(src, *version) {
					Ok(image) => image,
					Err(error) => {
						self.image_error.get_or_insert(error);
						return;
					}
				};
				let Some(rect) = frame.rect(*rect) else {
					return;
				};
				let Some(size) = Size::from_wh(rect.width(), rect.height())
				else {
					return;
				};
				surface.push_transform(&Transform::from_translate(
					rect.left(),
					rect.top(),
				));
				if let Err(error) = image.draw(surface, size) {
					self.image_error.get_or_insert(error);
				}
				surface.pop();
			}
			Draw::Box {
				rect,
				chain,
				condition,
				radius,
				border,
				left_only,
				decoration,
			} => {
				// A container is painted only where its own rectangle meets
				// this fragment: a nested list or quote can belong entirely to
				// another page, and must not be stretched across this one.
				let box_bottom = rect.y + rect.h;
				if box_bottom <= item.top || rect.y >= item.bottom {
					return;
				}
				// The fragment keeps the box's own edge at its first and last
				// page, so its padding survives a page break.
				let top = if item.first {
					rect.y
				} else {
					rect.y.max(item.top)
				};
				let bottom = if item.last {
					box_bottom
				} else {
					box_bottom.min(item.bottom)
				};
				let owns_top = top == rect.y;
				let owns_bottom = bottom == box_bottom;
				let clipped = LocalRect {
					y: top,
					h: (bottom - top).max(0.0),
					..*rect
				};
				let Some(box_rect) = frame.rect(clipped) else {
					return;
				};
				let radius = if owns_top && owns_bottom {
					frame.size(*radius)
				} else {
					0.0
				};
				if let Some(decoration) = decoration {
					let mut corners = decoration.corners.map(|r| frame.size(r));
					let mut edges = decoration.edges.map(|w| frame.size(w));
					if !owns_top {
						corners[0] = 0.0;
						corners[1] = 0.0;
						edges[0] = 0.0;
					}
					if !owns_bottom {
						corners[2] = 0.0;
						corners[3] = 0.0;
						edges[2] = 0.0;
					}
					self.decorated_box(
						surface, box_rect, corners, edges, *chain, *condition,
					);
					let paint = Paint::Scoped(
						*chain,
						*condition,
						ColorField::BorderColor,
					);
					for edge in &decoration.border_rects {
						let edge = LocalRect {
							x: rect.x + edge.x,
							y: rect.y + edge.y,
							..*edge
						};
						if let Some(edge) =
							edge.intersect(clipped).and_then(|r| frame.rect(r))
						{
							self.solid(surface, edge, paint);
						}
					}
					return;
				}
				let background =
					Paint::Scoped(*chain, *condition, ColorField::Background);
				if !self.invisible(background) {
					surface.set_fill(Some(self.fill(background)));
					if let Some(path) =
						rounded_path(box_rect, radius, owns_top, owns_bottom)
					{
						surface.draw_path(&path);
					}
				}
				if *border <= 0.0 {
					return;
				}
				let (color, alpha) = self.color(Paint::Scoped(
					*chain,
					*condition,
					ColorField::BorderColor,
				));
				let width = frame.size(*border);
				if *left_only {
					if let Some(rect) = Rect::from_ltrb(
						box_rect.left(),
						box_rect.top(),
						box_rect.left() + width,
						box_rect.bottom(),
					) {
						self.solid_color(surface, rect, color, alpha);
					}
				} else {
					let mut builder = PathBuilder::new();
					edge(&mut builder, box_rect, owns_top, owns_bottom);
					if let Some(path) = builder.finish() {
						surface.set_fill(None);
						surface.set_stroke(Some(Stroke {
							paint: KrillaPaint::from(color),
							width,
							..Stroke::default()
						}));
						surface.draw_path(&path);
						surface.set_stroke(None);
					}
				}
			}
			Draw::Math { math, paint, x, y } => {
				self.math(surface, math, *paint, frame, *x, *y);
			}
			Draw::Polygon {
				center,
				points,
				paint,
			} => {
				let mut builder = PathBuilder::new();
				for (i, point) in points.iter().enumerate() {
					let x = frame.x(center[0] + point[0]);
					let y = frame.y(center[1] + point[1]);
					if i == 0 {
						builder.move_to(x, y);
					} else {
						builder.line_to(x, y);
					}
				}
				builder.close();
				if let Some(path) = builder.finish() {
					surface.set_fill(Some(self.fill(*paint)));
					surface.draw_path(&path);
				}
			}
		}
	}

	/// A formula's own colors win where it sets them; otherwise it takes the
	/// document's, exactly as the GPU painter decides.
	fn math_color(&self, color: MathColor, paint: Paint) -> (rgb::Color, f32) {
		if color.r == 0.0 && color.g == 0.0 && color.b == 0.0 {
			return self.color(paint);
		}
		let channel =
			|value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
		(
			rgb::Color::new(
				channel(color.r),
				channel(color.g),
				channel(color.b),
			),
			color.a.clamp(0.0, 1.0),
		)
	}

	/// Math arrives as a flat display list in em units, measured from the
	/// formula's top-left corner.
	#[cfg_attr(
		any(),
		markview::allow_complexity(
			reason = "Keep the ordered math display walk and glyph-run flush boundaries together so vector primitives and fallback glyphs cannot overtake a pending run."
		)
	)]
	fn math(
		&mut self,
		surface: &mut Surface<'_>,
		math: &Arc<MathBox>,
		paint: Paint,
		frame: Frame,
		x: f32,
		y: f32,
	) {
		let size = math.size;
		let mut run = MathRun::default();
		for item in &math.display.items {
			match item {
				DisplayItem::GlyphPath {
					x: gx,
					y: gy,
					scale,
					font,
					char_code,
					color,
				} => {
					let (color, alpha) = self.math_color(*color, paint);
					let glyph_size = frame.size(size * *scale as f32);
					let point = Point::from_xy(
						frame.x(x + *gx as f32 * size),
						frame.y(y + *gy as f32 * size),
					);
					let Some((math_font, id)) =
						self.math_font(font).and_then(|face| {
							let id = katex_glyph(
								font,
								*char_code,
								face.data.data.data(),
							)?;
							Some((face.clone(), id))
						})
					else {
						let character = char::from_u32(*char_code)
							.unwrap_or(char::REPLACEMENT_CHARACTER);
						self.flush_math_run(surface, &mut run);
						self.math_fallback(
							surface,
							character,
							glyph_size,
							point,
							color,
							alpha,
							&math.appearance,
						);
						continue;
					};
					if run.push(
						font,
						glyph_size,
						color,
						alpha,
						u32::from(id),
						point,
					) {
						continue;
					}
					self.flush_math_run(surface, &mut run);
					run = MathRun {
						name: font.clone(),
						font: Some(math_font),
						size: glyph_size,
						color,
						alpha,
						baseline: point.y,
						glyphs: vec![(u32::from(id), point)],
					};
				}
				DisplayItem::Line {
					x: lx,
					y: ly,
					width,
					thickness,
					color,
					dashed,
				} => {
					self.flush_math_run(surface, &mut run);
					let rect = LocalRect {
						x: x + *lx as f32 * size,
						y: y + *ly as f32 * size,
						w: *width as f32 * size,
						h: (*thickness as f32 * size).max(0.6),
					};
					let (color, alpha) = self.math_color(*color, paint);
					if *dashed {
						let mut left = 0.0;
						while left < rect.w {
							let segment = LocalRect {
								x: rect.x + left,
								w: (rect.w - left).min(size * 0.3),
								..rect
							};
							if let Some(segment) = frame.rect(segment) {
								self.solid_color(
									surface, segment, color, alpha,
								);
							}
							left += size * 0.5;
						}
					} else if let Some(rect) = frame.rect(rect) {
						self.solid_color(surface, rect, color, alpha);
					}
				}
				DisplayItem::Rect {
					x: rx,
					y: ry,
					width,
					height,
					color,
				} => {
					self.flush_math_run(surface, &mut run);
					let rect = LocalRect {
						x: x + *rx as f32 * size,
						y: y + *ry as f32 * size,
						w: *width as f32 * size,
						h: *height as f32 * size,
					};
					let (color, alpha) = self.math_color(*color, paint);
					if let Some(rect) = frame.rect(rect) {
						self.solid_color(surface, rect, color, alpha);
					}
				}
				DisplayItem::Path {
					x: px,
					y: py,
					commands,
					fill,
					color,
				} => {
					self.flush_math_run(surface, &mut run);
					// Formula vertices are relative to the item's origin in em units.
					let origin = (x + *px as f32 * size, y + *py as f32 * size);
					let path = vector_path(commands, |dx, dy| {
						frame.math_point(origin, size, (dx, dy))
					});
					let (color, alpha) = self.math_color(*color, paint);
					let Some(path) = path else {
						continue;
					};
					if *fill {
						surface.set_fill(Some(Fill {
							paint: KrillaPaint::from(color),
							opacity: NormalizedF32::new(alpha)
								.unwrap_or(NormalizedF32::ONE),
							rule: FillRule::NonZero,
						}));
						surface.draw_path(&path);
					} else {
						// The GPU rasterizer strokes formulas at 0.04 em.
						let width =
							(size * frame.scale * PT_PER_PX * 0.04).max(0.05);
						surface.set_stroke(Some(Stroke {
							paint: KrillaPaint::from(color),
							width,
							..Stroke::default()
						}));
						surface.draw_path(&path);
						surface.set_stroke(None);
					}
				}
			}
		}
		self.flush_math_run(surface, &mut run);
	}

	/// Draws the collected formula glyphs as one text object, advancing from the
	/// positions the formula itself chose.
	fn flush_math_run(&self, surface: &mut Surface<'_>, run: &mut MathRun) {
		let Some((_, first)) = run.glyphs.first().copied() else {
			return;
		};
		let Some(font) = run.font.clone() else {
			return;
		};
		let mut glyphs = Vec::with_capacity(run.glyphs.len());
		for (index, (id, point)) in run.glyphs.iter().enumerate() {
			// The last glyph has no successor to measure against; only its
			// width entry in the subset depends on the advance.
			let advance = run
				.glyphs
				.get(index + 1)
				.map(|(_, next)| (next.x - point.x) / run.size)
				.unwrap_or(0.0);
			glyphs.push(KrillaGlyph::new(
				GlyphId::new(*id),
				advance,
				0.0,
				(first.y - point.y) / run.size,
				0.0,
				0..0,
				None,
			));
		}
		surface.set_fill(Some(Fill {
			paint: KrillaPaint::from(run.color),
			opacity: NormalizedF32::new(run.alpha)
				.unwrap_or(NormalizedF32::ONE),
			rule: FillRule::NonZero,
		}));
		surface.draw_glyphs(first, &glyphs, font.font, "", run.size, false);
		run.glyphs.clear();
	}

	/// Draws a formula character whose face is not in the KaTeX bundle, such as
	/// the CJK and emoji a `\text{…}` group can hold, with the document's own
	/// fonts. The shaped glyphs carry their byte ranges, so the characters stay
	/// searchable and copyable like the rest of the page's text.
	#[expect(
		clippy::too_many_arguments,
		reason = "The fallback glyph's face, size, position and paint are independent inputs"
	)]
	fn math_fallback(
		&mut self,
		surface: &mut Surface<'_>,
		text: char,
		size: f32,
		point: Point,
		color: rgb::Color,
		alpha: f32,
		appearance: &TextAppearance,
	) {
		let text = text.to_string();
		let (draws, ranges, _) = self
			.shaper
			.math_fallback(&text, size, point.x, point.y, appearance);
		surface.set_fill(Some(Fill {
			paint: KrillaPaint::from(color),
			opacity: NormalizedF32::new(alpha).unwrap_or(NormalizedF32::ONE),
			rule: FillRule::NonZero,
		}));
		let mut ranges = ranges.iter();
		let mut index = 0;
		while index < draws.len() {
			let Draw::Glyph(first) = &draws[index] else {
				index += 1;
				continue;
			};
			let mut end = index + 1;
			while end < draws.len() {
				let Draw::Glyph(next) = &draws[end] else {
					break;
				};
				if !text::same_face(first, next) {
					break;
				}
				end += 1;
			}
			let run: Vec<RunGlyph> = draws[index..end]
				.iter()
				.filter_map(|draw| match draw {
					Draw::Glyph(glyph) => Some(RunGlyph {
						id: glyph.id,
						x: glyph.x,
						y: glyph.y,
						range: ranges.next().cloned().unwrap_or(0..0),
						synthetic_italic: glyph.synthetic_italic,
						synthetic_bold: glyph.synthetic_bold,
					}),
					_ => None,
				})
				.collect();
			text::emit(
				surface,
				self.fonts,
				&first.font,
				&first.coords,
				first.size,
				&text,
				&run,
			);
			index = end;
		}
	}

	fn math_font(&mut self, name: &str) -> Option<&MathFont> {
		if !self.math_fonts.contains_key(name) {
			let bytes =
				ratex_katex_fonts::ttf_bytes(&format!("KaTeX_{name}.ttf"))?;
			let data = FontData::new(bytes.into_owned().into(), 0);
			let font = Font::new(
				krilla::Data::from(data.data.clone().into_raw_parts().0),
				0,
			)?;
			self.math_fonts.insert(name.into(), MathFont { data, font });
		}
		self.math_fonts.get(name)
	}

	fn annotations(
		&self,
		item: &PageItem,
		page: usize,
	) -> Vec<krilla::annotation::Annotation> {
		let placed: &PlacedBlock = &self.snapshot.blocks[item.block];
		let frame = self.frame(item);
		let mut out = Vec::new();
		for link_rect in &placed.layout.links {
			let rect = link_rect.rect;
			if rect.y + rect.h <= item.top || rect.y >= item.bottom {
				continue;
			}
			let clipped = LocalRect {
				y: rect.y.max(item.top),
				h: (rect.y + rect.h).min(item.bottom) - rect.y.max(item.top),
				..rect
			};
			let Some(page_rect) = frame.rect(clipped) else {
				continue;
			};
			// Annotations do not inherit the content stream's clip path.
			let [left, top, width, height] = self.geometry.text_pt();
			let Some(page_rect) = Rect::from_ltrb(
				page_rect.left().max(left),
				page_rect.top().max(top),
				page_rect.right().min(left + width),
				page_rect.bottom().min(top + height),
			) else {
				continue;
			};
			if let Some(annotation) = link::annotation_for_page(
				page_rect,
				link_rect.target,
				link_rect.url,
				self.outline,
				self.pagination,
				self.geometry,
				Some(page),
			) {
				out.push(annotation);
			}
		}
		out
	}
}

struct TableBorderSegment {
	x: f32,
	w: f32,
	width: f32,
	offset: f32,
	top: bool,
	chain: u128,
	condition: Condition,
}

/// Collect the theme's outer rules, unless cells already draw this fragment's
/// boundary. Collapsed and per-cell borders use the same edge test.
fn table_edge_segments(
	layout: &BlockLayout,
	item: &PageItem,
	top: bool,
) -> Vec<TableBorderSegment> {
	let first = layout.table_rows[0];
	let last = *layout.table_rows.last().unwrap();
	let mut out = Vec::new();
	for draw in &layout.draws {
		let Draw::Box {
			rect,
			chain,
			condition,
			border,
			left_only,
			decoration,
			..
		} = draw
		else {
			continue;
		};
		if !matches!(condition, Condition::Cell | Condition::Header) {
			continue;
		}
		let (y, boundary, outer, source) = if top {
			(
				rect.y,
				item.top,
				first.top,
				rect.y >= first.top - 0.5 && rect.y < first.bottom,
			)
		} else {
			let end = rect.y + rect.h;
			(
				end,
				item.bottom,
				last.bottom,
				end > last.top && end <= last.bottom + 0.5,
			)
		};
		let present = (y - boundary).abs() <= 0.25
			&& if top { y < item.bottom } else { y > item.top };
		if !source && !present {
			continue;
		}
		let before = out.len();
		let mut push = |x: f32, w: f32, width: f32, offset: f32| {
			if w > 0.0 && width > 0.0 {
				out.push(TableBorderSegment {
					x,
					w,
					width,
					offset: y - outer + offset,
					top,
					chain,
					condition,
				});
			}
		};
		if let Some(decoration) = decoration {
			horizontal_cell_edges(rect, top, &decoration, push);
		} else if !left_only {
			push(rect.x, rect.w, border, 0.0);
		}
		if present && out.len() > before {
			return Vec::new();
		}
	}
	out
}

fn horizontal_cell_edges(
	rect: LocalRect,
	top: bool,
	decoration: &markview_layout::scene::BoxDecoration,
	mut push: impl FnMut(f32, f32, f32, f32),
) {
	push(
		rect.x,
		rect.w,
		decoration.edges[if top { 0 } else { 2 }],
		0.0,
	);
	for edge in &decoration.border_rects {
		let offset = if top {
			edge.y
		} else {
			edge.y + edge.h - rect.h
		};
		if offset.abs() <= 0.5 && edge.w > edge.h {
			push(rect.x + edge.x, edge.w, edge.h, offset);
		}
	}
}

/// Which text node, and which bytes in it, every glyph draw of one block came
/// from. A cluster records the draw index it starts at, so a glyph belongs to
/// the last cluster that started at or before it.
#[derive(Clone, Default)]
struct Cluster {
	node: usize,
	range: Range<usize>,
	/// The glyph's line box or decoration's owning row, in block-local y.
	span: Option<(f32, f32)>,
}

fn cluster_map(layout: &BlockLayout) -> Vec<Cluster> {
	let mut out = vec![Cluster::default(); layout.draws.len()];
	for (commands, node, cluster) in layout.text_draw_spans() {
		for command in commands {
			let entry = &mut out[command];
			*entry = Cluster {
				node,
				range: cluster.range.clone(),
				span: Some((
					cluster.rect.y,
					cluster.rect.y + cluster.rect.h.max(0.0),
				)),
			};
			if matches!(layout.draws.at(command), Draw::Rect(..)) {
				entry.span = None;
			}
		}
	}
	for (command, row) in &layout.inline_decorations {
		out[*command].span = Some((row.start, row.end));
	}
	out
}

/// Whether a draw belongs to the part of its block that this page carries.
///
/// A block is painted fragment by fragment. Skipping the draws of the other
/// bands rather than painting them and relying on the page clip matters at a
/// break: the room the page builder leaves there is exactly where the next
/// fragment's first lines would otherwise show through, cut in half.
fn visible(cluster: Option<&Cluster>, draw: &Draw, item: &PageItem) -> bool {
	let span = match draw {
		Draw::Glyph(glyph) => {
			cluster.and_then(|cluster| cluster.span).unwrap_or((
				glyph.y - glyph.size * 0.9,
				glyph.y + glyph.size * 0.25,
			))
		}
		Draw::Rect(rect, _) | Draw::FadedRect { rect, .. } => cluster
			.and_then(|cluster| cluster.span)
			.unwrap_or((rect.y, rect.y + rect.h)),
		Draw::Polygon { center, points, .. } => {
			let top = points
				.iter()
				.map(|point| point[1])
				.fold(f32::INFINITY, f32::min);
			let bottom = points
				.iter()
				.map(|point| point[1])
				.fold(f32::NEG_INFINITY, f32::max);
			(center[1] + top, center[1] + bottom)
		}
		Draw::Image { rect, .. } => (rect.y, rect.y + rect.h),
		Draw::Math { math, y, .. } => (*y, *y + math.ascent + math.descent),
		Draw::Icon { y, size, .. } => (*y, *y + *size),
		// A container spans its whole block; each fragment clips its own part.
		Draw::Box { .. } | Draw::Clipped { .. } => return true,
	};
	span.1 > item.top && span.0 < item.bottom
}

/// The PDF information dictionary. Only what the user asked for is written:
/// an absent title, author or language leaves the entry out. The producer
/// always names this build, and a creation date is never invented, which is
/// what keeps two exports byte-identical.
fn information(metadata: &crate::Metadata) -> Metadata {
	let mut out = Metadata::new()
		.producer(format!("Markview {}", env!("CARGO_PKG_VERSION")));
	if let Some(title) = &metadata.title {
		out = out.title(title.clone());
	}
	if !metadata.authors.is_empty() {
		out = out.authors(metadata.authors.clone());
	}
	if let Some(subject) = &metadata.subject {
		out = out.description(subject.clone());
	}
	if !metadata.keywords.is_empty() {
		out = out.keywords(metadata.keywords.clone());
	}
	if let Some(language) = &metadata.language {
		out = out.language(language.clone());
	}
	if let Some(creator) = &metadata.creator {
		out = out.creator(creator.clone());
	}
	out
}

fn fallback_rect() -> Rect {
	Rect::from_ltrb(0.0, 0.0, 1.0, 1.0).expect("unit rect")
}

fn rect_path(rect: Rect) -> Option<Path> {
	let mut builder = PathBuilder::new();
	builder.push_rect(rect);
	builder.finish()
}

/// A rectangle whose corners are rounded only where the fragment is the
/// block's own edge, so a split container keeps square corners at the break.
fn rounded_path(
	rect: Rect,
	radius: f32,
	first: bool,
	last: bool,
) -> Option<Path> {
	let mut builder = PathBuilder::new();
	rounded_contour(
		&mut builder,
		rect,
		[
			if first { radius } else { 0.0 },
			if first { radius } else { 0.0 },
			if last { radius } else { 0.0 },
			if last { radius } else { 0.0 },
		],
	);
	builder.finish()
}

fn rounded_contour(builder: &mut PathBuilder, rect: Rect, corners: [f32; 4]) {
	let [tl, tr, br, bl] = markview_layout::scene::fit_corners(
		LocalRect {
			x: 0.0,
			y: 0.0,
			w: rect.width(),
			h: rect.height(),
		},
		corners,
	);
	let (l, t, r, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
	builder.move_to(l + tl, t);
	builder.line_to(r - tr, t);
	builder.cubic_to(r - tr + tr * KAPPA, t, r, t + tr - tr * KAPPA, r, t + tr);
	builder.line_to(r, b - br);
	builder.cubic_to(r, b - br + br * KAPPA, r - br + br * KAPPA, b, r - br, b);
	builder.line_to(l + bl, b);
	builder.cubic_to(l + bl - bl * KAPPA, b, l, b - bl + bl * KAPPA, l, b - bl);
	builder.line_to(l, t + tl);
	builder.cubic_to(l, t + tl - tl * KAPPA, l + tl - tl * KAPPA, t, l + tl, t);
	builder.close();
}

/// The container edges a fragment paints: its sides always, its top only on
/// the first fragment and its bottom only on the last.
fn edge(builder: &mut PathBuilder, rect: Rect, first: bool, last: bool) {
	let (left, top, right, bottom) =
		(rect.left(), rect.top(), rect.right(), rect.bottom());
	builder.move_to(left, top);
	builder.line_to(left, bottom);
	builder.move_to(right, top);
	builder.line_to(right, bottom);
	if first {
		builder.move_to(left, top);
		builder.line_to(right, top);
	}
	if last {
		builder.move_to(left, bottom);
		builder.line_to(right, bottom);
	}
}

/// Projects shared vector commands into page coordinates.
fn vector_path(
	commands: &[PathCommand],
	at: impl Fn(f64, f64) -> (f32, f32),
) -> Option<Path> {
	let mut builder = PathBuilder::new();
	for command in commands {
		match *command {
			PathCommand::MoveTo { x, y } => {
				let (x, y) = at(x, y);
				builder.move_to(x, y);
			}
			PathCommand::LineTo { x, y } => {
				let (x, y) = at(x, y);
				builder.line_to(x, y);
			}
			PathCommand::QuadTo { x1, y1, x, y } => {
				let (x, y) = at(x, y);
				let (x1, y1) = at(x1, y1);
				builder.quad_to(x1, y1, x, y);
			}
			PathCommand::CubicTo {
				x1,
				y1,
				x2,
				y2,
				x,
				y,
			} => {
				let (x, y) = at(x, y);
				let (x1, y1) = at(x1, y1);
				let (x2, y2) = at(x2, y2);
				builder.cubic_to(x1, y1, x2, y2, x, y);
			}
			PathCommand::Close => builder.close(),
		}
	}
	builder.finish()
}

#[cfg(test)]
mod tests {
	use super::Frame;

	#[test]
	fn a_formula_path_is_placed_from_the_formulas_own_origin() {
		// One device pixel per layout pixel, so the point is readable.
		let frame = Frame {
			origin_x: 100.0,
			origin_y: 200.0,
			top: 0.0,
			scale: 1.0,
		};
		// A formula 50px into the column, an item 1em into the formula, and a
		// vertex 2em into the item: everything is counted.
		let point =
			frame.math_point((50.0 + 18.0, 8.0 + 0.5 * 18.0), 18.0, (2.0, 0.0));
		assert_eq!(point.0, 100.0 + (50.0 + 18.0 + 36.0) * 0.75);
		assert_eq!(point.1, 200.0 + (8.0 + 9.0) * 0.75);
	}
}
