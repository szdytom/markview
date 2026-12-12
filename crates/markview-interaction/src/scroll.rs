//! Time-driven scrolling shared by the document and the chrome; the host
//! supplies an extent and a clock.
use std::time::Duration;
use web_time::Instant;

pub const SCROLL_MIN: Duration = Duration::from_millis(120);
pub const SCROLL_MAX: Duration = Duration::from_millis(400);
const SCROLL_FULL: f32 = 2400.0;
/// How often a running animation asks the event loop for a frame.
const SCROLL_FRAME: Duration = Duration::from_millis(8);
/// Natural frequency of a critically damped wheel spring, in radians/second.
/// Close to Firefox's regular MSD spring frequency, `sqrt(1000)`.
/// See <https://searchfox.org/mozilla-central/source/layout/generic/ScrollAnimationMSDPhysics.cpp>.
const WHEEL_FREQUENCY: f64 = 32.0;

/// Windows can batch fractional wheel input. Smooth nearby updates over about four
/// 60 Hz frames, without predicting travel beyond the reported distance.
const PACKET_TIME: f64 = 0.064;
/// Maximum logical pixels per second for a large batch.
const PACKET_SPEED: f64 = 8000.0;
/// Whole notches can be rounded packets even after the page has settled.
const STREAM_WINDOW: Duration = Duration::from_millis(500);

/// Ease-out cubic: fast away from the start and settling into the target.
/// Both ends are exact and the curve is strictly increasing between them.
pub fn ease_out_cubic(t: f32) -> f32 {
	let remaining = 1.0 - t.clamp(0.0, 1.0);
	1.0 - remaining * remaining * remaining
}

/// How one wheel event should move the offset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WheelMode {
	/// A whole-detent step, eased to its destination.
	#[default]
	Detent,
	/// A high-resolution wheel update, possibly batched by the OS.
	Packet,
	/// Input that already carries the whole motion, such as a native stream or
	/// a pointer pan. It is applied without easing or a coast.
	Direct,
}

#[derive(Clone, Copy, Debug)]
enum Curve {
	Navigation,
	Detent { velocity: f64 },
	Packet,
}

/// A time-driven scroll from one offset to another.
///
/// Navigation uses a distance-scaled cubic, detents use a critically damped
/// spring and high-resolution packets use a short, speed-limited ease-out.
#[derive(Clone, Copy, Debug)]
pub struct ScrollAnimation {
	from: f32,
	to: f32,
	started: Instant,
	pub duration: Duration,
	curve: Curve,
}

impl ScrollAnimation {
	/// Starts a move to `to`, scaling the duration from `from`.
	pub fn new(from: f32, to: f32, now: Instant) -> Self {
		let ratio = ((to - from).abs() / SCROLL_FULL).clamp(0.0, 1.0);
		// Integer nanoseconds keep both bounds exact at the ends.
		let span = (SCROLL_MAX - SCROLL_MIN).as_nanos() as f64;
		let nanos = SCROLL_MIN.as_nanos() as f64 + span * f64::from(ratio);
		Self {
			from,
			to,
			started: now,
			duration: Duration::from_nanos(nanos as u64),
			curve: Curve::Navigation,
		}
	}
	fn wheel(from: f32, to: f32, velocity: f64, now: Instant) -> Self {
		let distance = f64::from(to) - f64::from(from);
		let limit = WHEEL_FREQUENCY * distance.abs();
		// Bound the carried velocity to keep the spring from overshooting.
		let velocity = velocity.clamp(-limit, limit);
		// `(1 + u) exp(-u) <= 2 exp(-u / 2)` bounds both residuals.
		let duration = (2.0 * (1.0 + WHEEL_FREQUENCY) * distance.abs() / 0.01)
			.max(1.0)
			.ln()
			* 2.0
			/ WHEEL_FREQUENCY;
		Self {
			from,
			to,
			started: now,
			duration: Duration::from_secs_f64(duration),
			curve: Curve::Detent { velocity },
		}
	}
	/// Large batches run at the speed limit before easing to a stop. A
	/// quadratic ease-out starts at twice its average speed.
	fn packet(from: f32, to: f32, now: Instant) -> Self {
		let distance = (f64::from(to) - f64::from(from)).abs();
		let cruise = (distance / PACKET_SPEED - PACKET_TIME / 2.0).max(0.0);
		Self {
			from,
			to,
			started: now,
			duration: Duration::from_secs_f64(cruise + PACKET_TIME),
			curve: Curve::Packet,
		}
	}

	fn packet_at(&self, now: Instant) -> (f64, f64) {
		let elapsed = now.saturating_duration_since(self.started).as_secs_f64();
		let remaining = (self.duration.as_secs_f64() - elapsed).max(0.0);
		let distance = f64::from(self.to) - f64::from(self.from);
		let speed =
			(2.0 * distance / PACKET_TIME).clamp(-PACKET_SPEED, PACKET_SPEED);
		if remaining > PACKET_TIME {
			return (f64::from(self.from) + speed * elapsed, speed);
		}
		let velocity = speed * remaining / PACKET_TIME;
		(f64::from(self.to) - velocity * remaining / 2.0, velocity)
	}

	/// Closed-form spring solution, independent of the render cadence.
	fn spring_at(&self, now: Instant, velocity: f64) -> (f64, f64) {
		let elapsed = now.saturating_duration_since(self.started).as_secs_f64();
		let displacement = f64::from(self.from) - f64::from(self.to);
		let coefficient = velocity + WHEEL_FREQUENCY * displacement;
		let decay = (-WHEEL_FREQUENCY * elapsed).exp();
		(
			(displacement + coefficient * elapsed) * decay,
			(velocity - WHEEL_FREQUENCY * coefficient * elapsed) * decay,
		)
	}
	fn velocity_at(&self, now: Instant) -> f64 {
		if self.finished(now) {
			return 0.0;
		}
		match self.curve {
			Curve::Packet => return self.packet_at(now).1,
			Curve::Detent { velocity } => {
				return self.spring_at(now, velocity).1;
			}
			Curve::Navigation => {}
		}
		let remaining = 1.0
			- now.saturating_duration_since(self.started).as_secs_f64()
				/ self.duration.as_secs_f64();
		3.0 * (f64::from(self.to) - f64::from(self.from))
			* remaining
			* remaining
			/ self.duration.as_secs_f64()
	}

	/// The eased offset at `now`, clamped to the two ends.
	pub fn offset_at(&self, now: Instant) -> f32 {
		if let Curve::Packet = self.curve {
			return self.packet_at(now).0 as f32;
		}
		if let Curve::Detent { velocity } = self.curve {
			return if self.finished(now) {
				self.to
			} else {
				(f64::from(self.to) + self.spring_at(now, velocity).0) as f32
			};
		}
		let elapsed = now.saturating_duration_since(self.started).as_secs_f32();
		let progress = (elapsed / self.duration.as_secs_f32()).clamp(0.0, 1.0);
		self.from + (self.to - self.from) * ease_out_cubic(progress)
	}

	/// Latest time the animation can need a frame; a spring may settle earlier.
	pub fn end(&self) -> Instant {
		self.started + self.duration
	}

	pub fn finished(&self, now: Instant) -> bool {
		now >= self.end()
			|| matches!(self.curve, Curve::Detent { velocity } if {
				let (distance, velocity) = self.spring_at(now, velocity);
				distance.abs() <= 0.01 && velocity.abs() <= 0.1
			})
	}
}

/// ScrollPhysics geometry currently available to a host.
#[derive(Clone, Copy, Debug)]
pub struct ScrollBounds {
	pub max: f32,
	pub complete: bool,
}

impl Default for ScrollBounds {
	fn default() -> Self {
		Self {
			max: 0.0,
			complete: true,
		}
	}
}

/// Low-level scroll physics: offset, extent, deferred destination and animation.
/// Native UI controls use [`crate::ScrollSurface`] to register motion automatically.
///
/// Stores available geometry and retains navigation requests beyond incomplete
/// document bounds. Hosts that use the physics directly advance it explicitly.
#[derive(Clone, Debug, Default)]
pub struct ScrollPhysics {
	/// Absolute requests may exceed incomplete bounds; `offset` clamps them.
	pub offset: f32,
	pub target: Option<f32>,
	pub animation: Option<ScrollAnimation>,
	bounds: ScrollBounds,
	last_packet: Option<Instant>,
}

impl ScrollPhysics {
	pub(crate) fn bounds_max(&self) -> f32 {
		self.bounds.max
	}

	/// Replaces the available geometry, clamping a resting offset to it.
	pub fn fit(&mut self, bounds: ScrollBounds) {
		self.bounds = ScrollBounds {
			max: bounds.max.max(0.0),
			complete: bounds.complete,
		};
		self.resolve();
	}
	/// Replaces the bound of a surface whose whole geometry is known.
	pub fn set_max(&mut self, max: f32) {
		self.fit(ScrollBounds {
			max,
			complete: true,
		});
	}
	/// The offset actually on screen.
	pub fn offset(&self) -> f32 {
		self.offset.clamp(0.0, self.bounds.max)
	}
	/// Whether an animation owns the displayed offset.
	pub fn animating(&self) -> bool {
		self.animation.is_some()
	}
	/// Resolves a deferred destination against the stored extent.
	pub fn resolve(&mut self) {
		if self.animating() {
			return;
		}
		if let Some(target) = self.target
			&& (self.bounds.complete || target <= self.bounds.max)
		{
			self.offset = target.clamp(0.0, self.bounds.max);
			self.target = None;
		}
		if self.bounds.complete {
			self.offset = self.offset.clamp(0.0, self.bounds.max);
		}
	}
	/// Stops motion at the current offset. Cancelling a discrete animation clears
	/// its destination; a resting deferred request survives cancellation.
	pub fn cancel(&mut self) {
		self.last_packet = None;
		if let Some(animation) = self.animation.take()
			&& self.target == Some(animation.to)
		{
			self.target = None;
		}
	}
	pub fn reset(&mut self) {
		self.cancel();
		self.offset = 0.0;
		self.target = None;
	}
	pub fn set(&mut self, offset: f32) {
		self.cancel();
		self.target = Some(offset.max(0.0));
		// Keep the absolute request while `offset` clamps it to each prefix.
		self.offset = offset.max(0.0);
		self.resolve();
	}
	/// Adds to the pending destination, or the resting offset. An unreachable
	/// destination under incomplete bounds stays pending without moving the offset.
	pub fn by(&mut self, delta: f32) {
		self.cancel();
		if delta == 0.0 {
			self.target.get_or_insert(self.offset);
			self.resolve();
			return;
		}
		let base = self.target.filter(|v| v.is_finite()).unwrap_or(self.offset);
		self.target = Some((base + delta).max(0.0));
		self.resolve();
	}
	pub fn animate_to(&mut self, target: f32, now: Instant) {
		self.last_packet = None;
		let target = target.max(0.0);
		if target == self.offset {
			self.animation = None;
			self.target = None;
			return;
		}
		self.target = Some(target);
		self.animation = Some(ScrollAnimation::new(self.offset, target, now));
	}
	pub fn animate_by(&mut self, delta: f32, now: Instant) {
		if delta == 0.0 {
			return;
		}
		if self.last_packet.is_some() {
			self.cancel();
		}
		let base = self.target.filter(|v| v.is_finite()).unwrap_or(self.offset);
		self.animate_to(
			(f64::from(base) + f64::from(delta)).clamp(0.0, f64::from(f32::MAX))
				as f32,
			now,
		);
	}
	/// One wheel event, in the mode the host read from the device.
	pub fn wheel(&mut self, delta: f32, now: Instant, mode: WheelMode) {
		match mode {
			WheelMode::Direct => self.by(delta),
			WheelMode::Detent if !self.wheel_stream_alive(now) => {
				self.wheel_by(delta, now)
			}
			WheelMode::Detent | WheelMode::Packet => {
				self.coast_wheel_by(delta, now)
			}
		}
	}

	pub fn wheel_by(&mut self, delta: f32, now: Instant) {
		if delta == 0.0 {
			return;
		}
		// Sample at input time so events between frames never discard travel.
		self.advance(now);
		let velocity = self.animation.map_or(0.0, |a| a.velocity_at(now));
		let velocity = if velocity * f64::from(delta) < 0.0 {
			0.0
		} else {
			velocity
		};
		self.last_packet = None;
		self.retarget_wheel(delta, |from, to| {
			ScrollAnimation::wheel(from, to, velocity, now)
		});
	}

	/// Reversing packets take over at the displayed position. After a long
	/// frame stall, skip an expired animation instead of replaying it.
	pub fn coast_wheel_by(&mut self, delta: f32, now: Instant) {
		if delta == 0.0 {
			return;
		}
		let stalled = self.last_packet.is_some_and(|at| {
			now.saturating_duration_since(at) > Duration::from_millis(150)
		}) && self.animation.is_some_and(|a| a.finished(now));
		if stalled
			|| (self.target.unwrap_or(self.offset) - self.offset) * delta < 0.0
		{
			self.cancel();
		} else {
			self.advance(now);
		}
		self.last_packet = Some(now);
		self.retarget_wheel(delta, |from, to| {
			ScrollAnimation::packet(from, to, now)
		});
	}

	/// Accumulate only in the direction of travel and never past a known edge.
	fn retarget_wheel(
		&mut self,
		delta: f32,
		animate: impl FnOnce(f32, f32) -> ScrollAnimation,
	) {
		let base = self
			.target
			.filter(|v| v.is_finite() && (*v - self.offset) * delta >= 0.0)
			.unwrap_or(self.offset);
		let max = if self.bounds.complete {
			self.bounds.max
		} else {
			f32::MAX
		};
		let target = (f64::from(base) + f64::from(delta))
			.clamp(0.0, f64::from(max)) as f32;
		if self.animation.is_some() && self.target == Some(target) {
			return;
		}
		self.target = (target != self.offset).then_some(target);
		self.animation = self.target.map(|to| animate(self.offset, to));
	}

	/// Classification survives a short pause without scheduling idle frames.
	pub fn wheel_stream_alive(&self, now: Instant) -> bool {
		self.last_packet.is_some_and(|at| {
			now.saturating_duration_since(at) <= STREAM_WINDOW
		})
	}
	pub fn advance(&mut self, now: Instant) -> bool {
		let Some(animation) = self.animation else {
			return false;
		};
		self.offset = animation.offset_at(now).clamp(0.0, self.bounds.max);
		let at_end = self.bounds.complete
			&& animation.to >= self.bounds.max - 0.5
			&& if matches!(animation.curve, Curve::Navigation) {
				self.offset >= self.bounds.max - 0.5
			} else {
				self.offset >= self.bounds.max
			};
		if !animation.finished(now) && !at_end {
			return true;
		}
		self.animation = None;
		self.resolve();
		false
	}
	pub fn deadline(&self, now: Instant) -> Option<Instant> {
		self.animation
			.map(|animation| (now + SCROLL_FRAME).min(animation.end()))
	}
}

impl From<f32> for ScrollPhysics {
	fn from(offset: f32) -> Self {
		let mut scroll = Self::default();
		scroll.fit(ScrollBounds {
			max: f32::MAX,
			complete: false,
		});
		scroll.offset = offset.max(0.0);
		scroll
	}
}

/// How fast a selection drag scrolls the document when it reaches an edge,
/// in logical pixels per second.
const SELECTION_SCROLL_SPEED: f32 = 875.0;

/// The scroll speed a selection drag asks for, in logical pixels per second.
///
/// A host integrates this over the frame time, so the same drag travels at
/// the same speed on any refresh rate.
pub fn selection_scroll_speed(
	y: f32,
	top: f32,
	bottom: f32,
	offset: f32,
	max: f32,
) -> f32 {
	if y < top + 24.0 && offset > 0.0 {
		-SELECTION_SCROLL_SPEED
	} else if y > bottom - 24.0 && offset < max {
		SELECTION_SCROLL_SPEED
	} else {
		0.0
	}
}

#[cfg(test)]
mod proptests;
