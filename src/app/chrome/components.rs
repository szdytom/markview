//! Shared, concrete chrome components. Geometry owns painting and input alike.
use super::icons;
use crate::state::{ChromeCommand, ExportCommand, SettingsCommand};
use crate::{
	app::{Button, Label, dropdown::Dropdown},
	lang::Lang,
	layout::{Draw, Paint, Rect, Scrollbar, ScrollbarMetrics, TextShaper},
	state::{Command, DropdownId, InteractionState, PanelTab},
};
use markview_layout::style::{
	Color, ColorField as C, Condition, TextAppearance,
};

pub(in crate::app) const CONTROL: f32 = 32.0;
pub(super) const INSET: f32 = 24.0;
const TAB_Y: f32 = 52.0;
/// The tabs, status band and separator above settings content.
pub(in crate::app) const SETTINGS_HEADER: f32 = TAB_Y + CONTROL + 20.0 + 1.0;
/// One form row's height, which a page embedding form rows follows.
pub(in crate::app) const ROW: f32 = 44.0;
/// The band a section heading adds above the row it titles.
pub(in crate::app) const SECTION: f32 = 32.0;
/// The trailing marker on a button that opens a list.
const MARKER: f32 = 14.0;
/// The pitch of one option in an open list, and the list's own padding.
pub(super) const OPTION: f32 = 30.0;
const MENU_PAD: f32 = 4.0;
/// The strip an overflowing option list keeps clear for its scrollbar.
const MENU_BAR: f32 = 8.0;
/// How far an open list stands off the control it belongs to.
const MENU_GAP: f32 = 4.0;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::app) enum ButtonKind {
	#[default]
	Standard,
	Quiet,
	Link,
	Primary,
}

pub(super) fn button(
	label: impl Into<Label>,
	action: Command,
	rect: Rect,
) -> Button {
	Button {
		id: crate::app::widgets::id(action),
		clip: None,
		label: label.into(),
		action,
		rect,
		icon: match action {
			Command::Chrome(ChromeCommand::CopyDiagnostics) => {
				Some(icons::COPY)
			}
			Command::Settings(SettingsCommand::Smaller)
			| Command::Settings(SettingsCommand::Narrower)
			| Command::Settings(SettingsCommand::ScrollSpeed(-1))
			| Command::Settings(SettingsCommand::SidebarWidth(_, -1))
			| Command::Export(ExportCommand::ExportSize(-1)) => Some(icons::MINUS),
			Command::Settings(SettingsCommand::Larger)
			| Command::Settings(SettingsCommand::Wider)
			| Command::Settings(SettingsCommand::ScrollSpeed(1))
			| Command::Settings(SettingsCommand::SidebarWidth(_, 1))
			| Command::Export(ExportCommand::ExportSize(1)) => Some(icons::PLUS),
			_ => None,
		},
		tooltip: None,
		marker: None,
		active: false,
		kind: ButtonKind::Standard,
		enabled: true,
	}
}

pub(super) fn appearance(ui: &mut TextShaper) {
	ui.appearance = ui.stylesheet.text(
		&ui.stylesheet
			.text(&TextAppearance::default(), Condition::Ui),
		Condition::Panel,
	);
}

pub(in crate::app) fn panel_rect(width: f32, height: f32) -> Rect {
	if width < 640.0 {
		return Rect {
			x: 0.0,
			y: 0.0,
			w: width,
			h: height,
		};
	}
	let w = 600.0_f32.min((width - 32.0).max(0.0));
	let top = crate::app::TOP + 8.0;
	let h = 620.0_f32.min((height - top - 16.0).max(0.0));
	Rect {
		x: (width - w) / 2.0,
		y: ((height - h) / 2.0).max(top),
		w,
		h,
	}
}

pub(in crate::app) fn line(rect: Rect, condition: Condition, color: C) -> Draw {
	Draw::Rect(rect, Paint::Styled(condition, color))
}

/// The settings panel's pages, as one row of tabs below its title.
pub(in crate::app) fn tab_controls(
	rect: Rect,
	current: PanelTab,
	lang: Lang,
) -> Vec<Button> {
	let tabs = [
		(lang.tabs_generic(), PanelTab::Generic),
		(lang.tabs_styles(), PanelTab::Styles),
		(lang.tabs_fonts(), PanelTab::Fonts),
		(lang.tabs_about(), PanelTab::About),
	];
	let step = ((rect.w - INSET * 2.0) / tabs.len() as f32).min(110.0);
	let mut out = Vec::new();
	for (index, (label, tab)) in tabs.iter().enumerate() {
		let mut b = button(
			*label,
			Command::Chrome(ChromeCommand::SettingsTab(*tab)),
			Rect {
				x: rect.x + INSET + index as f32 * step,
				y: rect.y + TAB_Y,
				w: (step - 6.0).max(0.0),
				h: CONTROL,
			},
		);
		b.kind = ButtonKind::Quiet;
		b.active = *tab == current;
		out.push(b);
	}
	out
}

/// Whether a page is previewing the document, and so recedes behind it.
///
/// The header is drawn after this, so the exit control stays legible.
pub(in crate::app) const PREVIEW_OPACITY: f32 = 0.25;

/// Draws the tab row, in the place a page's heading would occupy.
pub(in crate::app) fn draw_tabs(
	ui: &mut TextShaper,
	interaction: &crate::app::widgets::Drawn<'_>,
	rect: Rect,
	current: PanelTab,
	lang: Lang,
) -> Vec<Draw> {
	let mut out = Vec::new();
	for b in tab_controls(rect, current, lang) {
		out.extend(draw_button(ui, interaction, &b, true));
		if b.active {
			out.push(line(
				Rect {
					x: b.rect.x,
					y: b.rect.y + b.rect.h - 2.0,
					w: b.rect.w,
					h: 2.0,
				},
				Condition::Button,
				C::Accent,
			));
		}
	}
	out
}

/// Whether a button belongs to the settings header, which a page draws once
/// through [`draw_settings_header`] rather than through its control loop.
pub(in crate::app) fn is_settings_header(action: Command) -> bool {
	matches!(
		action,
		Command::Chrome(ChromeCommand::SettingsTab(_))
			| Command::Chrome(ChromeCommand::Settings)
			| Command::Settings(SettingsCommand::SettingsPreview)
	)
}

pub(in crate::app) fn settings_header_controls(
	rect: Rect,
	current: PanelTab,
	preview: bool,
	lang: Lang,
) -> Vec<Button> {
	let mut out = tab_controls(rect, current, lang);
	let close = button(
		lang.panel_close(),
		Command::Chrome(ChromeCommand::Settings),
		Rect {
			x: rect.x + rect.w - INSET - CONTROL,
			y: rect.y + 18.0,
			w: CONTROL,
			h: CONTROL,
		},
	);
	let mut eye = button(
		lang.panel_preview(),
		Command::Settings(SettingsCommand::SettingsPreview),
		Rect {
			x: close.rect.x - CONTROL - 8.0,
			..close.rect
		},
	);
	eye.icon = Some(if preview { icons::EYE_OFF } else { icons::EYE });
	eye.active = preview;
	out.extend([eye, {
		let mut close = close;
		close.icon = Some(icons::CLOSE);
		close
	}]);
	out
}

pub(in crate::app) fn draw_settings_header(
	ui: &mut TextShaper,
	interaction: &crate::app::widgets::Drawn<'_>,
	rect: Rect,
	current: PanelTab,
	preview: bool,
	lang: Lang,
) -> Vec<Draw> {
	appearance(ui);
	let old_weight = ui.appearance.weight;
	ui.appearance.weight = 700;
	let mut out = label(
		ui,
		lang.panel_settings(),
		20.0,
		Rect {
			x: rect.x + INSET,
			y: rect.y + 16.0,
			w: rect.w - INSET * 2.0,
			h: 32.0,
		},
		C::Color,
	);
	ui.appearance.weight = old_weight;
	out.extend(draw_tabs(ui, interaction, rect, current, lang));
	let controls = settings_header_controls(rect, current, preview, lang);
	for control in controls.iter().filter(|b| b.icon.is_some()) {
		out.extend(draw_button(ui, interaction, control, true));
	}
	out
}

pub(in crate::app) fn frame(rect: Rect, width: f32, height: f32) -> Vec<Draw> {
	if rect.w == width && rect.h == height {
		return vec![line(rect, Condition::Panel, C::Background)];
	}
	vec![
		Draw::Rect(
			Rect {
				x: 0.0,
				y: 0.0,
				w: width,
				h: height,
			},
			Paint::Scrim,
		),
		Draw::Box {
			rect,
			chain: Condition::Panel.chain(),
			condition: Condition::Panel,
			radius: 0.0,
			border: 1.0,
			left_only: false,
			decoration: None,
		},
	]
}

pub(super) fn label(
	ui: &mut TextShaper,
	text: &str,
	size: f32,
	rect: Rect,
	color: C,
) -> Vec<Draw> {
	let text = ui.fit(text, size, rect.w);
	ui.centered_label(
		&text,
		size,
		rect.x,
		rect.y + rect.h / 2.0,
		Paint::Styled(Condition::Panel, color),
	)
}

pub(in crate::app) fn draw_button(
	ui: &mut TextShaper,
	interaction: &crate::app::widgets::Drawn<'_>,
	b: &Button,
	panel: bool,
) -> Vec<Draw> {
	draw_button_edges(ui, interaction, b, panel, [true, true], 20.0)
}

pub(super) fn draw_list_button(
	ui: &mut TextShaper,
	interaction: &crate::app::widgets::Drawn<'_>,
	button: &Button,
	indent: f32,
	color: C,
) -> Vec<Draw> {
	let visual = ButtonVisual::new(interaction, button, true);
	let mut out = visual.background(ui, [true, true]);
	let rect = Rect {
		x: visual.rect.x + indent,
		w: (visual.rect.w - indent - 10.0).max(0.0),
		..visual.rect
	};
	out.extend(label(ui, &button.label, 13.0, rect, color));
	out
}

/// Draws an option of an open list: its fill and focus ring sit 2 points
/// inside the hit pitch, so adjacent options read apart while their hit
/// areas meet edge to edge.
///
/// `ButtonVisual::new` prefers the laid-out rectangle over the button's own,
/// so the inset is carved from the rect the paint actually resolves to — the
/// full-pitch hit area — and not just from `b.rect`.
fn draw_option(
	ui: &mut TextShaper,
	interaction: &crate::app::widgets::Drawn<'_>,
	b: &Button,
) -> Vec<Draw> {
	let mut visual = ButtonVisual::new(interaction, b, true);
	visual.rect.h -= 2.0;
	let mut out = visual.background(ui, [true, true]);
	visual.content(&mut out, ui, b, 20.0);
	out
}

pub(super) fn draw_icon_button(
	ui: &mut TextShaper,
	interaction: &crate::app::widgets::Drawn<'_>,
	b: &Button,
	size: f32,
) -> Vec<Draw> {
	draw_button_edges(ui, interaction, b, false, [true, true], size)
}

/// Draws a segment with shared edges owned by the focused or selected neighbor.
pub(in crate::app) fn draw_segmented_button(
	ui: &mut TextShaper,
	interaction: &crate::app::widgets::Drawn<'_>,
	buttons: &[Button],
	i: usize,
) -> Vec<Draw> {
	let b = &buttons[i];
	let priority = |b: &Button| {
		(
			b.enabled
				&& interaction.widgets.focus_visible
				&& interaction.widgets.focus == Some(b.id),
			b.enabled && b.active,
		)
	};
	let joined = |left: &Button, right: &Button| {
		left.rect.y == right.rect.y
			&& (left.rect.x + left.rect.w - right.rect.x).abs() < 0.001
	};
	let left = i == 0
		|| !joined(&buttons[i - 1], b)
		|| priority(b) > priority(&buttons[i - 1]);
	let right = i + 1 == buttons.len()
		|| !joined(b, &buttons[i + 1])
		|| priority(b) >= priority(&buttons[i + 1]);
	draw_button_edges(ui, interaction, b, true, [left, right], 20.0)
}

fn draw_button_edges(
	ui: &mut TextShaper,
	interaction: &crate::app::widgets::Drawn<'_>,
	b: &Button,
	panel: bool,
	edges: [bool; 2],
	icon_size: f32,
) -> Vec<Draw> {
	let visual = ButtonVisual::new(interaction, b, panel);
	let mut out = visual.background(ui, edges);
	visual.content(&mut out, ui, b, icon_size);
	out
}

#[derive(Clone, Copy)]
struct ButtonVisual {
	rect: Rect,
	enabled: bool,
	hovered: bool,
	pressed: bool,
	primary: bool,
	link: bool,
	quiet: bool,
	focused: bool,
	selected: bool,
	quiet_icon: bool,
}

impl ButtonVisual {
	fn new(
		interaction: &crate::app::widgets::Drawn<'_>,
		b: &Button,
		panel: bool,
	) -> Self {
		let placed = interaction
			.controls
			.as_ref()
			.and_then(|layout| layout.get(b.id));
		let rect = placed.map_or(b.rect, |w| w.rect);
		let enabled = placed.map_or(b.enabled, |w| w.enabled);
		let hovered = enabled
			&& interaction.controls.as_ref().map_or_else(
				|| b.contains(interaction.pointer.cursor()),
				|layout| {
					layout
						.hit(interaction.pointer.cursor())
						.is_some_and(|w| w.id == b.id && w.enabled)
				},
			);
		let pressed =
			enabled && interaction.widgets.captured == Some(b.id) && hovered;
		let primary = enabled && b.kind == ButtonKind::Primary;
		let link = b.kind == ButtonKind::Link;
		// Toolbar and sidebar icons read as bare glyphs on the panel surface.
		let quiet_icon = b.icon.is_some() && b.kind == ButtonKind::Quiet;
		let quiet = matches!(b.kind, ButtonKind::Quiet | ButtonKind::Link)
			|| b.icon.is_some()
			|| !panel;
		let focused = enabled
			&& interaction.widgets.focus_visible
			&& interaction.widgets.focus == Some(b.id);
		let selected = enabled && b.active;
		Self {
			rect,
			enabled,
			hovered,
			pressed,
			primary,
			link,
			quiet,
			focused,
			selected,
			quiet_icon,
		}
	}

	fn fill(&self, ui: &TextShaper) -> Paint {
		let Self {
			primary,
			pressed,
			hovered,
			selected,
			quiet_icon,
			..
		} = *self;
		let styled = |field| Paint::Styled(Condition::Button, field);
		if primary {
			if pressed || hovered {
				mix(
					ui,
					styled(C::Accent),
					styled(C::Color),
					if pressed { 0.22 } else { 0.10 },
				)
			} else {
				styled(C::Accent)
			}
		} else if selected && (pressed || (hovered && !quiet_icon)) {
			mix(
				ui,
				styled(C::ActiveBackground),
				styled(C::Accent),
				if pressed { 0.22 } else { 0.10 },
			)
		} else if pressed || selected {
			styled(C::ActiveBackground)
		} else if hovered && !quiet_icon {
			styled(C::HoverBackground)
		} else {
			styled(C::Background)
		}
	}

	fn background(&self, ui: &TextShaper, edges: [bool; 2]) -> Vec<Draw> {
		let Self {
			rect,
			primary,
			selected,
			pressed,
			hovered,
			quiet,
			focused,
			quiet_icon,
			..
		} = *self;
		let fill = self.fill(ui);
		let mut out = Vec::new();
		// Bare icons mark hover and selection with ink, not a fill.
		if primary
			|| (!quiet_icon && (selected || pressed || hovered))
			|| !quiet
		{
			out.push(Draw::Rect(rect, fill));
		}
		// A single edge carries focus, replacing the resting border instead of stacking rings.
		if focused {
			out.extend(outline(
				rect,
				if primary { C::Color } else { C::FocusColor },
				2.0,
				edges,
			));
		} else if !quiet && !primary {
			out.extend(outline(
				rect,
				if selected { C::Accent } else { C::BorderColor },
				1.0,
				edges,
			));
		}

		out
	}

	fn content(
		&self,
		out: &mut Vec<Draw>,
		ui: &mut TextShaper,
		b: &Button,
		icon_size: f32,
	) {
		let Self {
			rect,
			enabled,
			primary,
			link,
			quiet_icon,
			hovered,
			focused,
			selected,
			..
		} = *self;
		let color = if !enabled {
			C::DisabledColor
		} else if primary {
			C::Background
		} else if link {
			C::Accent
		} else if quiet_icon && !(hovered || focused || selected) {
			C::Muted
		} else {
			C::Color
		};

		let old = ui.appearance.clone();
		ui.appearance = ui.stylesheet.text(&old, Condition::Button);
		if let Some(paths) = b.icon {
			out.push(Draw::Icon {
				paths,
				paint: Paint::Styled(Condition::Button, color),
				x: rect.x + (rect.w - icon_size) / 2.0,
				y: rect.y + (rect.h - icon_size) / 2.0,
				size: icon_size,
				rotation: 0.0,
			});
		} else {
			let room = if b.marker.is_some() {
				MARKER + 4.0
			} else {
				0.0
			};
			let text = ui.fit(&b.label, 13.0, (rect.w - 8.0 - room).max(0.0));
			let width = ui.text_width(&text, 13.0);
			let x = if link {
				rect.x
			} else {
				rect.x + (rect.w - width - room) / 2.0
			};
			if link {
				out.push(line(
					Rect {
						x,
						y: rect.y + rect.h / 2.0 + 7.0,
						w: width,
						h: 1.0,
					},
					Condition::Button,
					color,
				));
			}
			out.extend(ui.centered_label(
				&text,
				13.0,
				x,
				rect.y + rect.h / 2.0,
				Paint::Styled(Condition::Button, color),
			));
			if let Some(paths) = b.marker {
				out.push(Draw::Icon {
					paths,
					paint: Paint::Styled(Condition::Button, color),
					x: x + width + 4.0,
					y: rect.y + (rect.h - MARKER) / 2.0,
					size: MARKER,
					rotation: 0.0,
				});
			}
		}
		ui.appearance = old;
	}
}

fn outline(r: Rect, color: C, thickness: f32, edges: [bool; 2]) -> Vec<Draw> {
	[
		Rect { h: thickness, ..r },
		Rect {
			y: r.y + r.h - thickness,
			h: thickness,
			..r
		},
		Rect { w: thickness, ..r },
		Rect {
			x: r.x + r.w - thickness,
			w: thickness,
			..r
		},
	]
	.into_iter()
	.enumerate()
	.filter(|(i, _)| *i < 2 || edges[*i - 2])
	.map(|(_, r)| line(r, Condition::Button, color))
	.collect()
}

/// Derive interaction shades from the effective stylesheet, including custom themes.
pub(super) fn mix(
	ui: &TextShaper,
	from: Paint,
	to: Paint,
	amount: f32,
) -> Paint {
	let from = ui.stylesheet.paint(from);
	let to = ui.stylesheet.paint(to);
	Paint::Color(Color(u32::from_be_bytes(std::array::from_fn(|i| {
		((from[i] + (to[i] - from[i]) * amount) * 255.0).round() as u8
	}))))
}

pub(in crate::app) struct Action {
	pub label: Label,
	pub action: Command,
	pub active: bool,
}
pub(in crate::app) fn action(
	label: impl Into<Label>,
	active: bool,
	action: Command,
) -> Action {
	Action {
		label: label.into(),
		active,
		action,
	}
}
pub(super) struct Row {
	icon: Option<&'static [markview_layout::scene::IconPath]>,
	pub label: String,
	input: Option<crate::state::TextField>,
	pub actions: Vec<Action>,
	pub section: Option<&'static str>,
	pub value: Option<String>,
	link: Option<(&'static str, Command)>,
	/// The options this row offers in a list instead of in place.
	menu: Option<RowMenu>,
	/// Indents the label and uses secondary (muted) styling under a parent row.
	pub nested: bool,
	/// When false, the row's controls stay visible but greyed and inert.
	pub enabled: bool,
}
/// A row's options, and the control whose list they belong to.
pub(super) struct RowMenu {
	pub(super) id: DropdownId,
	pub(super) entries: Vec<Action>,
}
impl RowMenu {
	/// The option the row shows while its list is closed: the current one, or
	/// the first when the reader has not chosen any.
	fn chosen(&self) -> Option<&Action> {
		self.entries
			.iter()
			.find(|entry| entry.active)
			.or_else(|| self.entries.first())
	}
}
impl Row {
	pub fn new(label: impl Into<String>, actions: Vec<Action>) -> Self {
		Self {
			icon: None,
			label: label.into(),
			input: None,
			actions,
			section: None,
			value: None,
			link: None,
			menu: None,
			nested: false,
			enabled: true,
		}
	}
	pub fn input(mut self, id: crate::state::TextField) -> Self {
		self.input = Some(id);
		self
	}
	/// Offers `entries` in a list the row's own control opens, showing the
	/// current one where a value would go.
	pub fn menu(mut self, id: DropdownId, entries: Vec<Action>) -> Self {
		self.menu = Some(RowMenu { id, entries });
		self
	}
	/// Marks this row as subordinate to the one above (indent + muted label).
	pub fn nested(mut self) -> Self {
		self.nested = true;
		self
	}
	/// Keeps the row's controls visible but greyed when `enabled` is false.
	pub fn enabled(mut self, enabled: bool) -> Self {
		self.enabled = enabled;
		self
	}
	pub fn icon(paths: &'static [markview_layout::scene::IconPath]) -> Self {
		Self {
			icon: Some(paths),
			..Self::new("", vec![])
		}
	}
	pub fn link(label: &'static str, command: Command) -> Self {
		Self {
			link: Some((label, command)),
			..Self::new("", vec![])
		}
	}
	fn has_controls(&self) -> bool {
		!self.actions.is_empty()
			|| self.value.is_some()
			|| self.menu.is_some()
			|| self.input.is_some()
	}

	fn menu_controls(
		&self,
		band: Rect,
	) -> Option<(DropdownId, Rect, Vec<Button>)> {
		let menu = self.menu.as_ref()?;
		let chosen = menu.chosen()?;
		let rect = band;
		let mut control = button(
			chosen.label.clone(),
			Command::Chrome(crate::state::ChromeCommand::ToggleDropdown(
				menu.id,
				menu.entries
					.iter()
					.position(|entry| entry.active)
					.unwrap_or(0),
			)),
			rect,
		);
		control.marker = Some(icons::CHEVRON);
		Some((menu.id, rect, vec![control]))
	}

	fn height(&self, stacked: bool) -> f32 {
		if self.icon.is_some() {
			72.0
		} else if !self.has_controls() {
			26.0
		} else {
			ROW + if stacked { 26.0 } else { 0.0 }
		}
	}
	pub fn section(mut self, title: &'static str) -> Self {
		self.section = Some(title);
		self
	}
	pub fn value(mut self, value: impl Into<String>) -> Self {
		self.value = Some(value.into());
		self
	}
}

/// A form keeps every control for keyboard traversal and clips only pointer input.
pub(in crate::app) struct Form {
	header: bool,
	preview: bool,
	/// The language its own controls are labelled in.
	lang: Lang,
	pub rect: Rect,
	pub viewport: Rect,
	detail_y: f32,
	pub scroll: f32,
	pub max_scroll: f32,
	pub buttons: Vec<Button>,
	body_start: usize,
	body_end: usize,
	rows: Vec<(Row, f32)>,
	stacked: bool,
	/// The control each list row opens its options from.
	menus: Vec<(DropdownId, Rect)>,
}
impl Form {
	pub(super) fn new(
		width: f32,
		height: f32,
		scroll: f32,
		rows: Vec<Row>,
		close: Option<Command>,
		spacious_header: bool,
		lang: Lang,
	) -> Self {
		let rect = panel_rect(width, height);
		let spacious_header = spacious_header && rect.h >= 300.0;
		let header_height = if spacious_header {
			SETTINGS_HEADER
		} else {
			88.0
		};
		let viewport = Rect {
			x: rect.x + INSET,
			y: rect.y + header_height,
			w: rect.w - INSET * 2.0,
			h: rect.h - header_height - 64.0,
		};
		let stacked = viewport.w < 360.0;
		let content = 16.0
			+ rows.iter().map(|row| row.height(stacked)).sum::<f32>()
			+ rows.iter().filter(|r| r.section.is_some()).count() as f32
				* SECTION;
		let max_scroll = (content - viewport.h).max(0.0);
		let scroll = scroll.clamp(0.0, max_scroll);
		let body_start = usize::from(close.is_some());
		let mut buttons = close.map_or_else(Vec::new, |action| {
			let mut close = button(
				lang.panel_close(),
				action,
				Rect {
					x: rect.x + rect.w - INSET - CONTROL,
					y: rect.y + 18.0,
					w: CONTROL,
					h: CONTROL,
				},
			);
			close.icon = Some(icons::CLOSE);
			vec![close]
		});
		let mut y = viewport.y + 8.0 - scroll;
		let mut placed = Vec::new();
		let mut menus = Vec::new();
		for row in rows {
			if row.section.is_some() {
				y += SECTION;
			}
			if let Some((label, command)) = row.link {
				let mut link = button(
					label,
					command,
					Rect {
						x: viewport.x,
						y,
						w: viewport.w,
						h: row.height(stacked),
					},
				);
				link.kind = ButtonKind::Link;
				buttons.push(link);
			}
			let right = viewport.x + viewport.w - 8.0;
			let w = if stacked {
				viewport.w - 8.0
			} else {
				232.0_f32.min(viewport.w * 0.56)
			};
			let control_y = y + if stacked { 26.0 } else { 0.0 };
			if let Some((id, rect, controls)) = row.menu_controls(Rect {
				x: right - w,
				y: control_y,
				w,
				h: CONTROL,
			}) {
				buttons.extend(controls);
				menus.push((id, rect));
			}
			if let Some(id) = row.input {
				buttons.push(button(
					"",
					Command::Chrome(ChromeCommand::FocusInput(id)),
					Rect {
						x: right - w,
						y: control_y,
						w,
						h: CONTROL,
					},
				));
			}
			let count = row.actions.len();
			for (i, entry) in row.actions.iter().enumerate() {
				let (x, w) = if row.value.is_some() {
					(if i == 0 { right - w } else { right - CONTROL }, CONTROL)
				} else {
					let slot = w / count as f32;
					(right - w + i as f32 * slot, slot)
				};
				let mut b = button(
					entry.label.clone(),
					entry.action,
					Rect {
						x,
						y: control_y,
						w,
						h: CONTROL,
					},
				);
				b.active = entry.active;
				b.enabled = row.enabled;
				buttons.push(b);
			}
			let height = row.height(stacked);
			placed.push((row, y));
			y += height;
		}
		let body_end = buttons.len();
		Self {
			header: true,
			preview: false,
			lang,
			rect,
			viewport,
			detail_y: rect.y
				+ if spacious_header {
					TAB_Y + CONTROL
				} else {
					52.0
				},
			scroll,
			max_scroll,
			buttons,
			body_start,
			body_end,
			rows: placed,
			stacked,
			menus,
		}
	}
	pub(super) fn preview_control(&mut self) {
		let close = self.buttons[0].rect;
		let mut eye = button(
			self.lang.panel_preview(),
			Command::Settings(SettingsCommand::SettingsPreview),
			Rect {
				x: close.x - CONTROL - 8.0,
				..close
			},
		);
		eye.icon = Some(icons::EYE);
		self.buttons.insert(self.body_start, eye);
		self.body_start += 1;
		self.body_end += 1;
	}
	pub(super) fn without_header(mut self) -> Self {
		self.header = false;
		self
	}
	pub(super) fn preview(mut self, enabled: bool) -> Self {
		self.preview = enabled;
		for b in &mut self.buttons {
			if b.action == Command::Settings(SettingsCommand::SettingsPreview) {
				b.active = enabled;
				b.label = (if enabled {
					self.lang.panel_exit_preview()
				} else {
					self.lang.panel_preview()
				})
				.into();
				b.icon =
					Some(if enabled { icons::EYE_OFF } else { icons::EYE });
			}
		}
		self
	}

	pub(super) fn footer(
		&mut self,
		ui: &mut TextShaper,
		entries: &[(&'static str, Command, ButtonKind)],
	) {
		let mut right = self.rect.x + self.rect.w - INSET;
		for &(text, action, kind) in entries.iter().rev() {
			let w = if action == Command::Chrome(ChromeCommand::CopyDiagnostics)
			{
				CONTROL
			} else {
				super::controls::button_width(ui, text, 13.0) + 6.0
			};
			let mut b = button(
				text,
				action,
				Rect {
					x: right - w,
					y: self.rect.y + self.rect.h - 48.0,
					w,
					h: CONTROL,
				},
			);
			b.kind = kind;
			self.buttons.insert(self.body_end, b);
			right -= w + 8.0;
		}
	}
	pub fn visible_buttons(&self) -> Vec<Button> {
		self.buttons
			.iter()
			.enumerate()
			.filter_map(|(i, b)| {
				if !self.header
					&& matches!(
						b.action,
						Command::Chrome(ChromeCommand::Settings)
							| Command::Settings(
								SettingsCommand::SettingsPreview
							)
					) {
					return None;
				}
				// Disabled controls stay in the hit list so hover can explain
				// why they are greyed; taps still ignore them via `enabled`.
				let mut b = b.clone();
				if (self.body_start..self.body_end).contains(&i) {
					b.rect.intersect(self.viewport)?;
					b.clip = Some(self.viewport);
				}
				Some(b)
			})
			.collect()
	}
	pub fn reveal(&self, id: markview_ui_core::WidgetId) -> f32 {
		let Some(b) = self.buttons[self.body_start..self.body_end]
			.iter()
			.find(|b| b.id == id)
		else {
			return self.scroll;
		};
		let dy = if b.rect.y < self.viewport.y {
			b.rect.y - self.viewport.y
		} else {
			(b.rect.y + b.rect.h - self.viewport.y - self.viewport.h).max(0.0)
		};
		(self.scroll + dy).clamp(0.0, self.max_scroll)
	}
	pub fn scrollbar(&self, ui: &TextShaper) -> Option<Scrollbar> {
		Scrollbar::vertical(
			Rect {
				x: self.rect.x + self.rect.w - 16.0,
				w: 12.0,
				..self.viewport
			},
			self.scroll,
			self.viewport.h + self.max_scroll,
			self.viewport.h,
			ui.stylesheet.scrollbar_metrics(),
		)
	}
	pub(super) fn draw(
		&self,
		ui: &mut TextShaper,
		interaction: &crate::app::widgets::Drawn<'_>,
		title: &str,
		detail: &str,
		detail_color: C,
		size: (f32, f32),
	) -> Vec<Draw> {
		appearance(ui);
		let mut out = if self.preview {
			vec![line(self.rect, Condition::Panel, C::Background)]
		} else {
			frame(self.rect, size.0, size.1)
		};
		let text_rect = Rect {
			x: self.rect.x + INSET,
			y: self.rect.y + 16.0,
			w: self.rect.w
				- 2.0 * INSET
				- (self.body_start as f32 * 40.0 + 4.0),
			h: 32.0,
		};
		let weight = ui.appearance.weight;
		ui.appearance.weight = 700;
		if !title.is_empty() {
			out.extend(label(ui, title, 20.0, text_rect, C::Color));
		}
		ui.appearance.weight = weight;
		out.extend(label(
			ui,
			detail,
			12.0,
			Rect {
				y: self.detail_y,
				h: 20.0,
				w: self.rect.w - 2.0 * INSET,
				..text_rect
			},
			detail_color,
		));
		for y in [self.viewport.y - 1.0, self.viewport.y + self.viewport.h] {
			out.push(line(
				Rect {
					x: self.rect.x + 1.0,
					y,
					w: self.rect.w - 2.0,
					h: 1.0,
				},
				Condition::Panel,
				C::BorderColor,
			));
		}
		let mut body = self.draw_rows(ui);
		self.draw_buttons(ui, interaction, &mut body, &mut out);
		out.push(Draw::Clipped {
			rect: self.viewport,
			draws: body,
		});
		if let Some(bar) = self.scrollbar(ui) {
			let hovered = bar.hit(
				interaction.pointer.cursor().0,
				interaction.pointer.cursor().1,
			);
			let (track, thumb) = bar.bars();
			out.push(line(track, Condition::Scrollbar, C::Track));
			out.push(line(
				thumb,
				Condition::Scrollbar,
				if hovered { C::ThumbHover } else { C::Thumb },
			));
		}
		if self.preview {
			fade(&mut out, ui, 0.25);
			// Keep the exit control legible while the rest of the panel recedes.
			if self.header
				&& let Some(eye) = self.buttons.iter().find(|b| {
					b.action
						== Command::Settings(SettingsCommand::SettingsPreview)
				}) {
				out.extend(draw_button(ui, interaction, eye, true));
			}
		}

		out
	}
	fn draw_rows(&self, ui: &mut TextShaper) -> Vec<Draw> {
		let weight = ui.appearance.weight;
		let mut body = Vec::new();
		for (row, y) in &self.rows {
			if y + row.height(self.stacked).max(CONTROL) < self.viewport.y
				|| y - SECTION > self.viewport.y + self.viewport.h
			{
				continue;
			}
			if let Some(paths) = row.icon {
				body.push(Draw::Icon {
					paths,
					paint: Paint::Styled(Condition::Panel, C::Color),
					x: self.viewport.x + (self.viewport.w - 64.0) / 2.0,
					y: *y,
					size: 64.0,
					rotation: 0.0,
				});
				continue;
			}
			if let Some(section) = row.section {
				ui.appearance.weight = 700;
				body.extend(label(
					ui,
					section,
					12.0,
					Rect {
						y: y - SECTION
							+ if row.height(self.stacked) < ROW {
								14.0
							} else {
								0.0
							},
						h: 24.0,
						..self.viewport
					},
					C::Muted,
				));
				ui.appearance.weight = weight;
			}
			let control_width = if self.stacked {
				self.viewport.w - 8.0
			} else {
				232.0_f32.min(self.viewport.w * 0.56)
			};
			let indent = if row.nested { 16.0 } else { 0.0 };
			let label_w = if self.stacked || !row.has_controls() {
				self.viewport.w
			} else {
				self.viewport.w - control_width - 20.0
			};
			body.extend(label(
				ui,
				&row.label,
				13.0,
				Rect {
					x: self.viewport.x + indent,
					y: *y,
					w: (label_w - indent).max(0.0),
					h: CONTROL,
				},
				if row.nested { C::Muted } else { C::Color },
			));
			if let Some(value) = &row.value {
				let r = Rect {
					x: self.viewport.x + self.viewport.w - 8.0 - control_width
						+ CONTROL,
					y: *y + if self.stacked { 26.0 } else { 0.0 },
					w: control_width - CONTROL * 2.0,
					h: CONTROL,
				};
				let fitted = ui.fit(value, 13.0, r.w - 8.0);
				let x = r.x + (r.w - ui.text_width(&fitted, 13.0)) / 2.0;
				body.extend(ui.centered_label(
					&fitted,
					13.0,
					x,
					r.y + r.h / 2.0,
					Paint::Styled(Condition::Panel, C::Color),
				));
			}
		}
		body
	}

	fn draw_buttons(
		&self,
		ui: &mut TextShaper,
		interaction: &crate::app::widgets::Drawn<'_>,
		body: &mut Vec<Draw>,
		out: &mut Vec<Draw>,
	) {
		let body_interaction = InteractionState {
			widgets: interaction.widgets,
			pointer: crate::app::pointer::State::at(
				if self.viewport.contains(
					interaction.pointer.cursor().0,
					interaction.pointer.cursor().1,
				) {
					interaction.pointer.cursor()
				} else {
					(f32::NEG_INFINITY, f32::NEG_INFINITY)
				},
			),
			..Default::default()
		};
		let body_interaction = crate::app::widgets::Drawn::new(
			&body_interaction,
			interaction.controls,
		);

		for (i, b) in self.buttons.iter().enumerate() {
			if matches!(b.action, Command::Chrome(ChromeCommand::FocusInput(_)))
			{
				continue;
			}
			if !self.header
				&& matches!(
					b.action,
					Command::Chrome(ChromeCommand::Settings)
						| Command::Settings(SettingsCommand::SettingsPreview)
				) {
				continue;
			}
			if self.preview
				&& b.action
					== Command::Settings(SettingsCommand::SettingsPreview)
			{
				continue;
			}
			if (self.body_start..self.body_end).contains(&i) {
				if b.rect.intersect(self.viewport).is_some() {
					body.extend(draw_segmented_button(
						ui,
						&body_interaction,
						&self.buttons[self.body_start..self.body_end],
						i - self.body_start,
					));
				}
			} else {
				out.extend(draw_button(ui, interaction, b, true));
			}
		}
	}
}

/// An open option list: where it sits, and the buttons that answer for it.
///
/// The same value carries the geometry, the painting and the hit testing, so
/// the list cannot answer a click somewhere other than where it is drawn.
pub(in crate::app) struct Menu {
	pub(in crate::app) rect: Rect,
	pub(in crate::app) buttons: Vec<Button>,
	/// How many options the row holds, drawn or not.
	pub(in crate::app) options: usize,
	/// The option the keyboard is on, counted over every option the list holds.
	pub(super) highlight: usize,
	/// The first option drawn.
	pub(super) offset: usize,
}
impl Menu {
	/// The command the keyboard would commit.
	pub(in crate::app) fn chosen(&self) -> Option<Command> {
		self.buttons
			.get(self.highlight.saturating_sub(self.offset))
			.map(|button| button.action)
	}
	/// The track and thumb that show where the drawn options sit in the whole
	/// list, or `None` when every option is drawn. The wheel and the keys move
	/// the list; the bar only reports.
	pub(in crate::app) fn scrollbar(&self) -> Option<(Rect, Rect)> {
		let shown = self.buttons.len();
		Scrollbar::vertical(
			Rect {
				x: self.rect.x + self.rect.w - MENU_PAD - MENU_BAR,
				y: self.rect.y + MENU_PAD,
				w: MENU_BAR,
				h: self.rect.h - 2.0 * MENU_PAD,
			},
			self.offset as f32,
			self.options as f32,
			shown as f32,
			// The bar is a report, not a control, so it paints at one
			// thickness whatever the pointer does.
			ScrollbarMetrics {
				thickness: MENU_BAR,
			},
		)
		.map(|bar| bar.bars())
	}
}

impl Form {
	/// The list `dropdown` has open, when this form holds that row.
	///
	/// Measuring is what decides which options are drawn, so it is also where
	/// the highlight is brought into that window. A list opened on its last
	/// option therefore shows that option rather than starting from the top,
	/// and the option under the keyboard is always one the reader can see.
	pub(super) fn menu(
		&self,
		dropdown: &mut Dropdown,
		size: (f32, f32),
	) -> Option<Menu> {
		let anchor = self
			.menus
			.iter()
			.find(|(id, _)| *id == dropdown.id())
			.map(|(_, rect)| *rect)
			// A row the page scrolled away holds no list: its anchor is gone,
			// so the list must not hang from where the control used to be.
			.filter(|rect| rect.intersect(self.viewport).is_some())?;
		let entries = self.rows.iter().find_map(|(row, _)| {
			row.menu
				.as_ref()
				.filter(|menu| menu.id == dropdown.id())
				.map(|menu| menu.entries.as_slice())
		})?;
		Some(menu(anchor, entries, dropdown, size))
	}
}

/// The pitch of one option in an open list: hit areas cover the list edge to
/// edge, so no pointer position between two options belongs to neither.
///
/// The list's own top and bottom padding stay a margin no option answers for,
/// so the last option's hit area stops at the padding. `draw_menu` carves the
/// visible fill 2 points short of this height, which keeps the options read
/// apart while their click areas meet.
fn option_rect(menu: Rect, slot: usize, bar: f32) -> Rect {
	let mut rect = Rect {
		x: menu.x + MENU_PAD,
		y: menu.y + MENU_PAD + slot as f32 * OPTION,
		w: menu.w - 2.0 * MENU_PAD - bar,
		h: OPTION,
	};
	let bottom = menu.y + menu.h - MENU_PAD;
	if rect.y + rect.h > bottom {
		rect.h = bottom - rect.y;
	}
	rect
}

/// The option list hanging from `anchor`, windowed by `dropdown`.
///
/// This is the shared body of every list a control opens, form row or page
/// row: where it stands and which of its options are drawn is decided here,
/// so the drawing, the keys and the pointer all read the same list.
pub(in crate::app) fn menu(
	anchor: Rect,
	entries: &[Action],
	dropdown: &mut Dropdown,
	size: (f32, f32),
) -> Menu {
	let (rect, shown) = menu_rect(anchor, entries.len(), size);
	dropdown.follow(shown);
	let offset = dropdown.offset();
	// A list longer than its window keeps a strip clear for its scrollbar,
	// so the bar never sits on an option's label.
	let bar = if entries.len() > shown { MENU_BAR } else { 0.0 };
	let buttons = entries
		.iter()
		.skip(offset)
		.take(shown)
		.enumerate()
		.map(|(slot, entry)| {
			let mut b = button(
				entry.label.clone(),
				entry.action,
				option_rect(rect, slot, bar),
			);
			// Options read as a flat list: only the pointer and the current
			// choice give them a fill.
			b.kind = ButtonKind::Quiet;
			b.active = entry.active;
			b
		})
		.collect();
	Menu {
		rect,
		buttons,
		options: entries.len(),
		highlight: dropdown.highlight(),
		offset,
	}
}

/// Where an option list sits, and how many of its options are drawn.
///
/// It stands under its control, or above it when the panel's bottom edge is
/// the nearer one. It never leaves the panel that owns it: where neither side
/// holds every option, the longer side shows as many as it can and the rest
/// follow the highlight within that window.
fn menu_rect(anchor: Rect, count: usize, size: (f32, f32)) -> (Rect, usize) {
	let panel = panel_rect(size.0, size.1);
	let room = |available: f32| {
		((available - 2.0 * MENU_PAD) / OPTION).floor().max(0.0) as usize
	};
	let below =
		room(panel.y + panel.h - MENU_PAD - (anchor.y + anchor.h + MENU_GAP));
	let above = room(anchor.y - MENU_GAP - MENU_PAD - panel.y);
	let (shown, downwards) = if below >= count {
		(count, true)
	} else if above >= count {
		(count, false)
	} else if below >= above {
		(below, true)
	} else {
		(above, false)
	};
	let shown = shown.max(1);
	let h = shown as f32 * OPTION + 2.0 * MENU_PAD;
	let y = if downwards {
		anchor.y + anchor.h + MENU_GAP
	} else {
		anchor.y - MENU_GAP - h
	};
	(
		Rect {
			x: anchor.x,
			y,
			w: anchor.w.min(panel.w),
			h,
		},
		shown,
	)
}

/// Draws an open option list over the page behind it.
pub(in crate::app) fn draw_menu(
	ui: &mut TextShaper,
	interaction: &crate::app::widgets::Drawn<'_>,
	menu: &Menu,
) -> Vec<Draw> {
	let mut out = vec![Draw::Rect(
		menu.rect,
		Paint::Styled(Condition::Panel, C::Background),
	)];
	out.extend(outline(menu.rect, C::BorderColor, 1.0, [true, true]));
	// A list always has an option under the keyboard, so it wears the focus
	// ring whether the pointer put it there or the arrow keys did.
	let targeted = InteractionState {
		widgets: markview_ui_core::Interaction {
			captured: interaction.widgets.captured,
			focus: menu.chosen().map(Command::widget_id),
			focus_visible: true,
			..Default::default()
		},
		pointer: crate::app::pointer::State::at(interaction.pointer.cursor()),
		..Default::default()
	};
	let targeted =
		crate::app::widgets::Drawn::new(&targeted, interaction.controls);
	for b in &menu.buttons {
		// Options are one full pitch apart for the pointer, but read as a
		// separated list: the fill and focus ring keep the 2-point gap.
		out.extend(draw_option(ui, &targeted, b));
	}
	if let Some((track, thumb)) = menu.scrollbar() {
		out.push(line(track, Condition::Scrollbar, C::Track));
		out.push(line(thumb, Condition::Scrollbar, C::Thumb));
	}
	out
}

/// Forms contain only painted vectors and clipped groups; document assets stay outside.
pub(in crate::app) fn fade(draws: &mut [Draw], ui: &TextShaper, opacity: f32) {
	for draw in draws {
		let paint = match draw {
			Draw::Clipped { draws, .. } => {
				fade(draws, ui, opacity);
				continue;
			}
			Draw::Glyph(glyph) => &mut glyph.paint,
			Draw::Rect(_, paint)
			| Draw::FadedRect { paint, .. }
			| Draw::Icon { paint, .. }
			| Draw::Polygon { paint, .. }
			| Draw::Math { paint, .. } => paint,
			Draw::Box { .. } | Draw::Image { .. } => continue,
		};
		let mut rgba = ui.stylesheet.paint(*paint);
		rgba[3] *= opacity;
		*paint = Paint::Color(Color(u32::from_be_bytes(
			rgba.map(|channel| (channel * 255.0).round() as u8),
		)));
	}
}

#[cfg(test)]
#[path = "components_tests.rs"]
mod tests;
