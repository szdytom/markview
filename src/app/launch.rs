//! Window and deterministic diagnostic entry points.
use super::SendEvent;
#[cfg(feature = "diagnostics")]
use crate::benchmark;
use crate::cli::{LaunchOptions, Mode, arguments};
use crate::{
	file::read_markdown,
	layout::LayoutEngine,
	render::{Renderer, Theme, View},
};
use anyhow::{Result, bail};
use log::{info, warn};
use markview_layout::style::CjkType;
use std::collections::HashMap;
use winit::event_loop::run_on_demand::EventLoopExtRunOnDemand;
use winit::event_loop::{ControlFlow, EventLoop};

use super::App;

pub(super) fn run() -> Result<()> {
	// Only a run with a command line reports on the console it came from. The
	// reader window keeps no console, so closing a shell cannot end it.
	if std::env::args_os().len() > 1
		&& std::env::args_os().nth(1).as_deref()
			!= Some(std::ffi::OsStr::new("--background-child"))
	{
		markview_platform::attach_parent_console();
	}
	let Some(args) = arguments()? else {
		return Ok(());
	};
	crate::logging::init(&args.mode);
	if let Some(command) = &args.export_command {
		return command.run(args.export_config(), args.offline);
	}
	if let Some(command) = &args.fonts {
		return super::fonts_command::run(command, args.offline);
	}
	if run_stylesheet_command(&args)? {
		return Ok(());
	}
	let report_error = args.mode == Mode::Window && !args.foreground;
	let result = run_with_options(args);
	if report_error && let Err(error) = &result {
		markview_platform::show_error(&format!("{error:#}"));
	}
	result
}

fn run_stylesheet_command(args: &LaunchOptions) -> Result<bool> {
	if args.list_stylesheets {
		let directory = crate::stylesheet::directory();
		for entry in crate::stylesheet::catalog(directory.as_deref(), None) {
			let status = entry
				.error
				.map_or_else(|| entry.name, |error| format!("ERROR: {error}"));
			crate::logging::report(format_args!(
				"{}\t{}\t{}\n",
				entry.id, status, entry.source
			));
		}
		return Ok(true);
	}
	if let Some(source) = &args.validate {
		let sheet = crate::stylesheet::validate(source)?;
		crate::logging::report(format_args!(
			"Valid stylesheet: {} (version {}, {} rules, targets [{}])",
			source.display(),
			sheet.version,
			sheet.rule_count(),
			sheet
				.targets
				.iter()
				.map(|target| target.as_str())
				.collect::<Vec<_>>()
				.join(", ")
		));
		return Ok(true);
	}
	if let Some((source, force)) = &args.install {
		let dir = crate::stylesheet::directory()
			.ok_or_else(|| anyhow::anyhow!("No user stylesheet directory"))?;
		let (id, path) = crate::stylesheet::install(source, &dir, *force)?;
		crate::logging::report(format_args!(
			"Installed {id}: {}",
			path.display()
		));
		return Ok(true);
	}
	Ok(false)
}

fn run_with_options(mut args: LaunchOptions) -> Result<()> {
	if super::background::launch(&args)? {
		return Ok(());
	}
	if args.mode == Mode::Pdf {
		return crate::pdf::run(&args.pdf_request()?, args.watch);
	}
	if matches!(args.mode, Mode::Render | Mode::Bench | Mode::Latency) {
		configure_reading(&mut args)?;
		return run_diagnostic(args);
	}
	route_reader(args)
}

fn configure_reading(args: &mut LaunchOptions) -> Result<()> {
	let ids = args.style.clone().or_else(|| {
		args.theme.map(|t| {
			vec![if t == Theme::Dark { "dark" } else { "light" }.into()]
		})
	});
	// The diagnostic entry points lay out from the command line, so they have to
	// pick the CJK variant up themselves; otherwise CJK text is drawn in a
	// system fallback face rather than the one the reader configured.
	// This path lays out from the command line rather than from a running
	// window, so it takes the CJK variant from the flag and defaults to the
	// mainland convention. A variant always has to be selected: without one the
	// stylesheet has no `[cjk]` font definition at all, and every CJK cluster
	// would be drawn in whatever face the system happens to offer.
	let cjk_type = args.cjk_type.unwrap_or(CjkType::Sc);
	// A rendered page cannot be scrolled sideways, so image and PDF exports
	// wrap code blocks by default; the reader keeps its saved preference.
	if args.mode.wraps_code_blocks() {
		args.options.codeblock_wrap = true;
	}
	// A rendered page or a printed sheet has no pointer to open a collapsed
	// `<details>` with, so both show every body — and has no room for the
	// reader's metadata aid, so neither draws front matter.
	if args.mode == Mode::Render {
		args.options.force_open = true;
		args.options.hide_front_matter = true;
	}
	args.options.stylesheet = if args.mode == Mode::Render {
		crate::stylesheet::load_for_preview(
			ids.as_deref(),
			crate::stylesheet::directory().as_deref(),
			cjk_type,
		)?
	} else {
		crate::stylesheet::load_for_run(
			ids.as_deref(),
			crate::stylesheet::directory().as_deref(),
			cjk_type,
		)?
	};
	let mut sheet = (*args.options.stylesheet).clone();
	sheet.set_media(
		crate::stylesheet::media_context(
			markview_layout::style::StyleTarget::Ui,
		)
		.with_size(args.width as f32, args.height as f32),
	);
	args.options.stylesheet = std::sync::Arc::new(sheet);
	Ok(())
}

fn run_diagnostic(mut args: LaunchOptions) -> Result<()> {
	args.options.width = args
		.options
		.width
		.min(args.width as f32 / args.scale - 32.0)
		.max(80.0);
	#[cfg(feature = "diagnostics")]
	let path = args.path.as_ref().unwrap();
	#[cfg(feature = "diagnostics")]
	if args.mode == Mode::Bench {
		return benchmark::run(
			path,
			args.output.as_deref(),
			args.width,
			args.height,
			args.scale,
			args.theme.unwrap_or_default(),
			args.iterations,
			args.options,
			args.offline,
		);
	}
	#[cfg(feature = "diagnostics")]
	if args.mode == Mode::Latency {
		return crate::latency::run(
			path,
			args.output.as_deref(),
			args.width,
			args.height,
			args.scale,
			args.theme.unwrap_or_default(),
			args.iterations,
			args.options,
			args.offline,
		);
	}
	render_preview(args)
}

fn render_preview(args: LaunchOptions) -> Result<()> {
	let path = args.path.as_ref().unwrap();
	if let Some(output) = args.output.as_deref()
		&& crate::file::same_file(path, output)
	{
		bail!("Cannot render over the source file: {}", path.display());
	}
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	renderer.set_fonts(args.options.fonts.clone());
	let services = std::sync::Arc::new(crate::services::Services::new(4));
	let mut engine = LayoutEngine::with_executor(
		services.handle.cpu.clone(),
		std::sync::Arc::new(|| {}),
	);
	engine.validate_stylesheet(&args.options.stylesheet)?;
	let parse = markview_commonmark::parse_with(
		read_markdown(path)?,
		markview_commonmark::Dialect {
			hard_breaks: args.options.hard_breaks,
			highlight_marks: args.options.highlight_marks,
			ofm: args.options.ofm,
			grid_tables: args.options.grid_tables,
			math_dollars_block: args.options.math_dollars_block,
		},
	);
	let security = args.security.for_content(&parse.source);
	let document =
		crate::loaded::LoadedDocument::markdown(std::sync::Arc::new(parse));
	let doc = crate::embed::Loader::default()
		.prepare(
			document,
			crate::embed::InputPath::File(path),
			args.workspace.as_deref(),
			&security,
			|| false,
		)
		.unwrap();
	doc.ensure_export_destination(args.output.as_deref().unwrap())?;
	let mut images = crate::images::Images::shared(
		args.offline,
		args.options.fonts.clone(),
		&services,
	);
	images.set_security(security);
	images.set_embed_paths(doc.embed_paths());
	images.set_workspace(args.workspace.clone());
	images.set_standalone_image(
		crate::file::is_picture(path).then(|| path.to_path_buf()),
	);
	images.set_initial_width(args.options.width);
	images.prepare(
		&doc,
		path,
		1,
		false,
		&args.options.stylesheet,
		&args.options.fonts,
	);
	images.wait();
	let mut snapshot =
		engine.layout_with_images(&doc, &args.options, &images.snapshot);
	// A static image cannot wait for a later frame, so it settles the
	// cosmetic highlighting pass before drawing.
	if engine.wait_highlights() {
		snapshot =
			engine.layout_with_images(&doc, &args.options, &images.snapshot);
	}
	report_image_errors(&images.snapshot);
	let target = renderer.offscreen(args.width, args.height);
	let horizontal = HashMap::new();
	let view = View {
		selection: None,
		right: 0.0,
		hovered_link: None,
		held_overflow: None,
		scroll: args.scroll,
		horizontal: &horizontal,
		revision: 0,
		width: args.width,
		height: args.height,
		scale: args.scale,
		left: ((args.width as f32 / args.scale - args.options.width) / 2.0)
			.max(16.0),
		top: 24.0,
		bottom: 24.0,
		theme: args.theme.unwrap_or_default(),
	};
	let target_view = target.create_view(&Default::default());
	let render = |renderer: &mut Renderer, snapshot: &_| {
		let index = renderer.render_with_stylesheet(
			snapshot,
			&view,
			&[],
			&[],
			&target_view,
			args.options.stylesheet.clone(),
		)?;
		renderer.wait(Some(index))
	};
	render(&mut renderer, &snapshot)?;
	// The first frame publishes the actual physical sizes, including DPI
	// and explicit HTML dimensions. Export the settled vector raster.
	images.wait();
	if snapshot.images.entries != images.snapshot.entries {
		snapshot =
			engine.layout_with_images(&doc, &args.options, &images.snapshot);
		render(&mut renderer, &snapshot)?;
	}
	let output = args.output.as_ref().unwrap();
	save_preview(&renderer, &target, output)?;
	info!(
		"Rendered {} blocks, {:.0}px tall, {} degraded paragraphs, {} formula errors; {}",
		snapshot.blocks.len(),
		snapshot.height,
		snapshot.degraded,
		snapshot.math_errors,
		renderer.adapter_name
	);
	Ok(())
}

fn report_image_errors(snapshot: &markview_layout::image::ImageSnapshot) {
	for entry in snapshot.entries.values() {
		if let Some(error) = &entry.error {
			warn!("Image: {error}");
		}
	}
}

fn save_preview(
	renderer: &Renderer,
	target: &wgpu::Texture,
	output: &std::path::Path,
) -> Result<()> {
	if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty())
	{
		std::fs::create_dir_all(parent)?;
	}
	renderer.save_png(target, output)?;
	Ok(())
}

fn route_reader(mut args: LaunchOptions) -> Result<()> {
	// Report explicit style errors even when another instance handles the file.
	let explicit = args.style.is_some() || args.theme.is_some();
	if explicit {
		configure_reading(&mut args)?;
	}
	// Register while disabled too, so enabling the setting needs no restart.
	let mut instance = None;
	if args.mode == Mode::Window
		&& args.web_url.is_none()
		&& let Some(config) = crate::settings::config_path()
	{
		let single_instance =
			crate::settings::SettingsStore::load_single_instance(Some(
				config.clone(),
			));
		match super::single_instance::start(
			&config.with_file_name("instance.lock"),
			single_instance,
			args.path.clone(),
			args.new_window,
		)
		.or_else(|error| {
			if single_instance {
				return Err(error);
			}
			warn!("Instance discovery unavailable: {error:#}");
			Ok(super::single_instance::Start::Independent)
		})? {
			super::single_instance::Start::Forwarded(remote) => {
				return super::open_document::forward_pending(remote);
			}
			super::single_instance::Start::Primary(primary) => {
				instance = Some(primary)
			}
			super::single_instance::Start::Independent => {}
		}
	}
	if !explicit {
		configure_reading(&mut args)?;
	}
	run_reader(args, instance)
}

fn run_reader(
	args: LaunchOptions,
	instance: Option<super::single_instance::Primary>,
) -> Result<()> {
	// Parse already folded the personal font directory into `args.options.fonts`
	// for the drawing modes, so a window export and a CLI one still agree.
	let mut event_loop = EventLoop::builder().build()?;
	event_loop.set_control_flow(ControlFlow::Wait);
	// A window has to exist before the desktop can hand it a document, so the
	// listener is armed while the launch event is still pending.
	let (sender, receiver) = std::sync::mpsc::channel();
	let proxy = super::EventProxy {
		sender,
		wake: event_loop.create_proxy(),
	};
	super::open_document::install(proxy.clone());
	let mut app = App::new(args, proxy.clone());
	app.native_events.pending = Some(receiver);
	app.instance = instance
		.map(|primary| primary.listen(move |event| proxy.try_send(event)));
	let result = event_loop.run_app_on_demand(&mut app);
	app.native_events.pending.take();
	markview_platform::shutdown_events();
	app.flush_session();
	app.instance_path = None;
	app.instance.take();
	result?;
	app.flush_settings();
	if let Some(warning) = &app.preferences.settings_warning {
		warn!("{}", warning.text(app.preferences.values.lang()));
	}
	if let Some(error) = app.fatal.take() {
		bail!("{error}");
	}
	Ok(())
}
