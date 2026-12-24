//! Keyboard routing. Pick a boundary once, even if a handler moves focus.
//! IME events still go directly to the synchronized text field.

use super::{
	App, ChromeCommand, Command, DocumentCommand, ElementState, Key, Loop,
	NamedKey, SettingsCommand, ViewerMessage,
};
use crate::state::{ExportCommand, Selection};
use markview_platform::event::KeyEvent;

#[cfg(test)]
mod proptests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
	Viewer,
	Confirmation,
	QuickOpen,
	Panel,
	Workspace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reply {
	Handled,
	Blocked,
	Ignored,
}

/// Unmodified keys travel from the local controls to their enclosing page.
/// Only the workspace can fall through to a window default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
	Dropdown,
	Folder,
	Controls,
	Reader,
}

impl Scope {
	fn navigate(self, offer: impl FnMut(Target) -> bool) -> Reply {
		use Target::*;
		let path: &[Target] = match self {
			Self::Viewer | Self::QuickOpen => &[],
			Self::Confirmation => &[Controls],
			Self::Panel => &[Dropdown, Folder, Controls],
			Self::Workspace => &[Folder, Controls, Reader],
		};
		if path.iter().copied().any(offer) {
			Reply::Handled
		} else if self == Self::Workspace {
			Reply::Ignored
		} else {
			Reply::Blocked
		}
	}
}

impl<P: crate::app::SendEvent> App<P> {
	fn key_scope(&self) -> Scope {
		let overlays = &self.interaction.overlays;
		if overlays.viewer_open() {
			Scope::Viewer
		} else if overlays.modal_open() {
			Scope::Confirmation
		} else if overlays.quick_open.open() {
			Scope::QuickOpen
		} else if self.interaction.panel_open() {
			Scope::Panel
		} else {
			Scope::Workspace
		}
	}

	pub(super) fn route_keyboard(
		&mut self,
		event_loop: &impl Loop,
		event: &KeyEvent,
	) {
		let key = &event.logical_key;
		if event.state != ElementState::Pressed {
			if !self.interaction.overlays.viewer_open() {
				self.sync_input();
			}
			return;
		}
		if self.before_window_key(key) || self.tooltip_key(key, event.state) {
			return;
		}
		self.dispatch_key(event_loop, key, event.text.as_deref(), event.repeat);
	}

	pub(in crate::app) fn dispatch_key(
		&mut self,
		event_loop: &impl Loop,
		key: &Key,
		text: Option<&str>,
		repeat: bool,
	) {
		let scope = self.key_scope();
		if self.reserved_key(scope, key) {
			return;
		}
		self.sync_input();
		if self.field_key(key, text) {
			return;
		}

		if self.preview_key(key) {
			return;
		}
		self.cancel_gestures();
		self.interaction.widgets.focus_visible = true;
		let modifiers = self.interaction.pointer.modifiers();
		if modifiers.control_key() || modifiers.meta_key() {
			if scope == Scope::Confirmation {
				return;
			}
			if self.tab_cycle_chord(key) {
				if scope == Scope::Workspace {
					self.cycle_tab(modifiers.shift_key());
				}
				return;
			}
			self.shortcut(event_loop, scope, key, repeat);
		} else if self.navigation_key(scope, key) == Reply::Ignored
			&& *key == Key::Character("q".into())
		{
			event_loop.exit();
		}
	}

	/// These bindings intentionally precede editing, even inside a field.
	fn reserved_key(&mut self, scope: Scope, key: &Key) -> bool {
		match scope {
			Scope::Viewer => {
				self.refresh_viewer();
				self.viewer_key(key);
				true
			}
			Scope::Confirmation => false,
			Scope::QuickOpen => {
				self.quick_open_shortcut(key) || self.quick_open_key(key)
			}
			Scope::Panel | Scope::Workspace => {
				self.quick_open_shortcut(key) || self.search_window_key(key)
			}
		}
	}

	fn before_window_key(&mut self, key: &Key) -> bool {
		if markview_platform::touch_layout()
			&& *key == Key::Named(NamedKey::BrowserBack)
		{
			self.android_back();
			return true;
		}
		self.dismiss_preview_on_escape(key)
	}

	fn search_window_key(&mut self, key: &Key) -> bool {
		let primary = if markview_platform::command_key() {
			self.interaction.pointer.modifiers().meta_key()
		} else {
			self.interaction.pointer.modifiers().control_key()
				&& !self.interaction.pointer.modifiers().alt_key()
		};
		if primary
			&& matches!(key, Key::Character(c) if c.eq_ignore_ascii_case("f"))
		{
			self.open_search();
			return true;
		}
		if self.readers.session.search.open
			&& !self.readers.session.search.input.is_composing()
		{
			if *key == Key::Named(NamedKey::F3) {
				self.navigate_search(
					self.interaction.pointer.modifiers().shift_key(),
				);
				return true;
			}
			if *key == Key::Named(NamedKey::Escape) {
				self.close_search();
				return true;
			}
		}
		false
	}

	fn shortcut(
		&mut self,
		event_loop: &impl Loop,
		scope: Scope,
		key: &Key,
		repeat: bool,
	) {
		let Key::Character(c) = key else {
			return;
		};
		let binding = c.to_lowercase();
		if scope == Scope::Workspace && self.workspace_shortcut(&binding) {
			return;
		}
		self.window_shortcut(event_loop, &binding, repeat);
	}

	fn window_shortcut(
		&mut self,
		event_loop: &impl Loop,
		binding: &str,
		repeat: bool,
	) {
		let modifiers = self.interaction.pointer.modifiers();
		match binding {
			"n" if markview_platform::desktop_cli()
				&& !repeat
				&& !modifiers.alt_key()
				&& !modifiers.shift_key() =>
			{
				if let Err(error) = event_loop.new_window() {
					self.notify(&error.to_string(), true, 4);
				}
			}
			"," => self.action(Command::Chrome(ChromeCommand::Settings)),
			"t" => self.action(Command::Document(DocumentCommand::NewPage)),
			"e" => self.action(Command::Export(ExportCommand::Export)),
			"q" => event_loop.exit(),
			_ => self.reading_shortcut(binding),
		}
	}

	fn reading_shortcut(&mut self, binding: &str) {
		let change = match binding {
			"-" => SettingsCommand::Smaller,
			"+" | "=" => SettingsCommand::Larger,
			"[" => SettingsCommand::Narrower,
			"]" => SettingsCommand::Wider,
			"l" => SettingsCommand::Align,
			"h" => SettingsCommand::Hyphens,
			_ => return,
		};
		self.action(Command::Settings(change));
	}

	fn workspace_shortcut(&mut self, binding: &str) -> bool {
		let modifiers = self.interaction.pointer.modifiers();
		match binding {
			"a" => self.select_document(),
			"c" => self.copy_selection(),
			"v" => self.paste_markdown(),
			"w" => self.action(Command::Chrome(ChromeCommand::CloseTab(
				self.readers.active(),
			))),
			"b" => self.action(Command::Document(DocumentCommand::Outline)),
			"o" if modifiers.shift_key()
				&& !markview_platform::unified_open() =>
			{
				self.action(Command::Chrome(ChromeCommand::OpenFolder))
			}
			"o" if !modifiers.shift_key() => {
				self.action(Command::Document(DocumentCommand::Open))
			}
			"r" if markview_platform::folder_reveal()
				&& modifiers.alt_key()
				&& !modifiers.shift_key() =>
			{
				self.action(Command::Chrome(ChromeCommand::RevealFolder))
			}
			_ => return false,
		}
		true
	}

	fn select_document(&mut self) {
		let session = &mut self.readers.session;
		if session.layout_pending {
			self.interaction.clear_selection();
			session.select_all_pending = true;
		} else {
			self.interaction.selection = session
				.display
				.snapshot
				.select_all(session.accepted_revision);
		}
		self.redraw();
	}

	fn viewer_key(&mut self, key: &Key) {
		if *key == Key::Named(NamedKey::Escape) {
			self.interaction.overlays.viewer.send(ViewerMessage::Close);
		}
		self.refresh_hover();
		self.redraw();
	}

	/// Android back and synthetic key presses enter at the navigation layer.
	pub(in crate::app) fn key_pressed(&mut self, key: &Key) -> bool {
		let scope = self.key_scope();
		match scope {
			Scope::Viewer => {
				self.viewer_key(key);
				true
			}
			Scope::QuickOpen => {
				self.quick_open_key(key);
				true
			}
			_ => self.navigation_key(scope, key) != Reply::Ignored,
		}
	}

	fn navigation_key(&mut self, scope: Scope, key: &Key) -> Reply {
		scope.navigate(|target| match target {
			Target::Dropdown => {
				if !self.dropdown_key(key) {
					return false;
				}
				self.redraw();
				true
			}
			Target::Folder => {
				(scope == Scope::Workspace || self.phone_folder_open())
					&& self.folder_key(key)
			}
			Target::Controls => self.widget_key(key),
			Target::Reader => self.reader_key(key),
		})
	}

	fn widget_key(&mut self, key: &Key) -> bool {
		match key {
			Key::Named(NamedKey::Tab) => {
				self.navigate_focus();
			}
			Key::Named(NamedKey::Enter) => {
				let buttons = self.buttons();
				if let Some(action) = self.interaction.enter_action_pinned(
					buttons
						.iter()
						.filter(|b| b.enabled)
						.map(|b| (b.id, b.action)),
					self.outline_pinned_docked(),
				) {
					self.action(action);
				}
			}
			Key::Named(NamedKey::Escape) => {
				self.escape_key();
			}
			_ => return false,
		}
		true
	}

	fn reader_key(&mut self, key: &Key) -> bool {
		match key {
			Key::Character(c)
				if c == "/"
					&& !self.interaction.pointer.modifiers().control_key()
					&& !self.interaction.pointer.modifiers().meta_key()
					&& !self.interaction.pointer.modifiers().alt_key() =>
			{
				self.open_new_search();
			}
			Key::Named(NamedKey::ArrowDown)
				if self
					.interaction
					.outline_owns_keyboard(self.outline_pinned_docked()) =>
			{
				self.move_outline(1)
			}
			Key::Named(NamedKey::ArrowUp)
				if self
					.interaction
					.outline_owns_keyboard(self.outline_pinned_docked()) =>
			{
				self.move_outline(-1)
			}
			_ => return self.document_key(key),
		}
		true
	}
}
