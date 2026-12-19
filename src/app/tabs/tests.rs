use super::Tabs;
use std::{
	path::PathBuf,
	sync::Arc,
	time::{Duration, Instant},
};

#[test]
fn switching_restores_sessions_and_requests_remain_globally_ordered() {
	let mut tabs = Tabs::default();
	let now = Instant::now();
	tabs.open(PathBuf::from("a.md"), now);
	let first = tabs.request(crate::test_support::options(), true).unwrap();
	tabs.session.scrolling.offset = 123.0;
	tabs.open(PathBuf::from("b.md"), now);
	let second = tabs.request(crate::test_support::options(), false).unwrap();
	assert!(second.version > first.version);
	assert!(tabs.select(0, now));
	assert_eq!(tabs.session.scrolling.offset, 123.0);
	assert!(tabs.session.follow_update);
	let third = tabs.request(crate::test_support::options(), false).unwrap();
	assert!(third.version > second.version);
	assert_eq!(third.content_version, first.content_version);
}

#[test]
fn lifting_the_image_cap_is_per_tab_and_per_revision() {
	let mut tabs = Tabs::default();
	let now = Instant::now();
	tabs.open(PathBuf::from("a.md"), now);
	assert!(
		!tabs
			.request(crate::test_support::options(), false)
			.unwrap()
			.load_all_images
	);
	// The reader lifts the cap while reading `a.md`.
	tabs.session.image_loading.all = true;
	let requested = markview_layout::image::ImageSource::Resource(
		markview_layout::image::ResourceRef::document(
			"https://example.com/chosen.png",
		),
	);
	tabs.session.image_loading.requested = Some(requested.clone());
	assert!(
		tabs.request(crate::test_support::options(), false)
			.unwrap()
			.load_all_images
	);
	// A newly opened document starts capped, whatever `a.md` asked for.
	tabs.open(PathBuf::from("b.md"), now);
	assert!(
		tabs.request(crate::test_support::options(), false)
			.unwrap()
			.requested_image
			.is_none()
	);
	assert!(
		!tabs
			.request(crate::test_support::options(), false)
			.unwrap()
			.load_all_images
	);
	// Switching back keeps each tab's own answer.
	assert!(tabs.select(0, now));
	assert_eq!(
		tabs.request(crate::test_support::options(), false)
			.unwrap()
			.requested_image,
		Some(requested)
	);
	assert!(
		tabs.request(crate::test_support::options(), false)
			.unwrap()
			.load_all_images
	);
	// New content in `a.md` asks again.
	tabs.session.content_version += 1;
	tabs.session.image_loading.all = false;
	assert!(
		!tabs
			.request(crate::test_support::options(), false)
			.unwrap()
			.load_all_images
	);
}

#[test]
fn closing_tabs_preserves_active_state_and_releases_only_inactive_documents() {
	let mut tabs = Tabs::default();
	let now = Instant::now();
	tabs.open(PathBuf::from("a.md"), now);
	tabs.session.document = Some(crate::loaded::LoadedDocument::markdown(
		Arc::new(markview_commonmark::parse("a")),
	));
	tabs.open(PathBuf::from("b.md"), now);
	tabs.session.document = Some(crate::loaded::LoadedDocument::markdown(
		Arc::new(markview_commonmark::parse("b")),
	));
	tabs.release_inactive(now + Duration::from_secs(21));
	assert!(tabs.entries()[0].session.document.is_none());
	assert!(tabs.session.document.is_some());
	assert!(matches!(tabs.close(0, now), super::Closed::Inactive));
	assert_eq!(tabs.active(), 0);
	assert_eq!(tabs.session.path, Some(PathBuf::from("b.md")));
	assert!(matches!(tabs.close(0, now), super::Closed::Active));
	assert!(tabs.session.path.is_none());
	assert!(
		tabs.request(crate::test_support::options(), false)
			.is_none()
	);
}

#[test]
fn closing_active_tab_restores_neighbor_and_invalid_indices_preserve_state() {
	let mut tabs = Tabs::default();
	let now = Instant::now();
	for (name, scroll) in [("a.md", 10.0), ("b.md", 20.0), ("c.md", 30.0)] {
		tabs.open(PathBuf::from(name), now);
		tabs.session.scrolling.offset = scroll;
	}
	assert!(tabs.select(1, now));
	assert!(matches!(tabs.close(1, now), super::Closed::Active));
	assert_eq!(tabs.session.path, Some(PathBuf::from("c.md")));
	assert_eq!(tabs.session.scrolling.offset, 30.0);
	assert!(tabs.select(0, now));
	assert_eq!(tabs.session.scrolling.offset, 10.0);
	assert!(!tabs.select(9, now));
	assert!(matches!(tabs.close(9, now), super::Closed::Missing));
}

#[test]
fn reordering_preserves_every_session_and_the_active_request() {
	for active in 0..4 {
		for from in 0..4 {
			for to in 0..4 {
				let mut tabs = Tabs::default();
				let now = Instant::now();
				for i in 0..4 {
					tabs.open(PathBuf::from(format!("{i}.md")), now);
					tabs.session.scrolling.offset = 10.0 * i as f32;
				}
				tabs.select(active, now);
				let request = tabs
					.request(crate::test_support::options(), false)
					.unwrap();
				assert_eq!(tabs.move_tab(from, to), from != to);
				let mut order = vec![0, 1, 2, 3];
				let moved = order.remove(from);
				order.insert(to, moved);
				assert_eq!(
					tabs.active(),
					order.iter().position(|i| *i == active).unwrap()
				);
				assert_eq!(tabs.session.version, request.version);
				assert_eq!(tabs.session.path, Some(request.path));
				assert!(!tabs.move_tab(4, 0));
				assert!(!tabs.move_tab(0, 4));
				for (index, id) in order.into_iter().enumerate() {
					tabs.select(index, now);
					assert_eq!(
						tabs.session.path,
						Some(PathBuf::from(format!("{id}.md")))
					);
					assert_eq!(tabs.session.scrolling.offset, id as f32 * 10.0);
				}
			}
		}
	}
}

#[test]
fn background_open_preserves_active_reading_and_deduplicates_tabs() {
	let mut tabs = Tabs::default();
	let now = Instant::now();
	tabs.open(PathBuf::from("a.md"), now);
	tabs.session.document = Some(crate::loaded::LoadedDocument::markdown(
		Arc::new(markview_commonmark::parse("current")),
	));
	let document = tabs.session.document.clone().unwrap();
	tabs.session.scrolling.offset = 123.0;
	tabs.session.display.horizontal.insert((0, 0), 42.0);
	let request = tabs.request(crate::test_support::options(), true).unwrap();
	assert!(tabs.open_background(PathBuf::from("b.md"), Some("intro".into())));
	assert!(tabs.open_background(PathBuf::from("c.md"), None));
	assert!(!tabs.open_background(PathBuf::from("b.md"), None));
	assert!(!tabs.open_background(PathBuf::from("a.md"), None));
	assert_eq!(tabs.entries().len(), 3);
	let paths: Vec<_> =
		tabs.entries().iter().map(|tab| tab.path.clone()).collect();
	assert_eq!(paths, ["a.md", "c.md", "b.md"].map(PathBuf::from));
	assert_eq!(tabs.active(), 0);
	assert_eq!(tabs.session.path, Some(PathBuf::from("a.md")));
	assert_eq!(tabs.session.version, request.version);
	assert_eq!(tabs.session.scrolling.offset, 123.0);
	assert_eq!(tabs.session.display.horizontal[&(0, 0)], 42.0);
	assert!(tabs.session.follow_update);
	assert!(Arc::ptr_eq(
		tabs.session.document.as_ref().unwrap(),
		&document
	));
	assert!(tabs.select(2, now));
	assert_eq!(tabs.session.path, Some(PathBuf::from("b.md")));
	assert!(tabs.session.document.is_none());
	assert_eq!(
		tabs.session
			.pending_anchor
			.as_ref()
			.map(|pending| &pending.target)
			.and_then(markview_document::AnchorId::fragment),
		Some("intro")
	);
	let next = tabs.request(crate::test_support::options(), false).unwrap();
	assert_eq!(next.version, request.version + 1);
	assert_eq!(next.path, PathBuf::from("b.md"));
	assert!(tabs.select(0, now));
	assert_eq!(tabs.session.scrolling.offset, 123.0);
}

#[test]
fn background_tabs_can_be_reordered_closed_or_activated_by_closing_current() {
	let mut tabs = Tabs::default();
	let now = Instant::now();
	tabs.open(PathBuf::from("a.md"), now);
	assert!(tabs.open_background(PathBuf::from("b.md"), None));
	assert!(tabs.open_background(PathBuf::from("c.md"), None));
	assert!(tabs.move_tab(2, 1));
	assert!(matches!(tabs.close(2, now), super::Closed::Inactive));
	assert_eq!(tabs.session.path, Some(PathBuf::from("a.md")));
	assert!(matches!(tabs.close(0, now), super::Closed::Active));
	assert_eq!(tabs.session.path, Some(PathBuf::from("b.md")));
	assert!(tabs.session.document.is_none());
	assert_eq!(
		tabs.request(crate::test_support::options(), false)
			.unwrap()
			.path,
		PathBuf::from("b.md")
	);
}

#[test]
fn new_tabs_open_to_the_right_of_the_active_tab() {
	let mut tabs = Tabs::default();
	let now = Instant::now();
	for name in ["a.md", "b.md", "c.md"] {
		tabs.open(PathBuf::from(name), now);
	}
	assert!(tabs.select(1, now));
	tabs.open(PathBuf::from("d.md"), now);
	let paths = |tabs: &Tabs| {
		tabs.entries()
			.iter()
			.map(|tab| tab.path.clone())
			.collect::<Vec<_>>()
	};
	assert_eq!(
		paths(&tabs),
		["a.md", "b.md", "d.md", "c.md"].map(PathBuf::from)
	);
	assert_eq!(tabs.session.path, Some(PathBuf::from("d.md")));
	assert_eq!(tabs.active(), 2);
	assert!(tabs.select(0, now));
	assert!(tabs.open_background(PathBuf::from("e.md"), None));
	assert!(tabs.open_background(PathBuf::from("f.md"), None));
	assert_eq!(
		paths(&tabs),
		["a.md", "f.md", "e.md", "b.md", "d.md", "c.md"].map(PathBuf::from)
	);
	assert_eq!(tabs.session.path, Some(PathBuf::from("a.md")));
}

#[test]
fn switching_or_closing_a_tab_ends_its_scroll_animation() {
	let mut tabs = Tabs::default();
	let now = Instant::now();
	tabs.open(PathBuf::from("a.md"), now);
	tabs.session.animate_scroll_to(500.0, now);
	assert!(tabs.session.scroll_animating());
	// Opening another document leaves the first one's animation behind.
	tabs.open(PathBuf::from("b.md"), now);
	assert!(!tabs.session.scroll_animating());
	tabs.session.animate_scroll_to(500.0, now);
	assert!(tabs.select(0, now));
	assert!(!tabs.session.scroll_animating());
	// Closing the active tab swaps in a session with nothing in flight.
	tabs.session.animate_scroll_to(500.0, now);
	tabs.close(0, now);
	assert!(!tabs.session.scroll_animating());
}

#[test]
fn empty_page_keeps_parked_sessions_available_to_background_updates() {
	let mut tabs = Tabs::default();
	let now = Instant::now();
	tabs.new_page(now);
	assert!(tabs.entries().is_empty());
	tabs.open("a.md".into(), now);
	tabs.new_page(now);
	tabs.rename(0, "renamed.md".into());
	tabs.queue_anchor(0, Some("heading".into()));
	assert!(tabs.session.path.is_none());
	assert!(
		tabs.request(crate::test_support::options(), false)
			.is_none()
	);
	assert!(tabs.select(0, now));
	assert_eq!(tabs.session.path, Some("renamed.md".into()));
	assert_eq!(
		tabs.session
			.pending_anchor
			.as_ref()
			.map(|pending| &pending.target)
			.and_then(markview_document::AnchorId::fragment),
		Some("heading")
	);
}

#[test]
fn closing_active_tab_returns_to_the_most_recently_used_tab() {
	let mut tabs = Tabs::default();
	let now = Instant::now();
	for name in ["a.md", "b.md", "c.md"] {
		tabs.open(PathBuf::from(name), now);
	}
	assert!(tabs.select(0, now));
	assert!(tabs.select(2, now));
	assert!(matches!(tabs.close(2, now), super::Closed::Active));
	assert_eq!(tabs.session.path, Some(PathBuf::from("a.md")));
	assert!(matches!(tabs.close(0, now), super::Closed::Active));
	assert_eq!(tabs.session.path, Some(PathBuf::from("b.md")));
}

#[test]
fn ctrl_tab_walks_a_fixed_recent_snapshot_and_commits_only_its_end() {
	let mut tabs = Tabs::default();
	let now = Instant::now();
	for name in ["a.md", "b.md", "c.md", "d.md"] {
		tabs.open(PathBuf::from(name), now);
	}
	assert!(tabs.select(0, now));
	let step = |tabs: &mut Tabs, path: &str| {
		let index = tabs.cycle(true).unwrap();
		assert!(tabs.select_untracked(index, now));
		assert_eq!(tabs.session.path, Some(PathBuf::from(path)));
	};
	step(&mut tabs, "d.md");
	step(&mut tabs, "c.md");
	step(&mut tabs, "b.md");
	step(&mut tabs, "a.md");
	tabs.commit_cycle();
	assert_eq!(
		tabs.recent_order()
			.into_iter()
			.map(|id| tabs
				.entries()
				.iter()
				.find(|tab| tab.id == id)
				.unwrap()
				.path
				.clone())
			.collect::<Vec<_>>(),
		["a.md", "d.md", "c.md", "b.md"].map(PathBuf::from)
	);
}

#[test]
fn ctrl_shift_tab_reverses_and_unvisited_background_tabs_close_the_cycle() {
	let mut tabs = Tabs::default();
	let now = Instant::now();
	tabs.open(PathBuf::from("a.md"), now);
	assert!(tabs.open_background(PathBuf::from("b.md"), None));
	assert!(tabs.open_background(PathBuf::from("c.md"), None));
	let index = tabs.cycle(false).unwrap();
	assert!(tabs.select_untracked(index, now));
	assert_eq!(tabs.session.path, Some(PathBuf::from("b.md")));
	let index = tabs.cycle(false).unwrap();
	assert!(tabs.select_untracked(index, now));
	assert_eq!(tabs.session.path, Some(PathBuf::from("c.md")));
	tabs.commit_cycle();
	assert_eq!(tabs.recent_order().len(), 3);
}

#[test]
fn web_tab_labels_never_expose_the_synthetic_path() {
	let mut tabs = Tabs::default();
	let now = Instant::now();
	let url = "https://example.org/blog/post";
	tabs.open(crate::app::web_page::web_path(url), now);
	tabs.session.security = crate::security::Security::web(url.to_owned());
	assert_eq!(tabs.label(0), "example.org");
	assert!(!tabs.label(0).contains("web:"));
	assert_eq!(
		tabs.card_labels(0),
		("example.org".to_owned(), url.to_owned())
	);
	tabs.set_title(0, "Article".into());
	assert_eq!(tabs.label(0), "Article");
	assert_eq!(tabs.card_labels(0).0, "Article");
}

#[test]
fn the_strip_and_the_drawer_read_the_same_titles() {
	// Both surfaces share one rule, so the only thing that may differ between
	// them is which session they call active.
	let mut tabs = Tabs::default();
	let now = Instant::now();
	let url = "https://example.org/blog/post";
	tabs.open(PathBuf::from("local.md"), now);
	tabs.open(crate::app::web_page::web_path(url), now);
	tabs.open_background(PathBuf::from("background.md"), None);
	// The active tab's session lives outside its entry, so a label read from
	// the entry alone would show the synthetic web path.
	tabs.session.security = crate::security::Security::web(url.to_owned());
	tabs.set_title(1, "Article".into());
	let labels = tabs.labels();
	let strip = crate::app::tab_strip::TabStrip::default();
	let view = crate::app::chrome::SessionView::new(
		&tabs.session,
		tabs.entries(),
		tabs.active(),
		&strip,
		&[],
		&labels,
		None,
		None,
	);
	assert_eq!(
		view.labels(),
		["local.md", "Article", "background.md"].map(str::to_owned)
	);
	assert_eq!(view.labels(), labels);
	assert_eq!(view.label(3), "");
}

#[test]
fn the_strip_and_its_metrics_measure_the_readable_label() {
	let mut tabs = Tabs::default();
	let url = "https://example.org/blog/post";
	tabs.open(crate::app::web_page::web_path(url), Instant::now());
	tabs.session.security = crate::security::Security::web(url.to_owned());
	// The page title has not arrived yet, so the fallback path decides.
	assert_eq!(tabs.entries()[0].page_title, None);
	assert_eq!(tabs.labels(), ["example.org"]);
	let mut ui = crate::test_support::shaper();
	let mut measured = crate::app::tab_metrics::TabMetrics::default();
	measured.sync(&mut ui, &tabs.labels());
	let mut readable = crate::app::tab_metrics::TabMetrics::default();
	readable.sync(&mut ui, &["example.org".to_owned()]);
	assert_eq!(measured.widths, readable.widths);
}

#[test]
fn only_local_tabs_offer_a_path_to_the_file_catalog() {
	let mut tabs = Tabs::default();
	let now = Instant::now();
	tabs.open(PathBuf::from("local.md"), now);
	let url = "https://example.org/blog/post";
	tabs.open(crate::app::web_page::web_path(url), now);
	tabs.session.security = crate::security::Security::web(url.to_owned());
	assert_eq!(
		tabs.local_paths().collect::<Vec<_>>(),
		[std::path::Path::new("local.md")]
	);
	// A background local tab stays in the catalogue while a web tab is active.
	tabs.open(PathBuf::from("second.md"), now);
	assert!(tabs.select(0, now));
	assert_eq!(
		tabs.local_paths().collect::<Vec<_>>(),
		[
			std::path::Path::new("local.md"),
			std::path::Path::new("second.md")
		]
	);
}

#[test]
fn temporary_preview_reuses_one_tab_and_pin_keeps_it() {
	let mut tabs = Tabs::default();
	let now = Instant::now();
	let (index, inserted) = tabs.open_temporary(PathBuf::from("a.md"), now);
	assert_eq!((index, inserted), (0, true));
	assert!(tabs.entries()[0].temporary);
	let (index, inserted) = tabs.open_temporary(PathBuf::from("b.md"), now);
	assert_eq!((index, inserted), (0, false));
	assert_eq!(tabs.entries().len(), 1);
	assert_eq!(tabs.entries()[0].path, PathBuf::from("b.md"));
	assert!(tabs.entries()[0].temporary);
	assert!(tabs.open_background(PathBuf::from("c.md"), None));
	assert_eq!(tabs.entries().len(), 2);
	assert!(tabs.entries()[0].temporary);
	assert_eq!(tabs.entries()[0].path, PathBuf::from("b.md"));
	assert!(!tabs.entries()[1].temporary);
	assert_eq!(tabs.entries()[1].path, PathBuf::from("c.md"));
	let (index, inserted) = tabs.open_temporary(PathBuf::from("a.md"), now);
	assert_eq!((index, inserted), (0, false));
	assert_eq!(tabs.active(), 0);
	assert_eq!(tabs.entries()[0].path, PathBuf::from("a.md"));
	tabs.open(PathBuf::from("d.md"), now);
	assert_eq!(tabs.entries().len(), 3);
	assert!(tabs.entries().iter().filter(|tab| tab.temporary).count() == 1);
	assert_eq!(tabs.entries()[1].path, PathBuf::from("d.md"));
	assert!(tabs.pin(0));
	assert!(!tabs.pin(0));
	assert!(!tabs.is_temporary(0));
	let (_, inserted) = tabs.open_temporary(PathBuf::from("e.md"), now);
	assert!(inserted);
	assert!(tabs.is_temporary(tabs.active()));
}
