//! The folder sidebar uses the same clipped rows for painting and input.
use super::{components, icons, list::List};
use crate::state::{ChromeCommand, Row};
use crate::{
	app::{Button, folder::Browser},
	lang::Lang,
	layout::{Draw, Paint, Rect, Scrollbar, TextShaper},
	state::Command,
};
use markview_layout::{
	fonts::FontConfig,
	style::{ColorField as C, Condition, Stylesheet},
};
use std::{collections::HashMap, path::Path, sync::Arc};

const HEADER_BUTTON: f32 = 28.;
const RIGHT_INSET: f32 = 8.;
const ROW_ICON: f32 = 20.;

/// Bounded, position-independent filename labels for scrolling and hovering.
#[derive(Default)]
pub(in crate::app) struct Labels {
	sheet: Option<Arc<Stylesheet>>,
	fonts: Option<FontConfig>,
	width: f32,
	lang: Option<Lang>,
	rows: HashMap<usize, Vec<Draw>>,
}

impl Labels {
	pub(in crate::app) fn retain(
		&mut self,
		entries: &crate::app::folder::Entries,
	) {
		self.rows.retain(|id, _| entries.get(*id).is_some());
	}

	fn prepare(&mut self, ui: &TextShaper, width: f32, lang: Lang) {
		if self.lang != Some(lang)
			|| self.width != width
			|| self.fonts.as_ref() != Some(ui.font_config())
			|| self
				.sheet
				.as_ref()
				.is_none_or(|sheet| !Arc::ptr_eq(sheet, &ui.stylesheet))
		{
			self.rows.clear();
			self.width = width;
			self.lang = Some(lang);
			self.sheet = Some(ui.stylesheet.clone());
			self.fonts = Some(ui.font_config().clone());
		}
	}

	fn draw(
		&mut self,
		ui: &mut TextShaper,
		out: &mut Vec<Draw>,
		action: Command,
		name: &str,
		rect: Rect,
	) {
		let Command::Chrome(ChromeCommand::FolderEntry(id)) = action else {
			unreachable!()
		};
		if self.rows.len() >= 128 && !self.rows.contains_key(&id) {
			let evicted = *self.rows.keys().next().unwrap();
			self.rows.remove(&evicted);
		}
		let draws = self.rows.entry(id).or_insert_with(|| {
			components::label(
				ui,
				name,
				13.,
				Rect {
					x: 0.,
					y: 0.,
					..rect
				},
				C::Color,
			)
		});
		out.extend(draws.iter().cloned().map(|mut draw| {
			draw.translate(rect.x, rect.y);
			draw
		}));
	}
}

pub(in crate::app) fn docked(width: f32, phone: bool) -> bool {
	!phone && width >= 760.
}

pub(in crate::app) fn rect(
	width: f32,
	height: f32,
	top: f32,
	bottom: f32,
	preferred_width: f32,
) -> Rect {
	Rect {
		x: 0.,
		y: top,
		w: preferred_width.min(
			(width - if docked(width, false) { 440. } else { 48. }).max(0.),
		),
		h: (height - top - bottom).max(0.),
	}
}

pub(in crate::app) fn surface(drawer: Rect, height: f32) -> Rect {
	Rect {
		y: 0.,
		h: height,
		..drawer
	}
}

pub(in crate::app) fn list(drawer: Rect, rows: usize, scroll: f32) -> List {
	List::new(
		drawer,
		Rect {
			y: drawer.y + 38.,
			h: (drawer.h - 38.).max(0.),
			..drawer
		},
		0.,
		28.,
		rows,
		0.,
	)
	.with_scroll_tail(rows as f32, scroll)
}

pub(in crate::app) fn animated_rect(mut drawer: Rect, reveal: f32) -> Rect {
	drawer.x = -drawer.w * (1. - reveal);
	drawer
}

/// The tree's bar, painted flush with the drawer's right edge.
pub(in crate::app) fn scrollbar(
	list: &List,
	ui: &TextShaper,
) -> Option<Scrollbar> {
	let metrics = ui.stylesheet.scrollbar_metrics();
	Scrollbar::document(
		Rect {
			x: list.panel.x + list.panel.w - metrics.thickness,
			w: metrics.thickness,
			..list.viewport
		},
		list.scroll,
		list.content_height,
		list.viewport.h,
		list.max_scroll(),
		metrics,
	)
}

fn draw_scrollbar(
	out: &mut Vec<Draw>,
	list: &List,
	ui: &TextShaper,
	interaction: &crate::app::widgets::Drawn<'_>,
	opacity: f32,
) {
	if opacity <= 0.0 {
		return;
	}
	let Some(bar) = scrollbar(list, ui) else {
		return;
	};
	let hovered = bar.hit(
		interaction.pointer.cursor().0,
		interaction.pointer.cursor().1,
	);
	let (track, thumb) = bar.bars();
	let faded = |rect, paint| {
		if opacity < 1.0 {
			Draw::FadedRect {
				rect,
				paint,
				opacity,
			}
		} else {
			Draw::Rect(rect, paint)
		}
	};
	out.push(faded(track, Paint::Styled(Condition::Scrollbar, C::Track)));
	out.push(faded(
		thumb,
		Paint::Styled(
			Condition::Scrollbar,
			if hovered { C::ThumbHover } else { C::Thumb },
		),
	));
}

pub(super) fn buttons(
	browser: &Browser,
	drawer: Rect,
	lang: Lang,
	now: std::time::Instant,
) -> Vec<Button> {
	let Some(tree) = &browser.tree else {
		return Vec::new();
	};
	let mut buttons = Vec::new();
	for (i, (label, action, icon)) in [
		(
			lang.folder_refresh(),
			Command::Chrome(ChromeCommand::FolderRefresh),
			icons::REDOWNLOAD,
		),
		(
			lang.folder_hide_excluded(),
			Command::Chrome(ChromeCommand::FolderShowExcluded),
			icons::SETTINGS_MINUS,
		),
		(
			lang.folder_collapse_all(),
			Command::Chrome(ChromeCommand::FolderCollapseAll),
			icons::COLLAPSE_ALL,
		),
	]
	.into_iter()
	.enumerate()
	{
		let mut b = components::button(
			label,
			action,
			Rect {
				x: drawer.x + drawer.w
					- RIGHT_INSET
					- (3 - i) as f32 * HEADER_BUTTON,
				y: drawer.y + (38. - HEADER_BUTTON) / 2.,
				w: HEADER_BUTTON,
				h: HEADER_BUTTON,
			},
		);
		b.id = crate::app::widgets::row_id(0x666f6c646572, &action.widget_id());
		b.kind = components::ButtonKind::Quiet;
		b.icon = Some(icon);
		b.active = action == Command::Chrome(ChromeCommand::FolderShowExcluded)
			&& !tree.show_excluded;
		b.clip = Some(drawer);
		buttons.push(b);
	}
	let list = browser.list(drawer, now);
	let row_buttons = browser
		.list_rows(&list, now)
		.into_iter()
		.filter_map(|row| {
			let e = &tree.entries[row.index];
			let rect = entry_rect(&list, row);
			rect.intersect(list.viewport)?;
			let mut b = components::button(
				std::sync::Arc::<str>::from(
					e.path.file_name().unwrap().to_string_lossy().as_ref(),
				),
				Command::Chrome(ChromeCommand::FolderEntry(row.index)),
				rect,
			);
			b.kind = components::ButtonKind::Quiet;
			Some(b)
		})
		.collect();
	buttons.extend(list.hit(row_buttons));
	buttons
}

pub(super) struct Pane {
	pub body: Rect,
	pub surface: Rect,
	pub bar_opacity: f32,
}

pub(super) fn draw(
	ui: &mut TextShaper,
	browser: &Browser,
	active: Option<&Path>,
	interaction: &crate::app::widgets::Drawn<'_>,
	pane: Pane,
	lang: Lang,
	now: std::time::Instant,
) -> Vec<Draw> {
	let Pane {
		body: drawer,
		surface,
		bar_opacity,
	} = pane;
	let Some(tree) = &browser.tree else {
		return Vec::new();
	};
	components::appearance(ui);
	let mut labels = browser.labels.borrow_mut();
	labels.prepare(ui, drawer.w, lang);
	let background = components::mix(
		ui,
		Paint::Styled(Condition::Panel, C::Background),
		Paint::Styled(Condition::Panel, C::Muted),
		0.08,
	);
	let mut out = vec![
		Draw::Rect(surface, background),
		Draw::Rect(
			Rect {
				x: surface.x + surface.w - 1.,
				w: 1.,
				..surface
			},
			Paint::Styled(Condition::Panel, C::BorderColor),
		),
	];
	ui.appearance.weight = 650;
	out.extend(components::label(
		ui,
		&tree.name,
		13.,
		Rect {
			x: drawer.x + 16.,
			y: drawer.y,
			w: (drawer.w - 116.).max(0.),
			h: 38.,
		},
		C::Color,
	));
	components::appearance(ui);
	for b in buttons(browser, drawer, lang, now).into_iter().filter(|b| {
		matches!(
			b.action,
			Command::Chrome(ChromeCommand::FolderCollapseAll)
				| Command::Chrome(ChromeCommand::FolderShowExcluded)
				| Command::Chrome(ChromeCommand::FolderRefresh)
		)
	}) {
		let mut draws = components::draw_button(ui, interaction, &b, true);
		if b.action == Command::Chrome(ChromeCommand::FolderRefresh) {
			let rotation = browser.refresh_angle(now);
			for draw in &mut draws {
				if let Draw::Icon {
					rotation: angle, ..
				} = draw
				{
					*angle = rotation;
				}
			}
		}
		out.extend(draws);
	}
	let list = browser.list(drawer, now);
	let mut body = Vec::new();
	if tree.entries.is_empty() || tree.error.is_some() {
		body.extend(components::label(
			ui,
			tree.error.as_deref().unwrap_or(lang.folder_empty()),
			12.,
			Rect {
				x: drawer.x + 16.,
				w: (drawer.w - 32.).max(0.),
				h: 56.,
				..list.viewport
			},
			C::Muted,
		));
	}
	for row in browser.list_rows(&list, now) {
		let e = &tree.entries[row.index];
		let rect = list.slot_rect(row.slot);
		if !rect
			.intersect(list.viewport)
			.is_some_and(|_| row.band > 0.0)
		{
			continue;
		}
		let mut draws = Vec::new();
		let name = e.path.file_name().unwrap().to_string_lossy();
		let name = if e.excluded {
			format!("{name} ({})", lang.folder_excluded())
		} else {
			name.into_owned()
		};
		TreeRow {
			rect,
			action: Command::Chrome(ChromeCommand::FolderEntry(row.index)),
			depth: e.depth,
			collapsed: e.directory.then(|| tree.collapsed(row.index)),
			image: crate::file::is_image(&e.path),
			name: &name,
			selected: active == Some(e.path.as_path()),
		}
		.draw(ui, &mut labels, &mut draws, interaction);
		clip_row(&mut body, &list, row, draws);
	}
	out.push(list.clip(body));
	draw_scrollbar(&mut out, &list, ui, interaction, bar_opacity);
	out
}

/// The file row's input band leaves room for the sidebar scrollbar.
pub(in crate::app) fn entry_rect(list: &List, row: Row) -> Rect {
	let mut rect = band_rect(list, row);
	if list.max_scroll() > 0.0 {
		rect.w = (rect.w - 16.0).max(0.0);
	}
	rect
}

fn band_rect(list: &crate::app::chrome::list::List, row: Row) -> Rect {
	let mut rect = list.slot_rect(row.slot);
	rect.h *= row.band;
	rect
}

fn clip_row(
	out: &mut Vec<Draw>,
	list: &crate::app::chrome::list::List,
	row: Row,
	draws: Vec<Draw>,
) {
	if row.band >= 0.999 {
		out.extend(draws);
	} else if let Some(rect) = band_rect(list, row).intersect(list.viewport) {
		out.push(Draw::Clipped { rect, draws });
	}
}

struct TreeRow<'a> {
	rect: Rect,
	action: Command,
	depth: usize,
	collapsed: Option<bool>,
	image: bool,
	name: &'a str,
	selected: bool,
}

impl TreeRow<'_> {
	fn draw(
		self,
		ui: &mut TextShaper,
		labels: &mut Labels,
		out: &mut Vec<Draw>,
		interaction: &crate::app::widgets::Drawn<'_>,
	) {
		let Self {
			rect,
			action,
			depth,
			collapsed,
			image,
			name,
			selected,
		} = self;
		let focused = interaction.widgets.focus == Some(action.widget_id());
		let background = Paint::Styled(Condition::Panel, C::Background);
		let ink = Paint::Styled(Condition::Panel, C::Color);
		if selected
			|| rect.contains(
				interaction.pointer.cursor().0,
				interaction.pointer.cursor().1,
			) {
			out.push(Draw::Rect(
				rect,
				components::mix(
					ui,
					background,
					ink,
					if selected { 0.18 } else { 0.11 },
				),
			));
		}
		if focused && interaction.widgets.focus_visible {
			out.push(Draw::Rect(
				Rect {
					x: rect.x + 1.,
					w: 2.,
					..rect
				},
				Paint::Styled(Condition::Button, C::Accent),
			));
		}
		let indent = (12. + depth as f32 * 16.).min((rect.w - 72.).max(12.));
		if let Some(collapsed) = collapsed {
			out.push(Draw::Polygon {
				center: [rect.x + indent + 4., rect.y + rect.h / 2.],
				points: if collapsed {
					[[-2., -4.], [3., 0.], [-2., 4.]].into()
				} else {
					[[-4., -2.], [4., -2.], [0., 3.]].into()
				},
				paint: Paint::Styled(Condition::Panel, C::Muted),
			});
		}
		out.push(Draw::Icon {
			paths: match collapsed {
				Some(true) => icons::TREE_FOLDER,
				Some(false) => icons::TREE_FOLDER_OPEN,
				None if image => icons::TREE_IMAGE,
				None => icons::TREE_MARKDOWN,
			},
			paint: components::mix(ui, background, ink, 0.46),
			x: rect.x + indent + 12.,
			y: rect.y + (rect.h - ROW_ICON) / 2.,
			size: ROW_ICON,
			rotation: 0.0,
		});
		labels.draw(
			ui,
			out,
			action,
			name,
			Rect {
				x: rect.x + indent + 40.,
				w: (rect.w - indent - 48.).max(0.),
				..rect
			},
		);
	}
}

pub(in crate::app) fn toggle(rect: Rect, lang: Lang) -> Button {
	let mut button = components::button(
		lang.folder_toggle(),
		Command::Chrome(ChromeCommand::Folder),
		rect,
	);
	button.id = crate::app::widgets::row_id(
		0x666f6c646572,
		&Command::Chrome(ChromeCommand::Folder).widget_id(),
	);
	button.icon = Some(icons::SIDEBAR);
	button.kind = components::ButtonKind::Quiet;
	button
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::state::InteractionState;

	fn drawn(interaction: &InteractionState) -> crate::app::widgets::Drawn<'_> {
		crate::app::widgets::Drawn::new(interaction, None)
	}
	use crate::{
		app::{folder::Tree, frame::Layout},
		settings::WindowBorder,
	};

	#[test]
	fn cached_filenames_pick_up_fonts_installed_in_an_existing_source() {
		let fonts = crate::test_support::TestDir::new();
		let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
			.join("crates/markview-layout/tests/fonts");
		let install = |name: &str| {
			std::fs::copy(fixtures.join(name), fonts.path().join(name))
				.unwrap();
		};
		install("NotoSerif-Regular-subset.otf");
		let mut config = markview_layout::fonts::FontConfig {
			ignore_system_fonts: true,
			directories: vec![fonts.path().into()],
			..Default::default()
		};
		let mut ui = TextShaper::with_fonts(config.clone());
		let dir = crate::test_support::TestDir::new();
		std::fs::write(dir.path().join("Example.md"), "# Note").unwrap();
		let mut browser = Browser::default();
		browser.tree = Some(Tree::read(dir.path().into()).unwrap());
		let render_font = |ui: &mut TextShaper| {
			let drawer = rect(1200., 800., 40., 24., 260.);
			draw(
				ui,
				&browser,
				None,
				&drawn(&InteractionState::default()),
				Pane {
					body: drawer,
					surface: drawer,
					bar_opacity: 1.0,
				},
				Lang::En,
				std::time::Instant::now(),
			);
			browser.labels.borrow().rows[&0]
				.iter()
				.find_map(|draw| match draw {
					Draw::Glyph(glyph) => Some(glyph.font.data.clone()),
					_ => None,
				})
				.unwrap()
		};
		let expected =
			std::fs::read(fixtures.join("NotoSerif-Regular-subset.otf"))
				.unwrap();
		assert!(render_font(&mut ui).as_ref() == expected);
		install("NotoSans-Regular-subset.otf");
		config.revision += 1;
		ui.set_fonts(&config);
		let expected =
			std::fs::read(fixtures.join("NotoSans-Regular-subset.otf"))
				.unwrap();
		assert!(render_font(&mut ui).as_ref() == expected);
	}

	#[test]
	fn the_scrollbar_drags_through_the_blank_tail() {
		let ui = crate::test_support::shaper();
		let drawer = rect(1200., 400., 40., 24., 260.);
		let top = list(drawer, 30, 0.);
		let bottom = list(drawer, 30, f32::MAX);
		let top_bar = scrollbar(&top, &ui).unwrap();
		let bar = scrollbar(&bottom, &ui).unwrap();
		assert_eq!(bar.max_scroll(), bottom.max_scroll());
		assert!(bar.thumb.h < top_bar.thumb.h);
		assert!(
			(bar.thumb.y + bar.thumb.h - bar.track.y - bar.track.h).abs()
				< 0.001
		);
		let grab = bar.grab(bar.thumb.x, bar.thumb.y + bar.thumb.h / 2.);
		for offset in [0., 123., bottom.max_scroll()] {
			let list = list(drawer, 30, offset);
			let bar = scrollbar(&list, &ui).unwrap();
			let offset = bar.scroll_for(bar.thumb.x, bar.thumb.y + grab, grab);
			assert!((offset - list.scroll).abs() < 0.001);
		}
	}

	proptest::proptest! {
		#[test]
		fn collapsing_children_keeps_the_visible_parent_in_place(
			parents in 1usize..100,
			children in 1usize..100,
			height in 39u32..2000,
		) {
			let drawer = Rect { x: 0., y: 0., w: 260., h: height as f32 };
			let before: Vec<_> = (0..parents + children).collect();
			let after = &before[..parents];
			let start = std::time::Instant::now();
			let mut slide = crate::state::RowSlide::default();
			slide.retarget(&before, after, start);
			let initial = list(drawer, before.len(), 0.);
			let scroll = ((parents - 1) as f32 * 28. - initial.viewport.h / 2.).max(0.);
			let original = list(drawer, before.len(), scroll).row_rect(parents - 1);
			for elapsed in [0, 40, 80, 180] {
				let now = start + std::time::Duration::from_millis(elapsed);
				let list = list(drawer, after.len(), 0.).with_scroll_tail(slide.extent(after, now), scroll);
				proptest::prop_assert_eq!(list.scroll, scroll);
				proptest::prop_assert_eq!(list.row_rect(parents - 1), original);
			}
		}

		#[test]
		fn the_last_file_row_can_reach_the_top(
			rows in 0usize..2000,
			height in 39u32..2000,
		) {
			let list = list(Rect { x: 0., y: 0., w: 260., h: height as f32 }, rows, f32::MAX);
			if rows == 0 {
				proptest::prop_assert_eq!(list.max_scroll(), 0.);
				proptest::prop_assert!(list.visible().is_empty());
			} else {
				let last = list.row_rect(rows - 1);
				proptest::prop_assert_eq!(last.y + last.h, list.viewport.y + list.viewport.h.min(last.h));
				proptest::prop_assert!(last.intersect(list.viewport).is_some());
				proptest::prop_assert!(list.visible().contains(&(rows - 1)));
			}
		}
	}

	#[test]
	fn rows_reach_the_bottom_of_the_drawer() {
		let drawer = rect(1200., 800., 40., 24., 260.);
		let desktop = list(drawer, 30, 0.);
		assert_eq!(
			desktop.viewport.y + desktop.viewport.h,
			drawer.y + drawer.h
		);
		let phone = super::super::tab_drawer::folder_rect(Rect {
			x: 0.,
			y: 0.,
			w: 320.,
			h: 760.,
		});
		let phone = list(phone, 30, 0.);
		assert_eq!(
			phone.viewport.y + phone.viewport.h,
			phone.panel.y + phone.panel.h
		);
	}

	#[test]
	fn header_and_row_icons_keep_their_alignment_while_the_drawer_moves() {
		let dir = crate::test_support::TestDir::new();
		std::fs::write(dir.path().join("Note.md"), "# Note").unwrap();
		let mut browser = Browser::default();
		browser.tree = Some(Tree::read(dir.path().into()).unwrap());
		let mut ui = crate::test_support::shaper();
		for width in [200., 260., 600.] {
			for reveal in [0., 0.25, 0.5, 0.75, 1.] {
				let drawer =
					animated_rect(rect(1200., 800., 40., 24., width), reveal);
				let buttons = buttons(
					&browser,
					drawer,
					Lang::En,
					std::time::Instant::now(),
				);
				assert_eq!(
					buttons[0].action,
					Command::Chrome(ChromeCommand::FolderRefresh)
				);
				let collapse_all = &buttons[2];
				assert_eq!(
					collapse_all.action,
					Command::Chrome(ChromeCommand::FolderCollapseAll)
				);
				assert_eq!(
					collapse_all.rect.x + collapse_all.rect.w,
					drawer.x + width - RIGHT_INSET
				);
				if reveal == 1. {
					let frame = Layout::new(
						WindowBorder::Macos,
						false,
						1200.,
						800.,
						false,
						false,
					)
					.with_sidebar(width, reveal);
					assert_eq!(
						collapse_all.rect.x,
						frame.sidebar_toggle.unwrap().x
					);
				}
				let draws = draw(
					&mut ui,
					&browser,
					None,
					&drawn(&InteractionState::default()),
					Pane {
						body: drawer,
						surface: drawer,
						bar_opacity: 1.0,
					},
					Lang::En,
					std::time::Instant::now(),
				);
				let Draw::Clipped { draws, .. } = &draws[draws.len() - 1]
				else {
					panic!()
				};
				let Draw::Icon { x, y, size, .. } = draws
					.iter()
					.find(|d| matches!(d, Draw::Icon { .. }))
					.unwrap()
				else {
					panic!()
				};
				let row = list(drawer, 1, 0.).row_rect(0);
				assert_eq!(*size, ROW_ICON);
				assert_eq!(y + size / 2., row.y + row.h / 2.);
				assert_eq!(*x - row.x, 24.);
			}
		}
	}
}
