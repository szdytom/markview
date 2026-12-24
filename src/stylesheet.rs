//! User stylesheet discovery and atomic installation.
use anyhow::{Context, Result, bail};
use markview_layout::style::{
	CjkType, MediaContext, StyleTarget, Stylesheet, StylesheetSource,
};
use std::{
	fs,
	io::Write,
	path::{Path, PathBuf},
	sync::Arc,
};
pub const SUFFIX: &str = ".mvss.toml";

pub(crate) fn media_context(target: StyleTarget) -> MediaContext {
	let context = MediaContext::native(target);
	if markview_platform::touch_layout() {
		context.with_device(if markview_platform::android::phone_layout() {
			markview_layout::style::Media::Phone
		} else {
			markview_layout::style::Media::Tablet
		})
	} else {
		context
	}
}
pub fn apply_font_overrides(
	sheet: Arc<Stylesheet>,
	overrides: &[crate::settings::FontDefOverride],
) -> Result<Arc<Stylesheet>> {
	if overrides.is_empty() {
		return Ok(sheet);
	}
	let mut sheet = (*sheet).clone();
	sheet.apply_font_overrides(
		&overrides
			.iter()
			.map(|item| (item.id.clone(), item.replacement.clone()))
			.collect::<Vec<_>>(),
	)?;
	Ok(Arc::new(sheet))
}
pub fn directory() -> Option<PathBuf> {
	crate::settings::config_path()
		.and_then(|p| p.parent().map(|p| p.join("styles")))
}
fn reserved(id: &str) -> bool {
	Stylesheet::READER_THEMES
		.iter()
		.chain(Stylesheet::PDF_THEMES)
		.copied()
		.chain(["builtin"])
		.any(|name| id.eq_ignore_ascii_case(name))
}

pub fn validate_id(id: &str) -> Result<()> {
	if id.is_empty()
		|| id == "."
		|| id == ".."
		|| id.contains(['/', '\\', ':'])
		|| id.chars().any(char::is_control)
		|| id.ends_with(['.', ' '])
		|| (reserved(id) && !Stylesheet::bundled_ids().any(|name| name == id))
	{
		bail!("Invalid stylesheet ID {id:?}");
	}
	Ok(())
}
/// The stylesheet a run starts from: the bundled one when no styles are named,
/// otherwise the named ones, with the reader's CJK variant applied either way.
///
/// Loading a stylesheet without a variant leaves it unselected, and an
/// unselected variant has no `[cjk]` font definition at all, so every CJK
/// cluster loses its configured face to a system fallback. The window path
/// applies the variant through the settings store; this is the same step for
/// the paths that lay out straight from the command line.
pub fn load_for_run(
	ids: Option<&[String]>,
	dir: Option<&Path>,
	cjk_type: CjkType,
) -> Result<Arc<Stylesheet>> {
	match ids {
		Some(ids) => load_with_cjk_type(ids, dir, cjk_type),
		None => {
			let mut sheet = (*Stylesheet::bundled(false)).clone();
			sheet.set_media(media_context(StyleTarget::Ui));
			sheet.set_cjk_type(cjk_type);
			Ok(Arc::new(sheet))
		}
	}
}
pub fn load_with_cjk_type(
	ids: &[String],
	dir: Option<&Path>,
	cjk_type: CjkType,
) -> Result<Arc<Stylesheet>> {
	load_over(
		ids,
		dir,
		cjk_type,
		Stylesheet::builtin(),
		Some(StyleTarget::Ui),
		None,
	)
}

/// The stylesheet a PDF export starts from: the bundled print sheet, with any
/// named styles layered on top. The reader's theme never applies to paper.
pub fn load_for_pdf(
	ids: Option<&[String]>,
	dir: Option<&Path>,
	cjk_type: CjkType,
	file: Option<&Path>,
) -> Result<Arc<Stylesheet>> {
	load_over(
		ids.unwrap_or_default(),
		dir,
		cjk_type,
		Stylesheet::bundled_print(),
		Some(StyleTarget::Pdf),
		file,
	)
}

/// Resolve an editor's font catalog with the same template layering as export.
pub(crate) fn load_for_editor(
	target: StyleTarget,
	ids: &[String],
	dir: Option<&Path>,
	cjk: CjkType,
	file: Option<&Path>,
) -> Result<Arc<Stylesheet>> {
	if target == StyleTarget::Pdf {
		return load_for_pdf(Some(ids), dir, cjk, file);
	}
	load_over(
		ids,
		dir,
		cjk,
		Stylesheet::bundled(false),
		Some(target),
		file,
	)
}

/// Offscreen diagnostics can preview either kind without selecting it in a UI.
pub fn load_for_preview(
	ids: Option<&[String]>,
	dir: Option<&Path>,
	cjk_type: CjkType,
) -> Result<Arc<Stylesheet>> {
	match ids {
		Some(ids) => {
			load_over(ids, dir, cjk_type, Stylesheet::builtin(), None, None)
		}
		None => load_for_run(None, dir, cjk_type),
	}
}

fn load_over(
	ids: &[String],
	dir: Option<&Path>,
	cjk_type: CjkType,
	base: Arc<Stylesheet>,
	target: Option<StyleTarget>,
	file: Option<&Path>,
) -> Result<Arc<Stylesheet>> {
	let mut source = (*base.source()).clone();
	for id in ids.iter().rev() {
		validate_id(id)?;
		let next = read_rules(id, dir)?;
		if let Some(target) = target
			&& !next.targets.contains(&target)
		{
			bail!("{id}: targets do not include {}", target.as_str());
		}
		source.merge(&next);
	}
	if let Some(file) = file {
		let next = validate(file)?;
		if let Some(target) = target
			&& !next.targets.contains(&target)
		{
			bail!(
				"{}: targets do not include {}",
				file.display(),
				target.as_str()
			);
		}
		source.merge(&next);
	}
	let mut media = media_context(target.unwrap_or(StyleTarget::Ui));
	if target == Some(StyleTarget::Pdf) {
		let (width, height) = source.page.paper_mm().unwrap();
		media = media.with_size(width, height);
	}
	let mut sheet = Arc::new(source).resolve(media);
	sheet.set_cjk_type(cjk_type);
	if let Some(target) = target {
		sheet.targets = vec![target];
	}
	Ok(Arc::new(sheet))
}
#[derive(Clone, Debug)]
pub struct Entry {
	pub id: String,
	pub name: String,
	pub source: String,
	pub error: Option<String>,
	/// Font families the sheet offers to download, in declaration order.
	pub font_families: Vec<markview_layout::style::FontFamily>,
}
fn installed_path(dir: Option<&Path>, id: &str) -> Option<PathBuf> {
	dir.map(|dir| dir.join(format!("{id}{SUFFIX}")))
}

fn overrides_utility(id: &str, path: Option<&Path>) -> bool {
	Stylesheet::UTILITY_STYLES.contains(&id) && path.is_some_and(Path::is_file)
}

enum StyleOrigin {
	Bundled(Arc<StylesheetSource>),
	Installed(Option<PathBuf>),
}

impl StyleOrigin {
	fn find(id: &str, dir: Option<&Path>) -> Self {
		let path = installed_path(dir, id);
		if let Some(sheet) = StylesheetSource::named_rules(id)
			&& !overrides_utility(id, path.as_deref())
		{
			return Self::Bundled(sheet);
		}
		Self::Installed(path)
	}

	fn description(&self) -> String {
		match self {
			Self::Bundled(_) => "Bundled".into(),
			Self::Installed(Some(path)) => path.display().to_string(),
			Self::Installed(None) => String::new(),
		}
	}

	fn read(self, id: &str) -> Result<Arc<StylesheetSource>> {
		validate_id(id)?;
		match self {
			Self::Bundled(sheet) => Ok(sheet),
			Self::Installed(Some(path)) => validate(&path).map(Arc::new),
			Self::Installed(None) => bail!("No user stylesheet directory"),
		}
	}
}

fn read_rules(id: &str, dir: Option<&Path>) -> Result<Arc<StylesheetSource>> {
	StyleOrigin::find(id, dir).read(id)
}

pub fn catalog(dir: Option<&Path>, selected: Option<&[String]>) -> Vec<Entry> {
	catalog_for(dir, selected, StyleTarget::Ui)
}

pub fn catalog_for(
	dir: Option<&Path>,
	selected: Option<&[String]>,
	target: StyleTarget,
) -> Vec<Entry> {
	let preferred = match target {
		StyleTarget::Ui => Stylesheet::READER_THEMES,
		StyleTarget::Pdf => Stylesheet::PDF_THEMES,
	};
	let mut installed = Vec::new();
	if let Some(dir) = dir
		&& let Ok(files) = fs::read_dir(dir)
	{
		for file in files.flatten() {
			let path = file.path();
			if !path.is_file() {
				continue;
			}
			if let Some(id) = path
				.file_name()
				.and_then(|n| n.to_str())
				.and_then(|n| n.strip_suffix(SUFFIX))
				&& !reserved(id)
			{
				installed.push(id.to_owned());
			}
		}
	}
	installed.sort();
	let mut ids: Vec<String> = preferred
		.iter()
		.copied()
		.chain(Stylesheet::bundled_ids().filter(|id| !preferred.contains(id)))
		.filter(|id| {
			!installed.iter().any(|file| file.eq_ignore_ascii_case(id))
				|| !overrides_utility(id, installed_path(dir, id).as_deref())
		})
		.map(str::to_owned)
		.collect();
	ids.extend(installed);
	for id in selected.into_iter().flatten() {
		if !id.eq_ignore_ascii_case("builtin") && !ids.contains(id) {
			ids.push(id.clone());
		}
	}
	ids.into_iter()
		.filter_map(|id| {
			let origin = StyleOrigin::find(&id, dir);
			let source = origin.description();
			let result = origin.read(&id);
			let selected = selected.is_some_and(|ids| ids.contains(&id));
			let incompatible = result
				.as_ref()
				.is_ok_and(|sheet| !sheet.targets.contains(&target));
			if incompatible && !selected {
				return None;
			}
			let name = result
				.as_ref()
				.ok()
				.and_then(|s| s.meta.name.clone())
				.unwrap_or_else(|| id.clone());
			let font_families = result
				.as_ref()
				.map(|sheet| sheet.font_families.clone())
				.unwrap_or_default();
			let error = if incompatible {
				Some(format!(
					"Stylesheet does not support {} use",
					target.as_str()
				))
			} else {
				result.err().map(|e| format!("{e:#}"))
			};
			Some(Entry {
				id,
				name,
				source,
				error,
				font_families,
			})
		})
		.collect()
}

/// Parses a stylesheet file without installing it, so a caller can check a
/// draft in place and report the sheet's own metadata on success.
pub fn validate(source: &Path) -> Result<StylesheetSource> {
	let text = fs::read_to_string(source)
		.with_context(|| format!("Cannot read {}", source.display()))?;
	StylesheetSource::parse(&text).with_context(|| source.display().to_string())
}

pub fn install(
	source: &Path,
	dir: &Path,
	force: bool,
) -> Result<(String, PathBuf)> {
	let id = source
		.file_name()
		.and_then(|n| n.to_str())
		.and_then(|n| n.strip_suffix(SUFFIX))
		.context("Stylesheet filename must end in .mvss.toml")?;
	validate_id(id)?;
	if reserved(id) {
		bail!("{id}: reserved bundled stylesheet ID");
	}
	let bytes = fs::read(source)
		.with_context(|| format!("Cannot read {}", source.display()))?;
	let incoming = StylesheetSource::parse(std::str::from_utf8(&bytes)?)
		.with_context(|| source.display().to_string())?;
	fs::create_dir_all(dir)?;
	let destination = dir.join(format!("{id}{SUFFIX}"));
	let replace = force || destination.exists();
	validate_replacement(source, &destination, incoming.version, force)?;
	persist_stylesheet(&bytes, dir, &destination, replace)?;
	Ok((id.into(), destination))
}
fn validate_replacement(
	source: &Path,
	destination: &Path,
	incoming_version: u64,
	force: bool,
) -> Result<()> {
	if destination.exists() && !force {
		let installed = StylesheetSource::parse(
			&fs::read_to_string(destination).with_context(|| {
				format!(
					"Cannot read installed stylesheet {}",
					destination.display()
				)
			})?,
		)
		.with_context(|| destination.display().to_string())?;
		if incoming_version <= installed.version {
			bail!(
				"{} version {} is not newer than installed version {}; use --force to replace it",
				source.display(),
				incoming_version,
				installed.version
			);
		}
	}
	Ok(())
}

fn persist_stylesheet(
	bytes: &[u8],
	dir: &Path,
	destination: &Path,
	replace: bool,
) -> Result<()> {
	let mut file = tempfile::NamedTempFile::new_in(dir)?;
	file.write_all(bytes)?;
	file.as_file().sync_all()?;
	if replace {
		file.persist(destination)?;
	} else {
		file.persist_noclobber(destination).with_context(|| {
			format!(
				"Cannot install {}; use --force to replace an existing stylesheet",
				destination.display()
			)
		})?;
	}
	if let Ok(d) = fs::File::open(dir) {
		let _ = d.sync_all();
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	/// Load named styles without caring about the CJK variant.
	fn load(ids: &[String], dir: Option<&Path>) -> Result<Arc<Stylesheet>> {
		load_with_cjk_type(ids, dir, CjkType::Sc)
	}
	#[test]
	fn validate_reads_a_sheet_without_installing_it() {
		let tmp = crate::test_support::TestDir::new();
		let source = tmp.path().join("a.mvss.toml");
		fs::write(
			&source,
			"format_version=4\nversion=1\n[[rule]]\nwhen=['body']\ncolor='#abcdef'",
		)
		.unwrap();
		let sheet = validate(&source).unwrap();
		assert_eq!(sheet.version, 1);
		assert_eq!(sheet.rule_count(), 1);
		// Nothing is copied, and a file that cannot parse names itself.
		assert!(!tmp.path().join("styles").exists());
		fs::write(&source, "version=1\n").unwrap();
		let error = validate(&source).unwrap_err().to_string();
		assert!(error.contains("a.mvss.toml"), "{error}");
		assert!(validate(&tmp.path().join("missing.mvss.toml")).is_err());
	}
	#[test]
	fn an_installed_v3_sheet_can_be_replaced_by_a_valid_v4_sheet() {
		let tmp = crate::test_support::TestDir::new();
		let dir = tmp.path().join("styles");
		fs::create_dir(&dir).unwrap();
		let source = tmp.path().join("paper.mvss.toml");
		let installed = dir.join("paper.mvss.toml");
		let legacy = "format_version=3\nversion=7\n[mermaid]\npie_opacity=0.9";
		fs::write(&installed, legacy).unwrap();
		fs::write(
			&source,
			legacy.replace("format_version=3", "format_version=4"),
		)
		.unwrap();
		let error = format!("{:#}", install(&source, &dir, true).unwrap_err());
		assert!(
			error.contains("unknown field") && error.contains("pie_opacity"),
			"{error}"
		);
		assert_eq!(fs::read_to_string(&installed).unwrap(), legacy);

		let migrated =
			"format_version=4\nversion=7\n[mermaid]\nbackground='#ffffff'";
		fs::write(&source, migrated).unwrap();
		install(&source, &dir, true).unwrap();
		assert_eq!(fs::read_to_string(&installed).unwrap(), migrated);
	}
	#[test]
	fn a_sheet_with_font_families_validates_and_installs_without_fetching() {
		let tmp = crate::test_support::TestDir::new();
		let source = tmp.path().join("noto.mvss.toml");
		fs::write(
			&source,
			"format_version=4\nversion=1\n[[font-family]]\nid='reading'\nlookfor=['Noto Serif']\n[[font-family.source]]\nfiles=['https://example.invalid/NotoSerif-Regular.ttf']\n[[rule]]\nwhen=['body']\nfont=[{family='serif'}]",
		)
		.unwrap();
		let sheet = validate(&source).unwrap();
		assert_eq!(sheet.font_families.len(), 1);
		assert_eq!(
			sheet.font_families[0].source[0].files[0].url(),
			"https://example.invalid/NotoSerif-Regular.ttf"
		);
		// The URL does not resolve, so a fetch would fail; validating and
		// installing must stay local. Only the stylesheet is copied.
		let dir = tmp.path().join("styles");
		install(&source, &dir, false).unwrap();
		let files: Vec<_> = fs::read_dir(&dir)
			.unwrap()
			.flatten()
			.map(|entry| entry.file_name())
			.collect();
		assert_eq!(files, ["noto.mvss.toml"]);
	}
	#[test]
	fn install_is_validated_atomic_and_not_enabled() {
		let tmp = crate::test_support::TestDir::new();
		let dir = tmp.path().join("styles");
		let source = tmp.path().join("a.mvss.toml");
		fs::write(
			&source,
			"format_version=4\nversion=1\n[[rule]]\nwhen=['body']\ncolor='#abcdef'",
		)
		.unwrap();
		install(&source, &dir, false).unwrap();
		assert!(install(&source, &dir, false).is_err());
		fs::write(
			&source,
			"format_version=4\nversion=2\n[[rule]]\nwhen=['body']\ncolor='#123456'",
		)
		.unwrap();
		install(&source, &dir, false).unwrap();
		fs::write(&source, "bad").unwrap();
		assert!(install(&source, &dir, true).is_err());
		assert!(load(&["a".into()], Some(&dir)).is_ok());
		assert!(load(&["missing".into()], Some(&dir)).is_err());
		assert_eq!(
			catalog(Some(&dir), None).len(),
			Stylesheet::READER_THEMES.len()
				+ Stylesheet::UTILITY_STYLES.len()
				+ 1
		);
		fs::write(
			&source,
			"format_version=4\nversion=3\n[[rule]]\nwhen=['body']\ncolor='#123456'",
		)
		.unwrap();
		install(&source, &dir, true).unwrap();
		assert_eq!(
			fs::read(&source).unwrap(),
			fs::read(dir.join("a.mvss.toml")).unwrap()
		);
	}
	#[test]
	fn leftmost_wins() {
		let tmp = crate::test_support::TestDir::new();
		fs::write(
			tmp.path().join("a.mvss.toml"),
			"format_version=4\nversion=1\n[[rule]]\nwhen=['body']\ncolor='#123456'",
		)
		.unwrap();
		let s = load(&["a".into(), "dark".into()], Some(tmp.path())).unwrap();
		assert_eq!(
			s.rule(markview_layout::style::Condition::Body).color,
			Some(markview_layout::style::Color(0x123456ff))
		);
	}
}

#[cfg(test)]
mod cascade_tests {
	use super::*;
	/// Load named styles without caring about the CJK variant.
	fn load(ids: &[String], dir: Option<&Path>) -> Result<Arc<Stylesheet>> {
		load_with_cjk_type(ids, dir, CjkType::Sc)
	}
	#[test]
	fn bundled_dark_only_overrides_its_explicit_fields() {
		let tmp = crate::test_support::TestDir::new();
		fs::write(
			tmp.path().join("fonts.mvss.toml"),
			"format_version=4\nversion=1\n[[rule]]\nwhen=['em']\nfont=[{family='Custom'}]",
		)
		.unwrap();
		let sheet =
			load(&["dark".into(), "fonts".into()], Some(tmp.path())).unwrap();
		assert_eq!(
			sheet
				.rule(markview_layout::style::Condition::Em)
				.font
				.as_ref()
				.unwrap()[0]
				.family,
			"Custom"
		);
	}
	#[test]
	fn missing_selected_styles_remain_removable_and_ids_are_portable() {
		let tmp = crate::test_support::TestDir::new();
		let entries = catalog(Some(tmp.path()), Some(&["missing".into()]));
		assert!(
			entries
				.iter()
				.any(|e| e.id == "missing" && e.error.is_some())
		);
		for id in ["../a", "a/b", "a\\b", "DARK", "a:", "a\n"] {
			assert!(validate_id(id).is_err());
		}
		assert!(validate_id("纸 与 墨").is_ok());
	}
}

#[cfg(test)]
mod theme_tests {
	use super::*;
	use markview_layout::style::{Color, Condition};

	#[test]
	fn fallback_is_hidden_reserved_and_beneath_explicit_rules() {
		let dir = crate::test_support::TestDir::new();
		let source = dir.path().join("builtin.mvss.toml");
		fs::write(&source, "format_version=4\nversion=1\n").unwrap();
		assert!(install(&source, dir.path(), true).is_err());
		assert!(
			load_with_cjk_type(&["builtin".into()], None, CjkType::Sc).is_err()
		);
		assert!(
			!catalog(Some(dir.path()), Some(&["builtin".into()]))
				.iter()
				.any(|e| e.id == "builtin")
		);
		let empty = load_with_cjk_type(&[], None, CjkType::Sc).unwrap();
		assert_eq!(
			empty.rule(Condition::Body).background,
			Stylesheet::builtin().rule(Condition::Body).background
		);
		fs::write(
			dir.path().join("custom.mvss.toml"),
			"format_version=4\nversion=1\n[[rule]]\nwhen=['p']\nspace_after=1.23\n",
		)
		.unwrap();
		for id in ["light", "dark"] {
			let sheet = load_with_cjk_type(
				&[id.into(), "custom".into()],
				Some(dir.path()),
				CjkType::Sc,
			)
			.unwrap();
			assert_eq!(sheet.rule(Condition::P).space_after, Some(1.23));
		}
	}

	#[test]
	fn eight_bit_keeps_pixel_text_across_document_roles_and_ui() {
		use markview_layout::style::TextAppearance;
		for cjk in [CjkType::Sc, CjkType::Tc, CjkType::Jp, CjkType::None] {
			let sheet =
				load_with_cjk_type(&["8-bit".into()], None, cjk).unwrap();
			assert!(sheet.fontdefs.contains_key("fusion-pixel"));
			let body = sheet.text(&TextAppearance::default(), Condition::Body);
			for role in [
				Condition::Body,
				Condition::H1,
				Condition::H2,
				Condition::H3,
				Condition::H4,
				Condition::H5,
				Condition::H6,
				Condition::Code,
				Condition::CodeBlock,
				Condition::Em,
			] {
				let text = sheet.text(&body, role);
				assert_eq!(text.font[0].family, "fusion-pixel", "{role:?}");
				assert_eq!(text.font[0].weight, Some(400));
			}
			let ui = sheet.text(&body, Condition::Ui);
			assert_eq!(ui.font, body.font);
		}
		assert!(
			load_for_pdf(Some(&["8-bit".into()]), None, CjkType::Sc, None)
				.is_err()
		);
	}

	#[test]
	fn every_reader_theme_loads_with_shared_fonts_and_owns_its_palette() {
		let entries = catalog(None, None);
		for &id in Stylesheet::READER_THEMES {
			assert!(entries.iter().any(|e| e.id == id && e.error.is_none()));
			let sheet =
				load_with_cjk_type(&[id.into()], None, CjkType::Sc).unwrap();
			assert!(sheet.fontdefs.contains_key("serif[cjk]"));
			assert!(sheet.fontdefs["emoji"].emoji);
			assert!(sheet.rule(Condition::CodeBlock).font.is_some());
			assert_ne!(sheet.rule(Condition::Body).background, Some(Color(0)));
			assert!(validate_id(&id.to_uppercase()).is_err());
		}
		let print = load_for_pdf(None, None, CjkType::Sc, None).unwrap();
		assert_eq!(
			print.rule(Condition::Body).background,
			Some(Color(0xffffffff))
		);
		assert!(print.fontdefs.contains_key("serif[cjk]"));
	}
}

#[cfg(test)]
mod target_tests {
	use super::*;
	use markview_layout::style::{Color, Condition};

	fn write_style(dir: &Path, id: &str, targets: &str) {
		fs::write(
			dir.join(format!("{id}{SUFFIX}")),
			format!("format_version=4\nversion=1\n{targets}\n[[rule]]\nwhen=['body']\ncolor='#123456'"),
		).unwrap();
	}

	#[test]
	fn destinations_filter_discovery_and_reject_incompatible_layers() {
		let dir = crate::test_support::TestDir::new();
		for (id, targets) in [
			("screen", "targets=['ui']"),
			("paper", "targets=['pdf']"),
			("shared", "targets=['ui','pdf']"),
			("legacy", ""),
		] {
			write_style(dir.path(), id, targets);
		}
		for target in [StyleTarget::Ui, StyleTarget::Pdf] {
			let entries = catalog_for(Some(dir.path()), None, target);
			for (id, allowed) in [
				("screen", target == StyleTarget::Ui),
				("paper", target == StyleTarget::Pdf),
				("shared", true),
				("legacy", true),
				("print", target == StyleTarget::Pdf),
				("light", target == StyleTarget::Ui),
			] {
				assert_eq!(
					entries.iter().any(|entry| entry.id == id),
					allowed,
					"{target:?}: {id}"
				);
				let ids = [id.into()];
				let result = match target {
					StyleTarget::Ui => {
						load_with_cjk_type(&ids, Some(dir.path()), CjkType::Sc)
					}
					StyleTarget::Pdf => load_for_pdf(
						Some(&ids),
						Some(dir.path()),
						CjkType::Sc,
						None,
					),
				};
				assert_eq!(result.is_ok(), allowed, "{target:?}: {id}");
			}
		}
		// Every layer is checked, including one beneath a shared override.
		let ids = ["shared".into(), "screen".into()];
		let error =
			load_for_pdf(Some(&ids), Some(dir.path()), CjkType::Sc, None)
				.unwrap_err()
				.to_string();
		assert!(error.contains("screen") && error.contains("pdf"));
		let sheet = load_for_pdf(
			Some(&["shared".into(), "paper".into()]),
			Some(dir.path()),
			CjkType::Sc,
			None,
		)
		.unwrap();
		assert_eq!(sheet.rule(Condition::Body).color, Some(Color(0x123456ff)));
	}

	#[test]
	fn changed_targets_leave_selected_styles_removable_and_previewable() {
		let dir = crate::test_support::TestDir::new();
		write_style(dir.path(), "draft", "targets=['ui']");
		let ids = ["draft".into()];
		assert!(
			catalog(Some(dir.path()), Some(&ids))
				.iter()
				.find(|entry| entry.id == "draft")
				.unwrap()
				.error
				.is_none()
		);
		write_style(dir.path(), "draft", "targets=['pdf']");
		assert!(
			!catalog(Some(dir.path()), None)
				.iter()
				.any(|entry| entry.id == "draft")
		);
		assert!(
			catalog(Some(dir.path()), Some(&ids))
				.iter()
				.find(|entry| entry.id == "draft")
				.unwrap()
				.error
				.is_some()
		);
		assert!(
			load_with_cjk_type(&ids, Some(dir.path()), CjkType::Sc).is_err()
		);
		assert!(
			load_for_preview(Some(&ids), Some(dir.path()), CjkType::Sc).is_ok()
		);
		assert!(
			load_for_preview(Some(&["print".into()]), None, CjkType::Sc)
				.is_ok()
		);
	}
}

#[cfg(test)]
mod paper_theme_tests {
	use super::*;
	use markview_layout::style::{Color, Condition};

	#[test]
	fn artist_themes_are_unique_in_both_catalogs_and_match_reader_colors() {
		use markview_layout::style::ColorField as C;
		for target in [StyleTarget::Ui, StyleTarget::Pdf] {
			let catalog = catalog_for(None, None, target);
			let expected = if target == StyleTarget::Ui {
				Stylesheet::READER_THEMES
			} else {
				Stylesheet::PDF_THEMES
			};
			assert_eq!(
				catalog
					.iter()
					.map(|entry| entry.id.as_str())
					.collect::<Vec<_>>(),
				[expected, Stylesheet::UTILITY_STYLES].concat()
			);
			let ids: std::collections::HashSet<_> =
				catalog.iter().map(|entry| &entry.id).collect();
			assert_eq!(ids.len(), catalog.len());
			for id in ["qibaishi", "mondrian", "vangogh"] {
				assert!(
					catalog
						.iter()
						.any(|entry| entry.id == id && entry.error.is_none())
				);
			}
		}
		for (id, tab, active, selection) in [
			("qibaishi", 0xA23C35FF, 0xD5DACBFF, 0x343C3540),
			("mondrian", 0x1647A6FF, 0xD7E1F6FF, 0xF1CE4666),
			("vangogh", 0x244C80FF, 0xF4D985FF, 0x244C8040),
		] {
			let ids = [id.into()];
			let reader = load_with_cjk_type(&ids, None, CjkType::Sc).unwrap();
			let paper =
				load_for_pdf(Some(&ids), None, CjkType::Sc, None).unwrap();
			assert_eq!(
				reader.rule(Condition::Body).background,
				Some(Color(0xFFFFFFFF))
			);
			assert_eq!(
				reader.color(Condition::Toolbar, C::Accent),
				Color(tab).rgba()
			);
			assert_eq!(
				reader.color(Condition::Button, C::ActiveBackground),
				Color(active).rgba()
			);
			assert_eq!(
				reader.rule(Condition::Selection).background,
				Some(Color(selection))
			);
			assert_ne!(
				reader.color(Condition::Button, C::ActiveBackground),
				paper.color(Condition::Button, C::ActiveBackground)
			);
			assert_eq!(
				reader.rule(Condition::H1).color,
				paper.rule(Condition::H1).color
			);
			assert_eq!(reader.rule(Condition::H2).weight, Some(700));
			assert_eq!(paper.page().paper_mm(), Some((210.0, 297.0)));
		}
	}

	#[test]
	fn paper_themes_keep_targets_and_readable_furniture() {
		let paper = catalog_for(None, None, StyleTarget::Pdf);
		let reader = catalog(None, None);
		for &id in Stylesheet::PDF_THEMES {
			assert!(
				paper
					.iter()
					.any(|entry| entry.id == id && entry.error.is_none())
			);
			assert_eq!(
				reader.iter().any(|entry| entry.id == id),
				Stylesheet::READER_THEMES.contains(&id)
			);
			assert!(reserved(id));
			assert!(validate_id(&id.to_uppercase()).is_err());
			let sheet =
				load_for_pdf(Some(&[id.into()]), None, CjkType::Sc, None)
					.unwrap();
			assert_eq!(
				sheet.rule(Condition::Page).background,
				Some(Color(0xffffffff))
			);
			assert!(sheet.fontdefs.contains_key("serif[cjk]"));
			for role in [
				Condition::PageHeader,
				Condition::PageFooter,
				Condition::PageNumber,
			] {
				assert_eq!(sheet.rule(role).size, Some(0.75), "{id}: {role:?}");
			}
		}
		let mono =
			load_for_pdf(Some(&["monochrome".into()]), None, CjkType::Sc, None)
				.unwrap();
		assert_eq!(
			mono.rule(Condition::CodeBlock).theme.as_deref(),
			Some("none")
		);
	}
}

#[cfg(test)]
mod utility_style_tests {
	use super::*;
	use markview_layout::style::{
		BorderCollapse, CaptionSource, Color, Condition as C, Decoration,
		TextAlign, chain_of,
	};

	#[test]
	fn retired_equation_utility_is_not_bundled_but_list_numbers_remain() {
		assert!(
			Stylesheet::named_rules("right-align-equation-numbers").is_none()
		);
		assert!(
			StylesheetSource::named_rules("right-align-equation-numbers")
				.is_none()
		);
		for target in [StyleTarget::Ui, StyleTarget::Pdf] {
			let entries = catalog_for(None, None, target);
			assert!(
				entries
					.iter()
					.all(|e| e.id != "right-align-equation-numbers")
			);
			assert!(entries.iter().any(
				|e| e.id == "right-align-list-numbers" && e.error.is_none()
			));
		}
		let ids = ["right-align-list-numbers".into()];
		let reader = load_for_run(Some(&ids), None, CjkType::Sc).unwrap();
		let paper = load_for_pdf(Some(&ids), None, CjkType::Sc, None).unwrap();
		for sheet in [&reader, &paper] {
			assert_eq!(sheet.rule(C::Enum).align, Some(TextAlign::Right));
		}
	}

	#[test]
	fn installed_style_wins_over_a_bundled_utility_with_the_same_id() {
		let dir = crate::test_support::TestDir::new();
		let id = "underlined-links";
		let path = dir.path().join(format!("{id}{SUFFIX}"));
		fs::write(
			&path,
			"format_version=4\nversion=1\n[meta]\nname='My Links'\n[[rule]]\nwhen=['body']\ncolor='#123456'",
		).unwrap();
		let ids = [id.into()];
		let sheet =
			load_for_run(Some(&ids), Some(dir.path()), CjkType::Sc).unwrap();
		assert_eq!(sheet.rule(C::Body).color, Some(Color(0x123456ff)));
		let entries = catalog(Some(dir.path()), Some(&ids));
		let matching: Vec<_> = entries.iter().filter(|e| e.id == id).collect();
		assert_eq!(matching.len(), 1);
		assert_eq!(matching[0].name, "My Links");
		assert_eq!(matching[0].source, path.display().to_string());
		let paper =
			load_for_pdf(Some(&ids), Some(dir.path()), CjkType::Sc, None)
				.unwrap();
		assert_eq!(paper.rule(C::Body).color, Some(Color(0x123456ff)));
		fs::remove_file(path).unwrap();
		let fallback =
			load_for_run(Some(&ids), Some(dir.path()), CjkType::Sc).unwrap();
		assert_eq!(
			fallback.rule(C::Link).decoration,
			Some(vec![Decoration::Underline])
		);
	}

	#[test]
	fn utility_styles_stack_over_reader_and_export_themes() {
		for target in [StyleTarget::Ui, StyleTarget::Pdf] {
			let catalog = catalog_for(None, None, target);
			let mut ids = Vec::new();
			for &id in Stylesheet::UTILITY_STYLES {
				assert!(
					catalog.iter().any(|e| e.id == id && e.error.is_none())
				);
				ids.push(id.to_owned());
			}
			let theme = if target == StyleTarget::Ui {
				"dark"
			} else {
				"print"
			};
			ids.push(theme.to_owned());
			let load = |ids: &[String]| match target {
				StyleTarget::Ui => {
					load_with_cjk_type(ids, None, CjkType::Sc).unwrap()
				}
				StyleTarget::Pdf => {
					load_for_pdf(Some(ids), None, CjkType::Sc, None).unwrap()
				}
			};
			let base = load(&ids[ids.len() - 1..]);
			let styled = load(&ids);
			assert_eq!(styled.rule(C::Body), base.rule(C::Body));
			assert_eq!(styled.rule(C::CodeBlock), base.rule(C::CodeBlock));
			assert_eq!(styled.page(), base.page());
			assert_eq!(styled.rule(C::Link).color, base.rule(C::Link).color);
			assert_eq!(
				styled.rule(C::Link).decoration.as_deref(),
				Some(&[Decoration::Underline][..])
			);
			assert_eq!(
				styled
					.element_rule(chain_of(&[C::CodeBlock, C::Label]), C::Label)
					.show,
				Some(false)
			);
			assert_eq!(
				styled
					.element_rule(chain_of(&[C::Image, C::Caption]), C::Caption)
					.source,
				Some(CaptionSource::Title)
			);
			assert_eq!(styled.rule(C::Enum).align, Some(TextAlign::Right));
			assert_ne!(styled.rule(C::Em).font, base.rule(C::Em).font);
			let table = styled.rule(C::Table);
			assert_eq!(table.border_collapse, Some(BorderCollapse::Collapse));
			assert_eq!(table.background, Some(Color(0)));
			let cell = styled
				.element_rule(chain_of(&[C::Body, C::Table, C::Cell]), C::Cell);
			assert_eq!(cell.border_edges, Some([0.0; 4]));
			assert_eq!(cell.background, Some(Color(0)));
			let header = styled.element_rule(
				chain_of(&[C::Body, C::Table, C::Cell, C::Header]),
				C::Header,
			);
			assert_eq!(header.border_edges, Some([0.0, 0.0, 1.0, 0.0]));
			assert_eq!(header.background, Some(Color(0)));
			let first_header = styled.element_rule(
				chain_of(&[
					C::Body,
					C::Table,
					C::FirstChild,
					C::Cell,
					C::Header,
				]),
				C::Header,
			);
			assert_eq!(first_header.border_edges, Some([2.0, 0.0, 1.0, 0.0]));
			let last_cell = styled.element_rule(
				chain_of(&[C::Body, C::Table, C::LastChild, C::Cell]),
				C::Cell,
			);
			assert_eq!(last_cell.border_edges, Some([0.0, 0.0, 2.0, 0.0]));
		}
	}
}

#[cfg(test)]
mod media_tests {
	use super::*;
	use markview_layout::style::Condition;

	#[test]
	fn reader_and_pdf_load_media_and_reselect_after_paper_overrides() {
		let dir = crate::test_support::TestDir::new();
		fs::write(
			dir.path().join("adaptive.mvss.toml"),
			r#"
format_version = 4
version = 1
[[rule]]
when = ["p"]
media = ["ui"]
size = 1.2
[[rule]]
when = ["p"]
media = ["pdf"]
size = 1.4
[[rule]]
when = ["p"]
media = ["ui", "pdf"]
weight = 500
[[rule]]
when = ["p"]
media = ["portrait"]
line_height = 1.7
[[rule]]
when = ["p"]
media = ["landscape"]
line_height = 1.9
"#,
		)
		.unwrap();
		let ids = ["adaptive".into()];
		let reader =
			load_for_run(Some(&ids), Some(dir.path()), CjkType::Sc).unwrap();
		let pdf = load_for_pdf(Some(&ids), Some(dir.path()), CjkType::Sc, None)
			.unwrap();
		assert_eq!(reader.rule(Condition::P).size, Some(1.2));
		assert_eq!(pdf.rule(Condition::P).size, Some(1.4));
		assert_eq!(reader.rule(Condition::P).weight, Some(500));
		assert_eq!(pdf.rule(Condition::P).weight, Some(500));
		assert_eq!(pdf.rule(Condition::P).line_height, Some(1.7));
		let landscape = crate::export::config::styled(
			pdf.clone(),
			&crate::export::PageOverrides {
				landscape: Some(true),
				..Default::default()
			},
		)
		.unwrap();
		assert_eq!(landscape.rule(Condition::P).line_height, Some(1.9));
		let portrait = crate::export::config::styled(
			landscape,
			&crate::export::PageOverrides {
				paper: Some("300x200".into()),
				..Default::default()
			},
		)
		.unwrap();
		assert_eq!(portrait.rule(Condition::P).line_height, Some(1.7));
		assert_eq!(pdf.rule(Condition::P).line_height, Some(1.7));
	}
}
