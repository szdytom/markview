use super::*;
use std::fs;
#[test]
fn stylesheet_lists_migrate_merge_and_preserve_personal_preferences() {
	let tmp = crate::test_support::TestDir::new();
	let path = tmp.path().join("settings.toml");
	fs::write(
		&path,
		"# Preferences\ntheme='dark'\nfont_size=23\nwidth=900\n",
	)
	.unwrap();
	let (mut store, warning) = SettingsStore::load(Some(path.clone()));
	assert!(warning.is_none());
	assert_eq!(store.settings().style, Some(vec!["dark".into()]));
	let mut ui = store.settings();
	ui.style = Some(vec!["paper".into(), "dark".into()]);
	store.changed(&ui, Some(Setting::Theme));
	fs::write(
		&path,
		"# Preferences\ntheme='light'\nstyle=['external']\nfont_size=25\nwidth=960\n",
	)
	.unwrap();
	store.flush().unwrap();
	let source = fs::read_to_string(&path).unwrap();
	assert!(source.contains("# Preferences"));
	assert!(!source.contains("theme"));
	let (loaded, warning) = SettingsStore::load(Some(path));
	assert!(warning.is_none());
	assert_eq!(loaded.settings().style, ui.style);
	assert_eq!(loaded.settings().font_size, 25.);
	assert_eq!(loaded.settings().width, 960.);
}
#[test]
fn empty_style_overrides_legacy_theme_and_survives_save() {
	let tmp = crate::test_support::TestDir::new();
	let path = tmp.path().join("settings.toml");
	fs::write(&path, "theme='dark'\nstyle=[]").unwrap();
	let (mut store, _) = SettingsStore::load(Some(path.clone()));
	assert_eq!(store.settings().style, Some(vec![]));
	assert_eq!(store.settings().theme, Theme::Light);
	let mut ui = store.settings();
	ui.font_size = 22.;
	store.changed(&ui, Some(Setting::FontSize));
	store.flush().unwrap();
	assert_eq!(
		SettingsStore::load(Some(path)).0.settings().style,
		Some(vec![])
	);
}

#[test]
fn installed_style_case_variant_preserves_saved_preferences() {
	let tmp = crate::test_support::TestDir::new();
	let path = tmp.path().join("settings.toml");
	let dir = tmp.path().join("styles");
	fs::create_dir(&dir).unwrap();
	fs::write(
		dir.join("Italic-Emphasis.mvss.toml"),
		"format_version=4\nversion=1\n[[rule]]\nwhen=['body']\ncolor='#123456'",
	)
	.unwrap();
	fs::write(&path, "style=['Italic-Emphasis']\nfont_size=22.0\n").unwrap();
	let (store, warning) = SettingsStore::load(Some(path));
	assert!(warning.is_none(), "{warning:?}");
	let settings = store.settings();
	assert_eq!(settings.font_size, 22.0);
	let ids = settings.style.unwrap();
	assert_eq!(ids, ["Italic-Emphasis"]);
	let sheet =
		crate::stylesheet::load_for_run(Some(&ids), Some(&dir), CjkType::Sc)
			.unwrap();
	use markview_layout::style::{Color, Condition};
	assert_eq!(sheet.rule(Condition::Body).color, Some(Color(0x123456ff)));
}

#[test]
fn a_run_selects_a_cjk_variant_whatever_styles_it_loads() {
	// A variant has to be selected for the `[cjk]` font definitions to exist at
	// all: leaving it unselected made every diagnostic render draw CJK text in
	// a system fallback face instead of the configured one.
	for cjk in [CjkType::Sc, CjkType::Tc, CjkType::Jp] {
		let sheet = crate::stylesheet::load_for_run(None, None, cjk).unwrap();
		assert_eq!(sheet.cjk_type(), cjk);
		assert!(sheet.fontdefs.contains_key("serif[cjk]"), "{cjk:?}");
	}
	// Loading without a variant stays available, and stays unselected.
	let bare = crate::stylesheet::load_with_cjk_type(&[], None, CjkType::None)
		.unwrap();
	assert_eq!(bare.cjk_type(), CjkType::None);
	assert!(!bare.fontdefs.contains_key("serif[cjk]"));
}

#[test]
fn retired_utility_ids_are_dropped_from_saved_reader_and_export_lists() {
	let tmp = crate::test_support::TestDir::new();
	let path = tmp.path().join("settings.toml");
	fs::write(
		&path,
		"style=['right-align-equation-numbers','dark','right-align-list-numbers']\nfont_size=23\n[export]\nstyle=['right-align-equation-numbers','print']\n",
	)
	.unwrap();
	let (mut store, warning) = SettingsStore::load(Some(path.clone()));
	assert!(warning.is_none(), "{warning:?}");
	let settings = store.settings();
	assert_eq!(
		settings.style,
		Some(vec!["dark".into(), "right-align-list-numbers".into()])
	);
	assert_eq!(settings.theme, Theme::Dark);
	assert_eq!(settings.font_size, 23.0);
	assert_eq!(store.export().style, ["print"]);
	let reader_ids = settings.style.clone().unwrap();
	crate::stylesheet::load_for_run(Some(&reader_ids), None, CjkType::Sc)
		.unwrap();
	crate::stylesheet::load_for_pdf(
		Some(&store.export().style),
		None,
		CjkType::Sc,
		None,
	)
	.unwrap();

	fs::write(
		&path,
		"style=['right-align-equation-numbers']\n[export]\nstyle=['right-align-equation-numbers']\n",
	)
	.unwrap();
	assert!(store.reload().unwrap());
	assert_eq!(store.settings().style, Some(Vec::new()));
	assert_eq!(store.settings().theme, Theme::Light);
	assert_eq!(store.export().style, Vec::<String>::new());
	let mut updated = store.settings();
	updated.font_size = 24.0;
	store.changed(&updated, Some(Setting::FontSize));
	store.flush().unwrap();
	let saved = fs::read_to_string(&path).unwrap();
	assert!(!saved.contains("right-align-equation-numbers"), "{saved}");
	let (loaded, warning) = SettingsStore::load(Some(path));
	assert!(warning.is_none(), "{warning:?}");
	assert_eq!(loaded.settings().style, Some(Vec::new()));
	assert_eq!(loaded.export().style, Vec::<String>::new());
}

#[test]
fn retired_utility_keeps_an_installed_override() {
	let tmp = crate::test_support::TestDir::new();
	let dir = tmp.path().join("styles");
	fs::create_dir(&dir).unwrap();
	let id = "right-align-equation-numbers";
	fs::write(
		dir.join(format!("{id}.mvss.toml")),
		"format_version=4\nversion=1",
	)
	.unwrap();
	let path = tmp.path().join("settings.toml");
	fs::write(&path, format!("style=['{id}']\n[export]\nstyle=['{id}']"))
		.unwrap();
	let (store, warning) = SettingsStore::load(Some(path));
	assert!(warning.is_none(), "{warning:?}");
	assert_eq!(store.settings().style.unwrap(), [id]);
	assert_eq!(store.export().style, [id]);
}
