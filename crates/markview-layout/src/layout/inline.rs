use super::{BlockContext, Prepared, mapping::CodePadding};
use crate::{
	document::{Inline, InlineKind, TextStyle},
	interval,
	linebreak::{Break, Unit},
	microtype,
	scene::{BlockLayout, LinkId},
	shaping::{MeasuredLayout, ShapedText, Span},
	style::Condition,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

/// Demerits for breaking a word with a hyphen, before the distance from the
/// word's edges is taken into account.
const HYPHEN_PENALTY: f64 = 50.0;

/// Demerits for splitting a word inside inline code, such as breaking
/// `identifier` between two letters. Code is set exactly as written, so it has
/// no hyphenation dictionary and often no word spaces to break at; every
/// boundary inside the run is offered instead. A break that separates tokens —
/// where a text editor's whole-word selection stops, as in `foo|=|bar()` — is
/// free; only a break that splits a word carries this cost, small enough that an
/// ordinary word space or a hyphenation point still wins when one is available.
pub(super) const CODE_BREAK_PENALTY: f64 = 10.0;

/// What the inline being prepared contributes to its styled run.
#[derive(Clone, Copy, Default)]
struct SpanFlags {
	/// The inline carries text, so it may join the run before it.
	text: bool,
	/// The inline before this one carried text.
	previous_text: bool,
	/// The run is a footnote reference's label.
	footnote_ref: bool,
}

/// Demerits for a hyphenation break, graded by how close it lands to either
/// edge of the word. A hyphen a character or two from the start or end reads as
/// a mistake rather than a convenience, so it should be worth avoiding even
/// when the line it produces is otherwise better.
pub(super) fn hyphen_penalty(before: usize, after: usize) -> f64 {
	const EDGE: usize = 5;
	let steps = EDGE.saturating_sub(before) + EDGE.saturating_sub(after);
	HYPHEN_PENALTY * (1.0 + 0.15 * steps as f64)
}
impl BlockContext<'_> {
	pub(super) fn prepare(
		&mut self,
		rich: &[Inline],
		size: f32,
		out: &mut BlockLayout,
	) -> Prepared {
		let mut p = Prepared {
			anchors: Vec::new(),
			images: BTreeMap::new(),
			image_indices: BTreeMap::new(),
			reading: String::new(),
			search_ranges: Vec::new(),
			mapping: Vec::new(),
			text: String::new(),
			spans: Vec::new(),
			link_ids: Vec::new(),
			link_occurrences: crate::document::inline_link_origins(rich),
			padding: Vec::new(),
			has_code: false,
			equation_links: BTreeMap::new(),
			math: BTreeMap::new(),
			notes: BTreeMap::new(),
			note_spans: BTreeMap::new(),
		};
		let mut semantic_offset = 0;
		let mut previous_text = false;
		let mut i = 0;
		while i < rich.len() {
			let inline = &rich[i];
			if let InlineKind::Anchor(anchor) = &inline.kind {
				p.anchors.push((p.text.len(), anchor.clone()));
				i += 1;
				continue;
			}
			let start = p.text.len();
			let reading_start = p.reading.len();
			// Consecutive references share one bracket pair and one comma, so
			// only their numbers stay clickable.
			let run = if matches!(inline.kind, InlineKind::FootnoteRef(_)) {
				footnote_run(rich, i)
			} else {
				i + 1
			};
			if run > i + 1 {
				footnote_group(&mut p, &rich[i..run]);
				// A footnote reference is never code, so its chip is unpadded.
				p.padding.push(CodePadding::default());
				p.mapping.push((
					start..p.text.len(),
					reading_start..p.reading.len(),
					false,
				));
				let len = crate::document::plain_text(&rich[i..run]).len();
				p.search_ranges.push((
					semantic_offset..semantic_offset + len,
					reading_start..p.reading.len(),
				));
				semantic_offset += len;
				i = run;
				previous_text = false;
				continue;
			}
			self.append_inline_reading(
				&mut p,
				inline,
				reading_start,
				&mut semantic_offset,
			);
			let mut style = inline.style.clone();
			let mut math_error_span = false;
			match &inline.kind {
				InlineKind::Anchor(_) => unreachable!(),
				InlineKind::Image(image) => {
					p.images.insert(start, (**image).clone());
					p.image_indices.insert(start, i);
					p.text.push('\u{fffc}');
				}
				InlineKind::Text(t) => p.text.push_str(t),
				InlineKind::FootnoteRef(reference) => {
					let label = reference.number.to_string();
					// The whole label is one link; `notes` carries only the
					// number's own range, which registers the return anchor.
					let at = start + 1;
					let id = LinkId::Inline(reference.occurrence);
					p.notes
						.insert(at, (reference.clone(), at + label.len(), id));
					p.note_spans.insert(start, reference.clone());
					p.text.push('[');
					p.text.push_str(&label);
					p.text.push(']');
				}
				InlineKind::LineBreak(_) => p.text.push('\n'),
				InlineKind::Math { latex, display } => {
					let formula = self.shaper.stylesheet.inline_run_link(
						&self.shaper.appearance,
						&style,
						false,
						false,
						inline.link.as_ref().map(|link| {
							crate::style::LinkKind::classify(link.as_str())
						}),
					);
					let fallback =
						self.shaper.stylesheet.math_fallback(&formula);
					let rule = self.shaper.stylesheet.rule(Condition::Math);
					let math_size = size * rule.size.unwrap_or(1.);
					let tags = display.then(|| {
						self.shaper.stylesheet.tag_align(fallback.chain)
					});
					let resolution = self.fields.equations.get(inline);
					let laid_out = crate::profile::span(
						crate::profile::Stage::Math,
						|| {
							if resolution.over_limit {
								return Err(
									"Equation exceeds the size budget".into()
								);
							}
							self.math.layout_numbered(
								resolution.latex.as_deref().unwrap_or(latex),
								tags,
								math_size,
								&fallback,
								resolution.start,
								|ch| {
									self.shaper
										.math_metrics(ch, math_size, &fallback)
								},
							)
						},
					);
					p.anchors.extend(
						resolution.anchors.iter().map(|a| (start, a.clone())),
					);
					match laid_out {
						Ok(m) => {
							if let Some(link) = &resolution.link {
								p.equation_links.insert(start, link.clone());
							}
							p.math.insert(start, m);
							p.text.push('\u{fffc}');
						}
						Err(error) => {
							let mut math_error = false;
							p.text.push_str(latex);
							// `["error"]` and `["math", "error"]` both apply.
							let show_error = self
								.shaper
								.stylesheet
								.element_rule(
									crate::style::chain_of(&[
										Condition::Math,
										Condition::Error,
									]),
									Condition::Error,
								)
								.show
								.unwrap_or(true);
							if show_error {
								let diagnostic =
									format!(" [Math error: {error}]");
								p.reading.push_str(&diagnostic);
								p.text.push_str(&diagnostic);
								math_error = true;
							}
							style.code = true;
							out.math_errors += 1;
							math_error_span = math_error;
						}
					}
				}
			}
			p.mapping.push((
				start..p.text.len(),
				reading_start..p.reading.len(),
				matches!(
					inline.kind,
					InlineKind::Math { .. } | InlineKind::Image(_)
				),
			));
			let text = matches!(inline.kind, InlineKind::Text(_));
			self.push_inline_span(
				&mut p,
				style,
				inline.link.clone(),
				start,
				size,
				SpanFlags {
					text,
					previous_text,
					footnote_ref: matches!(
						inline.kind,
						InlineKind::FootnoteRef(_)
					),
				},
			);
			if math_error_span && let Some(span) = p.spans.last_mut() {
				span.math_error = true;
			}
			previous_text = text;
			i += 1;
		}
		fill_code_padding(&mut p);
		p.link_ids = collect_link_ids(&p.spans);
		p
	}

	fn append_inline_reading(
		&self,
		p: &mut Prepared,
		inline: &Inline,
		reading_start: usize,
		semantic_offset: &mut usize,
	) {
		match &inline.kind {
			InlineKind::Anchor(_) => unreachable!(),
			// An image reads as its placeholder message while it loads or
			// after it fails, and as its `alt` once it draws.
			InlineKind::Image(image) => p.reading.push_str(
				&self
					.image_placeholder(image)
					.unwrap_or_else(|| image.alt.clone()),
			),
			InlineKind::Text(t) => p.reading.push_str(t),
			InlineKind::Math { latex, .. } => p.reading.push_str(latex),
			InlineKind::FootnoteRef(reference) => {
				p.reading.push_str(&format!("[{}]", reference.number));
			}
			InlineKind::LineBreak { .. } => p.reading.push('\n'),
		}
		let semantic =
			crate::document::plain_text(std::slice::from_ref(inline));
		let reading_end = if matches!(inline.kind, InlineKind::Image(_)) {
			p.reading.len()
		} else {
			reading_start + semantic.len()
		};
		p.search_ranges.push((
			*semantic_offset..*semantic_offset + semantic.len(),
			reading_start..reading_end,
		));
		*semantic_offset += semantic.len();
	}

	fn push_inline_span(
		&self,
		p: &mut Prepared,
		style: TextStyle,
		link: Option<crate::document::Link>,
		start: usize,
		size: f32,
		flags: SpanFlags,
	) {
		let SpanFlags {
			text,
			previous_text,
			footnote_ref,
		} = flags;
		// Invisible targets do not split a styled text run, but adjacent links
		// stay separate even when their addresses match.
		if text
			&& previous_text
			&& let Some(last) = p.spans.last_mut()
			&& last.style == style
			&& match (&last.link, &link) {
				(Some(a), Some(b)) => a.same_occurrence(b),
				(None, None) => true,
				_ => false,
			} {
			last.range.end = p.text.len();
			last.footnote_ref |= footnote_ref;
		} else {
			let padding = self.code_padding(&style, size, link.is_some());
			p.has_code |= style.code;
			p.spans.push(Span {
				range: start..p.text.len(),
				style,
				link,
				math_error: false,
				footnote_ref,
			});
			p.padding.push(CodePadding {
				sides: padding,
				..Default::default()
			});
		}
	}

	/// The padding an inline code chip adds around its run, in logical pixels
	/// in the canonical top, right, bottom, left order. Only rules that name
	/// `code` apply, so a containing block's own padding never reaches a chip.
	fn code_padding(
		&self,
		style: &TextStyle,
		size: f32,
		linked: bool,
	) -> [f32; 4] {
		if !style.code {
			return [0.0; 4];
		}
		let mut chain = self.shaper.appearance.chain;
		for condition in crate::style::text_conditions(style, linked) {
			chain = crate::style::chain_push(chain, condition);
		}
		self.shaper
			.stylesheet
			.element_rule(chain, Condition::Code)
			.padding
			.as_ref()
			.map_or([0.0; 4], |padding| padding.sides().map(|v| v * size))
	}

	pub(super) fn units(
		&mut self,
		p: &Prepared,
		size: f32,
		_sans: bool,
		hyphenate: bool,
		available: f32,
		typo: microtype::Typography,
	) -> Vec<Unit> {
		let (units, measured) =
			self.units_measured(p, size, _sans, hyphenate, available, typo);
		if let Some(measured) = measured {
			self.shaper.discard_measured(measured);
		}
		units
	}

	pub(super) fn units_measured(
		&mut self,
		p: &Prepared,
		size: f32,
		_sans: bool,
		hyphenate: bool,
		available: f32,
		typo: microtype::Typography,
	) -> (Vec<Unit>, Option<MeasuredLayout>) {
		let (mut clusters, measured) =
			crate::profile::span(crate::profile::Stage::ShapeClusters, || {
				self.shaper.measure_with_layout(&p.text, &p.spans, size)
			});
		clusters.sort_by_key(|c| c.range.start);
		let segmenter =
			icu_segmenter::LineSegmenter::new_auto(Default::default());
		let breaks: HashSet<usize> = segmenter.segment_str(&p.text).collect();
		// Where a word may be split, and how many characters would be left on
		// either side, which decides how much the break costs.
		let hyphens = hyphenation_candidates(p, hyphenate);
		let hyphen_width = if hyphens.is_empty() && !p.text.contains('\u{ad}') {
			0.
		} else {
			self.shaper.hyphen_width(size)
		};
		microtype::space_mixed_measurements(
			&mut clusters,
			&p.text,
			&p.spans,
			size,
		);
		let mut span_cursor = 0;
		let mut units = Vec::new();
		for (i, c) in clusters.iter().enumerate() {
			let code_span = p
				.has_code
				.then(|| {
					span_at(&p.spans, &mut span_cursor, c.range.start)
						.filter(|(_, span)| span.style.code)
						.map(|(index, _)| index)
				})
				.flatten();
			let t = &p.text[c.range.clone()];
			let whitespace = microtype::is_space(t);
			let hard = t.contains('\n');
			let soft_hyphen = t == "\u{ad}";
			let math = p.math.get(&c.range.start);
			let legal = breaks.contains(&c.range.end)
				|| microtype::quote_edge_break(&clusters, &p.text, i, size);
			// Only a boundary between two code characters belongs to the code
			// run. Its edges belong to the surrounding text, so the segmenter's
			// rules still decide them and a following comma or closing bracket
			// is never left to start the next line.
			let in_code = code_span.is_some_and(|index| {
				let span = &p.spans[index];
				c.range.end < span.range.end
					|| clusters.get(i + 1).is_some_and(|next| {
						p.spans.get(index + 1).is_some_and(|next_span| {
							next_span.style.code
								&& next_span.range.contains(&next.range.start)
						})
					})
			});
			let after = if hard {
				Some(Break::FORCED)
			} else if soft_hyphen {
				// The document asked for this break, so it carries only the
				// base cost of a hyphen.
				Some(Break {
					penalty: HYPHEN_PENALTY,
					hyphen_width,
					..Break::NORMAL
				})
			} else if let Some(&(before, after)) = hyphens.get(&c.range.end) {
				Some(Break {
					penalty: hyphen_penalty(before, after),
					hyphen_width,
					..Break::NORMAL
				})
			} else if legal {
				Some(Break::NORMAL)
			} else if in_code {
				// Inline code has its own breaking rule: a boundary between two
				// code characters is always legal. A token edge is free, the
				// way a whole-word selection stops there; a split inside a word
				// carries a small penalty that still prefers a real word space.
				Some(if splits_word(&p.text, c.range.end) {
					Break {
						penalty: CODE_BREAK_PENALTY,
						..Break::NORMAL
					}
				} else {
					Break::NORMAL
				})
			} else {
				None
			};
			let width = if hard || soft_hyphen {
				0.0
			} else if let Some(image) = p.images.get(&c.range.start) {
				self.image_size(image, available, size).0
			} else {
				math.map_or(c.width, |m| m.minimum_width())
			};
			// Measure the advance the line really draws, which is zero for a
			// soft hyphen and the box's own width for an image or formula.
			let (adjust, justifiable) =
				microtype::adjust(t, width, size, c.mixed, c.glyph_count, typo);
			// A code chip's horizontal padding is part of the advance the line
			// breaks against, but it is rigid, so `adjust` sees only the glyphs.
			let (pad, start_adjust, end_adjust) =
				code_span.map_or(([0.0; 4], 0.0, 0.0), |index| {
					p.padding[index].measured(
						c.range.start == p.spans[index].range.start,
						c.range.end >= p.spans[index].range.end,
					)
				});
			units.push(Unit {
				source: c.range.clone(),
				width: width + pad[1] + pad[3],
				stretch: adjust.stretch(),
				shrink: adjust.shrink(),
				start_adjust,
				end_adjust,
				justifiable,
				discard: whitespace,
				after,
			});
		}
		(units, measured)
	}

	#[expect(
		clippy::too_many_arguments,
		reason = "Text style and block geometry are independent layout inputs"
	)]
	pub(super) fn line_clusters(
		&mut self,
		p: &Prepared,
		range: Range<usize>,
		hyphen: bool,
		size: f32,
		sans: bool,
		available: f32,
		typo: microtype::Typography,
		measured: Option<MeasuredLayout>,
	) -> ShapedText {
		crate::profile::span(crate::profile::Stage::LineClusters, || {
			let mut clusters = if let Some(measured) = measured {
				self.shaper
					.finish_measured(&p.text, &p.spans, size, measured)
			} else {
				let mut text = p.text[range.clone()].to_string();
				if hyphen {
					text.push('-');
				}
				let first =
					p.spans.partition_point(|s| s.range.end <= range.start);
				let mut spans: Vec<Span> = p.spans[first..]
					.iter()
					.take_while(|s| s.range.start < range.end)
					.filter_map(|s| {
						let start = s.range.start.max(range.start);
						let end = s.range.end.min(range.end);
						(start < end).then(|| Span {
							range: start - range.start..end - range.start,
							style: s.style.clone(),
							link: s.link.clone(),
							math_error: s.math_error,
							footnote_ref: s.footnote_ref,
						})
					})
					.collect();
				if hyphen && let Some(s) = spans.last_mut() {
					s.range.end = text.len();
				}
				crate::profile::span(
					crate::profile::Stage::ShapeClusters,
					|| self.shaper.shape(&text, &spans, size, sans),
				)
			};
			for c in &mut clusters {
				c.range = (c.range.start + range.start).min(range.end)
					..(c.range.end + range.start).min(range.end);
				if let Some(image) = p.images.get(&c.range.start) {
					self.shape_image(c, image, available, size);
				}
				if let Some(m) = p.math.get(&c.range.start) {
					// Table probes need the intrinsic minimum. Only the final
					// display line expands to its containing column.
					(c.width, c.ascent, c.descent) = if let Some(col) =
						&m.column
					{
						(available.max(col.minimum), col.ascent, col.descent)
					} else {
						(m.body.width, m.body.ascent, m.body.descent)
					};
					c.background = (c.ascent, c.descent);
					c.baseline_shift = 0.;
					c.glyphs.end = c.glyphs.start;
				}
				if p.text.get(c.range.clone()) == Some("\u{ad}") {
					c.width = 0.0;
					c.glyphs.end = c.glyphs.start;
				}
			}
			// Mixed CJK and Latin spacing needs both neighbours, so a gap that a
			// line break separates is never inserted, and the punctuation at the
			// two ends of this line is compressed against the measure.
			microtype::space_mixed_scripts(
				&mut clusters,
				&p.text,
				&p.spans,
				size,
			);
			microtype::compress_line_edges(
				&mut clusters,
				&p.text,
				size,
				typo.cjk,
			);
			// The chip's horizontal padding widens the run and insets its glyphs,
			// while its vertical padding only expands the decoration.
			apply_line_code_padding(p, &mut clusters);
			clusters
		})
	}
}

fn fill_code_padding(p: &mut Prepared) {
	for (span, pad) in p.spans.iter().zip(&mut p.padding) {
		if !span.style.code {
			continue;
		}
		pad.left_half = p.text[..span.range.start]
			.chars()
			.next_back()
			.is_some_and(is_opening_punct);
		pad.right_half = p.text[span.range.end..]
			.chars()
			.next()
			.is_some_and(is_closing_punct);
	}
}

/// The span containing `start`, advancing a monotonic cursor over sorted spans.
fn span_at<'a>(
	spans: &'a [Span],
	cursor: &mut usize,
	start: usize,
) -> Option<(usize, &'a Span)> {
	while *cursor < spans.len() && spans[*cursor].range.end <= start {
		*cursor += 1;
	}
	let span = spans.get(*cursor)?;
	span.range.contains(&start).then_some((*cursor, span))
}

fn apply_line_code_padding(p: &Prepared, clusters: &mut ShapedText) {
	if !p.has_code {
		return;
	}
	let mut span_cursor = 0;
	let count = clusters.clusters.len();
	for i in 0..count {
		let start = clusters.clusters[i].range.start;
		let end = clusters.clusters[i].range.end;
		let Some((index, span)) = span_at(&p.spans, &mut span_cursor, start)
		else {
			continue;
		};
		if !span.style.code {
			continue;
		}
		let first = i == 0
			|| !span.range.contains(&clusters.clusters[i - 1].range.start);
		let last = i + 1 == count
			|| !span.range.contains(&clusters.clusters[i + 1].range.start);
		let pad = p.padding[index].painted(
			first,
			last,
			i == 0,
			i + 1 == count,
			start == span.range.start,
			end >= span.range.end,
		);
		if pad == [0.0; 4] {
			continue;
		}
		let c = &mut clusters.clusters[i];
		c.width += pad[1] + pad[3];
		c.background.0 += pad[0];
		c.background.1 += pad[2];
		clusters.glyphs.shift(c.glyphs.clone(), pad[3]);
	}
}

/// The link occurrence of each span. Every span of one link, including its
/// bold, code or image runs, shares the occurrence's identity; a
/// different link starts a new occurrence even when the address is identical.
fn collect_link_ids(spans: &[Span]) -> Vec<Option<LinkId>> {
	spans
		.iter()
		.map(|span| {
			span.link
				.as_ref()
				.map(|link| LinkId::Inline(link.occurrence()))
		})
		.collect()
}

/// Whether `c` is opening punctuation that hugs a following inline code run.
fn is_opening_punct(c: char) -> bool {
	matches!(
		c,
		'（' | '【'
			| '《'
			| '〈'
			| '「'
			| '『'
			| '“'
			| '‘'
			| '〔'
			| '［'
			| '('
			| '['
			| '{'
			| '｛'
			| '｟'
			| '〘'
			| '〝'
			| '〖'
			| '‹'
			| '«'
	)
}

/// Whether `c` is closing punctuation that hugs a preceding inline code run.
fn is_closing_punct(c: char) -> bool {
	matches!(
		c,
		'，' | '。'
			| '、'
			| '：'
			| '；'
			| '！'
			| '？'
			| '）'
			| '】'
			| '》'
			| '〉'
			| '」'
			| '』'
			| '”'
			| '’'
			| '〕'
			| '］'
			| ','
			| '.'
			| '!'
			| '?'
			| ';'
			| ':'
			| ')'
			| ']'
			| '}'
			| '．'
			| '｝'
			| '｠'
			| '〙'
			| '〟'
			| '〗'
			| '›'
			| '»'
			| '…'
	)
}

/// Whether the boundary at `at` falls inside a word, which is a split of an
/// identifier or a number rather than an edge between tokens.
fn splits_word(text: &str, at: usize) -> bool {
	let before = text[..at].chars().next_back();
	let after = text[at..].chars().next();
	before.is_some_and(is_word_char) && after.is_some_and(is_word_char)
}

/// Whether `c` is part of a word, matching the characters an editor's
/// double-click selection spans: letters, digits and underscore.
fn is_word_char(c: char) -> bool {
	c.is_alphanumeric() || c == '_'
}

/// The end of the footnote-reference run that starts at `start`: adjacent
/// references sharing one style, with any whitespace between them included
/// because it reads as part of the same citation group.
fn footnote_run(rich: &[Inline], start: usize) -> usize {
	let style = &rich[start].style;
	let mut end = start + 1;
	loop {
		let mut next = end;
		while rich.get(next).is_some_and(|i| {
			matches!(&i.kind, InlineKind::Anchor(_))
				|| matches!(&i.kind, InlineKind::Text(t) if t.trim().is_empty())
		}) {
			next += 1;
		}
		if let Some(note) = rich.get(next)
			&& matches!(note.kind, InlineKind::FootnoteRef(_))
			&& same_note_style(style, &note.style)
		{
			end = next + 1;
		} else {
			break;
		}
	}
	end
}

/// Whether two references read alike apart from the note they point at, which
/// is what lets them share one bracket pair.
fn same_note_style(a: &TextStyle, b: &TextStyle) -> bool {
	a == b
}

/// Draw a run of references as one `[1,2]` group: every number is its own link,
/// and the brackets and commas are not. The whole group shares one appearance,
/// so it takes a single span; `notes` gives each number's digit range.
fn footnote_group(p: &mut Prepared, run: &[Inline]) {
	let start = p.text.len();
	p.text.push('[');
	p.reading.push('[');
	let mut first = true;
	for inline in run {
		let reference = match &inline.kind {
			InlineKind::Anchor(anchor) => {
				p.anchors.push((p.text.len(), anchor.clone()));
				continue;
			}
			InlineKind::FootnoteRef(reference) => reference,
			_ => continue,
		};
		if !first {
			p.text.push(',');
			p.reading.push(',');
		}
		first = false;
		let label = reference.number.to_string();
		let at = p.text.len();
		let id = LinkId::Inline(reference.occurrence);
		p.notes
			.insert(at, (reference.clone(), at + label.len(), id));
		p.text.push_str(&label);
		p.reading.push_str(&label);
	}
	p.text.push(']');
	p.reading.push(']');
	p.spans.push(Span {
		range: start..p.text.len(),
		style: run[0].style.clone(),
		link: None,
		math_error: false,
		footnote_ref: true,
	});
}

fn hyphenation_candidates(
	p: &Prepared,
	hyphenate: bool,
) -> HashMap<usize, (usize, usize)> {
	let mut hyphens: HashMap<usize, (usize, usize)> = HashMap::new();
	if hyphenate {
		let mut word_start = None;
		for (i, c) in p
			.text
			.char_indices()
			.chain(std::iter::once((p.text.len(), ' ')))
		{
			if c.is_ascii_alphabetic() {
				word_start.get_or_insert(i);
			} else if let Some(start) = word_start.take() {
				// The run is ASCII, so byte and character counts agree.
				let word = &p.text[start..i];
				if word.len() >= 6
					&& !interval::containing(&p.spans, start, |s| &s.range)
						.is_some_and(|i| {
							p.spans[i].style.code || p.spans[i].link.is_some()
						}) {
					let mut offset = start;
					for syllable in
						hypher::hyphenate(word, hypher::Lang::English)
					{
						offset += syllable.len();
						if offset - start >= 2 && i - offset >= 3 {
							hyphens
								.insert(offset, (offset - start, i - offset));
						}
					}
				}
			}
		}
	}
	hyphens
}
