use markview_interaction::{
	Cursor, DocumentInteraction, Horizontal, Motion, Point, ScrollBounds,
	ScrollPhysics, WheelMode, horizontal_by, selection_scroll_speed,
};
use markview_layout::scene::{
	BlockLayout, Draw, LayoutSnapshot, LinkId, LinkRect, Overflow, PlacedBlock,
	Rect, ScrollbarMetrics, Viewport,
};
use std::{sync::Arc, time::Duration};
use web_time::Instant;

/// Test syntax for the old bounds-at-every-call API, now that [`ScrollPhysics`]
/// stores its own extent.
#[derive(Default)]
struct ScrollState(ScrollPhysics);
impl std::ops::Deref for ScrollState {
	type Target = ScrollPhysics;
	fn deref(&self) -> &ScrollPhysics {
		&self.0
	}
}
impl std::ops::DerefMut for ScrollState {
	fn deref_mut(&mut self) -> &mut ScrollPhysics {
		&mut self.0
	}
}
impl ScrollState {
	fn advance(&mut self, now: Instant, bounds: ScrollBounds) -> bool {
		self.0.fit(bounds);
		self.0.advance(now)
	}
	fn by(&mut self, delta: f32, bounds: ScrollBounds) {
		self.0.fit(bounds);
		self.0.by(delta);
	}
	fn set(&mut self, offset: f32, bounds: ScrollBounds) {
		self.0.fit(bounds);
		self.0.set(offset);
	}
	fn visible(&self, bounds: ScrollBounds) -> f32 {
		self.0.offset.clamp(0.0, bounds.max)
	}
	fn resolve(&mut self, bounds: ScrollBounds) {
		self.0.fit(bounds);
	}
}

fn snapshot() -> LayoutSnapshot {
	let rect = Rect {
		x: 0.0,
		y: 0.0,
		w: 100.0,
		h: 30.0,
	};
	LayoutSnapshot {
		height: 100.0,
		width: 100.0,
		blocks: vec![PlacedBlock {
			flow: Default::default(),
			id: markview_layout::document::BlockId::new(1).unwrap(),
			content: Default::default(),
			y: 0.0,
			layout: Arc::new(BlockLayout {
				height: 100.0,
				draws: vec![Draw::Image {
					rect,
					src: "image".into(),
					version: 1,
					title: "Image title".into(),
					dimensions: None,
				}]
				.into(),
				links: vec![LinkRect {
					rect: Rect { w: 30.0, ..rect },
					url: "https://example.com".into(),
					target: markview_layout::scene::LinkTarget::Url(
						"https://example.com".into(),
					),
					commands: 0..1,
					id: LinkId::Inline(
						markview_layout::document::LinkOccurrenceId::new(1)
							.unwrap(),
					),
				}]
				.into(),
				overflow: vec![Overflow {
					rect,
					content_width: 300.0,
					gutter: 12.0,
					commands: 0..1,
				}]
				.into(),
				..Default::default()
			}),
		}],
		..Default::default()
	}
}

#[test]
fn hover_and_hits_follow_viewport_and_horizontal_motion() {
	let snapshot = snapshot();
	let mut horizontal = Horizontal::default();
	let viewport = Viewport {
		width: 200.0,
		height: 100.0,
		right: 0.0,
		left: 20.0,
		top: 10.0,
		bottom: 10.0,
		scroll: 0.0,
	};
	let point = Point::new(25.0, 15.0);
	let metrics = ScrollbarMetrics::default();
	let context = DocumentInteraction {
		snapshot: &snapshot,
		viewport,
		horizontal: &horizontal,
		revision: 1,
	};
	assert_eq!(context.hover(point, false, false).cursor, Cursor::Pointer);
	assert!(context.hover(point, true, true).link.is_none());
	let image = Point::new(80.0, 15.0);
	assert_eq!(context.hover(image, false, false).cursor, Cursor::Default);
	assert_eq!(context.hover(image, false, true).cursor, Cursor::Pointer);
	assert_eq!(
		context.hover(image, false, true).image_title.as_deref(),
		Some("Image title")
	);
	let bar = context.overflow_bar(0, 0, metrics).unwrap();
	let hit = Point::new(
		bar.track.x + bar.track.w * 0.5,
		bar.track.y + bar.track.h * 0.5,
	);
	assert!(context.overflow_bar_at(hit, metrics).is_some());
	assert!(context.link(Point::new(25.0, 5.0)).is_none());
	assert!(horizontal_by(
		&snapshot,
		viewport,
		&mut horizontal,
		point,
		500.0
	));
	assert_eq!(horizontal[&(0, 0)], 200.0);
	let context = DocumentInteraction {
		snapshot: &snapshot,
		viewport,
		horizontal: &horizontal,
		revision: 1,
	};
	assert!(context.link(point).is_none());
	let context = DocumentInteraction {
		viewport: Viewport {
			scroll: 50.0,
			..viewport
		},
		..context
	};
	assert!(context.link(point).is_none());
}

#[test]
fn external_input_takes_over_and_pending_targets_survive_layout() {
	let start = Instant::now();
	let bounds = ScrollBounds {
		max: 1000.0,
		complete: true,
	};
	let mut scroll = ScrollState::default();
	scroll.fit(bounds);
	scroll.wheel_by(300.0, start);
	scroll.wheel_by(300.0, start);
	assert_eq!(scroll.target, Some(600.0));
	scroll.advance(start + Duration::from_millis(40), bounds);
	let visible = scroll.offset;
	scroll.wheel_by(-20.0, start + Duration::from_millis(40));
	assert_eq!(scroll.target, Some(visible - 20.0));
	scroll.by(10.0, bounds);
	assert_eq!(scroll.offset, visible + 10.0);
	assert!(scroll.animation.is_none());
	let prefix = ScrollBounds {
		max: 100.0,
		complete: false,
	};
	scroll.set(900.0, prefix);
	assert_eq!(scroll.visible(prefix), 100.0);
	let growing = ScrollBounds {
		max: 500.0,
		complete: false,
	};
	scroll.resolve(growing);
	assert_eq!(scroll.offset, 900.0);
	assert_eq!(scroll.visible(growing), 500.0);
	assert_eq!(scroll.target, Some(900.0));
	scroll.resolve(bounds);
	assert_eq!(scroll.offset, 900.0);
	scroll.target = Some(f32::INFINITY);
	scroll.by(0.0, prefix);
	assert_eq!(scroll.target, Some(f32::INFINITY));
	scroll.resolve(bounds);
	assert_eq!(scroll.offset, 1000.0);
}

#[test]
fn direct_wheel_follows_the_finger_and_a_detent_eases() {
	let start = Instant::now();
	let mut direct = ScrollPhysics::default();
	direct.set_max(1000.0);
	direct.wheel(80.0, start, WheelMode::Direct);
	assert_eq!(direct.offset, 80.0);
	assert!(!direct.animating());
	let mut detent = ScrollPhysics::default();
	detent.set_max(1000.0);
	detent.wheel(80.0, start, WheelMode::Detent);
	assert_eq!(detent.offset, 0.0);
	assert!(detent.animating());
	// A wheel outward at the top asks for the place it is already at.
	let mut edge = ScrollPhysics::default();
	edge.set_max(1000.0);
	edge.wheel(-80.0, start, WheelMode::Detent);
	assert!(!edge.animating());
}

#[test]
fn detents_between_frames_preserve_travel_and_velocity() {
	let start = Instant::now();
	for direction in [-1.0, 1.0] {
		let mut scroll = ScrollPhysics::default();
		scroll.set_max(4000.0);
		scroll.set(2000.0);
		scroll.wheel(120.0 * direction, start, WheelMode::Detent);
		let arrival = start + Duration::from_millis(45);
		let old = scroll.animation.unwrap();
		let position = old.offset_at(arrival);
		let epsilon = Duration::from_micros(100);
		let before = (position - old.offset_at(arrival - epsilon))
			/ epsilon.as_secs_f32();
		scroll.wheel(120.0 * direction, arrival, WheelMode::Detent);
		assert_eq!(scroll.offset, position);
		assert_eq!(scroll.target, Some(2000.0 + 240.0 * direction));
		let new = scroll.animation.unwrap();
		let after = (new.offset_at(arrival + epsilon) - position)
			/ epsilon.as_secs_f32();
		assert!((after - before).abs() < 10.0, "{before} -> {after}");
		scroll.advance(start + Duration::from_secs(1));
		assert_eq!(scroll.offset, 2000.0 + 240.0 * direction);
		assert!(!scroll.animating());
	}
}

#[test]
fn detents_at_the_boundary_do_not_restart_or_accumulate_travel() {
	let start = Instant::now();
	let mut scroll = ScrollPhysics::default();
	scroll.set_max(100.0);
	scroll.wheel(120.0, start, WheelMode::Detent);
	let end = scroll.animation.unwrap().end();
	for ms in (10..300).step_by(10) {
		scroll.wheel(
			120.0,
			start + Duration::from_millis(ms),
			WheelMode::Detent,
		);
		assert_eq!(scroll.target, Some(100.0));
		assert_eq!(scroll.animation.unwrap().end(), end);
	}
	scroll.advance(start + Duration::from_secs(1));
	assert_eq!(scroll.offset, 100.0);
	scroll.wheel(120.0, start + Duration::from_secs(1), WheelMode::Detent);
	assert!(!scroll.animating());
	scroll.set_max(1000.0);
	assert_eq!(scroll.offset, 100.0);
}

#[test]
fn detent_reversal_samples_the_old_motion_then_turns_immediately() {
	let start = Instant::now();
	let mut scroll = ScrollPhysics::default();
	scroll.set_max(2000.0);
	scroll.set(1000.0);
	scroll.wheel(120.0, start, WheelMode::Detent);
	let arrival = start + Duration::from_millis(45);
	let position = scroll.animation.unwrap().offset_at(arrival);
	scroll.wheel(-20.0, arrival, WheelMode::Detent);
	assert_eq!(scroll.offset, position);
	assert_eq!(scroll.target, Some(position - 20.0));
	scroll.advance(arrival + Duration::from_millis(8));
	assert!(scroll.offset < position);
	scroll.advance(arrival + Duration::from_secs(1));
	assert_eq!(scroll.offset, position - 20.0);
}

#[test]
fn detent_destinations_survive_incomplete_layout_and_direct_input_cancels() {
	let start = Instant::now();
	let mut scroll = ScrollPhysics::default();
	scroll.fit(ScrollBounds {
		max: 100.0,
		complete: false,
	});
	scroll.wheel(300.0, start, WheelMode::Detent);
	scroll.advance(start + Duration::from_secs(1));
	assert_eq!(scroll.offset, 100.0);
	assert_eq!(scroll.target, Some(300.0));
	scroll.set_max(1000.0);
	assert_eq!(scroll.offset, 300.0);
	scroll.wheel(120.0, start + Duration::from_secs(1), WheelMode::Detent);
	scroll.advance(start + Duration::from_millis(1040));
	let position = scroll.offset;
	scroll.wheel(
		-10.0,
		start + Duration::from_millis(1040),
		WheelMode::Direct,
	);
	assert_eq!(scroll.offset, position - 10.0);
	assert!(!scroll.animating());
}

#[test]
fn gesture_inertia_and_selection_edges_stop() {
	let start = Instant::now();
	let mut motion = Motion::new(start);
	motion.sample((0.0, 30.0), start + Duration::from_millis(20));
	assert!(motion.release(start + Duration::from_millis(25)));
	assert!(motion.advance(start + Duration::from_millis(40)).unwrap().1 > 0.0);
	assert!(motion.advance(start + Duration::from_secs(1)).is_none());
	assert_eq!(selection_scroll_speed(5.0, 10.0, 100.0, 0.0, 500.0), 0.0);
	assert_eq!(
		selection_scroll_speed(5.0, 10.0, 100.0, 50.0, 500.0),
		-875.0
	);
	assert_eq!(
		selection_scroll_speed(110.0, 10.0, 100.0, 50.0, 500.0),
		875.0
	);
	assert_eq!(
		selection_scroll_speed(110.0, 10.0, 100.0, 500.0, 500.0),
		0.0
	);
}

#[test]
fn fractional_wheel_tracks_input_and_stops_at_the_reported_distance() {
	let start = Instant::now();
	for interval in [8, 16, 33] {
		let mut scroll = ScrollPhysics::default();
		scroll.set_max(4000.0);
		// Twelve fractional packets total one three-line notch.
		let mut previous = 0.0;
		for ms in 0..=160 {
			let now = start + Duration::from_millis(ms);
			if ms < 96 && ms % 8 == 0 {
				scroll.wheel(10.5, now, WheelMode::Packet);
			}
			if ms % interval == 0 {
				scroll.advance(now);
				let received = ((ms / 8 + 1).min(12) as f32) * 10.5;
				assert!((previous..=received).contains(&scroll.offset));
				previous = scroll.offset;
			}
		}
		assert!(!scroll.advance(start + Duration::from_millis(160)));
		assert_eq!(scroll.offset, 126.0);
		assert_eq!(scroll.target, None);
	}
}

#[test]
fn a_single_fractional_notch_responds_on_the_first_frame() {
	let start = Instant::now();
	let mut scroll = ScrollPhysics::default();
	scroll.set_max(4000.0);
	scroll.wheel(31.5, start, WheelMode::Packet);
	assert!(scroll.advance(start + Duration::from_millis(16)));
	assert!((12.0..31.5).contains(&scroll.offset));
	assert!(!scroll.advance(start + Duration::from_millis(80)));
	assert_eq!(scroll.offset, 31.5);
}

#[test]
fn repeated_flicks_settle_between_batches_and_adopt_rounded_packets() {
	let mut at = Instant::now();
	let mut scroll = ScrollPhysics::default();
	scroll.set_max(4000.0);
	for burst in 1..=3 {
		scroll.wheel(60.0, at, WheelMode::Packet);
		scroll.wheel(120.0, at + Duration::from_millis(8), WheelMode::Detent);
		scroll.wheel(60.0, at + Duration::from_millis(16), WheelMode::Packet);
		assert!(!scroll.advance(at + Duration::from_millis(100)));
		assert_eq!(scroll.offset, 240.0 * burst as f32);
		assert_eq!(scroll.deadline(at + Duration::from_millis(100)), None);
		at += Duration::from_millis(350);
	}
	assert!(scroll.wheel_stream_alive(at));
	scroll.wheel(120.0, at, WheelMode::Detent);
	assert!(!scroll.advance(at + Duration::from_millis(80)));
	assert_eq!(scroll.offset, 840.0);
	at += Duration::from_millis(600);
	assert!(!scroll.wheel_stream_alive(at));
	scroll.wheel(120.0, at, WheelMode::Detent);
	assert!(scroll.advance(at + Duration::from_millis(80)));
}

#[test]
fn late_and_bursty_wheel_batches_glide_at_a_bounded_speed() {
	let start = Instant::now();
	for (count, delta) in [(1, 5000.0), (12, 300.0)] {
		let mut scroll = ScrollPhysics::default();
		scroll.set_max(20000.0);
		scroll.wheel(120.0, start, WheelMode::Packet);
		let arrival = start + Duration::from_millis(300);
		assert!(!scroll.advance(arrival));
		let mut last = 120.0;
		for frame in 0..=100 {
			let now = arrival + Duration::from_millis(frame * 8);
			if frame < count {
				scroll.wheel(delta, now, WheelMode::Packet);
			}
			scroll.advance(now);
			assert!((0.0..=64.01).contains(&(scroll.offset - last)));
			last = scroll.offset;
		}
		assert!(!scroll.animating());
		assert_eq!(scroll.offset, 120.0 + count as f32 * delta);
		assert_eq!(scroll.target, None);
	}
}

#[test]
fn packets_do_not_build_up_at_the_edge_or_inherit_an_opposing_detent() {
	let start = Instant::now();
	let mut scroll = ScrollPhysics::default();
	scroll.set_max(100.0);
	scroll.wheel(120.0, start, WheelMode::Packet);
	let end = scroll.animation.unwrap().end();
	scroll.wheel(120.0, start + Duration::from_millis(16), WheelMode::Packet);
	assert_eq!(scroll.animation.unwrap().end(), end);
	assert!(!scroll.advance(end));
	assert_eq!(scroll.offset, 100.0);
	scroll.wheel(30.0, end, WheelMode::Packet);
	assert!(!scroll.animating());
	scroll.set_max(2000.0);
	assert_eq!(scroll.offset, 100.0);
	let at = start + Duration::from_secs(1);
	scroll.wheel(120.0, at, WheelMode::Detent);
	scroll.advance(at + Duration::from_millis(16));
	let displayed = scroll.offset;
	scroll.wheel(-5.0, at + Duration::from_millis(20), WheelMode::Packet);
	assert_eq!(scroll.target, Some(displayed - 5.0));
	scroll.advance(at + Duration::from_millis(28));
	assert!(scroll.offset < displayed);
}

#[test]
fn direct_and_eased_steps_take_over_from_a_wheel_stream() {
	let start = Instant::now();
	let bounds = ScrollBounds {
		max: 4000.0,
		complete: true,
	};
	for eased in [false, true] {
		let mut scroll = ScrollState::default();
		scroll.fit(bounds);
		scroll.coast_wheel_by(120.0, start);
		scroll.coast_wheel_by(120.0, start + Duration::from_millis(40));
		scroll.advance(start + Duration::from_millis(48), bounds);
		let displayed = scroll.offset;
		assert!(scroll.animating());
		if eased {
			scroll.animate_by(10.0, start + Duration::from_millis(48));
			scroll.advance(start + Duration::from_secs(1), bounds);
		} else {
			scroll.by(10.0, bounds);
		}
		assert_eq!(scroll.offset, displayed + 10.0);
		assert!(!scroll.animating());
		assert_eq!(scroll.target, None);
	}
}

#[test]
fn cancelling_a_wheel_stream_forgets_its_target_when_layout_grows() {
	let start = Instant::now();
	let prefix = ScrollBounds {
		max: 100.0,
		complete: false,
	};
	let mut scroll = ScrollState::default();
	scroll.fit(prefix);
	scroll.coast_wheel_by(120.0, start);
	scroll.coast_wheel_by(120.0, start + Duration::from_millis(40));
	scroll.advance(start + Duration::from_millis(48), prefix);
	let displayed = scroll.offset;
	scroll.cancel();
	assert!(!scroll.animating());
	assert_eq!(scroll.target, None);
	assert_eq!(scroll.deadline(start + Duration::from_millis(48)), None);
	scroll.resolve(ScrollBounds {
		max: 4000.0,
		complete: true,
	});
	assert_eq!(scroll.offset, displayed);
	// A direct request beyond an incomplete prefix still survives cancellation.
	scroll.set(900.0, prefix);
	scroll.cancel();
	assert_eq!(scroll.target, Some(900.0));
}

#[test]
fn a_wheel_packet_after_a_pause_follows_the_new_input() {
	let start = Instant::now();
	let bounds = ScrollBounds {
		max: 4000.0,
		complete: true,
	};
	for delta in [-10.0, 10.0] {
		let mut scroll = ScrollState::default();
		scroll.fit(bounds);
		for frame in 0..=45 {
			let at = start + Duration::from_millis(frame * 8);
			if frame <= 15 && frame % 5 == 0 {
				scroll.coast_wheel_by(120.0, at);
			}
			scroll.advance(at, bounds);
		}
		let displayed = scroll.offset;
		assert_eq!(displayed, 480.0);
		assert!(!scroll.animating());
		scroll.coast_wheel_by(delta, start + Duration::from_millis(368));
		assert_eq!(scroll.target, Some(displayed + delta));
		for frame in 47..=300 {
			let before = scroll.offset;
			scroll.advance(start + Duration::from_millis(frame * 8), bounds);
			assert!((scroll.offset - before) * delta >= 0.0);
		}
		assert_eq!(scroll.offset, displayed + delta);
		assert!(!scroll.animating());
	}
}

#[test]
fn a_wheel_packet_after_a_frame_stall_starts_at_its_arrival() {
	let start = Instant::now();
	let bounds = ScrollBounds {
		max: 20000.0,
		complete: true,
	};
	for direction in [-1.0, 1.0] {
		for packets in [1, 4] {
			let mut scroll = ScrollState::default();
			scroll.set(10000.0, bounds);
			for frame in 0..=(packets - 1) * 5 + 1 {
				let at = start + Duration::from_millis(frame * 8);
				if frame % 5 == 0 {
					scroll.coast_wheel_by(120.0 * direction, at);
				}
				scroll.advance(at, bounds);
			}
			let displayed = scroll.offset;
			// No frames run during the pause. New travel starts when its
			// packet arrives, without replaying stale motion.
			let arrival =
				start + Duration::from_millis((packets - 1) * 40 + 240);
			scroll.coast_wheel_by(300.0 * direction, arrival);
			assert_eq!(scroll.target, Some(displayed + 300.0 * direction));
			scroll.advance(arrival, bounds);
			assert_eq!(scroll.offset, displayed);
			scroll.advance(arrival + Duration::from_millis(8), bounds);
			let travel = (scroll.offset - displayed) * direction;
			assert!(
				travel > 0.0 && travel <= 8000.0 * 0.0085,
				"travel: {travel}"
			);
			for frame in 2..=400 {
				scroll.advance(
					arrival + Duration::from_millis(frame * 8),
					bounds,
				);
			}
			assert!(!scroll.animating());
			assert!(
				(scroll.offset - displayed - 300.0 * direction).abs() < 1.0
			);
		}
	}
}

#[test]
fn a_small_wheel_reversal_discards_unpaid_travel() {
	let start = Instant::now();
	let bounds = ScrollBounds {
		max: 4000.0,
		complete: true,
	};
	for direction in [-1.0, 1.0] {
		// Reverse both a single packet and a burst.
		for packets in [1, 2] {
			let mut scroll = ScrollState::default();
			scroll.set(1000.0, bounds);
			for packet in 0..packets {
				let at = start + Duration::from_millis(packet * 40);
				scroll.coast_wheel_by(120.0 * direction, at);
				for frame in 1..=5 {
					scroll
						.advance(at + Duration::from_millis(frame * 8), bounds);
				}
			}
			let displayed = scroll.offset;
			let at = start + Duration::from_millis(packets * 40);
			let delta = -10.0 * direction;
			scroll.coast_wheel_by(delta, at);
			assert_eq!(scroll.target, Some(displayed + delta));
			scroll.advance(at + Duration::from_millis(8), bounds);
			assert!((scroll.offset - displayed) * delta > 0.0);
		}
	}
}
