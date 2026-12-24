//! Per-turn eased feedback for the folder sidebar's manual refresh button.
use std::{
	f32::consts::TAU,
	time::{Duration, Instant},
};

const TURN_NS: u128 = Duration::from_millis(600).as_nanos();

#[derive(Default)]
pub(super) struct RefreshSpin(Option<Active>);

struct Active {
	started: Instant,
	request: u64,
	stop_ns: Option<u128>,
}

impl RefreshSpin {
	pub(super) fn animating(&self) -> bool {
		self.0.is_some()
	}

	pub(super) fn start(&mut self, now: Instant, request: u64) {
		self.advance(now);
		let started = self.0.as_ref().map_or(now, |spin| spin.started);
		self.0 = Some(Active {
			started,
			request,
			stop_ns: None,
		});
	}

	pub(super) fn complete(&mut self, request: u64, now: Instant) {
		if let Some(spin) = &mut self.0
			&& spin.request == request
			&& spin.stop_ns.is_none()
		{
			let elapsed =
				now.saturating_duration_since(spin.started).as_nanos();
			spin.stop_ns = Some(elapsed.div_ceil(TURN_NS).max(1) * TURN_NS);
			self.advance(now);
		}
	}

	pub(super) fn clear(&mut self) {
		self.0 = None;
	}

	pub(super) fn advance(&mut self, now: Instant) {
		if let Some(spin) = &self.0
			&& let Some(stop) = spin.stop_ns
			&& now.saturating_duration_since(spin.started).as_nanos() >= stop
		{
			self.clear();
		}
	}

	pub(super) fn angle(&self, now: Instant) -> f32 {
		let Some(spin) = &self.0 else { return 0.0 };
		let elapsed = now.saturating_duration_since(spin.started).as_nanos();
		if spin.stop_ns.is_some_and(|stop| elapsed >= stop) {
			return 0.0;
		}
		let t = (elapsed % TURN_NS) as f32 / TURN_NS as f32;
		TAU * t * t * (3.0 - 2.0 * t)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn ms(start: Instant, millis: u64) -> Instant {
		start + Duration::from_millis(millis)
	}

	#[test]
	fn every_revolution_slows_eases_and_returns_clockwise() {
		let start = Instant::now();
		let mut spin = RefreshSpin::default();
		spin.start(start, 1);
		assert_eq!(spin.angle(start), 0.0);
		let early = spin.angle(ms(start, 150));
		assert!(early > 0.0 && early < std::f32::consts::FRAC_PI_2);
		assert!(
			(spin.angle(ms(start, 300)) - std::f32::consts::PI).abs() < 1e-5
		);
		let late = spin.angle(ms(start, 450));
		assert!(late > std::f32::consts::FRAC_PI_2 && late < TAU);
		let step = |at| {
			(spin.angle(ms(start, at + 50)) - spin.angle(ms(start, at)))
				.rem_euclid(TAU)
		};
		let slow_start = step(0);
		let fast_middle = step(275);
		let slow_end = step(550);
		assert!(slow_start < fast_middle);
		assert!(slow_end < fast_middle);
		assert!((spin.angle(ms(start, 750)) - 0.15625 * TAU).abs() < 1e-4);
		assert!((spin.angle(ms(start, 900)) - 0.5 * TAU).abs() < 1e-4);
	}

	#[test]
	fn a_fast_scan_finishes_at_least_one_revolution() {
		let start = Instant::now();
		let mut spin = RefreshSpin::default();
		spin.start(start, 7);
		spin.complete(7, ms(start, 10));
		assert!(spin.animating());
		assert!((spin.angle(ms(start, 300)) - 0.5 * TAU).abs() < 1e-4);
		spin.advance(ms(start, 599));
		assert!(spin.animating());
		spin.advance(ms(start, 600));
		assert!(!spin.animating());
		assert_eq!(spin.angle(ms(start, 600)), 0.0);
	}

	#[test]
	fn completion_at_start_still_turns_once() {
		let start = Instant::now();
		let mut spin = RefreshSpin::default();
		spin.start(start, 1);
		spin.complete(1, start);
		assert!(spin.animating());
		spin.advance(ms(start, 600));
		assert!(!spin.animating());
	}

	#[test]
	fn a_slow_scan_stops_after_finishing_the_current_turn() {
		let start = Instant::now();
		let mut spin = RefreshSpin::default();
		spin.start(start, 3);
		spin.complete(3, ms(start, 1300));
		assert!(spin.animating());
		assert!((spin.angle(ms(start, 1500)) - 0.5 * TAU).abs() < 1e-4);
		spin.advance(ms(start, 1799));
		assert!(spin.animating());
		spin.advance(ms(start, 1800));
		assert!(!spin.animating());
		assert_eq!(spin.angle(ms(start, 1800)), 0.0);

		let mut boundary = RefreshSpin::default();
		boundary.start(start, 4);
		boundary.complete(4, ms(start, 1200));
		assert!(!boundary.animating());
		assert_eq!(boundary.angle(ms(start, 1200)), 0.0);
	}

	#[test]
	fn repeated_clicks_keep_motion_continuous_and_ignore_the_old_request() {
		let start = Instant::now();
		let mut spin = RefreshSpin::default();
		spin.start(start, 1);
		let before = spin.angle(ms(start, 150));
		spin.start(ms(start, 150), 2);
		assert_eq!(spin.angle(ms(start, 150)), before);
		spin.complete(1, ms(start, 200));
		assert!(spin.animating());
		spin.advance(ms(start, 3000));
		assert!(spin.animating());
		spin.complete(2, ms(start, 3100));
		spin.advance(ms(start, 3599));
		assert!(spin.animating());
		spin.advance(ms(start, 3600));
		assert!(!spin.animating());
	}

	#[test]
	fn unrelated_updates_and_folder_switches_do_not_spin_or_linger() {
		let start = Instant::now();
		let mut idle = RefreshSpin::default();
		idle.complete(1, ms(start, 100));
		assert!(!idle.animating());
		assert_eq!(idle.angle(ms(start, 100)), 0.0);

		let mut spin = RefreshSpin::default();
		spin.start(start, 9);
		spin.complete(8, ms(start, 700));
		assert!(spin.animating());
		spin.clear();
		assert!(!spin.animating());
		assert_eq!(spin.angle(ms(start, 700)), 0.0);
	}
}
