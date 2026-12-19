use super::*;
use crate::html::BlockEvent;

/// Records what the stack asks the parser to render; the tests assert on
/// stack state, so leaves only need to be counted.
#[derive(Default)]
struct Host {
	opaque: Vec<Range<usize>>,
	leaves: Vec<String>,
}

impl ContainerHost for Host {
	fn leaf(
		&mut self,
		text: &str,
		_range: Range<usize>,
		_depth: usize,
	) -> Vec<Block> {
		self.leaves.push(text.to_owned());
		vec![]
	}

	fn literal(&mut self, text: &str, _range: Range<usize>) -> Block {
		self.leaves.push(text.to_owned());
		markview_document::DocumentBuilder::new(
			markview_document::DocumentRevision::new(1),
		)
		.block(vec![], BlockKind::Rule)
	}
	fn make(&mut self, made: Made) -> Block {
		markview_document::DocumentBuilder::new(
			markview_document::DocumentRevision::new(1),
		)
		.block(made.anchors, made.kind)
	}

	fn summary(&mut self, _text: &str, _source: &Range<usize>) -> SpannedText {
		SpannedText::new()
	}

	fn opaque_until(&self, at: usize) -> usize {
		self.opaque
			.iter()
			.find(|range| range.start <= at && at < range.end)
			.map_or(0, |range| range.end)
	}
}

fn open(stack: &mut ContainerStack, name: &str) {
	let raw = format!("<{name}>");
	stack.open(name, false, Vec::new(), raw, 0);
}

fn no_container_events(events: &[BlockEvent]) -> bool {
	!events.iter().any(|event| {
		matches!(event, BlockEvent::Open { .. } | BlockEvent::Close { .. })
	})
}

/// Run the stack over `source` as one raw HTML block, with no container
/// prefixes to map.
fn consume(source: &str) -> (ContainerStack, Host) {
	let mut stack = ContainerStack::default();
	let mut host = Host::default();
	let mut out = Vec::new();
	let events = html::block_events(source, false);
	stack.consume(
		&events,
		source,
		|range| range,
		0,
		usize::MAX,
		"",
		&mut host,
		&mut out,
	);
	(stack, host)
}

#[test]
fn an_unclosed_container_stays_open_until_the_walk_ends() {
	let mut stack = ContainerStack::default();
	open(&mut stack, "div");
	assert_eq!(stack.len(), 1);
	assert!(matches!(
		&stack.frames[0].kind,
		FrameKind::Transparent { name } if name == "div"
	));
	assert_eq!(opaque_len("<div>x</div>"), None);
	let mut host = Host::default();
	let mut out = Vec::new();
	stack.pop_unclosed(&mut out, &mut host);
	assert_eq!(stack.len(), 0);
	assert_eq!(host.leaves, ["<div>"]);
}

#[test]
fn an_orphan_close_matches_nothing() {
	let mut stack = ContainerStack::default();
	let mut host = Host::default();
	let mut out = Vec::new();
	assert!(!stack.close("div", 10, "", &mut out, &mut host));
	open(&mut stack, "section");
	assert!(!stack.close("details", 20, "", &mut out, &mut host));
	assert!(!stack.close("p", 20, "", &mut out, &mut host));
	assert_eq!(stack.len(), 1);
	assert!(stack.frames[0].matches("section"));
	assert_eq!(opaque_len("<section>x</section>"), None);
}

#[test]
fn a_close_ends_the_nearest_match_and_everything_inside_it() {
	let mut stack = ContainerStack::default();
	open(&mut stack, "div");
	open(&mut stack, "section");
	open(&mut stack, "p");
	assert_eq!(stack.len(), 3);
	let names: Vec<&str> = stack
		.frames
		.iter()
		.filter_map(|frame| match &frame.kind {
			FrameKind::Transparent { name } => Some(name.as_str()),
			FrameKind::Details { .. } => None,
		})
		.collect();
	assert_eq!(names, ["div", "section", "p"]);
	assert_eq!(opaque_len("<div><section><p>x</p></section></div>"), None);
	let mut host = Host::default();
	let mut out = Vec::new();
	assert!(stack.close("div", 30, "", &mut out, &mut host));
	assert_eq!(stack.len(), 0);
}

#[test]
fn raw_text_elements_are_opaque_to_container_matching() {
	for name in ["script", "style", "textarea"] {
		let source = format!("<{name}></div></{name}>");
		assert_eq!(opaque_len(&source), Some(source.len()), "{name}");
		assert!(
			no_container_events(&html::block_events(&source, false)),
			"{name}"
		);
		assert_eq!(consume(&source).0.len(), 0, "{name}");
	}
}

#[test]
fn pre_and_foreign_content_stay_opaque() {
	for source in ["<pre><div>x</div></pre>", "<svg><div></div></svg>"] {
		assert_eq!(opaque_len(source), Some(source.len()), "{source}");
		assert!(
			no_container_events(&html::block_events(source, false)),
			"{source}"
		);
	}
}

#[test]
fn grouping_tags_are_transparent_containers() {
	let mut stack = ContainerStack::default();
	for name in ["div", "section", "p"] {
		open(&mut stack, name);
		let frame = stack.frames.last().expect("an open frame");
		assert!(matches!(
			&frame.kind,
			FrameKind::Transparent { name: open } if open == name
		));
		assert!(frame.matches(name));
		assert!(!frame.matches("details"));
		assert_eq!(opaque_len(&format!("<{name}>x</{name}>")), None);
	}
	assert_eq!(stack.len(), 3);
	let mut host = Host::default();
	let mut out = Vec::new();
	assert!(stack.close("div", 40, "", &mut out, &mut host));
	assert_eq!(stack.len(), 0);
}

thread_local! {
	pub(super) static PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn stray_closes_cannot_rescan_every_overflow_opener() {
	let mut counts = vec![];
	for n in [1024, 2048] {
		let src = format!("{}{}", "<div>".repeat(n), "</section>".repeat(n));
		let events = html::block_events(&src, false);
		assert_eq!(events.len(), 2 * n);
		PROBES.set(0);
		let bounded =
			ContainerStack::default().limit_depth(events, src.len(), 256);
		assert!(
			matches!(bounded.as_slice(), [BlockEvent::Literal { range }] if range == &(0..src.len()))
		);
		counts.push(PROBES.get());
	}
	assert!(
		counts[0] <= 1024 * 256 && counts[1] <= 2048 * 256,
		"{counts:?}"
	);
}

#[test]
fn reopening_a_tag_cannot_reset_the_overflow_search_budget() {
	let src = format!(
		"{}{}",
		"<div>".repeat(1024),
		"</details><details></details>".repeat(1024)
	);
	let events = html::block_events(&src, false);
	assert_eq!(events.len(), 4096);
	PROBES.set(0);
	ContainerStack::default().limit_depth(events, src.len(), 256);
	assert!(PROBES.get() <= 4096, "{}", PROBES.get());
}
