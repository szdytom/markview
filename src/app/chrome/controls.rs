use super::super::Button;
use super::{
	components::{self, Action, ButtonKind, Form, Row, action, button},
	icons,
};
use crate::state::{
	ChromeCommand, DocumentCommand, ExportCommand, SearchCommand,
	SettingsCommand,
};
use crate::{
	app::frame::{CONTROL_GAP, Layout},
	lang::Lang,
	layout::{Draw, Rect, TextShaper},
	settings::{
		MarkdownFlavor, PreviewDelay, PreviewKind, PreviewSize, ReaderSettings,
		Sidebar, WindowBorder,
	},
	state::{Command, DropdownId, InteractionState, PanelPage, PanelTab},
};
pub(super) use components::{draw_button, panel_rect};
use markview_layout::style::{
	CjkType, ColorField as C, Condition, TextAppearance,
};
pub(super) const ICON_BUTTON: f32 = 28.0;

fn choices(
	entries: &[(&'static str, Command)],
	selected: Option<Command>,
) -> Vec<Action> {
	entries
		.iter()
		.map(|&(label, command)| {
			action(label, selected == Some(command), command)
		})
		.collect()
}
/// The interface languages, offered as a list of the current one.
///
/// Following the system comes first and is named in the language in force;
/// every language after it is named in its own, so the list reads the same
/// however the interface is currently drawn.
fn language_options(t: Lang, settings: &ReaderSettings) -> Vec<Action> {
	let mut entries = vec![action(
		t.settings_language_system(),
		settings.lang.is_none(),
		Command::Settings(SettingsCommand::Language(None)),
	)];
	entries.extend(Lang::ALL.iter().map(|lang| {
		action(
			lang.language_name(),
			settings.lang == Some(*lang),
			Command::Settings(SettingsCommand::Language(Some(*lang))),
		)
	}));
	entries
}

fn codeblock_theme_options(t: Lang, settings: &ReaderSettings) -> Vec<Action> {
	let selected = settings.codeblock_theme_override.as_deref();
	let mut entries = vec![
		action(
			t.settings_codeblock_theme_follow(),
			selected.is_none(),
			Command::Settings(SettingsCommand::CodeblockTheme(None)),
		),
		action(
			t.settings_codeblock_theme_none(),
			selected == Some("none"),
			Command::Settings(SettingsCommand::CodeblockTheme(Some("none"))),
		),
	];
	entries.extend(markview_layout::codeblock_themes().map(|theme| {
		action(
			theme,
			selected == Some(theme),
			Command::Settings(SettingsCommand::CodeblockTheme(Some(theme))),
		)
	}));
	entries
}

fn rows(settings: &ReaderSettings, phone: bool) -> Vec<Row> {
	// Choosing a stylesheet is the Styles tab's own job, and choosing a family
	// for a role the Fonts tab's, so this page offers neither.
	let t = settings.lang();
	let mut rows = vec![
		Row::new(t.settings_language(), vec![])
			.menu(DropdownId::Language, language_options(t, settings))
			.section(t.section_interface()),
		Row::new(
			t.settings_footer_path(),
			vec![action(
				if settings.footer_path {
					t.settings_on()
				} else {
					t.settings_off()
				},
				settings.footer_path,
				Command::Settings(SettingsCommand::FooterPath),
			)],
		),
		Row::new(
			t.settings_folder_preview_tabs(),
			vec![action(
				if settings.folder_preview_tabs {
					t.settings_on()
				} else {
					t.settings_off()
				},
				settings.folder_preview_tabs,
				Command::Settings(SettingsCommand::FolderPreviewTabs),
			)],
		),
	];
	let left = if phone {
		(Sidebar::Tabs, t.settings_sidebar_width())
	} else {
		(Sidebar::Folder, t.settings_folder_width())
	};
	for (sidebar, label) in
		[left, (Sidebar::Outline, t.settings_outline_width())]
	{
		rows.push(
			Row::new(
				label,
				choices(
					&[
						(
							t.settings_decrease(),
							Command::Settings(SettingsCommand::SidebarWidth(
								sidebar, -1,
							)),
						),
						(
							t.settings_increase(),
							Command::Settings(SettingsCommand::SidebarWidth(
								sidebar, 1,
							)),
						),
					],
					None,
				),
			)
			.value(format!("{:.0} px", settings.sidebar_width(sidebar))),
		);
	}
	if !phone && !markview_platform::touch_layout() {
		rows.push(Row::new(
			t.settings_pin_outline(),
			vec![action(
				if settings.outline_pinned {
					t.settings_on()
				} else {
					t.settings_off()
				},
				settings.outline_pinned,
				Command::Settings(SettingsCommand::OutlinePinned),
			)],
		));
	}
	if !markview_platform::touch_layout() {
		// How far a scroll request moves is a property of the pointing device,
		// not of the type, so it belongs beside the interface language.
		rows.push(
			Row::new(
				t.settings_scroll_speed(),
				choices(
					&[
						(
							t.settings_decrease(),
							Command::Settings(SettingsCommand::ScrollSpeed(-1)),
						),
						(
							t.settings_increase(),
							Command::Settings(SettingsCommand::ScrollSpeed(1)),
						),
					],
					None,
				),
			)
			.value(format!("{:.2}×", settings.scroll_speed)),
		);
	}
	if !markview_platform::touch_layout() {
		for (kind, label) in [
			(PreviewKind::Footnote, t.settings_footnote_preview()),
			(PreviewKind::Folder, t.settings_folder_preview()),
			(PreviewKind::Link, t.settings_link_preview()),
		] {
			let command = |size| {
				Command::Settings(SettingsCommand::PreviewSize(kind, size))
			};
			rows.push(Row::new(
				label,
				choices(
					&[
						(t.settings_off(), command(PreviewSize::Off)),
						(
							t.settings_preview_small(),
							command(PreviewSize::Small),
						),
						(
							t.settings_preview_medium(),
							command(PreviewSize::Medium),
						),
						(
							t.settings_preview_large(),
							command(PreviewSize::Large),
						),
					],
					Some(command(settings.preview_size(kind))),
				),
			));
		}
		rows.extend([
			Row::new(
				t.settings_preview_delay(),
				[
					(t.settings_preview_delay_fast(), PreviewDelay::Fast),
					(t.settings_preview_delay_medium(), PreviewDelay::Medium),
					(t.settings_preview_delay_slow(), PreviewDelay::Slow),
				]
				.into_iter()
				.map(|(label, delay)| {
					action(
						label,
						settings.preview_delay_ms == delay as u64,
						Command::Settings(SettingsCommand::PreviewDelay(delay)),
					)
				})
				.collect(),
			),
			Row::new(t.settings_window_border(), vec![]).menu(
				DropdownId::WindowBorder,
				choices(
					&[
						(
							t.settings_language_system(),
							Command::Settings(SettingsCommand::WindowBorder(
								WindowBorder::System,
							)),
						),
						(
							"macOS",
							Command::Settings(SettingsCommand::WindowBorder(
								WindowBorder::Macos,
							)),
						),
						(
							"Windows",
							Command::Settings(SettingsCommand::WindowBorder(
								WindowBorder::Windows,
							)),
						),
						(
							"Breeze",
							Command::Settings(SettingsCommand::WindowBorder(
								WindowBorder::Breeze,
							)),
						),
					],
					Some(Command::Settings(SettingsCommand::WindowBorder(
						settings.window_border,
					))),
				),
			),
			Row::new(
				t.settings_restore_session(),
				vec![action(
					if settings.restore_session {
						t.settings_on()
					} else {
						t.settings_off()
					},
					settings.restore_session,
					Command::Settings(SettingsCommand::RestoreSession),
				)],
			),
			Row::new(
				t.settings_single_instance(),
				vec![action(
					if settings.single_instance {
						t.settings_on()
					} else {
						t.settings_off()
					},
					settings.single_instance,
					Command::Settings(SettingsCommand::SingleInstance),
				)],
			),
		]);
	}
	rows.push(
		Row::new(
			t.settings_text_size(),
			choices(
				&[
					(
						t.settings_decrease(),
						Command::Settings(SettingsCommand::Smaller),
					),
					(
						t.settings_increase(),
						Command::Settings(SettingsCommand::Larger),
					),
				],
				None,
			),
		)
		.value(format!("{:.1} px", settings.font_size))
		.section(t.section_reading_layout()),
	);
	if !phone {
		rows.push(
			Row::new(
				t.settings_column_width(),
				choices(
					&[
						(
							t.settings_decrease(),
							Command::Settings(SettingsCommand::Narrower),
						),
						(
							t.settings_increase(),
							Command::Settings(SettingsCommand::Wider),
						),
					],
					None,
				),
			)
			.value(format!("{:.0} px", settings.width)),
		);
	}
	rows.extend([
		Row::new(
			t.settings_alignment(),
			vec![action(
				if settings.justify {
					t.settings_justified()
				} else {
					t.settings_left_aligned()
				},
				settings.justify,
				Command::Settings(SettingsCommand::Align),
			)],
		),
		Row::new(
			t.settings_paragraph_indent(),
			choices(
				&[
					(
						t.settings_indent_off(),
						Command::Settings(SettingsCommand::Indent(0)),
					),
					("1 em", Command::Settings(SettingsCommand::Indent(1))),
					("2 em", Command::Settings(SettingsCommand::Indent(2))),
					("3 em", Command::Settings(SettingsCommand::Indent(3))),
				],
				(0..4)
					.find(|n| {
						(settings.paragraph_indent - f32::from(*n)).abs() < 0.01
					})
					.map(|indent| {
						Command::Settings(SettingsCommand::Indent(indent))
					}),
			),
		),
		Row::new(
			t.settings_cjk_variant(),
			choices(
				&[
					(
						"SC",
						Command::Settings(SettingsCommand::CjkType(
							CjkType::Sc,
						)),
					),
					(
						"TC",
						Command::Settings(SettingsCommand::CjkType(
							CjkType::Tc,
						)),
					),
					(
						"JP",
						Command::Settings(SettingsCommand::CjkType(
							CjkType::Jp,
						)),
					),
					(
						t.settings_cjk_none(),
						Command::Settings(SettingsCommand::CjkType(
							CjkType::None,
						)),
					),
				],
				Some(Command::Settings(SettingsCommand::CjkType(
					settings.cjk_type,
				))),
			),
		)
		.section(t.section_language_code()),
		Row::new(
			t.settings_english_hyphenation(),
			vec![action(
				if settings.hyphenate {
					t.settings_on()
				} else {
					t.settings_off()
				},
				settings.hyphenate,
				Command::Settings(SettingsCommand::Hyphens),
			)],
		),
		Row::new(
			t.settings_codeblock_wrapping(),
			vec![action(
				if settings.codeblock_wrap {
					t.settings_on()
				} else {
					t.settings_off()
				},
				settings.codeblock_wrap,
				Command::Settings(SettingsCommand::CodeWrap),
			)],
		),
		Row::new(
			t.settings_codeblock_copy(),
			vec![action(
				if settings.codeblock_copy {
					t.settings_on()
				} else {
					t.settings_off()
				},
				settings.codeblock_copy,
				Command::Settings(SettingsCommand::CodeCopy),
			)],
		),
		Row::new(t.settings_codeblock_theme(), vec![]).menu(
			DropdownId::CodeblockTheme,
			codeblock_theme_options(t, settings),
		),
		Row::new(t.settings_markdown_dialect(), vec![]).menu(
			DropdownId::MarkdownFlavor,
			choices(
				&[
					(
						t.settings_flavor_gfm(),
						Command::Settings(
							crate::state::SettingsCommand::MarkdownFlavor(
								MarkdownFlavor::Gfm,
							),
						),
					),
					(
						t.settings_flavor_obsidian(),
						Command::Settings(
							crate::state::SettingsCommand::MarkdownFlavor(
								MarkdownFlavor::Obsidian,
							),
						),
					),
				],
				Some(Command::Settings(
					crate::state::SettingsCommand::MarkdownFlavor(
						settings.markdown_flavor,
					),
				)),
			),
		),
	]);
	// Only highlight marks are fixed by the Obsidian preset.
	let gfm = settings.markdown_flavor == MarkdownFlavor::Gfm;
	let dialect = settings.effective_dialect();
	rows.extend([
		Row::new(
			t.settings_highlight_marks(),
			vec![action(
				if dialect.highlight_marks {
					t.settings_on()
				} else {
					t.settings_off()
				},
				dialect.highlight_marks,
				Command::Settings(
					crate::state::SettingsCommand::HighlightMarks,
				),
			)],
		)
		.nested()
		.enabled(gfm),
		Row::new(
			t.settings_hard_breaks(),
			vec![action(
				if dialect.hard_breaks {
					t.settings_on()
				} else {
					t.settings_off()
				},
				dialect.hard_breaks,
				Command::Settings(crate::state::SettingsCommand::HardBreaks),
			)],
		),
		Row::new(
			t.settings_grid_tables(),
			vec![action(
				if dialect.grid_tables {
					t.settings_on()
				} else {
					t.settings_off()
				},
				dialect.grid_tables,
				Command::Settings(crate::state::SettingsCommand::GridTables),
			)],
		),
		Row::new(
			t.settings_math_dollars_block(),
			vec![action(
				if dialect.math_dollars_block {
					t.settings_on()
				} else {
					t.settings_off()
				},
				dialect.math_dollars_block,
				Command::Settings(
					crate::state::SettingsCommand::MathDollarsBlock,
				),
			)],
		),
	]);
	rows
}
#[cfg(test)]
pub(in crate::app) fn form(
	ui: &mut TextShaper,
	settings: &ReaderSettings,
	scroll: f32,
	width: f32,
	height: f32,
) -> Form {
	reader_form(ui, settings, scroll, width, height, false)
}
fn reader_form(
	ui: &mut TextShaper,
	settings: &ReaderSettings,
	scroll: f32,
	width: f32,
	height: f32,
	phone: bool,
) -> Form {
	let mut form = Form::new(
		width,
		height,
		scroll,
		rows(settings, phone),
		Some(Command::Chrome(ChromeCommand::Settings)),
		true,
		settings.lang(),
	);
	form.preview_control();
	let t = settings.lang();
	let mut footer = vec![];
	if !markview_platform::touch_layout() {
		footer.push((
			t.settings_open_config(),
			Command::Settings(SettingsCommand::OpenConfig),
			ButtonKind::Standard,
		));
	}
	footer.push((
		t.settings_reset_defaults(),
		Command::Settings(SettingsCommand::Reset),
		ButtonKind::Quiet,
	));
	form.footer(ui, &footer);
	form
}
#[cfg(test)]
pub(super) fn controls(
	ui: &mut TextShaper,
	settings: &ReaderSettings,
	panel_open: bool,
	width: f32,
	height: f32,
) -> Vec<Button> {
	if panel_open {
		form(ui, settings, 0.0, width, height).visible_buttons()
	} else {
		toolbar_controls(width, false, settings.lang())
	}
}
pub(super) fn button_width(
	shaper: &mut TextShaper,
	label: &str,
	size: f32,
) -> f32 {
	let old = shaper.appearance.clone();
	shaper.appearance = shaper
		.stylesheet
		.text(&TextAppearance::default(), Condition::Ui);
	let width = shaper.text_width(label, size) + 18.0;
	shaper.appearance = old;
	width
}
/// Wraps running text to a column `width` pixels wide.
///
/// Words break at the spaces between them; a word wider than a line is broken
/// between its characters instead. Chinese prose has no spaces to break at, so
/// without that second rule a whole description would run off the panel.
pub(super) fn wrap(
	ui: &mut TextShaper,
	text: &str,
	size: f32,
	width: f32,
) -> Vec<String> {
	let mut lines = Vec::new();
	let mut line = String::new();
	for word in text.split(' ') {
		let joined = if line.is_empty() {
			word.to_owned()
		} else {
			format!("{line} {word}")
		};
		if ui.text_width(&joined, size) <= width {
			line = joined;
			continue;
		}
		if !line.is_empty() {
			lines.push(std::mem::take(&mut line));
		}
		for character in word.chars() {
			if !line.is_empty() {
				let mut widened = line.clone();
				widened.push(character);
				if ui.text_width(&widened, size) > width {
					lines.push(std::mem::take(&mut line));
				}
			}
			line.push(character);
		}
	}
	if !line.is_empty() {
		lines.push(line);
	}
	lines
}
#[cfg(test)]
pub(super) fn toolbar_controls(
	width: f32,
	outline_open: bool,
	lang: Lang,
) -> Vec<Button> {
	toolbar_controls_at(
		Layout::new(WindowBorder::Macos, true, width, 0.0, false, false),
		outline_open,
		lang,
	)
}
pub(super) fn toolbar_controls_at(
	frame: Layout,
	outline_open: bool,
	lang: Lang,
) -> Vec<Button> {
	[
		(
			icons::PLUS,
			lang.toolbar_new_page(),
			Command::Document(DocumentCommand::NewPage),
		),
		if markview_platform::folder_reveal() {
			(
				icons::REVEAL,
				lang.toolbar_reveal(),
				Command::Chrome(ChromeCommand::RevealFolder),
			)
		} else {
			(
				icons::SEARCH,
				lang.search_placeholder(),
				Command::Search(SearchCommand::SearchOpen),
			)
		},
		(
			icons::EXPORT,
			lang.toolbar_export(),
			Command::Export(ExportCommand::Export),
		),
		(
			icons::SETTINGS,
			lang.toolbar_settings(),
			Command::Chrome(ChromeCommand::Settings),
		),
		(
			icons::OUTLINE,
			lang.toolbar_outline(),
			Command::Document(DocumentCommand::Outline),
		),
	]
	.into_iter()
	.enumerate()
	.filter_map(|(i, (icon, label, action))| {
		let mut b = button(
			label,
			action,
			Rect {
				x: frame.toolbar_x
					+ i.saturating_sub(1) as f32
						* (frame.toolbar_button_size + CONTROL_GAP),
				y: (super::TOP - frame.toolbar_button_size) / 2.0,
				w: frame.toolbar_button_size,
				h: frame.toolbar_button_size,
			},
		);
		if action == Command::Document(DocumentCommand::NewPage) {
			b.rect = frame.new_page?;
		}
		b.icon = Some(icon);
		b.clip = Some(Rect {
			x: frame.left_inset,
			y: 0.,
			w: (frame.width - frame.left_inset).max(0.),
			h: super::TOP,
		});
		b.kind = ButtonKind::Quiet;
		b.active = action == Command::Document(DocumentCommand::Outline)
			&& outline_open;
		Some(b)
	})
	.collect()
}
pub(super) fn settings_form(
	ui: &mut TextShaper,
	interaction: &crate::app::widgets::Drawn<'_>,
	page: &super::super::settings_panel::Model,
	width: f32,
	height: f32,
	backend: Option<wgpu::Backend>,
	phone: bool,
) -> Form {
	if interaction.panel != PanelPage::Settings(PanelTab::About) {
		return reader_form(
			ui,
			page,
			page.settings_scroll().offset(),
			width,
			height,
			phone,
		);
	}
	components::appearance(ui);
	let t = page.lang();
	let width_available = panel_rect(width, height).w - components::INSET * 2.0;
	let mut rows: Vec<_> =
		wrap(ui, t.about_description(), 13.0, width_available)
			.into_iter()
			.map(|line| Row::new(line, vec![]))
			.collect();
	rows.insert(0, Row::icon(icons::APP));
	for (index, (name, value)) in crate::diagnostics::fields(t, backend)
		.into_iter()
		.enumerate()
	{
		let row = Row::new(t.diagnostics_row(name, value), vec![]);
		rows.push(if index == 0 {
			row.section(t.section_diagnostics())
		} else {
			row
		});
	}
	rows.extend([
		Row::new(
			t.about_created_by(
				env!("CARGO_PKG_AUTHORS"),
				env!("CARGO_PKG_LICENSE"),
			),
			vec![],
		)
		.section(t.section_project()),
		Row::link(
			env!("CARGO_PKG_REPOSITORY"),
			Command::Chrome(ChromeCommand::OpenProject),
		),
	]);
	let mut form = Form::new(
		width,
		height,
		page.settings_scroll().offset(),
		rows,
		Some(Command::Chrome(ChromeCommand::Settings)),
		false,
		t,
	);
	form.footer(
		ui,
		&[(
			t.about_copy_diagnostics(),
			Command::Chrome(ChromeCommand::CopyDiagnostics),
			ButtonKind::Standard,
		)],
	);
	form.preview_control();
	form
}

#[cfg(test)]
pub(super) fn draw_controls(
	ui: &mut TextShaper,
	interaction: &crate::app::widgets::Drawn<'_>,
	page: &super::super::settings_panel::Model,
	size: (f32, f32),
	backend: Option<wgpu::Backend>,
	phone: bool,
	restart_pending: bool,
) -> Vec<Draw> {
	if interaction.panel_open() {
		let form = settings_form(
			ui,
			interaction,
			page,
			size.0,
			size.1,
			backend,
			phone,
		)
		.without_header()
		.preview(page.settings_preview);
		draw_controls_form(ui, interaction, page, size, restart_pending, &form)
	} else {
		draw_toolbar(ui, interaction, size.0, page.lang())
	}
}
pub(super) fn draw_controls_form(
	ui: &mut TextShaper,
	interaction: &crate::app::widgets::Drawn<'_>,
	page: &super::super::settings_panel::Model,
	size: (f32, f32),
	restart_pending: bool,
	form: &Form,
) -> Vec<Draw> {
	let (width, height) = size;
	if interaction.panel_open() {
		let t = page.lang();
		let rect = form.rect;
		let mut out = form.draw(
			ui,
			interaction,
			"",
			if rect.h < 300.0
				|| interaction.panel == PanelPage::Settings(PanelTab::About)
			{
				""
			} else if restart_pending {
				t.panel_restart()
			} else {
				t.panel_saved()
			},
			if restart_pending {
				C::Warning
			} else {
				C::Muted
			},
			(width, height),
		);
		out.extend(super::components::draw_settings_header(
			ui,
			interaction,
			rect,
			if interaction.panel == PanelPage::Settings(PanelTab::About) {
				PanelTab::About
			} else {
				PanelTab::Generic
			},
			page.settings_preview,
			t,
		));
		out
	} else {
		draw_toolbar(ui, interaction, width, page.lang())
	}
}
pub(super) fn draw_toolbar(
	ui: &mut TextShaper,
	interaction: &crate::app::widgets::Drawn<'_>,
	width: f32,
	lang: Lang,
) -> Vec<Draw> {
	draw_toolbar_at(
		ui,
		interaction,
		Layout::new(WindowBorder::Macos, true, width, 0.0, false, false),
		lang,
	)
}
pub(super) fn draw_toolbar_at(
	ui: &mut TextShaper,
	interaction: &crate::app::widgets::Drawn<'_>,
	frame: Layout,
	lang: Lang,
) -> Vec<Draw> {
	components::appearance(ui);
	let idle = InteractionState::default();
	let idle = crate::app::widgets::Drawn::new(&idle, None);
	let state = if interaction.panel_open() || interaction.overlays.modal_open()
	{
		&idle
	} else {
		interaction
	};
	let icon_size = if frame.style == WindowBorder::Macos {
		20.0
	} else {
		18.0
	};
	toolbar_controls_at(frame, interaction.overlays.outline.open(), lang)
		.iter()
		.flat_map(|b| components::draw_icon_button(ui, state, b, icon_size))
		.collect()
}

#[cfg(test)]
#[path = "controls_tests.rs"]
mod tests;
