use crate::app::modal::{Message, Modal, PermissionAction};
use crate::state::Command;
use crate::state::{
	ChromeCommand, DocumentCommand, ExportCommand, SettingsCommand,
};
use crate::state::{PanelPage, PanelTab};
use crate::{
	layout::LayoutEngine,
	render::{Renderer, Theme, View},
};
use anyhow::Result;
use std::collections::HashMap;
use std::path::PathBuf;

use super::*;

#[test]
fn settings_and_selection_frame() -> Result<()> {
	for (width, height, theme, panel_open, restart_pending, filename) in [
		(800.0, 600.0, Theme::Light, true, false, "refactor-ui.png"),
		(800.0, 600.0, Theme::Dark, true, false, "settings-dark.png"),
		(
			500.0,
			300.0,
			Theme::Light,
			true,
			false,
			"settings-compact.png",
		),
		(
			800.0,
			600.0,
			Theme::Light,
			false,
			false,
			"reader-chrome.png",
		),
		(
			500.0,
			300.0,
			Theme::Dark,
			false,
			false,
			"reader-chrome-compact.png",
		),
		(
			800.0,
			600.0,
			Theme::Light,
			true,
			true,
			"settings-restart-light.png",
		),
		(
			800.0,
			600.0,
			Theme::Dark,
			true,
			true,
			"settings-restart-dark.png",
		),
		(
			500.0,
			600.0,
			Theme::Light,
			true,
			true,
			"settings-restart-narrow.png",
		),
	] {
		let settings = ReaderSettings {
			theme,
			stylesheet: markview_layout::style::Stylesheet::bundled(
				theme == Theme::Dark,
			),
			lang: restart_pending.then_some(Lang::ZhHans),
			..Default::default()
		};
		let document = markview_commonmark::parse(
			"# Reading selections\n\nSelect **English**, 中文 and $x^2$ across lines.\n\n```rust\n\tlet answer = 42;\n```\n\n| A | B |\n|---|---|\n| one | two |\n",
		);
		let snapshot = LayoutEngine::new().layout(
			&document,
			&settings.layout_options(
				width,
				false,
				&crate::test_support::fonts(),
			),
		);
		let interaction = InteractionState {
			widgets: markview_ui_core::Interaction {
				focus_visible: true,
				focus: Some(
					(if panel_open {
						Command::Settings(SettingsCommand::Larger)
					} else {
						Command::Chrome(ChromeCommand::Settings)
					})
					.widget_id(),
				),
				..Default::default()
			},
			panel: if panel_open {
				PanelPage::Settings(PanelTab::Generic)
			} else {
				PanelPage::Closed
			},
			..Default::default()
		};
		let counts = markview_layout::text::TextCounts::of(
			&snapshot.extract_text(snapshot.select_all(1).unwrap(), 1),
		);
		let mut overlay = vec![
			Draw::Rect(
				Rect {
					x: 0.0,
					y: 0.0,
					w: width,
					h: TOP,
				},
				Paint::Background,
			),
			Draw::Rect(
				Rect {
					x: 0.0,
					y: TOP - 1.0,
					w: width,
					h: 1.0,
				},
				Paint::Border,
			),
		];
		overlay.extend(draw_footer(
			&mut crate::test_support::shaper(),
			footer::Counts {
				document: Some(counts),
				selected: Some(counts),
				backlinks: None,
			},
			None,
			"",
			(width, height),
			0.,
			Lang::En,
		));
		let mut ui = crate::test_support::shaper();
		ui.set_stylesheet(settings.stylesheet.clone());
		overlay.extend(draw_controls(
			&mut ui,
			&crate::app::widgets::Drawn::new(&interaction, None),
			&crate::app::settings_panel::Model::default(),
			(width, height),
			None,
			false,
			restart_pending,
		));
		let mut renderer = pollster::block_on(Renderer::new(None))?;
		renderer.set_stylesheet(settings.stylesheet.clone());
		let horizontal = HashMap::new();
		let view = View {
			right: 0.0,
			hovered_link: None,
			held_overflow: None,
			width: (width * 1.25) as u32,
			height: (height * 1.25) as u32,
			scale: 1.25,
			left: 20.0,
			top: TOP + 10.0,
			bottom: BOTTOM + 10.0,
			scroll: 0.0,
			theme: settings.theme,
			horizontal: &horizontal,
			selection: snapshot.select_all(1),
			revision: 1,
		};
		let target = renderer.offscreen(view.width, view.height);
		let submission = renderer.render(
			&snapshot,
			&view,
			&overlay,
			&target.create_view(&Default::default()),
		)?;
		renderer.wait(Some(submission))?;
		let output = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
			.join("artifacts")
			.join(filename);
		std::fs::create_dir_all(output.parent().unwrap())?;
		renderer.save_png(&target, &output)?;
		if panel_open {
			let about = InteractionState {
				panel: PanelPage::Settings(PanelTab::About),
				..Default::default()
			};
			let overlay = draw_controls(
				&mut crate::test_support::shaper(),
				&crate::app::widgets::Drawn::new(&about, None),
				&crate::app::settings_panel::Model::default(),
				(width, height),
				Some(renderer.backend),
				false,
				false,
			);
			let submission = renderer.render(
				&snapshot,
				&view,
				&overlay,
				&target.create_view(&Default::default()),
			)?;
			renderer.wait(Some(submission))?;
			renderer.save_png(
				&target,
				&output.with_file_name(format!("about-{filename}")),
			)?;
			let mut settings = settings.clone();
			settings.style = Some(vec!["paper".into(), "dark".into()]);
			let mut entries =
				crate::stylesheet::catalog(None, settings.style.as_deref());
			let paper = entries.iter_mut().find(|e| e.id == "paper").unwrap();
			paper.name = "纸与墨".into();
			paper.source = "/example/styles/paper.mvss.toml".into();
			paper.error = None;
			entries.push(crate::stylesheet::Entry {
				id: "invalid".into(),
				name: "Invalid stylesheet".into(),
				source: "/example/styles/invalid.mvss.toml".into(),
				error: Some("em.font: must not be empty".into()),
				font_families: Vec::new(),
			});
			let overlay = draw_styles(
				&mut crate::test_support::shaper(),
				super::styles::StylesTarget::Reader,
				settings.style.as_deref(),
				&crate::app::widgets::Drawn::new(&interaction, None),
				&entries,
				0.0,
				false,
				width,
				height,
				settings.lang(),
				None,
			);
			let submission = renderer.render(
				&snapshot,
				&view,
				&overlay,
				&target.create_view(&Default::default()),
			)?;
			renderer.wait(Some(submission))?;
			renderer.save_png(
				&target,
				&output.with_file_name(format!("styles-{filename}")),
			)?;
		}
	}
	Ok(())
}

#[test]
fn notice_strip_and_confirmation_frames() -> Result<()> {
	let (width, height) = (800.0_f32, 600.0_f32);
	let directory =
		std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("artifacts");
	std::fs::create_dir_all(&directory)?;
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	for (theme, dark) in [(Theme::Light, false), (Theme::Dark, true)] {
		let settings = ReaderSettings {
			theme,
			stylesheet: markview_layout::style::Stylesheet::bundled(dark),
			..Default::default()
		};
		renderer.set_stylesheet(settings.stylesheet.clone());
		let document = markview_commonmark::parse(
			"# Remote images\n\nThe loader requested a bounded number of these.\n\n![one](https://example.com/one.png)\n\nText continues below the notice strip.\n",
		);
		let snapshot = LayoutEngine::new().layout_with_images(
			&document,
			&settings.layout_options(
				width,
				false,
				&crate::test_support::fonts(),
			),
			&Default::default(),
		);
		let mut ui = crate::test_support::shaper();
		ui.set_stylesheet(settings.stylesheet.clone());
		let toolbar = |ui: &mut TextShaper| -> Vec<Draw> {
			vec![
				Draw::Rect(
					Rect {
						x: 0.0,
						y: 0.0,
						w: width,
						h: TOP,
					},
					Paint::Styled(Condition::Toolbar, C::Background),
				),
				Draw::Rect(
					Rect {
						x: 0.0,
						y: TOP - 1.0,
						w: width,
						h: 1.0,
					},
					Paint::Styled(Condition::Toolbar, C::BorderColor),
				),
				Draw::Rect(
					Rect {
						x: 0.0,
						y: height - BOTTOM,
						w: width,
						h: BOTTOM,
					},
					Paint::Styled(Condition::Toolbar, C::Background),
				),
				Draw::Rect(
					Rect {
						x: 0.0,
						y: height - BOTTOM,
						w: width,
						h: 1.0,
					},
					Paint::Styled(Condition::Toolbar, C::BorderColor),
				),
			]
			.into_iter()
			.chain(draw_footer(
				ui,
				footer::Counts {
					document: None,
					selected: None,
					backlinks: None,
				},
				None,
				"",
				(width, height),
				0.,
				Lang::En,
			))
			.collect()
		};
		let horizontal = HashMap::new();
		let view = |top: f32| View {
			width: (width * 1.25) as u32,
			height: (height * 1.25) as u32,
			scale: 1.25,
			left: 20.0,
			top,
			bottom: BOTTOM + 10.0,
			scroll: 0.0,
			theme,
			horizontal: &horizontal,
			selection: None,
			revision: 1,
			right: 0.0,
			hovered_link: None,
			held_overflow: None,
		};
		let target =
			renderer.offscreen((width * 1.25) as u32, (height * 1.25) as u32);
		let suffix = if dark { "dark" } else { "light" };
		// The notice strip reserves its own band above the document.
		let mut overlay = toolbar(&mut ui);
		overlay.extend(draw_banner(
			&mut ui,
			width,
			37,
			0.,
			&crate::app::widgets::Drawn::new(
				&InteractionState::default(),
				None,
			),
			Lang::En,
		));
		let submission = renderer.render(
			&snapshot,
			&view(content_top(true) + 10.0),
			&overlay,
			&target.create_view(&Default::default()),
		)?;
		renderer.wait(Some(submission))?;
		renderer.save_png(
			&target,
			&directory.join(format!("notice-strip-{suffix}.png")),
		)?;
		// The confirmation owns the frame; "Open folder" is focused. The target
		// sits under the open document, so the short relative form is shown.
		let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("artifacts");
		let targets = root.join("manual-test/targets");
		let mut relative = InteractionState {
			widgets: markview_ui_core::Interaction {
				focus_visible: true,
				focus: Some(
					Command::Chrome(ChromeCommand::ModalOpenFolder).widget_id(),
				),
				..Default::default()
			},
			pointer: crate::app::pointer::State::at((620.0, 300.0)),
			..Default::default()
		};
		relative
			.overlays
			.modal
			.send(Message::Open(Modal::OpenLocal {
				path: targets.join("payload.desktop"),
				dir: targets.clone(),
				document_dir: Some(root.join("manual-test")),
			}));
		let mut permission = InteractionState {
			widgets: markview_ui_core::Interaction {
				focus_visible: true,
				focus: Some(
					Command::Chrome(ChromeCommand::ModalDismiss).widget_id(),
				),
				..Default::default()
			},
			..Default::default()
		};
		permission
			.overlays
			.modal
			.send(Message::Open(Modal::Permission {
				resource: crate::security::Resource::Network {
					origin: "http://localhost:8080".into(),
					class: crate::security::AddressClass::Loopback,
				},
				resume: PermissionAction::Images,
			}));
		// A far target has no short relative form; its front is elided.
		let mut long = InteractionState {
			widgets: markview_ui_core::Interaction {
				focus_visible: true,
				focus: Some(
					Command::Chrome(ChromeCommand::ModalOpenFolder).widget_id(),
				),
				..Default::default()
			},
			pointer: crate::app::pointer::State::at((620.0, 300.0)),
			..Default::default()
		};
		long.overlays.modal.send(Message::Open(Modal::OpenLocal {
			path: PathBuf::from(
				"/srv/data/archive/2026/exports/nightly/release-candidates/marketing/payload.desktop",
			),
			dir: PathBuf::from("/srv/data/archive/2026/exports/nightly"),
			document_dir: Some(root.join("manual-test")),
		}));
		for (interaction, name) in [
			(&permission, "resource-permission"),
			(&relative, "confirm-modal"),
			(&long, "confirm-modal-long"),
		] {
			let mut overlay = toolbar(&mut ui);
			overlay.extend(modal::draw_modal(
				&mut ui,
				&crate::app::widgets::Drawn::new(interaction, None),
				width,
				height,
				Lang::En,
			));
			let submission = renderer.render(
				&snapshot,
				&view(TOP + 10.0),
				&overlay,
				&target.create_view(&Default::default()),
			)?;
			renderer.wait(Some(submission))?;
			renderer.save_png(
				&target,
				&directory.join(format!("{name}-{suffix}.png")),
			)?;
		}
		for lang in [Lang::En, Lang::ZhHans, Lang::ZhHant, Lang::Ja] {
			let mut narrow = InteractionState {
				widgets: markview_ui_core::Interaction {
					focus_visible: true,
					focus: Some(
						Command::Chrome(ChromeCommand::ModalDismiss)
							.widget_id(),
					),
					..Default::default()
				},
				..Default::default()
			};
			narrow.overlays.modal.send(Message::Open(Modal::Permission {
				resource: crate::security::Resource::SelectImage(
					"image.png".into(),
				),
				resume: PermissionAction::Images,
			}));
			let overlay = modal::draw_modal(
				&mut ui,
				&crate::app::widgets::Drawn::new(&narrow, None),
				360.0,
				640.0,
				lang,
			);
			let target = renderer.offscreen(450, 800);
			let submission = renderer.render(
				&snapshot,
				&View {
					width: 450,
					height: 800,
					..view(TOP + 10.0)
				},
				&overlay,
				&target.create_view(&Default::default()),
			)?;
			renderer.wait(Some(submission))?;
			renderer.save_png(
				&target,
				&directory.join(format!(
					"resource-permission-narrow-{lang:?}-{suffix}.png"
				)),
			)?;
		}
	}
	Ok(())
}

#[test]
fn tab_strip_frames_clip_overflow_at_fractional_dpi() -> Result<()> {
	use crate::app::{
		tab_metrics::TabMetrics,
		tab_strip::{TabDrag, TabStrip},
	};
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
		.join("artifacts/tab-bar");
	std::fs::create_dir_all(&directory)?;
	for (count, active_tab, scroll, dragging, dark, filename) in [
		(1, 0, 0.0, false, false, "single.png"),
		(3, 0, 0.0, false, false, "first.png"),
		(3, 1, 0.0, false, false, "normal.png"),
		(3, 2, 0.0, false, false, "last.png"),
		(3, 1, 0.0, false, true, "normal-dark.png"),
		(5, 1, 0.0, false, false, "compressed.png"),
		(30, 1, 25.0, false, false, "overflow.png"),
		(30, 3, 125.0, true, true, "drag-dark.png"),
	] {
		let settings = ReaderSettings {
			theme: if dark { Theme::Dark } else { Theme::Light },
			stylesheet: markview_layout::style::Stylesheet::bundled(dark),
			..Default::default()
		};
		renderer.set_stylesheet(settings.stylesheet.clone());
		let mut ui = crate::test_support::shaper();
		ui.set_stylesheet(settings.stylesheet.clone());
		let entries: Vec<_> = (0..count)
			.map(|i| {
				ReaderTab::new(
					format!("{}文档{i}.md", ["中文", "开发", "阅读"][i % 3])
						.into(),
				)
			})
			.collect();
		let labels = strip_labels(&entries);
		let mut metrics = TabMetrics::default();
		metrics.sync(&mut ui, &labels);
		let mut strip = TabStrip::default();
		strip.scroll = scroll.into();
		strip.drag = dragging.then_some(TabDrag {
			index: 3,
			start: 100.0,
			grab: 20.0,
			moving: true,
			slot: Some(5),
		});
		let width = if count <= 3 { 800.0 } else { 500.0 };
		let mut bar = tabs::TabBar {
			ui: &mut ui,
			strip: &strip,
			widths: &metrics.widths,
			labels: &labels,
			tabs: &[],
			active_tab,
			cursor: if dragging { (150.0, 20.0) } else { (0.0, 0.0) },
			viewport: crate::app::frame::Layout::new(
				crate::settings::WindowBorder::Windows,
				false,
				width,
				300.0,
				false,
				false,
			)
			.tabs,
		};
		let layout = bar.layout();
		let padding = if layout.max_scroll == 0.0 { 9.0 } else { 0.0 };
		let viewport = Rect {
			x: layout.viewport.x - padding,
			w: layout.viewport.w + padding * 2.0,
			..layout.viewport
		};
		let active = layout.rects[bar.active_tab];
		let tabs = bar.draw_tabs();
		let background = Draw::Rect(
			Rect {
				x: 0.0,
				y: 0.0,
				w: width,
				h: TOP,
			},
			Paint::Styled(Condition::Toolbar, C::Background),
		);
		let controls = draw_controls(
			&mut ui,
			&crate::app::widgets::Drawn::new(
				&InteractionState::default(),
				None,
			),
			&crate::app::settings_panel::Model::default(),
			(width, 100.0),
			None,
			false,
			false,
		);
		let horizontal = HashMap::new();
		let view = View {
			width: (width * 1.25) as u32,
			height: 125,
			scale: 1.25,
			left: 20.0,
			top: 50.0,
			bottom: 10.0,
			scroll: 0.0,
			theme: settings.theme,
			horizontal: &horizontal,
			selection: None,
			revision: 0,
			right: 0.0,
			hovered_link: None,
			held_overflow: None,
		};
		let snapshot = Default::default();
		let target = renderer.offscreen(view.width, view.height);
		let mut images = Vec::new();
		for visible in [false, true] {
			let mut overlay = vec![background.clone()];
			if visible {
				overlay.extend(tabs.clone());
			}
			overlay.extend(controls.clone());
			let submission = renderer.render(
				&snapshot,
				&view,
				&overlay,
				&target.create_view(&Default::default()),
			)?;
			renderer.wait(Some(submission))?;
			let output = directory.join(if visible {
				filename.to_string()
			} else {
				format!("baseline-{filename}")
			});
			renderer.save_png(&target, &output)?;
			images.push(image::open(output)?.to_rgba8());
		}
		for y in 0..50 {
			for x in 0..view.width {
				if x < (viewport.x * view.scale).floor() as u32
					|| x >= ((viewport.x + viewport.w) * view.scale).ceil()
						as u32
				{
					assert_eq!(
						images[0].get_pixel(x, y),
						images[1].get_pixel(x, y),
						"tab escaped its clip at {x},{y}: {filename}"
					);
				}
			}
		}
		if count <= 3 {
			let image = &images[1];
			let page = image.get_pixel(view.width / 2, 65);
			for (index, rect) in layout.rects.iter().enumerate() {
				if index == active_tab {
					continue;
				}
				let x = ((rect.x + rect.w / 2.0) * view.scale) as u32;
				let y = (35.0 * view.scale) as u32;
				assert_eq!(
					image.get_pixel(x, y),
					images[0].get_pixel(x, y),
					"inactive tab must blend into the toolbar: {filename}"
				);
			}
			// The lower tab and its joins have the page color, even at `125%` DPI.
			for y in 46..55 {
				for x in ((active.x + 12.0) * view.scale).ceil() as u32
					..((active.x + active.w - 12.0) * view.scale).floor() as u32
				{
					assert_eq!(
						image.get_pixel(x, y),
						page,
						"tab/page seam at {x},{y}: {filename}"
					);
				}
			}
			for edge in [active.x + 12.0, active.x + active.w - 12.0] {
				for y in 39..46 {
					for x in (edge * view.scale).floor() as u32 - 1
						..=(edge * view.scale).ceil() as u32 + 1
					{
						assert_eq!(
							image.get_pixel(x, y),
							page,
							"tab edge seam at {x},{y}: {filename}"
						);
					}
				}
			}
			// The rounded body and concave joins form one opaque surface.
			for y in 43..50 {
				for x in (active.x * view.scale).ceil() as u32 + 1
					..((active.x + active.w) * view.scale).floor() as u32 - 1
				{
					assert_eq!(
						image.get_pixel(x, y),
						page,
						"shared curve seam at {x},{y}: {filename}"
					);
				}
			}
		}
	}
	Ok(())
}

#[test]
fn sidebar_icon_has_a_solid_left_pane() -> Result<()> {
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	let horizontal = HashMap::new();
	for scale in [1.0_f32, 1.25, 2.0, 10.0] {
		let view = View {
			width: (24.0 * scale) as u32,
			height: (24.0 * scale) as u32,
			scale,
			left: 0.,
			top: 0.,
			bottom: 0.,
			scroll: 0.,
			theme: Theme::Light,
			horizontal: &horizontal,
			selection: None,
			revision: 0,
			right: 0.0,
			hovered_link: None,
			held_overflow: None,
		};
		let image = crate::test_support::render_goldens::capture(
			&mut renderer,
			&Default::default(),
			&view,
			&[Draw::Icon {
				paths: icons::SIDEBAR,
				paint: Paint::Text,
				x: 0.,
				y: 0.,
				size: 24.,
				rotation: 0.0,
			}],
		)?;
		let pixel = |x: f32, y: f32| {
			*image.get_pixel((x * scale) as u32, (y * scale) as u32)
		};
		let solid = pixel(6., 12.);
		assert_ne!(solid, pixel(0., 0.));
		assert_eq!(pixel(12., 12.), pixel(0., 0.));
		for y in (5.5 * scale).ceil() as u32..(18.5 * scale) as u32 {
			for x in (3.2 * scale).ceil() as u32..(9.5 * scale) as u32 {
				assert_eq!(
					*image.get_pixel(x, y),
					solid,
					"seam in the sidebar pane at ({x}, {y}), scale {scale}"
				);
			}
		}
	}
	Ok(())
}

#[test]
fn exclusion_icon_keeps_its_minus_cutout_transparent() -> Result<()> {
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	let horizontal = HashMap::new();
	for scale in [2.0_f32, 10.0] {
		let view = View {
			width: (24.0 * scale) as u32,
			height: (24.0 * scale) as u32,
			scale,
			left: 0.,
			top: 0.,
			bottom: 0.,
			scroll: 0.,
			theme: Theme::Light,
			horizontal: &horizontal,
			selection: None,
			revision: 0,
			right: 0.0,
			hovered_link: None,
			held_overflow: None,
		};
		let image = crate::test_support::render_goldens::capture(
			&mut renderer,
			&Default::default(),
			&view,
			&[Draw::Icon {
				paths: icons::SETTINGS_MINUS,
				paint: Paint::Text,
				x: 0.,
				y: 0.,
				size: 24.,
				rotation: 0.0,
			}],
		)?;
		let pixel = |x: f32, y: f32| {
			*image.get_pixel((x * scale) as u32, (y * scale) as u32)
		};
		let background = pixel(0., 0.);
		assert_eq!(pixel(15., 16.), background);
		assert_ne!(pixel(15., 13.), background);
		assert_ne!(pixel(15., 19.), background);
	}
	Ok(())
}

/// A vector icon keeps its optical centre inside its button at any device
/// phase. The icon bakes its subpixel position into the raster, so it must
/// stay centred on a button that sits on a half device pixel instead of
/// snapping to the grid, which leaves it visibly off centre at 125% DPI.
///
/// The Settings icon is the probe because it is symmetric: a correctly placed
/// raster puts its coverage centroid on the box centre.
#[test]
fn icons_keep_their_optical_centre_at_fractional_dpi() -> Result<()> {
	const SCALE: f32 = 1.25;
	const HEIGHT: f32 = 300.0;
	let settings = ReaderSettings {
		stylesheet: markview_layout::style::Stylesheet::bundled(false),
		..Default::default()
	};
	let horizontal = HashMap::new();
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	renderer.set_stylesheet(settings.stylesheet.clone());
	// `800.4` puts the buttons half a device pixel right of `800`, the worst
	// case for an icon that snaps to the grid.
	for width in [800.0_f32, 800.4] {
		let mut ui = crate::test_support::shaper();
		ui.set_stylesheet(settings.stylesheet.clone());
		let view = View {
			width: (width * SCALE) as u32,
			height: (HEIGHT * SCALE) as u32,
			scale: SCALE,
			left: 20.0,
			top: TOP + 10.0,
			bottom: BOTTOM + 10.0,
			scroll: 0.0,
			theme: Theme::Light,
			horizontal: &horizontal,
			selection: None,
			revision: 0,
			right: 0.0,
			hovered_link: None,
			held_overflow: None,
		};
		let overlay = draw_controls(
			&mut ui,
			&crate::app::widgets::Drawn::new(
				&InteractionState::default(),
				None,
			),
			&crate::app::settings_panel::Model::default(),
			(width, HEIGHT),
			None,
			false,
			false,
		);
		let target = renderer.offscreen(view.width, view.height);
		let submission = renderer.render(
			&Default::default(),
			&view,
			&overlay,
			&target.create_view(&Default::default()),
		)?;
		renderer.wait(Some(submission))?;
		let output = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
			.join("artifacts")
			.join(format!("icon-centre-{width}.png"));
		std::fs::create_dir_all(output.parent().unwrap())?;
		renderer.save_png(&target, &output)?;
		let image = image::open(output)?.to_rgba8();
		let button = controls::toolbar_controls(width, false, Lang::En)
			.into_iter()
			.find(|button| {
				button.action == Command::Chrome(ChromeCommand::Settings)
			})
			.unwrap();
		let centre = [
			(button.rect.x + button.rect.w / 2.0) * SCALE,
			(button.rect.y + button.rect.h / 2.0) * SCALE,
		];
		let left = centre[0] - 10.0 * SCALE;
		let top = centre[1] - 10.0 * SCALE;
		let (x, y) = coverage_centroid(&image, left, top, 20.0 * SCALE);
		let offset = [x - f64::from(centre[0]), y - f64::from(centre[1])];
		assert!(
			offset[0].abs() < 0.25 && offset[1].abs() < 0.25,
			"the icon is off centre at {width}: {:+.3}, {:+.3} px",
			offset[0],
			offset[1]
		);
	}
	Ok(())
}

/// The coverage centroid of whatever is drawn inside a square region, in
/// device pixels. The button fill is sampled at the region's corner.
fn coverage_centroid(
	image: &image::RgbaImage,
	x: f32,
	y: f32,
	side: f32,
) -> (f64, f64) {
	let (x0, y0) = (x.floor() as u32, y.floor() as u32);
	let (x1, y1) = ((x + side).ceil() as u32, (y + side).ceil() as u32);
	let fill = image.get_pixel(x0 + 1, y0 + 1).0;
	let (mut weight, mut sx, mut sy) = (0.0, 0.0, 0.0);
	for py in y0..y1 {
		for px in x0..x1 {
			let pixel = image.get_pixel(px, py).0;
			let delta: f64 =
				(0..3).map(|i| f64::from(pixel[i].abs_diff(fill[i]))).sum();
			if delta > 8.0 {
				weight += delta;
				sx += delta * (f64::from(px) + 0.5);
				sy += delta * (f64::from(py) + 0.5);
			}
		}
	}
	(sx / weight, sy / weight)
}

#[test]
fn a_whole_document_png_export_stitches_its_tiles() -> Result<()> {
	let settings = crate::settings::ExportSettings {
		format: crate::settings::ExportFormat::Png,
		scale: 1.0,
		..Default::default()
	};
	let geometry = crate::export::geometry(&settings)?;
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	renderer.set_ui_origin((0.0, 48.0));
	let mut sheet = markview_layout::style::Stylesheet::bundled_print();
	// The band crosses a tile boundary and the top text margin.
	std::sync::Arc::make_mut(&mut sheet).page.header.rule_width = Some(810.0);
	std::sync::Arc::make_mut(&mut sheet).page.header.rule_color =
		Some(markview_layout::style::Color(0x244C80FF));
	std::sync::Arc::make_mut(&mut sheet).page.footer.rule_width = Some(810.0);
	std::sync::Arc::make_mut(&mut sheet).page.footer.rule_color =
		Some(markview_layout::style::Color(0xCC3322FF));
	renderer.set_stylesheet(sheet.clone());
	let document = markview_commonmark::parse(
		"# Exporting\n\nA paragraph with 中文 and **bold** text.\n\n- one\n- two\n\n"
			.repeat(30),
	);
	let options = crate::layout::LayoutOptions {
		width: geometry.text_px().0,
		stylesheet: sheet.clone(),
		fonts: crate::test_support::fonts(),
		..Default::default()
	};
	let snapshot = LayoutEngine::new().layout(&document, &options);
	assert!(
		snapshot.height > 1024.0,
		"the document must need several tiles"
	);
	// A small texture limit forces the strip plan the export uses; it must
	// still clear the page's own width.
	let plan =
		crate::export::plan(&geometry, snapshot.height, settings.scale, 1024)?;
	assert!(plan.tiles.len() > 1, "{plan:?}");
	let stylesheet = std::sync::Arc::new(sheet);
	let mut rgba =
		vec![0; plan.width_px as usize * plan.height_px as usize * 4];
	for tile in plan.tiles.iter().copied() {
		crate::export::draw_tile(
			&mut renderer,
			&snapshot,
			&plan,
			&stylesheet,
			tile,
			settings.scale,
			geometry.margin_pt[3] / markview_layout::paginate::PT_PER_PX,
			Theme::Light,
			&mut rgba,
		)?;
	}
	let output = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
		.join("artifacts/export-whole.png");
	std::fs::create_dir_all(output.parent().unwrap())?;
	crate::export::write_png(&output, &rgba, plan.width_px, plan.height_px)?;
	let image = image::open(&output)?.to_rgba8();
	assert_eq!(image.dimensions(), (plan.width_px, plan.height_px));
	for y in [0, 1023, 1024, 1079] {
		assert_eq!(image.get_pixel(0, y).0, [36, 76, 128, 255]);
		assert_eq!(image.get_pixel(plan.width_px - 1, y).0, [36, 76, 128, 255]);
	}
	for y in [1080, plan.height_px - 1081] {
		assert_eq!(image.get_pixel(0, y).0, [255, 255, 255, 255]);
	}
	for y in plan.height_px - 1080..plan.height_px {
		assert_eq!(image.get_pixel(0, y).0, [204, 51, 34, 255]);
		assert_eq!(image.get_pixel(plan.width_px - 1, y).0, [204, 51, 34, 255]);
	}
	Ok(())
}

#[test]
fn export_panel_frames() -> Result<()> {
	use super::export::draw_export;
	let (width, height) = (1000.0_f32, 700.0_f32);
	let directory =
		std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("artifacts");
	std::fs::create_dir_all(&directory)?;
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	for (settings, dark, name) in [
		(
			crate::settings::ExportSettings::default(),
			false,
			"export-panel.png",
		),
		(
			crate::settings::ExportSettings {
				format: crate::settings::ExportFormat::Png,
				paragraph_indent: 2.0,
				..Default::default()
			},
			true,
			"export-panel-png.png",
		),
	] {
		let theme = if dark { Theme::Dark } else { Theme::Light };
		let sheet = markview_layout::style::Stylesheet::bundled(dark);
		renderer.set_stylesheet(sheet.clone());
		let document = markview_commonmark::parse(
			"# Exporting\n\nA paragraph behind the panel.\n\n- one\n- two\n",
		);
		let snapshot = LayoutEngine::new().layout(
			&document,
			&crate::layout::LayoutOptions {
				width: 600.0,
				stylesheet: sheet,
				fonts: crate::test_support::fonts(),
				..Default::default()
			},
		);
		let mut ui = crate::test_support::shaper();
		ui.set_stylesheet(markview_layout::style::Stylesheet::bundled(dark));
		let mut overlay = vec![
			Draw::Rect(
				Rect {
					x: 0.0,
					y: 0.0,
					w: width,
					h: TOP,
				},
				Paint::Background,
			),
			Draw::Rect(
				Rect {
					x: 0.0,
					y: TOP - 1.0,
					w: width,
					h: 1.0,
				},
				Paint::Border,
			),
		];
		let export_interaction = InteractionState {
			widgets: markview_ui_core::Interaction {
				focus_visible: true,
				focus: Some(
					Command::Export(ExportCommand::ExportRun).widget_id(),
				),
				..Default::default()
			},
			panel: PanelPage::Export,
			..Default::default()
		};
		overlay.extend(draw_export(
			&mut ui,
			&settings,
			&crate::app::widgets::Drawn::new(&export_interaction, None),
			"document.md",
			false,
			(width, height),
			Lang::En,
		));
		let view = View {
			selection: None,
			revision: 0,
			width: width as u32,
			height: height as u32,
			scale: 1.0,
			scroll: 0.0,
			left: 200.0,
			top: TOP + 10.0,
			bottom: 10.0,
			theme,
			horizontal: &HashMap::new(),
			right: 0.0,
			hovered_link: None,
			held_overflow: None,
		};
		let target = renderer.offscreen(width as u32, height as u32);
		let submission = renderer.render(
			&snapshot,
			&view,
			&overlay,
			&target.create_view(&Default::default()),
		)?;
		renderer.wait(Some(submission))?;
		renderer.save_png(&target, &directory.join(name))?;
	}
	Ok(())
}

/// Previewing the document must visibly recede every settings page, not only
/// the Generic one, while the header stays as it was.
#[test]
fn previewing_recedes_the_styles_and_fonts_pages() {
	use crate::app::{tab_metrics::TabMetrics, tab_strip::TabStrip};
	let mut ui = crate::test_support::shaper();
	let (width, height) = (820.0, 600.0);
	let settings = ReaderSettings::default();
	let export = ExportSettings::default();
	let font_config = crate::test_support::fonts();
	let entries: Vec<crate::stylesheet::Entry> = Vec::new();
	let catalog = font_samples();
	let shown: Vec<usize> = (0..catalog.len()).collect();
	let jobs = std::collections::HashMap::new();
	let tabs: Vec<ReaderTab> = Vec::new();
	let strip = TabStrip::default();
	let metrics = TabMetrics::default();
	let session = ReaderSession::default();
	for page in ["styles", "fonts"] {
		for state in
			["ready", "loading", "refreshing", "failed", "cached-failure"]
		{
			let mut load = crate::app::settings_load::Load::default();
			load.cached = matches!(state, "refreshing" | "cached-failure");
			load.displayed = load.cached;
			load.status = if state.contains("fail") {
				crate::app::settings_load::Status::Failed("scan failed".into())
			} else {
				crate::app::settings_load::Status::Loading
			};
			let mut normal_feedback: Vec<f32> = Vec::new();
			for preview in [false, true] {
				let interaction = InteractionState {
					panel: PanelPage::Settings(if page == "styles" {
						PanelTab::Styles
					} else {
						PanelTab::Fonts
					}),
					..Default::default()
				};
				let mut settings_page =
					crate::app::settings_panel::Model::new(settings.clone());
				settings_page.settings_preview = preview;
				let status = crate::app::status::Status::default();
				let mut chrome = Chrome {
					frame: FrameView::new(
						crate::app::frame::Layout::new(
							crate::settings::WindowBorder::Macos,
							true,
							width,
							height,
							false,
							false,
						),
						(width, height),
						None,
						None,
						None,
					),
					session: SessionView::new(
						&session,
						&tabs,
						0,
						&strip,
						&metrics.widths,
						metrics.labels(),
						None,
						None,
					),
					settings: SettingsView::new(
						&settings_page,
						false,
						&font_config,
						&export,
						&entries,
						interaction.panels.styles_scroll().offset(),
						(state != "ready").then_some(&load),
						crate::app::font_panel::View {
							choices: std::borrow::Cow::Owned({
								let mut c =
									crate::app::font_panel::Choices::default();
								c.refresh(&crate::test_support::fonts());
								c
							}),
							catalog: &catalog,
							shown: shown.clone(),
							jobs: &jobs,
							scroll: 0.0,
							note: None,
							status_filter: None,
							choosers: false,
						},
						false,
					),
					status: StatusView::new(&status, None, None),
					interaction: crate::app::widgets::Drawn::new(
						&interaction,
						None,
					),
					ui: &mut ui,
					input_draws: Vec::new(),
				};
				let overlay = chrome.overlay();
				let panel = components::panel_rect(width, height);
				let header: Vec<_> = overlay
					.iter()
					.filter_map(|draw| match draw {
						Draw::Glyph(glyph)
							if glyph.y >= panel.y
								&& glyph.y < panel.y + 80. =>
						{
							Some(chrome.ui.stylesheet.paint(glyph.paint)[3])
						}
						_ => None,
					})
					.collect();
				assert!(!header.is_empty());
				assert!(
					header.iter().all(|alpha| *alpha == 1.),
					"{page} {state}: header must remain legible"
				);
				let mut feedback = Vec::new();
				chrome.draw_resource_feedback(&mut feedback);
				let alphas: Vec<_> = feedback
					.iter()
					.filter_map(|draw| match draw {
						Draw::Rect(_, paint) => {
							Some(chrome.ui.stylesheet.paint(*paint)[3])
						}
						Draw::Glyph(glyph) => {
							Some(chrome.ui.stylesheet.paint(glyph.paint)[3])
						}
						_ => None,
					})
					.collect();
				assert_eq!(alphas.is_empty(), state == "ready");
				if preview {
					let actual: Vec<_> = alphas
						.iter()
						.map(|alpha| (alpha * 255.).round() as u8)
						.collect();
					let expected: Vec<_> = normal_feedback
						.iter()
						.map(|alpha| {
							(alpha * components::PREVIEW_OPACITY * 255.).round()
								as u8
						})
						.collect();
					assert_eq!(
						actual, expected,
						"{page} {state}: every feedback draw must fade with the page"
					);
				} else {
					normal_feedback = alphas;
				}

				// Fading resolves each paint to a color, so a translucent draw is
				// what tells the two states apart.
				let translucent = overlay
					.iter()
					.filter(|draw| {
						let paint = match draw {
							Draw::Rect(_, paint)
							| Draw::Icon { paint, .. }
							| Draw::Polygon { paint, .. }
							| Draw::Math { paint, .. } => paint,
							Draw::Glyph(glyph) => &glyph.paint,
							_ => return false,
						};
						matches!(paint, crate::layout::Paint::Color(color)
						if color.0 & 255 < 255)
					})
					.count();
				assert_eq!(
					translucent > 0,
					preview,
					"{page}: preview fading is wrong ({translucent} faded draws)"
				);
			}
		}
	}
}

/// An option list open on a chooser row is drawn over the Fonts page, which
/// carries its rows outside any form: the list is what the page itself never
/// draws, so the frame has to.
#[test]
fn the_fonts_page_draws_its_open_option_list() {
	use crate::app::{tab_metrics::TabMetrics, tab_strip::TabStrip};
	use crate::state::DropdownId;
	use crate::state::{Command as StateCommand, PanelPage, PanelTab};
	let mut ui = crate::test_support::shaper();
	let (width, height) = (820.0, 600.0);
	let settings = ReaderSettings::default();
	let export = ExportSettings::default();
	let font_config = crate::test_support::fonts();
	let entries: Vec<crate::stylesheet::Entry> = Vec::new();
	let strip = TabStrip::default();
	let metrics = TabMetrics::default();
	let session = ReaderSession::default();
	let jobs = std::collections::HashMap::new();
	let mut interaction = InteractionState::default();
	interaction.show_panel(PanelPage::Settings(PanelTab::Fonts));
	interaction
		.overlays
		.dropdown
		.send(crate::app::dropdown::Message::Open {
			id: DropdownId::Font(crate::settings::FontRole::Serif),
			highlight: 0,
		});
	let chrome_tabs: Vec<ReaderTab> = Vec::new();
	let settings_page =
		crate::app::settings_panel::Model::new(settings.clone());
	let status = crate::app::status::Status::default();
	let mut chrome = Chrome {
		frame: FrameView::new(
			crate::app::frame::Layout::new(
				crate::settings::WindowBorder::Macos,
				true,
				width,
				height,
				false,
				false,
			),
			(width, height),
			None,
			None,
			None,
		),
		session: SessionView::new(
			&session,
			&chrome_tabs,
			0,
			&strip,
			&metrics.widths,
			metrics.labels(),
			None,
			None,
		),
		settings: SettingsView::new(
			&settings_page,
			false,
			&font_config,
			&export,
			&entries,
			interaction.panels.styles_scroll().offset(),
			None,
			crate::app::font_panel::View {
				choices: std::borrow::Cow::Owned({
					let mut c = crate::app::font_panel::Choices::default();
					c.refresh(&crate::test_support::fonts());
					c
				}),
				catalog: &[],
				shown: Vec::new(),
				jobs: &jobs,
				scroll: 0.0,
				note: None,
				status_filter: None,
				choosers: true,
			},
			false,
		),
		status: StatusView::new(&status, None, None),
		interaction: crate::app::widgets::Drawn::new(&interaction, None),
		ui: &mut ui,
		input_draws: Vec::new(),
	};
	let overlay = chrome.overlay();
	// The list's own background is painted where it is measured, and it holds
	// the option the reader can commit.
	let mut open = interaction
		.overlays
		.dropdown
		.current()
		.copied()
		.expect("the list is open");
	let menu = chrome
		.dropdown_menu(&mut open)
		.expect("the chooser anchors its list");
	assert!(
		overlay.iter().any(|draw| matches!(draw,
			Draw::Rect(rect, _)
				if rect.x == menu.rect.x
					&& rect.y == menu.rect.y
					&& rect.w == menu.rect.w
					&& rect.h == menu.rect.h
		)),
		"the open list is painted where it is measured"
	);
	assert!(menu.chosen().is_some());
	assert!(matches!(
		menu.chosen(),
		Some(StateCommand::Settings(SettingsCommand::FontFamily(
			crate::settings::FontRole::Serif,
			_
		)))
	));
}

/// Dismissing any page restores toolbar input and removes its controls.
#[test]
fn dismissed_pages_stop_drawing_and_answering_pointers() {
	use crate::app::{tab_metrics::TabMetrics, tab_strip::TabStrip};
	let mut ui = crate::test_support::shaper();
	let (width, height) = (820.0, 600.0);
	let settings = ReaderSettings::default();
	let export = ExportSettings::default();
	let font_config = crate::test_support::fonts();
	let entries: Vec<crate::stylesheet::Entry> = Vec::new();
	let tabs = vec![ReaderTab::new("a.md".into())];
	let strip = TabStrip::default();
	let metrics = TabMetrics::default();
	let session = ReaderSession::default();
	let shown: Vec<usize> = Vec::new();
	let jobs = std::collections::HashMap::new();
	for page in ["styles", "fonts", "export"] {
		let mut interaction = InteractionState::default();
		interaction.show_panel(match page {
			"styles" => PanelPage::Settings(PanelTab::Styles),
			"fonts" => PanelPage::Settings(PanelTab::Fonts),
			_ => PanelPage::Export,
		});
		interaction.show_panel(PanelPage::Closed);
		let settings_page =
			crate::app::settings_panel::Model::new(settings.clone());
		let status = crate::app::status::Status::default();
		let mut chrome = Chrome {
			frame: FrameView::new(
				crate::app::frame::Layout::new(
					crate::settings::WindowBorder::Macos,
					true,
					width,
					height,
					false,
					false,
				),
				(width, height),
				None,
				None,
				None,
			),
			session: SessionView::new(
				&session,
				&tabs,
				0,
				&strip,
				&metrics.widths,
				metrics.labels(),
				None,
				None,
			),
			settings: SettingsView::new(
				&settings_page,
				false,
				&font_config,
				&export,
				&entries,
				interaction.panels.styles_scroll().offset(),
				None,
				crate::app::font_panel::View {
					choices: std::borrow::Cow::Owned({
						let mut c = crate::app::font_panel::Choices::default();
						c.refresh(&crate::test_support::fonts());
						c
					}),
					catalog: &[],
					shown: shown.clone(),
					jobs: &jobs,
					scroll: 0.0,
					note: None,
					status_filter: None,
					choosers: false,
				},
				false,
			),
			status: StatusView::new(&status, None, None),
			interaction: crate::app::widgets::Drawn::new(&interaction, None),
			ui: &mut ui,
			input_draws: Vec::new(),
		};
		let buttons = chrome.buttons();
		assert!(
			!buttons.iter().any(|b| matches!(
				b.action,
				Command::Settings(SettingsCommand::StylesFolder)
					| Command::Fonts(
						crate::app::font_panel::Command::OpenFolder
					)
					| Command::Fonts(
						crate::app::font_panel::Command::DownloadMissing
					)
					| Command::Export(ExportCommand::ExportRun)
			)),
			"{page} stayed active without the panel"
		);
		// The toolbar answers instead, so the document is never stranded.
		assert!(
			buttons
				.iter()
				.any(|b| b.action == Command::Document(DocumentCommand::Open)),
			"{page}: no toolbar"
		);
	}
}

/// A few families for the Fonts page, one in each state.
fn font_samples() -> Vec<crate::fonts::Family> {
	use markview_layout::style::{FontFamily, FontFile, FontSource};
	let family = |id: &str, name: &str, license: &str| FontFamily {
		id: id.into(),
		lookfor: vec![name.into()],
		description: Some(format!("{name}, a sample family")),
		license: Some(license.into()),
		license_url: None,
		homepage: None,
		source: vec![FontSource {
			name: Some("GitHub release".into()),
			files: vec![FontFile::Url("https://example.invalid/a.otf".into())],
			archives: Vec::new(),
		}],
	};
	vec![
		crate::fonts::Family {
			family: family("noto-serif", "Noto Serif", "OFL-1.1"),
			owners: vec!["builtin".into()],
			state: crate::fonts::State::Downloaded,
			files: vec!["NotoSerif-Regular-0123456789abcdef.ttf".into()],
			bytes: 616_196,
		},
		crate::fonts::Family {
			family: family("noto-sans-cjk-sc", "Noto Sans SC", "OFL-1.1"),
			owners: vec!["builtin".into()],
			state: crate::fonts::State::Missing,
			files: Vec::new(),
			bytes: 0,
		},
		crate::fonts::Family {
			family: family("paper-serif", "Paper Serif", "MIT"),
			owners: vec!["paper".into(), "dark".into()],
			state: crate::fonts::State::Provided,
			files: Vec::new(),
			bytes: 0,
		},
		// Enough families past the fold that the scrolled frames scroll.
		crate::fonts::Family {
			family: family("noto-sans-mono", "Noto Sans Mono", "OFL-1.1"),
			owners: vec!["builtin".into()],
			state: crate::fonts::State::Downloaded,
			files: vec!["NotoSansMono-Regular.ttf".into()],
			bytes: 421_888,
		},
		crate::fonts::Family {
			family: family("source-serif", "Source Serif", "OFL-1.1"),
			owners: vec!["paper".into()],
			state: crate::fonts::State::Missing,
			files: Vec::new(),
			bytes: 0,
		},
		crate::fonts::Family {
			family: family("lora", "Lora", "OFL-1.1"),
			owners: vec!["celadon".into()],
			state: crate::fonts::State::Missing,
			files: Vec::new(),
			bytes: 0,
		},
		crate::fonts::Family {
			family: family("inter", "Inter", "OFL-1.1"),
			owners: vec!["blueprint".into()],
			state: crate::fonts::State::Provided,
			files: Vec::new(),
			bytes: 0,
		},
	]
}

#[test]
fn redesigned_chrome_frames() -> Result<()> {
	use crate::app::{tab_metrics::TabMetrics, tab_strip::TabStrip};
	let output =
		PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("artifacts/ui-redesign");
	std::fs::create_dir_all(&output)?;
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	let fonts = crate::test_support::fonts();
	let document = markview_commonmark::parse(
		"# Reading, without distractions\n\nA native home for **Markdown**, 中文 and $x^2$.\n\n## A clear view\n\n- Publication-quality typography\n- Fast, lightweight reading\n\n```rust\nlet reader = Markview::open(\"notes.md\");\n```\n",
	);
	let tabs = vec![
		ReaderTab::new("Typography 排版.md".into()),
		ReaderTab::new("A very long document filename for clipping.md".into()),
	];
	let strip = TabStrip::default();
	for dark in [false, true] {
		let sheet = markview_layout::style::Stylesheet::bundled(dark);
		let settings = ReaderSettings {
			stylesheet: sheet.clone(),
			theme: if dark { Theme::Dark } else { Theme::Light },
			..Default::default()
		};
		let mut ui = crate::test_support::shaper();
		ui.set_stylesheet(sheet.clone());
		renderer.set_stylesheet(sheet);
		let labels = strip_labels(&tabs);
		let mut metrics = TabMetrics::default();
		metrics.sync(&mut ui, &labels);
		let mut entries = crate::stylesheet::catalog(None, None);
		// A catalogue past the fold, so the scrolled styles frame scrolls.
		for (id, name) in [("journal", "Journal"), ("contrast", "Contrast")] {
			entries.push(crate::stylesheet::Entry {
				id: id.into(),
				name: name.into(),
				source: format!("/example/styles/{id}.mvss.toml"),
				error: None,
				font_families: Vec::new(),
			});
		}
		for (width, height) in [(500.0, 300.0), (820.0, 600.0), (1200.0, 800.0)]
		{
			let snapshot = LayoutEngine::new().layout(
				&document,
				&settings.layout_options(width, false, &fonts),
			);
			let session = ReaderSession {
				path: Some("Typography 排版.md".into()),
				display: crate::state::DisplayState {
					snapshot,
					..Default::default()
				},
				document: Some(crate::loaded::LoadedDocument::markdown(
					std::sync::Arc::new(document.clone()),
				)),
				..Default::default()
			};
			for scale in [1.0, 1.25, 2.0] {
				for page in [
					"reader",
					"preview",
					"settings",
					"export",
					"styles-loading",
					"styles-loading-preview",
					"styles-failed-preview",
					"fonts-loading-preview",
					"fonts-failed-preview",
					"styles-refreshing",
					"styles-failed",
					"fonts-loading",
					"fonts-refreshing",
					"fonts-failed",
					"fonts-load-failed",
					"styles-load-failed",
					"export-styles-loading",
					"styles",
					"styles-system",
					"styles-scrolled",
					"fonts",
					"fonts-empty",
					"fonts-scrolled",
					"fonts-preview",
					"fonts-choosers",
					"fonts-menu",
					"empty",
					"error",
					"loading",
					"notice",
					"confirmation",
					"window-macos",
					"window-windows",
					"window-breeze",
					"window-breeze-maximized",
					"window-breeze-maximize-hover",
					"window-toolbar-hover",
					"window-tab-hover",
					"window-maximized",
					"window-fullscreen",
					"window-inactive",
				] {
					// Full DPI coverage for the forms; one scale suffices for the other states.
					if scale != 1.25
						&& !matches!(page, "settings" | "export")
						&& !page.starts_with("window-")
					{
						continue;
					}
					let mut interaction = InteractionState {
						widgets: markview_ui_core::Interaction {
							focus_visible: true,
							focus: Some(
								(if page == "export" {
									Command::Export(ExportCommand::ExportRun)
								} else {
									Command::Settings(SettingsCommand::Larger)
								})
								.widget_id(),
							),
							..Default::default()
						},
						panel: match page {
							"settings" | "preview" => {
								PanelPage::Settings(PanelTab::Generic)
							}
							"export" => PanelPage::Export,
							"export-styles-loading" => PanelPage::ExportStyles,
							"styles"
							| "styles-system"
							| "styles-scrolled"
							| "styles-loading"
							| "styles-refreshing"
							| "styles-failed"
							| "styles-load-failed"
							| "styles-loading-preview"
							| "styles-failed-preview" => PanelPage::Settings(PanelTab::Styles),
							"fonts-loading-preview"
							| "fonts-failed-preview"
							| "fonts-load-failed"
							| "fonts-loading"
							| "fonts-refreshing"
							| "fonts-failed"
							| "fonts"
							| "fonts-empty"
							| "fonts-scrolled"
							| "fonts-preview"
							| "fonts-choosers"
							| "fonts-menu" => PanelPage::Settings(PanelTab::Fonts),
							_ => PanelPage::Closed,
						},
						..Default::default()
					};
					// A page below the fold, to capture the clip and bar.
					if page == "styles-scrolled" {
						*interaction.panels.styles_scroll_mut() =
							f32::MAX.into();
					}
					let mut settings_page =
						crate::app::settings_panel::Model::new(
							settings.clone(),
						);
					settings_page.settings_preview = matches!(
						page,
						"preview"
							| "fonts-preview"
							| "styles-loading-preview"
							| "styles-failed-preview"
							| "fonts-loading-preview"
							| "fonts-failed-preview"
					);
					if page == "confirmation" {
						interaction.overlays.modal.send(Message::Open(
							Modal::OpenLocal {
								path: "/tmp/example.desktop".into(),
								dir: "/tmp".into(),
								document_dir: None,
							},
						));
						interaction.widgets.focus = Some(
							Command::Chrome(ChromeCommand::ModalOpenFolder)
								.widget_id(),
						);
					}
					// A chooser's option list open on the Fonts page, on its
					// second option so the frame shows a moving highlight.
					if page == "fonts-menu" {
						interaction.overlays.dropdown.send(
							crate::app::dropdown::Message::Open {
								id: crate::state::DropdownId::Font(
									crate::settings::FontRole::SansSerif,
								),
								highlight: 1,
							},
						);
					}
					let empty = ReaderSession {
						path: (page != "empty").then(|| "Missing.md".into()),
						layout_pending: page == "loading",
						load_error: (page == "error")
							.then(|| "File not found".into()),
						..Default::default()
					};
					let session =
						if matches!(page, "empty" | "error" | "loading") {
							&empty
						} else {
							&session
						};
					let export = ExportSettings {
						format: crate::settings::ExportFormat::Png,
						..Default::default()
					};
					if page == "settings" {
						let form = controls::form(
							&mut ui, &settings, 0.0, width, height,
						);
						*settings_page.settings_scroll_mut() = form
							.reveal(
								Command::Settings(SettingsCommand::Larger)
									.widget_id(),
							)
							.into();
					}
					let catalog = font_samples();
					let shown: Vec<usize> = if page == "fonts-empty" {
						vec![]
					} else {
						(0..catalog.len()).collect()
					};
					let mut settings = settings.clone();
					if matches!(page, "styles" | "styles-scrolled") {
						settings.style =
							Some(vec!["journal".into(), "light".into()]);
					}
					let mut jobs = std::collections::HashMap::new();
					if matches!(page, "fonts" | "fonts-preview") {
						jobs.insert(
							"noto-sans-cjk-sc".to_string(),
							crate::fonts::Progress {
								id: "noto-sans-cjk-sc".into(),
								phase: crate::fonts::Phase::Downloading,
								files_done: 1,
								files_total: 2,
								bytes_done: 8 * 1024 * 1024,
								files_progress: 1.5,
								current: Some("NotoSansCJKsc-Bold.otf".into()),
								note: Some("jsDelivr".into()),
							},
						);
					}
					let state = page.strip_suffix("-preview").unwrap_or(page);
					let mut load = crate::app::settings_load::Load::default();
					let pending = state.ends_with("-loading")
						|| state.ends_with("-refreshing")
						|| state.ends_with("-failed");
					load.cached = !state.ends_with("-loading")
						&& !state.ends_with("-load-failed");
					load.displayed = load.cached;
					load.status = if state.ends_with("-failed") {
						crate::app::settings_load::Status::Failed(
							"Resource scan failed".into(),
						)
					} else {
						crate::app::settings_load::Status::Loading
					};
					let mut frame = crate::app::frame::Layout::new(
						if page.starts_with("window-breeze") {
							crate::settings::WindowBorder::Breeze
						} else if page.starts_with("window-")
							&& page != "window-macos"
						{
							crate::settings::WindowBorder::Windows
						} else {
							crate::settings::WindowBorder::Macos
						},
						!page.starts_with("window-"),
						width,
						height,
						page == "window-fullscreen",
						page.ends_with("-maximized"),
					);
					frame.focused = page != "window-inactive";
					if page == "window-breeze-maximize-hover" {
						frame.hover = Some(crate::app::frame::Caption::Expand);
					}
					if page == "window-toolbar-hover" {
						interaction.pointer.move_to((
							frame.toolbar_x + frame.toolbar_button_size / 2.0,
							TOP / 2.0,
						));
					} else if page == "window-tab-hover" {
						let layout = crate::app::tab_strip::TabLayout::new(
							frame.tabs,
							&metrics.widths,
							0.0,
						);
						let tab = layout.rects[1];
						interaction
							.pointer
							.move_to((tab.x + tab.w / 2.0, TOP / 2.0));
					}
					frame = frame.with_tab_end(
						metrics.end(frame.tabs, strip.scroll.offset()),
					);
					let input_draws = if page == "empty" {
						let buttons = empty::buttons(
							&mut ui,
							empty::View {
								rect: Rect {
									x: 0.0,
									y: TOP,
									w: width,
									h: height - TOP - BOTTOM,
								},
								phone: width < 600.0,
								browser: None,
							},
							settings.lang(),
						);
						buttons
							.iter()
							.find(|b| {
								b.action
									== Command::Chrome(
										ChromeCommand::FocusInput(
											crate::state::TextField::Url,
										),
									)
							})
							.map_or_else(Vec::new, |button| {
								markview_layout::text_input::TextInput::default(
								)
								.draw(
									&mut ui,
									button.rect,
									false,
									false,
									settings.lang().empty_url_placeholder(),
								)
							})
					} else {
						Vec::new()
					};
					let mut status = crate::app::status::Status::default();
					status.set("File not found", page == "error", 0);
					let mut chrome = Chrome {
						frame: FrameView::new(
							frame,
							(width, height),
							None,
							(page == "notice").then_some(37),
							None,
						),
						session: SessionView::new(
							session,
							&tabs,
							if page == "empty" { usize::MAX } else { 0 },
							&strip,
							&metrics.widths,
							metrics.labels(),
							None,
							None,
						),
						settings: SettingsView::new(
							&settings_page,
							false,
							&fonts,
							&export,
							&entries,
							interaction.panels.styles_scroll().offset(),
							pending.then_some(&load),
							crate::app::font_panel::View {
								choices: std::borrow::Cow::Owned({
									let mut c =
										crate::app::font_panel::Choices::default();
									c.refresh(&crate::test_support::fonts());
									c
								}),
								catalog: &catalog,
								shown,
								jobs: &jobs,
								scroll: if page == "fonts-scrolled" {
									f32::MAX
								} else {
									0.0
								},
								note: None,
								status_filter: (page == "fonts-empty")
									.then_some(crate::fonts::State::Downloaded),
								choosers: matches!(
									page,
									"fonts-choosers" | "fonts-menu"
								),
							},
							false,
						),
						status: StatusView::new(&status, None, None),
						interaction: crate::app::widgets::Drawn::new(
							&interaction,
							None,
						),
						ui: &mut ui,
						input_draws,
					};
					let overlay = chrome.overlay();
					// The toolbar's own icon buttons stay visible behind every
					// page, so the count follows the toolbar rather than a
					// number that has to be edited whenever one is added.
					let expected =
						controls::toolbar_controls(width, false, Lang::En)
							.iter()
							.filter(|button| {
								button.icon.is_some()
									&& button.action
										!= Command::Document(
											DocumentCommand::NewPage,
										)
							})
							.count();
					assert_eq!(
						overlay
							.iter()
							.filter(|draw| matches!(draw,
                        Draw::Icon { x, y, size, .. } if *y + *size / 2.0 == TOP / 2.0 && *x >= frame.toolbar_x && *x < frame.toolbar_x + expected as f32 * (frame.toolbar_button_size + super::super::frame::CONTROL_GAP)))
							.count(),
						expected,
						"toolbar must stay visible on {page}"
					);
					let horizontal = HashMap::new();
					let view = View {
						width: (width * scale) as u32,
						height: (height * scale) as u32,
						scale,
						left: 24.0,
						top: content_top(page == "notice") + 16.0,
						bottom: BOTTOM + 10.0,
						scroll: 0.0,
						theme: settings.theme,
						horizontal: &horizontal,
						selection: None,
						revision: 1,
						right: 0.0,
						hovered_link: None,
						held_overflow: None,
					};
					let target = renderer.offscreen(view.width, view.height);
					let submission = renderer.render(
						&session.display.snapshot,
						&view,
						&overlay,
						&target.create_view(&Default::default()),
					)?;
					renderer.wait(Some(submission))?;
					renderer.save_png(
						&target,
						&output.join(format!(
							"{page}-{}-{width}-{scale}.png",
							if dark { "dark" } else { "light" }
						)),
					)?;
				}
			}
		}
	}
	Ok(())
}

#[test]
fn folder_refresh_button_rotates_in_place_and_returns_each_turn() -> Result<()>
{
	use crate::app::{
		chrome::folder::{self, Pane},
		folder::{Browser, Tree},
	};
	use std::time::{Duration, Instant};
	let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
		.join("artifacts/folder-refresh-spin");
	std::fs::create_dir_all(&directory)?;
	let dir = crate::test_support::TestDir::new();
	std::fs::write(dir.path().join("Note.md"), "# Note").unwrap();
	let mut browser = Browser::default();
	browser.tree = Some(Tree::read(dir.path().into())?);
	let sheet = markview_layout::style::Stylesheet::bundled(false);
	let mut ui = crate::test_support::shaper();
	ui.set_stylesheet(sheet.clone());
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	renderer.set_stylesheet(sheet);
	let drawer = folder::rect(1200.0, 400.0, 0.0, 0.0, 280.0);
	let start = Instant::now();
	browser.start_refresh_spin_for_test(start, 1);
	let interaction = InteractionState {
		pointer: crate::app::pointer::State::at((-1.0, -1.0)),
		..Default::default()
	};
	let horizontal = HashMap::new();
	let view = View {
		width: drawer.w as u32,
		height: drawer.h as u32,
		scale: 1.0,
		left: 0.0,
		top: 0.0,
		bottom: 0.0,
		scroll: 0.0,
		theme: Theme::Light,
		horizontal: &horizontal,
		selection: None,
		revision: 0,
		right: 0.0,
		hovered_link: None,
		held_overflow: None,
	};
	let mut frames = Vec::new();
	for (name, millis) in [
		("start", 0u64),
		("phase-150", 150),
		("phase-300", 300),
		("phase-450", 450),
		("turn-end", 600),
	] {
		let now = start + Duration::from_millis(millis);
		let draws = folder::draw(
			&mut ui,
			&browser,
			None,
			&crate::app::widgets::Drawn::new(&interaction, None),
			Pane {
				body: drawer,
				surface: drawer,
				bar_opacity: 1.0,
			},
			Lang::En,
			now,
		);
		let refresh = folder::buttons(&browser, drawer, Lang::En, now)
			.into_iter()
			.find(|button| {
				button.action == Command::Chrome(ChromeCommand::FolderRefresh)
			})
			.unwrap()
			.rect;
		let center = (refresh.x + refresh.w / 2.0, refresh.y + refresh.h / 2.0);
		let icons: Vec<_> = draws
			.iter()
			.filter_map(|draw| match draw {
				Draw::Icon {
					x,
					y,
					size,
					rotation,
					..
				} => Some((*x, *y, *size, *rotation)),
				_ => None,
			})
			.collect();
		let rotated: Vec<_> = icons
			.iter()
			.filter(|(_, _, _, rotation)| *rotation != 0.0)
			.collect();
		let expected = browser.refresh_angle(now);
		if expected == 0.0 {
			assert!(rotated.is_empty(), "{name}: no icon should rotate");
		} else {
			assert_eq!(rotated.len(), 1, "{name}: only refresh rotates");
			let (x, y, size, rotation) = *rotated[0];
			assert_eq!(rotation, expected);
			assert_eq!(x + size / 2.0, center.0);
			assert_eq!(y + size / 2.0, center.1);
		}
		let image = crate::test_support::render_goldens::capture(
			&mut renderer,
			&Default::default(),
			&view,
			&draws,
		)?;
		image.save(directory.join(format!("{name}.png")))?;
		frames.push(image);
	}
	assert_eq!(frames[0], frames[4], "a full turn returns to rest");
	assert_ne!(frames[0], frames[1]);
	assert_ne!(frames[1], frames[3]);

	let icon_view = View {
		width: 32,
		height: 32,
		..view
	};
	let mut centers = Vec::new();
	for angle in [
		0.0,
		std::f32::consts::FRAC_PI_2,
		std::f32::consts::PI,
		3.0 * std::f32::consts::FRAC_PI_2,
	] {
		let draws = [Draw::Icon {
			paths: icons::REDOWNLOAD,
			paint: Paint::Text,
			x: 8.0,
			y: 8.0,
			size: 16.0,
			rotation: angle,
		}];
		let image = crate::test_support::render_goldens::capture(
			&mut renderer,
			&Default::default(),
			&icon_view,
			&draws,
		)?;
		let background = *image.get_pixel(0, 0);
		let (mut left, mut top, mut right, mut bottom) =
			(u32::MAX, u32::MAX, 0, 0);
		for (x, y, pixel) in image.enumerate_pixels() {
			if *pixel != background {
				left = left.min(x);
				top = top.min(y);
				right = right.max(x + 1);
				bottom = bottom.max(y + 1);
			}
		}
		centers
			.push(((left + right) as f32 / 2.0, (top + bottom) as f32 / 2.0));
	}
	for (x, y) in centers {
		assert!((x - 16.0).abs() <= 1.0, "rotation shifted x to {x}");
		assert!((y - 16.0).abs() <= 1.0, "rotation shifted y to {y}");
	}
	Ok(())
}

#[test]
fn button_feedback_frames() -> Result<()> {
	use super::components::{ButtonKind, appearance, button, draw_button};
	let directory =
		PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("artifacts/ui-feedback");
	std::fs::create_dir_all(&directory)?;
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	for dark in [false, true] {
		let theme = if dark { Theme::Dark } else { Theme::Light };
		let sheet = markview_layout::style::Stylesheet::bundled(dark);
		renderer.set_stylesheet(sheet.clone());
		let mut ui = crate::test_support::shaper();
		ui.set_stylesheet(sheet);
		appearance(&mut ui);
		for scale in [1.0, 1.25, 2.0] {
			let mut draws = vec![Draw::Rect(
				Rect {
					x: 0.0,
					y: 0.0,
					w: 940.0,
					h: 380.0,
				},
				Paint::Styled(Condition::Panel, C::Background),
			)];
			draws.extend(ui.label(
				"Button interaction states",
				20.0,
				24.0,
				36.0,
				Paint::Styled(Condition::Ui, C::Color),
			));
			for (column, title) in [
				"Rest / clicked",
				"Hover",
				"Pressed",
				"Keyboard focus",
				"Disabled",
			]
			.into_iter()
			.enumerate()
			{
				let x = 190.0 + column as f32 * 146.0;
				draws.extend(ui.label(
					title,
					12.0,
					x,
					75.0,
					Paint::Styled(Condition::Ui, C::Muted),
				));
				for (row, (title, kind, selected, icon)) in [
					("Regular", ButtonKind::Standard, false, false),
					("Selected", ButtonKind::Standard, true, false),
					("Primary", ButtonKind::Primary, false, false),
					("Quiet", ButtonKind::Quiet, false, false),
					("Icon", ButtonKind::Quiet, false, true),
				]
				.into_iter()
				.enumerate()
				{
					let y = 100.0 + row as f32 * 52.0;
					if column == 0 {
						draws.extend(ui.label(
							title,
							13.0,
							24.0,
							y + 21.0,
							Paint::Styled(Condition::Ui, C::Color),
						));
					}
					let mut b = button(
						if selected {
							"On"
						} else if kind == ButtonKind::Primary {
							"Export…"
						} else {
							"Open…"
						},
						Command::Document(DocumentCommand::Open),
						Rect {
							x,
							y,
							w: if icon { 32.0 } else { 126.0 },
							h: 32.0,
						},
					);
					b.kind = kind;
					b.active = selected;
					b.enabled = column != 4;
					b.icon = icon.then_some(super::icons::OPEN);
					let interaction = InteractionState {
						widgets: markview_ui_core::Interaction {
							focus: Some(b.action.widget_id()),
							focus_visible: column == 3,
							captured: (column == 2).then_some(b.id),
							..Default::default()
						},
						pointer: crate::app::pointer::State::at(
							if matches!(column, 1 | 2 | 4) {
								(x + 5.0, y + 5.0)
							} else {
								(0.0, 0.0)
							},
						),
						..Default::default()
					};
					draws.extend(draw_button(
						&mut ui,
						&crate::app::widgets::Drawn::new(&interaction, None),
						&b,
						true,
					));
				}
			}
			let horizontal = HashMap::new();
			let view = View {
				width: (940.0 * scale) as u32,
				height: (380.0 * scale) as u32,
				scale,
				left: 0.0,
				top: 0.0,
				bottom: 0.0,
				scroll: 0.0,
				theme,
				horizontal: &horizontal,
				selection: None,
				revision: 0,
				right: 0.0,
				hovered_link: None,
				held_overflow: None,
			};
			let target = renderer.offscreen(view.width, view.height);
			let submission = renderer.render(
				&Default::default(),
				&view,
				&draws,
				&target.create_view(&Default::default()),
			)?;
			renderer.wait(Some(submission))?;
			renderer.save_png(
				&target,
				&directory.join(format!(
					"button-states-{}-{scale}.png",
					if dark { "dark" } else { "light" }
				)),
			)?;
		}
	}
	Ok(())
}

#[test]
fn cjk_ui_weight_comparison() -> Result<()> {
	use markview_layout::style::{CjkType, Stylesheet, TextAppearance};
	let directory =
		PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("artifacts/cjk-weight");
	std::fs::create_dir_all(&directory)?;
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	for dark in [false, true] {
		let mut sheet = (*Stylesheet::bundled(dark)).clone();
		sheet.set_cjk_type(CjkType::Sc);
		let sheet = std::sync::Arc::new(sheet);
		renderer.set_stylesheet(sheet.clone());
		for scale in [1.0, 1.25, 2.0] {
			let mut draws = vec![Draw::Rect(
				Rect {
					x: 0.0,
					y: 0.0,
					w: 1200.0,
					h: 350.0,
				},
				Paint::Styled(Condition::Panel, C::Background),
			)];
			for (column, weight) in [400, 450, 500].into_iter().enumerate() {
				let mut trial = (*sheet).clone();
				trial.merge(&Stylesheet::parse(&format!(
					"format_version=4\nversion=1\n[[rule]]\nwhen=['ui']\nfont=[{{family='sans-serif'}},{{family='sans-serif[cjk]',weight={weight}}},{{family='sans-serif[cjk]'}},{{family='emoji',weight=400}}]"
				))?);
				let mut ui = crate::test_support::shaper();
				ui.set_stylesheet(std::sync::Arc::new(trial));
				ui.appearance = ui
					.stylesheet
					.text(&TextAppearance::default(), Condition::Ui);
				let x = 24.0 + column as f32 * 400.0;
				draws.extend(ui.label(
					&format!("CJK {weight} / Latin 400"),
					18.0,
					x,
					36.0,
					Paint::Styled(Condition::Ui, C::Color),
				));
				for (row, size) in [12.0, 14.0, 16.0].into_iter().enumerate() {
					let y = 85.0 + row as f32 * 85.0;
					draws.extend(ui.label(
						"阅读设置 · 导出文档 · 字体选择",
						size,
						x,
						y,
						Paint::Styled(Condition::Ui, C::Color),
					));
					draws.extend(ui.label(
						"简体中文 / 日本語 / 繁體中文",
						size,
						x,
						y + 24.0,
						Paint::Styled(Condition::Ui, C::Muted),
					));
					draws.extend(ui.label(
						"Markdown · 12345 · 保存 PDF",
						size,
						x,
						y + 48.0,
						Paint::Styled(Condition::Ui, C::Color),
					));
				}
			}
			let horizontal = HashMap::new();
			let view = View {
				width: (1200.0 * scale) as u32,
				height: (350.0 * scale) as u32,
				scale,
				left: 0.0,
				top: 0.0,
				bottom: 0.0,
				scroll: 0.0,
				theme: if dark { Theme::Dark } else { Theme::Light },
				horizontal: &horizontal,
				selection: None,
				revision: 0,
				right: 0.0,
				hovered_link: None,
				held_overflow: None,
			};
			let target = renderer.offscreen(view.width, view.height);
			let submission = renderer.render(
				&Default::default(),
				&view,
				&draws,
				&target.create_view(&Default::default()),
			)?;
			renderer.wait(Some(submission))?;
			renderer.save_png(
				&target,
				&directory.join(format!(
					"{}-{scale}.png",
					if dark { "dark" } else { "light" }
				)),
			)?;
		}
	}
	Ok(())
}

#[test]
fn outline_drawer_frames() -> Result<()> {
	let directory =
		std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("artifacts");
	std::fs::create_dir_all(&directory)?;
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	let (width, height) = (820.0_f32, 600.0_f32);
	let document = markview_commonmark::parse(
		"# Reading, without distractions\n\nIntroductory text.\n\n## A clear view\n\n> ### Quoted section\n\n#### A deeper entry\n\n## Another section\n\nBody.\n",
	);
	for (dark, collapsed) in
		[(false, false), (true, false), (false, true), (true, true)]
	{
		let mut tree = crate::state::OutlineTree::default();
		if collapsed {
			tree.toggle(1);
		}
		let sheet = markview_layout::style::Stylesheet::bundled(dark);
		let settings = ReaderSettings {
			stylesheet: sheet.clone(),
			theme: if dark { Theme::Dark } else { Theme::Light },
			..Default::default()
		};
		renderer.set_stylesheet(sheet.clone());
		let mut ui = crate::test_support::shaper();
		ui.set_stylesheet(sheet);
		let snapshot = LayoutEngine::new().layout(
			&document,
			&settings.layout_options(
				width,
				false,
				&crate::test_support::fonts(),
			),
		);
		let mut interaction = InteractionState::default();
		interaction.overlays.outline.set_open(true);
		interaction.overlays.outline.select(Some(1));
		let mut overlay = vec![
			Draw::Rect(
				Rect {
					x: 0.0,
					y: 0.0,
					w: width,
					h: TOP,
				},
				Paint::Background,
			),
			Draw::Rect(
				Rect {
					x: 0.0,
					y: TOP - 1.0,
					w: width,
					h: 1.0,
				},
				Paint::Border,
			),
		];
		overlay.extend(outline::draw(
			&mut ui,
			&crate::app::widgets::Drawn::new(&interaction, None),
			&document.outline(),
			&tree,
			Some(1),
			outline::rect(width, height, TOP),
			Lang::En,
			Some(false),
		));
		let horizontal = HashMap::new();
		let view = View {
			selection: None,
			revision: 0,
			width: width as u32,
			height: height as u32,
			scale: 1.0,
			scroll: 0.0,
			left: 110.0,
			top: TOP + 10.0,
			bottom: 10.0,
			theme: settings.theme,
			horizontal: &horizontal,
			right: 0.0,
			hovered_link: None,
			held_overflow: None,
		};
		let target = renderer.offscreen(width as u32, height as u32);
		let submission = renderer.render(
			&snapshot,
			&view,
			&overlay,
			&target.create_view(&Default::default()),
		)?;
		renderer.wait(Some(submission))?;
		renderer.save_png(
			&target,
			&directory.join(format!(
				"outline-drawer-{}{}.png",
				if dark { "dark" } else { "light" },
				if collapsed { "-collapsed" } else { "" }
			)),
		)?;
	}
	Ok(())
}

/// Paints a hover card over another document's frame: a composition check and
/// the visual artifact for the card's geometry.
#[test]
fn preview_card_frame() -> Result<()> {
	use crate::app::{chrome::preview as card_ui, chrome::preview::Card};
	let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
		.join("artifacts/preview");
	std::fs::create_dir_all(&directory)?;
	for theme in ["light", "dark", "8-bit"] {
		for radius in [0, 12] {
			let mut stylesheet =
				(*markview_layout::style::Stylesheet::builtin()).clone();
			stylesheet.merge(
				&markview_layout::style::Stylesheet::named_rules(theme)
					.unwrap(),
			);
			stylesheet.merge(&markview_layout::style::Stylesheet::parse(&format!(
				"format_version=4\nversion=1\n[[rule]]\nwhen=['ui','tab_preview']\nradius={radius}"
			))?);
			let settings = ReaderSettings {
				theme: if theme == "dark" {
					Theme::Dark
				} else {
					Theme::Light
				},
				stylesheet: std::sync::Arc::new(stylesheet),
				..Default::default()
			};
			let options = settings.layout_options(
				760.0,
				false,
				&crate::test_support::fonts(),
			);
			let preview_document = markview_commonmark::parse(
				"# A hovered document\n\nA paragraph with **bold** and _italic_ text, a [link](https://example.org) and `inline code`.\n\n- first item\n- second item\n\n> A quoted paragraph that fills the measure so the preview has ink.\n\n```rust\nfn main() {\n\tprintln!(\"Markview\");\n}\n```\n",
			);
			let page_document = markview_commonmark::parse(
				"# The page behind\n\nThis document stays on screen while another tab's card hangs above it.\n",
			);
			let mut engine = LayoutEngine::new();
			let preview_snapshot = engine.layout(&preview_document, &options);
			let page = engine.layout(&page_document, &options);
			let mut renderer = pollster::block_on(Renderer::new(None))?;
			renderer.set_stylesheet(settings.stylesheet.clone());
			let mut ui = crate::test_support::shaper();
			ui.set_stylesheet(settings.stylesheet.clone());
			let card = Card {
				title: card_ui::title_lines(
					&mut ui,
					"a hovered document with a name long enough to wrap.md",
				),
				detail: card_ui::detail_line(
					&mut ui,
					"/home/reader/Documents/notes/a hovered document.md",
				),
				body: true,
			};
			let layout = card_ui::layout(
				&card,
				Rect {
					x: 120.0,
					y: 4.0,
					w: 140.0,
					h: 36.0,
				},
				(800.0, 600.0),
			);
			let body = layout.body.unwrap();
			let horizontal = HashMap::new();
			let frame = View {
				width: 800,
				height: 600,
				scale: 1.0,
				left: 20.0,
				top: 40.0,
				bottom: 28.0,
				scroll: 0.0,
				theme: settings.theme,
				horizontal: &horizontal,
				selection: None,
				revision: 0,
				right: 0.0,
				hovered_link: None,
				held_overflow: None,
			};
			let background = Draw::Rect(
				Rect {
					x: 0.0,
					y: 0.0,
					w: 800.0,
					h: TOP,
				},
				Paint::Styled(Condition::Toolbar, C::Background),
			);
			let mut overlay = vec![background];
			overlay.extend(card_ui::draw(&mut ui, &card, &layout));
			let preview = markview_render::Preview {
				interaction: None,
				snapshot: &preview_snapshot,
				scroll: 0.0,
				rect: body,
				theme: settings.theme,
				horizontal: &horizontal,
			};
			let target = renderer.offscreen(frame.width, frame.height);
			renderer.render_with_preview(
				&page,
				&frame,
				&overlay,
				Some(&preview),
				&target.create_view(&Default::default()),
			)?;
			renderer.wait(None)?;
			let output = directory.join(format!("card-{theme}-{radius}.png"));
			renderer.save_png(&target, &output)?;
			let image = image::open(output)?.to_rgba8();
			let background = settings
				.stylesheet
				.color(Condition::Body, C::Background)
				.map(|channel| (channel * 255.0).round() as u8);
			for (x, y) in [
				(body.x - 1.0, body.y + 12.0),
				(body.x + body.w, body.y + 12.0),
				(body.x + 12.0, body.y - 1.0),
				(body.x + 12.0, body.y + body.h),
				(body.x + body.w - 2.0, body.y + body.h - 2.0),
			] {
				let actual = image.get_pixel(x as u32, y as u32).0;
				assert!(
					actual
						.iter()
						.zip(background)
						.all(|(a, b)| a.abs_diff(b) <= 1),
					"{theme}, radius {radius}, ({x}, {y}): {actual:?} != {background:?}"
				);
			}
		}
	}
	Ok(())
}

/// The strip labels of tabs that carry no front-end title.
fn strip_labels(tabs: &[ReaderTab]) -> Vec<String> {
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
#[ignore = "uses the host GPU and fonts; writes artifacts/artist-themes/*-reader-*.png"]
fn artist_reader_frames() -> Result<()> {
	use crate::app::{tab_metrics::TabMetrics, tab_strip::TabStrip};
	use markview_layout::style::CjkType;
	let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
	let directory = root.join("artifacts/artist-themes");
	std::fs::create_dir_all(&directory)?;
	let document = markview_commonmark::parse(include_str!(
		"../../../tests/fixtures/artist-themes.md"
	));
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	let fonts = markview_layout::fonts::FontConfig::default();
	for id in ["qibaishi", "mondrian", "vangogh"] {
		let sheet = crate::stylesheet::load_with_cjk_type(
			&[id.into()],
			None,
			CjkType::Sc,
		)?;
		renderer.set_stylesheet(sheet.clone());
		renderer.set_fonts(fonts.clone());
		for width in [500.0, 1100.0] {
			let height = 1300.0;
			let drawer = outline::rect(width, height, TOP);
			let show_outline = width > 600.0;
			let column = if show_outline {
				drawer.x - 64.0
			} else {
				width - 64.0
			};
			let options = crate::layout::LayoutOptions {
				width: column,
				font_size: 17.0,
				justify: false,
				hyphenate: false,
				stylesheet: sheet.clone(),
				fonts: fonts.clone(),
				..Default::default()
			};
			let mut engine = LayoutEngine::new();
			let mut snapshot = engine.layout(&document, &options);
			if engine.wait_highlights() {
				snapshot = engine.layout(&document, &options);
			}
			assert!(snapshot.height < height - TOP - BOTTOM - 20.0);
			let mut ui = TextShaper::with_fonts(fonts.clone());
			ui.set_stylesheet(sheet.clone());
			let settings = ReaderSettings {
				stylesheet: sheet.clone(),
				lang: Some(Lang::ZhHans),
				..Default::default()
			};
			let mut interaction = InteractionState::default();
			interaction
				.toggle_outline(document.outline_entries().len(), Some(1));
			let drawn = crate::app::widgets::Drawn::new(&interaction, None);
			let mut overlay = vec![Draw::Rect(
				Rect {
					x: 0.0,
					y: 0.0,
					w: width,
					h: TOP,
				},
				Paint::Styled(Condition::Toolbar, C::Background),
			)];
			overlay.extend(draw_controls(
				&mut ui,
				&drawn,
				&crate::app::settings_panel::Model::new(settings),
				(width, height),
				None,
				false,
				false,
			));
			let labels = vec!["reading.md".into()];
			let mut metrics = TabMetrics::default();
			metrics.sync(&mut ui, &labels);
			let strip = TabStrip::default();
			let frame = crate::app::frame::Layout::new(
				crate::settings::WindowBorder::Windows,
				false,
				width,
				height,
				false,
				false,
			);
			overlay.extend(
				super::tabs::TabBar {
					ui: &mut ui,
					strip: &strip,
					widths: &metrics.widths,
					labels: &labels,
					tabs: &[],
					active_tab: 0,
					cursor: (-1.0, -1.0),
					viewport: frame.tabs,
				}
				.draw_tabs(),
			);
			if show_outline {
				overlay.extend(outline::draw(
					&mut ui,
					&drawn,
					document.outline_entries(),
					&Default::default(),
					Some(1),
					drawer,
					Lang::ZhHans,
					Some(false),
				));
			}
			let counts = markview_layout::text::TextCounts::of(
				&snapshot.extract_text(snapshot.select_all(1).unwrap(), 1),
			);
			overlay.extend(draw_footer(
				&mut ui,
				footer::Counts {
					document: Some(counts),
					selected: None,
					backlinks: None,
				},
				None,
				"reading.md",
				(width, height),
				0.0,
				Lang::ZhHans,
			));
			let horizontal = HashMap::new();
			let view = View {
				width: width as u32,
				height: height as u32,
				scale: 1.0,
				left: 32.0,
				top: TOP + 12.0,
				bottom: BOTTOM,
				scroll: 0.0,
				theme: Theme::Light,
				horizontal: &horizontal,
				selection: None,
				revision: 1,
				right: 0.0,
				hovered_link: None,
				held_overflow: None,
			};
			let target = renderer.offscreen(view.width, view.height);
			let submission = renderer.render(
				&snapshot,
				&view,
				&overlay,
				&target.create_view(&Default::default()),
			)?;
			renderer.wait(Some(submission))?;
			renderer.save_png(
				&target,
				&directory.join(format!("{id}-reader-{}.png", width as u32)),
			)?;
		}
	}
	Ok(())
}
