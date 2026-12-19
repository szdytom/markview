//! Link annotations.
//!
//! A link that names a heading in the same document becomes an internal
//! destination, so a table of contents still navigates. Everything else is a
//! URI the viewer hands to the system.
#[cfg(test)]
mod proptests;

use krilla::{
	action::{Action, LinkAction},
	annotation::{Annotation, LinkAnnotation, Target},
	destination::{Destination, XyzDestination},
	geom::{Point, Rect},
};
use markview_layout::{
	document::AnchorId,
	paginate::{PT_PER_PX, PageGeometry, Pagination},
	scene::LinkTarget,
};

/// The annotation for one link, or `None` when the target cannot be reached.
/// `rect` is in page points, y measured down from the page's top edge.
#[cfg(test)]
pub fn annotation(
	rect: Rect,
	target: &LinkTarget,
	url: &str,
	outline: &[markview_layout::document::OutlineEntry],
	pagination: &Pagination,
	geometry: &PageGeometry,
) -> Option<Annotation> {
	annotation_for_page(rect, target, url, outline, pagination, geometry, None)
}

/// The annotation for one link, preferring page-bound footnote destinations
/// when the link is painted on `source_page`.
pub fn annotation_for_page(
	rect: Rect,
	target: &LinkTarget,
	url: &str,
	outline: &[markview_layout::document::OutlineEntry],
	pagination: &Pagination,
	geometry: &PageGeometry,
	source_page: Option<usize>,
) -> Option<Annotation> {
	let page_mode =
		source_page.is_some() && !pagination.footnote_targets.is_empty();
	let destination = match target {
		LinkTarget::Url(url) => url
			.strip_prefix('#')
			.map(|fragment| AnchorId::Fragment(fragment.to_owned())),
		LinkTarget::FootnoteDefinition(id) => {
			Some(AnchorId::FootnoteDefinition(id.clone()))
		}
		LinkTarget::FootnoteReturn(id) => pagination
			.targets
			.iter()
			.filter(|(anchor, _)| {
				matches!(
					anchor,
					AnchorId::FootnoteReference { definition, .. }
						if definition == id
				)
			})
			.min_by(|(_, (page_a, y_a)), (_, (page_b, y_b))| {
				let skipped_a = page_mode && Some(*page_a) != source_page;
				let skipped_b = page_mode && Some(*page_b) != source_page;
				skipped_a
					.cmp(&skipped_b)
					.then_with(|| page_a.cmp(page_b))
					.then_with(|| y_a.total_cmp(y_b))
			})
			.map(|(anchor, _)| anchor.clone())
			.or_else(|| Some(AnchorId::FootnoteDefinition(id.clone()))),
		LinkTarget::Disclosure(_) => None,
	};
	let target = if let Some(anchor) = destination {
		let (page, y) = match &anchor {
			AnchorId::Fragment(fragment) => {
				let fragment = percent_encoding::percent_decode_str(fragment)
					.decode_utf8_lossy();
				*pagination.anchors.get(fragment.as_ref()).or_else(|| {
					if !fragment.contains('#') {
						return None;
					}
					let anchor =
						markview_layout::document::heading_path_anchor(
							outline, &fragment,
						)?;
					pagination.anchors.get(anchor)
				})?
			}
			AnchorId::FootnoteDefinition(_)
			| AnchorId::FootnoteReference { .. } => {
				let placements = pagination.footnote_targets.get(&anchor);
				let same_page = placements.and_then(|places| {
					source_page.and_then(|page| {
						places
							.iter()
							.find(|(placed, _)| *placed == page)
							.copied()
					})
				});
				same_page
					.or_else(|| pagination.targets.get(&anchor).copied())?
			}
		};
		// An anchor is a layout pixel offset inside the text area; a
		// destination is a page point, so it needs both the top margin and the
		// pixel-to-point conversion.
		let [left, top, _, _] = geometry.text_pt();
		Target::Destination(Destination::Xyz(XyzDestination::new(
			page,
			Point::from_xy(left, top + y * PT_PER_PX),
		)))
	} else if url.is_empty() {
		return None;
	} else {
		Target::Action(Action::Link(LinkAction::new(url.to_owned())))
	};
	let link = LinkAnnotation::new(rect, target);
	Some(Annotation::new_link(link, Some(url.to_owned())))
}
