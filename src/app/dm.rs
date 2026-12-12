//! Windows Direct Manipulation panning and pinch zoom.
//!
//! The platform supplies batches of viewport statuses and content transforms.
//! Gesture interpretation stays platform-neutral so it tests everywhere.

use markview_platform::dm::{Batch, Mode, Status};
use markview_platform::event::{TouchPhase, WindowEvent};

use markview_interaction::{PanFeed, PanPhase, PanStatus};

/// Folds one pump's worth of viewport news into seam events, in logical
/// pixels.
///
/// The statuses of a batch come first, but a transform observed in the same
/// batch belongs to the gesture it closed: its delta is fed before the
/// release, so the last motion of a gesture is not orphaned after its
/// `Ended`.
///
/// Travel finer than one physical pixel cannot change what the reader shows,
/// so it waits in `carry` until it adds up to one — the OS inertia tail
/// decays for seconds through deltas a fraction of a pixel wide, and feeding
/// each one would redraw the page for nothing. A release flushes whatever is
/// left, so the page lands exactly where the viewport did.
pub(crate) fn fold(
	feed: &mut PanFeed,
	statuses: Vec<PanStatus>,
	transform: Option<(f32, f32)>,
	scale: f32,
	carry: &mut (f32, f32),
) -> Vec<(TouchPhase, f32, f32)> {
	let release = statuses
		.iter()
		.position(|s| {
			!matches!(
				s,
				PanStatus::Building | PanStatus::Running | PanStatus::Inertia
			)
		})
		.unwrap_or(statuses.len());
	let (opening, closing) = statuses.split_at(release);
	let mut events: Vec<_> = phases(feed, opening.iter().copied()).collect();
	if let Some((x, y)) = transform
		&& let Some((dx, dy)) = feed.transform(x / scale, y / scale)
	{
		carry.0 += dx;
		carry.1 += dy;
	}
	let quantum = 1.0 / scale;
	if carry.0.abs() >= quantum || carry.1.abs() >= quantum {
		log::debug!("pan delta ({:.1},{:.1})", carry.0, carry.1);
		events.push((TouchPhase::Moved, carry.0, carry.1));
		*carry = (0.0, 0.0);
	}
	if !closing.is_empty() && *carry != (0.0, 0.0) {
		log::debug!("pan delta ({:.1},{:.1})", carry.0, carry.1);
		events.push((TouchPhase::Moved, carry.0, carry.1));
		*carry = (0.0, 0.0);
	}
	events.extend(phases(feed, closing.iter().copied()));
	events
}

/// The phases of a status run, in order.
fn phases(
	feed: &mut PanFeed,
	statuses: impl Iterator<Item = PanStatus>,
) -> impl Iterator<Item = (TouchPhase, f32, f32)> {
	statuses
		.filter_map(|s| feed.status(s).map(touch))
		.map(|phase| (phase, 0.0, 0.0))
}

/// Ends the gesture a held stream was carrying, silencing it: a
/// pointer-driven interaction owns the input, the gesture in flight speaks
/// its `Cancelled` once, and its deltas drop — so nothing stale resumes
/// panning after the owner lets go.
fn hold(feed: &mut PanFeed) -> Vec<(TouchPhase, f32, f32)> {
	feed.abandon()
		.map(|phase| vec![(touch(phase), 0.0, 0.0)])
		.unwrap_or_default()
}

/// The pan lifecycle in the seam's terms; the two spell the same three
/// moments.
fn touch(phase: PanPhase) -> TouchPhase {
	match phase {
		PanPhase::Started => TouchPhase::Started,
		PanPhase::Ended => TouchPhase::Ended,
		PanPhase::Cancelled => TouchPhase::Cancelled,
	}
}

/// The viewport reports absolute magnification. The viewer consumes ratios.
#[derive(Default)]
pub(super) struct Pinch {
	previous: Option<f32>,
}

impl Pinch {
	pub(super) fn update(
		&mut self,
		batch: Batch,
		held: bool,
	) -> Option<WindowEvent> {
		if held {
			self.previous = None;
			return None;
		}
		// Only the last content transform survives a pump. Keep its
		// baseline through a release, but discard it on cancellation.
		let mut baseline = self.previous;
		for status in batch.statuses {
			match status {
				Status::Building | Status::Running => {
					baseline = Some(*self.previous.get_or_insert(1.));
				}
				Status::Ready => self.previous = None,
				Status::Disabled => {
					self.previous = None;
					baseline = None;
				}
				Status::Inertia => {}
			}
		}
		let previous = baseline?;
		let zoom = batch.transform?.zoom;
		if !zoom.is_finite() || zoom <= 0. || zoom == previous {
			return None;
		}
		let phase = if self.previous.is_some() {
			self.previous = Some(zoom);
			TouchPhase::Moved
		} else {
			TouchPhase::Ended
		};
		Some(WindowEvent::PinchGesture {
			device_id: Default::default(),
			delta: f64::from(zoom) / f64::from(previous) - 1.,
			phase,
		})
	}
}

pub(super) struct DirectManipulation {
	native: markview_platform::dm::DirectManipulation,
	mode: Mode,
	pinch: Pinch,
	feed: PanFeed,
	carry: (f32, f32),
}
impl DirectManipulation {
	pub fn new(window: &dyn winit::window::Window) -> Option<Self> {
		Some(Self {
			native: markview_platform::dm::DirectManipulation::new(window)?,
			mode: Mode::Pan,
			pinch: Pinch::default(),
			feed: PanFeed::default(),
			carry: (0.0, 0.0),
		})
	}
	pub fn take_offered_pointers() -> Vec<u32> {
		markview_platform::dm::DirectManipulation::take_offered_pointers()
	}
	pub fn prepare(&mut self, mode: Mode, pointers: Vec<u32>) -> bool {
		if self.mode != mode {
			self.abandon();
			if !self.native.set_mode(mode) {
				return false;
			}
			self.mode = mode;
		}
		for pointer in pointers {
			self.native.contact(pointer);
		}
		true
	}

	pub fn pump_zoom(&mut self, held: bool) -> Option<WindowEvent> {
		self.pinch.update(self.native.pump(), held)
	}

	pub fn resize(&mut self, width: u32, height: u32, scale: f32) {
		self.native.resize(width, height, scale);
	}
	pub fn abandon(&mut self) {
		let _ = self.feed.abandon();
		self.carry = (0.0, 0.0);
		self.pinch = Pinch::default();
		self.native.abandon();
	}
	pub fn deadline(
		&self,
		now: std::time::Instant,
	) -> Option<std::time::Instant> {
		self.native.deadline(now)
	}
	pub fn pump_pan(&mut self, held: bool) -> Vec<(TouchPhase, f32, f32)> {
		let batch = self.native.pump();
		if held {
			self.carry = (0.0, 0.0);
			return hold(&mut self.feed);
		}
		let statuses: Vec<_> = batch
			.statuses
			.into_iter()
			.map(|s| match s {
				Status::Building => PanStatus::Building,
				Status::Running => PanStatus::Running,
				Status::Inertia => PanStatus::Inertia,
				Status::Ready => PanStatus::Ready,
				Status::Disabled => PanStatus::Disabled,
			})
			.collect();
		if statuses.is_empty() && batch.transform.is_none() {
			return Vec::new();
		}
		fold(
			&mut self.feed,
			statuses,
			batch.transform.map(|t| t.translation),
			batch.scale,
			&mut self.carry,
		)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn zoom_batch(statuses: &[Status], zoom: f32) -> Batch {
		Batch {
			statuses: statuses.to_vec(),
			transform: Some(markview_platform::dm::Transform {
				zoom,
				translation: (120., -40.),
			}),
			scale: 2.,
		}
	}

	#[test]
	fn pinch_ignores_invalid_samples_and_stale_transforms() {
		use Status::*;
		let mut pinch = Pinch::default();
		for (end, held) in [
			(vec![Ready], false),
			(vec![Disabled], false),
			(vec![], true),
		] {
			assert!(
				pinch
					.update(zoom_batch(&[Building, Running], 2.), false)
					.is_some()
			);
			for zoom in [0., -1., f32::NAN, f32::INFINITY, 2.] {
				assert!(pinch.update(zoom_batch(&[], zoom), false).is_none());
			}
			let zoom = if end == [Ready] { 2. } else { 3. };
			assert!(pinch.update(zoom_batch(&end, zoom), held).is_none());
			assert!(pinch.update(zoom_batch(&[], 1.), false).is_none());
		}
	}

	proptest::proptest! {
		#[test]
		fn pinch_deltas_compose_to_absolute_zoom(
			scales in proptest::collection::vec(0.125f32..=8., 1..32),
		) {
			let mut pinch = Pinch::default();
			let mut product = 1.;
			let mut statuses = vec![Status::Ready, Status::Running];
			for (i, &zoom) in scales.iter().enumerate() {
				if i + 1 == scales.len() {
					statuses.push(Status::Ready);
				}
				if let Some(WindowEvent::PinchGesture { delta, .. }) =
					pinch.update(zoom_batch(&statuses, zoom), false)
				{
					product *= 1. + delta;
				}
				proptest::prop_assert!((product - f64::from(zoom)).abs() < 1e-10);
				statuses.clear();
			}
			proptest::prop_assert!(pinch.previous.is_none());
		}
	}

	fn moved(events: &[(TouchPhase, f32, f32)]) -> Vec<(f32, f32)> {
		events
			.iter()
			.filter(|(phase, _, _)| matches!(phase, TouchPhase::Moved))
			.map(|(_, dx, dy)| (*dx, *dy))
			.collect()
	}

	#[test]
	fn a_batch_that_opens_the_gesture_pans_by_the_travel_it_carries() {
		let mut feed = PanFeed::default();
		let mut carry = (0.0, 0.0);
		let statuses = vec![PanStatus::Running];
		// Physical pixels on a 2× display: the contact's first pump may
		// already name travel, and the content rested at its origin, so it
		// pans in full.
		let events =
			fold(&mut feed, statuses, Some((200.0, -60.0)), 2.0, &mut carry);
		assert_eq!(
			events,
			vec![
				(TouchPhase::Started, 0.0, 0.0),
				(TouchPhase::Moved, 100.0, -30.0),
			]
		);
		// The origin's own report carries no travel.
		let events =
			fold(&mut feed, vec![], Some((200.0, -60.0)), 2.0, &mut carry);
		assert!(events.is_empty());
	}

	#[test]
	fn sub_pixel_travel_waits_to_add_up_to_one_shown_pixel() {
		let mut feed = PanFeed::default();
		let mut carry = (0.0, 0.0);
		let statuses = vec![PanStatus::Running];
		// On a 2× display one physical pixel is half a logical one, so a
		// tail decaying through fifth-of-a-pixel deltas lights nothing yet.
		let events =
			fold(&mut feed, statuses, Some((0.4, 0.0)), 2.0, &mut carry);
		assert_eq!(events, vec![(TouchPhase::Started, 0.0, 0.0)]);
		// The tail's residue adds up to a whole pixel and pans in one piece.
		let events = fold(&mut feed, vec![], Some((1.2, 0.0)), 2.0, &mut carry);
		assert_eq!(moved(&events), vec![(0.6, 0.0)]);
		assert_eq!(carry, (0.0, 0.0));
	}

	#[test]
	fn a_release_flushes_the_travel_a_quiet_tail_left_behind() {
		let mut feed = PanFeed::default();
		let mut carry = (0.0, 0.0);
		let statuses = vec![PanStatus::Running];
		fold(&mut feed, statuses, Some((0.4, 0.0)), 2.0, &mut carry);
		// The viewport settles and releases while the residue is still
		// finer than a pixel: the page takes it before the release, so it
		// lands exactly where the viewport did.
		let events =
			fold(&mut feed, vec![PanStatus::Ready], None, 2.0, &mut carry);
		assert_eq!(moved(&events), vec![(0.2, 0.0)]);
		assert_eq!(events.last(), Some(&(TouchPhase::Ended, 0.0, 0.0)));
		assert_eq!(carry, (0.0, 0.0));
	}

	#[test]
	fn the_last_transform_of_a_closing_gesture_precedes_its_release() {
		let mut feed = PanFeed::default();
		let mut carry = (0.0, 0.0);
		let statuses = vec![PanStatus::Running];
		fold(&mut feed, statuses, Some((200.0, -60.0)), 2.0, &mut carry);
		// The lift and the final motion land in one pump.
		let statuses = vec![PanStatus::Ready];
		let events =
			fold(&mut feed, statuses, Some((240.0, -80.0)), 2.0, &mut carry);
		assert_eq!(moved(&events), vec![(20.0, -10.0)]);
		assert_eq!(
			events.last(),
			Some(&(TouchPhase::Ended, 0.0, 0.0)),
			"the release closes the gesture, after its last delta"
		);
	}

	#[test]
	fn the_inertia_tail_keeps_arriving_as_plain_deltas() {
		let mut feed = PanFeed::default();
		let mut carry = (0.0, 0.0);
		let statuses = vec![PanStatus::Running, PanStatus::Inertia];
		fold(&mut feed, statuses, Some((0.0, 0.0)), 1.0, &mut carry);
		let events =
			fold(&mut feed, vec![], Some((30.0, 0.0)), 1.0, &mut carry);
		assert_eq!(moved(&events), vec![(30.0, 0.0)]);
	}

	#[test]
	fn a_reset_transform_between_gestures_moves_nothing() {
		let mut feed = PanFeed::default();
		let mut carry = (0.0, 0.0);
		let statuses = vec![PanStatus::Running];
		fold(&mut feed, statuses, Some((300.0, 0.0)), 1.0, &mut carry);
		let statuses = vec![PanStatus::Ready];
		fold(&mut feed, statuses, Some((300.0, 0.0)), 1.0, &mut carry);
		// The viewport resets its transform to the origin while idle; the
		// next gesture's first transform still only names its origin.
		let statuses = vec![PanStatus::Building];
		let events =
			fold(&mut feed, statuses, Some((0.0, 0.0)), 1.0, &mut carry);
		assert_eq!(events, vec![(TouchPhase::Started, 0.0, 0.0)]);
		let events =
			fold(&mut feed, vec![], Some((25.0, 10.0)), 1.0, &mut carry);
		assert_eq!(moved(&events), vec![(25.0, 10.0)]);
	}

	#[test]
	fn a_held_stream_is_silenced_and_cannot_resume_after_the_owner_lets_go() {
		let mut feed = PanFeed::default();
		let mut carry = (0.0, 0.0);
		let statuses = vec![PanStatus::Running];
		fold(&mut feed, statuses, Some((0.0, 0.0)), 1.0, &mut carry);
		let events =
			fold(&mut feed, vec![], Some((30.0, 0.0)), 1.0, &mut carry);
		assert_eq!(moved(&events), vec![(30.0, 0.0)]);
		// A pointer drag takes the input: the gesture in flight ends once,
		// and the delta the batch carried drops with it.
		let events = hold(&mut feed);
		assert_eq!(events, vec![(TouchPhase::Cancelled, 0.0, 0.0)]);
		// The stale stream keeps arriving while the drag owns the input,
		// and pans nothing.
		let events = hold(&mut feed);
		assert!(events.is_empty());
		// The owner lets go; the stream is still stale and pans nothing.
		let events =
			fold(&mut feed, vec![], Some((50.0, 0.0)), 1.0, &mut carry);
		assert!(events.is_empty(), "a stale stream must not resume panning");
		// A fresh gesture after the drag pans again.
		let statuses = vec![PanStatus::Building];
		let events =
			fold(&mut feed, statuses, Some((0.0, 0.0)), 1.0, &mut carry);
		assert_eq!(events, vec![(TouchPhase::Started, 0.0, 0.0)]);
		let events =
			fold(&mut feed, vec![], Some((12.0, 0.0)), 1.0, &mut carry);
		assert_eq!(moved(&events), vec![(12.0, 0.0)]);
	}

	#[test]
	fn a_disabled_viewport_cancels_what_it_was_panning() {
		let mut feed = PanFeed::default();
		let mut carry = (0.0, 0.0);
		let statuses = vec![PanStatus::Running];
		fold(&mut feed, statuses, Some((0.0, 0.0)), 1.0, &mut carry);
		let statuses = vec![PanStatus::Disabled];
		let events =
			fold(&mut feed, statuses, Some((10.0, 0.0)), 1.0, &mut carry);
		// The teardown still delivers the contact's last motion, then cancels.
		assert_eq!(
			events,
			vec![
				(TouchPhase::Moved, 10.0, 0.0),
				(TouchPhase::Cancelled, 0.0, 0.0)
			]
		);
	}
}
