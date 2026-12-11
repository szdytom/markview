//! The reader's adapter over the shared image decoder.
use anyhow::Result;
use markview_image::SvgFonts;
use std::sync::Arc;

pub(super) use markview_image::Decoded;

/// The reader's diagram faces, which also draw SVG text inside diagrams.
struct DiagramFontSource<'a> {
	fonts: &'a Arc<super::fonts::DiagramFonts>,
}

impl SvgFonts for DiagramFontSource<'_> {
	fn apply(
		&self,
		options: &mut markview_image::resvg::usvg::Options<'_>,
		families: &str,
	) {
		self.fonts.apply(options, families);
	}
}

/// PDF has no additive blend mode. Include nested images, masks and patterns
/// when deciding whether the SVG needs the reader's compositor.
fn uses_additive_blending(
	group: &resvg::usvg::Group,
	visited: &mut std::collections::HashSet<*const resvg::usvg::Group>,
) -> bool {
	use resvg::usvg::{BlendMode::PlusLighter, Node, filter::Kind};
	if !visited.insert(std::ptr::from_ref(group)) {
		return false;
	}
	group.blend_mode() == PlusLighter
		|| group.filters().iter().flat_map(|f| f.primitives()).any(|p| {
			matches!(p.kind(), Kind::Blend(blend) if blend.mode() == PlusLighter)
		})
		|| group.children().iter().any(|node| {
			let mut found = matches!(node, Node::Group(g) if uses_additive_blending(g, visited));
			node.subroots(|root| found = found || uses_additive_blending(root, visited));
			found
		})
}

/// Resolves SVG text with the same faces as the reader before crossing the
/// `usvg` version boundary in `krilla-svg`.
pub(super) fn pdf_svg(
	bytes: &[u8],
	fonts: Option<(&Arc<super::fonts::DiagramFonts>, &str)>,
	generic_families: &[(String, Vec<String>)],
) -> Result<super::Loaded> {
	let fonts =
		fonts.map(|(fonts, families)| (DiagramFontSource { fonts }, families));
	let tree = markview_image::parse_svg(
		bytes,
		fonts
			.as_ref()
			.map(|(fonts, families)| (fonts as &dyn SvgFonts, *families)),
		generic_families,
	)?;
	if uses_additive_blending(tree.root(), &mut Default::default()) {
		return super::Loaded::new(
			markview_image::rasterize_svg(&tree, None)?,
			true,
		);
	}
	let size = tree.size().to_int_size();
	let intrinsic = (size.width(), size.height());
	let svg = tree.to_string(&resvg::usvg::WriteOptions {
		indent: resvg::usvg::Indent::None,
		..Default::default()
	});
	Ok(super::Loaded {
		intrinsic,
		raster: intrinsic,
		svg: true,
		pixels: None,
		pdf: Some(markview_pdf::PreparedImage::from_svg(&svg)?),
	})
}

/// Decodes one image. `fonts` is the reader's own face set and the theme's
/// family list, for an SVG that carries text; `None` resolves fonts the way
/// an SVG file outside the reader does.
#[cfg(test)]
pub(super) fn decode(
	bytes: &[u8],
	target: Option<(u32, u32)>,
	initial_width: Option<f32>,
	fonts: Option<(&Arc<super::fonts::DiagramFonts>, &str)>,
	generic_families: &[(String, Vec<String>)],
) -> Result<Decoded> {
	match fonts {
		Some((fonts, families)) => markview_image::decode(
			bytes,
			target,
			initial_width,
			Some((&DiagramFontSource { fonts }, families)),
			generic_families,
		),
		None => markview_image::decode(
			bytes,
			target,
			initial_width,
			None,
			generic_families,
		),
	}
}

pub(super) fn decode_with_metadata(
	bytes: &[u8],
	target: Option<(u32, u32)>,
	initial_width: Option<f32>,
	fonts: Option<(&Arc<super::fonts::DiagramFonts>, &str)>,
	generic_families: &[(String, Vec<String>)],
	metadata: impl FnMut((u32, u32), bool),
) -> Result<Decoded> {
	match fonts {
		Some((fonts, families)) => markview_image::decode_with_metadata(
			bytes,
			target,
			initial_width,
			Some((&DiagramFontSource { fonts }, families)),
			generic_families,
			metadata,
		),
		None => markview_image::decode_with_metadata(
			bytes,
			target,
			initial_width,
			None,
			generic_families,
			metadata,
		),
	}
}
