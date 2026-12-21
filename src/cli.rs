//! Launch parsing; deterministic diagnostic modes do not load user settings.
//!
//! Every mode is a subcommand and the reader window is what a bare invocation
//! opens, so `markview notes.md` still reads a document while `markview render
//! notes.md --output preview.png` names what it does.
use crate::{
	export::{MetadataOverrides, PageOverrides, PdfRequest},
	layout::LayoutOptions,
	render::Theme,
	settings::{ExportSettings, FootnotePlacement, Setting},
};
use anyhow::{Context, Result, bail};
use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand};
use std::{ffi::OsString, path::PathBuf};

#[allow(dead_code, reason = "the measurement commands may not be built")]
#[derive(Default, PartialEq, Eq)]
pub(crate) enum Mode {
	#[default]
	Window,
	Render,
	Bench,
	Latency,
	Smoke,
	Pdf,
	Export,
	StylesheetList,
	Fonts,
}
impl Mode {
	/// A static image or a sheet of paper cannot be scrolled sideways, so code
	/// blocks wrap by default whenever a mode writes one.
	pub(crate) fn wraps_code_blocks(&self) -> bool {
		matches!(self, Self::Render | Self::Smoke | Self::Pdf)
	}
	/// A mode that draws an artifact — the reader, a PNG or a sheet of paper —
	/// shapes with the personal download directory too, so an export matches
	/// what the reader shows. Measurement runs keep the pinned set, so a
	/// download cannot move a benchmark.
	pub(crate) fn uses_personal_fonts(&self) -> bool {
		matches!(
			self,
			Self::Window
				| Self::Render
				| Self::Smoke
				| Self::Pdf
				| Self::Export
		)
	}
}

/// Optional machine output and storage controls for font downloads.
#[derive(Args, Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FontOutput {
	#[arg(long)]
	pub(crate) json: bool,
	/// Store fonts in this directory instead of the user font directory.
	#[arg(long)]
	pub(crate) directory: Option<PathBuf>,
	/// Resolve effective template layers for this destination.
	#[arg(long, value_parser = ["ui", "pdf"])]
	pub(crate) destination: Option<String>,
	/// Cancel when the host creates this file.
	#[arg(long)]
	pub(crate) cancel_file: Option<PathBuf>,
}

/// What `markview fonts` was asked to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FontsCommand {
	Catalog {
		style: Option<String>,
		file: Option<PathBuf>,
		destination: String,
	},
	/// List the declared families and what the download directory holds.
	List {
		style: Option<String>,
		file: Option<PathBuf>,
		all: bool,
	},
	/// Download the named families, or every missing one.
	Download {
		style: Option<String>,
		file: Option<PathBuf>,
		families: Vec<String>,
		force: bool,
		dry_run: bool,
		jobs: usize,
		output: FontOutput,
	},
	/// Print the download directory.
	Path,
	/// Check the download directory against the declarations.
	Verify {
		style: Option<String>,
		file: Option<PathBuf>,
	},
}

pub(crate) struct LaunchOptions {
	pub(crate) security: crate::security::Security,
	pub(crate) offline: bool,
	pub(crate) foreground: bool,
	pub(crate) background_child: bool,
	pub(crate) new_window: bool,
	pub(crate) mode: Mode,
	pub(crate) path: Option<PathBuf>,
	pub(crate) web_url: Option<String>,
	pub(crate) output: Option<PathBuf>,
	pub(crate) workspace: Option<PathBuf>,
	pub(crate) width: u32,
	pub(crate) height: u32,
	pub(crate) scale: f32,
	pub(crate) scroll: f32,
	pub(crate) theme: Option<Theme>,
	pub(crate) style: Option<Vec<String>>,
	pub(crate) cjk_type: Option<markview_layout::style::CjkType>,
	pub(crate) install: Option<(PathBuf, bool)>,
	pub(crate) validate: Option<PathBuf>,
	pub(crate) list_stylesheets: bool,
	pub(crate) fonts: Option<FontsCommand>,
	pub(crate) export_command: Option<crate::export_cli::Command>,
	pub(crate) export_style_file: Option<PathBuf>,
	pub(crate) export_font_files: Vec<PathBuf>,
	#[allow(dead_code, reason = "read only by the measurement commands")]
	pub(crate) iterations: usize,
	pub(crate) options: LayoutOptions,
	pub(crate) overrides: Vec<Setting>,
	pub(crate) page: PageOverrides,
	pub(crate) footnotes: markview_layout::paginate::FootnotePlacement,
	pub(crate) metadata: MetadataOverrides,
	pub(crate) links: bool,
	pub(crate) watch: bool,
}
impl LaunchOptions {
	fn with_options(options: LayoutOptions) -> Self {
		Self {
			security: crate::security::Security::local(
				crate::security::Trust::Trusted,
			),
			offline: false,
			foreground: false,
			background_child: false,
			new_window: false,
			mode: Mode::Window,
			path: None,
			web_url: None,
			output: None,
			workspace: None,
			width: 1200,
			height: 800,
			scale: 1.0,
			scroll: 0.0,
			theme: None,
			style: None,
			cjk_type: None,
			install: None,
			validate: None,
			list_stylesheets: false,
			fonts: None,
			export_command: None,
			export_style_file: None,
			export_font_files: Vec::new(),
			iterations: 100,
			options,
			overrides: Vec::new(),
			page: PageOverrides::default(),
			footnotes: markview_layout::paginate::FootnotePlacement::Endnotes,
			metadata: MetadataOverrides::default(),
			links: true,
			watch: false,
		}
	}
}
impl Default for LaunchOptions {
	fn default() -> Self {
		Self::with_options(LayoutOptions::default())
	}
}

/// The command line.
#[derive(Parser)]
#[command(
	name = "markview",
	version = concat!(
		env!("CARGO_PKG_VERSION"),
		" (",
		env!("MARKVIEW_COMMIT"),
		")"
	),
	about = "Native Markdown reading",
	long_about = None,
	after_help = AFTER_HELP
)]
struct Cli {
	/// The document to read; without one the reader opens empty.
	file: Option<PathBuf>,
	#[command(flatten)]
	reading: ScreenReading,
	/// Never touch the network.
	#[arg(long, global = true)]
	offline: bool,
	#[command(subcommand)]
	command: Option<Command>,
}

/// Screen geometry and reader themes do not apply to PDF pages.
#[derive(Args, Clone)]
struct ScreenReading {
	#[command(flatten)]
	reading: Reading,
	/// The dark reader theme.
	#[arg(long)]
	dark: bool,
	/// The light reader theme.
	#[arg(long)]
	light: bool,
	/// Window width in logical pixels.
	#[arg(long, value_name = "N")]
	width: Option<f32>,
	/// Window height in logical pixels.
	#[arg(long, value_name = "N")]
	height: Option<f32>,
	/// Reading column width in logical pixels.
	#[arg(long = "column", value_name = "N")]
	column: Option<f32>,
}

/// How a document is read, drawn or measured.
#[derive(Args, Clone)]
struct Reading {
	/// A stylesheet to apply; repeats in priority order.
	#[arg(long = "style", value_name = "ID")]
	style: Vec<String>,
	/// A directory of font files; repeats.
	#[arg(long = "fonts", value_name = "DIR")]
	fonts: Vec<PathBuf>,
	/// Shape with `--fonts` alone, never with the machine's own fonts.
	#[arg(long = "ignore-system-fonts")]
	ignore_system_fonts: bool,
	/// Body text size in logical pixels.
	#[arg(long = "font-size", value_name = "N")]
	font_size: Option<f32>,
	/// First-line paragraph indent in em units.
	#[arg(long = "paragraph-indent", value_name = "N")]
	paragraph_indent: Option<f32>,
	/// Which CJK convention to read with.
	#[arg(long = "cjk-type", value_name = "SC|TC|JP|none")]
	cjk_type: Option<String>,
	/// Left-align body text instead of justifying it.
	#[arg(long)]
	left: bool,
	/// Do not hyphenate.
	#[arg(long = "no-hyphens")]
	no_hyphens: bool,
	/// Shape greedily, for a typography comparison.
	#[arg(long)]
	greedy: bool,
}

#[derive(Args)]
pub(crate) struct ExportReading {
	#[command(flatten)]
	reading: Reading,
	/// Layer a custom PDF stylesheet above the named templates.
	#[arg(long)]
	style_file: Option<PathBuf>,
	/// Load an explicit font file; repeats and replaces system discovery.
	#[arg(long)]
	font_file: Vec<PathBuf>,
	/// PDF footnotes: keep endnotes or place them at the page bottom.
	#[arg(
		long,
		value_enum,
		default_value_t = FootnotePlacement::Endnotes
	)]
	footnotes: FootnotePlacement,
}

impl ExportReading {
	fn apply(&self, out: &mut LaunchOptions) -> Result<()> {
		out.export_style_file = self.style_file.clone();
		out.export_font_files = self.font_file.clone();
		out.footnotes = self.footnotes.layout();
		apply_reading(out, &self.reading)
	}
}
#[derive(Subcommand)]
// The parsed command line is built once and dropped; a variant is never held
// in a collection, so the size difference between them costs nothing.
#[allow(
	clippy::large_enum_variant,
	reason = "one parsed command, then dropped"
)]
enum Command {
	/// Read a web article (experimental).
	Web {
		/// The HTTP(S) page to load.
		url: String,
		#[command(flatten)]
		reading: ScreenReading,
	},
	/// Render one document to a PNG image.
	Render(RenderArgs),
	/// Export one document to a PDF.
	Pdf(PdfArgs),
	/// Export an in-memory document to PDF or PNG.
	Export(crate::export_cli::Command),
	/// Measure layout throughput.
	#[cfg(feature = "diagnostics")]
	Bench(BenchArgs),
	/// Measure first-frame latency.
	#[cfg(feature = "diagnostics")]
	Latency(BenchArgs),
	/// Render the window once and save it.
	#[cfg(feature = "diagnostics")]
	Smoke(SmokeArgs),
	/// Manage installed stylesheets.
	Ss {
		#[command(subcommand)]
		action: SsAction,
	},
	/// Inspect and download font families.
	Fonts {
		#[command(subcommand)]
		action: FontsAction,
	},
}

#[derive(Args)]
struct RenderArgs {
	/// The document to render.
	file: PathBuf,
	/// Where to write the image.
	#[arg(short = 'o', long, value_name = "PNG")]
	output: PathBuf,
	#[command(flatten)]
	notes: FileNoteOptions,
	/// Image scale.
	#[arg(long, value_name = "N")]
	scale: Option<f32>,
	/// Vertical scroll offset in logical pixels.
	#[arg(long, value_name = "N")]
	scroll: Option<f32>,
	#[command(flatten)]
	reading: ScreenReading,
}

#[cfg(feature = "diagnostics")]
#[derive(Args)]
struct SmokeArgs {
	/// The document to draw.
	file: PathBuf,
	/// Where to write the window image.
	#[arg(short = 'o', long, value_name = "PNG")]
	output: Option<PathBuf>,
	#[command(flatten)]
	reading: ScreenReading,
}

#[cfg(feature = "diagnostics")]
#[derive(Args)]
struct BenchArgs {
	/// The document to measure.
	file: PathBuf,
	/// Device scale the diagnostic renders at.
	#[arg(long, value_name = "N")]
	scale: Option<f32>,
	/// How many layout passes to run.
	#[arg(long, value_name = "N", default_value_t = 100)]
	iterations: usize,
	/// Where to write the JSON metrics.
	#[arg(short = 'o', long, value_name = "FILE")]
	output: Option<PathBuf>,
	#[command(flatten)]
	reading: ScreenReading,
}

#[derive(Args)]
struct PdfArgs {
	/// Resource trust of the input document.
	#[arg(long, value_enum, default_value = "trusted")]
	document_trust: crate::security::Trust,
	/// Authorize this local image file for an untrusted export; repeats.
	#[arg(long, value_name = "FILE")]
	allow_local_image: Vec<PathBuf>,
	/// Authorize a network origin and address class; repeats (e.g. loopback=http://localhost:8080).
	#[arg(long, value_name = "CLASS=ORIGIN", value_parser = network_grant)]
	allow_network: Vec<crate::security::Resource>,
	/// The document to export.
	file: PathBuf,
	/// Where to write the PDF.
	#[arg(short = 'o', long, value_name = "PDF")]
	output: PathBuf,
	#[command(flatten)]
	notes: FileNoteOptions,
	/// Paper size: a3, a4, a5, a6, b5, letter, legal, tabloid, or WIDTHxHEIGHT.
	#[arg(long, value_name = "SIZE")]
	paper: Option<String>,
	/// Print landscape.
	#[arg(long)]
	landscape: bool,
	/// Margins in millimetres: one, two, or four values.
	#[arg(long, value_name = "MM[,MM...]")]
	margin: Option<String>,
	/// Centred header text.
	#[arg(long, value_name = "TEXT")]
	header: Option<String>,
	/// Left header text.
	#[arg(long = "header-left", value_name = "TEXT")]
	header_left: Option<String>,
	/// Right header text.
	#[arg(long = "header-right", value_name = "TEXT")]
	header_right: Option<String>,
	/// Centred footer text.
	#[arg(long, value_name = "TEXT")]
	footer: Option<String>,
	/// Left footer text.
	#[arg(long = "footer-left", value_name = "TEXT")]
	footer_left: Option<String>,
	/// Right footer text.
	#[arg(long = "footer-right", value_name = "TEXT")]
	footer_right: Option<String>,
	/// Leave links unannotated.
	#[arg(long = "no-links")]
	no_links: bool,
	/// Re-export whenever the document, an embedded note, or a local image changes.
	#[arg(long)]
	watch: bool,
	/// PDF title.
	#[arg(long, value_name = "TEXT")]
	title: Option<String>,
	/// An author; repeats.
	#[arg(long, value_name = "NAME")]
	author: Vec<String>,
	/// PDF subject.
	#[arg(long, value_name = "TEXT")]
	subject: Option<String>,
	/// Comma-separated PDF keywords.
	#[arg(long, value_name = "A,B")]
	keywords: Option<String>,
	/// The document's language, as an RFC 3066 tag.
	#[arg(long, value_name = "TAG")]
	language: Option<String>,
	/// The PDF creator.
	#[arg(long, value_name = "TEXT")]
	creator: Option<String>,
	#[command(flatten)]
	reading: ExportReading,
}

#[derive(Args)]
struct FileNoteOptions {
	/// Markdown preset, independent of the reader window's saved settings.
	#[arg(long, value_parser = ["gfm", "obsidian"], default_value = "gfm")]
	markdown_flavor: String,
	/// Workspace root for looking up note names and vault images.
	#[arg(long, value_name = "DIR")]
	workspace: Option<PathBuf>,
}

impl FileNoteOptions {
	fn apply(self, out: &mut LaunchOptions) {
		out.options.ofm = self.markdown_flavor == "obsidian";
		out.options.highlight_marks = out.options.ofm;
		out.workspace = self.workspace;
	}
}

#[derive(Subcommand)]
enum SsAction {
	/// List the bundled and installed stylesheets.
	List,
	/// Install one stylesheet file.
	Install {
		/// The stylesheet to install.
		file: PathBuf,
		/// Replace an installed sheet whose version is equal or lower.
		#[arg(long)]
		force: bool,
	},
	/// Parse one stylesheet without installing it.
	Validate {
		/// The stylesheet to check.
		file: PathBuf,
	},
}

#[derive(Subcommand)]
enum FontsAction {
	/// Print effective template requirements and download sources as JSON.
	Catalog {
		#[command(flatten)]
		selection: Selection,
		#[arg(long, value_parser = ["ui", "pdf"], default_value = "pdf")]
		destination: String,
	},
	/// List the declared families and what the download directory holds.
	List {
		#[command(flatten)]
		selection: Selection,
		/// Include families that are already installed or on disk.
		#[arg(long)]
		all: bool,
	},
	/// Download font families.
	Download {
		/// The families to download; every missing one when empty.
		families: Vec<String>,
		#[command(flatten)]
		selection: Selection,
		/// Download again even when the family is already present.
		#[arg(long)]
		force: bool,
		/// Report what would be downloaded without fetching anything.
		#[arg(long = "dry-run")]
		dry_run: bool,
		/// How many transfers may run at once.
		#[arg(long, value_name = "N", default_value_t = 4)]
		jobs: usize,
		#[command(flatten)]
		output: FontOutput,
	},
	/// Print the download directory.
	Path,
	/// Check the download directory against the declarations.
	Verify {
		#[command(flatten)]
		selection: Selection,
	},
}

/// Which declared families a `fonts` command looks at.
#[derive(Args)]
struct Selection {
	/// Take the families from one installed stylesheet.
	#[arg(long = "style", value_name = "ID")]
	style: Option<String>,
	/// Take the families from a stylesheet file instead of the installed ones.
	#[arg(long = "file", value_name = "FILE.mvss.toml")]
	file: Option<PathBuf>,
}

const AFTER_HELP: &str = "\
Keyboard: Ctrl+N new window · Ctrl+O open · Ctrl+P quick open · Ctrl+B outline · Ctrl+T new page · Ctrl+E export
          Ctrl+ , settings · Ctrl+ +/- font size · Ctrl+[ / ] column width
          Ctrl+L alignment · Ctrl+H hyphenation

Fonts: --fonts DIR adds a directory of font files and may be repeated.
       --ignore-system-fonts shapes with those directories alone, so the
       fonts installed on the machine cannot change the result.
       A stylesheet's [[font-family]] tables offer families to download;
       run `markview fonts list` to see them and `markview fonts download`
       to fetch what is missing. The reader downloads from its Fonts page.

Images: local files, file:, http(s): and data: URIs; bitmap and SVG.
        An image alone in its block is centered, otherwise it is inline.
        Animated images show their first frame; --offline blocks the network.
";

pub(crate) fn arguments() -> Result<Option<LaunchOptions>> {
	parse_arguments(std::env::args_os().skip(1))
}

/// Whether `value` reads as an RFC 3066 language tag: letters, digits, and
/// hyphens, starting and ending with an alphanumeric subtag.
fn is_language_tag(value: &str) -> bool {
	!value.is_empty()
		&& value.len() <= 64
		&& !value.starts_with('-')
		&& !value.ends_with('-')
		&& !value.contains("--")
		&& value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
		&& value
			.chars()
			.next()
			.is_some_and(|c| c.is_ascii_alphabetic())
}

/// The old flag form a subcommand replaced, with what to write instead.
fn legacy_hint(args: &[OsString]) -> Option<String> {
	for arg in args {
		let text = arg.to_string_lossy();
		let sub = match text.as_ref() {
			"--render" => "render",
			"--pdf" => "pdf",
			"--bench" => "bench",
			"--bench-latency" => "latency",
			"--smoke-test" => "smoke",
			_ => continue,
		};
		#[cfg(not(feature = "diagnostics"))]
		if matches!(sub, "bench" | "latency" | "smoke") {
			continue;
		}
		return Some(format!(
			"{text} is a subcommand now: write `markview {sub} FILE ...`; run `markview {sub} --help`"
		));
	}
	None
}

fn cli_command() -> clap::Command {
	let mut command = Cli::command();
	if markview_platform::desktop_cli() {
		command = command
			.arg(
				clap::Arg::new("new_window")
					.long("new-window")
					.global(true)
					.action(clap::ArgAction::SetTrue)
					.help(
						"Open a new window even when single-instance mode is enabled",
					),
			)
			.arg(
				clap::Arg::new("foreground")
					.long("foreground")
					.global(true)
					.action(clap::ArgAction::SetTrue)
					.help(
						"Keep the reader attached to the terminal until its window closes",
					),
			)
			.arg(
				clap::Arg::new("background_child")
					.long("background-child")
					.global(true)
					.hide(true)
					.action(clap::ArgAction::SetTrue),
			);
	}
	command
}

fn parse_arguments(
	args: impl IntoIterator<Item = OsString>,
) -> Result<Option<LaunchOptions>> {
	let args: Vec<OsString> = args.into_iter().collect();
	if let Some(hint) = legacy_hint(&args) {
		bail!("{hint}");
	}
	let mut command = cli_command();
	let matches = match command.try_get_matches_from_mut(
		std::iter::once(OsString::from("markview")).chain(args),
	) {
		Ok(matches) => matches,
		Err(error)
			if matches!(
				error.kind(),
				clap::error::ErrorKind::DisplayHelp
					| clap::error::ErrorKind::DisplayVersion
			) =>
		{
			let _ = error.print();
			return Ok(None);
		}
		Err(error) => bail!("{}", error.to_string().trim_end()),
	};
	if let Some((subcommand, _)) = matches.subcommand()
		&& let Some(arg) = command.get_arguments().find(|arg| {
			!arg.is_global_set()
				&& matches.value_source(arg.get_id().as_str())
					== Some(clap::parser::ValueSource::CommandLine)
		}) {
		bail!(
			"{arg} is a reader argument; put subcommand arguments after `{subcommand}`; run `markview {subcommand} --help`"
		);
	}
	let cli = Cli::from_arg_matches(&matches)?;
	let mut out = LaunchOptions {
		offline: cli.offline,
		foreground: markview_platform::desktop_cli()
			&& matches.get_flag("foreground"),
		background_child: markview_platform::desktop_cli()
			&& matches.get_flag("background_child"),
		new_window: markview_platform::desktop_cli()
			&& matches.get_flag("new_window"),
		// A forwarded launch never draws. A local window selects its
		// sheet in `configure_reading` before constructing the app.
		..if cli.command.is_none() {
			LaunchOptions::with_options(LayoutOptions::with_stylesheet(
				Default::default(),
			))
		} else {
			LaunchOptions::default()
		}
	};
	out.path = cli.file;
	apply_screen_reading(&mut out, &cli.reading)?;
	if let Some(command) = cli.command {
		apply_command(&mut out, command)?;
	}
	finish(out)
}

fn apply_command(out: &mut LaunchOptions, command: Command) -> Result<()> {
	match command {
		Command::Export(command) => {
			out.mode = Mode::Export;
			command.reading.apply(out)?;
			out.export_command = Some(command);
			Ok(())
		}
		Command::Web { url, reading } => {
			out.path = None;
			out.web_url = Some(url);
			apply_screen_reading(out, &reading)
		}
		Command::Render(args) => apply_render_command(out, args),
		#[cfg(feature = "diagnostics")]
		Command::Smoke(args) => {
			out.mode = Mode::Smoke;
			out.path = Some(args.file);
			out.output = args.output;
			apply_screen_reading(out, &args.reading)
		}
		#[cfg(feature = "diagnostics")]
		Command::Bench(args) => {
			out.mode = Mode::Bench;
			out.path = Some(args.file);
			out.output = args.output;
			out.iterations = args.iterations.clamp(1, 10_000);
			apply_bench_reading(out, args.scale, &args.reading)
		}
		#[cfg(feature = "diagnostics")]
		Command::Latency(args) => {
			out.mode = Mode::Latency;
			out.path = Some(args.file);
			out.output = args.output;
			out.iterations = args.iterations.clamp(1, 10_000);
			apply_bench_reading(out, args.scale, &args.reading)
		}
		Command::Pdf(args) => apply_pdf_command(out, args),
		Command::Ss { action } => {
			match action {
				SsAction::List => {
					out.mode = Mode::StylesheetList;
					out.list_stylesheets = true;
				}
				SsAction::Install { file, force } => {
					out.install = Some((file, force))
				}
				SsAction::Validate { file } => out.validate = Some(file),
			}
			Ok(())
		}
		Command::Fonts { action } => {
			out.mode = Mode::Fonts;
			out.fonts = Some(fonts_command(action));
			Ok(())
		}
	}
}

fn fonts_command(action: FontsAction) -> FontsCommand {
	match action {
		FontsAction::Catalog {
			selection,
			destination,
		} => FontsCommand::Catalog {
			style: selection.style,
			file: selection.file,
			destination,
		},
		FontsAction::List { selection, all } => FontsCommand::List {
			style: selection.style,
			file: selection.file,
			all,
		},
		FontsAction::Download {
			families,
			selection,
			force,
			dry_run,
			jobs,
			output,
		} => FontsCommand::Download {
			style: selection.style,
			file: selection.file,
			families,
			force,
			dry_run,
			jobs: jobs.clamp(1, 64),
			output,
		},
		FontsAction::Path => FontsCommand::Path,
		FontsAction::Verify { selection } => FontsCommand::Verify {
			style: selection.style,
			file: selection.file,
		},
	}
}

fn apply_screen_reading(
	out: &mut LaunchOptions,
	reading: &ScreenReading,
) -> Result<()> {
	apply_reading(out, &reading.reading)?;
	if reading.dark {
		out.theme = Some(Theme::Dark);
		out.overrides.push(Setting::Theme);
	}
	if reading.light {
		out.theme = Some(Theme::Light);
		out.overrides.push(Setting::Theme);
	}
	if let Some(width) = reading.width {
		check_number("--width", width)?;
		out.width = (width as u32).clamp(320, 8192);
	}
	if let Some(height) = reading.height {
		check_number("--height", height)?;
		out.height = (height as u32).clamp(240, 8192);
	}
	if let Some(column) = reading.column {
		check_number("--column", column)?;
		out.options.width = column.clamp(240.0, 1600.0);
		out.overrides.push(Setting::Width);
	}
	Ok(())
}

#[cfg(feature = "diagnostics")]
fn apply_bench_reading(
	out: &mut LaunchOptions,
	scale: Option<f32>,
	reading: &ScreenReading,
) -> Result<()> {
	if let Some(scale) = scale {
		check_number("--scale", scale)?;
		out.scale = scale.clamp(0.5, 4.0);
	}
	apply_screen_reading(out, reading)
}

fn apply_render_command(
	out: &mut LaunchOptions,
	args: RenderArgs,
) -> Result<()> {
	out.mode = Mode::Render;
	args.notes.apply(out);
	out.path = Some(args.file);
	out.output = Some(args.output);
	if let Some(scale) = args.scale {
		check_number("--scale", scale)?;
		out.scale = scale.clamp(0.5, 4.0);
	}
	if let Some(scroll) = args.scroll {
		check_number("--scroll", scroll)?;
		out.scroll = scroll;
	}
	apply_screen_reading(out, &args.reading)
}

fn apply_pdf_command(out: &mut LaunchOptions, args: PdfArgs) -> Result<()> {
	out.mode = Mode::Pdf;
	args.notes.apply(out);
	out.security = crate::security::Security::local(args.document_trust);
	for path in args.allow_local_image {
		out.security.grant(crate::security::Resource::File(
			std::fs::canonicalize(&path).with_context(|| {
				format!("Cannot resolve authorized image {}", path.display())
			})?,
		));
	}
	for resource in args.allow_network {
		out.security.grant(resource);
	}
	out.path = Some(args.file);
	out.output = Some(args.output);
	out.links = !args.no_links;
	out.watch = args.watch;
	out.page.landscape = args.landscape.then_some(true);
	if let Some(paper) = args.paper {
		out.page.paper = Some(paper);
	}
	if let Some(margin) = args.margin {
		out.page.margin = Some(parse_margin(&margin)?);
	}
	for (slot, value) in [
		(0, args.header_left),
		(1, args.header),
		(2, args.header_right),
	] {
		if let Some(value) = value {
			out.page.header[slot] = Some(value);
		}
	}
	for (slot, value) in [
		(0, args.footer_left),
		(1, args.footer),
		(2, args.footer_right),
	] {
		if let Some(value) = value {
			out.page.footer[slot] = Some(value);
		}
	}
	out.page.validate()?;
	out.metadata.title = args.title;
	out.metadata.authors = args
		.author
		.into_iter()
		.filter(|name| !name.trim().is_empty())
		.collect();
	out.metadata.subject = args.subject;
	out.metadata.keywords = args
		.keywords
		.unwrap_or_default()
		.split(',')
		.map(|word| word.trim())
		.filter(|word| !word.is_empty())
		.map(str::to_owned)
		.collect();
	if let Some(language) = args.language {
		if !is_language_tag(&language) {
			bail!(
				"Invalid language {language:?}; use an RFC 3066 tag such as en, zh-CN or ja"
			);
		}
		out.metadata.language = Some(language);
	}
	out.metadata.creator = args.creator;
	args.reading.apply(out)
}

fn apply_reading(out: &mut LaunchOptions, reading: &Reading) -> Result<()> {
	for id in &reading.style {
		crate::stylesheet::validate_id(id)?;
	}
	if !reading.style.is_empty() {
		out.style = Some(reading.style.clone());
		out.overrides.push(Setting::Theme);
	}
	apply_reading_typography(out, reading)?;
	if let Some(name) = &reading.cjk_type {
		out.cjk_type = Some(
			markview_layout::style::CjkType::from_name(name).with_context(
				|| format!("Invalid CJK type {name}; use SC, TC, JP or none"),
			)?,
		);
		out.overrides.push(Setting::CjkType);
	}
	if reading.left {
		out.options.justify = false;
		out.overrides.push(Setting::Justify);
	}
	if reading.no_hyphens {
		out.options.hyphenate = false;
		out.overrides.push(Setting::Hyphenate);
	}
	if reading.greedy {
		out.options.greedy = true;
	}
	Ok(())
}

fn apply_reading_typography(
	out: &mut LaunchOptions,
	reading: &Reading,
) -> Result<()> {
	crate::fonts::validate_directories(&reading.fonts)?;
	for directory in &reading.fonts {
		out.options.fonts.directories.push(directory.clone());
	}
	if reading.ignore_system_fonts {
		out.options.fonts.ignore_system_fonts = true;
	}
	if let Some(size) = reading.font_size {
		out.options.font_size = if matches!(out.mode, Mode::Pdf | Mode::Export)
		{
			crate::export::config::validate_font_size(size)?;
			size
		} else {
			check_number("--font-size", size)?;
			size.clamp(10.0, 40.0)
		};
		out.overrides.push(Setting::FontSize);
	}
	if let Some(indent) = reading.paragraph_indent {
		out.options.paragraph_indent =
			if matches!(out.mode, Mode::Pdf | Mode::Export) {
				crate::export::config::validate_indent(indent)?;
				indent
			} else {
				check_number("--paragraph-indent", indent)?;
				indent.clamp(0.0, 4.0)
			};
		out.overrides.push(Setting::ParagraphIndent);
	}
	Ok(())
}

fn check_number(flag: &str, value: f32) -> Result<()> {
	if !value.is_finite() || value < 0.0 {
		bail!("Invalid value for {flag}");
	}
	Ok(())
}

/// Millimetres: one value for every side, two for vertical and horizontal, or
/// four for top, right, bottom and left.
fn parse_margin(value: &str) -> Result<[f32; 4]> {
	let numbers: Vec<f32> = value
		.split([',', ' ', '\t'])
		.filter(|part| !part.is_empty())
		.map(|part| part.parse::<f32>())
		.collect::<Result<_, _>>()
		.context("Invalid margin")?;
	let margin = match numbers.as_slice() {
		[all] => [*all; 4],
		[vertical, horizontal] => {
			[*vertical, *horizontal, *vertical, *horizontal]
		}
		[top, right, bottom, left] => [*top, *right, *bottom, *left],
		_ => bail!("--margin takes 1, 2 or 4 millimetres: --margin 20,25"),
	};
	crate::export::config::validate_margin(&margin)?;
	Ok(margin)
}

pub(crate) fn network_grant(
	value: &str,
) -> Result<crate::security::Resource, String> {
	use crate::security::{AddressClass, Resource};
	let (class, origin) = value.split_once('=').ok_or("Use CLASS=ORIGIN")?;
	let class = match class {
		"private" => AddressClass::Private,
		"loopback" => AddressClass::Loopback,
		"link-local" => AddressClass::LinkLocal,
		_ => return Err("Use private, loopback or link-local".into()),
	};
	let url = crate::web_page::validate_url(origin)
		.map_err(|error| error.to_string())?;
	crate::net::validate_url(&url, "Resource")
		.map_err(|error| error.to_string())?;
	if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
		return Err(
			"A grant requires an origin without a path, query or fragment"
				.into(),
		);
	}
	Ok(Resource::Network {
		origin: url.origin().ascii_serialization(),
		class,
	})
}

/// The checks that depend on the whole command, once every option is known.
fn finish(mut out: LaunchOptions) -> Result<Option<LaunchOptions>> {
	if out.style.is_some() && out.theme.is_some() {
		bail!("--style conflicts with --light and --dark");
	}
	// A drawing run shapes with the personal download directory, so an export
	// matches the reader on the same machine; a pinned run keeps its set.
	if out.mode.uses_personal_fonts()
		&& !matches!(out.mode, Mode::Pdf | Mode::Export)
	{
		crate::fonts::join_download_directory(
			&mut out.options.fonts,
			crate::fonts::directory(),
		);
	}
	// Paper is set at 12 pt unless the command line names a size; the reader
	// and the other diagnostic modes keep their own default.
	if matches!(out.mode, Mode::Pdf | Mode::Export)
		&& !out.overrides.contains(&Setting::FontSize)
	{
		out.options.font_size = ExportSettings::DEFAULT_FONT_SIZE_PX;
	}
	if matches!(
		out.mode,
		Mode::Window | Mode::StylesheetList | Mode::Fonts | Mode::Export
	) {
		return Ok(Some(out));
	}
	validate_file_mode(&out)?;
	Ok(Some(out))
}

fn validate_file_mode(out: &LaunchOptions) -> Result<()> {
	if out.path.is_none() {
		bail!("This mode requires a Markdown file");
	}
	if out.mode == Mode::Render && out.output.is_none() {
		bail!("render requires --output preview.png");
	}
	if out.mode == Mode::Pdf {
		if out.output.is_none() {
			bail!("pdf requires --output out.pdf");
		}
		if out.watch
			&& out
				.path
				.as_deref()
				.zip(out.output.as_deref())
				.is_some_and(|(path, output)| same_target(path, output))
		{
			bail!("--watch cannot write the PDF over the document it watches");
		}
	} else if out.watch {
		bail!("--watch re-exports on every save; it applies to pdf");
	}
	Ok(())
}

/// Whether two paths name the same file once the filesystem resolves them:
/// absolute and relative spellings, `.` and `..`, and directory symlinks all
/// collapse to one answer, so an output cannot overwrite its own document.
fn same_target(a: &std::path::Path, b: &std::path::Path) -> bool {
	resolved(a) == resolved(b)
}

/// The real path `path` names, resolving symlinks and `.`/`..` for every
/// component the filesystem can. A path that does not exist yet, which is the
/// normal case for an output, is resolved through its nearest existing
/// ancestor; a tail that is missing anywhere is folded lexically.
fn resolved(path: &std::path::Path) -> std::path::PathBuf {
	use std::path::Component;
	let absolute = if path.is_absolute() {
		path.to_owned()
	} else {
		std::env::current_dir().unwrap_or_default().join(path)
	};
	// Fold the tail into the nearest ancestor the filesystem can resolve. A
	// `..` must not stop the search: macOS spells its temporary directory
	// through the `/var` symlink, so canonicalizing the prefix even when the
	// missing tail steps back is what makes `/var/...` and `/private/var/...`
	// one path.
	let mut tail: Vec<Component> = Vec::new();
	let mut at = absolute.as_path();
	loop {
		if let Ok(real) = std::fs::canonicalize(at) {
			let mut out = real;
			for part in tail.iter().rev() {
				match part {
					Component::CurDir => {}
					Component::ParentDir => {
						out.pop();
					}
					other => out.push(other.as_os_str()),
				}
			}
			return normalize(&out);
		}
		match at.components().next_back() {
			Some(part @ (Component::ParentDir | Component::Normal(_))) => {
				tail.push(part);
				at = at.parent().unwrap_or(std::path::Path::new(""));
			}
			_ => return normalize(&absolute),
		}
	}
}

/// Lexical `.`/`..` folding, for the part of a path that does not exist.
fn normalize(path: &std::path::Path) -> std::path::PathBuf {
	use std::path::Component;
	let mut out = std::path::PathBuf::new();
	for part in path.components() {
		match part {
			Component::CurDir => {}
			Component::ParentDir => {
				out.pop();
			}
			other => out.push(other.as_os_str()),
		}
	}
	out
}

impl LaunchOptions {
	pub(crate) fn export_config(&self) -> crate::export::Config {
		crate::export::Config {
			styles: self.style.clone().unwrap_or_default(),
			style_file: self.export_style_file.clone(),
			font_files: self.export_font_files.clone(),
			cjk: self.cjk_type.unwrap_or(markview_layout::style::CjkType::Sc),
			options: self.options.clone(),
			page: self.page.clone(),
			workspace: self.workspace.clone(),
			footnotes: self.footnotes,
			..Default::default()
		}
	}

	pub(crate) fn pdf_request(&self) -> Result<PdfRequest> {
		let mut request = self.export_config().prepare()?.pdf_request(
			self.path
				.clone()
				.context("PDF export requires a document")?,
			self.output
				.clone()
				.context("pdf requires --output out.pdf")?,
			self.offline,
		);
		request.security = self.security.clone();
		request.metadata = self.metadata.clone();
		request.links = self.links;
		Ok(request)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::path::Path;

	fn parse(args: &[&str]) -> LaunchOptions {
		parse_arguments(args.iter().map(OsString::from))
			.unwrap()
			.expect("a command")
	}

	/// The measurement subcommands exist only in a `diagnostics` build.
	fn diagnostic_commands() -> Vec<Vec<&'static str>> {
		if cfg!(feature = "diagnostics") {
			vec![
				vec!["smoke", "a.md"],
				vec!["bench", "a.md"],
				vec!["latency", "a.md"],
			]
		} else {
			Vec::new()
		}
	}

	#[test]
	fn version_names_the_commit_it_was_built_from() {
		let error = Cli::try_parse_from(["markview", "--version"])
			.err()
			.expect("--version exits early");
		assert_eq!(error.kind(), clap::error::ErrorKind::DisplayVersion);
		let text = error.to_string();
		assert!(text.contains(env!("CARGO_PKG_VERSION")), "{text}");
		assert!(text.contains(env!("MARKVIEW_COMMIT")), "{text}");
	}

	#[test]
	fn reader_foreground_flag_works_for_empty_files_and_web_launches() {
		if !markview_platform::desktop_cli() {
			return;
		}
		for command in [
			vec![],
			vec!["notes.md"],
			vec!["web", "https://example.org/article"],
		] {
			let args = parse(&command);
			assert!(args.mode == Mode::Window);
			assert!(!args.foreground && !args.background_child);
			let mut foreground = command.clone();
			foreground.push("--foreground");
			assert!(parse(&foreground).foreground);
			let mut child = vec!["--background-child"];
			child.extend(command);
			assert!(parse(&child).background_child);
			child.push("--new-window");
			let args = parse(&child);
			assert!(args.new_window && args.background_child);
		}
		assert!(
			parse(&["--foreground", "web", "https://example.org"]).foreground
		);
	}

	#[test]
	fn web_command_defers_loading_errors_to_the_reader() {
		let args = parse(&["web", "https://example.org/article", "--dark"]);
		assert!(args.mode == Mode::Window);
		assert_eq!(
			args.web_url.as_deref(),
			Some("https://example.org/article")
		);
		assert!(args.path.is_none());
		assert_eq!(args.theme, Some(Theme::Dark));
		for url in [
			"file:///tmp/article.html",
			"not-a-url",
			"https://example.org",
		] {
			let args = parse(&["web", url, "--offline"]);
			assert_eq!(args.web_url.as_deref(), Some(url));
			assert!(args.offline);
			assert!(args.mode == Mode::Window);
		}
	}

	#[test]
	fn only_image_export_modes_wrap_code_blocks_by_default() {
		assert!(Mode::Render.wraps_code_blocks());
		assert!(Mode::Smoke.wraps_code_blocks());
		assert!(Mode::Pdf.wraps_code_blocks());
		assert!(!Mode::Window.wraps_code_blocks());
		assert!(!Mode::Bench.wraps_code_blocks());
	}

	#[test]
	fn drawing_modes_shape_with_the_personal_download_directory() {
		for mode in [
			Mode::Window,
			Mode::Render,
			Mode::Smoke,
			Mode::Pdf,
			Mode::Export,
		] {
			assert!(mode.uses_personal_fonts());
		}
		for mode in [
			Mode::Bench,
			Mode::Latency,
			Mode::StylesheetList,
			Mode::Fonts,
		] {
			assert!(!mode.uses_personal_fonts());
		}
		// A drawing run folds the directory in where this machine has one.
		let args = parse(&["pdf", "a.md", "--output", "out.pdf"]);
		let fonts = args.export_config().prepare().unwrap().options.fonts;
		match crate::fonts::directory() {
			Some(dir) if dir.is_dir() => {
				assert!(fonts.directories.contains(&dir));
			}
			_ => assert!(fonts.directories.is_empty()),
		}
		// A pinned run keeps exactly the set it named.
		let args = parse(&[
			"pdf",
			"a.md",
			"--output",
			"out.pdf",
			"--ignore-system-fonts",
		]);
		assert!(args.options.fonts.ignore_system_fonts);
		assert!(args.options.fonts.directories.is_empty());
	}

	#[test]
	fn a_bare_path_opens_the_reader_with_its_options() {
		let args = parse(&[
			"notes.md",
			"--style",
			"dark",
			"--font-size",
			"23",
			"--column",
			"700",
			"--offline",
			"--no-hyphens",
		]);
		assert!(args.mode == Mode::Window);
		assert_eq!(args.path.as_deref(), Some(Path::new("notes.md")));
		assert!(args.offline);
		assert_eq!(args.style, Some(vec!["dark".to_string()]));
		assert_eq!(args.options.font_size, 23.0);
		assert_eq!(args.options.width, 700.0);
		assert!(!args.options.hyphenate);
		// Each flag records that the command line spoke for one setting; the
		// order they were written in is not part of the answer.
		let mut overrides = args.overrides.clone();
		overrides.sort_by_key(|setting| format!("{setting:?}"));
		assert_eq!(
			overrides,
			vec![
				Setting::FontSize,
				Setting::Hyphenate,
				Setting::Theme,
				Setting::Width
			]
		);
		// Nothing to read is still a valid launch.
		assert!(parse(&[]).path.is_none());
		assert!(parse(&["notes.md"]).overrides.is_empty());
	}

	#[test]
	fn measurement_subcommands_follow_the_diagnostics_feature() {
		for name in ["bench", "latency", "smoke"] {
			assert_eq!(
				cli_command().find_subcommand(name).is_some(),
				cfg!(feature = "diagnostics"),
				"{name}"
			);
		}
	}

	#[test]
	fn a_legacy_mode_flag_names_the_subcommand_that_replaced_it() {
		let mut cases = vec![("--render", "render"), ("--pdf", "pdf")];
		if cfg!(feature = "diagnostics") {
			cases.extend([
				("--bench", "bench"),
				("--bench-latency", "latency"),
				("--smoke-test", "smoke"),
			]);
		}
		for (flag, sub) in cases {
			let text = match parse_arguments([flag, "a.md"].map(OsString::from))
			{
				Ok(_) => panic!("{flag} is rejected"),
				Err(error) => format!("{error:#}"),
			};
			assert!(text.contains(sub), "{text}");
			assert!(text.contains("subcommand"), "{text}");
		}
	}

	#[test]
	fn file_exports_accept_obsidian_and_a_note_workspace() {
		for (command, output) in [("render", "out.png"), ("pdf", "out.pdf")] {
			assert!(!parse(&[command, "source.md", "-o", output]).options.ofm);
			let options = parse(&[
				command,
				"source.md",
				"-o",
				output,
				"--markdown-flavor",
				"obsidian",
				"--workspace",
				"vault",
			]);
			assert!(options.options.ofm);
			assert!(options.options.highlight_marks);
			assert_eq!(options.options.codeblock_theme_override, None);
			assert_eq!(options.workspace.as_deref(), Some(Path::new("vault")));
		}
	}

	#[test]
	fn render_needs_a_document_and_an_output() {
		let args = parse(&[
			"render",
			"a.md",
			"--output",
			"preview.png",
			"--scale",
			"2",
			"--dark",
		]);
		assert!(args.mode == Mode::Render);
		assert_eq!(args.output.as_deref(), Some(Path::new("preview.png")));
		assert_eq!(args.scale, 2.0);
		assert!(args.theme == Some(Theme::Dark));
		assert!(
			parse_arguments(["render", "a.md"].map(OsString::from)).is_err(),
			"an image needs somewhere to go"
		);
		assert!(
			parse_arguments(["render"].map(OsString::from)).is_err(),
			"an image needs a document"
		);
	}

	#[test]
	fn reader_themes_are_not_pdf_options() {
		let mut command = cli_command();
		let help = command
			.find_subcommand_mut("pdf")
			.unwrap()
			.render_long_help()
			.to_string();
		assert!(help.contains("--style"));
		for (flag, theme) in
			[("--dark", Theme::Dark), ("--light", Theme::Light)]
		{
			assert!(!help.contains(flag), "{help}");
			let error = Cli::try_parse_from([
				"markview", "pdf", "a.md", "-o", "out.pdf", flag,
			])
			.err()
			.expect("PDF rejects reader themes during argument parsing");
			assert_eq!(error.kind(), clap::error::ErrorKind::UnknownArgument);
			assert!(
				parse_arguments(
					[flag, "pdf", "a.md", "-o", "out.pdf"].map(OsString::from)
				)
				.is_err()
			);
			let mut commands =
				vec![vec!["a.md"], vec!["render", "a.md", "-o", "out.png"]];
			commands.extend(diagnostic_commands());
			for mut args in commands {
				args.push(flag);
				assert!(parse(&args).theme == Some(theme), "{args:?}");
			}
		}
		let args = parse(&["pdf", "a.md", "-o", "out.pdf", "--style", "print"]);
		assert_eq!(args.style, Some(vec!["print".to_string()]));
		assert!(args.theme.is_none());
	}

	#[test]
	fn geometry_and_scroll_options_only_appear_where_used() {
		let mut commands = vec![
			(
				vec!["pdf", "a.md", "-o", "out.pdf"],
				vec!["--width", "--height", "--column", "--scroll"],
			),
			(vec![], vec!["--scroll"]),
		];
		commands.extend(
			diagnostic_commands()
				.into_iter()
				.map(|command| (command, vec!["--scroll"])),
		);
		for (command, flags) in commands {
			let mut args = vec!["markview"];
			args.extend(&command);
			args.push("--help");
			let help = Cli::try_parse_from(&args).err().unwrap().to_string();
			args.pop();
			for flag in flags {
				assert!(!help.contains(flag), "{help}");
				let error = Cli::try_parse_from(
					args.iter().copied().chain([flag, "500"]),
				)
				.err()
				.expect("unsupported option");
				assert_eq!(
					error.kind(),
					clap::error::ErrorKind::UnknownArgument
				);
			}
		}
		let mut commands = vec![
			vec!["a.md"],
			vec!["render", "a.md", "-o", "out.png", "--scroll", "250"],
		];
		commands.extend(diagnostic_commands());
		for mut args in commands {
			args.extend([
				"--width", "900", "--height", "600", "--column", "500",
			]);
			let parsed = parse(&args);
			assert_eq!(
				(parsed.width, parsed.height, parsed.options.width),
				(900, 600, 500.0)
			);
			assert_eq!(
				parsed.scroll,
				if parsed.mode == Mode::Render {
					250.0
				} else {
					0.0
				}
			);
		}
	}

	#[test]
	fn reader_arguments_cannot_leak_into_subcommands() {
		let mut commands = vec![
			vec!["pdf", "a.md", "-o", "out.pdf"],
			vec!["render", "a.md", "-o", "out.png"],
			vec!["ss", "list"],
			vec!["fonts", "list"],
		];
		commands.extend(diagnostic_commands());
		for command in commands {
			for prefix in [
				vec!["--dark"],
				vec!["--width", "900"],
				vec!["--font-size", "20"],
				vec!["--style", "light"],
				vec!["other.md"],
			] {
				let error = parse_arguments(
					prefix.iter().chain(&command).map(OsString::from),
				)
				.err()
				.expect("reader arguments belong to the reader");
				assert!(
					error
						.to_string()
						.contains("put subcommand arguments after"),
					"{error}"
				);
			}
			for position in 0..=command.len() {
				if position > 0 && command[position - 1] == "-o" {
					continue;
				}
				let mut args = command.clone();
				args.insert(position, "--offline");
				assert!(parse(&args).offline, "{args:?}");
			}
		}
	}

	#[test]
	fn pdf_takes_a_page_furniture_and_metadata() {
		let args = parse(&[
			"pdf",
			"a.md",
			"--output",
			"out.pdf",
			"--paper",
			"letter",
			"--landscape",
			"--margin",
			"10,15",
			"--header-left",
			"Draft",
			"--footer",
			"{page}/{pages}",
			"--no-links",
			"--footnotes",
			"page-bottom",
			"--title",
			"A paper",
			"--author",
			"Ada",
			"--author",
			"Grace",
			"--subject",
			"Testing",
			"--keywords",
			"markdown, typography",
			"--language",
			"zh-CN",
			"--creator",
			"Editor",
		]);
		assert!(args.mode == Mode::Pdf);
		let args = args.pdf_request().unwrap();
		assert_eq!(args.path, PathBuf::from("a.md"));
		assert_eq!(args.output, PathBuf::from("out.pdf"));
		assert_eq!(
			args.options.stylesheet.page().size.as_deref(),
			Some("letter")
		);
		assert_eq!(args.options.stylesheet.page().landscape, Some(true));
		assert_eq!(
			args.options.stylesheet.page().margin,
			Some(vec![10.0, 15.0, 10.0, 15.0])
		);
		assert_eq!(
			args.options.stylesheet.page().header_left.as_deref(),
			Some("Draft")
		);
		assert_eq!(
			args.options.stylesheet.page().header_center.as_deref(),
			Some("")
		);
		assert_eq!(
			args.options.stylesheet.page().footer_center.as_deref(),
			Some("{page}/{pages}")
		);
		assert!(!args.links);
		assert_eq!(
			args.footnotes,
			markview_layout::paginate::FootnotePlacement::PageBottom
		);
		assert_eq!(args.metadata.title.as_deref(), Some("A paper"));
		assert_eq!(args.metadata.authors, ["Ada", "Grace"]);
		assert_eq!(args.metadata.subject.as_deref(), Some("Testing"));
		assert_eq!(args.metadata.keywords, ["markdown", "typography"]);
		assert_eq!(args.metadata.language.as_deref(), Some("zh-CN"));
		assert_eq!(args.metadata.creator.as_deref(), Some("Editor"));
		// Paper is 12 pt unless the command line names a size.
		assert_eq!(
			args.options.font_size,
			ExportSettings::DEFAULT_FONT_SIZE_PX
		);
	}

	#[test]
	fn pdf_footnotes_default_to_endnotes() {
		let args = parse(&["pdf", "a.md", "-o", "o.pdf"]);
		assert_eq!(
			args.pdf_request().unwrap().footnotes,
			markview_layout::paginate::FootnotePlacement::Endnotes
		);
	}

	#[test]
	fn the_page_flags_are_validated() {
		for bad in [
			vec!["pdf", "a.md", "-o", "o.pdf", "--footnotes", "bogus"],
			vec!["pdf", "a.md", "-o", "o.pdf", "--paper", "huge"],
			vec!["pdf", "a.md", "-o", "o.pdf", "--margin", "1,2,3"],
			vec!["pdf", "a.md", "-o", "o.pdf", "--margin", "-4"],
			vec!["pdf", "a.md", "-o", "o.pdf", "--header", "{nope}"],
			vec!["pdf", "a.md", "-o", "o.pdf", "--language", "-x"],
			vec!["pdf", "a.md", "--paper", "a4"],
			vec!["pdf", "a.md", "-o", "o.pdf", "--dark"],
		] {
			assert!(
				parse_arguments(bad.iter().map(OsString::from)).is_err(),
				"{bad:?}"
			);
		}
	}

	#[test]
	fn watch_re_exports_a_pdf_but_never_over_its_own_document() {
		let dir = crate::test_support::TestDir::new();
		let document = dir.path().join("a.md");
		std::fs::write(&document, "# a\n").unwrap();
		let args = parse(&[
			"pdf",
			document.to_str().unwrap(),
			"--output",
			dir.path().join("out.pdf").to_str().unwrap(),
			"--watch",
		]);
		assert!(args.watch);
		assert!(same_target(&document, &dir.path().join("sub/../a.md")));
		assert!(!same_target(&document, &dir.path().join("out.pdf")));
	}

	#[test]
	fn font_flags_choose_which_faces_are_loaded() {
		let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
		let fonts = root.join("crates/markview-layout/tests/fonts");
		let args = parse(&[
			"a.md",
			"--fonts",
			fonts.to_str().unwrap(),
			"--ignore-system-fonts",
		]);
		assert!(args.options.fonts.ignore_system_fonts);
		assert_eq!(args.options.fonts.directories, vec![fonts]);
		assert!(args.overrides.is_empty());
		assert!(
			parse_arguments(
				["a.md", "--fonts", "/nonexistent"].map(OsString::from)
			)
			.is_err()
		);
		assert!(
			parse_arguments(["a.md", "--fonts"].map(OsString::from)).is_err(),
			"a directory is required"
		);
	}

	#[test]
	fn cjk_type_is_parsed_case_insensitively() {
		for (name, expected) in [
			("sc", markview_layout::style::CjkType::Sc),
			("TC", markview_layout::style::CjkType::Tc),
			("Jp", markview_layout::style::CjkType::Jp),
			("none", markview_layout::style::CjkType::None),
		] {
			let args = parse(&["a.md", "--cjk-type", name]);
			assert_eq!(args.cjk_type, Some(expected), "{name}");
			assert_eq!(args.overrides, vec![Setting::CjkType], "{name}");
		}
		assert!(
			parse_arguments(
				["a.md", "--cjk-type", "klingon"].map(OsString::from)
			)
			.is_err()
		);
		assert!(
			parse_arguments(["a.md", "--cjk-type"].map(OsString::from))
				.is_err()
		);
	}

	#[cfg(feature = "diagnostics")]
	#[test]
	fn bench_keeps_its_iterations_and_output() {
		let args = parse(&[
			"bench",
			"a.md",
			"--iterations",
			"7",
			"--scale",
			"2",
			"-o",
			"m.json",
		]);
		assert!(args.mode == Mode::Bench);
		assert_eq!(args.iterations, 7);
		assert_eq!(args.scale, 2.0);
		assert_eq!(args.output.as_deref(), Some(Path::new("m.json")));
		assert!(!args.mode.wraps_code_blocks());

		let args = parse(&["latency", "a.md", "--iterations", "3"]);
		assert!(args.mode == Mode::Latency);
		assert_eq!(args.iterations, 3);
		assert!(!args.mode.wraps_code_blocks());
		assert!(
			parse_arguments(["bench"].map(OsString::from)).is_err(),
			"a benchmark needs a document"
		);
	}

	#[test]
	fn stylesheet_commands_are_independent() {
		let args = parse(&["ss", "list"]);
		assert!(matches!(args.mode, Mode::StylesheetList));
		assert!(args.list_stylesheets);
		assert!(args.path.is_none());

		let args = parse(&["ss", "validate", "a.mvss.toml"]);
		assert_eq!(args.validate.as_deref(), Some(Path::new("a.mvss.toml")));

		let args = parse(&["ss", "install", "a.mvss.toml", "--force"]);
		assert_eq!(args.install, Some((PathBuf::from("a.mvss.toml"), true)));
		assert!(parse_arguments(["ss"].map(OsString::from)).is_err());
	}

	#[test]
	fn fonts_commands_name_their_selection() {
		// No selector means every missing family.
		let args = parse(&["fonts", "download"]);
		assert!(args.mode == Mode::Fonts);
		assert_eq!(
			args.fonts,
			Some(FontsCommand::Download {
				style: None,
				file: None,
				families: Vec::new(),
				force: false,
				dry_run: false,
				jobs: 4,
				output: FontOutput::default(),
			})
		);
		// Named families, one stylesheet, and a re-download.
		let args = parse(&[
			"fonts",
			"download",
			"noto-serif",
			"--style",
			"paper",
			"--force",
			"--dry-run",
			"--jobs",
			"2",
		]);
		assert_eq!(
			args.fonts,
			Some(FontsCommand::Download {
				style: Some("paper".into()),
				file: None,
				families: vec!["noto-serif".into()],
				force: true,
				dry_run: true,
				jobs: 2,
				output: FontOutput::default(),
			})
		);
		// A draft stylesheet can be used without installing it.
		let args = parse(&["fonts", "list", "--file", "draft.mvss.toml"]);
		assert_eq!(
			args.fonts,
			Some(FontsCommand::List {
				style: None,
				file: Some(PathBuf::from("draft.mvss.toml")),
				all: false,
			})
		);
		let args = parse(&["fonts", "path"]);
		assert_eq!(args.fonts, Some(FontsCommand::Path));
		let args = parse(&["fonts", "verify"]);
		assert_eq!(
			args.fonts,
			Some(FontsCommand::Verify {
				style: None,
				file: None,
			})
		);
		assert!(parse_arguments(["fonts"].map(OsString::from)).is_err());
	}

	#[test]
	fn a_path_is_only_read_when_the_command_needs_one() {
		assert!(parse(&["ss", "list"]).path.is_none());
		assert!(parse(&["fonts", "path"]).path.is_none());
		assert_eq!(parse(&["a.md"]).path.as_deref(), Some(Path::new("a.md")));
	}

	#[test]
	fn same_target_resolves_equivalent_paths_to_one_file() {
		let dir = crate::test_support::TestDir::new();
		let file = dir.path().join("a.md");
		std::fs::write(&file, "# a\n").unwrap();
		assert!(same_target(&file, &dir.path().join("./a.md")));
		assert!(same_target(&file, &dir.path().join("sub/../a.md")));
		assert!(!same_target(&file, &dir.path().join("b.md")));
	}
	#[test]
	fn pdf_trust_and_grants_are_explicit_and_do_not_promote_mode() {
		use crate::security::{Origin, Trust};
		let dir = crate::test_support::TestDir::new();
		let image = dir.path().join("image.png");
		std::fs::write(&image, b"image").unwrap();
		let args = parse(&[
			"pdf",
			"article.md",
			"-o",
			"article.pdf",
			"--document-trust",
			"untrusted",
			"--allow-local-image",
			image.to_str().unwrap(),
			"--allow-network",
			"loopback=http://localhost:8080",
			"--offline",
		]);
		let request = args.pdf_request().unwrap();
		assert_eq!(request.security.origin, Origin::Local(Trust::Untrusted));
		assert!(
			request
				.security
				.check_file(&std::fs::canonicalize(&image).unwrap())
				.is_ok()
		);
		assert!(
			request
				.security
				.check_address(
					&url::Url::parse("http://localhost:8080/image").unwrap(),
					"127.0.0.1".parse().unwrap()
				)
				.is_ok()
		);
		assert!(
			request
				.security
				.check_address(
					&url::Url::parse("http://localhost:8081/image").unwrap(),
					"127.0.0.1".parse().unwrap()
				)
				.is_err()
		);
		for value in [
			"invalid=http://localhost:8080",
			"loopback=file:///tmp/image",
			"loopback=http://user:secret@localhost:8080",
			"loopback=http://localhost:22",
			"private=http://localhost:8080/image",
		] {
			assert!(network_grant(value).is_err());
		}
		assert_eq!(
			parse(&["pdf", "article.md", "-o", "article.pdf"])
				.security
				.origin
				.trust(),
			Trust::Trusted
		);
	}
	#[test]
	fn window_launch_defers_the_reader_style_only() {
		let plain = parse(&["notes.md"]);
		assert_eq!(
			*plain.options.stylesheet,
			markview_layout::style::Stylesheet::default()
		);
		let render = parse(&["render", "a.md", "-o", "o.png"]);
		assert_eq!(
			render.options.stylesheet,
			LayoutOptions::default().stylesheet
		);
	}
}
