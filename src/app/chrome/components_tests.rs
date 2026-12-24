use super::*;
use crate::app::widgets::Drawn;
use crate::state::{
	ChromeCommand, DocumentCommand, ExportCommand, SettingsCommand,
};
use crate::{
	app::chrome::{controls, export},
	lang::Lang,
	settings::{ExportFormat, ExportSettings, ReaderSettings},
};

fn drawn(interaction: &InteractionState) -> Drawn<'_> {
	Drawn::new(interaction, None)
}

#[test]
fn settings_labels_and_buttons_center_visible_text_in_their_bands() {
	fn assert_centered(draws: &[Draw], center: f32) {
		let bounds: Vec<_> = draws
			.iter()
			.filter_map(|draw| {
				let Draw::Glyph(g) = draw else { return None };
				assert_ne!(
					g.id, 0,
					"the fixture must cover the label's characters"
				);
				let face =
					ttf_parser::Face::parse(g.font.data.data(), g.font.index)
						.unwrap();
				let bounds =
					face.glyph_bounding_box(ttf_parser::GlyphId(g.id))?;
				let scale = g.size / f32::from(face.units_per_em());
				Some((
					g.y - f32::from(bounds.y_max) * scale,
					g.y - f32::from(bounds.y_min) * scale,
				))
			})
			.collect();
		assert!(!bounds.is_empty());
		let top = bounds.iter().map(|b| b.0).fold(f32::INFINITY, f32::min);
		let bottom =
			bounds.iter().map(|b| b.1).fold(f32::NEG_INFINITY, f32::max);
		assert!(((top + bottom) / 2.0 - center).abs() < 0.001);
	}

	let rect = Rect {
		x: 24.0,
		y: 90.0,
		w: 320.0,
		h: 20.0,
	};
	let mut ui = crate::test_support::shaper();
	for rules in [
		"",
		"[[rule]]\nwhen=['ui']\nsize=1.4\nbaseline=-0.1\ndecoration=['underline']",
	] {
		let mut style =
			(*markview_layout::style::Stylesheet::bundled(false)).clone();
		style.merge(
			&markview_layout::style::Stylesheet::parse(&format!(
				"format_version=4\nversion=1\n{rules}"
			))
			.unwrap(),
		);
		ui.set_stylesheet(std::sync::Arc::new(style));
		appearance(&mut ui);
		for text in ["界面", "Auto-saved", "Ag 中文"] {
			for size in [12.0, 13.0, 20.0] {
				let draws = label(&mut ui, text, size, rect, C::Muted);
				assert_centered(&draws, rect.y + rect.h / 2.0);
			}
			let b = button(
				text,
				Command::Document(DocumentCommand::Open),
				Rect { h: CONTROL, ..rect },
			);
			let draws = draw_button(
				&mut ui,
				&drawn(&InteractionState::default()),
				&b,
				true,
			);
			assert_centered(&draws, b.rect.y + b.rect.h / 2.0);
		}
	}
	assert!(
		!label(&mut ui, "", 12.0, rect, C::Muted)
			.iter()
			.any(|draw| matches!(draw, Draw::Glyph(_)))
	);
	ui.set_stylesheet(markview_layout::style::Stylesheet::bundled(false));
	for (width, height) in [(360.0, 740.0), (800.0, 600.0), (1200.0, 800.0)] {
		let form = Form::new(width, height, 0.0, vec![], None, true, Lang::En);
		let draws = form.draw(
			&mut ui,
			&drawn(&InteractionState::default()),
			"",
			"Auto-saved",
			C::Muted,
			(width, height),
		);
		let tabs = tab_controls(form.rect, PanelTab::Generic, Lang::En);
		let tab_bottom = tabs[0].rect.y + tabs[0].rect.h;
		let divider = draws
			.iter()
			.find_map(|draw| match draw {
				Draw::Rect(
					r,
					Paint::Styled(Condition::Panel, C::BorderColor),
				) if r.y < form.viewport.y => Some(r.y),
				_ => None,
			})
			.unwrap();
		assert_centered(&draws, (tab_bottom + divider) / 2.0);
	}
}

#[test]
fn every_form_action_is_reachable_without_clicking_through_the_clip() {
	let mut ui = crate::test_support::shaper();
	for (width, height) in [
		(360.0, 740.0),
		(500.0, 300.0),
		(820.0, 600.0),
		(1200.0, 800.0),
	] {
		for exporting in [false, true] {
			let build = |ui: &mut TextShaper, scroll| {
				if exporting {
					export::form(
						ui,
						&ExportSettings {
							format: ExportFormat::Png,
							..Default::default()
						},
						scroll,
						width,
						height,
						Lang::En,
					)
				} else {
					controls::form(
						ui,
						&ReaderSettings::default(),
						scroll,
						width,
						height,
					)
				}
			};
			let initial = build(&mut ui, 0.0);
			if height == 300.0 {
				assert!(initial.max_scroll > 0.0);
			}
			for button in &initial.buttons {
				assert_eq!(button.rect.h, CONTROL);
				let revealed =
					build(&mut ui, initial.reveal(button.action.widget_id()));
				let visible = revealed.visible_buttons();
				let b = visible
					.iter()
					.find(|b| b.action == button.action)
					.expect("focus reveals the entire control");
				assert_eq!(b.rect.h, CONTROL);
				assert!(revealed.rect.contains(b.rect.x, b.rect.y));
				assert!(
					revealed
						.rect
						.contains(b.rect.x + b.rect.w, b.rect.y + b.rect.h)
				);
				for (i, a) in visible.iter().enumerate() {
					for b in &visible[i + 1..] {
						assert!(
							a.widget()
								.hit_rect()
								.unwrap()
								.intersect(b.widget().hit_rect().unwrap())
								.is_none(),
							"overlapping commands: {:?}, {:?}",
							a.action,
							b.action
						);
					}
				}
			}
			let scrolled = build(&mut ui, f32::MAX);
			assert_eq!(scrolled.scroll, scrolled.max_scroll);
			let close = scrolled
				.visible_buttons()
				.into_iter()
				.find(|b| b.label == "Close")
				.unwrap();
			assert_eq!(close.rect.y, initial.buttons[0].rect.y);
		}
	}
}

#[test]
fn selected_icon_buttons_stay_bright_without_a_background() {
	let mut ui = crate::test_support::shaper();
	let mut b = button(
		"Close",
		Command::Chrome(ChromeCommand::CloseTab(0)),
		Rect {
			x: 20.0,
			y: 30.0,
			w: 32.0,
			h: 32.0,
		},
	);
	b.icon = Some(icons::CLOSE);
	b.kind = ButtonKind::Quiet;
	b.active = true;
	let rest = InteractionState::default();
	let cursor = (24.0, 34.0);
	let hover = InteractionState {
		pointer: crate::app::pointer::State::at(cursor),
		..Default::default()
	};
	let pressed = InteractionState {
		widgets: markview_ui_core::Interaction {
			captured: Some(b.id),
			..Default::default()
		},
		pointer: crate::app::pointer::State::at(cursor),
		..Default::default()
	};
	for state in [&rest, &hover, &pressed] {
		let draws = draw_button(&mut ui, &drawn(state), &b, true);
		assert!(
			!draws.iter().any(|draw| match draw {
				Draw::Rect(rect, _) =>
					(rect.x, rect.y, rect.w, rect.h)
						== (b.rect.x, b.rect.y, b.rect.w, b.rect.h),
				_ => false,
			}),
			"bare icons paint no background while selected, hovered or held"
		);
		let ink = draws.iter().find_map(|draw| match draw {
			Draw::Icon {
				paint: Paint::Styled(Condition::Button, color),
				..
			} => Some(*color),
			_ => None,
		});
		assert_eq!(ink, Some(C::Color), "selected bare icons stay bright");
	}
}

#[test]
fn button_feedback_distinguishes_hover_press_selection_and_keyboard_focus() {
	for dark in [false, true] {
		let mut ui = crate::test_support::shaper();
		ui.set_stylesheet(markview_layout::style::Stylesheet::bundled(dark));
		for (kind, selected) in [
			(ButtonKind::Standard, false),
			(ButtonKind::Standard, true),
			(ButtonKind::Primary, false),
			(ButtonKind::Quiet, false),
		] {
			let mut b = button(
				"On",
				Command::Settings(SettingsCommand::Hyphens),
				Rect {
					x: 20.0,
					y: 30.0,
					w: 120.0,
					h: CONTROL,
				},
			);
			b.kind = kind;
			b.active = selected;
			let mouse = InteractionState {
				widgets: markview_ui_core::Interaction {
					focus: Some(b.action.widget_id()),
					..Default::default()
				},
				..Default::default()
			};
			let hover = InteractionState {
				widgets: markview_ui_core::Interaction {
					focus: Some(b.action.widget_id()),
					..Default::default()
				},
				pointer: crate::app::pointer::State::at((24.0, 34.0)),
				..Default::default()
			};
			let held = InteractionState {
				widgets: markview_ui_core::Interaction {
					captured: Some(b.action.widget_id()),
					focus: Some(b.action.widget_id()),
					..Default::default()
				},
				pointer: crate::app::pointer::State::at(hover.pointer.cursor()),
				..Default::default()
			};
			let mut fills = Vec::new();
			for state in [&InteractionState::default(), &mouse, &hover, &held] {
				let draws = draw_button(&mut ui, &drawn(state), &b, true);
				let fill = draws.iter().find_map(|draw| match draw {
					Draw::Rect(rect, paint)
						if rect.h == b.rect.h && rect.w == b.rect.w =>
					{
						Some(ui.stylesheet.paint(*paint))
					}
					_ => None,
				});
				fills.push(fill);
				assert!(!draws.iter().any(|draw| matches!(
					draw,
					Draw::Rect(
						_,
						Paint::Styled(Condition::Button, C::FocusColor)
					)
				)));
			}
			assert_eq!(
				fills[0], fills[1],
				"mouse focus must not leave a visual ring"
			);
			assert_ne!(
				fills[1], fills[2],
				"selected and primary controls also respond to hover"
			);
			assert_ne!(
				fills[2], fills[3],
				"held controls have a distinct fill"
			);
			let keyboard = InteractionState {
				widgets: markview_ui_core::Interaction {
					focus: Some(b.action.widget_id()),
					focus_visible: true,
					..Default::default()
				},
				..Default::default()
			};
			let draws = draw_button(&mut ui, &drawn(&keyboard), &b, true);
			let edges: Vec<_> = draws
				.iter()
				.filter_map(|d| match d {
					Draw::Rect(r, _) if r.w < b.rect.w || r.h < b.rect.h => {
						Some(r)
					}
					_ => None,
				})
				.collect();
			assert_eq!(
				edges.len(),
				4,
				"focus replaces the border with one outline"
			);
			assert!(edges.iter().all(|r| r.x == b.rect.x
				|| r.y == b.rect.y
				|| r.x + r.w == b.rect.x + b.rect.w
				|| r.y + r.h == b.rect.y + b.rect.h));
			b.enabled = false;
			let idle = draw_button(
				&mut ui,
				&drawn(&InteractionState::default()),
				&b,
				true,
			);
			let held = draw_button(&mut ui, &drawn(&held), &b, true);
			let rects = |draws: Vec<Draw>| {
				draws
					.into_iter()
					.filter_map(|d| {
						if let Draw::Rect(r, p) = d {
							Some((r.x, r.y, r.w, r.h, p))
						} else {
							None
						}
					})
					.collect::<Vec<_>>()
			};
			assert_eq!(
				rects(idle),
				rects(held),
				"disabled controls ignore hover and press"
			);
		}
	}
}

#[test]
fn settings_and_export_step_controls_draw_icons_without_font_glyphs() {
	let mut ui = crate::test_support::shaper();
	let forms = [
		controls::form(&mut ui, &ReaderSettings::default(), 0., 1200., 800.),
		export::form(
			&mut ui,
			&ExportSettings::default(),
			0.,
			1200.,
			800.,
			Lang::En,
		),
	];
	for command in [
		Command::Settings(SettingsCommand::Smaller),
		Command::Settings(SettingsCommand::Larger),
		Command::Settings(SettingsCommand::Narrower),
		Command::Settings(SettingsCommand::Wider),
		Command::Settings(SettingsCommand::ScrollSpeed(-1)),
		Command::Settings(SettingsCommand::ScrollSpeed(1)),
		Command::Settings(SettingsCommand::SidebarWidth(
			crate::settings::Sidebar::Folder,
			-1,
		)),
		Command::Settings(SettingsCommand::SidebarWidth(
			crate::settings::Sidebar::Folder,
			1,
		)),
		Command::Export(ExportCommand::ExportSize(-1)),
		Command::Export(ExportCommand::ExportSize(1)),
	] {
		let button = forms
			.iter()
			.flat_map(|form| &form.buttons)
			.find(|button| button.action == command)
			.unwrap();
		let draws = draw_button(
			&mut ui,
			&drawn(&InteractionState::default()),
			button,
			true,
		);
		assert!(draws.iter().any(|draw| matches!(draw, Draw::Icon { .. })));
		assert!(!draws.iter().any(|draw| matches!(draw, Draw::Glyph(_))));
	}
}

#[test]
fn segmented_choices_draw_each_shared_edge_once() {
	let mut ui = crate::test_support::shaper();
	for selected in 0..4 {
		for focus in [None, Some(0), Some(1), Some(2), Some(3)] {
			let form = Form::new(
				1200.0,
				800.0,
				0.0,
				vec![Row::new(
					"Indent",
					(0..4)
						.map(|i| {
							action(
								"Choice",
								i == selected,
								Command::Settings(SettingsCommand::Indent(i)),
							)
						})
						.collect(),
				)],
				None,
				false,
				Lang::En,
			);
			let state = InteractionState {
				widgets: markview_ui_core::Interaction {
					focus: focus
						.map(|indent| {
							Command::Settings(SettingsCommand::Indent(indent))
						})
						.map(Command::widget_id),
					focus_visible: focus.is_some(),
					..Default::default()
				},
				..Default::default()
			};
			let draws = form.draw(
				&mut ui,
				&drawn(&state),
				"",
				"",
				C::Muted,
				(1200.0, 800.0),
			);
			let body = draws
				.iter()
				.find_map(|draw| match draw {
					Draw::Clipped { draws, .. } => Some(draws),
					_ => None,
				})
				.unwrap();
			let edges: Vec<_> = body
				.iter()
				.filter_map(|draw| match draw {
					Draw::Rect(
						rect,
						Paint::Styled(Condition::Button, color),
					) if rect.h == CONTROL && rect.w <= 2.0 => Some((rect, color)),
					_ => None,
				})
				.collect();
			assert_eq!(
				edges.len(),
				5,
				"four segments need five vertical edges"
			);
			for pair in form.buttons.windows(2) {
				let boundary = pair[1].rect.x;
				let shared: Vec<_> = edges
					.iter()
					.filter(|(r, _)| r.x >= boundary - 2.0 && r.x <= boundary)
					.collect();
				assert_eq!(shared.len(), 1);
				let focused =
					pair.iter().any(|b| state.widgets.focus == Some(b.id));
				let selected = pair.iter().any(|b| b.active);
				assert_eq!(
					*shared[0].1,
					if focused {
						C::FocusColor
					} else if selected {
						C::Accent
					} else {
						C::BorderColor
					}
				);
				assert_eq!(shared[0].0.w, if focused { 2.0 } else { 1.0 });
			}
		}
	}
}

/// A form holding one list row and `fillers` plain rows around it.
fn list_form_at(
	count: usize,
	fillers: usize,
	scroll: f32,
	menu_first: bool,
	size: (f32, f32),
) -> Form {
	const OPTIONS: [&str; 10] = [
		"one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
		"ten",
	];
	let entries = OPTIONS[..count]
		.iter()
		.enumerate()
		.map(|(index, label)| {
			action(
				*label,
				index == 0,
				Command::Settings(SettingsCommand::Indent(index as u8)),
			)
		})
		.collect();
	let mut rows: Vec<Row> = (0..fillers)
		.map(|index| Row::new(format!("row {index}"), vec![]))
		.collect();
	let list = Row::new("List", vec![]).menu(DropdownId::Language, entries);
	if menu_first {
		rows.insert(0, list);
	} else {
		rows.push(list);
	}
	Form::new(size.0, size.1, scroll, rows, None, true, Lang::En)
}

/// A form holding one list row, behind `fillers` plain rows.
fn list_form(count: usize, fillers: usize, size: (f32, f32)) -> Form {
	list_form_at(count, fillers, 0.0, false, size)
}

/// A row the page scrolled past holds no list: there is no anchor left to
/// hang it from, so measuring finds nothing instead of placing the list where
/// the control used to be.
#[test]
fn a_list_whose_row_left_the_viewport_is_not_measured() {
	let size = (820.0, 600.0);
	let mut open = Dropdown::new(DropdownId::Language, 0);
	assert!(
		list_form_at(3, 20, 0.0, true, size)
			.menu(&mut open, size)
			.is_some(),
		"the row is on screen, so its list opens"
	);
	assert!(
		list_form_at(3, 20, 100.0, true, size)
			.menu(&mut open, size)
			.is_none(),
		"a row the page scrolled away holds no list"
	);
}

/// An option list floats over its page, but never leaves the panel that owns
/// it: a control near the panel's bottom edge opens a list that reaches no
/// further than the panel, not the window behind it.
#[test]
fn an_open_option_list_stays_inside_the_panel() {
	for (width, height) in [
		(360.0, 740.0),
		(500.0, 300.0),
		(820.0, 600.0),
		(1200.0, 800.0),
	] {
		let size = (width, height);
		let window = panel_rect(width, height);
		for (count, fillers) in [(1, 0), (3, 0), (6, 0), (10, 0), (10, 6)] {
			for highlight in [0, count - 1] {
				let form = list_form(count, fillers, size);
				let where_ = format!(
					"{width}x{height}, {count} options, {fillers} above"
				);
				let anchor = form
					.buttons
					.iter()
					.find(|b| {
						matches!(
							b.action,
							Command::Chrome(ChromeCommand::ToggleDropdown(
								DropdownId::Language,
								_
							))
						)
					})
					.expect("the control that opens the list")
					.rect;
				let mut open = Dropdown::new(DropdownId::Language, highlight);
				let menu = form.menu(&mut open, size);
				// A row the page does not show holds no list, so the cases
				// whose anchor is off the page measure nothing.
				if anchor.intersect(form.viewport).is_none() {
					assert!(
						menu.is_none(),
						"{where_}: a list with no visible row measured"
					);
					continue;
				}
				let menu = menu.expect("the row opens a list");
				assert!(
					window.contains(menu.rect.x, menu.rect.y)
						&& window.contains(
							menu.rect.x + menu.rect.w,
							menu.rect.y + menu.rect.h
						),
					"{where_}: the list leaves the panel"
				);
				assert!(
					!menu.buttons.is_empty(),
					"{where_}: the list is empty"
				);
				assert!(
					menu.buttons.len() <= count,
					"{where_}: more options drawn than declared"
				);
				for button in &menu.buttons {
					assert!(
						menu.rect.contains(button.rect.x, button.rect.y)
							&& menu.rect.contains(
								button.rect.x + button.rect.w,
								button.rect.y + button.rect.h
							),
						"{where_}: an option leaves the list"
					);
				}
				for (index, a) in menu.buttons.iter().enumerate() {
					for b in &menu.buttons[index + 1..] {
						assert!(
							a.widget()
								.hit_rect()
								.unwrap()
								.intersect(b.widget().hit_rect().unwrap())
								.is_none(),
							"{where_}: two options overlap"
						);
					}
				}
				assert!(
					anchor.intersect(menu.rect).is_none(),
					"{where_}: the list covers its own control"
				);
				assert!(
					menu.chosen().is_some(),
					"{where_}: no option under the keyboard"
				);
			}
		}
	}
}

/// Adjacent options answer the pointer edge to edge: a point on the line
/// between two options' visible fills belongs to one of them, never neither.
#[test]
fn option_hit_areas_stack_without_a_gap() {
	let size = (820.0, 600.0);
	let mut open = Dropdown::new(DropdownId::Language, 0);
	let menu = list_form(3, 0, size)
		.menu(&mut open, size)
		.expect("the row opens a list");
	for pair in menu.buttons.windows(2) {
		let boundary = pair[1].rect.y;
		// The x stays clear of the option's own edges, so the probe answers
		// about the seam between two options, not about an inclusive edge.
		let inside = menu.rect.x + menu.rect.w / 2.0;
		let hit =
			|y: f32| menu.buttons.iter().any(|b| b.rect.contains(inside, y));
		// `contains` counts the far edge, so a y just below the boundary is
		// the first point the upper option stops answering for.
		assert!(
			hit(boundary - f32::EPSILON) && hit(boundary),
			"the boundary between options answers to an option"
		);
		assert!(
			hit(menu.rect.y + MENU_PAD) && hit(boundary - 0.5),
			"every point of the list's body belongs to an option"
		);
	}
	let last = menu.buttons.last().unwrap();
	assert!(
		last.rect.y + last.rect.h <= menu.rect.y + menu.rect.h - MENU_PAD,
		"options still keep clear of the menu's own padding"
	);
}

/// A list that fits its window draws every option and carries no scrollbar.
#[test]
fn a_list_that_fits_whole_has_no_scrollbar() {
	let size = (820.0, 600.0);
	let mut open = Dropdown::new(DropdownId::Language, 0);
	let menu = list_form(1, 0, size)
		.menu(&mut open, size)
		.expect("the row opens a list");
	assert_eq!(menu.buttons.len(), 1, "every option is drawn");
	assert!(
		menu.scrollbar().is_none(),
		"a list with nothing hidden reports no position"
	);
}

/// A list longer than its window keeps a strip clear for its scrollbar, and
/// the bar reports where the drawn options sit in the whole list.
#[test]
fn an_overflowing_list_reports_where_its_options_sit() {
	let size = (500.0, 300.0);
	let form = list_form(10, 0, size);
	let mut open = Dropdown::new(DropdownId::Language, 0);
	let menu = form.menu(&mut open, size).expect("the row opens a list");
	let shown = menu.buttons.len();
	assert!(shown < 10, "the test needs a list longer than its window");

	let (track, thumb) = menu.scrollbar().expect("the list overflows");
	assert!(track.w <= 8.0, "the bar keeps to its reserved strip");
	assert!(
		(thumb.h / track.h - shown as f32 / 10.0).abs() < 0.05,
		"the thumb covers the drawn share of the list"
	);
	for button in &menu.buttons {
		assert!(
			button.rect.x + button.rect.w <= track.x,
			"an option runs under the scrollbar"
		);
	}

	// The bar follows the highlight: deeper into the list, the thumb travels
	// down with the options the window now draws.
	for _ in 0..(10 - shown) {
		open.step(1, 10);
	}
	let moved = form.menu(&mut open, size).expect("the row opens a list");
	let (_, moved_thumb) = moved.scrollbar().expect("the list overflows");
	assert!(
		moved.offset > menu.offset,
		"the window followed the highlight"
	);
	assert!(
		moved_thumb.y > thumb.y,
		"the thumb reports the moved position"
	);
}

/// The scrollbar an overflowing list paints is the one its geometry measured:
/// both the track and the thumb reach the screen, and the options stop short
/// of the strip they were reserved.
#[test]
fn an_overflowing_list_paints_the_scrollbar_it_measured() {
	let size = (500.0, 300.0);
	let mut ui = crate::test_support::shaper();
	let mut open = Dropdown::new(DropdownId::Language, 0);
	let menu = list_form(10, 0, size)
		.menu(&mut open, size)
		.expect("the row opens a list");
	let (track, thumb) = menu.scrollbar().expect("the list overflows");

	let painted: Vec<Rect> =
		draw_menu(&mut ui, &drawn(&InteractionState::default()), &menu)
			.iter()
			.filter_map(|draw| match draw {
				Draw::Rect(rect, _) => Some(*rect),
				_ => None,
			})
			.collect();
	let drawn = |want: Rect| {
		painted.iter().any(|rect| {
			rect.x == want.x
				&& rect.y == want.y
				&& rect.w == want.w
				&& rect.h == want.h
		})
	};
	assert!(drawn(track), "the track reaches the screen");
	assert!(drawn(thumb), "and so does the thumb");
}

/// The menu paints every option 2 points shorter than its hit pitch even when
/// the frame resolved the layout, since `ButtonVisual` reads the paint rect
/// from the populated controls — not just from the button's own rect.
#[test]
fn painted_options_keep_their_gap_after_the_layout_resolves() {
	let size = (820.0, 600.0);
	let mut open = Dropdown::new(DropdownId::Language, 0);
	let menu = list_form(3, 0, size)
		.menu(&mut open, size)
		.expect("the row opens a list");
	let mut ui = crate::test_support::shaper();
	// The frame's layout carries the options' full-pitch rectangles, exactly
	// as `App::overlay` populates `controls`.
	let controls = crate::app::widgets::layout(&menu.buttons);
	let cursor = (menu.buttons[2].rect.x + 2.0, menu.buttons[2].rect.y + 2.0);
	let interaction = InteractionState {
		widgets: markview_ui_core::Interaction {
			focus: Some(menu.buttons[0].action.widget_id()),
			focus_visible: true,
			..Default::default()
		},
		pointer: crate::app::pointer::State::at(cursor),
		..Default::default()
	};
	let rects: Vec<Rect> =
		draw_menu(&mut ui, &Drawn::new(&interaction, Some(&controls)), &menu)
			.iter()
			.filter_map(|draw| match draw {
				Draw::Rect(rect, _) => Some(*rect),
				_ => None,
			})
			.collect();
	let paints = |r: &Rect, b: &Rect| r.x == b.x && r.y == b.y && r.w == b.w;
	assert!(
		rects.iter().any(|r| {
			paints(r, &menu.buttons[2].rect)
				&& r.h == menu.buttons[2].rect.h - 2.0
		}),
		"the hovered option paints its shortened fill"
	);
	for b in &menu.buttons {
		assert!(
			!rects.iter().any(|r| paints(r, &b.rect) && r.h == b.rect.h),
			"nothing paints the option at {:?} for its full pitch",
			b.rect.y
		);
	}
	// The keyboard highlight paints on the chosen option's shortened fill, so
	// its horizontal lines stop short of the pitch and never reach the next
	// option's top edge.
	let chosen = menu.chosen().unwrap();
	let b = menu
		.buttons
		.iter()
		.find(|b| b.action == chosen)
		.expect("the chosen option is drawn");
	let lower = b.rect.y + b.rect.h - 2.0;
	assert!(
		!rects
			.iter()
			.any(|r| { paints(r, &b.rect) && r.h <= 2.0 && r.y >= lower }),
		"no highlight line reaches the full pitch"
	);
}

#[test]
fn narrow_settings_fill_the_app_and_wide_settings_keep_the_dialog() {
	let mut ui = crate::test_support::shaper();
	for (width, height) in [
		(320.0, 568.0),
		(360.0, 740.0),
		(639.0, 1024.0),
		(640.0, 740.0),
		(1200.0, 800.0),
	] {
		let form = controls::form(
			&mut ui,
			&ReaderSettings::default(),
			0.0,
			width,
			height,
		);
		let panel = form.rect;
		let painted = frame(panel, width, height);
		if width < 640.0 {
			assert_eq!(
				[panel.x, panel.y, panel.w, panel.h],
				[0.0, 0.0, width, height]
			);
			assert!(matches!(
				painted.as_slice(),
				[Draw::Rect(
					_,
					Paint::Styled(Condition::Panel, C::Background)
				)]
			));
		} else {
			assert!(
				panel.x > 0.0
					&& panel.y > 0.0
					&& panel.w <= 600.0
					&& panel.h <= 620.0
			);
			assert!(matches!(
				painted.as_slice(),
				[Draw::Rect(_, Paint::Scrim), Draw::Box { border: 1.0, .. }]
			));
		}
		let close = form
			.visible_buttons()
			.into_iter()
			.find(|b| b.action == Command::Chrome(ChromeCommand::Settings))
			.unwrap();
		assert_eq!(close.rect.y, panel.y + 18.0);
		assert_eq!(close.rect.x + close.rect.w, panel.x + panel.w - INSET);
		assert!(form.viewport.y + form.viewport.h < panel.y + panel.h);
	}
}

#[test]
fn shared_redownload_buttons_start_at_their_original_orientation() {
	let mut ui = crate::test_support::shaper();
	let mut button = button(
		"Redownload",
		Command::Document(DocumentCommand::Open),
		Rect {
			x: 12.0,
			y: 18.0,
			w: 28.0,
			h: 28.0,
		},
	);
	button.icon = Some(crate::app::chrome::icons::REDOWNLOAD);
	button.kind = ButtonKind::Quiet;
	let draws = draw_button(
		&mut ui,
		&drawn(&InteractionState::default()),
		&button,
		true,
	);
	let icons: Vec<_> = draws
		.iter()
		.filter_map(|draw| match draw {
			Draw::Icon { rotation, .. } => Some(*rotation),
			_ => None,
		})
		.collect();
	assert_eq!(icons, [0.0]);
}
