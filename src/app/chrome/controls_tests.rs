use super::*;
use crate::app::TOP;
use crate::lang::Lang;
use crate::layout::Paint;
use crate::state::{
	ChromeCommand, DocumentCommand, ExportCommand, SearchCommand,
	SettingsCommand,
};
use crate::state::{InteractionState, PanelPage, PanelTab};

fn drawn(interaction: &InteractionState) -> crate::app::widgets::Drawn<'_> {
	crate::app::widgets::Drawn::new(interaction, None)
}

#[test]
fn settings_expose_independent_sidebar_widths_in_every_layout_and_language() {
	let mut ui = crate::test_support::shaper();
	for lang in Lang::ALL {
		let settings = ReaderSettings {
			lang: Some(*lang),
			..Default::default()
		};
		for phone in [false, true] {
			for sidebar in [Sidebar::Folder, Sidebar::Outline, Sidebar::Tabs] {
				for step in [-1, 1] {
					let command = Command::Settings(
						SettingsCommand::SidebarWidth(sidebar, step),
					);
					let offered = sidebar == Sidebar::Outline
						|| (sidebar == Sidebar::Tabs) == phone;
					let initial =
						reader_form(&mut ui, &settings, 0., 360., 760., phone);
					let scroll = initial.reveal(command.widget_id());
					let form = reader_form(
						&mut ui, &settings, scroll, 360., 760., phone,
					);
					assert_eq!(
						form.visible_buttons()
							.iter()
							.any(|b| b.action == command),
						offered
					);
				}
			}
		}
	}
}

#[test]
fn platform_toolbars_keep_hover_targets_and_caption_groups_separate() {
	let mut ui = crate::test_support::shaper();
	for width in [500.0, 820.0, 1200.0] {
		for style in [
			WindowBorder::Macos,
			WindowBorder::Windows,
			WindowBorder::Breeze,
		] {
			for fullscreen in [false, true] {
				let frame =
					Layout::new(style, false, width, 300.0, fullscreen, false);
				let buttons = toolbar_controls_at(frame, false, Lang::En);
				let first = &buttons[0];
				let interaction = InteractionState {
					pointer: crate::app::pointer::State::at((
						first.rect.x + first.rect.w / 2.0,
						TOP / 2.0,
					)),
					..Default::default()
				};
				let draws = draw_toolbar_at(
					&mut ui,
					&drawn(&interaction),
					frame,
					Lang::En,
				);
				let idle = InteractionState {
					pointer: crate::app::pointer::State::at((-1.0, -1.0)),
					..Default::default()
				};
				let rest =
					draw_toolbar_at(&mut ui, &drawn(&idle), frame, Lang::En);
				let icon_size = if style == WindowBorder::Macos {
					20.0
				} else {
					18.0
				};
				let ink = |draws: &[Draw]| {
					let x = first.rect.x + (first.rect.w - icon_size) / 2.0;
					draws.iter().find_map(|draw| match draw {
						Draw::Icon {
							paint: Paint::Styled(Condition::Button, color),
							x: icon_x,
							..
						} if (*icon_x - x).abs() < 0.001 => Some(*color),
						_ => None,
					})
				};
				assert!(!draws.iter().any(|draw| matches!(draw,
					Draw::Rect(rect, Paint::Styled(Condition::Button, C::HoverBackground)) if (rect.x, rect.y, rect.w, rect.h) == (first.rect.x, first.rect.y, first.rect.w, first.rect.h))));
				assert_eq!(ink(&rest), Some(C::Muted));
				assert_eq!(ink(&draws), Some(C::Color));
				let icons: Vec<_> = draws
					.iter()
					.filter_map(|draw| match draw {
						Draw::Icon { x, y, size, .. } => Some((*x, *y, *size)),
						_ => None,
					})
					.collect();
				assert_eq!(icons.len(), buttons.len());
				for (b, &(x, y, size)) in buttons.iter().zip(&icons) {
					assert_eq!(size, icon_size);
					assert_eq!(x + size / 2.0, b.rect.x + b.rect.w / 2.0);
					assert_eq!(y + size / 2.0, TOP / 2.0);
					assert!(b.rect.intersect(frame.tabs).is_none());
					if !fullscreen {
						assert!(frame.captions().iter().all(|(_, caption)| {
							caption.intersect(b.rect).is_none()
						}));
					}
				}
				let captions = super::super::frame::draw(frame);
				assert!(
					!captions
						.iter()
						.any(|draw| matches!(draw, Draw::Rect(_, _)))
				);
				if style != WindowBorder::Macos && !fullscreen {
					let mut controls: Vec<_> = buttons
						.iter()
						.filter(|b| {
							b.action
								!= Command::Document(DocumentCommand::NewPage)
						})
						.map(|b| b.rect)
						.collect();
					controls.extend(frame.captions().map(|(_, rect)| rect));
					for pair in controls.windows(2) {
						assert_eq!(pair[0].w, first.rect.w);
						assert_eq!(pair[1].w, first.rect.w);
						assert_eq!(pair[0].y, pair[1].y);
						assert_eq!(pair[0].h, pair[1].h);
						assert_eq!(
							pair[1].x - pair[0].x - pair[0].w,
							CONTROL_GAP
						);
					}
				}
			}
		}
	}
}

#[test]
fn window_border_dropdown_exposes_all_borders_and_marks_the_saved_choice() {
	let mut shaper = crate::test_support::shaper();
	let borders = [
		WindowBorder::System,
		WindowBorder::Macos,
		WindowBorder::Windows,
		WindowBorder::Breeze,
	];
	for (index, selected) in borders.into_iter().enumerate() {
		let settings = ReaderSettings {
			window_border: selected,
			..Default::default()
		};
		let scroll = form(&mut shaper, &settings, 0.0, 500.0, 300.0).reveal(
			Command::Chrome(ChromeCommand::ToggleDropdown(
				DropdownId::WindowBorder,
				index,
			))
			.widget_id(),
		);
		let form = form(&mut shaper, &settings, scroll, 500.0, 300.0);
		assert!(form.buttons.iter().any(|button| {
			button.action
				== Command::Chrome(ChromeCommand::ToggleDropdown(
					DropdownId::WindowBorder,
					index,
				))
		}));
		let menu = form
			.menu(
				&mut crate::app::dropdown::Dropdown::new(
					DropdownId::WindowBorder,
					index,
				),
				(500.0, 300.0),
			)
			.unwrap();
		assert_eq!(menu.options, borders.len());
		assert_eq!(
			menu.chosen(),
			Some(Command::Settings(SettingsCommand::WindowBorder(selected)))
		);
		for (button, border) in menu.buttons.iter().zip(&borders[menu.offset..])
		{
			assert_eq!(
				button.action,
				Command::Settings(SettingsCommand::WindowBorder(*border))
			);
			assert_eq!(button.active, selected == *border);
		}
	}
}
#[test]
fn panel_exposes_first_line_indent_presets() {
	let mut shaper = crate::test_support::shaper();
	let settings = ReaderSettings::default();
	let scroll = form(&mut shaper, &settings, 0.0, 1200.0, 800.0)
		.reveal(Command::Settings(SettingsCommand::Indent(0)).widget_id());
	let buttons =
		form(&mut shaper, &settings, scroll, 1200.0, 800.0).visible_buttons();
	for (em, label) in [(0, "Off"), (1, "1 em"), (2, "2 em"), (3, "3 em")] {
		let button = buttons
			.iter()
			.find(|b| {
				b.action == Command::Settings(SettingsCommand::Indent(em))
			})
			.expect("indent preset");
		assert_eq!(button.label, label);
	}
}
#[test]
fn panel_toggles_outline_pinning_only_on_desktop() {
	let mut shaper = crate::test_support::shaper();
	for enabled in [false, true] {
		let settings = ReaderSettings {
			outline_pinned: enabled,
			..Default::default()
		};
		let initial = form(&mut shaper, &settings, 0.0, 1200.0, 800.0);
		let scroll = initial.reveal(
			Command::Settings(SettingsCommand::OutlinePinned).widget_id(),
		);
		let button = form(&mut shaper, &settings, scroll, 1200.0, 800.0)
			.visible_buttons()
			.into_iter()
			.find(|b| {
				b.action == Command::Settings(SettingsCommand::OutlinePinned)
			})
			.expect("outline pin toggle");
		assert_eq!(button.label, if enabled { "On" } else { "Off" });
		assert_eq!(button.active, enabled);
	}
	let mut ui = crate::test_support::shaper();
	let settings = ReaderSettings::default();
	for phone in [false, true] {
		let mut offered = false;
		for step in [0.0, 200.0, 400.0, 600.0, 800.0] {
			let form =
				reader_form(&mut ui, &settings, step, 500.0, 360.0, phone);
			if form.visible_buttons().iter().any(|b| {
				b.action == Command::Settings(SettingsCommand::OutlinePinned)
			}) {
				offered = true;
			}
		}
		assert_eq!(offered, !phone, "phone={phone}");
	}
}

#[test]
fn panel_toggles_the_footer_path() {
	let mut shaper = crate::test_support::shaper();
	for (enabled, expected) in [(false, "Off"), (true, "On")] {
		let settings = ReaderSettings {
			footer_path: enabled,
			..Default::default()
		};
		let initial = form(&mut shaper, &settings, 0.0, 1200.0, 800.0);
		let scroll = initial
			.reveal(Command::Settings(SettingsCommand::FooterPath).widget_id());
		let button = form(&mut shaper, &settings, scroll, 1200.0, 800.0)
			.visible_buttons()
			.into_iter()
			.find(|b| {
				b.action == Command::Settings(SettingsCommand::FooterPath)
			})
			.expect("footer path toggle");
		assert_eq!(button.label, expected);
	}
}

#[test]
fn codeblock_theme_dropdown_follows_mvss_by_default_and_lists_embedded_themes()
{
	let mut shaper = crate::test_support::shaper();
	let themes: Vec<_> = markview_layout::codeblock_themes().collect();
	for lang in Lang::ALL {
		for selected in [None, Some("none"), Some("Nord")] {
			let settings = ReaderSettings {
				lang: Some(*lang),
				codeblock_theme_override: selected.map(str::to_owned),
				..Default::default()
			};
			let index = match selected {
				None => 0,
				Some("none") => 1,
				Some(name) => {
					themes.iter().position(|theme| *theme == name).unwrap() + 2
				}
			};
			let toggle = Command::Chrome(ChromeCommand::ToggleDropdown(
				DropdownId::CodeblockTheme,
				index,
			));
			let scroll = form(&mut shaper, &settings, 0.0, 1200.0, 800.0)
				.reveal(toggle.widget_id());
			let form = form(&mut shaper, &settings, scroll, 1200.0, 800.0);
			let control = form
				.buttons
				.iter()
				.find(|button| {
					matches!(
						button.action,
						Command::Chrome(ChromeCommand::ToggleDropdown(
							DropdownId::CodeblockTheme,
							_
						))
					)
				})
				.expect("code block theme chooser");
			assert_eq!(
				control.label,
				match selected {
					None => lang.settings_codeblock_theme_follow(),
					Some("none") => lang.settings_codeblock_theme_none(),
					Some(name) => name,
				}
			);
			let menu = form
				.menu(
					&mut crate::app::dropdown::Dropdown::new(
						DropdownId::CodeblockTheme,
						index,
					),
					(1200.0, 800.0),
				)
				.unwrap();
			assert_eq!(menu.options, themes.len() + 2);
			assert_eq!(
				menu.chosen(),
				Some(Command::Settings(SettingsCommand::CodeblockTheme(
					selected
				)))
			);
			for (slot, button) in menu.buttons.iter().enumerate() {
				let expected = match menu.offset + slot {
					0 => SettingsCommand::CodeblockTheme(None),
					1 => SettingsCommand::CodeblockTheme(Some("none")),
					index => {
						SettingsCommand::CodeblockTheme(Some(themes[index - 2]))
					}
				};
				assert_eq!(button.action, Command::Settings(expected));
			}
		}
	}
}

#[test]
fn panel_toggles_folder_preview_tabs() {
	let mut shaper = crate::test_support::shaper();
	for enabled in [false, true] {
		let settings = ReaderSettings {
			folder_preview_tabs: enabled,
			..Default::default()
		};
		let initial = form(&mut shaper, &settings, 0.0, 1200.0, 800.0);
		let scroll = initial.reveal(
			Command::Settings(SettingsCommand::FolderPreviewTabs).widget_id(),
		);
		let button = form(&mut shaper, &settings, scroll, 1200.0, 800.0)
			.visible_buttons()
			.into_iter()
			.find(|b| {
				b.action
					== Command::Settings(SettingsCommand::FolderPreviewTabs)
			})
			.expect("folder preview tabs toggle");
		assert_eq!(button.label, if enabled { "On" } else { "Off" });
		assert_eq!(button.active, enabled);
	}
}

#[test]
fn panel_toggles_codeblock_wrapping() {
	let mut shaper = crate::test_support::shaper();
	let mut label = |wrap| {
		let settings = ReaderSettings {
			codeblock_wrap: wrap,
			..Default::default()
		};
		let initial = form(&mut shaper, &settings, 0.0, 1200.0, 800.0);
		// The list is longer than the panel, so the last row is only on
		// screen once something has revealed it.
		let scroll = initial
			.reveal(Command::Settings(SettingsCommand::CodeWrap).widget_id());
		form(&mut shaper, &settings, scroll, 1200.0, 800.0)
			.visible_buttons()
			.into_iter()
			.find(|b| b.action == Command::Settings(SettingsCommand::CodeWrap))
			.expect("wrap toggle")
			.label
	};
	assert_eq!(label(false), "Off");
	assert_eq!(label(true), "On");
}
#[test]
fn controls_fit_minimum_window_and_panel_focus_has_no_document_actions() {
	for (width, height) in [(536.0, 300.0), (820.0, 600.0), (1200.0, 800.0)] {
		let mut shaper = crate::test_support::shaper();
		let panel = panel_rect(width, height);
		if width < 640.0 {
			assert_eq!(panel.y, 0.0);
		} else {
			assert!(panel.y >= TOP, "the dialog leaves the toolbar visible");
		}
		for button in controls(
			&mut shaper,
			&ReaderSettings::default(),
			true,
			width,
			height,
		) {
			assert!(panel.contains(button.rect.x, button.rect.y));
			assert!(panel.contains(
				button.rect.x + button.rect.w,
				button.rect.y + button.rect.h
			));
			assert_ne!(button.action, Command::Document(DocumentCommand::Open));
		}
		for button in controls(
			&mut shaper,
			&ReaderSettings::default(),
			false,
			width,
			height,
		) {
			assert!(button.rect.x + button.rect.w <= width);
		}
		let toolbar = controls(
			&mut shaper,
			&ReaderSettings::default(),
			false,
			width,
			height,
		);
		let mut expected = vec![Command::Document(DocumentCommand::NewPage)];
		expected.push(if markview_platform::folder_reveal() {
			Command::Chrome(ChromeCommand::RevealFolder)
		} else {
			Command::Search(SearchCommand::SearchOpen)
		});
		expected.extend([
			Command::Export(ExportCommand::Export),
			Command::Chrome(ChromeCommand::Settings),
			Command::Document(DocumentCommand::Outline),
		]);
		assert_eq!(
			toolbar.iter().map(|b| b.action).collect::<Vec<_>>(),
			expected
		);
		let last = toolbar.last().expect("a toolbar button");
		assert_eq!(last.rect.x + last.rect.w, width - 16.0);
		assert!(toolbar.iter().all(|b| b.rect.y + b.rect.h < TOP));
	}
}
/// Chinese labels are narrower than their English counterparts, but nothing
/// relies on that: the panel is a fixed grid, so the same bounds hold.
#[test]
fn the_chinese_panel_keeps_its_controls_inside_the_panel() {
	let settings = ReaderSettings {
		lang: Some(Lang::ZhHans),
		..Default::default()
	};
	for (width, height) in [(500.0, 300.0), (820.0, 600.0), (1200.0, 800.0)] {
		let mut shaper = crate::test_support::shaper();
		let panel = panel_rect(width, height);
		let buttons = controls(&mut shaper, &settings, true, width, height);
		for button in &buttons {
			assert!(
				panel.contains(button.rect.x, button.rect.y)
					&& panel.contains(
						button.rect.x + button.rect.w,
						button.rect.y + button.rect.h
					),
				"{width}x{height}: {:?} leaves the panel",
				button.action
			);
		}
		for (index, a) in buttons.iter().enumerate() {
			for b in &buttons[index + 1..] {
				assert!(
					a.widget()
						.hit_rect()
						.unwrap()
						.intersect(b.widget().hit_rect().unwrap())
						.is_none(),
					"{width}x{height}: {:?} overlaps {:?}",
					a.action,
					b.action
				);
			}
		}
	}
}
/// Chinese prose has no spaces, so the About page's wrapper has to break
/// between characters; at the word boundaries English offers it would run the
/// whole description past the panel edge.
#[test]
fn a_chinese_description_wraps_inside_the_column() {
	let mut shaper = crate::test_support::shaper();
	let description = Lang::ZhHans.about_description();
	for width in [100.0, 160.0, 240.0] {
		let lines = wrap(&mut shaper, description, 13.0, width);
		assert!(lines.len() > 1, "a {width}-pixel column breaks it");
		for line in &lines {
			assert!(
				shaper.text_width(line, 13.0) <= width,
				"{line:?} is wider than {width}"
			);
		}
		// Breaking moves text around; it never drops or reorders a character.
		assert_eq!(
			lines.concat().replace(' ', ""),
			description.replace(' ', "")
		);
	}
}
#[test]
fn the_outline_button_carries_its_icon_and_toggled_state() {
	let outline = |open: bool| -> Button {
		toolbar_controls(1200.0, open, Lang::En)
			.into_iter()
			.find(|b| b.action == Command::Document(DocumentCommand::Outline))
			.expect("the toolbar has an outline button")
	};
	let closed = outline(false);
	assert!(closed.icon.is_some());
	assert!(!closed.active);
	assert!(outline(true).active);
	// The drawer state reaches the drawn toolbar through interaction state.
	let mut outline_open = InteractionState::default();
	outline_open.overlays.outline.set_open(true);
	let draws = draw_toolbar(
		&mut crate::test_support::shaper(),
		&drawn(&outline_open),
		1200.0,
		Lang::En,
	);
	assert!(draws.iter().any(|draw| matches!(draw, Draw::Icon { .. })));
	for draw in draw_toolbar(
		&mut crate::test_support::shaper(),
		&drawn(&InteractionState::default()),
		1200.0,
		Lang::En,
	) {
		if let Draw::Icon { x, .. } = draw {
			assert!(x >= 0.0 && x + 20.0 <= 1200.0);
		}
	}
}

#[test]
fn the_toolbar_and_panel_close_buttons_carry_icons() {
	let mut shaper = crate::test_support::shaper();
	let toolbar = controls(
		&mut shaper,
		&ReaderSettings::default(),
		false,
		1200.0,
		800.0,
	);
	assert!(toolbar.iter().all(|button| button.icon.is_some()));
	let panel =
		controls(&mut shaper, &ReaderSettings::default(), true, 1200.0, 800.0);
	let close = panel
		.iter()
		.find(|button| {
			button.action == Command::Chrome(ChromeCommand::Settings)
		})
		.expect("panel close");
	assert_eq!(close.label, "Close");
	assert!(close.icon.is_some());
	let mut icons = 0;
	let panel_open = InteractionState {
		panel: PanelPage::Settings(PanelTab::Generic),
		..Default::default()
	};
	for draw in draw_controls(
		&mut shaper,
		&drawn(&panel_open),
		&crate::app::settings_panel::Model::default(),
		(1200.0, 800.0),
		None,
		false,
		false,
	) {
		if matches!(draw, Draw::Icon { .. }) {
			icons += 1;
		}
	}
	assert_eq!(icons, 2, "the panel draws its close and preview icons");
}

#[test]
fn outline_header_icons_share_a_stroke_width() {
	for icon in [icons::EXPAND_ALL, icons::COLLAPSE_ALL] {
		assert_eq!(icons::PIN[0].stroke_width, icon[0].stroke_width);
	}
}

/// The compiled buffers promise a unit box, and the renderer scales every
/// coordinate by the drawn size without clamping.
#[test]
fn compiled_icons_stay_inside_the_unit_box() {
	for icon in [
		icons::OPEN,
		icons::REVEAL,
		icons::SIDEBAR,
		icons::TREE_FOLDER,
		icons::TREE_FOLDER_OPEN,
		icons::TREE_MARKDOWN,
		icons::EXPORT,
		icons::DOWNLOAD,
		icons::REDOWNLOAD,
		icons::SETTINGS,
		icons::SETTINGS_MINUS,
		icons::OUTLINE,
		icons::PIN,
		icons::BACKLINKS,
		icons::EXPAND_ALL,
		icons::COLLAPSE_ALL,
		icons::CLOSE,
		icons::BACK,
		icons::UP,
		icons::DOWN,
		icons::MINUS,
		icons::PLUS,
		icons::EYE,
		icons::EYE_OFF,
	] {
		assert!(!icon.is_empty());
		for figure in icon {
			assert!(!figure.commands.is_empty());
			assert!(figure.fill || figure.stroke_width > 0.0);
			for (x, y) in coordinates(figure.commands) {
				assert!(
					(0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y),
					"icon left the unit box at {x}, {y}"
				);
			}
		}
	}
}
fn coordinates(
	commands: &[markview_layout::scene::PathCommand],
) -> Vec<(f64, f64)> {
	use markview_layout::scene::PathCommand as P;
	commands
		.iter()
		.flat_map(|command| match *command {
			P::MoveTo { x, y } | P::LineTo { x, y } => vec![(x, y)],
			P::QuadTo { x1, y1, x, y } => vec![(x1, y1), (x, y)],
			P::CubicTo {
				x1,
				y1,
				x2,
				y2,
				x,
				y,
			} => {
				vec![(x1, y1), (x2, y2), (x, y)]
			}
			P::Close => Vec::new(),
		})
		.collect()
}

#[test]
fn preview_keeps_controls_reachable_and_exit_icon_opaque() {
	let mut ui = crate::test_support::shaper();
	let settings = ReaderSettings::default();
	let normal = form(&mut ui, &settings, 0.0, 1200.0, 800.0);
	let preview = form(&mut ui, &settings, 0.0, 1200.0, 800.0).preview(true);
	for (a, b) in normal
		.visible_buttons()
		.iter()
		.zip(preview.visible_buttons())
	{
		assert_eq!(a.action, b.action);
		assert_eq!(
			(a.rect.x, a.rect.y, a.rect.w, a.rect.h),
			(b.rect.x, b.rect.y, b.rect.w, b.rect.h)
		);
	}
	let mut preview = crate::app::settings_panel::Model::default();
	preview.settings_preview = true;
	let previewing = InteractionState {
		panel: PanelPage::Settings(PanelTab::Generic),
		..Default::default()
	};
	let draws = draw_controls(
		&mut ui,
		&drawn(&previewing),
		&preview,
		(1200.0, 800.0),
		None,
		false,
		false,
	);
	let Draw::Rect(_, paint) = draws[0] else {
		panic!("preview panel background");
	};
	assert!((ui.stylesheet.paint(paint)[3] - 0.25).abs() < 0.005);
	let alphas: Vec<_> = draws
		.iter()
		.filter_map(|draw| match draw {
			Draw::Icon { paint, .. } => Some(ui.stylesheet.paint(*paint)[3]),
			_ => None,
		})
		.collect();
	assert_eq!(alphas.len(), 2);
	assert!(alphas.iter().all(|alpha| *alpha == 1.0));
	assert!(!draws.iter().any(|draw| matches!(draw, Draw::Box { .. })));
}
#[test]
fn file_and_style_folder_controls_are_desktop_only() {
	use super::super::styles::{StylesTarget, style_controls};
	let mut ui = crate::test_support::shaper();
	let settings = ReaderSettings::default();
	for (width, height) in [(360.0, 740.0), (820.0, 600.0)] {
		let buttons =
			form(&mut ui, &settings, 0.0, width, height).visible_buttons();
		assert_eq!(
			buttons
				.iter()
				.any(|b| b.action
					== Command::Settings(SettingsCommand::OpenConfig)),
			!markview_platform::touch_layout()
		);
		assert!(
			buttons
				.iter()
				.any(|b| b.action == Command::Settings(SettingsCommand::Reset))
		);
		for target in [StylesTarget::Reader, StylesTarget::Export] {
			let buttons =
				style_controls(target, None, false, width, height, Lang::En);
			assert_eq!(
				buttons.iter().any(|b| b.action
					== Command::Settings(SettingsCommand::StylesFolder)),
				!markview_platform::touch_layout()
			);
			assert!(
				buttons
					.iter()
					.any(|b| b.action
						== Command::Chrome(ChromeCommand::Settings))
			);
		}
	}
}

#[test]
fn panel_offers_scroll_speed_only_on_desktop() {
	let mut shaper = crate::test_support::shaper();
	for phone in [false, true] {
		for width in [500.0, 1200.0] {
			let buttons = reader_form(
				&mut shaper,
				&ReaderSettings::default(),
				0.0,
				width,
				800.0,
				phone,
			)
			.visible_buttons();
			for action in [
				Command::Settings(SettingsCommand::ScrollSpeed(-1)),
				Command::Settings(SettingsCommand::ScrollSpeed(1)),
			] {
				assert_eq!(
					buttons.iter().any(|b| b.action == action),
					!markview_platform::touch_layout(),
					"{action:?}, phone={phone}, width={width}"
				);
			}
		}
	}
}

#[test]
fn about_tab_keeps_navigation_and_scrolls_on_short_windows() {
	assert_eq!(
		icons::APP.len(),
		4,
		"both pages and both halves of the book"
	);
	assert!(icons::APP[1].commands.iter().any(|command| matches!(command, markview_layout::scene::PathCommand::MoveTo { x, .. } if *x > 0.5)));
	let mut ui = crate::test_support::shaper();
	let interaction = InteractionState {
		panel: PanelPage::Settings(PanelTab::About),
		..Default::default()
	};
	for (width, height) in [(500.0, 300.0), (820.0, 600.0), (820.0, 800.0)] {
		let form = settings_form(
			&mut ui,
			&drawn(&interaction),
			&crate::app::settings_panel::Model::default(),
			width,
			height,
			None,
			false,
		);
		assert_eq!(form.max_scroll > 0.0, height < 800.0);
		assert!(form.buttons.iter().all(|b| matches!(
			b.action,
			Command::Chrome(ChromeCommand::Settings)
				| Command::Settings(SettingsCommand::SettingsPreview)
				| Command::Chrome(ChromeCommand::CopyDiagnostics)
				| Command::Chrome(ChromeCommand::OpenProject)
		)));
		let copy = form
			.buttons
			.iter()
			.find(|b| {
				b.action == Command::Chrome(ChromeCommand::CopyDiagnostics)
			})
			.unwrap();
		assert!(copy.icon.is_some());
		assert!(form.visible_buttons().iter().any(
			|b| b.action == Command::Chrome(ChromeCommand::CopyDiagnostics)
		));
		let project = form
			.buttons
			.iter()
			.find(|b| b.action == Command::Chrome(ChromeCommand::OpenProject))
			.unwrap();
		assert_eq!(project.label, env!("CARGO_PKG_REPOSITORY"));
		assert_eq!(
			form.visible_buttons().iter().any(
				|b| b.action == Command::Chrome(ChromeCommand::OpenProject)
			),
			height != 300.0
		);
		let scrolled = InteractionState {
			panel: interaction.panel,
			..Default::default()
		};
		let mut page = crate::app::settings_panel::Model::default();
		*page.settings_scroll_mut() = form
			.reveal(Command::Chrome(ChromeCommand::OpenProject).widget_id())
			.into();
		let bottom = settings_form(
			&mut ui,
			&drawn(&scrolled),
			&page,
			width,
			height,
			None,
			false,
		);
		assert!(
			bottom.visible_buttons().iter().any(
				|b| b.action == Command::Chrome(ChromeCommand::OpenProject)
			)
		);
		let tabs =
			components::tab_controls(form.rect, PanelTab::About, Lang::En);
		assert_eq!(tabs.len(), 4);
		assert_eq!(tabs.iter().filter(|b| b.active).count(), 1);
		assert!(tabs.iter().any(|b| b.active
			&& b.action
				== Command::Chrome(ChromeCommand::SettingsTab(
					PanelTab::About
				))));
		assert!(tabs.iter().all(|b| {
			form.rect.contains(b.rect.x + b.rect.w, b.rect.y + b.rect.h)
		}));
		let draws = draw_controls(
			&mut ui,
			&drawn(&interaction),
			&crate::app::settings_panel::Model::default(),
			(width, height),
			None,
			false,
			false,
		);
		let icon = draws
			.iter()
			.find_map(|draw| {
				let Draw::Clipped { draws, .. } = draw else {
					return None;
				};
				draws.iter().find_map(|draw| match draw {
					Draw::Icon { x, size, .. } if *size == 64.0 => {
						Some((*x, *size))
					}
					_ => None,
				})
			})
			.expect("application icon in the scrolling body");
		assert!(
			(icon.0 + icon.1 / 2.0 - (form.rect.x + form.rect.w / 2.0)).abs()
				< 0.01
		);
	}
}

/// The interface's own language row, which is the reason the list exists: it
/// offers every language the build carries, so adding one costs a locale file
/// and a variant rather than an edit here.
#[test]
fn the_language_row_offers_every_language_the_build_carries() {
	let settings = ReaderSettings::default();
	let t = settings.lang();
	let entries = language_options(t, &settings);
	assert_eq!(entries.len(), 1 + Lang::ALL.len());
	assert_eq!(entries.iter().filter(|entry| entry.active).count(), 1);
	// Following the system comes first and is named in the language in force.
	assert_eq!(entries[0].label, t.settings_language_system());
	assert_eq!(
		entries[0].action,
		Command::Settings(SettingsCommand::Language(None))
	);
	assert!(entries[0].active);
	// Every language names itself.
	for (entry, lang) in entries[1..].iter().zip(Lang::ALL) {
		assert_eq!(entry.label, lang.language_name());
		assert_eq!(
			entry.action,
			Command::Settings(SettingsCommand::Language(Some(*lang)))
		);
		assert!(!entry.active);
	}

	// A chosen language marks itself rather than the system.
	let settings = ReaderSettings {
		lang: Some(Lang::ZhHans),
		..Default::default()
	};
	let entries = language_options(settings.lang(), &settings);
	assert!(!entries[0].active);
	assert!(entries.iter().any(|entry| {
		entry.active
			&& entry.action
				== Command::Settings(SettingsCommand::Language(Some(
					Lang::ZhHans,
				)))
	}));
}

/// The closed control shows the language in force, and is marked as opening a
/// list rather than stepping through options.
#[test]
fn the_language_control_shows_the_language_in_force() {
	for (lang, expected) in [
		(None, Lang::En.settings_language_system()),
		(Some(Lang::ZhHans), Lang::ZhHans.language_name()),
		(Some(Lang::En), Lang::En.language_name()),
	] {
		let settings = ReaderSettings {
			lang,
			..Default::default()
		};
		let buttons = controls(
			&mut crate::test_support::shaper(),
			&settings,
			true,
			1200.0,
			800.0,
		);
		let control = buttons
			.iter()
			.find(|button| {
				matches!(
					button.action,
					Command::Chrome(ChromeCommand::ToggleDropdown(
						DropdownId::Language,
						_
					))
				)
			})
			.expect("the language control");
		assert_eq!(control.label, expected);
		assert!(control.marker.is_some(), "the control is marked");
		// Opening the list starts on the option in force.
		let Command::Chrome(ChromeCommand::ToggleDropdown(_, highlight)) =
			control.action
		else {
			unreachable!()
		};
		let entries = language_options(settings.lang(), &settings);
		assert!(entries[highlight].active);
	}
}

#[test]
fn single_instance_control_reflects_the_saved_choice() {
	let mut shaper = crate::test_support::shaper();
	for enabled in [false, true] {
		let settings = ReaderSettings {
			single_instance: enabled,
			restore_session: enabled,
			..Default::default()
		};
		let scroll = form(&mut shaper, &settings, 0.0, 1200.0, 800.0).reveal(
			Command::Settings(SettingsCommand::SingleInstance).widget_id(),
		);
		let buttons = form(&mut shaper, &settings, scroll, 1200.0, 800.0)
			.visible_buttons();
		let button = buttons
			.iter()
			.find(|b| {
				b.action == Command::Settings(SettingsCommand::SingleInstance)
			})
			.unwrap();
		assert_eq!(button.active, enabled);
		let restore = buttons
			.iter()
			.find(|b| {
				b.action == Command::Settings(SettingsCommand::RestoreSession)
			})
			.unwrap();
		assert_eq!(restore.active, enabled);
	}
}

#[test]
fn launch_options_belong_to_the_interface_section() {
	let settings = ReaderSettings::default();
	let mut section = None;
	let mut found = 0;
	for row in rows(&settings, false) {
		section = row.section.or(section);
		if [
			settings.lang().settings_window_border(),
			settings.lang().settings_single_instance(),
		]
		.contains(&row.label.as_str())
		{
			assert_eq!(section, Some(settings.lang().section_interface()));
			found += 1;
		}
	}
	assert_eq!(
		found,
		if markview_platform::touch_layout() {
			0
		} else {
			2
		}
	);
}

#[test]
fn markdown_dialect_preset_lists_gfm_and_obsidian() {
	let mut shaper = crate::test_support::shaper();
	for lang in Lang::ALL {
		for (index, selected) in [MarkdownFlavor::Gfm, MarkdownFlavor::Obsidian]
			.into_iter()
			.enumerate()
		{
			let settings = ReaderSettings {
				markdown_flavor: selected,
				lang: Some(*lang),
				..Default::default()
			};
			let scroll = form(&mut shaper, &settings, 0.0, 1200.0, 800.0)
				.reveal(
					Command::Chrome(
						crate::state::ChromeCommand::ToggleDropdown(
							DropdownId::MarkdownFlavor,
							index,
						),
					)
					.widget_id(),
				);
			let form = form(&mut shaper, &settings, scroll, 1200.0, 800.0);
			assert!(form.buttons.iter().any(|button| {
				button.action
					== Command::Chrome(
						crate::state::ChromeCommand::ToggleDropdown(
							DropdownId::MarkdownFlavor,
							index,
						),
					)
			}));
			let menu = form
				.menu(
					&mut crate::app::dropdown::Dropdown::new(
						DropdownId::MarkdownFlavor,
						index,
					),
					(1200.0, 800.0),
				)
				.unwrap();
			assert_eq!(menu.options, 2);
			assert_eq!(
				menu.chosen(),
				Some(Command::Settings(
					crate::state::SettingsCommand::MarkdownFlavor(selected)
				))
			);
			assert_eq!(menu.buttons[0].label, "GFM");
			assert_eq!(menu.buttons[1].label, "Obsidian");
		}
	}
}

#[test]
fn hard_breaks_stay_enabled_under_obsidian() {
	let mut shaper = crate::test_support::shaper();
	let gfm = ReaderSettings {
		markdown_flavor: MarkdownFlavor::Gfm,
		..Default::default()
	};
	let gfm_form = form(&mut shaper, &gfm, 0.0, 1200.0, 800.0);
	let hard = gfm_form
		.buttons
		.iter()
		.find(|b| {
			b.action
				== Command::Settings(crate::state::SettingsCommand::HardBreaks)
		})
		.expect("hard breaks");
	assert!(hard.enabled);
	assert_eq!(hard.label, "Off");
	assert!(gfm_form.buttons.iter().any(|b| b.action
		== Command::Settings(crate::state::SettingsCommand::HighlightMarks)
		&& b.enabled));

	let ofm = ReaderSettings {
		markdown_flavor: MarkdownFlavor::Obsidian,
		// Hard breaks are independent; only highlights are fixed by the preset.
		hard_breaks: true,
		highlight_marks: false,
		..Default::default()
	};
	let ofm_form = form(&mut shaper, &ofm, 0.0, 1200.0, 800.0);
	let hard = ofm_form
		.buttons
		.iter()
		.find(|b| {
			b.action
				== Command::Settings(crate::state::SettingsCommand::HardBreaks)
		})
		.expect("hard breaks stay visible");
	assert!(hard.enabled);
	assert_eq!(hard.label, "On");
	let highlight = ofm_form
		.buttons
		.iter()
		.find(|b| {
			b.action
				== Command::Settings(
					crate::state::SettingsCommand::HighlightMarks,
				)
		})
		.expect("highlight stays visible");
	assert!(!highlight.enabled);
	assert_eq!(highlight.label, "On");
	// The independent toggle remains available after scrolling into view.
	let scroll = ofm_form.reveal(
		Command::Settings(crate::state::SettingsCommand::HardBreaks)
			.widget_id(),
	);
	assert!(
		form(&mut shaper, &ofm, scroll, 1200.0, 800.0)
			.visible_buttons()
			.iter()
			.any(|b| b.action
				== Command::Settings(
					crate::state::SettingsCommand::HardBreaks
				)
				&& b.enabled)
	);
	// The preset control remains, labelled as Obsidian.
	let scroll = ofm_form.reveal(
		Command::Chrome(crate::state::ChromeCommand::ToggleDropdown(
			DropdownId::MarkdownFlavor,
			1,
		))
		.widget_id(),
	);
	let control = form(&mut shaper, &ofm, scroll, 1200.0, 800.0)
		.visible_buttons()
		.into_iter()
		.find(|b| {
			matches!(
				b.action,
				Command::Chrome(crate::state::ChromeCommand::ToggleDropdown(
					DropdownId::MarkdownFlavor,
					_
				))
			)
		})
		.expect("dialect preset");
	assert_eq!(control.label, "Obsidian");
}

#[test]
fn hard_breaks_are_independent_and_only_highlights_are_nested() {
	let settings = ReaderSettings {
		markdown_flavor: MarkdownFlavor::Gfm,
		..Default::default()
	};
	let mut found = 0;
	for row in rows(&settings, false) {
		if [
			settings.lang().settings_hard_breaks(),
			settings.lang().settings_grid_tables(),
			settings.lang().settings_math_dollars_block(),
			settings.lang().settings_highlight_marks(),
		]
		.contains(&row.label.as_str())
		{
			assert_eq!(
				row.nested,
				row.label == settings.lang().settings_highlight_marks()
			);
			assert!(row.enabled);
			assert!(row.section.is_none());
			found += 1;
		}
	}
	assert_eq!(found, 4);

	let ofm = ReaderSettings {
		markdown_flavor: MarkdownFlavor::Obsidian,
		..Default::default()
	};
	let mut found = 0;
	for row in rows(&ofm, false) {
		if [
			ofm.lang().settings_hard_breaks(),
			ofm.lang().settings_grid_tables(),
			ofm.lang().settings_math_dollars_block(),
			ofm.lang().settings_highlight_marks(),
		]
		.contains(&row.label.as_str())
		{
			let highlight = row.label == ofm.lang().settings_highlight_marks();
			assert_eq!(row.nested, highlight);
			assert_eq!(row.enabled, !highlight);
			assert!(row.section.is_none());
			found += 1;
		}
	}
	assert_eq!(found, 4);
}

#[test]
fn dialect_preset_uses_the_full_control_width_without_a_help_button() {
	let mut shaper = crate::test_support::shaper();
	for (width, phone) in [(1200.0, false), (360.0, true)] {
		let form = reader_form(
			&mut shaper,
			&ReaderSettings::default(),
			0.0,
			width,
			800.0,
			phone,
		);
		let dropdown = |id| {
			form.buttons
				.iter()
				.find(|button| {
					matches!(
						button.action,
						Command::Chrome(ChromeCommand::ToggleDropdown(found, _)) if found == id
					)
				})
				.unwrap()
		};
		let preset = dropdown(DropdownId::MarkdownFlavor);
		let language = dropdown(DropdownId::Language);
		assert_eq!(preset.rect.w, language.rect.w);
		assert_eq!(preset.label, "Obsidian");
		assert_eq!(
			form.buttons
				.iter()
				.filter(|button| button.rect.y == preset.rect.y)
				.count(),
			1
		);
	}
}

#[test]
fn panel_offers_only_preview_delay_presets() {
	let mut shaper = crate::test_support::shaper();
	for &lang in Lang::ALL {
		for preview_delay_ms in [100, 250, 375, 500] {
			let settings = ReaderSettings {
				lang: Some(lang),
				preview_delay_ms,
				..Default::default()
			};
			let command = Command::Settings(SettingsCommand::PreviewDelay(
				PreviewDelay::Fast,
			));
			let scroll = form(&mut shaper, &settings, 0.0, 360.0, 500.0)
				.reveal(command.widget_id());
			let form = form(&mut shaper, &settings, scroll, 360.0, 500.0);
			let visible = form.visible_buttons();
			let buttons: Vec<_> = visible
				.iter()
				.filter_map(|button| match button.action {
					Command::Settings(SettingsCommand::PreviewDelay(
						preset,
					)) => Some((preset, button.label.as_ref(), button.active)),
					_ => None,
				})
				.collect();
			assert_eq!(
				buttons,
				[
					(
						PreviewDelay::Fast,
						lang.settings_preview_delay_fast(),
						preview_delay_ms == 100
					),
					(
						PreviewDelay::Medium,
						lang.settings_preview_delay_medium(),
						preview_delay_ms == 250
					),
					(
						PreviewDelay::Slow,
						lang.settings_preview_delay_slow(),
						preview_delay_ms == 500
					),
				]
			);
		}
	}
}

#[test]
fn panel_offers_independent_segmented_preview_sizes() {
	use crate::settings::{PreviewKind, PreviewSize};
	let mut shaper = crate::test_support::shaper();
	let sizes = [
		PreviewSize::Off,
		PreviewSize::Small,
		PreviewSize::Medium,
		PreviewSize::Large,
	];
	for &lang in Lang::ALL {
		for width in [360.0, 420.0, 500.0, 1200.0] {
			for kind in [
				PreviewKind::Footnote,
				PreviewKind::Folder,
				PreviewKind::Link,
			] {
				for selected in sizes {
					let mut settings = ReaderSettings {
						lang: Some(lang),
						..Default::default()
					};
					settings.set_preview_size(kind, selected);
					let command = |size| {
						Command::Settings(SettingsCommand::PreviewSize(
							kind, size,
						))
					};
					let scroll =
						form(&mut shaper, &settings, 0.0, width, 800.0)
							.reveal(command(PreviewSize::Off).widget_id());
					let form =
						form(&mut shaper, &settings, scroll, width, 800.0);
					let buttons: Vec<_> = sizes
						.iter()
						.map(|size| {
							form.buttons
								.iter()
								.find(|button| button.action == command(*size))
								.unwrap()
						})
						.collect();
					for (button, (size, label)) in
						buttons.iter().zip(sizes.into_iter().zip([
							lang.settings_off(),
							lang.settings_preview_small(),
							lang.settings_preview_medium(),
							lang.settings_preview_large(),
						])) {
						assert_eq!(button.label, label);
						assert_eq!(button.active, selected == size);
						assert!(button.marker.is_none());
						components::appearance(&mut shaper);
						shaper.appearance = shaper
							.stylesheet
							.text(&shaper.appearance, Condition::Button);
						assert!(
							shaper.text_width(label, 13.0)
								<= button.rect.w - 8.0,
							"{lang:?} {width} {label}"
						);
					}
					for pair in buttons.windows(2) {
						assert_eq!(pair[0].rect.y, pair[1].rect.y);
						assert!(
							(pair[0].rect.x + pair[0].rect.w - pair[1].rect.x)
								.abs()
								< 0.001
						);
					}
				}
			}
		}
	}
}
