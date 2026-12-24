use super::*;
use crate::state::{
	ChromeCommand, DocumentCommand, ExportCommand, SearchCommand,
};
use crate::{
	app::SendEvent,
	cli::{LaunchOptions, Mode},
};
use std::{fs, sync::mpsc, time::Duration};

#[derive(Clone)]
struct Proxy(mpsc::Sender<Event>);
impl SendEvent for Proxy {
	fn try_send(&self, event: Event) -> bool {
		self.0.send(event).is_ok()
	}
}

#[test]
#[cfg_attr(
	any(),
	markview::allow_raw_paths(
		reason = "Exercise raw symlink paths at the application entry point"
	)
)]
fn opening_a_raw_symlink_path_matches_the_tree_and_reuses_the_tab() {
	if !markview_platform::test_support::symlinks() {
		return;
	}
	let mut h = Harness::new();
	let alias = h.dir.path().join("alias");
	markview_platform::test_support::symlink(h.dir.path(), &alias).unwrap();
	let directory = tempfile::tempdir_in(&alias).unwrap();
	let raw = directory.path().join("note 中文.md");
	fs::write(&raw, "A note.").unwrap();
	let expected = raw.canonicalize().unwrap();
	assert_ne!(raw, expected);
	let tree = crate::app::folder::Tree::read(directory.path().into()).unwrap();
	h.app.open(raw);
	h.wait_images(0);
	assert_eq!(h.app.readers.session.path.as_ref(), Some(&expected));
	assert!(tree.entries.iter().any(|entry| entry.path == expected));
	h.app.open(expected);
	h.wait_images(0);
	assert_eq!(h.app.readers.entries().len(), 1);
}

struct Harness {
	app: App<Proxy>,
	events: mpsc::Receiver<Event>,
	dir: crate::test_support::TestDir,
}
impl Harness {
	fn new() -> Self {
		Self::with_offline(true)
	}

	fn with_offline(offline: bool) -> Self {
		let dir = crate::test_support::TestDir::new();
		for (name, color) in [
			("first.png", [255, 0, 255, 255]),
			("second.png", [0, 255, 0, 255]),
		] {
			image::RgbaImage::from_pixel(512, 512, image::Rgba(color))
				.save(dir.path().join(name))
				.unwrap();
		}
		fs::write(
			dir.path().join("diagram.svg"),
			br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="40" height="30" fill="#00ffff"/></svg>"##,
		)
		.unwrap();
		fs::write(
			dir.path().join("README.md"),
			format!(
				"![first](first.png)\n\n<img src=\"diagram.svg\" width=\"80\">{}",
				"\n\nReading paragraph.".repeat(50)
			),
		)
		.unwrap();
		fs::write(dir.path().join("README.zh-cn.md"), "![second](second.png)")
			.unwrap();
		let (tx, events) = mpsc::channel();
		let mut app = App::new(
			LaunchOptions {
				mode: Mode::Smoke,
				offline,
				width: 400,
				height: 300,
				options: crate::test_support::options(),
				..Default::default()
			},
			Proxy(tx),
		);
		app.preferences.values = Default::default();
		Self { app, events, dir }
	}

	fn open(&mut self, name: &str, count: usize) {
		self.app.open(self.dir.path().join(name));
		self.wait_images(count);
	}

	fn settle_folder(&mut self) {
		self.app.refresh_folder();
		let deadline = Instant::now() + Duration::from_secs(10);
		loop {
			let event = self
				.events
				.recv_timeout(
					deadline.saturating_duration_since(Instant::now()),
				)
				.expect("folder did not settle");
			if matches!(
				event,
				Event::FolderUpdated { .. } | Event::FolderLoaded { .. }
			) {
				self.app.handle_user_event(&StubLoop, event);
				if !self.app.folder.updating() {
					break;
				}
			}
		}
	}

	fn wait_images(&mut self, count: usize) {
		let deadline = Instant::now() + Duration::from_secs(10);
		while self.app.readers.session.layout_pending
			|| self
				.app
				.readers
				.session
				.display
				.snapshot
				.images
				.decoded()
				.len()
				!= count
		{
			let event = self
				.events
				.recv_timeout(
					deadline.saturating_duration_since(Instant::now()),
				)
				.expect("active tab images did not load");
			if let Event::Ready(update) = event
				&& update.version == self.app.readers.session.version
				&& Some(&update.path) == self.app.readers.session.path.as_ref()
				&& let Some(result) = update.result
			{
				let reader = result.unwrap();
				let viewport = self.app.viewport();
				if !self.app.readers.session.can_display(&reader, viewport) {
					continue;
				}
				self.app.readers.session.accept(
					reader,
					viewport,
					update.counts,
				);
				self.app.readers.session.displayed_version = update.version;
			}
		}
	}
}

struct StubLoop;
impl crate::app::window::Loop for StubLoop {
	fn exit(&self) {}
}

fn open_observed_folder(h: &mut Harness, root: &std::path::Path) {
	h.app.open(root.to_owned());
	let deadline = Instant::now() + Duration::from_secs(10);
	loop {
		let event = h
			.events
			.recv_timeout(deadline.saturating_duration_since(Instant::now()))
			.expect("folder did not load");
		if matches!(event, Event::FolderLoaded { .. }) {
			h.app.handle_user_event(&StubLoop, event);
			if h.app
				.folder
				.tree
				.as_ref()
				.is_some_and(|tree| tree.root == root)
			{
				break;
			}
		}
	}
	let deadline = Instant::now() + Duration::from_secs(10);
	while h.app.folder.updating() {
		let event = h
			.events
			.recv_timeout(deadline.saturating_duration_since(Instant::now()))
			.expect("initial folder update did not arrive");
		match event {
			Event::FolderUpdated { generation, update } => {
				h.app.folder_updated(generation, update)
			}
			Event::FolderLoaded { .. } => {}
			other => h.app.handle_user_event(&StubLoop, other),
		}
	}
	h.app.set_folder_open(true);
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
}

fn click_folder_refresh(h: &mut Harness) {
	use markview_platform::event::{
		DeviceId, ElementState, MouseButton, WindowEvent,
	};
	use winit::{dpi::PhysicalPosition, window::WindowId};
	let button = h
		.app
		.buttons()
		.into_iter()
		.find(|button| {
			button.action
				== crate::state::Command::Chrome(
					crate::state::ChromeCommand::FolderRefresh,
				)
		})
		.expect("folder refresh button");
	let rect = button.widget().hit_rect().expect("visible refresh button");
	let at = (rect.x + rect.w / 2., rect.y + rect.h / 2.);
	h.app.gestures.allow_mouse();
	h.app.handle_window_event(
		&StubLoop,
		WindowId::from_raw(0),
		WindowEvent::CursorMoved {
			device_id: DeviceId::from_raw(0),
			position: PhysicalPosition::new(f64::from(at.0), f64::from(at.1)),
		},
	);
	for state in [ElementState::Pressed, ElementState::Released] {
		h.app.handle_window_event(
			&StubLoop,
			WindowId::from_raw(0),
			WindowEvent::MouseInput {
				device_id: DeviceId::from_raw(0),
				button: MouseButton::Left,
				state,
			},
		);
	}
}

#[test]
fn obsidian_heading_paths_navigate_within_and_across_documents() {
	let mut h = Harness::new();
	let links = "[[target.md#Second#Child|Cross file]] [[#First#Child]] [[#Second#Child]] [[#Second#Child#Leaf]] [[#Second#Leaf]]";
	fs::write(h.dir.path().join("source.md"), links).unwrap();
	fs::write(
		h.dir.path().join("target.md"),
		format!(
			"# First\n\n## Child\n\n{}# Second\n\n## Child\n\nTarget\n\n### Leaf\n\n{}",
			"Before.\n\n".repeat(30),
			"After.\n\n".repeat(30),
		),
	)
	.unwrap();
	h.open("source.md", 0);
	let parsed = markview_commonmark::parse(links);
	let crate::document::BlockKind::Paragraph(text) = parsed.blocks()[0].kind()
	else {
		panic!("expected links");
	};
	for (url, expected) in text
		.iter()
		.filter_map(|span| span.link_url())
		.zip(["child-1", "child", "child-1", "leaf", "leaf"])
	{
		h.app.open_link(url, false);
		h.wait_images(0);
		h.app.apply_anchor();
		assert!(h.app.readers.session.pending_anchor.is_none());
		assert!(!h.app.status.is_error(), "{url}");
		assert_eq!(
			h.app.readers.session.path,
			Some(h.dir.path().join("target.md").canonicalize().unwrap())
		);
		let viewport = h.app.viewport();
		let session = &mut h.app.readers.session;
		let y = session
			.display
			.snapshot
			.anchor_y(expected)
			.unwrap()
			.clamp(0., session.display.snapshot.scroll_limit(viewport));
		session
			.advance_scroll(Instant::now() + Duration::from_secs(1), viewport);
		assert!((session.scrolling.offset - y).abs() < 0.01, "{url}");
	}
	h.app.open_link("#Missing#Child", false);
	h.app.apply_anchor();
	assert!(h.app.status.is_error());
}

#[test]
fn obsidian_heading_paths_reveal_the_selected_child_in_a_disclosure() {
	let mut h = Harness::new();
	fs::write(h.dir.path().join("folded.md"),
		"# First\n\n## Child\n\n# Second\n\n<details><summary>Folded</summary>\n\n## Child\n\nTarget\n\n</details>"
	).unwrap();
	h.open("folded.md", 0);
	assert!(
		h.app
			.readers
			.session
			.display
			.snapshot
			.anchor_y("child-1")
			.is_none()
	);
	h.app.open_link("#Second#Child", false);
	assert!(h.app.readers.session.pending_anchor.is_none());
	assert!(!h.app.status.is_error());
	assert!(
		h.app
			.readers
			.session
			.display
			.snapshot
			.anchor_y("child-1")
			.is_some()
	);
	let document = h.app.readers.session.document.as_ref().unwrap();
	let enclosing = document.details_enclosing("Second#Child");
	assert_eq!(enclosing.len(), 1);
	assert_eq!(
		h.app.readers.session.details_open.get(&enclosing[0]),
		Some(&true)
	);
}

#[test]
fn obsidian_block_links_navigate_within_and_across_documents() {
	let mut h = Harness::new();
	let links = "[[target.md#^Block-ID|Target]] [encoded](target.md#%5EBlock-ID) [[#^Block-ID|Here]]";
	fs::write(h.dir.path().join("source.md"), links).unwrap();
	fs::write(
		h.dir.path().join("target.md"),
		format!(
			"{}\n\nTarget ^Block-ID\n\n{}",
			"Before.\n\n".repeat(30),
			"After.\n\n".repeat(30)
		),
	)
	.unwrap();
	h.open("source.md", 0);
	let parsed = markview_commonmark::parse_with(
		links,
		markview_commonmark::Dialect {
			ofm: true,
			..Default::default()
		},
	);
	let crate::document::BlockKind::Paragraph(text) = parsed.blocks()[0].kind()
	else {
		panic!("expected links");
	};
	for url in text.iter().filter_map(|inline| inline.link_url()) {
		h.app.open_link(url, false);
		h.wait_images(0);
		h.app.apply_anchor();
		assert!(h.app.readers.session.pending_anchor.is_none());
		assert!(!h.app.status.is_error(), "{url}");
		assert_eq!(
			h.app.readers.session.path,
			Some(h.dir.path().join("target.md").canonicalize().unwrap())
		);
		let viewport = h.app.viewport();
		let session = &mut h.app.readers.session;
		let expected = session
			.display
			.snapshot
			.anchor_y("^Block-ID")
			.unwrap()
			.clamp(0., session.display.snapshot.scroll_limit(viewport));
		assert!(expected > 0.);
		session
			.advance_scroll(Instant::now() + Duration::from_secs(1), viewport);
		assert!((session.scrolling.offset - expected).abs() < 0.01);
		assert!(
			!session
				.display
				.snapshot
				.full_reading_text()
				.contains("^Block-ID")
		);
	}
	h.app.open_link("#^block-id", false);
	h.app.apply_anchor();
	assert!(h.app.status.is_error());
}

#[test]
fn obsidian_block_links_reveal_nested_disclosures_before_scrolling() {
	let mut h = Harness::new();
	fs::write(
		h.dir.path().join("folded.md"),
		format!(
			"<details><summary>Outer</summary>\n\n<details><summary>Inner</summary>\n\n{}Target ^Hidden-ID\n\n{}\n\n</details>\n\n</details>",
			"Before.\n\n".repeat(20),
			"After.\n\n".repeat(20),
		),
	)
	.unwrap();
	h.open("folded.md", 0);
	let session = &h.app.readers.session;
	let enclosing = session
		.document
		.as_ref()
		.unwrap()
		.details_enclosing("^Hidden-ID");
	assert_eq!(enclosing.len(), 2);
	assert!(session.display.snapshot.anchor_y("^Hidden-ID").is_none());
	h.app.open_link("#^Hidden-ID", false);
	assert!(!h.app.status.is_error());
	let viewport = h.app.viewport();
	let session = &mut h.app.readers.session;
	assert!(session.pending_anchor.is_none());
	assert!(
		enclosing
			.iter()
			.all(|id| session.details_open.get(id) == Some(&true))
	);
	let expected = session
		.display
		.snapshot
		.anchor_y("^Hidden-ID")
		.unwrap()
		.clamp(0., session.display.snapshot.scroll_limit(viewport));
	assert!(expected > 0.);
	session.advance_scroll(Instant::now() + Duration::from_secs(1), viewport);
	assert!((session.scrolling.offset - expected).abs() < 0.01);
	assert!(
		session
			.display
			.snapshot
			.full_reading_text()
			.contains("Target")
	);
}

fn web_article(url: &str, markdown: &str) -> crate::web_page::Article {
	crate::web_page::Article {
		document: crate::loaded::LoadedDocument::semantic_with_versions(
			std::sync::Arc::new(markview_commonmark::parse(markdown).document),
			markview_document::stable_fingerprint(markdown.as_bytes()),
			100 + markview_webpage::PROFILE_VERSION,
		),
		title: String::new(),
		security: crate::security::Security::web(url.to_owned()),
	}
}

#[test]
fn web_tabs_show_a_readable_label_before_loading() {
	let mut h = Harness::new();
	let url = "https://example.org/blog/post".to_string();
	h.app.open_web_page(url.clone());
	let index = h.app.readers.active();
	let label = h.app.readers.label(index);
	assert_eq!(label, "example.org");
	assert!(!label.contains("web:"));
	let (title, detail) = h.app.readers.card_labels(index);
	assert_eq!(
		(title.as_str(), detail.as_str()),
		("example.org", url.as_str())
	);
	assert!(!title.contains("web:"));
	assert!(!detail.contains("web:"));
}

#[test]
fn a_web_title_reaches_the_tab_strip_without_a_pointer_event() {
	let mut h = Harness::new();
	h.app
		.open_web_page("https://example.org/blog/post".to_string());
	assert_eq!(h.app.chrome().session.tab_labels, &["example.org"]);
	// The extracted article renames the tab; no pointer or gesture follows it.
	h.app
		.readers
		.set_title(h.app.readers.active(), "Article".to_owned());
	assert_eq!(h.app.chrome().session.tab_labels, &["Article"]);
}

#[test]
fn a_phone_title_band_never_paints_a_web_tabs_synthetic_path() {
	let mut h = Harness::new();
	h.app.tab_strip.phone = true;
	let url = "https://example.org/blog/post".to_string();
	h.app.open_web_page(url);
	let chrome = h.app.chrome();
	let name = chrome.phone_title();
	assert_eq!(name, "example.org");
	assert!(!name.contains("web:"));
}

#[test]
fn a_phone_title_band_keeps_local_names_and_the_product_fallback() {
	let mut h = Harness::new();
	h.app.tab_strip.phone = true;
	h.open("README.md", 2);
	assert_eq!(h.app.chrome().phone_title(), "README.md");
	h.app
		.action(crate::state::Command::Document(DocumentCommand::NewPage));
	assert_eq!(h.app.chrome().phone_title(), "Markview");
}

#[test]
fn reopening_a_loaded_web_page_keeps_its_title() {
	let mut h = Harness::new();
	h.app.args.offline = false;
	let permit = h
		.app
		.services
		.handle
		.transfers
		.clone()
		.try_acquire_many_owned(4)
		.unwrap();
	let url = "https://example.org/blog/post".to_string();
	h.app.open_web_page(url.clone());
	let path = h.app.readers.session.path.clone().unwrap();
	let generation = h.app.web_pages.generation(&url).unwrap();
	let mut article = web_article(&url, "# Web article\n\nBody text.\n");
	article.title = "A better title".to_owned();
	h.app
		.web_page_loaded(url.clone(), path, generation, Ok(article));
	let index = h.app.readers.active();
	assert_eq!(h.app.readers.label(index), "A better title");
	// Opening it again must not fall back to naming the host.
	h.app.open_web_page(url);
	assert_eq!(h.app.readers.active(), index);
	assert_eq!(h.app.readers.label(index), "A better title");
	drop(h);
	drop(permit);
}

#[test]
fn raw_markdown_loads_through_real_app_events_and_matches_pasted_content() {
	use std::io::{Read, Write};
	let mut h = Harness::with_offline(false);
	let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
	let origin = format!("http://{}", listener.local_addr().unwrap());
	let url = format!("{origin}/start");
	let final_url = format!("{origin}/docs/file.md");
	let source = "# Raw Markdown\n\nA **bold** paragraph.\n\n![relative](image.png)\n\n```rust\nfn main() {}\n```\n";
	let image = fs::read(h.dir.path().join("first.png")).unwrap();
	let server = std::thread::spawn(move || {
		for expected in ["/start", "/docs/file.md", "/docs/image.png"] {
			let (mut socket, _) = listener.accept().unwrap();
			socket
				.set_read_timeout(Some(Duration::from_secs(10)))
				.unwrap();
			let mut request = [0; 8192];
			let count = socket.read(&mut request).unwrap();
			assert!(
				String::from_utf8_lossy(&request[..count])
					.starts_with(&format!("GET {expected} HTTP/1.1\r\n"))
			);
			if expected == "/start" {
				socket.write_all(b"HTTP/1.1 302 Found\r\nLocation: /docs/file.md\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
			} else {
				let (mime, body) = if expected.ends_with(".png") {
					("image/png", image.as_slice())
				} else {
					("application/octet-stream", source.as_bytes())
				};
				write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
				socket.write_all(body).unwrap();
			}
		}
	});
	h.app.url_input.set_text(&mut h.app.ui, &url);
	h.app.document_command(DocumentCommand::OpenUrl);
	let deadline = Instant::now() + Duration::from_secs(10);
	while h.app.readers.session.layout_pending
		|| h.app
			.readers
			.session
			.display
			.snapshot
			.images
			.decoded()
			.len()
			!= 1
	{
		let event = h
			.events
			.recv_timeout(deadline.saturating_duration_since(Instant::now()))
			.expect("remote Markdown did not finish loading");
		h.app.handle_user_event(&StubLoop, event);
		assert!(h.app.readers.session.load_error.is_none());
	}
	server.join().unwrap();
	let remote = h.app.readers.session.document.clone().unwrap();
	assert_eq!(remote.source(), Some(source));
	assert_eq!(
		h.app.readers.session.security.origin,
		crate::security::Origin::Web(final_url.clone())
	);
	assert_eq!(
		h.app.readers.session.security.origin.trust(),
		crate::security::Trust::Untrusted
	);
	assert_eq!(
		h.app.readers.session.path,
		Some(crate::app::web_page::web_path(&final_url))
	);
	assert!(
		h.app
			.readers
			.session
			.display
			.snapshot
			.full_reading_text()
			.contains("A bold paragraph.")
	);
	assert!(h.app.watch.is_none());
	h.app.open_text(source).unwrap();
	h.wait_images(0);
	let pasted = h.app.readers.session.document.as_ref().unwrap();
	assert_eq!(remote.content_key(), pasted.content_key());
	assert_eq!(remote.input_fingerprint(), pasted.input_fingerprint());
	assert_eq!(remote.frontend_version(), pasted.frontend_version());
	let crate::loaded::LoadedDocument::Markdown(remote) = remote.as_ref()
	else {
		panic!("expected Markdown");
	};
	let crate::loaded::LoadedDocument::Markdown(pasted) = pasted.as_ref()
	else {
		panic!("expected Markdown");
	};
	assert_eq!(remote.blocks().len(), pasted.blocks().len());
	for (remote_block, pasted_block) in
		remote.blocks().iter().zip(pasted.blocks())
	{
		assert_eq!(
			remote.block_source(remote_block),
			pasted.block_source(pasted_block)
		);
	}
}

#[test]
fn remote_markdown_keeps_its_source_and_reparses_when_the_dialect_changes() {
	let mut h = Harness::new();
	h.app.args.offline = false;
	let permit = h
		.app
		.services
		.handle
		.transfers
		.clone()
		.try_acquire_many_owned(4)
		.unwrap();
	let url = "https://example.org/raw.md".to_owned();
	h.app.url_input.set_text(&mut h.app.ui, &url);
	h.app.document_command(DocumentCommand::OpenUrl);
	let path = h.app.readers.session.path.clone().unwrap();
	let generation = h.app.web_pages.generation(&url).unwrap();
	let source = "# Raw Markdown\n\nfirst line\nsecond line\n\n==highlight==\n";
	let loaded = crate::loaded::LoadedDocument::markdown(std::sync::Arc::new(
		markview_commonmark::parse(source),
	));
	h.app.web_page_loaded(
		url.clone(),
		path.clone(),
		generation,
		Ok(crate::web_page::Article {
			document: loaded,
			title: "Raw Markdown".to_owned(),
			security: crate::security::Security::web(url.clone()),
		}),
	);
	h.wait_images(0);
	for hard_breaks in [true, false] {
		h.app.preferences.values.hard_breaks = hard_breaks;
		h.app
			.setting_changed(Some(crate::settings::Setting::Dialect));
		h.app.request(false);
		h.wait_images(0);
		let loaded = h.app.readers.session.document.as_ref().unwrap();
		let crate::loaded::LoadedDocument::Markdown(parse) = loaded.as_ref()
		else {
			panic!("raw Markdown must retain its parse and source map");
		};
		assert_eq!(parse.source.as_ref(), source);
		assert_eq!(parse.dialect.hard_breaks, hard_breaks);
		assert_eq!(
			parse.dialect.ofm,
			h.app.preferences.values.effective_dialect().ofm
		);
		assert_eq!(
			h.app.readers.session.security.origin.trust(),
			crate::security::Trust::Untrusted
		);
	}
	assert!(!path.exists());
	assert!(h.app.watch.is_none());
	h.app.open_web_page(url);
	assert_eq!(h.app.readers.entries().len(), 1);
	assert_eq!(h.app.readers.label(0), "Raw Markdown");
	drop(h);
	drop(permit);
}

#[test]
fn a_reloaded_web_page_drops_disclosures_saved_for_other_content() {
	let mut h = Harness::new();
	h.app.args.offline = false;
	let permit = h
		.app
		.services
		.handle
		.transfers
		.clone()
		.try_acquire_many_owned(4)
		.unwrap();
	let url = "https://example.org/blog/post".to_string();
	h.app.open_web_page(url.clone());
	let path = h.app.readers.session.path.clone().unwrap();
	let generation = h.app.web_pages.generation(&url).unwrap();
	let id = markview_document::BlockId::new(1).unwrap();
	h.app.readers.session.details_open =
		std::sync::Arc::new([(id, true)].into());
	let mut reading = crate::app::session::Reading::default();
	reading.position.input = u64::MAX;
	reading.position.frontend = u64::MAX;
	reading.details = vec![(vec![0], true)].into();
	h.app.readers.session.saved_reading = Some(reading);
	h.app.web_page_loaded(
		url,
		path,
		generation,
		Ok(web_article(
			"https://example.org/blog/post",
			"# Web article\n\nNew body text.\n",
		)),
	);
	assert!(h.app.readers.session.details_open.is_empty());
	assert!(
		h.app
			.readers
			.session
			.saved_reading
			.as_ref()
			.unwrap()
			.details
			.is_empty()
	);
	drop(h);
	drop(permit);
}

#[test]
fn closed_web_tabs_release_their_load_records() {
	let mut h = Harness::new();
	let first = "https://example.org/first".to_string();
	let second = "https://example.org/second".to_string();
	h.app.open_web_page(first.clone());
	h.app.open_web_page(second.clone());
	let first_index = h
		.app
		.readers
		.find_web(&crate::app::web_page::web_path(&first))
		.unwrap();
	assert!(h.app.web_pages.contains_key(&first));
	assert!(h.app.web_pages.contains_key(&second));
	h.app.close_tab(first_index);
	assert!(
		!h.app.web_pages.contains_key(&first),
		"a closed tab's load record must not outlive it"
	);
	assert!(h.app.web_pages.contains_key(&second));
	// Reopening allocates a fresh record, so a late completion for the closed
	// load still fails its generation check.
	h.app.open_web_page(first.clone());
	assert!(h.app.web_pages.contains_key(&first));
}

#[test]
fn a_redirected_web_tab_releases_its_load_record() {
	let mut h = Harness::new();
	h.app.args.offline = false;
	let permit = h
		.app
		.services
		.handle
		.transfers
		.clone()
		.try_acquire_many_owned(4)
		.unwrap();
	let requested = "https://example.org/old".to_string();
	let final_url = "https://example.org/new".to_string();
	h.app.open_web_page(requested.clone());
	let path = h.app.readers.session.path.clone().unwrap();
	let generation = h.app.web_pages.generation(&requested).unwrap();
	h.app.web_page_loaded(
		requested.clone(),
		path,
		generation,
		Ok(web_article(&final_url, "# Moved\n\nBody text.\n")),
	);
	// The load rewrites the tab's origin and path to the final URL, while the
	// session store keeps the tab under the URL it ended at.
	assert_eq!(
		h.app.readers.session.security.origin,
		crate::security::Origin::Web(final_url)
	);
	h.app.close_tab(0);
	assert!(
		!h.app.web_pages.contains_key(&requested),
		"a redirected tab's load record must not outlive it"
	);
	drop(h);
	drop(permit);
}

#[test]
fn a_redirected_web_tab_is_identified_by_its_final_url() {
	let mut h = Harness::new();
	h.app.args.offline = false;
	let permit = h
		.app
		.services
		.handle
		.transfers
		.clone()
		.try_acquire_many_owned(4)
		.unwrap();
	let requested = "https://example.org/old".to_string();
	let final_url = "https://example.org/new".to_string();
	h.app.open_web_page(requested.clone());
	let path = h.app.readers.session.path.clone().unwrap();
	let generation = h.app.web_pages.generation(&requested).unwrap();
	h.app.web_page_loaded(
		requested.clone(),
		path,
		generation,
		Ok(web_article(&final_url, "# Moved\n\nBody text.\n")),
	);
	// The tab path follows the final URL, so opening it again selects this tab
	// instead of starting a duplicate.
	assert_eq!(
		h.app.readers.session.path.clone().unwrap(),
		crate::app::web_page::web_path(&final_url)
	);
	assert!(!h.app.web_pages.contains_key(&requested));
	assert!(h.app.web_pages.contains_key(&final_url));
	h.app.open_web_page(final_url.clone());
	assert_eq!(
		h.app.readers.entries().len(),
		1,
		"the final URL must select the redirected tab"
	);
	// Opening the pre-redirect address again resolves to the same tab.
	h.app.open_web_page(requested.clone());
	assert_eq!(
		h.app.readers.entries().len(),
		1,
		"a redirect alias must select the redirected tab"
	);
	drop(h);
	drop(permit);
}

#[test]
fn web_tabs_open_immediately_and_complete_without_stealing_focus() {
	let mut h = Harness::new();
	h.app.args.offline = false;
	let permit = h
		.app
		.services
		.handle
		.transfers
		.clone()
		.try_acquire_many_owned(4)
		.unwrap();
	let url = "https://example.org/".to_string();
	h.app.open_web_page(url.clone());
	assert_eq!(h.app.readers.entries().len(), 1);
	assert!(h.app.readers.session.web_loading);
	assert!(h.app.readers.session.layout_pending);
	assert!(h.app.readers.session.document.is_none());
	let pending_path = h.app.readers.session.path.clone().unwrap();
	h.app.open_web_page(url.clone());
	assert_eq!(h.app.readers.entries().len(), 1);
	h.open("README.md", 2);
	let active_path = h.app.readers.session.path.clone();
	let markdown = "# Web article\n\nNative article text.\n";
	let generation = h.app.web_pages.generation(&url).unwrap();
	h.app.web_page_loaded(
		url.clone(),
		pending_path.clone(),
		generation,
		Ok(web_article(&url, markdown)),
	);
	assert_eq!(h.app.readers.session.path, active_path);
	assert_eq!(h.app.readers.active(), 1);
	h.app.open_web_page(url);
	assert_eq!(h.app.readers.active(), 0);
	h.wait_images(0);
	let loaded_path = h.app.readers.session.path.clone().unwrap();
	assert_eq!(loaded_path, pending_path);
	assert!(!loaded_path.exists(), "web tabs never create a file");
	assert!(!h.app.readers.session.web_loading);
	assert!(!h.app.readers.session.display.snapshot.blocks.is_empty());
	drop(h);
	drop(permit);
}

#[test]
fn failed_tabs_keep_their_errors_and_closed_web_tabs_ignore_completions() {
	let mut h = Harness::new();
	h.app.preferences.values.lang = Some(crate::lang::Lang::ZhHans);
	let url = "https://example.org/".to_string();
	h.app.open_web_page(url.clone());
	assert_eq!(h.app.readers.entries().len(), 1);
	let first_path = h.app.readers.session.path.clone().unwrap();
	let error = h.app.readers.session.load_error.clone().unwrap();
	assert!(error.contains("离线"));
	assert!(!h.app.readers.session.layout_pending);
	let version = h.app.readers.session.version;
	h.app.request(false);
	assert_eq!(h.app.readers.session.version, version);
	assert_eq!(h.app.readers.session.load_error.as_ref(), Some(&error));
	h.open("README.md", 2);
	h.app.select_tab(0);
	assert_eq!(h.app.readers.session.load_error.as_ref(), Some(&error));
	assert!(!h.app.readers.session.layout_pending);
	let first_generation = h.app.web_pages.generation(&url).unwrap();
	h.app.close_tab(0);
	h.app.web_page_loaded(
		url.clone(),
		first_path.clone(),
		first_generation,
		Ok(web_article(&url, "# Closed article")),
	);
	assert_eq!(h.app.readers.entries().len(), 1);
	h.app.open_web_page(url.clone());
	let second_path = h.app.readers.session.path.clone().unwrap();
	assert_eq!(first_path, second_path);
	h.app.web_page_loaded(
		url.clone(),
		first_path.clone(),
		first_generation,
		Ok(web_article(&url, "# Stale article")),
	);
	assert_eq!(h.app.readers.session.path.as_ref(), Some(&second_path));
	assert!(h.app.readers.session.load_error.is_some());

	h.app.args.offline = false;
	let permit = h
		.app
		.services
		.handle
		.transfers
		.clone()
		.try_acquire_many_owned(4)
		.unwrap();
	h.app.open_web_page(url.clone());
	assert_eq!(h.app.readers.entries().len(), 2);
	assert!(h.app.readers.session.web_loading);
	assert!(h.app.readers.session.load_error.is_none());
	let generation = h.app.web_pages.generation(&url).unwrap();
	h.app.web_page_loaded(
		url,
		second_path,
		generation,
		Err(anyhow::anyhow!("download failed")),
	);
	assert!(
		h.app
			.readers
			.session
			.load_error
			.as_deref()
			.unwrap()
			.contains("download failed")
	);

	h.app.open(h.dir.path().join("missing.md"));
	assert_eq!(h.app.readers.entries().len(), 3);
	assert!(h.app.readers.session.layout_pending);
	let deadline = Instant::now() + Duration::from_secs(10);
	while h.app.readers.session.load_error.is_none() {
		let event = h
			.events
			.recv_timeout(deadline.saturating_duration_since(Instant::now()))
			.unwrap();
		h.app.handle_user_event(&StubLoop, event);
	}
	let failed_path = h.app.readers.session.path.clone();
	let error = h.app.readers.session.load_error.clone();
	assert!(!h.app.readers.session.layout_pending);
	h.app.select_tab(0);
	h.app.select_tab(2);
	assert_eq!(h.app.readers.session.path, failed_path);
	assert_eq!(h.app.readers.session.load_error, error);
	assert!(!h.app.readers.session.layout_pending);
	drop(h);
	drop(permit);
}

#[test]
fn cached_tab_refresh_defers_fragment_links_until_new_content_arrives() {
	for background in [false, true] {
		for anchor in ["new-heading", "existing", "missing"] {
			let mut h = Harness::new();
			let path = h.dir.path().join("target.md");
			fs::write(&path, "# Existing\n\nOriginal text.\n").unwrap();
			h.open("target.md", 0);
			h.open("README.zh-cn.md", 1);
			fs::write(
				&path,
				format!(
					"{}\n\n# New heading\n\nNew text.\n\n# Existing\n\nUpdated text.\n",
					"Paragraph.\n\n".repeat(30),
				),
			)
			.unwrap();
			h.app.open_link(&format!("target.md#{anchor}"), background);
			if background {
				h.app.select_tab(0);
			}
			let session = &h.app.readers.session;
			assert!(session.layout_pending);
			assert!(session.snapshot_complete);
			assert_ne!(session.accepted_revision, session.content_version);
			assert_eq!(
				session
					.pending_anchor
					.as_ref()
					.map(|pending| &pending.target)
					.and_then(markview_document::AnchorId::fragment),
				Some(anchor)
			);
			assert!(!h.app.status.is_error());
			let deadline = Instant::now() + Duration::from_secs(10);
			while h.app.readers.session.layout_pending {
				let event = h
					.events
					.recv_timeout(
						deadline.saturating_duration_since(Instant::now()),
					)
					.unwrap();
				h.app.handle_user_event(&StubLoop, event);
			}
			assert!(h.app.readers.session.pending_anchor.is_none());
			if anchor == "missing" {
				assert!(h.app.status.is_error());
			} else {
				assert!(!h.app.status.is_error());
				let viewport = h.app.viewport();
				let session = &mut h.app.readers.session;
				let y =
					session.display.snapshot.anchor_y(anchor).unwrap().clamp(
						0.0,
						session.display.snapshot.scroll_limit(viewport),
					);
				session.advance_scroll(
					Instant::now() + Duration::from_secs(1),
					viewport,
				);
				assert!((session.scrolling.offset - y).abs() < 0.01);
			}
		}
	}
}

#[test]
fn cached_text_tabs_refresh_background_edits_on_every_activation_path() {
	for activation in 0..4 {
		let mut h = Harness::new();
		let path = h.dir.path().join("text.md");
		let before = "# Before\n\nOriginal text.\n";
		let after = "# After!\n\nModified text.\n";
		assert_eq!(before.len(), after.len());
		fs::write(&path, before).unwrap();
		h.open("text.md", 0);
		let document = h.app.readers.session.document.clone().unwrap();
		let revision = h.app.readers.session.content_version;
		h.open("README.zh-cn.md", 1);
		h.app.select_tab(0);
		assert!(!h.app.readers.session.layout_pending);
		assert_eq!(h.app.readers.session.content_version, revision);
		assert!(std::sync::Arc::ptr_eq(
			h.app.readers.session.document.as_ref().unwrap(),
			&document,
		));
		h.app.readers.session.image_loading.all = true;
		h.app.readers.session.image_loading.requested =
			Some(markview_layout::image::ImageSource::Resource(
				markview_layout::image::ResourceRef::document(
					"https://example.com/chosen.png",
				),
			));
		h.app.readers.session.remote_notice_dismissed = true;
		h.app.readers.session.details_open = std::sync::Arc::new(
			[(markview_document::BlockId::new(1).unwrap(), true)].into(),
		);
		h.app.readers.session.security.grant(
			crate::security::Resource::SelectedImage {
				source: "chosen.png".into(),
				path: h.dir.path().join("first.png"),
			},
		);
		if activation == 3 {
			h.app.new_page();
		} else {
			h.app.select_tab(1);
		}
		if activation % 2 == 0 {
			fs::write(&path, after).unwrap();
			let modified = fs::metadata(&path).unwrap().modified().unwrap();
			fs::OpenOptions::new()
				.write(true)
				.open(&path)
				.unwrap()
				.set_times(
					fs::FileTimes::new()
						.set_modified(modified + Duration::from_secs(2)),
				)
				.unwrap();
		} else {
			let replacement = h.dir.path().join("replacement.md");
			fs::write(&replacement, format!("{after}\nNew paragraph.\n"))
				.unwrap();
			fs::rename(replacement, &path).unwrap();
		}
		match activation {
			0 | 3 => h.app.select_tab(0),
			1 => h.app.open(path.clone()),
			2 => h.app.close_tab(1),
			_ => unreachable!(),
		}
		assert!(h.app.readers.session.layout_pending);
		assert_eq!(h.app.readers.session.content_version, revision + 1);
		assert!(!h.app.readers.session.image_loading.all);
		assert!(h.app.readers.session.image_loading.requested.is_none());
		assert!(!h.app.readers.session.remote_notice_dismissed);
		assert!(h.app.readers.session.details_open.is_empty());
		assert!(
			h.app
				.readers
				.session
				.security
				.selected_image("chosen.png")
				.is_none()
		);
		h.wait_images(0);
		assert_eq!(
			h.app
				.readers
				.session
				.document
				.as_ref()
				.unwrap()
				.source()
				.unwrap(),
			fs::read_to_string(&path).unwrap(),
		);
	}
}

#[test]
fn cached_text_tabs_notice_background_deletion_and_recreation() {
	let mut h = Harness::new();
	let path = h.dir.path().join("text.md");
	fs::write(&path, "Original text.").unwrap();
	h.open("text.md", 0);
	h.open("README.zh-cn.md", 1);
	fs::remove_file(&path).unwrap();
	h.app.select_tab(0);
	let deadline = Instant::now() + Duration::from_secs(10);
	while h.app.readers.session.load_error.is_none() {
		let event = h
			.events
			.recv_timeout(deadline.saturating_duration_since(Instant::now()))
			.unwrap();
		h.app.handle_user_event(&StubLoop, event);
	}
	h.app.select_tab(1);
	fs::write(&path, "Recreated text.").unwrap();
	h.app.select_tab(0);
	assert!(h.app.readers.session.load_error.is_none());
	h.wait_images(0);
	assert_eq!(
		h.app
			.readers
			.session
			.document
			.as_ref()
			.unwrap()
			.source()
			.unwrap(),
		"Recreated text.",
	);
}

#[test]
fn returning_to_cached_tabs_reloads_images_after_switching_or_closing() {
	for close in [false, true] {
		let mut h = Harness::new();
		h.open("README.md", 2);
		let old_pixels = h.app.readers.session.display.snapshot.images.clone();
		let revision = h.app.readers.session.content_version;
		h.app.readers.session.scrolling.offset = 300.;
		h.app.readers.session.image_loading.all = true;
		h.open("README.zh-cn.md", 1);
		assert!(
			old_pixels.decoded().is_empty(),
			"inactive pixels were retained"
		);
		if close {
			h.app.close_tab(1);
			h.wait_images(2);
		} else {
			h.open("README.md", 2);
		}
		let session = &h.app.readers.session;
		assert_eq!(session.content_version, revision);
		assert_eq!(session.scrolling.offset, 300.);
		assert!(session.image_loading.all);
		let pixels = session.display.snapshot.images.decoded();
		assert_eq!(&pixels["first.png"].rgba[..4], &[255, 0, 255, 255]);
		assert_eq!(&pixels["diagram.svg"].rgba[..4], &[0, 255, 255, 255]);
	}
}

#[test]
fn gpu_restored_tabs_draw_images_after_switching_or_closing()
-> anyhow::Result<()> {
	use crate::render::{Renderer, Theme, View};
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	let target = renderer.offscreen(400, 300);
	let horizontal = Default::default();
	let view = View {
		width: 400,
		height: 300,
		scale: 1.,
		left: 0.,
		top: 0.,
		bottom: 0.,
		scroll: 0.,
		theme: Theme::Light,
		horizontal: &horizontal,
		selection: None,
		revision: 1,
		right: 0.0,
		hovered_link: None,
		held_overflow: None,
	};
	for close in [false, true] {
		let mut h = Harness::new();
		for step in 0..3 {
			match step {
				0 => h.open("README.md", 2),
				1 => h.open("README.zh-cn.md", 1),
				_ if close => {
					h.app.close_tab(1);
					h.wait_images(2);
				}
				_ => h.open("README.md", 2),
			}
			let submission = renderer.render(
				&h.app.readers.session.display.snapshot,
				&view,
				&[],
				&target.create_view(&Default::default()),
			)?;
			renderer.wait(Some(submission))?;
			let output = h.dir.path().join("frame.png");
			renderer.save_png(&target, &output)?;
			let want = if step == 1 {
				[0, 255, 0]
			} else {
				[255, 0, 255]
			};
			let count = image::open(output)?
				.to_rgb8()
				.pixels()
				.filter(|pixel| {
					(0..3).all(|i| pixel.0[i].abs_diff(want[i]) <= 6)
				})
				.count();
			assert!(
				count > 800,
				"image missing after step {step}, close={close}"
			);
		}
	}
	Ok(())
}

#[test]
fn new_page_preserves_tabs_and_opening_or_selecting_resumes_documents() {
	let mut h = Harness::new();
	h.open("README.md", 2);
	let first = h.app.readers.session.path.clone();
	h.app
		.interaction
		.overlays
		.viewer
		.send(crate::app::viewer::Message::Open {
			src: "first.png".into(),
			placement: Default::default(),
			size: Some(crate::app::viewer::SourceSize::Bitmap((512, 512))),
			scale: 1.,
		});
	h.app.readers.session.scrolling.offset = 120.;
	h.app.show_panel(crate::state::PanelPage::Tabs);
	h.app.action(crate::state::Command::Document(
		crate::state::DocumentCommand::NewPage,
	));
	assert_eq!(h.app.readers.entries().len(), 1);
	assert!(h.app.readers.session.path.is_none());
	assert!(h.app.readers.session.display.snapshot.blocks.is_empty());
	assert!(h.app.watch.is_none());
	assert!(!h.app.interaction.overlays.viewer_open());
	assert_eq!(h.app.interaction.panel, crate::state::PanelPage::Closed);
	assert!(h.app.buttons().iter().any(|b| b.action
		== crate::state::Command::Document(
			crate::state::DocumentCommand::NewPage
		)));
	h.app.action(crate::state::Command::Document(
		crate::state::DocumentCommand::NewPage,
	));
	assert_eq!(h.app.readers.entries().len(), 1);
	h.app.select_tab(0);
	h.wait_images(2);
	assert_eq!(h.app.readers.session.path, first);
	assert_eq!(h.app.readers.session.scrolling.offset, 120.);
	h.app.new_page();
	h.open("README.zh-cn.md", 1);
	assert_eq!(h.app.readers.entries().len(), 2);
	assert_eq!(h.app.readers.active(), 1);
	h.app.new_page();
	h.app.close_tab(1);
	assert!(h.app.readers.session.path.is_none());
	h.app.open(h.dir.path().join("README.md"));
	h.wait_images(2);
	assert_eq!(h.app.readers.entries().len(), 1);
	assert_eq!(h.app.readers.session.path, first);
}

#[test]
fn switching_tabs_closes_the_viewer_and_resets_zoom() {
	let mut h = Harness::new();
	h.open("README.md", 2);
	h.open("README.zh-cn.md", 1);
	let window = (1200., 800.);
	let open = |app: &mut App<Proxy>| {
		app.interaction.overlays.viewer.send(
			crate::app::viewer::Message::Open {
				src: "first.png".into(),
				placement: Default::default(),
				size: Some(crate::app::viewer::SourceSize::Bitmap((512, 512))),
				scale: 1.,
			},
		);
	};
	open(&mut h.app);
	let fitted = h.app.interaction.overlays.viewer().unwrap().rect(window);
	h.app
		.interaction
		.overlays
		.viewer
		.send(crate::app::viewer::Message::Zoom {
			factor: 2.,
			pointer: (300., 300.),
			window,
		});
	let viewer = h.app.interaction.overlays.viewer().unwrap();
	let zoomed = viewer.rect(window);
	let zoom_pan = viewer.pan();
	assert!(zoomed.w > fitted.w, "the wheel zoomed the picture");
	assert_ne!(zoom_pan, (0., 0.), "zooming off centre panned it");
	// Selecting the tab that is already active changes no document, so the
	// viewer stays as it is.
	h.app.select_tab(1);
	let same = h.app.interaction.overlays.viewer().unwrap();
	assert_eq!(same.rect(window).w, zoomed.w);
	assert_eq!(same.pan(), zoom_pan);
	// A real switch closes it, like every other overlay the page owns.
	h.app.select_tab(0);
	assert!(!h.app.interaction.overlays.viewer_open());
	open(&mut h.app);
	let reopened = h.app.interaction.overlays.viewer().unwrap();
	assert_eq!(reopened.rect(window), fitted, "a new open starts fitted");
	assert_eq!(reopened.pan(), (0., 0.), "and keeps no old pan");
}

#[test]
fn closing_last_parked_tab_releases_the_workers_document() {
	let mut h = Harness::new();
	fs::write(h.dir.path().join("first.md"), "First document").unwrap();
	fs::write(h.dir.path().join("second.md"), "Second document").unwrap();
	h.open("first.md", 0);
	h.open("second.md", 0);
	let document = std::sync::Arc::downgrade(
		h.app.readers.session.document.as_ref().unwrap(),
	);
	h.app.new_page();
	h.app.close_tab(0);
	assert_eq!(h.app.readers.entries().len(), 1);
	assert!(h.app.readers.session.path.is_none());
	assert!(document.upgrade().is_some());
	h.app.show_panel(crate::state::PanelPage::Tabs);
	h.app.close_tab(0);
	assert!(h.app.readers.entries().is_empty());
	assert!(h.app.readers.session.path.is_none());
	let deadline = Instant::now() + Duration::from_secs(5);
	while document.upgrade().is_some() {
		assert!(
			Instant::now() < deadline,
			"worker retained the closed document"
		);
		std::thread::sleep(Duration::from_millis(10));
	}
	assert_eq!(h.app.interaction.panel, crate::state::PanelPage::Closed);
}

#[test]
fn untrusted_local_navigation_and_images_need_grants_without_reusing_trusted_tabs()
 {
	use crate::{
		app::modal::Modal,
		security::{Origin, Security, Trust},
		state::Command,
	};
	let mut h = Harness::new();
	let key = |h: &Harness, name: &str| {
		h.app
			.readers
			.session
			.blocked_images
			.keys()
			.find(|key| key.starts_with(name))
			.cloned()
	};
	h.open("README.zh-cn.md", 1);
	let source = fs::canonicalize(h.dir.path().join("README.md")).unwrap();
	h.app
		.open_document(source.clone(), Security::local(Trust::Untrusted));
	h.wait_images(0);
	let first = key(&h, "first.png").expect("the first image is blocked");
	let resource = h.app.readers.session.blocked_images[&first].clone();
	h.app
		.ask_permission(resource, crate::app::modal::PermissionAction::Images);
	h.app.action(Command::Chrome(ChromeCommand::ModalConfirm));
	h.wait_images(1);
	h.app
		.action(Command::Document(DocumentCommand::RemoteLoadAll));
	h.wait_images(1);
	assert!(key(&h, "diagram.svg").is_some());
	assert_eq!(
		h.app.readers.session.security.origin.trust(),
		Trust::Untrusted
	);
	h.app.open_link("README.zh-cn.md", false);
	assert_eq!(h.app.readers.entries().len(), 2);
	assert!(matches!(
		h.app.interaction.overlays.modal(),
		Some(Modal::Permission { .. })
	));
	h.app.action(Command::Chrome(ChromeCommand::ModalConfirm));
	h.wait_images(0);
	assert_eq!(h.app.readers.entries().len(), 3);
	assert_eq!(
		h.app.readers.session.security.origin,
		Origin::Local(Trust::Untrusted)
	);
	assert!(key(&h, "second.png").is_some());
	h.app.select_tab(1);
	h.wait_images(1);
	h.app.handle_user_event(&StubLoop, Event::Changed(source));
	h.wait_images(0);
	assert!(key(&h, "first.png").is_some());
}

#[test]
fn clipboard_images_use_selected_files_and_web_relative_images_use_the_url() {
	use crate::{
		security::{Origin, Resource, Trust},
		state::Command,
	};
	let mut h = Harness::new();
	h.app.open_text("# Pasted\n\n![image](first.png)");
	h.wait_images(0);
	assert_eq!(h.app.readers.session.security.origin, Origin::Clipboard);
	let key = h
		.app
		.readers
		.session
		.blocked_images
		.keys()
		.find(|key| key.starts_with("first.png"))
		.unwrap()
		.clone();
	assert_eq!(
		h.app.readers.session.blocked_images[&key],
		Resource::SelectImage("first.png".into())
	);
	let document = h.app.readers.session.path.clone();
	let revision = h.app.readers.session.content_version;
	h.app.handle_user_event(
		&StubLoop,
		Event::ImageSelected {
			document,
			revision,
			source: "first.png".into(),
			file: Some(h.dir.path().join("first.png")),
		},
	);
	h.wait_images(1);
	h.app
		.action(Command::Document(DocumentCommand::RemoteLoadAll));
	assert_eq!(
		h.app.readers.session.security.origin.trust(),
		Trust::Untrusted
	);
	let staged = h.app.readers.session.path.clone().unwrap();
	h.app.open(staged);
	h.wait_images(0);
	assert_eq!(h.app.readers.entries().len(), 2);
	assert_eq!(
		h.app.readers.session.security.origin,
		Origin::Local(Trust::Trusted)
	);
}

#[test]
fn folder_open_navigation_links_and_refresh_use_the_native_reader() {
	use crate::app::folder::Tree;
	use crate::state::Command;
	let mut h = Harness::new();
	h.app.tab_strip.phone = true;
	let root = h.dir.path().to_owned();
	fs::create_dir(root.join("notes")).unwrap();
	fs::create_dir(root.join(".obsidian")).unwrap();
	fs::write(root.join(".obsidian/private.md"), "hidden").unwrap();
	fs::write(
		root.join("notes/Other note.md"),
		"# A heading\n\nOther note.",
	)
	.unwrap();
	h.app.open(root.clone());
	let event = h.events.recv_timeout(Duration::from_secs(10)).unwrap();
	h.app.handle_user_event(&StubLoop, event);
	h.wait_images(2);
	assert!(h.app.phone_folder_open());
	assert_eq!(
		h.app.readers.session.path.as_ref(),
		Some(&root.join("README.md"))
	);
	let tree = h.app.folder.tree.as_ref().unwrap();
	assert!(
		tree.entries
			.iter()
			.all(|e| !e.path.starts_with(root.join(".obsidian")))
	);
	let note = tree
		.entries
		.iter()
		.position(|e| e.path.ends_with("Other note.md"))
		.unwrap();
	assert_eq!(tree.entries[note].depth, 1);
	h.app
		.action(Command::Chrome(ChromeCommand::FolderEntry(note)));
	h.wait_images(0);
	assert!(!h.app.phone_folder_open());
	assert_eq!(
		h.app.readers.session.path.as_ref(),
		Some(&root.join("notes/Other note.md"))
	);
	h.app.open_link("README.md", false);
	h.wait_images(2);
	let note_link =
		markview_commonmark::parse("[[Other note#A heading|Section]]");
	let crate::document::BlockKind::Paragraph(text) =
		note_link.blocks()[0].kind()
	else {
		panic!()
	};
	h.app.open_link(text[0].link_url().unwrap(), false);
	h.wait_images(0);
	h.app.apply_anchor();
	assert!(h.app.readers.session.pending_anchor.is_none());
	assert!(!h.app.status.is_error());
	assert_eq!(h.app.readers.entries().len(), 2);
	assert_eq!(
		h.app.readers.session.path.as_ref(),
		Some(&root.join("notes/Other note.md"))
	);
	// Folder lookup never supplies local paths to web or clipboard documents.
	h.app.readers.session.security = crate::security::Security::default();
	h.app.readers.session.security.origin = crate::security::Origin::Clipboard;
	assert!(h.app.folder_link("README.md", Some(&root)).is_none());
	let notes = h
		.app
		.folder
		.tree
		.as_ref()
		.unwrap()
		.entries
		.iter()
		.position(|e| e.path == root.join("notes"))
		.unwrap();
	assert!(h.app.folder.tree.as_ref().unwrap().collapsed(notes));
	h.app
		.action(Command::Chrome(ChromeCommand::FolderEntry(notes)));
	fs::remove_file(root.join("notes/Other note.md")).unwrap();
	fs::write(root.join("notes/New.md"), "# A new note").unwrap();
	fs::create_dir(root.join("notes/new folder")).unwrap();
	fs::write(root.join("notes/new folder/Nested.md"), "# Nested").unwrap();
	h.app.folder_loaded(1, false, Tree::read(root.clone()));
	let tree = h.app.folder.tree.as_ref().unwrap();
	assert!(!tree.collapsed(notes));
	assert!(
		tree.rows()
			.iter()
			.any(|i| tree.entries[*i].path.ends_with("New.md"))
	);
	assert!(
		!tree
			.rows()
			.iter()
			.any(|i| tree.entries[*i].path.ends_with("Nested.md"))
	);
	assert!(
		h.app
			.folder
			.tree
			.as_ref()
			.unwrap()
			.entries
			.iter()
			.all(|e| !e.path.ends_with("Other note.md"))
	);
	// An older folder result cannot replace the latest requested tree.
	h.app.folder_loaded(0, true, Err(anyhow::anyhow!("stale")));
	assert_eq!(h.app.folder.tree.as_ref().unwrap().root, root);
}

#[test]
fn closing_a_folder_tab_returns_to_its_opener_with_a_right_neighbor() {
	use crate::state::Command;
	for phone in [false, true] {
		let mut h = Harness::new();
		h.app.tab_strip.phone = phone;
		let root = h.dir.path().to_owned();
		fs::write(root.join("chapter.md"), "# Chapter").unwrap();
		h.open("README.md", 2);
		h.open("README.zh-cn.md", 1);
		h.app.select_tab(0);
		h.wait_images(2);
		h.app.folder_loaded(
			0,
			true,
			crate::app::folder::Tree::read(root.clone()),
		);
		let chapter = h
			.app
			.folder
			.tree
			.as_ref()
			.unwrap()
			.entries
			.iter()
			.position(|entry| entry.path == root.join("chapter.md"))
			.unwrap();
		h.app
			.action(Command::Chrome(ChromeCommand::FolderEntry(chapter)));
		h.wait_images(0);
		assert_eq!(h.app.readers.active(), 1);
		assert_eq!(
			h.app.readers.entries()[2].path,
			root.join("README.zh-cn.md")
		);
		h.app.action(Command::Chrome(ChromeCommand::CloseTab(1)));
		assert_eq!(h.app.readers.session.path, Some(root.join("README.md")));
		h.wait_images(2);
		assert_eq!(h.app.readers.active(), 0);
		assert_eq!(h.app.readers.entries().len(), 2);
	}
}

#[test]
fn folder_image_entries_open_a_single_image_tab() {
	use crate::state::Command;
	let mut h = Harness::new();
	h.app.tab_strip.phone = true;
	let root = h.dir.path().to_owned();
	h.app.open(root.clone());
	let event = h.events.recv_timeout(Duration::from_secs(10)).unwrap();
	h.app.handle_user_event(&StubLoop, event);
	h.wait_images(2);
	let image = h
		.app
		.folder
		.tree
		.as_ref()
		.unwrap()
		.entries
		.iter()
		.position(|e| e.path == root.join("first.png"))
		.unwrap();
	h.app
		.action(Command::Chrome(ChromeCommand::FolderEntry(image)));
	h.wait_images(1);
	assert_eq!(h.app.readers.entries().len(), 2);
	assert_eq!(
		h.app.readers.session.path.as_ref(),
		Some(&root.join("first.png"))
	);
	assert_eq!(
		h.app
			.readers
			.session
			.display
			.snapshot
			.images
			.decoded()
			.len(),
		1
	);
}

#[test]
fn folder_scan_completion_preserves_newer_navigation() {
	for phone in [false, true] {
		for navigation in
			["open", "select", "current", "return", "new", "close"]
		{
			let mut h = Harness::new();
			h.app.tab_strip.phone = phone;
			h.open("README.md", 2);
			h.open("README.zh-cn.md", 1);
			let root = h.dir.path().to_owned();
			fs::write(root.join("new.md"), "# New").unwrap();
			h.app.open(root.clone());
			let completion = loop {
				let event =
					h.events.recv_timeout(Duration::from_secs(10)).unwrap();
				if matches!(event, Event::FolderLoaded { .. }) {
					break event;
				}
			};
			match navigation {
				"open" => h.app.open(root.join("new.md")),
				"select" => h.app.select_tab(0),
				"current" => h.app.select_tab(1),
				"return" => {
					h.app.select_tab(0);
					h.app.select_tab(1);
				}
				"new" => h.app.new_page(),
				"close" => h.app.close_tab(1),
				_ => unreachable!(),
			}
			h.app.set_folder_open(false);
			let path = h.app.readers.session.path.clone();
			let active = h.app.readers.active();
			let count = h.app.readers.entries().len();
			h.app.handle_user_event(&StubLoop, completion);
			assert_eq!(h.app.folder.tree.as_ref().unwrap().root, root);
			assert_eq!(h.app.readers.session.path, path, "{navigation}");
			assert_eq!(h.app.readers.active(), active, "{navigation}");
			assert_eq!(h.app.readers.entries().len(), count, "{navigation}");
			assert!(!h.app.folder.open, "{navigation}");
			assert!(!h.app.phone_folder_open(), "{navigation}");
		}
	}
}

#[test]
fn folder_scan_completion_preserves_newer_input_and_capture() {
	use crate::state::{Command, TextField};
	use markview_platform::event::{Ime, WindowEvent};
	for field in [TextField::Search, TextField::ExportTitle] {
		let mut h = Harness::new();
		let root = h.dir.path().to_path_buf();
		h.app.folder_loaded(
			0,
			true,
			crate::app::folder::Tree::read(root.clone()),
		);
		h.wait_images(2);
		let completion = crate::app::folder::Tree::read(root.clone());
		let capture = if field == TextField::Search {
			h.app.open_search();
			Command::Search(SearchCommand::SearchCase)
		} else {
			h.app.action(Command::Export(ExportCommand::Export));
			h.app
				.action(Command::Chrome(ChromeCommand::FocusInput(field)));
			Command::Export(ExportCommand::ExportRun)
		};
		let captured = h
			.app
			.buttons()
			.iter()
			.find(|b| b.action == capture)
			.unwrap()
			.id;
		h.app.interaction.widgets.captured = Some(captured);
		h.app.folder_loaded(0, false, completion);
		assert_eq!(h.app.focused_input(), Some(field));
		assert_eq!(h.app.interaction.widgets.captured, Some(captured));
		h.app
			.input_event(&WindowEvent::Ime(Ime::Commit("typed".into())));
		let text = match field {
			TextField::Search => h.app.readers.session.search.input.text(),
			TextField::ExportTitle => h.app.readers.session.export_title.text(),
			_ => unreachable!(),
		};
		assert_eq!(text, "typed");
		let command = Command::Chrome(ChromeCommand::FolderEntry(0));
		h.app.interaction.widgets.focus = Some(command.widget_id());
		h.app.interaction.widgets.captured = Some(command.widget_id());
		h.app.folder_loaded(
			0,
			false,
			crate::app::folder::Tree::read(root.clone()),
		);
		let valid = h
			.app
			.buttons()
			.iter()
			.any(|button| button.id == command.widget_id());
		assert_eq!(
			h.app.interaction.widgets.focus,
			valid.then(|| command.widget_id())
		);
		assert!(h.app.interaction.widgets.captured.is_none());
		h.app.tab_strip.phone = true;
		h.app.set_folder_open(true);
		let focus = h.app.interaction.widgets.focus;
		h.app.interaction.widgets.captured = focus;
		h.app
			.folder_loaded(0, false, crate::app::folder::Tree::read(root));
		assert!(focus.is_some());
		assert_eq!(h.app.interaction.widgets.focus, focus);
		assert_eq!(h.app.interaction.widgets.captured, focus);
	}
}

#[test]
fn folder_scan_completion_keeps_the_outline_when_the_folder_was_hidden() {
	let mut h = Harness::new();
	let root = h.dir.path().to_path_buf();
	h.app
		.folder_loaded(0, true, crate::app::folder::Tree::read(root.clone()));
	h.wait_images(2);
	h.app.toggle_outline();
	assert!(h.app.folder.open && h.app.interaction.overlays.outline.open());
	let completion = crate::app::folder::Tree::read(root);
	h.app.set_folder_open(false);
	h.app.folder_loaded(0, false, completion);
	assert!(!h.app.folder.open);
	assert!(h.app.interaction.overlays.outline.open());
}

#[test]
fn folder_links_prefer_existing_document_relative_paths() {
	let mut h = Harness::new();
	let root = h.dir.path().to_owned();
	for directory in ["docs/guide", "guide"] {
		fs::create_dir_all(root.join(directory)).unwrap();
	}
	for name in ["docs/index.md", "docs/guide/setup.md", "guide/setup.md"] {
		fs::write(root.join(name), "# Setup").unwrap();
	}
	for folder_loaded in [false, true] {
		if folder_loaded {
			h.app.folder_loaded(
				0,
				false,
				crate::app::folder::Tree::read(root.clone()),
			);
		}
		h.open("docs/index.md", 0);
		h.app.open_link("guide/setup.md#setup", false);
		h.wait_images(0);
		h.app.apply_anchor();
		assert_eq!(
			h.app.readers.session.path,
			Some(root.join("docs/guide/setup.md")),
			"folder loaded: {folder_loaded}"
		);
		assert!(h.app.readers.session.pending_anchor.is_none());
	}
	fs::remove_file(root.join("docs/guide/setup.md")).unwrap();
	h.open("docs/index.md", 0);
	h.app.open_link("guide/setup.md", false);
	h.wait_images(0);
	assert_eq!(
		h.app.readers.session.path,
		Some(root.join("guide/setup.md"))
	);
}

#[test]
fn desktop_folder_toggle_is_hidden_before_loading_a_tree() {
	use crate::{settings::WindowBorder, state::Command};
	let mut h = Harness::new();
	h.app.tab_strip.phone = false;
	for reading in [false, true] {
		if reading {
			h.open("README.md", 2);
		}
		for style in [
			WindowBorder::Breeze,
			WindowBorder::Windows,
			WindowBorder::Macos,
		] {
			h.app.frame.border = style;
			let buttons = h.app.buttons();
			assert!(
				!buttons
					.iter()
					.any(|b| b.action == Command::Chrome(ChromeCommand::Folder))
			);
			assert!(h.app.folder.tree.is_none());
			assert!(h.app.frame_layout().sidebar_toggle.is_none());
			assert_eq!(h.app.frame_layout().left_inset, 0.);
		}
	}
}

#[test]
fn folder_links_preserve_native_paths_with_url_delimiters() {
	let mut h = Harness::new();
	let root = h.dir.path().join("vault #100%25");
	fs::create_dir(&root).unwrap();
	fs::write(root.join("README.md"), "# Vault").unwrap();
	let mut names = vec!["Note #1.md", "Note %41.md"];
	if markview_platform::test_support::special_files() {
		names.push("Note ?1.md");
	}
	for name in &names {
		fs::write(root.join(name), "# A note").unwrap();
	}
	h.app
		.folder_loaded(0, true, crate::app::folder::Tree::read(root.clone()));
	h.wait_images(0);
	for name in names {
		let url = percent_encoding::utf8_percent_encode(
			name,
			percent_encoding::NON_ALPHANUMERIC,
		)
		.to_string();
		h.app.open_link(&url, false);
		assert!(!h.app.interaction.overlays.modal_open(), "{name}");
		assert_eq!(
			h.app.readers.session.path,
			Some(root.join(name).canonicalize().unwrap())
		);
		h.wait_images(0);
	}
	fs::write(root.join("Attachment.bin"), "data").unwrap();
	h.app.open_link("Attachment.bin", false);
	assert!(matches!(h.app.interaction.overlays.modal(),
		Some(crate::app::modal::Modal::OpenLocal { path, .. })
		if *path == root.join("Attachment.bin").canonicalize().unwrap()));
}

#[test]
fn folder_wikilinks_open_literal_percent_names_even_with_a_decoded_match() {
	let mut h = Harness::new();
	let root = h.dir.path().to_owned();
	for name in ["Note %41.md", "Note A.md", "Note %2541.md"] {
		fs::write(root.join(name), "# A heading\n\nA note.").unwrap();
	}
	h.app
		.folder_loaded(0, true, crate::app::folder::Tree::read(root.clone()));
	h.wait_images(2);
	for (source, name) in [
		("[[Note %41]]", "Note %41.md"),
		("[[Note %41.md#A heading|Section]]", "Note %41.md"),
		("[[Note %2541]]", "Note %2541.md"),
		("[Markdown](Note%20%41.md)", "Note A.md"),
	] {
		let doc = markview_commonmark::parse(source);
		let crate::document::BlockKind::Paragraph(text) =
			doc.blocks()[0].kind()
		else {
			panic!()
		};
		h.app.open_link(text[0].link_url().unwrap(), false);
		h.wait_images(0);
		h.app.apply_anchor();
		assert_eq!(
			h.app.readers.session.path,
			Some(root.join(name)),
			"{source}"
		);
		assert!(!h.app.status.is_error(), "{source}");
		assert!(h.app.readers.session.pending_anchor.is_none(), "{source}");
	}
}

#[test]
fn reveal_folder_opens_the_active_document_directory_externally() {
	use crate::state::Command;
	if !markview_platform::test_support::shell_launch() {
		return;
	}
	let capture = "MARKVIEW_TEST_REVEAL_FOLDER";
	let Ok(output) = std::env::var(capture) else {
		let dir = crate::test_support::TestDir::new();
		let opener = dir.path().join("xdg-open");
		fs::write(
			&opener,
			"#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$MARKVIEW_TEST_REVEAL_FOLDER\"\n",
		)
		.unwrap();
		markview_platform::test_support::set_mode(&opener, 0o755).unwrap();
		let result = std::process::Command::new(std::env::current_exe().unwrap())
			.args([
				"--exact",
				"app::document::tests::reveal_folder_opens_the_active_document_directory_externally",
			])
			.env("PATH", dir.path())
			.env(capture, dir.path().join("opened"))
			.output()
			.unwrap();
		assert!(result.status.success(), "{result:?}");
		return;
	};
	let mut h = Harness::new();
	h.app.action(Command::Chrome(ChromeCommand::RevealFolder));
	assert!(h.app.status.is_error());
	assert!(!std::path::Path::new(&output).exists());
	let nested = h.dir.path().join("nested notes #1");
	fs::create_dir(&nested).unwrap();
	fs::write(nested.join("note.md"), "A note").unwrap();
	h.app.folder_loaded(
		0,
		true,
		crate::app::folder::Tree::read(h.dir.path().into()),
	);
	h.wait_images(2);
	for sidebar_open in [true, false] {
		if !sidebar_open {
			h.app.toggle_folder();
			h.open("nested notes #1/note.md", 0);
		}
		let action = h
			.app
			.buttons()
			.into_iter()
			.find(|b| b.action == Command::Chrome(ChromeCommand::RevealFolder))
			.unwrap()
			.action;
		h.app.action(action);
		let expected = format!(
			"{}\n",
			h.app
				.readers
				.session
				.path
				.as_ref()
				.unwrap()
				.parent()
				.unwrap()
				.display()
		);
		let deadline = Instant::now() + Duration::from_secs(5);
		while fs::read_to_string(&output).unwrap_or_default() != expected {
			assert!(
				Instant::now() < deadline,
				"external folder was not opened"
			);
			std::thread::sleep(Duration::from_millis(10));
		}
		assert_eq!(h.app.folder.open, sidebar_open);
		assert_eq!(h.app.folder.tree.as_ref().unwrap().root, h.dir.path());
		fs::remove_file(&output).unwrap();
	}
}

#[test]
fn folder_overlay_clips_empty_page_mouse_touch_and_focus_targets() {
	use crate::state::{Command, TextField};
	let mut h = Harness::new();
	let empty = h.dir.path().join("empty");
	fs::create_dir(&empty).unwrap();
	h.app
		.folder_loaded(0, true, crate::app::folder::Tree::read(empty));
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	assert!(h.app.readers.session.path.is_none());
	for width in [360., 640., 1200.] {
		let mut chrome = h.app.chrome();
		chrome.frame.width = width;
		chrome.frame.height = 800.;
		let drawer = crate::app::chrome::folder::rect(
			width,
			800.,
			crate::app::TOP,
			crate::app::BOTTOM,
			260.,
		);
		let left = drawer.x + drawer.w;
		let buttons = chrome.buttons();
		let layout = crate::app::widgets::layout(&buttons);
		let empty_control = |action| {
			matches!(
				action,
				Command::Document(DocumentCommand::Open)
					| Command::Document(DocumentCommand::OpenUrl)
					| Command::Chrome(ChromeCommand::FocusInput(
						TextField::Url
					))
			)
		};
		for x in (0..drawer.w as usize).step_by(4) {
			for y in
				(drawer.y as usize..(drawer.y + drawer.h) as usize).step_by(4)
			{
				let point = (x as f32, y as f32);
				// The empty page's `Open` controls live outside the drawer.
				assert!(
					!layout
						.hit(point)
						.is_some_and(|w| empty_control(w.message))
				);
				assert!(
					!layout
						.hit_touch(point, 44.)
						.is_some_and(|w| empty_control(w.message))
				);
			}
		}
		for button in buttons
			.iter()
			.filter(|b| empty_control(b.action) && b.rect.y > crate::app::TOP)
		{
			let hit = button.widget().hit_rect().unwrap();
			assert!(hit.x >= left);
			assert!(hit.w > 0.);
			assert!(
				layout
					.hit((hit.x + hit.w / 2., hit.y + hit.h / 2.))
					.is_some()
			);
		}
		let toggle = buttons
			.iter()
			.find(|b| b.action == Command::Chrome(ChromeCommand::Folder))
			.unwrap();
		assert_eq!(toggle.rect.y, 6.);
	}
	// Closing the sidebar restores the empty page's original controls.
	h.app.toggle_folder();
	assert!(h.app.buttons().iter().any(|b| b.action
		== Command::Chrome(ChromeCommand::FocusInput(TextField::Url))));
}

#[test]
fn folder_sidebar_geometry_keyboard_and_pointer_ownership() {
	use crate::app::folder::Tree;
	use crate::state::Command;
	use winit::keyboard::{Key, NamedKey};
	let mut h = Harness::new();
	h.app.args.width = 1000;
	h.app.args.height = 400;
	for i in 0..60 {
		fs::write(h.dir.path().join(format!("note-{i:02}.md")), "A note")
			.unwrap();
	}
	// Use the same completion path without starting a second scan.
	h.app
		.folder_loaded(0, true, Tree::read(h.dir.path().into()));
	h.wait_images(2);
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	assert_eq!(h.app.folder_inset(), 260.);
	assert!(h.app.view_geometry().left >= 280.);
	assert!(
		h.app.options().width
			<= h.app.dimensions().0 - h.app.folder_inset() - 40.
	);
	h.app.interaction.pointer.move_to((20., 150.));
	assert!(h.app.pointer_in_folder());
	h.app.folder.scroll.reset();
	h.app.wheel_folder(h.app.animations.scrolls.wheel(
		100.0,
		Instant::now(),
		markview_interaction::WheelMode::Detent,
	));
	assert_eq!(
		h.app.folder.scroll.offset(),
		0.,
		"the wheel eases the tree instead of jumping"
	);
	assert!(h.app.folder.scroll.animating());
	let (_, thumb) = h.app.folder_bar().expect("the tree scrolls").bars();
	h.app
		.interaction
		.pointer
		.move_to((thumb.x + thumb.w / 2., thumb.y + thumb.h / 2.));
	assert!(h.app.begin_folder_drag());
	assert!(
		!h.app.folder.scroll.animating(),
		"the grabbed thumb stops the ease"
	);
	let held = h.app.folder.scroll.offset();
	h.app
		.advance_control_scroll(Instant::now() + Duration::from_secs(1));
	assert_eq!(
		h.app.folder.scroll.offset(),
		held,
		"the thumb stayed under the held pointer"
	);
	h.app.folder.grab = None;
	h.app.interaction.pointer.move_to((20., 150.));
	h.app.wheel_folder(h.app.animations.scrolls.wheel(
		100.0,
		Instant::now(),
		markview_interaction::WheelMode::Detent,
	));
	assert!(h.app.folder.scroll.animating());
	h.app
		.advance_control_scroll(Instant::now() + Duration::from_secs(1));
	assert!(h.app.folder.scroll.offset() > 0.);
	assert!(!h.app.folder.scroll.animating());
	h.app.scroll_folder(10000.);
	assert!(h.app.folder.scroll.offset() > 0.);
	let document_scroll = h.app.readers.session.scrolling.offset;
	let (track, _) = h.app.folder_bar().unwrap().bars();
	h.app
		.interaction
		.pointer
		.move_to((track.x + track.w / 2., track.y + 5.));
	assert!(h.app.begin_folder_drag());
	assert_eq!(h.app.readers.session.scrolling.offset, document_scroll);
	h.app.folder.grab = None;
	let buttons = h.app.buttons();
	let ids: std::collections::HashSet<_> =
		buttons.iter().map(|b| b.id).collect();
	assert_eq!(
		ids.len(),
		buttons.len(),
		"Sidebar and toolbar controls have distinct identities"
	);
	let entry = buttons
		.iter()
		.find(|b| {
			matches!(b.action, Command::Chrome(ChromeCommand::FolderEntry(_)))
		})
		.unwrap();
	assert!(
		entry.widget().hit_rect().unwrap().y >= h.app.folder_rect().y + 38.
	);
	h.app.interaction.widgets.focus =
		Some(Command::Chrome(ChromeCommand::FolderEntry(0)).widget_id());
	assert!(h.app.key_pressed(&Key::Named(NamedKey::ArrowDown)));
	assert_eq!(
		h.app.interaction.widgets.focus,
		Some(Command::Chrome(ChromeCommand::FolderEntry(1)).widget_id())
	);
	assert!(h.app.folder.scroll.offset() <= 28.);
	assert!(h.app.key_pressed(&Key::Named(NamedKey::ArrowUp)));
	assert_eq!(
		h.app.interaction.widgets.focus,
		Some(Command::Chrome(ChromeCommand::FolderEntry(0)).widget_id())
	);
	// The top-left control owns a complete press and toggles both ways.
	for open in [false, true] {
		h.app
			.advance_drawers(Instant::now() + Duration::from_secs(1));
		let buttons = h.app.buttons();
		let toggle = buttons
			.iter()
			.find(|b| b.action == Command::Chrome(ChromeCommand::Folder))
			.unwrap();
		h.app
			.interaction
			.pointer
			.move_to((toggle.rect.x + 14., toggle.rect.y + 14.));
		h.app.press_widget(&buttons);
		let action = h.app.release_widget().unwrap();
		h.app.action(action);
		assert_eq!(h.app.folder.open, open);
	}
	h.app.interaction.overlays.modal.send(Message::Open(
		crate::app::modal::Modal::OpenLocal {
			path: "unknown".into(),
			dir: "".into(),
			document_dir: None,
		},
	));
	assert!(!h.app.pointer_in_folder());
	assert!(!h.app.folder_key(&Key::Named(NamedKey::ArrowDown)));
	h.app.interaction.overlays.modal.send(Message::Dismiss);
	h.app.toggle_folder();
	assert_eq!(h.app.folder_inset(), 0.);
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	assert!(h.app.view_geometry().left < 280.);
}

#[test]
fn folder_overlay_resize_keeps_search_and_its_focus() {
	use crate::state::{Command, TextField};
	use markview_platform::event::WindowEvent;
	use winit::{dpi::PhysicalSize, window::WindowId};
	let mut h = Harness::new();
	h.app.folder_loaded(
		0,
		true,
		crate::app::folder::Tree::read(h.dir.path().into()),
	);
	h.wait_images(2);
	h.app.open_search();
	assert!(h.app.folder.open && h.app.readers.session.search.open);
	for (width, folder_open) in [(760, true), (536, false), (900, false)] {
		h.app.handle_window_event(
			&StubLoop,
			WindowId::from_raw(0),
			WindowEvent::Resized(PhysicalSize::new(width, 800)),
		);
		assert_eq!(h.app.folder.open, folder_open);
		assert!(h.app.readers.session.search.open);
		assert_eq!(h.app.focused_input(), Some(TextField::Search));
		if !folder_open {
			assert_eq!(h.app.folder.reveal(h.app.frame_now()), 0.);
			assert!(!h.app.buttons().iter().any(|b| matches!(
				b.action,
				Command::Chrome(ChromeCommand::FolderEntry(_))
			)));
		}
	}
}

#[test]
fn folder_drawers_reconcile_on_resize_to_an_overlay() {
	use crate::state::Command;
	use markview_platform::event::WindowEvent;
	use winit::{dpi::PhysicalSize, window::WindowId};
	let mut h = Harness::new();
	h.app.folder_loaded(
		0,
		true,
		crate::app::folder::Tree::read(h.dir.path().into()),
	);
	h.wait_images(2);
	h.app.toggle_outline();
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	assert!(h.app.folder.open);
	assert!(h.app.interaction.overlays.outline.open());
	h.app.folder.grab = Some(0.);
	h.app.interaction.widgets.focus =
		Some(Command::Chrome(ChromeCommand::FolderEntry(0)).widget_id());
	h.app.interaction.widgets.captured =
		Some(Command::Chrome(ChromeCommand::FolderEntry(0)).widget_id());
	for (width, folder_open) in [(760, true), (536, false), (900, false)] {
		h.app.handle_window_event(
			&StubLoop,
			WindowId::from_raw(0),
			WindowEvent::Resized(PhysicalSize::new(width, 800)),
		);
		assert_eq!(h.app.folder.open, folder_open);
		assert!(h.app.interaction.overlays.outline.open());
		if width == 536 {
			assert_eq!(h.app.folder.reveal(h.app.frame_now()), 0.);
			assert!(h.app.folder.grab.is_none());
			assert!(h.app.interaction.widgets.focus.is_none());
			assert!(h.app.interaction.widgets.captured.is_none());
			assert!(!h.app.pointer_in_folder());
			assert!(!h.app.buttons().iter().any(|button| matches!(
				button.action,
				Command::Chrome(ChromeCommand::FolderEntry(_))
			)));
		}
	}
}

#[test]
fn folder_and_outline_rows_slide_when_a_branch_opens() {
	use crate::state::{ChromeCommand, Command};
	let mut h = Harness::new();
	fs::create_dir(h.dir.path().join("Notes")).unwrap();
	fs::write(h.dir.path().join("Notes/Child.md"), "# Child").unwrap();
	fs::write(
		h.dir.path().join("README.md"),
		"# One\n\n## Two\n\n### Three\n",
	)
	.unwrap();
	h.app.folder_loaded(
		0,
		true,
		crate::app::folder::Tree::read(h.dir.path().into()),
	);
	h.wait_images(0);
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	let folder = h.app.folder.tree.as_ref().unwrap();
	let directory = folder
		.entries
		.iter()
		.position(|entry| entry.path.ends_with("Notes"))
		.unwrap();
	let child = folder
		.entries
		.iter()
		.position(|entry| entry.path.ends_with("Child.md"))
		.unwrap();
	h.app
		.action(Command::Chrome(ChromeCommand::FolderEntry(directory)));
	assert!(h.app.folder.animating());
	assert!(h.app.drawer_deadline(Instant::now()).is_some());
	h.app.folder.freeze_rows(Duration::from_millis(40));
	let list = crate::app::chrome::folder::list(
		h.app.folder_rect(),
		h.app.folder.tree.as_ref().unwrap().rows().len(),
		h.app.folder.scroll.offset(),
	);
	let rows = h.app.folder.list_rows(&list, Instant::now());
	let arriving = rows.iter().find(|row| row.index == child).unwrap();
	assert!(arriving.band < 1.0, "the child grows out of its parent");
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	assert!(!h.app.folder.animating());

	h.app.toggle_outline();
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	let (parent, child) = {
		let entries = h.app.readers.session.outline_entries();
		(
			entries
				.iter()
				.position(|entry| entry.text == "One")
				.unwrap(),
			entries
				.iter()
				.position(|entry| entry.text == "Two")
				.unwrap(),
		)
	};
	h.app.toggle_outline_entry(parent);
	assert!(h.app.interaction.overlays.outline.animating());
	h.app
		.interaction
		.overlays
		.outline
		.freeze_rows(Duration::from_millis(40));
	let rows = {
		let entries = h.app.readers.session.outline_entries();
		h.app.interaction.overlays.outline.rows(
			&h.app.readers.session.outline_tree.rows(entries),
			Instant::now(),
		)
	};
	let leaving = rows.iter().find(|row| row.index == child).unwrap();
	assert!(leaving.band < 1.0, "the child shrinks into its parent");
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	assert!(!h.app.interaction.overlays.outline.animating());
}

#[test]
fn folder_sidebar_reuses_drawer_motion_and_keeps_outgoing_coverage() {
	use crate::layout::Draw;
	use crate::state::Command;
	let mut h = Harness::new();
	let empty = h.dir.path().join("empty");
	fs::create_dir(&empty).unwrap();
	h.app
		.folder_loaded(0, true, crate::app::folder::Tree::read(empty));
	assert!(h.app.drawer_deadline(Instant::now()).is_some());
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	let open = h.app.folder_rect();
	assert_eq!(open.x, 0.);
	let toggle = |app: &mut App<Proxy>| {
		app.buttons()
			.into_iter()
			.find(|b| b.action == Command::Chrome(ChromeCommand::Folder))
			.unwrap()
	};
	let open_toggle = toggle(&mut h.app);
	assert_eq!(open_toggle.rect.x, open.w - 36.);
	assert_eq!(open_toggle.rect.y, 6.);
	assert!(!open_toggle.active);
	let document_left = h.app.view_geometry().left;
	let has_sidebar = |draws: Vec<Draw>| {
		draws.iter().any(|draw| {
		matches!(draw, Draw::Rect(rect, _) if rect.w == open.w && rect.h == 800.)
	})
	};
	assert!(has_sidebar(h.app.overlay()));
	h.app.toggle_folder();
	h.app.folder.freeze_animation(Duration::from_millis(110));
	assert!(!h.app.folder.open);
	assert_eq!(h.app.folder.reveal(h.app.frame_now()), 0.125);
	let closing_toggle = toggle(&mut h.app);
	assert_eq!(closing_toggle.id, open_toggle.id);
	assert!(!closing_toggle.active);
	assert!(h.app.drawer_deadline(Instant::now()).is_some());
	assert!(has_sidebar(h.app.overlay()));
	let drawer = h.app.folder_rect();
	assert_eq!(drawer.x, -drawer.w * 0.875);
	let buttons = h.app.buttons();
	assert!(!buttons.iter().any(|b| matches!(
		b.action,
		Command::Chrome(ChromeCommand::FolderEntry(_))
	)));
	// The outgoing surface still covers empty-page widgets while sliding away.
	for button in buttons.iter().filter(|b| {
		matches!(
			b.action,
			Command::Document(DocumentCommand::Open)
				| Command::Document(DocumentCommand::OpenUrl)
		) && b.rect.y > crate::app::TOP
	}) {
		assert!(button.widget().hit_rect().unwrap().x >= drawer.x + drawer.w);
	}
	// Reversing a running close keeps using the shared animation and scheduler.
	h.app.toggle_folder();
	assert!(h.app.folder.open);
	assert!(h.app.folder.animating());
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	assert_eq!(h.app.folder_rect(), open);
	h.app.toggle_folder();
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	assert!(h.app.drawer_deadline(Instant::now()).is_none());
	assert!(!has_sidebar(h.app.overlay()));
	assert_eq!(h.app.folder_rect().x + open.w, 0.);
	assert!(!h.app.pointer_in_folder());
	let closed_toggle = toggle(&mut h.app);
	assert_eq!(closed_toggle.id, open_toggle.id);
	assert_eq!(closed_toggle.rect.y, 6.);
	assert!(
		closed_toggle.rect.x + closed_toggle.rect.w
			< h.app.frame_layout().tabs.x
	);
	assert!(!closed_toggle.active);
	assert!(h.app.view_geometry().left < document_left);
	h.app.toggle_folder();
	let opening_toggle = toggle(&mut h.app);
	assert_eq!(opening_toggle.id, closed_toggle.id);
	assert_eq!(opening_toggle.rect.y, closed_toggle.rect.y);
}

#[test]
fn file_sidebar_owns_the_full_left_column_without_moving_the_outline() {
	use crate::{app::folder::Tree, layout::Draw, state::Command};
	let mut h = Harness::new();
	h.app
		.folder_loaded(0, true, Tree::read(h.dir.path().into()));
	h.wait_images(2);
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	let surface = h.app.folder_surface();
	assert_eq!((surface.y, surface.h), (0., 800.));
	assert!(h.app.frame_layout().tabs.x >= surface.w + 10.);
	assert!(h.app.frame_layout().new_page.unwrap().x >= surface.w);
	h.app.interaction.overlays.outline.set_open(true);
	let body = h.app.folder_rect();
	h.app.readers.session.search.open = true;
	let outline = h.app.outline_drawer();
	assert_eq!(h.app.folder_rect(), body);
	assert!(h.app.search_input_rect().x >= surface.w + 12.);
	assert!(
		h.app
			.search_buttons()
			.iter()
			.all(|b| b.rect.intersect(surface).is_none())
	);
	assert!(
		h.app
			.buttons()
			.iter()
			.filter(|b| matches!(
				b.action,
				Command::Document(DocumentCommand::NewPage)
					| Command::Document(DocumentCommand::Open)
					| Command::Chrome(ChromeCommand::Settings)
					| Command::Document(DocumentCommand::Outline)
			))
			.all(|b| b.widget().hit_rect().is_none_or(|r| r.x >= surface.w))
	);
	let draws = h.app.overlay();
	let file_layer = draws
		.iter()
		.position(
			|draw| matches!(draw, Draw::Rect(rect, _) if *rect == surface),
		)
		.unwrap();
	let toolbar_layer = draws.iter().position(|draw| matches!(draw, Draw::Rect(rect, _) if rect.y == 0. && rect.w == 1200. && rect.h == crate::app::TOP)).unwrap();
	assert!(file_layer > toolbar_layer);
	h.app.interaction.pointer.move_to((surface.w, 20.));
	assert!(h.app.begin_sidebar_resize());
	let (x, y) = h.app.interaction.pointer.cursor();
	h.app.interaction.pointer.move_to((x + 60., y));
	h.app.drag_sidebar();
	h.app.interaction.panels.sidebar_mut().clear();
	assert_eq!(h.app.frame_layout().left_inset, surface.w + 60.);
	assert_eq!(h.app.outline_drawer(), outline);
	h.app.toggle_folder();
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	assert_eq!(h.app.frame_layout().left_inset, 0.);
	assert_eq!(h.app.outline_drawer(), outline);
}

#[test]
fn folder_sidebar_renders_beside_the_document() -> anyhow::Result<()> {
	use crate::render::{Renderer, Theme, View};
	let mut h = Harness::new();
	let root = h.dir.path().join("Research notes");
	fs::create_dir_all(root.join("Projects/Markview")).unwrap();
	fs::create_dir_all(root.join("Reading list")).unwrap();
	for (name, text) in [
		(
			"README.md",
			"# Research notes\n\nA folder of connected Markdown documents.\n\n## Start here\n\nRead [[Projects/Markview/Design|the design notes]] or browse the file tree.\n\n> Keep the page in focus while navigating a collection.\n",
		),
		(
			"Projects/Markview/Design.md",
			"# Design\n\nNative typography.",
		),
		("Reading list/Typography.md", "# Typography"),
		("Meeting notes.md", "# Meetings"),
	] {
		fs::write(root.join(name), text)?;
	}
	h.app
		.folder_loaded(0, true, crate::app::folder::Tree::read(root));
	h.wait_images(0);
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	h.app.toggle_outline();
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	let mut renderer = pollster::block_on(Renderer::new(None))?;
	let directory =
		Path::new(env!("CARGO_MANIFEST_DIR")).join("artifacts/folder-sidebar");
	fs::create_dir_all(&directory)?;
	for (dark, expanded) in
		[(false, true), (true, true), (false, false), (true, false)]
	{
		if h.app.folder.open != expanded {
			h.app.toggle_folder();
			h.app
				.advance_drawers(Instant::now() + Duration::from_secs(1));
			h.wait_images(0);
		}
		let sheet = markview_layout::style::Stylesheet::bundled(dark);
		h.app.preferences.values.stylesheet = sheet.clone();
		h.app.preferences.values.theme =
			if dark { Theme::Dark } else { Theme::Light };
		h.app.ui.set_stylesheet(sheet.clone());
		renderer.set_stylesheet(sheet);
		let geometry = h.app.view_geometry();
		let overlay = h.app.overlay();
		let horizontal = Default::default();
		let view = View {
			width: 1200,
			height: 800,
			scale: 1.,
			left: geometry.left,
			top: geometry.top,
			bottom: geometry.bottom,
			scroll: 0.,
			theme: h.app.preferences.values.theme,
			horizontal: &horizontal,
			selection: None,
			revision: h.app.readers.session.accepted_revision,
			right: 0.0,
			hovered_link: None,
			held_overflow: None,
		};
		let target = renderer.offscreen(view.width, view.height);
		let submission = renderer.render(
			&h.app.readers.session.display.snapshot,
			&view,
			&overlay,
			&target.create_view(&Default::default()),
		)?;
		renderer.wait(Some(submission))?;
		renderer.save_png(
			&target,
			&directory.join(match (dark, expanded) {
				(false, true) => "light.png",
				(true, true) => "dark.png",
				(false, false) => "light-collapsed.png",
				(true, false) => "dark-collapsed.png",
			}),
		)?;
	}
	Ok(())
}

#[test]
fn folder_session_restores_the_root_visibility_and_selected_document() {
	let mut h = Harness::new();
	let root = h.dir.path().to_owned();
	fs::write(root.join("Last read.md"), "# Last read\n\nSaved reading.")
		.unwrap();
	h.app.instance_path = Some(root.join("instance.lock"));
	h.app.persistence.path = Some(root.join("session.json"));
	h.app.persistence.initialized = true;
	h.app.preferences.values.restore_session = true;
	h.app.preferences.values.single_instance = true;
	h.app.register_instance();
	h.app
		.folder_loaded(0, true, crate::app::folder::Tree::read(root.clone()));
	h.wait_images(2);
	h.app.open(root.join("Last read.md"));
	h.wait_images(0);
	h.app.folder.open = false;
	h.app.flush_session();
	h.app.instance = None;

	let mut restored = Harness::new();
	restored.app.instance_path = Some(root.join("instance.lock"));
	restored.app.persistence.path = Some(root.join("session.json"));
	restored.app.preferences.values.restore_session = true;
	restored.app.preferences.values.single_instance = true;
	restored.app.register_instance();
	restored.app.restore_session();
	while restored.app.folder.tree.is_none() {
		let event = restored
			.events
			.recv_timeout(Duration::from_secs(10))
			.unwrap();
		restored.app.handle_user_event(&StubLoop, event);
	}
	assert_eq!(restored.app.folder.tree.as_ref().unwrap().root, root);
	assert!(!restored.app.folder.open);
	assert_eq!(
		restored.app.readers.session.path.as_ref(),
		Some(&root.join("Last read.md"))
	);
}

#[test]
#[ignore = "profiles the local repository, including build directories"]
fn folder_sidebar_repository_scroll_profile() {
	let mut h = Harness::new();
	fs::write(h.dir.path().join("profile.md"), "# A note\n\nOne tab.").unwrap();
	h.open("profile.md", 0);
	let scan = Instant::now();
	let tree = crate::app::folder::Tree::read(PathBuf::from(env!(
		"CARGO_MANIFEST_DIR"
	)))
	.unwrap();
	let entries = tree.entries.len();
	let scan_ms = scan.elapsed().as_secs_f64() * 1000.;
	h.app.folder_loaded(0, false, Ok(tree));
	h.app.set_folder_open(true);
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	h.app.interaction.pointer.move_to((120., 250.));
	let mut samples = Vec::new();
	for step in 0..100 {
		let started = Instant::now();
		h.app.scroll_folder(if step < 50 { 17.25 } else { -17.25 });
		std::hint::black_box(h.app.overlay());
		samples.push(started.elapsed().as_secs_f64() * 1000.);
	}
	samples.sort_by(f64::total_cmp);
	eprintln!(
		"folder scroll: {entries} entries, scan={scan_ms:.1} ms, overlay p50={:.2} ms, p95={:.2} ms",
		samples[49], samples[94]
	);
}

#[test]
fn selecting_a_tab_opens_the_folder_onto_its_document() {
	use crate::state::Command;
	let mut h = Harness::new();
	let root = h.dir.path().to_owned();
	fs::create_dir_all(root.join("zoo/deep")).unwrap();
	fs::write(root.join("zoo/deep/Zeta.md"), "# Zeta").unwrap();
	// Enough siblings that the note sits below the list's clip.
	for index in 0..30 {
		fs::write(root.join(format!("note-{index:02}.md")), "note").unwrap();
	}
	h.open("README.md", 2);
	h.open("zoo/deep/Zeta.md", 0);
	h.app
		.folder_loaded(0, false, crate::app::folder::Tree::read(root.clone()));
	h.app.set_folder_open(true);
	h.settle_folder();
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	let rows = |h: &Harness| -> Vec<PathBuf> {
		let tree = h.app.folder.tree.as_ref().unwrap();
		tree.rows()
			.iter()
			.map(|i| {
				tree.entries[*i]
					.path
					.strip_prefix(&tree.root)
					.unwrap()
					.to_owned()
			})
			.collect()
	};
	// A row is only reachable while its branch is open and on screen.
	let reachable = |h: &mut Harness| -> Vec<PathBuf> {
		let buttons = h.app.buttons();
		let tree = h.app.folder.tree.as_ref().unwrap();
		buttons
			.iter()
			.filter_map(|b| match b.action {
				Command::Chrome(ChromeCommand::FolderEntry(i)) => Some(
					tree.entries[i]
						.path
						.strip_prefix(&tree.root)
						.unwrap()
						.to_owned(),
				),
				_ => None,
			})
			.collect()
	};
	h.app
		.action(Command::Chrome(ChromeCommand::FolderCollapseAll));
	let collapsed = rows(&h);
	assert!(collapsed.contains(&PathBuf::from("README.md")));
	assert!(collapsed.iter().all(|path| path.components().count() == 1));
	h.app.action(Command::Chrome(ChromeCommand::SelectTab(0)));
	assert!(reachable(&mut h).contains(&PathBuf::from("README.md")));
	assert!(!reachable(&mut h).iter().any(|p| p.starts_with("zoo")));
	h.app.action(Command::Chrome(ChromeCommand::SelectTab(1)));
	let opened = rows(&h);
	for name in ["zoo", "zoo/deep", "zoo/deep/Zeta.md"] {
		assert!(opened.contains(&PathBuf::from(name)), "{opened:?}");
	}
	// The row lands inside the clip, not just somewhere in the tree.
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	assert!(reachable(&mut h).contains(&PathBuf::from("zoo/deep/Zeta.md")));
	assert!(
		h.app.folder.scroll.offset() > 0.,
		"the row scrolls into the clip"
	);
	// A closed tree stays out of the way of a tab switch.
	h.app.set_folder_open(false);
	h.app.action(Command::Chrome(ChromeCommand::SelectTab(0)));
	assert!(!h.app.folder.open);
}

#[test]
fn opening_a_linked_document_expands_the_folder_onto_its_row() {
	use crate::state::Command;
	let mut h = Harness::new();
	let root = h.dir.path().to_owned();
	fs::create_dir_all(root.join("deep/nested")).unwrap();
	fs::write(root.join("deep/nested/Note.md"), "# Note").unwrap();
	h.open("README.md", 2);
	h.app
		.folder_loaded(0, false, crate::app::folder::Tree::read(root.clone()));
	h.app.set_folder_open(true);
	h.settle_folder();
	h.app
		.action(Command::Chrome(ChromeCommand::FolderCollapseAll));
	let collapsed = h.app.folder.tree.as_ref().unwrap();
	assert!(
		!collapsed.rows().iter().any(|id| collapsed.entries[*id].path
			== root.join("deep/nested/Note.md"))
	);
	h.app.open_link("deep/nested/Note.md", false);
	h.wait_images(0);
	let note = root.join("deep/nested/Note.md");
	let tree = h.app.folder.tree.as_ref().unwrap();
	for path in [root.join("deep"), root.join("deep/nested"), note.clone()] {
		assert!(
			tree.rows().iter().any(|id| tree.entries[*id].path == path),
			"{path:?} stays hidden"
		);
	}
	assert_eq!(h.app.readers.session.path.as_ref(), Some(&note));
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	// The row lands inside the clip, not just somewhere in the tree.
	let buttons = h.app.buttons();
	let tree = h.app.folder.tree.as_ref().unwrap();
	assert!(
		buttons.iter().any(|b| matches!(b.action,
			Command::Chrome(ChromeCommand::FolderEntry(i))
				if tree.entries[i].path == note)),
		"the revealed row is not on screen"
	);
}

#[test]
fn every_navigation_path_closes_the_confirmation() {
	use crate::app::modal::Modal;
	use crate::security::{Security, Trust};

	type Navigation = fn(&mut Harness);
	let paths: [(&str, Navigation); 5] = [
		("reload", |h| {
			h.app
				.reload_document(&h.dir.path().join("README.zh-cn.md"), false);
		}),
		("open", |h| {
			h.app.open_document(
				h.dir.path().join("README.md"),
				Security::local(Trust::Trusted),
			);
		}),
		("new page", |h| h.app.new_page()),
		("select tab", |h| h.app.select_tab(0)),
		("close tab", |h| h.app.close_tab(1)),
	];
	for (name, navigate) in paths {
		let mut h = Harness::new();
		h.open("README.md", 2);
		h.open("README.zh-cn.md", 1);
		h.app.interaction.overlays.modal.send(Message::Open(
			Modal::OpenLocal {
				path: "local.bin".into(),
				dir: ".".into(),
				document_dir: None,
			},
		));
		assert!(
			h.app.interaction.overlays.modal_open(),
			"{name}: the confirmation did not open"
		);
		navigate(&mut h);
		assert!(
			!h.app.interaction.overlays.modal_open(),
			"{name}: the confirmation stayed open"
		);
	}
}

#[test]
fn folder_changes_and_manual_refresh_preserve_identity_scroll_focus_and_expansion()
 {
	use crate::state::Command;
	let mut h = Harness::new();
	let root = h.dir.path().to_owned();
	fs::create_dir_all(root.join("branch/deep")).unwrap();
	fs::write(root.join("branch/deep/Note.md"), "note").unwrap();
	for index in 0..60 {
		fs::write(root.join(format!("note-{index:02}.md")), "note").unwrap();
	}
	h.app
		.folder_loaded(0, false, crate::app::folder::Tree::read(root.clone()));
	h.app.set_folder_open(true);
	h.settle_folder();
	h.app
		.folder
		.tree
		.as_mut()
		.unwrap()
		.expand_to(&root.join("branch/deep/Note.md"));
	h.app.folder.reset_rows();
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	let id = h
		.app
		.folder
		.tree
		.as_ref()
		.unwrap()
		.entries
		.iter()
		.find(|entry| entry.path == root.join("note-20.md"))
		.unwrap()
		.id;
	let focus = Command::Chrome(ChromeCommand::FolderEntry(id)).widget_id();
	h.app.reveal_folder(id);
	let scroll = h.app.folder.scroll.offset();
	assert!(scroll > 0.);
	assert!(
		h.app.buttons().iter().any(|button| button.id == focus),
		"focused row is visible before update: scroll={scroll}"
	);
	h.app.interaction.widgets.focus = Some(focus);
	fs::write(root.join("branch/deep/New.md"), "note").unwrap();
	let deadline = Instant::now() + Duration::from_secs(8);
	while !h
		.app
		.folder
		.tree
		.as_ref()
		.unwrap()
		.entries
		.iter()
		.any(|entry| entry.path == root.join("branch/deep/New.md"))
	{
		let event = h
			.events
			.recv_timeout(deadline.saturating_duration_since(Instant::now()))
			.unwrap();
		if matches!(event, Event::FolderUpdated { .. }) {
			h.app.handle_user_event(&StubLoop, event);
		}
	}
	assert_eq!(
		h.app.folder.tree.as_ref().unwrap().entries[id].path,
		root.join("note-20.md")
	);
	assert_eq!(h.app.folder.scroll.offset(), scroll);
	assert_eq!(h.app.interaction.widgets.focus, Some(focus));
	h.settle_folder();
	assert_eq!(h.app.folder.scroll.offset(), scroll);
	assert_eq!(h.app.interaction.widgets.focus, Some(focus));
	let tree = h.app.folder.tree.as_ref().unwrap();
	assert!(
		tree.rows().iter().any(
			|id| tree.entries[*id].path == root.join("branch/deep/Note.md")
		)
	);
	fs::rename(root.join("branch"), root.join("renamed")).unwrap();
	h.settle_folder();
	let tree = h.app.folder.tree.as_ref().unwrap();
	assert!(
		!tree
			.entries
			.iter()
			.any(|entry| entry.path.starts_with(root.join("branch")))
	);
	assert!(!tree.rows().iter().any(|id| {
		tree.entries[*id]
			.path
			.starts_with(root.join("renamed/deep"))
	}));
	fs::remove_file(root.join("note-20.md")).unwrap();
	h.settle_folder();
	let next = h
		.app
		.folder
		.tree
		.as_ref()
		.unwrap()
		.entries
		.iter()
		.find(|entry| entry.path == root.join("note-21.md"))
		.unwrap()
		.id;
	assert_eq!(
		h.app.interaction.widgets.focus,
		Some(Command::Chrome(ChromeCommand::FolderEntry(next)).widget_id())
	);
	h.app.open_folder(root.join("missing"), false);
	h.settle_folder();
	fs::write(root.join("Still observed.md"), "note").unwrap();
	h.settle_folder();
	assert!(
		h.app
			.folder
			.tree
			.as_ref()
			.unwrap()
			.entries
			.iter()
			.any(|entry| entry.path == root.join("Still observed.md"))
	);
}

#[test]
fn excluded_folder_button_loads_on_demand_on_desktop_and_phone() {
	use crate::state::Command;
	for phone in [false, true] {
		let mut h = Harness::new();
		let root = h.dir.path().to_owned();
		fs::create_dir_all(root.join("node_modules/pkg/deep")).unwrap();
		fs::write(root.join("node_modules/pkg/Note.md"), "note").unwrap();
		h.app.tab_strip.phone = phone;
		h.app.folder_loaded(
			0,
			false,
			crate::app::folder::Tree::read(root.clone()),
		);
		h.app.set_folder_open(true);
		h.settle_folder();
		let toggle = |h: &mut Harness| {
			h.app
				.buttons()
				.into_iter()
				.find(|button| {
					button.action
						== Command::Chrome(ChromeCommand::FolderShowExcluded)
				})
				.unwrap()
		};
		let hidden = toggle(&mut h);
		assert!(hidden.active);
		let icon = hidden.icon.unwrap();
		h.app
			.action(Command::Chrome(ChromeCommand::FolderShowExcluded));
		h.settle_folder();
		let shown = toggle(&mut h);
		assert!(!shown.active);
		assert!(std::ptr::eq(shown.icon.unwrap(), icon));
		let find = |h: &Harness, name: &str| {
			h.app
				.folder
				.tree
				.as_ref()
				.unwrap()
				.entries
				.iter()
				.find(|entry| entry.path == root.join(name))
				.map(|entry| entry.id)
		};
		let excluded = find(&h, "node_modules").unwrap();
		assert!(find(&h, "node_modules/pkg").is_none());
		h.app.activate_folder_entry(excluded);
		h.settle_folder();
		let package = find(&h, "node_modules/pkg").unwrap();
		assert!(find(&h, "node_modules/pkg/Note.md").is_none());
		h.app.activate_folder_entry(package);
		h.settle_folder();
		assert!(find(&h, "node_modules/pkg/Note.md").is_some());
		h.app.activate_folder_entry(excluded);
		std::hint::black_box(h.app.overlay());
		h.settle_folder();
		assert!(find(&h, "node_modules/pkg").is_none());
		h.app
			.action(Command::Chrome(ChromeCommand::FolderShowExcluded));
		h.settle_folder();
		assert!(find(&h, "node_modules").is_none());
		let hidden_again = toggle(&mut h);
		assert!(hidden_again.active);
		assert!(std::ptr::eq(hidden_again.icon.unwrap(), icon));
	}
}

#[test]
fn folder_refresh_button_spins_through_the_real_manual_scan_update() {
	let mut h = Harness::new();
	let root = h.dir.path().to_owned();
	h.open("README.md", 2);
	open_observed_folder(&mut h, &root);
	assert!(!h.app.folder.animating());
	let before = h.app.folder.revision_number();
	fs::write(root.join("Added.md"), "# Added").unwrap();
	click_folder_refresh(&mut h);
	let clicked = Instant::now();
	assert!(h.app.folder.animating());
	let deadline = Instant::now() + Duration::from_secs(10);
	let (generation, update) = loop {
		let event = h
			.events
			.recv_timeout(deadline.saturating_duration_since(Instant::now()))
			.expect("manual folder update did not arrive");
		match event {
			Event::FolderUpdated { generation, update }
				if update.refresh.is_some() =>
			{
				break (generation, update);
			}
			Event::FolderUpdated { generation, update } => {
				h.app.folder_updated_at(generation, update, clicked);
			}
			other => h.app.handle_user_event(&StubLoop, other),
		}
	};
	assert!(update.refresh.is_some());
	h.app.folder_updated_at(generation, update, clicked);
	assert!(h.app.folder.revision_number() > before);
	assert!(
		h.app
			.folder
			.tree
			.as_ref()
			.unwrap()
			.entries
			.iter()
			.any(|entry| entry.path == root.join("Added.md")),
		"the scan result lands before the spin finishes"
	);
	assert!(h.app.folder.animating());
	let mid = clicked + Duration::from_millis(300);
	let angle = h.app.folder.refresh_angle(mid);
	assert!(angle > 0.0 && angle < std::f32::consts::TAU);
	h.app.folder.advance_animation(mid);
	assert!(h.app.folder.animating());
	let end = clicked + Duration::from_millis(600);
	h.app.folder.advance_animation(end);
	assert!(!h.app.folder.animating());
	assert_eq!(h.app.folder.refresh_angle(end), 0.0);
}

#[test]
fn folder_filesystem_updates_do_not_spin_the_refresh_button() {
	let mut h = Harness::new();
	let root = h.dir.path().to_owned();
	h.open("README.md", 2);
	open_observed_folder(&mut h, &root);
	assert!(!h.app.folder.animating());
	fs::write(root.join("Automatic.md"), "# Auto").unwrap();
	let deadline = Instant::now() + Duration::from_secs(10);
	loop {
		let event = h
			.events
			.recv_timeout(deadline.saturating_duration_since(Instant::now()))
			.expect("automatic folder update did not arrive");
		match event {
			Event::FolderUpdated { generation, update } => {
				assert_eq!(update.refresh, None);
				h.app.folder_updated(generation, update);
				if h.app
					.folder
					.tree
					.as_ref()
					.unwrap()
					.entries
					.iter()
					.any(|entry| entry.path == root.join("Automatic.md"))
				{
					break;
				}
			}
			other => h.app.handle_user_event(&StubLoop, other),
		}
	}
	assert!(!h.app.folder.animating());
	assert_eq!(h.app.folder.refresh_angle(Instant::now()), 0.0);
}

#[test]
fn repeated_refresh_requests_keep_the_spin_continuous_and_bounded() {
	let mut h = Harness::new();
	let root = h.dir.path().to_owned();
	h.open("README.md", 2);
	open_observed_folder(&mut h, &root);
	let start = Instant::now();
	h.app.refresh_folder_at(start);
	let mid = start + Duration::from_millis(200);
	let before = h.app.folder.refresh_angle(mid);
	h.app.refresh_folder_at(mid);
	assert_eq!(h.app.folder.refresh_angle(mid), before);
	let deadline = Instant::now() + Duration::from_secs(10);
	let mut updates = Vec::new();
	while updates.len() < 2 {
		let event = h
			.events
			.recv_timeout(deadline.saturating_duration_since(Instant::now()))
			.expect("manual refresh updates did not arrive");
		if let Event::FolderUpdated { generation, update } = event
			&& update.refresh.is_some()
		{
			updates.push((generation, update));
		}
	}
	assert_eq!(updates[0].1.refresh, Some(1));
	assert_eq!(updates[1].1.refresh, Some(2));
	let first = updates.remove(0);
	h.app
		.folder_updated_at(first.0, first.1, mid + Duration::from_millis(50));
	assert!(h.app.folder.animating());
	h.app
		.folder
		.advance_animation(start + Duration::from_secs(1));
	assert!(
		h.app.folder.animating(),
		"an older completion must not end the latest scan"
	);
	// Expanding a directory invalidates the delta, but the scan still finished.
	h.app.folder_view_changed();
	let second = updates.remove(0);
	h.app.folder_updated_at(
		second.0,
		second.1,
		start + Duration::from_millis(1300),
	);
	h.app
		.folder
		.advance_animation(start + Duration::from_millis(1799));
	assert!(h.app.folder.animating());
	h.app
		.folder
		.advance_animation(start + Duration::from_millis(1800));
	assert!(!h.app.folder.animating());
	assert_eq!(
		h.app
			.folder
			.refresh_angle(start + Duration::from_millis(1800)),
		0.0
	);
	h.app.refresh_folder_at(start + Duration::from_secs(3));
	assert!(h.app.folder.animating());
	let other = h.dir.path().join("other");
	fs::create_dir(&other).unwrap();
	h.app.open_folder(other, false);
	assert!(!h.app.folder.animating());
	assert_eq!(
		h.app.folder.refresh_angle(start + Duration::from_secs(3)),
		0.0
	);
}

#[test]
fn folder_refresh_replays_tab_reveal_and_rejects_stale_deltas() {
	use crate::state::Command;
	let mut h = Harness::new();
	let root = h.dir.path().to_owned();
	fs::create_dir_all(root.join("deep/nested")).unwrap();
	fs::write(root.join("deep/nested/Note.md"), "note").unwrap();
	h.open("README.md", 2);
	h.open("deep/nested/Note.md", 0);
	h.app
		.folder_loaded(0, false, crate::app::folder::Tree::read(root.clone()));
	h.app.set_folder_open(true);
	h.settle_folder();
	h.app
		.action(Command::Chrome(ChromeCommand::FolderCollapseAll));
	h.app.action(Command::Chrome(ChromeCommand::SelectTab(0)));
	h.app.refresh_folder();
	h.app.action(Command::Chrome(ChromeCommand::SelectTab(1)));
	assert!(
		!h.app.folder.tree.as_ref().unwrap().rows().iter().any(|id| h
			.app
			.folder
			.tree
			.as_ref()
			.unwrap()
			.entries[*id]
			.path
			== root.join("deep/nested/Note.md"))
	);
	loop {
		let event = h.events.recv_timeout(Duration::from_secs(8)).unwrap();
		if let Event::FolderUpdated { generation, update } = event {
			h.app.refresh_folder();
			h.app.folder_updated(generation, update);
			let tree = h.app.folder.tree.as_ref().unwrap();
			assert!(
				tree.rows().iter().any(|id| tree.entries[*id].path
					== root.join("deep/nested/Note.md")),
				"the applied batch replays the reveal even with another refresh queued"
			);
			break;
		}
	}

	h.settle_folder();
	let tree = h.app.folder.tree.as_ref().unwrap();
	assert!(
		tree.rows().iter().any(
			|id| tree.entries[*id].path == root.join("deep/nested/Note.md")
		)
	);
	h.app.refresh_folder();
	let (generation, revision, view_revision) = loop {
		let event = h.events.recv_timeout(Duration::from_secs(8)).unwrap();
		if let Event::FolderUpdated { generation, update } = event {
			let revision = update.revision;
			let view_revision = update.view_revision;
			h.app.folder_updated(generation, update);
			if !h.app.folder.updating() {
				break (generation, revision, view_revision);
			}
		}
	};
	for (generation, revision, view_revision) in [
		(generation, revision, view_revision),
		(generation + 1, revision + 1, view_revision),
		(generation, revision + 1, view_revision + 1),
	] {
		h.app.folder_updated(
			generation,
			crate::app::folder::observe::Update {
				revision,
				view_revision,
				directories: vec![(root.clone(), Vec::new())],
				catalog_changed: Default::default(),
				files: Default::default(),
				audit_files: false,
				error: None,
				refresh: None,
			},
		);
		assert!(!h.app.folder.tree.as_ref().unwrap().entries.is_empty());
	}
	h.app.action(Command::Chrome(ChromeCommand::SelectTab(0)));
	fs::remove_dir_all(&root).unwrap();
	h.settle_folder();
	assert!(h.app.folder.tree.as_ref().unwrap().entries.is_empty());
	assert!(h.app.folder.tree.as_ref().unwrap().error.is_some());
	fs::create_dir(&root).unwrap();
	fs::write(root.join("Restored.md"), "note").unwrap();
	h.settle_folder();
	assert!(!h.app.folder.tree.as_ref().unwrap().entries.is_empty());
	assert!(h.app.folder.tree.as_ref().unwrap().error.is_none());
}

#[test]
fn folder_collapse_all_prunes_running_parent_animation() {
	use crate::state::Command;
	let mut h = Harness::new();
	let root = h.dir.path().to_owned();
	fs::create_dir_all(root.join("branch/node_modules")).unwrap();
	fs::write(root.join("branch/node_modules/Note.md"), "note").unwrap();
	h.app
		.folder_loaded(0, false, crate::app::folder::Tree::read(root.clone()));
	h.app.set_folder_open(true);
	h.settle_folder();
	h.app.toggle_folder_excluded();
	h.settle_folder();
	let find = |h: &Harness, name: &str| {
		h.app
			.folder
			.tree
			.as_ref()
			.unwrap()
			.entries
			.iter()
			.find(|e| e.path == root.join(name))
			.unwrap()
			.id
	};
	h.app.activate_folder_entry(find(&h, "branch"));
	h.app.activate_folder_entry(find(&h, "branch/node_modules"));
	h.settle_folder();
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	h.app.activate_folder_entry(find(&h, "branch"));
	h.app
		.action(Command::Chrome(ChromeCommand::FolderCollapseAll));
	std::hint::black_box(h.app.overlay());
}

#[test]
fn folder_visibility_change_during_scan_keeps_observer_working() {
	let mut h = Harness::new();
	let root = h.dir.path().to_owned();
	h.app
		.folder_loaded(0, false, crate::app::folder::Tree::read(root.clone()));
	h.app.set_folder_open(true);
	h.settle_folder();
	h.app.open_folder(root.clone(), false);
	let completion = loop {
		let e = h.events.recv_timeout(Duration::from_secs(5)).unwrap();
		if matches!(e, Event::FolderLoaded { .. }) {
			break e;
		}
	};
	h.app.toggle_folder_excluded();
	h.app.handle_user_event(&StubLoop, completion);
	fs::write(root.join("Added.md"), "note").unwrap();
	h.settle_folder();
	assert!(
		h.app
			.folder
			.tree
			.as_ref()
			.unwrap()
			.entries
			.iter()
			.any(|e| e.path == root.join("Added.md"))
	);
}

#[test]
fn folder_same_root_replacement_clears_reused_row_capture() {
	use crate::state::Command;
	let mut h = Harness::new();
	let root = h.dir.path().to_owned();
	fs::remove_file(root.join("README.md")).unwrap();
	fs::remove_file(root.join("README.zh-cn.md")).unwrap();
	h.app
		.folder_loaded(0, false, crate::app::folder::Tree::read(root.clone()));
	h.app.set_folder_open(true);
	h.settle_folder();
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	let old_path = h.app.folder.tree.as_ref().unwrap().entries[0].path.clone();
	h.app.open_folder(root.clone(), true);
	// A queued completion can reflect filesystem edits not yet reconciled by the old tree.
	fs::write(root.join("000.png"), "new").unwrap();
	let generation = loop {
		if let Event::FolderLoaded { generation, .. } =
			h.events.recv_timeout(Duration::from_secs(5)).unwrap()
		{
			break generation;
		}
	};
	let command = Command::Chrome(ChromeCommand::FolderEntry(0));
	h.app.interaction.widgets.captured = Some(command.widget_id());
	h.app.folder_loaded(
		generation,
		true,
		crate::app::folder::Tree::read(root.clone()),
	);
	assert_ne!(
		h.app.folder.tree.as_ref().unwrap().entries[0].path,
		old_path
	);
	assert!(
		h.app.interaction.widgets.captured.is_none(),
		"capture retained while ID now names a different file"
	);
}

#[test]
fn multiple_footnote_references_return_to_the_one_that_was_opened() {
	let mut h = Harness::new();
	let mut source = String::from("Intro.\n\n");
	source.push_str(&"Leading paragraph.\n\n".repeat(24));
	source.push_str("First[^a] reference.\n\n");
	source.push_str(&"Middle paragraph.\n\n".repeat(24));
	source.push_str("Second[^a] reference.\n\n");
	source.push_str(&"Closing paragraph.\n\n".repeat(12));
	source.push_str("[^a]: The note.\n");
	fs::write(h.dir.path().join("notes.md"), source).unwrap();
	h.open("notes.md", 0);
	let references: Vec<_> = h
		.app
		.readers
		.session
		.display
		.snapshot
		.blocks
		.iter()
		.flat_map(|block| {
			block
				.anchor_positions()
				.filter_map(move |(anchor, y)| match anchor {
					markview_document::AnchorId::FootnoteReference {
						definition,
						occurrence,
					} => Some((
						markview_document::AnchorId::FootnoteReference {
							definition: definition.clone(),
							occurrence: *occurrence,
						},
						block.y + y,
					)),
					_ => None,
				})
		})
		.collect();
	assert_eq!(references.len(), 2);
	let id = match &references[0].0 {
		markview_document::AnchorId::FootnoteReference {
			definition, ..
		} => definition.clone(),
		_ => unreachable!(),
	};
	for (_, expected) in &references {
		h.app.readers.session.scrolling.offset = *expected;
		h.app.open_link_target(
			&markview_layout::scene::LinkTarget::FootnoteDefinition(id.clone()),
			false,
		);
		h.app.readers.session.advance_scroll(
			Instant::now() + Duration::from_secs(1),
			h.app.viewport(),
		);
		h.app.return_from_footnote(&id);
		let viewport = h.app.viewport();
		let session = &mut h.app.readers.session;
		session
			.advance_scroll(Instant::now() + Duration::from_secs(1), viewport);
		assert!((session.scrolling.offset - expected).abs() < 0.01);
	}
}

#[test]
fn note_embed_resumes_watching_when_the_active_tab_is_reselected() {
	let mut harness = Harness::new();
	harness.app.preferences.values.markdown_flavor =
		crate::settings::MarkdownFlavor::Obsidian;
	let root = harness.dir.path();
	let a = root.join("A.md");
	let b = root.join("B.md");
	fs::write(&a, "![[B#Section]]").unwrap();
	fs::write(&b, "# Section\n\nOriginal embedded passage").unwrap();
	fs::write(root.join("C.md"), "Unrelated document").unwrap();
	harness.open("A.md", 0);
	let a = a.canonicalize().unwrap();
	harness.open("C.md", 0);
	let tab = harness
		.app
		.readers
		.entries()
		.iter()
		.position(|tab| tab.session.path.as_ref() == Some(&a))
		.unwrap();
	harness.app.select_tab(tab);
	harness.wait_images(0);
	let text = |app: &App<Proxy>| {
		app.readers.session.display.snapshot.full_reading_text()
	};
	assert_eq!(harness.app.readers.session.path.as_ref(), Some(&a));
	assert!(text(&harness.app).contains("Original embedded passage"));
	fs::write(
		&b,
		"# Section\n\nEdited embedded passage of a different length",
	)
	.unwrap();
	let deadline = Instant::now() + Duration::from_secs(3);
	while let Ok(event) = harness
		.events
		.recv_timeout(deadline.saturating_duration_since(Instant::now()))
	{
		harness.app.handle_user_event(&StubLoop, event);
		if text(&harness.app).contains("Edited embedded passage") {
			return;
		}
		assert!(
			Instant::now() < deadline,
			"the resumed embed did not refresh"
		);
	}
	panic!(
		"the resumed embed did not refresh: {:?}",
		text(&harness.app)
	);
}

#[test]
fn note_embed_workspace_switch_refreshes_find_when_returning_to_a_tab() {
	check_embed_find_after_workspace_switch(false);
}

#[test]
fn note_embed_workspace_switch_refreshes_find_after_releasing_the_tab() {
	check_embed_find_after_workspace_switch(true);
}

fn check_embed_find_after_workspace_switch(release: bool) {
	let mut harness = Harness::new();
	harness.app.preferences.values.markdown_flavor =
		crate::settings::MarkdownFlavor::Obsidian;
	let outer = harness.dir.path().to_owned();
	let inner = outer.join("inner");
	let reader = inner.join("reader");
	fs::create_dir_all(&reader).unwrap();
	let a = reader.join("A.md");
	let outer_note = outer.join("Topic.md");
	let inner_note = inner.join("Topic.md");
	fs::write(&a, "![[Topic#Section]]").unwrap();
	fs::write(&outer_note, "# Section\n\nOuter topic match").unwrap();
	fs::write(&inner_note, "# Section\n\nInner topic passage").unwrap();
	fs::write(outer.join("C.md"), "Other tab").unwrap();
	let tracked = [a.canonicalize().unwrap(), outer_note, inner_note];
	let stamps = tracked.each_ref().map(|path| file_stamp(path));
	let until = |harness: &mut Harness, ready: &dyn Fn(&App<Proxy>) -> bool| {
		let deadline = Instant::now() + Duration::from_secs(10);
		while !ready(&harness.app) {
			let event = harness
				.events
				.recv_timeout(
					deadline.saturating_duration_since(Instant::now()),
				)
				.expect(
					"the requested workspace, layout, or query did not settle",
				);
			harness.app.handle_user_event(&StubLoop, event);
		}
	};

	harness.app.open_folder(outer.clone(), false);
	until(&mut harness, &|app| app.folder.root() == Some(&outer));
	harness.open("inner/reader/A.md", 0);
	assert!(
		harness
			.app
			.readers
			.session
			.display
			.snapshot
			.full_reading_text()
			.contains("Outer topic match")
	);
	harness.app.open_search();
	harness
		.app
		.readers
		.session
		.search
		.input
		.set_text(&mut harness.app.ui, "Outer topic match");
	harness.app.search_changed();
	until(&mut harness, &|app| {
		app.readers.session.search.matches.len() == 1
			&& !app.readers.session.search.preparing
	});
	let tab = harness.app.readers.active();
	harness.open("C.md", 0);
	harness.app.open_folder(inner.clone(), false);
	until(&mut harness, &|app| {
		app.folder.root() == Some(&inner) && !app.readers.session.layout_pending
	});

	if release {
		harness
			.app
			.readers
			.release_inactive(Instant::now() + Duration::from_secs(3600));
	}
	let inactive = harness.app.readers.session_at(tab).unwrap();
	assert_eq!(inactive.document.is_none(), release);
	assert_eq!(inactive.path.as_ref(), Some(&tracked[0]));
	assert_eq!(tracked.each_ref().map(|path| file_stamp(path)), stamps);
	harness.app.select_tab(tab);
	until(&mut harness, &|app| {
		let session = &app.readers.session;
		!session.layout_pending
			&& !session.search.preparing
			&& session
				.display
				.snapshot
				.full_reading_text()
				.contains("Inner topic passage")
	});
	assert_eq!(
		harness.app.readers.session.search.input.text(),
		"Outer topic match"
	);
	assert!(
		harness.app.readers.session.search.matches.is_empty(),
		"the new workspace still has the old search result"
	);
}

#[test]
fn backlinks_footer_opens_drawer_and_live_saves_update_the_active_note() {
	use crate::app::backlinks::Count;
	use crate::state::Command;
	let mut h = Harness::new();
	let folder = h.dir.path().join("backlinks");
	fs::create_dir(&folder).unwrap();
	let target = folder.join("README.md");
	let source = folder.join("Source.md");
	fs::write(&target, "# Target\n").unwrap();
	let body = format!(
		"{}\n\nContext [[README]] and [again](README.md#target).",
		"\n\nA long reading paragraph.".repeat(80)
	);
	fs::write(&source, &body).unwrap();
	fs::write(folder.join(".ignored.md"), "[[README]]").unwrap();

	h.app.open(folder.clone());
	let deadline = Instant::now() + Duration::from_secs(10);
	while !h.app.folder.backlinks.complete()
		|| h.app.readers.session.layout_pending
	{
		let event = h
			.events
			.recv_timeout(deadline.saturating_duration_since(Instant::now()))
			.unwrap();
		h.app.handle_user_event(&StubLoop, event);
	}
	assert_eq!(
		h.app.folder.backlinks.count(&h.app.readers.session),
		Some(Count::Known(2))
	);
	// The footer moves with the folder drawer until the slide finishes.
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	let footer = h
		.app
		.buttons()
		.into_iter()
		.find(|button| {
			button.action == Command::Document(DocumentCommand::Backlinks)
		})
		.expect("the footer count has a hit target");
	assert_eq!(footer.label, "2 backlinks");
	assert_eq!(footer.rect.y, h.app.dimensions().1 - crate::app::BOTTOM);
	h.app.interaction.pointer.move_to((
		footer.rect.x + footer.rect.w / 2.0,
		footer.rect.y + footer.rect.h / 2.0,
	));
	h.app.pointer_pressed();
	assert_eq!(h.app.interaction.widgets.captured, Some(footer.id));
	h.app.pointer_released();
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	assert!(h.app.interaction.overlays.outline.open());
	assert!(h.app.interaction.overlays.outline.backlinks());
	h.app.action(Command::Document(DocumentCommand::OutlineTab));
	let tab = h
		.app
		.buttons()
		.into_iter()
		.find(|button| {
			button.action == Command::Document(DocumentCommand::BacklinksTab)
		})
		.expect("the outline offers a backlinks tab");
	h.app.action(tab.action);
	assert_eq!(h.app.folder.backlinks.view.len(), 1);
	let group = h.app.folder.backlinks.view.row(0).unwrap().command();
	h.app.action(group);
	assert_eq!(h.app.folder.backlinks.view.len(), 3);
	let reference = h.app.folder.backlinks.view.row(1).unwrap().command();
	h.app.action(reference);
	while h.app.readers.session.layout_pending {
		let event = h
			.events
			.recv_timeout(deadline.saturating_duration_since(Instant::now()))
			.unwrap();
		h.app.handle_user_event(&StubLoop, event);
	}
	assert_eq!(
		h.app.readers.session.path.as_ref(),
		Some(&source.canonicalize().unwrap())
	);
	assert!(
		h.app
			.readers
			.session
			.scrolling
			.target
			.is_some_and(|target| target > 0.0)
			|| h.app.readers.session.scrolling.offset > 0.0
	);

	h.app.open(target);
	fs::write(source, "No more references.").unwrap();
	while h.app.folder.backlinks.count(&h.app.readers.session)
		!= Some(Count::Known(0))
	{
		let event = h
			.events
			.recv_timeout(deadline.saturating_duration_since(Instant::now()))
			.unwrap();
		h.app.handle_user_event(&StubLoop, event);
	}
	assert!(
		h.app
			.buttons()
			.iter()
			.any(|button| button.action == footer.action
				&& button.label == "0 backlinks")
	);
}

#[test]
fn cached_tab_activation_restores_the_window_title_without_a_reflow() {
	let mut h = Harness::new();
	for name in ["a.md", "b.md"] {
		fs::write(h.dir.path().join(name), name).unwrap();
		h.open(name, 0);
	}
	assert_eq!(h.app.window_title(), "b.md — Markview");
	h.app.select_tab(0);
	assert!(!h.app.readers.session.layout_pending);
	assert_eq!(h.app.window_title(), "a.md — Markview");
	h.app.close_tab(0);
	assert_eq!(h.app.window_title(), "b.md — Markview");
	h.app.new_page();
	assert_eq!(h.app.window_title(), "Markview");
}

#[test]
fn pinned_outline_survives_tab_switches_new_pages_and_reflow_keeps_its_place() {
	use crate::state::{Command, SettingsCommand};
	let mut h = Harness::new();
	let long: String = (1..=180)
		.map(|i| format!("## Heading {i}\n\nParagraph {i}.\n\n"))
		.collect();
	fs::write(h.dir.path().join("long.md"), format!("# Top\n\n{long}"))
		.unwrap();
	fs::write(h.dir.path().join("other.md"), "# Other\n\nText.").unwrap();
	h.app.preferences.values.width = 1000.0;
	h.open("long.md", 0);
	h.app
		.action(Command::Settings(SettingsCommand::OutlinePinned));
	assert!(h.app.interaction.overlays.outline.open());
	assert_eq!(h.app.outline_inset(), 300.0);
	assert_eq!(h.app.options().width, 860.0);
	// Pick a reading position in the middle, then hide and show the pinned
	// outline so the reading column width changes.
	let old = h.app.readers.session.display.snapshot.clone();
	let target = old.height * 0.5;
	let index = old
		.blocks
		.partition_point(|b| b.y <= target)
		.saturating_sub(1);
	let block = &old.blocks[index];
	let local = target - block.y;
	let block_id = block.id;
	h.app.readers.session.scrolling.offset = target;
	h.app.action(Command::Document(DocumentCommand::Outline));
	assert!(!h.app.interaction.overlays.outline.open());
	assert_eq!(h.app.options().width, 1000.0);
	h.wait_images(0);
	let placed = h
		.app
		.readers
		.session
		.display
		.snapshot
		.blocks
		.iter()
		.find(|b| b.id == block_id)
		.expect("the reading block survives reflow");
	let offset = h.app.readers.session.scrolling.offset;
	assert!((offset - (placed.y + local)).abs() < 0.5);
	// Ctrl+B reopens in pinned mode, and tab switches keep the drawer open.
	h.app.action(Command::Document(DocumentCommand::Outline));
	assert!(h.app.interaction.overlays.outline.open());
	h.app.select_tab(0);
	assert!(h.app.interaction.overlays.outline.open());
	h.app.action(Command::Document(DocumentCommand::NewPage));
	assert!(h.app.interaction.overlays.outline.open());
	// A blank page still keeps the pinned outline visible; opening another
	// document leaves it pinned as well.
	h.open("other.md", 0);
	assert!(h.app.interaction.overlays.outline.open());
	assert_eq!(h.app.outline_inset(), 300.0);
}

#[test]
fn pinning_and_unpinning_recenters_the_reading_column() {
	use crate::state::{Command, SettingsCommand};
	let mut h = Harness::new();
	h.app.preferences.values.width = 1000.;
	h.open("README.md", 2);
	let original = h.app.options().width;
	h.app.toggle_outline();
	assert_eq!(original, h.app.options().width);
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	for pinned in [true, false] {
		h.app
			.action(Command::Settings(SettingsCommand::OutlinePinned));
		let version = h.app.readers.session.version;
		let width = h.app.options().width;
		// The worker has not delivered the new snapshot during these frames.
		let now = Instant::now();
		for millis in [0, 55, 110, 165, 220] {
			let frame = now + Duration::from_millis(millis);
			h.app.animations.begin(frame);
			h.app.advance_drawers(frame);
			let geometry = h.app.view_geometry();
			assert_eq!(h.app.options().width, width);
			assert_eq!(h.app.readers.session.version, version);
			assert!(
				(geometry.left
					- ((1200. - geometry.right - 1000.) / 2.).max(20.))
				.abs()
					< 0.01
			);
		}
		let settled = h.app.view_geometry();
		h.wait_images(2);
		assert_eq!(h.app.view_geometry().left, settled.left);
		h.app
			.advance_drawers(Instant::now() + Duration::from_secs(1));
		assert_eq!(h.app.preferences.values.outline_pinned, pinned);
		let target = h.app.options().width;
		assert_eq!(target < original, pinned);
		assert_eq!(h.app.readers.session.display.snapshot.width, target);
		let drawer = h.app.outline_drawer();
		let view = h.app.view_geometry();
		assert_eq!(view.clip().w, if pinned { drawer.x } else { 1200. });
		assert_eq!(
			view.left * 2. + h.app.readers.session.display.snapshot.width,
			view.clip().w
		);
	}
}

#[test]
fn dragging_pinned_outline_past_docking_limit_restores_page_width() {
	use crate::state::{Command, SettingsCommand};
	let mut h = Harness::new();
	h.app.folder.tree =
		Some(crate::app::folder::Tree::read(h.dir.path().into()).unwrap());
	h.app.set_folder_open(true);
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	h.open("README.md", 2);
	let original = h.app.options().width;
	h.app.toggle_outline();
	h.app
		.action(Command::Settings(SettingsCommand::OutlinePinned));
	h.wait_images(2);
	assert!(h.app.options().width < original);
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	h.app.interaction.pointer.move_to((900., 150.));
	assert!(h.app.begin_sidebar_resize());
	h.app.interaction.pointer.move_to((680., 150.));
	h.app.drag_sidebar();
	h.wait_images(2);
	assert_eq!(h.app.outline_inset(), 0.);
	assert_eq!(h.app.options().width, original);
	assert_eq!(h.app.readers.session.display.snapshot.width, original);
	h.app.interaction.pointer.move_to((900., 150.));
	h.app.drag_sidebar();
	h.wait_images(2);
	assert_eq!(h.app.outline_inset(), 300.);
	assert!(h.app.options().width < original);
	assert_eq!(
		h.app.readers.session.display.snapshot.width,
		h.app.options().width
	);
}

#[test]
fn escape_closes_pinned_outline_without_folder_and_restores_layout_width() {
	use crate::state::{Command, SettingsCommand};
	use winit::keyboard::{Key, NamedKey};
	let mut h = Harness::new();
	h.app.preferences.values.width = 1000.;
	h.open("README.md", 2);
	let original = h.app.options().width;
	assert_eq!(original, 1000.);
	h.app
		.action(Command::Settings(SettingsCommand::OutlinePinned));
	h.wait_images(2);
	assert!(h.app.interaction.overlays.outline.open());
	assert_eq!(h.app.outline_inset(), 300.);
	assert_eq!(h.app.options().width, 860.);
	assert_eq!(h.app.readers.session.display.snapshot.width, 860.);
	assert!(h.app.key_pressed(&Key::Named(NamedKey::Escape)));
	assert!(!h.app.interaction.overlays.outline.open());
	assert_eq!(h.app.outline_inset(), 0.);
	h.wait_images(2);
	assert_eq!(h.app.options().width, original);
	assert_eq!(h.app.readers.session.display.snapshot.width, original);
}

#[test]
fn pinned_backlinks_share_width_and_switch_documents_without_losing_the_page() {
	use crate::state::{Command, SettingsCommand};

	let mut h = Harness::new();
	let folder = h.dir.path().join("links");
	fs::create_dir(&folder).unwrap();
	fs::write(folder.join("README.md"), "# Target\n").unwrap();
	fs::write(folder.join("Source.md"), "[[README]]\n").unwrap();
	fs::write(folder.join("Another.md"), "[[README]] and [[README]]\n")
		.unwrap();
	h.app.preferences.values.width = 1000.;
	h.app.open(folder);
	let deadline = Instant::now() + Duration::from_secs(10);
	while !h.app.folder.backlinks.complete()
		|| h.app.readers.session.layout_pending
	{
		let event = h
			.events
			.recv_timeout(deadline.saturating_duration_since(Instant::now()))
			.unwrap();
		h.app.handle_user_event(&StubLoop, event);
	}
	let original = h.app.options().width;
	h.app
		.action(Command::Settings(SettingsCommand::OutlinePinned));
	h.wait_images(0);
	assert!(h.app.interaction.overlays.outline.open());
	assert_eq!(h.app.outline_inset(), 300.);
	assert!(h.app.options().width < original);
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	let width = h.app.options().width;
	let version = h.app.readers.session.version;
	let doc = Command::Document;
	for cmd in [
		DocumentCommand::Backlinks,
		DocumentCommand::OutlineTab,
		DocumentCommand::BacklinksTab,
		DocumentCommand::BacklinksTab,
	] {
		h.app.action(doc(cmd));
		assert!(h.app.interaction.overlays.outline.open());
		assert_eq!(
			h.app.interaction.overlays.outline.backlinks(),
			cmd != DocumentCommand::OutlineTab
		);
		assert_eq!(h.app.outline_inset(), 300.);
		assert_eq!(h.app.options().width, width);
		assert_eq!(h.app.readers.session.version, version);
		assert!(!h.app.readers.session.layout_pending);
		assert_eq!(h.app.outline_reveal(), 1.);
	}
	h.app.interaction.pointer.move_to((500., 300.));
	h.app.pointer_pressed();
	h.app.pointer_released();
	assert!(h.app.interaction.overlays.outline.open());
	assert_eq!(h.app.folder.backlinks.view.len(), 2);
	let tab = doc(DocumentCommand::BacklinksTab);
	h.app.interaction.widgets.focus = Some(tab.widget_id());
	h.app.interaction.widgets.focus_visible = true;
	assert!(h.app.interaction.outline_owns_keyboard(true));
	let group = h.app.folder.backlinks.view.row(0).unwrap().command();
	h.app.move_outline(1);
	assert_eq!(h.app.interaction.widgets.focus, Some(group.widget_id()));
	assert!(h.app.interaction.outline_owns_keyboard(true));
	h.app.action(doc(DocumentCommand::OutlineExpandAll));
	assert_eq!(h.app.folder.backlinks.view.len(), 5);

	h.app.action(group);
	assert_eq!(h.app.folder.backlinks.view.len(), 3);
	h.app.action(doc(DocumentCommand::OutlineCollapseAll));
	assert_eq!(h.app.folder.backlinks.view.len(), 2);
	h.app.action(doc(DocumentCommand::OutlineExpandAll));
	let jump = h.app.folder.backlinks.view.row(4).unwrap().command();
	let original_tab = h.app.readers.active();
	h.app.action(jump);
	h.wait_images(0);
	h.app.ensure_outline();
	assert!(
		h.app
			.readers
			.session
			.path
			.as_ref()
			.unwrap()
			.ends_with("Source.md")
	);
	assert_eq!(h.app.folder.backlinks.view.len(), 0);
	assert_eq!(h.app.outline_inset(), 300.);
	assert!(h.app.interaction.overlays.outline.backlinks());
	h.app.select_tab(original_tab);
	h.wait_images(0);
	h.app.ensure_outline();
	assert_eq!(h.app.folder.backlinks.view.len(), 2);
	h.app.toggle_outline();
	assert!(!h.app.preferences.values.outline_visible);
	h.app.toggle_outline();
	assert!(h.app.preferences.values.outline_visible);
	assert!(h.app.interaction.overlays.outline.backlinks());
	assert_eq!(h.app.outline_inset(), 300.);
}

#[test]
fn backlinks_without_a_folder_show_an_action_and_keep_the_contents_tab() {
	use crate::state::Command;
	let mut h = Harness::new();
	fs::write(
		h.dir.path().join("Hello.md"),
		"# Project notes\n\nStart reading here.",
	)
	.unwrap();
	h.open("Hello.md", 0);
	h.app.toggle_outline();
	h.app
		.action(Command::Document(DocumentCommand::BacklinksTab));
	h.app
		.advance_drawers(Instant::now() + Duration::from_secs(1));
	let buttons = h.app.buttons();
	for cmd in [
		DocumentCommand::OutlineTab,
		DocumentCommand::BacklinksTab,
		DocumentCommand::BacklinksOpenFolder,
	] {
		assert!(
			buttons
				.iter()
				.any(|b| b.action == Command::Document(cmd) && b.enabled)
		);
	}
	h.app.action(Command::Document(DocumentCommand::OutlineTab));
	assert!(!h.app.interaction.overlays.outline.backlinks());
	assert!(h.app.interaction.overlays.outline.open());
}
