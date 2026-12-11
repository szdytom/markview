use super::*;
fn shaper() -> TextShaper {
	let mut s = TextShaper::new();
	s.font_context().collection = parley::fontique::Collection::new(
		parley::fontique::CollectionOptions {
			system_fonts: false,
			..Default::default()
		},
	);
	for (family, file) in [
		("Primary", "KaTeX_Main-Italic.ttf"),
		("Fallback", "KaTeX_AMS-Regular.ttf"),
	] {
		let data = ratex_katex_fonts::ttf_bytes(file).unwrap().into_owned();
		s.font_context().collection.register_fonts(
			data.into(),
			Some(parley::fontique::FontInfoOverride {
				family_name: Some(family),
				// KaTeX uses separate slanted outlines but labels them Normal.
				style: Some(if family == "Primary" {
					FontStyle::Italic
				} else {
					FontStyle::Normal
				}),
				..Default::default()
			}),
		);
	}
	let mut style = (*Stylesheet::bundled(false)).clone();
	style.merge(&Stylesheet::parse("format_version=4\nversion=1\n[[rule]]\nwhen=['em']\nfont=[{family='Primary',variant='italic'},{family='Fallback'}]").unwrap());
	s.set_stylesheet(Arc::new(style));
	s
}
#[test]
fn candidates_have_independent_real_faces_and_cluster_coverage() {
	let mut s = shaper();
	let appearance = s.stylesheet.inline(
		&s.appearance,
		&crate::document::TextStyle {
			italic: true,
			..Default::default()
		},
	);
	let appearance = TextAppearance {
		weight: 600,
		..appearance
	};
	let latin = s.choose_font("a", &appearance).unwrap();
	assert_eq!(latin.family, "Primary");
	assert_eq!(latin.style, FontStyle::Italic);
	let other = (0x20..0x3000)
		.filter_map(char::from_u32)
		.find(|c| {
			let primary = swash::FontRef::from_index(
				latin.font.data.data(),
				latin.font.index as usize,
			)
			.unwrap();
			primary.charmap().map(*c) == 0
				&& s.choose_font(&c.to_string(), &appearance)
					.is_some_and(|f| f.family == "Fallback")
		})
		.expect("the AMS fixture has symbols absent from Main Italic");
	let fallback = s.choose_font(&other.to_string(), &appearance).unwrap();
	assert_eq!(fallback.family, "Fallback");
	assert_eq!(fallback.style, FontStyle::Normal);
	let text = format!("a{other}");
	let clusters = s.shape(
		&text,
		&[Span {
			link: None,
			math_error: false,
			footnote_ref: false,
			range: 0..text.len(),
			style: crate::document::TextStyle {
				italic: true,
				..Default::default()
			},
		}],
		18.,
		false,
	);
	assert!(
		clusters.glyphs.iter(clusters[0].glyphs.clone()).all(|g| g
			.font
			.data
			.id()
			== latin.font.data.id())
	);
	assert!(
		clusters
			.glyphs
			.iter(clusters.last().unwrap().glyphs.clone())
			.all(|g| g.font.data.id() == fallback.font.data.id())
	);
	// A candidate must cover the entire combining cluster, never just its base.
	if let Some(face) = s.choose_font("a\u{301}", &appearance) {
		let font = swash::FontRef::from_index(
			face.font.data.data(),
			face.font.index as usize,
		)
		.unwrap();
		assert_ne!(font.charmap().map('a'), 0);
		assert_ne!(font.charmap().map('\u{301}'), 0);
	}
}
#[test]
fn unavailable_variant_and_family_are_skipped_but_weight_is_matched() {
	let mut s = shaper();
	let appearance = TextAppearance {
		font: vec![
			Font {
				family: "Missing".into(),
				variant: Variant::Normal,
				weight: None,
				min_weight: None,
				synthetic_italic: false,
				synthetic_bold: false,
			},
			Font {
				family: "Fallback".into(),
				variant: Variant::Italic,
				weight: None,
				min_weight: None,
				synthetic_italic: false,
				synthetic_bold: false,
			},
			Font {
				family: "Primary".into(),
				variant: Variant::Italic,
				weight: Some(700),
				min_weight: None,
				synthetic_italic: false,
				synthetic_bold: false,
			},
			Font {
				family: "Fallback".into(),
				variant: Variant::Normal,
				weight: Some(400),
				min_weight: None,
				synthetic_italic: false,
				synthetic_bold: false,
			},
		],
		..Default::default()
	};
	let face = s.choose_font("a", &appearance).unwrap();
	assert_eq!(face.family, "Primary");
	assert_eq!(face.weight, 400);
	assert_eq!(face.style, FontStyle::Italic);
}

#[test]
fn font_choices_are_scoped_and_invalidated_with_stylesheet() {
	let mut s = shaper();
	let appearance = s.stylesheet.inline(
		&s.appearance,
		&TextStyle {
			italic: true,
			..Default::default()
		},
	);
	assert_eq!(s.choose_font("a", &appearance).unwrap().family, "Primary");
	let index = s.resolve_fonts(&appearance);
	assert!(s.font_sets[index].choices.contains_key("a"));
	let missing = "\u{10ffff}";
	assert!(s.choose_font(missing, &appearance).is_none());
	assert_eq!(s.font_sets[index].choices.get(missing), Some(&None));
	let mut other = appearance.clone();
	other.font = vec![Font {
		family: "Fallback".into(),
		variant: Variant::Normal,
		weight: None,
		min_weight: None,
		synthetic_italic: false,
		synthetic_bold: false,
	}];
	assert_ne!(index, s.resolve_fonts(&other));
	let mut style = (*s.stylesheet).clone();
	style.merge(
		&Stylesheet::parse(
			"format_version=4\nversion=1\n[[fontdef]]\nid='Primary'\nlookfor=['Missing']",
		)
		.unwrap(),
	);
	s.set_stylesheet(Arc::new(style));
	assert!(s.font_sets.is_empty());
	assert!(s.faces.is_empty());
	// The stale chain is gone, so "a" resolves afresh; the collection scan
	// may supply whichever face it likes, since the fontdef no longer does.
	assert!(s.choose_font("a", &appearance).is_some());
}

#[test]
fn font_choice_cache_is_bounded() {
	let mut set = FontSet::default();
	for i in 0..5000 {
		assert_eq!(set.choose(&format!("word{i}")), None);
	}
	assert_eq!(set.choices.len(), 4096);
	let mut set = FontSet::default();
	set.choose(&"a".repeat(129));
	assert!(set.choices.is_empty());
}

#[test]
fn cached_choices_preserve_contextual_shaping() {
	let mut s = shaper();
	for text in [
		"office affine",
		"a\u{301} a\u{200d}",
		"中文 English",
		"مرحبا بالعالم",
		"אבג abc",
		"👩‍💻",
	] {
		for set in &mut s.font_sets {
			set.choices.clear();
		}
		let spans = [Span {
			link: None,
			range: 0..text.len(),
			math_error: false,
			footnote_ref: false,
			style: TextStyle {
				italic: true,
				..Default::default()
			},
		}];
		let cold = s.shape(text, &spans, 18., false);
		let warm = s.shape(text, &spans, 18., false);
		assert_eq!(cold.len(), warm.len());
		for (a, b) in cold.iter().zip(&warm) {
			assert_eq!(
				(&a.range, a.rtl, a.width, a.ascent, a.descent),
				(&b.range, b.rtl, b.width, b.ascent, b.descent)
			);
			assert_eq!(a.glyphs.len(), b.glyphs.len());
			for (a, b) in cold
				.glyphs
				.iter(a.glyphs.clone())
				.zip(warm.glyphs.iter(b.glyphs.clone()))
			{
				assert_eq!(
					(
						a.font.data.id(),
						a.font.index,
						a.id,
						a.size,
						a.x,
						a.y,
						&a.coords
					),
					(
						b.font.data.id(),
						b.font.index,
						b.id,
						b.size,
						b.x,
						b.y,
						&b.coords
					)
				);
			}
		}
	}
}

#[test]
fn explicit_regular_fallback_survives_bold_and_missing_primary() {
	let mut s = shaper();
	let mut appearance = TextAppearance {
		weight: 700,
		font: vec![
			Font {
				family: "Missing".into(),
				variant: Variant::Normal,
				weight: None,
				min_weight: None,
				synthetic_italic: false,
				synthetic_bold: false,
			},
			Font {
				family: "Fallback".into(),
				variant: Variant::Normal,
				weight: None,
				min_weight: None,
				synthetic_italic: false,
				synthetic_bold: false,
			},
		],
		..Default::default()
	};
	// No face covers the intercalate sign at weight 700, not even after the
	// collection scan, so the choice is none and the warning fires.
	assert!(s.choose_font("\u{2A0E}", &appearance).is_none());
	let unavailable = s.resolve_fonts(&appearance);
	assert!(s.fallback_warning(unavailable, "\u{fffc}").is_none());
	assert!(s.fallback_warning(unavailable, "\n").is_none());
	let warning = s.fallback_warning(unavailable, "\u{2A0E}\u{1b}").unwrap();
	assert!(warning.contains("U+2A0E U+001B"));
	assert!(!warning.contains('\u{1b}'));
	assert!(warning.contains("weight 700"));
	assert!(warning.contains("Available faces: [\"Fallback\" (weight 400)]"));
	assert!(s.fallback_warning(unavailable, "B").is_none());
	// Reflows reset choices, but must not repeat terminal warnings.
	s.set_stylesheet(s.stylesheet.clone());
	let unavailable = s.resolve_fonts(&appearance);
	assert!(s.fallback_warning(unavailable, "A").is_none());
	appearance.font[1].weight = Some(400);
	let face = s.choose_font("A", &appearance).unwrap();
	assert_eq!(face.family, "Fallback");
	assert_eq!(face.weight, 400);
	assert_eq!(s.warned_fallbacks.len(), 1);
}

#[test]
fn fallback_warnings_are_bounded_and_allow_new_candidate_sets() {
	let mut s = shaper();
	for i in 0..80 {
		let appearance = TextAppearance {
			font: vec![Font {
				family: format!("Missing{i}"),
				variant: Variant::Normal,
				weight: None,
				min_weight: None,
				synthetic_italic: false,
				synthetic_bold: false,
			}],
			..Default::default()
		};
		let fonts = s.resolve_fonts(&appearance);
		let warning = s.fallback_warning(fonts, "\u{10ffff}");
		assert_eq!(warning.is_some(), i < 64);
		if i == 63 {
			assert!(
				warning
					.unwrap()
					.contains("Further font fallback warnings suppressed")
			);
		}
	}
	assert_eq!(s.warned_fallbacks.len(), 64);
}

#[test]
fn shaping_warns_only_when_configured_candidates_are_exhausted() {
	let mut s = shaper();
	s.appearance.font = vec![Font {
		family: "Fallback".into(),
		variant: Variant::Normal,
		weight: Some(400),
		min_weight: None,
		synthetic_italic: false,
		synthetic_bold: false,
	}];
	s.shape("A", &[], 18., false);
	assert!(s.warned_fallbacks.is_empty());
	s.shape("\u{10ffff}", &[], 18., false);
	assert_eq!(s.warned_fallbacks.len(), 1);
	s.shape("\u{10ffff}", &[], 18., false);
	assert_eq!(s.warned_fallbacks.len(), 1);
}

#[test]
fn a_selected_cjk_variant_supplies_the_configured_face() {
	// The bundled stylesheet defines `serif[cjk]` once per convention, and
	// `resolve_fontdefs` keeps only the selected one. A reader who picks SC, TC
	// or JP therefore gets their configured CJK family. The families are
	// registered fixtures, so the test does not depend on which fonts a machine
	// happens to have installed.
	let variants = [
		(
			crate::style::CjkType::Sc,
			"Noto Serif CJK SC",
			"KaTeX_Main-Regular.ttf",
		),
		(
			crate::style::CjkType::Tc,
			"Noto Serif CJK TC",
			"KaTeX_SansSerif-Regular.ttf",
		),
		(
			crate::style::CjkType::Jp,
			"Noto Serif CJK JP",
			"KaTeX_Typewriter-Regular.ttf",
		),
	];
	let mut s = TextShaper::new();
	s.font_context().collection = parley::fontique::Collection::new(
		parley::fontique::CollectionOptions {
			system_fonts: false,
			..Default::default()
		},
	);
	for (_, family, file) in variants {
		let data = ratex_katex_fonts::ttf_bytes(file).unwrap().into_owned();
		s.font_context().collection.register_fonts(
			data.into(),
			Some(parley::fontique::FontInfoOverride {
				family_name: Some(family),
				..Default::default()
			}),
		);
	}
	for (cjk, family, _) in variants {
		let mut sheet = (*Stylesheet::bundled(false)).clone();
		sheet.set_cjk_type(cjk);
		s.set_stylesheet(Arc::new(sheet));
		let appearance = s.appearance.clone();
		let index = s.resolve_fonts(&appearance);
		assert_eq!(
			s.font_sets[index]
				.faces
				.first()
				.map(|face| face.family.as_str()),
			Some(family),
			"{cjk:?} did not resolve its configured face"
		);
	}
	// Turning the variant off is deliberate rather than a gap: no configured
	// face covers CJK, so the shaper reports that and the system fallback in
	// layout takes over. The desktop reader selects a variant by default.
	let mut sheet = (*Stylesheet::bundled(false)).clone();
	sheet.set_cjk_type(crate::style::CjkType::None);
	s.set_stylesheet(Arc::new(sheet));
	let appearance = s.appearance.clone();
	let index = s.resolve_fonts(&appearance);
	assert!(s.font_sets[index].faces.is_empty());
}

#[test]
fn a_synthetic_italic_candidate_keeps_an_upright_face() {
	let mut s = shaper();
	let appearance = |synthetic_italic| TextAppearance {
		font: vec![Font {
			family: "Fallback".into(),
			variant: Variant::Italic,
			weight: None,
			min_weight: None,
			synthetic_italic,
			synthetic_bold: false,
		}],
		..Default::default()
	};
	// The fixture family ships one upright face. Without the opt-in the
	// candidate is skipped, as before; with it the shaper keeps the face and
	// records that the renderer must shear its outline.
	let without = s.choose_font("A", &appearance(false)).unwrap();
	assert_ne!(without.family, "Fallback");
	assert!(!without.synthetic_italic);
	let face = s.choose_font("A", &appearance(true)).unwrap();
	assert_eq!(face.family, "Fallback");
	assert_eq!(face.style, FontStyle::Normal);
	assert!(face.synthetic_italic);
	s.appearance.font = appearance(true).font;
	let clusters = s.shape("A", &[], 18., false);
	let glyphs: Vec<_> = clusters
		.iter()
		.flat_map(|c| clusters.glyphs.iter(c.glyphs.clone()))
		.collect();
	assert!(!glyphs.is_empty());
	assert!(glyphs.iter().all(|g| g.synthetic_italic));
}

#[test]
fn bundled_emphasis_shears_cjk_but_keeps_a_real_latin_italic() {
	let mut s = TextShaper::new();
	let appearance = s.stylesheet.inline(
		&s.appearance,
		&TextStyle {
			italic: true,
			..Default::default()
		},
	);
	// A CJK family has no italic, so the bundled `em` rule opts into shear.
	let han = s.choose_font("中", &appearance).unwrap();
	assert_eq!(han.family, "Noto Serif CJK SC");
	assert!(han.synthetic_italic);
	// The Latin family does have one, so no shear is invented.
	let latin = s.choose_font("a", &appearance).unwrap();
	assert!(!latin.synthetic_italic);
	assert_eq!(latin.style, FontStyle::Italic);
}

#[test]
fn bundled_emphasis_prefers_upright_wenkai_only_for_sc() {
	use crate::style::CjkType;

	for theme in ["light", "blueprint", "print"] {
		for cjk in [CjkType::Sc, CjkType::Tc, CjkType::Jp, CjkType::None] {
			let mut s = TextShaper::new();
			// Register known Han coverage under WenKai's family name.
			for (data, weight) in [
				(
					include_bytes!(
						"../../tests/fonts/NotoSerifCJKsc-Regular-subset.otf"
					)
					.as_slice(),
					400.,
				),
				(
					include_bytes!(
						"../../tests/fonts/NotoSerifCJKsc-Bold-subset.otf"
					)
					.as_slice(),
					500.,
				),
			] {
				s.font_context().collection.register_fonts(
					parley::fontique::Blob::new(Arc::new(data)),
					Some(parley::fontique::FontInfoOverride {
						family_name: Some("LXGW WenKai"),
						weight: Some(FontWeight::new(weight)),
						..Default::default()
					}),
				);
			}
			let mut sheet = (*Stylesheet::builtin()).clone();
			sheet.merge(&Stylesheet::named_rules(theme).unwrap());
			sheet.set_cjk_type(cjk);
			s.set_stylesheet(Arc::new(sheet));
			for bold in [false, true] {
				let appearance = s.stylesheet.inline(
					&s.appearance,
					&TextStyle {
						italic: true,
						bold,
						..Default::default()
					},
				);
				let index = s.resolve_fonts(&appearance);
				assert_eq!(
					s.font_sets[index]
						.faces
						.iter()
						.any(|f| f.family == "LXGW WenKai"),
					cjk == CjkType::Sc,
					"{theme} {cjk:?} bold={bold}",
				);
				if cjk == CjkType::Sc {
					let han = s.choose_font("中", &appearance).unwrap();
					assert_eq!(han.family, "LXGW WenKai");
					assert_eq!(han.style, FontStyle::Normal);
					assert_eq!(han.weight, if bold { 500 } else { 400 });
					assert!(!han.synthetic_italic);
					if !bold {
						let latin = s.choose_font("a", &appearance).unwrap();
						assert_eq!(latin.style, FontStyle::Italic);
						assert!(!latin.synthetic_italic);
					}
				}
			}
		}
	}
}

#[test]
fn italic_emphasis_slants_wenkai_body_text() {
	use crate::style::CjkType;

	let mut shaper = shaper();
	let wenkai = "LXGW WenKai";
	shaper.font_context().collection.register_fonts(
		parley::fontique::Blob::new(Arc::new(
			include_bytes!(
				"../../tests/fonts/NotoSerifCJKsc-Regular-subset.otf"
			)
			.as_slice(),
		)),
		Some(parley::fontique::FontInfoOverride {
			family_name: Some(wenkai),
			..Default::default()
		}),
	);
	let mut sheet = (*Stylesheet::bundled(false)).clone();
	sheet.set_cjk_type(CjkType::Sc);
	let font_overrides = [
		("serif".into(), "Primary".into()),
		("serif[cjk]".into(), wenkai.into()),
	];
	sheet.apply_font_overrides(&font_overrides).unwrap();
	let emphasis = TextStyle {
		italic: true,
		..Default::default()
	};
	shaper.set_stylesheet(Arc::new(sheet.clone()));
	let body = shaper
		.stylesheet
		.text(&shaper.appearance, crate::style::Condition::Body);
	let plain = shaper.choose_font("中", &body).unwrap();
	assert_eq!(plain.family, wenkai);
	assert!(!plain.synthetic_italic);
	let appearance = shaper.stylesheet.inline(&body, &emphasis);
	let upright = shaper.choose_font("中", &appearance).unwrap();
	assert_eq!(upright.family, wenkai);
	assert!(!upright.synthetic_italic);

	sheet.merge(&Stylesheet::named_rules("italic-emphasis").unwrap());
	sheet.apply_font_overrides(&font_overrides).unwrap();
	shaper.set_stylesheet(Arc::new(sheet));
	let appearance = shaper.stylesheet.inline(&body, &emphasis);
	let han = shaper.choose_font("中", &appearance).unwrap();
	assert_eq!(han.family, wenkai);
	assert!(han.synthetic_italic);
	let latin = shaper.choose_font("a", &appearance).unwrap();
	assert_eq!(latin.family, "Primary");
	assert_eq!(latin.style, FontStyle::Italic);
	assert!(!latin.synthetic_italic);
}

#[test]
fn regularscript_uses_the_first_available_kai_family() {
	let families = ["LXGW WenKai", "KaiTi", "STKaiti", "Kaiti SC"];
	for first in 0..families.len() {
		let mut s = TextShaper::new();
		for family in &families[first..] {
			s.font_context().collection.register_fonts(
				parley::fontique::Blob::new(Arc::new(
					include_bytes!(
						"../../tests/fonts/NotoSerifCJKsc-Regular-subset.otf"
					)
					.as_slice(),
				)),
				Some(parley::fontique::FontInfoOverride {
					family_name: Some(family),
					..Default::default()
				}),
			);
		}
		let appearance = s.stylesheet.inline(
			&s.appearance,
			&TextStyle {
				italic: true,
				..Default::default()
			},
		);
		let han = s.choose_font("中", &appearance).unwrap();
		assert_eq!(han.family, families[first]);
		assert_eq!(han.style, FontStyle::Normal);
		assert!(!han.synthetic_italic);
	}
}

#[test]
fn emoji_presentation_follows_the_unicode_defaults() {
	for emoji in [
		"\u{2705}",  // WHITE HEAVY CHECK MARK, `Emoji_Presentation=Yes`
		"\u{274c}",  // CROSS MARK
		"\u{2b50}",  // WHITE MEDIUM STAR
		"\u{1f600}", // GRINNING FACE
		"\u{1f469}\u{200d}\u{1f4bb}", // WOMAN TECHNOLOGIST
		"\u{1f1e8}\u{1f1f3}", // REGIONAL INDICATOR pair
		"1\u{fe0f}\u{20e3}", // KEYCAP: the selector decides
		"\u{26a0}\u{fe0f}", // WARNING SIGN with VS16
		"\u{a9}\u{fe0f}", // COPYRIGHT SIGN with VS16
	] {
		assert!(prefers_emoji(emoji), "{emoji:?}");
	}
	for text in [
		"\u{26a0}", // WARNING SIGN defaults to text presentation
		"\u{2764}", // HEAVY BLACK HEART
		"\u{2714}", // HEAVY CHECK MARK
		"\u{a9}",   // COPYRIGHT SIGN
		"\u{2122}", // TRADE MARK SIGN
		"\u{27a1}", // BLACK RIGHTWARDS ARROW
		"1",        // Keycap bases and components are not Emoji by default
		"1\u{20e3}",
		"#",
		"a",
		"中",
		"\u{2705}\u{fe0e}", // A VS15 overrides the default
	] {
		assert!(!prefers_emoji(text), "{text:?}");
	}
}

#[test]
fn the_marked_emoji_face_wins_only_for_emoji_clusters() {
	let mut s = TextShaper::new();
	let mut sheet = (*Stylesheet::bundled(false)).clone();
	// The marked face comes first, so only the Emoji group can explain a
	// text cluster that still takes a later candidate.
	sheet.merge(
		&Stylesheet::parse(concat!(
			"format_version=4\nversion=1\n",
			"[[fontdef]]\nid='first'\nemoji=true\nlookfor=['Noto Color Emoji']\n",
			"[[rule]]\nwhen=['body']\n",
			"font=[{family='first',weight=400},{family='serif'},{family='serif[cjk]'}]",
		))
		.unwrap(),
	);
	s.set_stylesheet(Arc::new(sheet));
	let appearance = s.appearance.clone();
	let family = |s: &mut TextShaper, text: &str| {
		s.choose_font(text, &appearance).unwrap().family
	};
	assert_eq!(family(&mut s, "1"), "Noto Serif");
	assert_eq!(family(&mut s, "\u{26a0}"), "Noto Serif CJK SC");
	assert_eq!(family(&mut s, "\u{2705}"), "Noto Color Emoji");
	assert_eq!(family(&mut s, "\u{26a0}\u{fe0f}"), "Noto Color Emoji");
}

#[test]
fn the_bundled_emoji_face_beats_a_text_candidate_covering_the_cluster() {
	let mut s = TextShaper::new();
	let appearance = s.appearance.clone();
	let family = |s: &mut TextShaper, text: &str| {
		s.choose_font(text, &appearance).unwrap().family
	};
	// The bundled body list names the Emoji face last, and the pinned Noto
	// Serif CJK face covers U+26A0 by itself, so only the Emoji group can
	// explain the styled variant.
	assert_eq!(family(&mut s, "\u{26a0}"), "Noto Serif CJK SC");
	assert_eq!(family(&mut s, "\u{26a0}\u{fe0e}"), "Noto Serif CJK SC");
	assert_eq!(family(&mut s, "\u{26a0}\u{fe0f}"), "Noto Color Emoji");
}

#[test]
fn cjk_medium_matches_regular_in_the_same_candidate_when_unavailable() {
	for medium_available in [false, true] {
		let mut shaper = TextShaper::new();
		if !medium_available {
			// This collection deliberately omits the committed Medium face.
			shaper.font_context().collection =
				parley::fontique::Collection::new(
					parley::fontique::CollectionOptions {
						system_fonts: false,
						..Default::default()
					},
				);
			for data in [
				include_bytes!("../../tests/fonts/NotoSans-Regular-subset.otf")
					.as_slice(),
				include_bytes!(
					"../../tests/fonts/NotoSansCJKsc-Regular-subset.otf"
				)
				.as_slice(),
			] {
				shaper.font_context().collection.register_fonts(
					parley::fontique::Blob::new(Arc::new(data)),
					None,
				);
			}
		}
		let mut sheet = (*Stylesheet::bundled(false)).clone();
		sheet.set_cjk_type(crate::style::CjkType::Sc);
		sheet.merge(&Stylesheet::parse("format_version=4\nversion=1\n[[rule]]\nwhen=['ui']\nfont=[{family='sans-serif'},{family='sans-serif[cjk]',min_weight=500},{family='emoji',weight=400}]").unwrap());
		shaper.set_stylesheet(Arc::new(sheet));
		let appearance = shaper
			.stylesheet
			.text(&TextAppearance::default(), Condition::Ui);
		let cjk = shaper.choose_font("中", &appearance).unwrap();
		assert_eq!(cjk.weight, if medium_available { 500 } else { 400 });
		assert!(cjk.family.contains("CJK"));
		assert_eq!(shaper.choose_font("a", &appearance).unwrap().weight, 400);
	}
}

fn register_distant_face(shaper: &mut TextShaper, family: &str, file: &str) {
	let data = ratex_katex_fonts::ttf_bytes(file).unwrap().into_owned();
	shaper.font_context().collection.register_fonts(
		data.into(),
		Some(parley::fontique::FontInfoOverride {
			family_name: Some(family),
			..Default::default()
		}),
	);
}

fn italic_appearance(shaper: &TextShaper) -> TextAppearance {
	shaper.stylesheet.inline(
		&shaper.appearance,
		&crate::document::TextStyle {
			italic: true,
			..Default::default()
		},
	)
}

#[test]
fn a_cluster_no_configured_face_covers_is_scanned_from_the_collection() {
	let mut shaper = shaper();
	// Registered first so enumeration order alone would pick it; the scan
	// must prefer the face whose weight matches the appearance.
	register_distant_face(&mut shaper, "DistantBold", "KaTeX_Main-Bold.ttf");
	register_distant_face(&mut shaper, "Distant", "KaTeX_Main-Regular.ttf");
	let appearance = italic_appearance(&shaper);
	// The stack has no face for the cluster and it is not a configured
	// family, so only the collection scan can supply one.
	let scanned = shaper.choose_font("\u{27FA}", &appearance).unwrap();
	assert_eq!(scanned.family, "Distant");
	assert_eq!(scanned.weight, 400);
	assert_eq!(scanned.style, FontStyle::Normal);
}

#[test]
fn a_scanned_face_matches_the_wanted_weight() {
	let mut shaper = shaper();
	register_distant_face(&mut shaper, "DistantBold", "KaTeX_Main-Bold.ttf");
	register_distant_face(&mut shaper, "Distant", "KaTeX_Main-Regular.ttf");
	let mut sheet = (*Stylesheet::bundled(false)).clone();
	sheet.merge(&Stylesheet::parse("format_version=4\nversion=1\n[[rule]]\nwhen=['strong']\nfont=[{family='Primary'}]\nweight=700").unwrap());
	shaper.set_stylesheet(Arc::new(sheet));
	let appearance = shaper.stylesheet.inline(
		&shaper.appearance,
		&crate::document::TextStyle {
			bold: true,
			..Default::default()
		},
	);
	assert_eq!(
		shaper.choose_font("\u{27FA}", &appearance).unwrap().family,
		"DistantBold"
	);
}

#[test]
fn a_cluster_the_collection_cannot_cover_still_warns_after_the_scan() {
	let mut shaper = shaper();
	let appearance = italic_appearance(&shaper);
	// No fixture covers the intercalate sign, so even the scan finds nothing.
	assert!(shaper.choose_font("\u{2A0E}", &appearance).is_none());
	let index = shaper.resolve_fonts(&appearance);
	let warning = shaper.fallback_warning(index, "\u{2A0E}").unwrap();
	assert!(warning.contains("whole collection"), "{warning}");
}

#[test]
fn scanned_weight_is_independent_of_previous_clusters() {
	for text in ["⟺", "§⟺"] {
		let mut shaper = shaper();
		register_distant_face(
			&mut shaper,
			"DistantBold",
			"KaTeX_Main-Bold.ttf",
		);
		register_distant_face(&mut shaper, "Distant", "KaTeX_Main-Regular.ttf");
		let appearance = TextAppearance {
			font: vec![Font {
				family: "Missing".into(),
				variant: Variant::Normal,
				weight: None,
				min_weight: None,
				synthetic_italic: false,
				synthetic_bold: false,
			}],
			weight: 700,
			..Default::default()
		};
		for cluster in text.graphemes(true) {
			let face = shaper.choose_font(cluster, &appearance).unwrap();
			// Only the regular face covers `§`; it must not capture `⟺`.
			assert_eq!(face.weight, if cluster == "§" { 400 } else { 700 });
		}
	}
}

#[test]
fn scanned_faces_are_reused_when_choice_cache_is_full() {
	for count in [4095, 4096] {
		let mut shaper = shaper();
		register_distant_face(&mut shaper, "Distant", "KaTeX_Main-Regular.ttf");
		let appearance = italic_appearance(&shaper);
		let set = shaper.resolve_fonts(&appearance);
		for i in 0..count {
			shaper.font_sets[set]
				.choices
				.insert(format!("missing-{i}"), None);
		}
		shaper.choose_font("⟺", &appearance).unwrap();
		let faces = shaper.font_sets[set].faces.len();
		for _ in 0..10 {
			shaper.choose_font("⟺", &appearance).unwrap();
			shaper.choose_font("⟹", &appearance).unwrap();
		}
		assert_eq!(shaper.font_sets[set].faces.len(), faces);
		assert_eq!(shaper.font_sets[set].choices.len(), 4096);
		if count == 4095 {
			assert!(shaper.font_sets[set].choices["⟺"].is_some());
		}
	}
}

#[test]
fn scanned_choices_do_not_retain_long_text() {
	let mut shaper = shaper();
	register_distant_face(&mut shaper, "Distant", "KaTeX_Main-Regular.ttf");
	let appearance = italic_appearance(&shaper);
	let text = "⟺".repeat(43);
	shaper.choose_font(&text, &appearance).unwrap();
	let set = shaper.resolve_fonts(&appearance);
	assert!(shaper.font_sets[set].choices.is_empty());
	assert!(shaper.fallbacks.is_empty());
}

#[test]
fn math_fallback_does_not_apply_the_math_size_twice() {
	let mut s = TextShaper::new();
	let mut style = (*Stylesheet::bundled(false)).clone();
	style.merge(
		&Stylesheet::parse(
			"format_version=4\nversion=1\n[[rule]]\nwhen=['math']\nsize=2",
		)
		.unwrap(),
	);
	s.set_stylesheet(Arc::new(style));
	let appearance = s.stylesheet.math_fallback(&s.appearance);
	// The caller already multiplied the formula's size by `[math]`'s.
	let (draws, _, _) = s.math_fallback("车", 40.0, 0.0, 0.0, &appearance);
	let glyph = draws
		.iter()
		.find_map(|draw| match draw {
			Draw::Glyph(glyph) => Some(glyph),
			_ => None,
		})
		.expect("the pinned CJK face draws the character");
	assert!((glyph.size - 40.0).abs() < 0.01, "{}", glyph.size);
}

#[test]
fn synthetic_bold_is_opt_in_and_preserves_real_bold() {
	let sheet = Stylesheet::parse("format_version=4\nversion=1\n[[rule]]\nwhen=['body']\nfont=[{family='Fallback',synthetic_bold=true}]\nweight=600").unwrap();
	let mut s = shaper();
	let mut appearance = TextAppearance {
		font: sheet
			.rule(crate::style::Condition::Body)
			.font
			.clone()
			.unwrap(),
		weight: 600,
		..Default::default()
	};
	for (weight, enabled, expected) in [
		(400, true, false),
		(500, true, false),
		(600, false, false),
		(600, true, true),
		(700, true, true),
	] {
		appearance.weight = weight;
		appearance.font[0].synthetic_bold = enabled;
		let face = s.choose_font("A", &appearance).unwrap();
		assert_eq!(face.synthetic_bold, expected);
	}
	appearance.font[0].variant = Variant::Italic;
	appearance.font[0].synthetic_italic = true;
	s.appearance = appearance.clone();
	let clusters = s.shape("A", &[], 22., false);
	let glyphs: Vec<_> = clusters
		.iter()
		.flat_map(|c| clusters.glyphs.iter(c.glyphs.clone()))
		.collect();
	assert!(!glyphs.is_empty());
	assert!(
		glyphs
			.iter()
			.all(|g| g.synthetic_bold && g.synthetic_italic)
	);
	s.font_context().collection.register_fonts(
		ratex_katex_fonts::ttf_bytes("KaTeX_Main-Bold.ttf")
			.unwrap()
			.into_owned()
			.into(),
		Some(parley::fontique::FontInfoOverride {
			family_name: Some("RealBold"),
			..Default::default()
		}),
	);
	appearance.font[0].family = "RealBold".into();
	appearance.font[0].variant = Variant::Normal;
	let face = s.choose_font("A", &appearance).unwrap();
	assert_eq!(face.weight, 700);
	assert!(!face.synthetic_bold);
}
