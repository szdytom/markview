//! Check the native boundary before the reader applies its per-axis speed.
#![cfg(windows)]
#![allow(unsafe_code, deprecated)]

mod support;

use std::time::Duration;
use windows_sys::Win32::UI::WindowsAndMessaging::{
	PostMessageW, WM_MOUSEHWHEEL, WM_MOUSEWHEEL,
};
use winit::{
	application::ApplicationHandler,
	event::{MouseScrollDelta, WindowEvent},
	event_loop::{
		ActiveEventLoop, EventLoop, pump_events::EventLoopExtPumpEvents,
	},
	platform::windows::EventLoopBuilderExtWindows,
	raw_window_handle::{HasWindowHandle, RawWindowHandle},
	window::WindowId,
};

#[derive(Default)]
struct Wheels(Vec<MouseScrollDelta>);

impl ApplicationHandler for Wheels {
	fn can_create_surfaces(&mut self, _: &dyn ActiveEventLoop) {}

	fn window_event(
		&mut self,
		_: &dyn ActiveEventLoop,
		_: WindowId,
		event: WindowEvent,
	) {
		if let WindowEvent::MouseWheel { delta, .. } = event {
			self.0.push(delta);
		}
	}
}

#[test]
fn windows_delivers_unscaled_notches_on_both_axes() {
	let mut event_loop =
		EventLoop::builder().with_any_thread(true).build().unwrap();
	let attributes =
		markview_platform::window_attributes(Default::default(), false);
	let window = support::create_window(&mut event_loop, attributes);
	let RawWindowHandle::Win32(handle) =
		window.window_handle().unwrap().as_raw()
	else {
		unreachable!();
	};
	for (message, units) in [
		(WM_MOUSEWHEEL, 120),
		(WM_MOUSEWHEEL, 40),
		(WM_MOUSEHWHEEL, 60),
	] {
		// SAFETY: `window` keeps the handle live and wheel messages contain only values.
		let posted = unsafe {
			PostMessageW(handle.hwnd.get() as _, message, units << 16, 0)
		};
		assert_ne!(posted, 0);
	}
	let mut wheels = Wheels::default();
	event_loop.pump_app_events(Some(Duration::ZERO), &mut wheels);
	use MouseScrollDelta::LineDelta;
	assert_eq!(
		wheels.0,
		[
			LineDelta(0.0, 1.0),
			LineDelta(0.0, 1.0 / 3.0),
			LineDelta(-0.5, 0.0)
		]
	);
}
