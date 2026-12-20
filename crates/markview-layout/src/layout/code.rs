//! Code block geometry preserves source whitespace while applying syntax colors after shaping.
use super::{BlockContext, LayoutOptions, expand_tabs_mapped};
use crate::{
	document::TextStyle,
	interval,
	scene::{BlockLayout, Draw, Overflow, Paint, Rect},
	shaping::Span,
	style::{ColorField, Condition},
	text::{TextCluster, TextNode},
};
use std::sync::Arc;
impl BlockContext<'_> {
	#[expect(
		clippy::too_many_arguments,
		reason = "Code source, block geometry and layout inputs"
	)]
	pub(super) fn code(
		&mut self,
		block: &crate::document::Block,
		language: &str,
		text: &str,
		x: f32,
		y: f32,
		width: f32,
		size: f32,
		opts: &LayoutOptions,
		out: &mut BlockLayout,
	) -> f32 {
		let mut styles = crate::scene::GlyphStyles::default();
		let node = out.text.len();
		out.text.push(TextNode::new(text.to_owned(), "\n\n"));

		let mut height = 0.;
		let label_appearance = opts
			.stylesheet
			.text(&self.shaper.appearance, Condition::Label);
		let show_label = opts
			.stylesheet
			.element_rule(label_appearance.chain, Condition::Label)
			.show
			.unwrap_or(true);
		let wrap = opts
			.stylesheet
			.element_rule(self.shaper.appearance.chain, Condition::CodeBlock)
			.wrap
			.unwrap_or(opts.codeblock_wrap);
		if !language.is_empty() && show_label {
			let label = opts
				.stylesheet
				.text(&self.shaper.appearance, Condition::Label);
			let rule =
				opts.stylesheet.element_rule(label.chain, Condition::Label);
			height += rule.space_before.unwrap_or(0.) * opts.font_size;
			let label_size = opts.font_size * label.size;
			let label_height = label_size * label.line_height;
			out.draws.extend(
				self.shaper
					.label_with(
						language,
						opts.font_size,
						x,
						y + height + label_size,
						&label,
						label.paint,
						Some(Paint::Scoped(
							label.chain,
							Condition::Label,
							ColorField::Background,
						)),
					)
					.0,
			);
			height +=
				label_height + rule.space_after.unwrap_or(0.) * opts.font_size;
		}
		let content_start = out.draws.len();
		let mut natural = 0.0_f32;
		let theme = opts.codeblock_theme_override.as_deref().or(opts
			.stylesheet
			.rule(Condition::CodeBlock)
			.theme
			.as_deref());
		let highlight_key = super::highlights::key(
			block,
			theme,
			opts.limits.highlight_line_bytes,
		);
		let lines = code_lines(text);
		let highlighted = self
			.highlight_cache
			.get(&highlight_key)
			.cloned()
			.unwrap_or_else(|| Arc::new(vec![Vec::new(); lines.len()]));
		// Syntax colors are applied after shaping. Keeping the shaper input
		// plain means highlighting cannot affect font selection, shaping,
		// line breaking, or any geometry used by selection.
		const BATCH: usize = 256;
		for (batch_index, batch) in lines.chunks(BATCH).enumerate() {
			let expanded: Vec<_> = batch
				.iter()
				.map(|line| expand_tabs_mapped(line, 4))
				.collect();
			let text_lines: Vec<_> =
				expanded.iter().map(|(line, _)| line.as_str()).collect();
			let span = Span {
				link: None,
				range: 0..0,
				style: TextStyle::default(),
				math_error: false,
				footnote_ref: false,
			};
			let mut shaped =
				self.shaper.shape_independent(&text_lines, &span, size);
			for (i, (original, (_, offsets))) in
				batch.iter().zip(expanded.iter()).enumerate()
			{
				let line_index = batch_index * BATCH + i;
				let line_offset = text.substr_range(original).unwrap().start;
				let clusters = std::mem::take(&mut shaped[i]);
				let (line_ascent, line_descent) = if clusters.is_empty() {
					self.shaper.empty_metrics(size)
				} else {
					(
						clusters.iter().map(|c| c.ascent).fold(0., f32::max),
						clusters.iter().map(|c| c.descent).fold(0., f32::max),
					)
				};
				let line_height = (size * self.shaper.appearance.line_height)
					.max(line_ascent + line_descent);
				let baseline_at = |top: f32| {
					top + (line_height - line_ascent - line_descent) * 0.5
						+ line_ascent
				};
				let mut left = x;
				let mut baseline = baseline_at(y + height);
				for c in &clusters {
					// Clusters wider than the whole column stay on their own line
					// rather than wrapping forever.
					if wrap && left > x && left + c.width > x + width {
						height += line_height;
						left = x;
						baseline = baseline_at(y + height);
					}
					let colors = &highlighted[line_index];
					let color = interval::containing(
						colors,
						c.range.start,
						|(range, _)| range,
					)
					.and_then(|i| colors[i].1);
					let start = offsets[c.range.start];
					let end = offsets[c.range.end];
					let end = if start == end {
						start
							+ original[start..]
								.chars()
								.next()
								.map_or(0, char::len_utf8)
					} else {
						end
					};
					out.text[node].push(TextCluster {
						mixed_spacing: (0.0, 0.0),
						range: line_offset + start..line_offset + end,
						rect: Rect {
							x: left,
							y: y + height,
							w: c.width.max(1.0),
							h: line_height,
						},
						rtl: c.rtl,
						atomic: false,
						command: out.draws.len(),
					});
					for mut g in clusters.glyphs.iter(c.glyphs.clone()) {
						if let Some(color) = color {
							styles.repaint(&mut g, Paint::Color(color));
						}
						g.x += left;
						g.y += baseline;
						out.draws.push(Draw::Glyph(g));
					}
					left += c.metrics.width;
				}
				natural = natural.max(left - x);
				height += line_height;
			}
		}
		out.text[node].codeblock = Some(Rect {
			x,
			y,
			w: width,
			h: height,
		});
		let mut h = height;
		if natural > width {
			let gutter = opts.stylesheet.scrollbar_gutter();
			out.overflow.push(Overflow {
				rect: Rect { x, y, w: width, h },
				content_width: natural,
				commands: content_start..out.draws.len(),
				gutter,
			});
			h += gutter;
		}
		h
	}
}

/// The source lines of a code block, where a line ends at `\n`, `\r\n`,
/// or a lone `\r` — the parser's line structure. The shaper treats a
/// carriage return as a newline character, so a line carrying one would
/// break the layout; trailing blank lines are dropped, as before.
pub(crate) fn code_lines(text: &str) -> Vec<&str> {
	let bytes = text.as_bytes();
	let mut end = bytes.len();
	while end > 0 && matches!(bytes[end - 1], b'\n' | b'\r') {
		end -= 1;
	}
	let mut lines = Vec::new();
	let mut start = 0usize;
	let mut i = 0usize;
	while i < end {
		if matches!(bytes[i], b'\n' | b'\r') {
			lines.push(&text[start..i]);
			i += 1;
			if bytes[i.saturating_sub(1)] == b'\r'
				&& i < end
				&& bytes[i] == b'\n'
			{
				i += 1;
			}
			start = i;
		} else {
			i += 1;
		}
	}
	lines.push(&text[start..end]);
	lines
}
