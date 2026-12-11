//! Paint and hit geometry for the backlinks page.
use super::{components, list::List};
use crate::{
	app::{Button, backlinks::View, widgets::Drawn},
	lang::Lang,
	layout::{Draw, Paint, Rect, TextShaper},
	state::{Command, DocumentCommand},
};
use markview_layout::style::{ColorField as C, Condition};
use std::path::Path;

const HEADER: f32 = 40.0;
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
	pub root: &'a Path,
	pub status: Option<&'a str>,
	pub scroll: f32,
	pub lang: Lang,
}

impl Page<'_> {
	fn contents_button(&self) -> Button {
		let mut button = components::button(
			self.lang.outline_contents(),
			Command::Document(DocumentCommand::OutlineTab),
			Rect {
				x: self.drawer.x + (self.drawer.w - 100.0).max(0.0),
				y: self.drawer.y + 6.0,
				w: self.drawer.w.min(90.0),
				h: HEADER - 12.0,
			},
		);
		button.kind = components::ButtonKind::Quiet;
		button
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
							.strip_prefix(self.root)
							.unwrap_or(row.source());
						let marker = if row.expanded { '▾' } else { '▸' };
						format!(
							"{marker} {}  ({})",
							source.display(),
							row.count()
						)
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
		let mut buttons = vec![self.contents_button()];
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
		components::appearance(ui);
		let mut out = vec![
			Draw::Rect(drawer, Paint::Styled(Condition::Panel, C::Background)),
			Draw::Rect(
				Rect { w: 1.0, ..drawer },
				Paint::Styled(Condition::Panel, C::BorderColor),
			),
		];
		out.extend(components::label(
			ui,
			self.lang.backlinks_title(),
			13.0,
			Rect {
				x: drawer.x + INSET,
				y: drawer.y,
				w: (drawer.w - 110.0 - INSET).max(0.0),
				h: HEADER,
			},
			C::Muted,
		));
		out.extend(components::draw_button(
			ui,
			interaction,
			&self.contents_button(),
			true,
		));
		let rows = self
			.row_buttons(list)
			.into_iter()
			.flat_map(|button| {
				let hit = matches!(
					button.action,
					Command::Document(DocumentCommand::Backlink(_, Some(_)))
				);
				let (indent, color) = if hit {
					(INSET + 18.0, C::Muted)
				} else {
					(INSET, C::Color)
				};
				components::draw_list_button(
					ui,
					interaction,
					&button,
					indent,
					color,
				)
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
