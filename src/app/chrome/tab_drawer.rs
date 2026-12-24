//! A single phone sidebar with independent tab and folder lists.
use super::{
	components::{self, ButtonKind, button},
	icons,
	list::List,
};
use crate::state::{ChromeCommand, DocumentCommand};
use crate::{
	app::{Button, folder::Browser},
	lang::Lang,
	layout::{Draw, Paint, Rect, TextShaper},
	settings::ReaderSettings,
	state::{Command, ReaderTab, SidebarTab},
};
use markview_layout::style::{Color, ColorField as C, Condition};
use std::path::Path;

const HEADER: f32 = 104.;

pub(in crate::app) fn rect(
	width: f32,
	height: f32,
	preferred_width: f32,
) -> Rect {
	Rect {
		x: 0.,
		y: 0.,
		w: preferred_width.min((width - 48.).max(0.)),
		h: height,
	}
}

pub(in crate::app) fn animated_rect(
	width: f32,
	height: f32,
	reveal: f32,
	preferred_width: f32,
) -> Rect {
	let mut panel = rect(width, height, preferred_width);
	panel.x = -panel.w * (1.0 - reveal);
	panel
}

pub(super) fn slide_buttons(
	buttons: &mut [Button],
	width: f32,
	height: f32,
	reveal: f32,
	preferred_width: f32,
) {
	let panel = animated_rect(width, height, reveal, preferred_width);
	for button in buttons {
		if button.rect.x >= panel.w {
			button.rect.x = panel.x + panel.w;
			button.rect.w = width - button.rect.x;
		} else {
			button.rect.x += panel.x;
		}
		if let Some(clip) = &mut button.clip {
			clip.x += panel.x;
		}
	}
}

pub(in crate::app) fn list(
	width: f32,
	height: f32,
	count: usize,
	scroll: f32,
	preferred_width: f32,
) -> List {
	let panel = rect(width, height, preferred_width);
	List::new(
		panel,
		Rect {
			x: 16.,
			y: HEADER + 4.,
			w: (panel.w - 32.).max(0.),
			h: (height - HEADER - 68.).max(0.),
		},
		0.,
		56.,
		count,
		scroll,
	)
}
pub(super) fn toggle(lang: Lang) -> Button {
	let mut toggle = button(
		lang.sidebar_title(),
		Command::Chrome(ChromeCommand::Tabs),
		Rect {
			x: 4.,
			y: 0.,
			w: 44.,
			h: 40.,
		},
	);
	toggle.icon = Some(icons::SIDEBAR);
	toggle.kind = ButtonKind::Quiet;
	toggle
}
fn row_buttons(
	ui: &mut TextShaper,
	tabs: &[ReaderTab],
	labels: &[String],
	active: usize,
	list: List,
	lang: Lang,
) -> Vec<Button> {
	let mut rows = Vec::new();
	for index in list.visible() {
		let row = list.row_rect(index);
		let name = ui.fit(&labels[index], 14., (row.w - 72.).max(0.));
		let mut select = button(
			std::sync::Arc::<str>::from(name),
			Command::Chrome(ChromeCommand::SelectTab(index)),
			Rect {
				w: (row.w - 48.).max(0.),
				..row
			},
		);
		select.id = markview_ui_core::WidgetId::new(9, tabs[index].id);
		select.active = index == active;
		select.kind = ButtonKind::Quiet;
		rows.push(select);
		let mut close = button(
			lang.panel_close(),
			Command::Chrome(ChromeCommand::CloseTab(index)),
			Rect {
				x: row.x + row.w - 44.,
				y: row.y + 6.,
				w: 44.,
				h: 44.,
			},
		);
		close.id = markview_ui_core::WidgetId::new(10, tabs[index].id);
		close.icon = Some(icons::CLOSE);
		close.kind = ButtonKind::Quiet;
		rows.push(close);
	}
	rows
}
fn controls(
	panel: Rect,
	width: f32,
	lang: Lang,
	page: SidebarTab,
) -> Vec<Button> {
	let mut close = button(
		lang.panel_close(),
		Command::Chrome(ChromeCommand::Tabs),
		Rect {
			x: panel.x + panel.w - 52.,
			y: 6.,
			w: 44.,
			h: 44.,
		},
	);
	// Drawer controls coexist with the toolbar while closing.
	close.id = markview_ui_core::WidgetId::new(12, 1);
	close.icon = Some(icons::CLOSE);
	close.kind = ButtonKind::Quiet;
	let mut new_page = button(
		lang.toolbar_new_page(),
		Command::Document(DocumentCommand::NewPage),
		Rect {
			x: panel.x + panel.w - 100.,
			y: 6.,
			w: 44.,
			h: 44.,
		},
	);
	new_page.id = markview_ui_core::WidgetId::new(12, 2);
	new_page.icon = Some(icons::PLUS);
	new_page.kind = ButtonKind::Quiet;
	let mut open = button(
		if page == SidebarTab::Tabs {
			lang.toolbar_open()
		} else {
			lang.sidebar_open_folder()
		},
		if page == SidebarTab::Tabs {
			Command::Document(DocumentCommand::Open)
		} else {
			Command::Chrome(ChromeCommand::OpenFolder)
		},
		Rect {
			x: panel.x + 16.,
			y: panel.h - 54.,
			w: (panel.w - 32.).max(0.),
			h: 44.,
		},
	);
	open.id = markview_ui_core::WidgetId::new(12, 3);
	open.kind = ButtonKind::Quiet;
	// The scrim dismisses the drawer without activating the document below.
	let mut scrim = button(
		"",
		Command::Chrome(ChromeCommand::Tabs),
		Rect {
			x: panel.x + panel.w,
			y: 0.,
			w: width - panel.x - panel.w,
			h: panel.h,
		},
	);
	scrim.id = markview_ui_core::WidgetId::new(12, 0);
	let mut buttons = vec![close, new_page, open];
	for (index, (tab, label)) in [
		(SidebarTab::Tabs, lang.toolbar_tabs()),
		(SidebarTab::Folder, lang.folder_files()),
	]
	.into_iter()
	.enumerate()
	{
		let mut b = button(
			label,
			Command::Chrome(ChromeCommand::SidebarTab(tab)),
			Rect {
				x: panel.x + 16. + index as f32 * (panel.w - 32.) / 2.,
				y: 56.,
				w: (panel.w - 32.) / 2.,
				h: 44.,
			},
		);
		b.active = tab == page;
		b.kind = ButtonKind::Quiet;
		b.clip = Some(panel);
		buttons.push(b);
	}
	buttons.push(scrim);
	buttons
}
#[expect(
	clippy::too_many_arguments,
	reason = "one drawer's explicit geometry and inputs"
)]
pub(super) fn buttons(
	ui: &mut TextShaper,
	tabs: &[ReaderTab],
	labels: &[String],
	active: usize,
	scroll: f32,
	size: (f32, f32),
	lang: Lang,
	preferred_width: f32,
) -> Vec<Button> {
	components::appearance(ui);
	let list = list(size.0, size.1, tabs.len(), scroll, preferred_width);
	let mut buttons =
		list.hit(row_buttons(ui, tabs, labels, active, list, lang));
	buttons.extend(controls(list.panel, size.0, lang, SidebarTab::Tabs));
	buttons
}

fn draw_entry(
	ui: &mut TextShaper,
	interaction: &crate::app::widgets::Drawn<'_>,
	b: &Button,
) -> Vec<Draw> {
	let mut surface = b.clone();
	surface.label = "".into();
	surface.active = false;
	let mut out = components::draw_button(ui, interaction, &surface, true);
	let open = matches!(
		b.action,
		Command::Document(DocumentCommand::Open)
			| Command::Chrome(ChromeCommand::OpenFolder)
	);
	if open {
		out.push(Draw::Icon {
			paths: if b.action == Command::Chrome(ChromeCommand::OpenFolder) {
				icons::REVEAL
			} else {
				icons::OPEN
			},
			paint: Paint::Styled(Condition::Panel, C::Color),
			x: b.rect.x + 8.,
			y: b.rect.y + (b.rect.h - 20.) / 2.,
			size: 20.,
			rotation: 0.0,
		});
	}
	let inset = if open { 40. } else { 16. };
	let name = ui.fit(&b.label, 14., (b.rect.w - inset - 8.).max(0.));
	out.extend(ui.label(
		&name,
		14.,
		b.rect.x + inset,
		b.rect.y + b.rect.h / 2. + 5.,
		Paint::Styled(
			Condition::Panel,
			if b.active || open { C::Color } else { C::Muted },
		),
	));
	out
}
fn shell(
	ui: &mut TextShaper,
	interaction: &crate::app::widgets::Drawn<'_>,
	size: (f32, f32),
	reveal: f32,
	settings: &ReaderSettings,
	count: usize,
) -> Vec<Draw> {
	let lang = settings.lang();
	let preferred_width = settings.tabs_width;
	components::appearance(ui);
	let (width, height) = size;
	let mut list = list(width, height, count, 0., preferred_width);
	let offset = animated_rect(width, height, reveal, preferred_width).x;
	list.panel.x += offset;
	list.viewport.x += offset;
	let mut scrim = ui.stylesheet.color(Condition::Ui, C::Scrim);
	scrim[3] *= reveal;
	let scrim = Paint::Color(Color(u32::from_be_bytes(
		scrim.map(|c| (c * 255.).round() as u8),
	)));
	let mut out = vec![
		Draw::Rect(
			Rect {
				x: 0.,
				y: 0.,
				w: width,
				h: height,
			},
			scrim,
		),
		Draw::Rect(list.panel, Paint::Styled(Condition::Panel, C::Background)),
		Draw::Icon {
			paths: icons::APP,
			paint: Paint::Styled(Condition::Panel, C::Color),
			x: offset + 12.,
			y: 14.,
			size: 28.,
			rotation: 0.0,
		},
	];
	for r in [
		Rect {
			x: offset + list.panel.w - 1.,
			w: 1.,
			..list.panel
		},
		Rect {
			x: offset + 16.,
			y: HEADER - 1.,
			w: list.panel.w - 32.,
			h: 1.,
		},
		Rect {
			y: height - 64.,
			h: 1.,
			..list.panel
		},
	] {
		out.push(components::line(r, Condition::Panel, C::BorderColor));
	}
	let title =
		ui.fit(lang.sidebar_title(), 16., (list.panel.w - 180.).max(0.));
	let title_width = ui.text_width(&title, 16.);
	out.extend(ui.label(
		&title,
		16.,
		offset + 48.,
		34.,
		Paint::Styled(Condition::Panel, C::Color),
	));
	if interaction.sidebar_tab == SidebarTab::Tabs {
		out.extend(ui.label(
			&format!("· {count}"),
			13.,
			offset + 48. + title_width + 8.,
			34.,
			Paint::Styled(Condition::Panel, C::Muted),
		));
	}

	for b in controls(list.panel, width, lang, interaction.sidebar_tab) {
		if matches!(
			b.action,
			Command::Document(DocumentCommand::Open)
				| Command::Chrome(ChromeCommand::OpenFolder)
		) {
			out.extend(draw_entry(ui, interaction, &b));
		} else if b.rect.x < list.panel.x + list.panel.w {
			out.extend(components::draw_button(ui, interaction, &b, true));
			if b.active {
				out.push(components::line(
					Rect {
						y: b.rect.y + b.rect.h - 2.,
						h: 2.,
						..b.rect
					},
					Condition::Panel,
					C::Accent,
				));
			}
		}
	}
	out
}

#[expect(
	clippy::too_many_arguments,
	reason = "one drawer's explicit geometry and inputs"
)]
pub(super) fn draw(
	ui: &mut TextShaper,
	tabs: &[ReaderTab],
	labels: &[String],
	active: usize,
	scroll: f32,
	interaction: &crate::app::widgets::Drawn<'_>,
	size: (f32, f32),
	reveal: f32,
	settings: &ReaderSettings,
) -> Vec<Draw> {
	let lang = settings.lang();
	let mut list =
		list(size.0, size.1, tabs.len(), scroll, settings.tabs_width);
	let offset = animated_rect(size.0, size.1, reveal, settings.tabs_width).x;
	list.panel.x += offset;
	list.viewport.x += offset;
	let mut out = shell(ui, interaction, size, reveal, settings, tabs.len());
	let background = ui.stylesheet.color(Condition::Panel, C::Background);
	let accent = ui.stylesheet.color(Condition::Panel, C::Accent);
	let selected =
		Paint::Color(Color(u32::from_be_bytes(std::array::from_fn(|i| {
			((background[i] + (accent[i] - background[i]) * 0.06) * 255.)
				.round() as u8
		}))));
	let mut rows = Vec::new();
	for b in row_buttons(ui, tabs, labels, active, list, lang) {
		if matches!(b.action, Command::Chrome(ChromeCommand::SelectTab(_))) {
			if b.active {
				rows.push(Draw::Rect(
					Rect {
						w: list.viewport.w,
						..b.rect
					},
					selected,
				));
			}
			rows.extend(draw_entry(ui, interaction, &b));
			if b.active {
				rows.push(Draw::Rect(
					Rect {
						y: b.rect.y + 16.,
						w: 2.,
						h: 24.,
						..b.rect
					},
					Paint::Styled(Condition::Panel, C::Accent),
				));
			}
		} else {
			rows.extend(components::draw_button(ui, interaction, &b, true));
		}
	}
	out.push(list.clip(rows));
	list.draw_bar(&mut out, ui, interaction);
	out
}

pub(in crate::app) fn folder_rect(panel: Rect) -> Rect {
	Rect {
		y: HEADER,
		h: (panel.h - HEADER - 64.).max(0.),
		..panel
	}
}

pub(super) fn folder_buttons(
	browser: Option<&Browser>,
	panel: Rect,
	width: f32,
	lang: Lang,
	now: std::time::Instant,
) -> Vec<Button> {
	let mut buttons = browser.map_or_else(Vec::new, |browser| {
		super::folder::buttons(browser, folder_rect(panel), lang, now)
	});
	buttons.extend(controls(panel, width, lang, SidebarTab::Folder));
	buttons
}

#[expect(
	clippy::too_many_arguments,
	reason = "one drawer view's borrowed inputs"
)]
pub(super) fn draw_folder(
	ui: &mut TextShaper,
	browser: Option<&Browser>,
	active: Option<&Path>,
	interaction: &crate::app::widgets::Drawn<'_>,
	size: (f32, f32),
	reveal: f32,
	settings: &ReaderSettings,
	now: std::time::Instant,
) -> Vec<Draw> {
	let mut out = shell(ui, interaction, size, reveal, settings, 0);
	let panel = animated_rect(size.0, size.1, reveal, settings.tabs_width);
	let body = folder_rect(panel);
	if let Some(browser) = browser.filter(|b| b.tree.is_some()) {
		out.push(Draw::Clipped {
			rect: body,
			draws: super::folder::draw(
				ui,
				browser,
				active,
				interaction,
				super::folder::Pane {
					body,
					surface: body,
					bar_opacity: 1.0,
				},
				settings.lang(),
				now,
			),
		});
	} else {
		let mut prompt = Vec::new();
		for (index, line) in super::controls::wrap(
			ui,
			settings.lang().sidebar_folder_prompt(),
			13.,
			(body.w - 32.).max(0.),
		)
		.into_iter()
		.enumerate()
		{
			prompt.extend(ui.label(
				&line,
				13.,
				body.x + 16.,
				body.y + 32. + index as f32 * 20.,
				Paint::Styled(Condition::Panel, C::Muted),
			));
		}
		out.push(Draw::Clipped {
			rect: body,
			draws: prompt,
		});
	}
	out
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::state::InteractionState;

	/// The drawer labels of tabs that carry no front-end title.
	fn labels(tabs: &[ReaderTab]) -> Vec<String> {
		tabs.iter()
			.map(|tab| {
				tab.path
					.file_name()
					.unwrap_or(tab.path.as_os_str())
					.to_string_lossy()
					.into_owned()
			})
			.collect()
	}

	#[test]
	fn outgoing_controls_keep_drawer_geometry_when_the_toolbar_owns_input() {
		let mut ui = crate::test_support::shaper();
		let (width, height) = (400., 760.);
		let mut toolbar =
			super::super::controls::toolbar_controls(width, false, Lang::En);
		toolbar.push(toggle(Lang::En));
		let open = toolbar
			.iter()
			.find(|b| b.action == Command::Chrome(ChromeCommand::Settings))
			.unwrap();
		let interaction = InteractionState {
			pointer: crate::app::pointer::State::at((
				open.rect.x + open.rect.w / 2.,
				open.rect.y + open.rect.h / 2.,
			)),
			..Default::default()
		};
		let placed = crate::app::widgets::layout(&toolbar);
		let drawn =
			crate::app::widgets::Drawn::new(&interaction, Some(&placed));
		// Freeze outgoing geometry at several points after input returns to the toolbar.
		for reveal in [1.0, 0.75, 0.5, 0.25] {
			let mut outgoing = controls(
				rect(width, height, 320.),
				width,
				Lang::En,
				SidebarTab::Tabs,
			);
			slide_buttons(&mut outgoing, width, height, reveal, 320.);
			for button in outgoing.iter().filter(|b| {
				!b.label.is_empty()
					&& !matches!(
						b.action,
						Command::Chrome(ChromeCommand::SidebarTab(_))
					)
			}) {
				let draws = if button.action
					== Command::Document(DocumentCommand::Open)
				{
					draw_entry(&mut ui, &drawn, button)
				} else {
					components::draw_button(&mut ui, &drawn, button, true)
				};
				assert!(draws.iter().any(|draw| matches!(draw, Draw::Icon { x, y, size, .. }
					if *x == button.rect.x + if button.action == Command::Document(DocumentCommand::Open) { 8. } else { (button.rect.w - size) / 2. }
					&& *y == button.rect.y + (button.rect.h - size) / 2.)), "{:?} at reveal {reveal}", button.action);
				assert!(
					!draws.iter().any(
						|draw| matches!(draw, Draw::Rect(rect, _) if *rect == open.rect)
					),
					"drawer feedback moved onto the toolbar"
				);
				assert!(toolbar.iter().all(|other| button.id != other.id));
			}
		}
	}

	#[test]
	fn drawer_rows_show_the_labels_their_caller_reads() {
		// A web tab's session path is synthetic, so the row shows the readable
		// label the caller derived instead of that path's file name.
		let mut ui = crate::test_support::shaper();
		let tabs = [ReaderTab::new(crate::app::web_page::web_path(
			"https://example.org/blog/post",
		))];
		let labels = ["example.org".to_owned()];
		let buttons = buttons(
			&mut ui,
			&tabs,
			&labels,
			0,
			0.,
			(320., 760.),
			Lang::En,
			320.,
		);
		let select = buttons
			.iter()
			.find(|b| b.action == Command::Chrome(ChromeCommand::SelectTab(0)))
			.unwrap();
		assert_eq!(&*select.label, "example.org");
	}

	#[test]
	fn animated_rows_hit_inside_the_translated_clip() {
		let mut ui = crate::test_support::shaper();
		let tabs = [ReaderTab::new("tab.md".into())];
		let labels = labels(&tabs);
		let (width, height) = (320., 760.);
		for reveal in [0.25, 0.5, 0.75, 1.0] {
			let mut buttons = buttons(
				&mut ui,
				&tabs,
				&labels,
				0,
				0.,
				(width, height),
				Lang::En,
				320.,
			);
			slide_buttons(&mut buttons, width, height, reveal, 320.);
			let target = buttons
				.iter()
				.find(|b| {
					b.action == Command::Chrome(ChromeCommand::SelectTab(0))
				})
				.unwrap();
			let mut clip = list(width, height, tabs.len(), 0., 320.).viewport;
			clip.x += animated_rect(width, height, reveal, 320.).x;
			assert_eq!(target.clip, Some(clip));
			let visible = target
				.widget()
				.hit_rect()
				.unwrap()
				.intersect(Rect {
					x: 0.,
					y: 0.,
					w: width,
					h: height,
				})
				.unwrap();
			let layout = crate::app::widgets::layout(&buttons);
			let point =
				(visible.x + visible.w / 2., visible.y + visible.h / 2.);
			assert_eq!(
				layout.hit(point).unwrap().message,
				Command::Chrome(ChromeCommand::SelectTab(0))
			);
			assert_eq!(
				layout.hit_touch(point, 44.).unwrap().message,
				Command::Chrome(ChromeCommand::SelectTab(0))
			);
			assert!(!target.contains((point.0, clip.y - 1.)));
		}
	}

	#[test]
	fn moving_buttons_and_scrim_follow_the_visible_drawer() {
		let mut ui = crate::test_support::shaper();
		let labels = labels(&[]);
		for reveal in [0.0, 0.25, 0.875, 1.0] {
			let mut buttons = buttons(
				&mut ui,
				&[],
				&labels,
				0,
				0.,
				(400., 760.),
				Lang::En,
				320.,
			);
			slide_buttons(&mut buttons, 400., 760., reveal, 320.);
			let panel = animated_rect(400., 760., reveal, 320.);
			let scrim = buttons.last().unwrap();
			assert_eq!(scrim.rect.x, panel.x + panel.w);
			assert_eq!(scrim.rect.x + scrim.rect.w, 400.);
			assert!(buttons.iter().any(|b| b.action
				== Command::Document(DocumentCommand::NewPage)
				&& b.icon.is_some()));
			let close = &buttons[0];
			assert_eq!(close.rect.x, panel.x + panel.w - 52.);
			assert!(panel.contains(close.rect.x + 22., close.rect.y + 22.));
		}
	}

	#[test]
	fn drawer_labels_follow_partial_scroll_without_recentering() {
		let mut ui = crate::test_support::shaper();
		let tabs: Vec<_> = (0..30)
			.map(|i| ReaderTab::new(format!("{i}-document.md").into()))
			.collect();
		let labels = labels(&tabs);
		let first_label = |draws: Vec<Draw>| {
			draws
				.into_iter()
				.find_map(|draw| {
					let Draw::Clipped { draws, .. } = draw else {
						return None;
					};
					draws.into_iter().find_map(|draw| match draw {
						Draw::Glyph(glyph) => Some((glyph.x, glyph.y)),
						_ => None,
					})
				})
				.unwrap()
		};
		for dark in [false, true] {
			ui.set_stylesheet(markview_layout::style::Stylesheet::bundled(
				dark,
			));
			let resting = first_label(draw(
				&mut ui,
				&tabs,
				&labels,
				0,
				0.,
				&crate::app::widgets::Drawn::new(
					&crate::app::widgets::Drawn::new(
						&InteractionState {
							panel: crate::state::PanelPage::Tabs,
							..Default::default()
						},
						None,
					),
					None,
				),
				(320., 760.),
				1.,
				&ReaderSettings {
					lang: Some(Lang::En),
					..Default::default()
				},
			));
			let scrolled = first_label(draw(
				&mut ui,
				&tabs,
				&labels,
				0,
				17.,
				&crate::app::widgets::Drawn::new(
					&crate::app::widgets::Drawn::new(
						&InteractionState {
							panel: crate::state::PanelPage::Tabs,
							..Default::default()
						},
						None,
					),
					None,
				),
				(320., 760.),
				1.,
				&ReaderSettings {
					lang: Some(Lang::En),
					..Default::default()
				},
			));
			assert_eq!(resting.0, 32.);
			assert_eq!(scrolled.0, resting.0);
			assert_eq!(resting.1 - scrolled.1, 17.);
			let buttons = buttons(
				&mut ui,
				&tabs,
				&labels,
				0,
				17.,
				(320., 760.),
				Lang::En,
				320.,
			);
			let select = buttons
				.iter()
				.find(|b| {
					b.action == Command::Chrome(ChromeCommand::SelectTab(0))
				})
				.unwrap();
			assert!(select.rect.contains(scrolled.0, scrolled.1));
			assert_eq!(select.rect.y, HEADER + 4. - 17.);
			assert_eq!(select.widget().hit_rect().unwrap().y, HEADER + 4.);
		}
	}

	#[test]
	fn drawer_rows_are_clipped_and_touch_targets_do_not_overlap() {
		let mut ui = crate::test_support::shaper();
		let tabs: Vec<_> = (0..30)
			.map(|i| {
				ReaderTab::new(format!("{i}-中文-long-document.md").into())
			})
			.collect();
		let labels = labels(&tabs);
		for width in [320., 411., 599.] {
			let list = list(width, 760., tabs.len(), f32::INFINITY, 320.);
			assert_eq!(list.scroll, list.max_scroll());
			assert!(list.viewport.w < width - 48.);
			let buttons = buttons(
				&mut ui,
				&tabs,
				&labels,
				29,
				list.scroll,
				(width, 760.),
				Lang::En,
				320.,
			);
			assert!(
				!buttons.iter().any(|b| b.action
					== Command::Chrome(ChromeCommand::SelectTab(0)))
			);
			assert!(buttons.iter().any(|b| b.action
				== Command::Chrome(ChromeCommand::SelectTab(29))
				&& b.active));
			for (i, a) in buttons.iter().enumerate() {
				for b in &buttons[i + 1..] {
					assert!(
						a.widget()
							.hit_rect()
							.unwrap()
							.intersect(b.widget().hit_rect().unwrap())
							.is_none()
					);
				}
				if matches!(
					a.action,
					Command::Chrome(ChromeCommand::SelectTab(_))
						| Command::Chrome(ChromeCommand::CloseTab(_))
				) {
					assert!(
						a.widget().hit_rect().unwrap().y >= list.viewport.y
							&& a.rect.y + a.rect.h
								<= list.viewport.y + list.viewport.h
					);
				}
			}
			assert!(
				draw(
					&mut ui,
					&tabs,
					&labels,
					29,
					list.scroll,
					&crate::app::widgets::Drawn::new(
						&InteractionState {
							panel: crate::state::PanelPage::Tabs,
							..Default::default()
						},
						None,
					),
					(width, 760.),
					1.,
					&ReaderSettings {
						lang: Some(Lang::En),
						..Default::default()
					},
				)
				.iter()
				.any(|d| matches!(d, Draw::Clipped { .. }))
			);
		}
	}
}
