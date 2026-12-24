//! Paint and hit geometry for the backlinks page.
use super::{components, list::List, outline::HEADER};
use crate::{
	app::{Button, backlinks::View, widgets::Drawn},
	lang::Lang,
	layout::{Draw, Paint, Rect, TextShaper},
	state::{Command, DocumentCommand},
};
use markview_layout::style::{ColorField as C, Condition};
use std::path::Path;

const ROW: f32 = 28.0;
const INSET: f32 = 12.0;

pub(in crate::app) fn list(
	drawer: Rect,
	rows: usize,
	scroll: f32,
	status: bool,
) -> List {
	let viewport = Rect {
		x: drawer.x + 1.0,
		y: drawer.y + HEADER,
		w: (drawer.w - 1.0).max(0.0),
		h: (drawer.h - HEADER - if status { ROW } else { 0.0 }).max(0.0),
	};
	List::new(drawer, viewport, 0.0, ROW, rows, scroll)
}

pub(super) struct Page<'a> {
	pub drawer: Rect,
	pub view: &'a View,
	pub root: Option<&'a Path>,
	pub pin: Option<bool>,
	pub status: Option<&'a str>,
	pub scroll: f32,
	pub lang: Lang,
}

impl Page<'_> {
	fn open_folder(&self) -> Option<Button> {
		self.root.is_none().then(|| {
			components::button(
				self.lang.sidebar_open_folder(),
				Command::Document(DocumentCommand::BacklinksOpenFolder),
				Rect {
					x: self.drawer.x + INSET,
					y: self.drawer.y + HEADER + ROW + 6.,
					w: (self.drawer.w - 2. * INSET).clamp(0., 160.),
					h: 32.,
				},
			)
		})
	}

	fn row_buttons(&self, list: List) -> Vec<Button> {
		list.hit(
			list.visible()
				.filter_map(|i| {
					let row = self.view.row(i)?;
					let rect = list.row_rect(i);
					let label = if let Some(excerpt) = row.excerpt() {
						excerpt.to_owned()
					} else {
						let source = row
							.source()
							.strip_prefix(self.root?)
							.unwrap_or(row.source());
						format!("{}  ({})", source.display(), row.count())
					};
					let mut button = components::button(
						std::sync::Arc::<str>::from(label),
						row.command(),
						rect,
					);
					button.kind = components::ButtonKind::Quiet;
					Some(button)
				})
				.collect(),
		)
	}

	pub(super) fn buttons(&self) -> Vec<Button> {
		let list = list(
			self.drawer,
			self.view.len(),
			self.scroll,
			self.status.is_some(),
		);
		let mut buttons = super::outline::header_buttons(
			self.drawer,
			self.lang,
			self.pin,
			true,
		);
		buttons.extend(self.open_folder());
		buttons.extend(self.row_buttons(list));
		buttons
	}

	pub(super) fn draw(
		&self,
		ui: &mut TextShaper,
		interaction: &Drawn<'_>,
	) -> Vec<Draw> {
		let drawer = self.drawer;
		let list =
			list(drawer, self.view.len(), self.scroll, self.status.is_some());
		let mut out = super::outline::frame(
			ui,
			interaction,
			drawer,
			self.lang,
			self.pin,
			true,
		);
		if let Some(button) = self.open_folder() {
			out.extend(components::draw_button(ui, interaction, &button, true));
		}
		let rows = self
			.row_buttons(list)
			.into_iter()
			.flat_map(|button| {
				let hit = matches!(
					button.action,
					Command::Document(DocumentCommand::Backlink(_, Some(_)))
				);
				let (indent, color) = if hit {
					(INSET + 32., C::Muted)
				} else {
					(INSET + 18., C::Color)
				};
				let mut draws = components::draw_list_button(
					ui,
					interaction,
					&button,
					indent,
					color,
				);
				if let Command::Document(DocumentCommand::Backlink(id, None)) =
					button.action
				{
					draws.push(Draw::Polygon {
						center: [
							button.rect.x + INSET + 8.,
							button.rect.y + ROW / 2.,
						],
						points: if self.view.expanded(id) {
							[[-4., -2.5], [4., -2.5], [0., 2.5]].into()
						} else {
							[[-2.5, -4.], [2.5, 0.], [-2.5, 4.]].into()
						},
						paint: Paint::Styled(Condition::Panel, C::Muted),
					});
				}
				draws
			})
			.collect();
		out.push(list.clip(rows));
		if let Some(status) = self.status {
			let y = if self.view.len() == 0 {
				list.viewport.y
			} else {
				drawer.y + drawer.h - ROW
			};
			let rect = Rect {
				x: drawer.x + INSET,
				y,
				w: (drawer.w - 2.0 * INSET).max(0.0),
				h: ROW,
			};
			if self.view.len() > 0 {
				out.push(Draw::Rect(
					Rect {
						x: drawer.x + 1.0,
						y,
						w: (drawer.w - 1.0).max(0.0),
						h: ROW,
					},
					Paint::Styled(Condition::Panel, C::Background),
				));
			}
			out.extend(components::label(ui, status, 12.0, rect, C::Muted));
		}
		out
	}
}
