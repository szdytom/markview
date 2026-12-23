//! Per-document state and transient read-only interaction state.
use crate::{document, layout::LayoutOptions};
use markview_layout::text::{TextCounts, TextSelection};
use markview_platform::event::TouchPhase;
use markview_ui_core::Component;
use std::{
	collections::{BTreeMap, HashMap},
	path::PathBuf,
	sync::Arc,
	time::{Duration, Instant},
};

mod command;
mod display;
mod drawer;
mod motion;
mod outline;
mod rows;
pub(crate) use command::*;
pub(crate) use display::{DisplayState, clamp_horizontal_offsets};
pub(crate) use drawer::DrawerAnimation;
pub(crate) use motion::{Animation, Easing, Fade, Tween};
pub(crate) use outline::OutlineTree;
pub(crate) use rows::{Row, RowSlide};

pub(crate) use markview_interaction::{
	Drag, Host, HoveredLink, Modifiers, Point, Selection,
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextField {
	Url,
	Files,
	QuickOpen,
	Search,
	ExportTitle,
}

/// A panel has exactly one page; the outline and confirmation remain independent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PanelPage {
	#[default]
	Closed,
	Tabs,
	Settings(PanelTab),
	Export,
	ExportStyles,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SidebarTab {
	#[default]
	Tabs,
	Folder,
}

impl InteractionState {
	pub(crate) fn panel_open(&self) -> bool {
		self.panel != PanelPage::Closed
	}

	pub(crate) fn styles_open(&self) -> bool {
		self.panel == PanelPage::Settings(PanelTab::Styles)
	}

	pub(crate) fn fonts_open(&self) -> bool {
		self.panel == PanelPage::Settings(PanelTab::Fonts)
	}

	pub(crate) fn export_open(&self) -> bool {
		matches!(self.panel, PanelPage::Export | PanelPage::ExportStyles)
	}

	pub(crate) fn export_styles_open(&self) -> bool {
		self.panel == PanelPage::ExportStyles
	}

	/// Changes pages without losing the parent form's scroll position. The
	/// tab strip's owner retargets its own drawer animation around this call.
	pub(crate) fn show_panel(&mut self, page: PanelPage) {
		self.panel = page;
		self.widgets.focus = None;
		self.widgets.captured = None;
		// Opening a panel cancels the pointer gesture the document had.
		self.pointer.cancel();
		self.panels.set_grab(None);
		// An option list belongs to the page that opened it.
		self.overlays
			.dropdown
			.send(crate::app::dropdown::Message::Close);
	}

	/// Toggles the settings page's visibility. The page model clears its own
	/// offset and preview when the host opens it.
	pub(crate) fn toggle_settings(&mut self) {
		let open = !self.panel_open();
		self.show_panel(if open {
			PanelPage::Settings(PanelTab::Generic)
		} else {
			PanelPage::Closed
		});
		if open {
			self.widgets.focus = Some(
				Command::Chrome(ChromeCommand::SettingsTab(PanelTab::Generic))
					.widget_id(),
			);
		}
	}

	pub(crate) fn toggle_export(&mut self) {
		let open = !self.export_open();
		self.show_panel(if open {
			PanelPage::Export
		} else {
			PanelPage::Closed
		});
		if open {
			self.panels.export_scroll_mut().reset();
			self.widgets.focus =
				Some(Command::Export(ExportCommand::ExportRun).widget_id());
		}
	}

	pub(crate) fn show_styles(&mut self, export: bool) {
		let page = if export {
			if self.export_styles_open() {
				PanelPage::Export
			} else {
				PanelPage::ExportStyles
			}
		} else {
			PanelPage::Settings(PanelTab::Styles)
		};
		self.show_panel(page);
		self.panels.styles_scroll_mut().reset();
	}
}

/// Which page of the settings panel is showing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PanelTab {
	#[default]
	Generic,
	Styles,
	Fonts,
	About,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TabPlacement {
	Foreground,
	Background,
}

/// A control whose options open in a list rather than in place.
///
/// The list is anchored to the control that opens it and floats over the page
/// behind, so the page never reflows for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DropdownId {
	Language,
	WindowBorder,
	/// The Markdown dialect preset (GFM or Obsidian).
	MarkdownFlavor,
	/// The reader's code-block syntax-theme override.
	CodeblockTheme,
	/// One font role's family chooser.
	Font(crate::settings::FontRole),
}

/// A queued anchor, with the revision it was queued on.
#[derive(Clone, Debug)]
pub(crate) struct PendingAnchor {
	pub(crate) target: document::AnchorId,
	/// `None` for a target a tab queued before its document was loaded, which
	/// any layout may serve.
	pub(crate) revision: Option<document::DocumentRevision>,
}

#[derive(Default, Clone)]
pub(crate) struct ReaderSession {
	pub(crate) security: crate::security::Security,
	pub(crate) blocked_images: HashMap<String, crate::security::Resource>,
	pub(crate) search: crate::app::search::SearchState,
	pub(crate) parse_complete: bool,
	pub(crate) export_title: markview_layout::text_input::TextInput,
	pub(crate) counts: TextCounts,
	pub(crate) counts_content_id: Option<u64>,
	pub(crate) display: DisplayState,
	pub(crate) path: Option<PathBuf>,
	/// Metadata sampled before the last content reload, including missing files.
	pub(crate) source_stamp: Option<crate::watch::FileStamp>,
	pub(crate) accepted_revision: u64,
	pub(crate) accepted_content_id: u64,
	pub(crate) version: u64,
	pub(crate) content_version: u64,
	pub(crate) document: Option<Arc<crate::loaded::LoadedDocument>>,
	/// The outline built for `accepted_content_id`, cached so a frame or an
	/// event never walks the document again. It is built on first demand.
	pub(crate) outline: Option<(u64, Arc<[document::OutlineEntry]>)>,
	pub(crate) outline_tree: OutlineTree,
	pub(crate) requested_options: Option<LayoutOptions>,
	/// Reader-chosen `<details>` collapse state, keyed by block id, overriding
	/// what the source declared. It is layout input, and a reload drops it.
	pub(crate) details_open: Arc<BTreeMap<document::BlockId, bool>>,
	pub(crate) scrolling: markview_interaction::ScrollPhysics,
	pub(crate) follow_update: bool,
	pub(crate) layout_pending: bool,
	pub(crate) web_loading: bool,
	pub(crate) load_error: Option<String>,
	/// A document anchor waiting for its target to be laid out.
	pub(crate) pending_anchor: Option<PendingAnchor>,
	/// An activation waiting for the previewed file's full layout.
	pub(crate) pending_preview_action:
		Option<crate::app::preview::PendingAction>,
	pub(crate) saved_reading: Option<crate::app::session::Reading>,
	/// The typed target the reader last jumped to, with the scroll offset it
	/// left, so a footnote's number can return to its reference.
	pub(crate) jump_origin: Option<(document::AnchorId, f32)>,
	pub(crate) select_all_pending: bool,
	pub(crate) displayed_version: u64,
	pub(crate) snapshot_complete: bool,
	/// Remote image sources the loader left unrequested past the cap.
	pub(crate) remote_deferred: usize,
	/// This tab's explicit image-loading choices for this content.
	/// It lives with the session, so it is per tab and per revision.
	pub(crate) image_loading: crate::images::LoadPolicy,
	/// Whether this tab's reader hid the remote-image notice for this content.
	/// It must live with the session too: every freshly opened tab starts at
	/// revision 1, so a shared flag would suppress the notice in new documents.
	pub(crate) remote_notice_dismissed: bool,
}

impl ReaderSession {
	/// The deferred count while the notice strip is worth showing.
	pub(crate) fn remote_notice(&self) -> Option<usize> {
		(self.remote_deferred > 0 && !self.remote_notice_dismissed)
			.then_some(self.remote_deferred)
	}

	/// The scroll offset a footnote's number returns to, when the reader
	/// jumped there from one of its references.
	pub(crate) fn footnote_return(
		&self,
		id: &document::FootnoteId,
	) -> Option<f32> {
		let (target, scroll) = self.jump_origin.as_ref()?;
		matches!(
			target,
			document::AnchorId::FootnoteDefinition(origin) if origin == id
		)
		.then_some(*scroll)
	}

	/// The cached outline. Empty until the drawer first asks for it.
	pub(crate) fn outline_entries(&self) -> &[document::OutlineEntry] {
		self.outline
			.as_ref()
			.map_or(&[], |(_, entries)| entries.as_ref())
	}

	/// Builds the outline once per accepted document, on first demand.
	pub(crate) fn ensure_outline(&mut self) {
		if self
			.outline
			.as_ref()
			.is_some_and(|(id, _)| *id == self.accepted_content_id)
		{
			return;
		}
		let mut entries = Vec::new();
		if let Some(document) = &self.document {
			entries = document.outline();
		}
		self.outline_tree = OutlineTree::default();
		self.outline = Some((self.accepted_content_id, entries.into()));
	}

	/// The anchor an outline entry addresses, as a fragment link would name it.
	pub(crate) fn outline_anchor(&self, index: usize) -> Option<&str> {
		self.outline_entries()
			.get(index)
			.map(|entry| entry.anchor.as_str())
	}

	/// The outline entry whose heading contains the reading position: the last
	/// heading at or above the top of the viewport, or the first heading while
	/// the reader is still above every one of them.
	///
	/// Both the outline and the laid-out heading anchors are in reading order,
	/// so one walk over the snapshot's anchors is enough. A heading this prefix
	/// has not laid out (or one inside a collapsed `<details>`) cannot match a
	/// later anchor, so the pointer may pass it.
	pub(crate) fn current_outline(&self) -> Option<usize> {
		let outline = self.outline_entries();
		if outline.is_empty() {
			return None;
		}
		let mut index = 0;
		let mut current = None;
		'blocks: for block in &self.display.snapshot.blocks {
			for (anchor, y) in block.anchor_positions() {
				// Footnoted anchors are not headings, so treating one as a
				// heading would advance the scan past every later entry.
				let document::AnchorId::Fragment(anchor) = anchor else {
					continue;
				};
				while index < outline.len() && outline[index].anchor != *anchor
				{
					index += 1;
				}
				if index >= outline.len()
					|| block.y + y > self.scrolling.offset + 0.5
				{
					break 'blocks;
				}
				current = Some(index);
				index += 1;
			}
		}
		current.or(Some(0))
	}
}

pub(crate) struct ReaderTab {
	/// Lifetime identity, retained across renames and reordering.
	pub(crate) id: u64,
	pub(crate) path: PathBuf,
	/// A title supplied by a front end, such as web metadata.
	pub(crate) page_title: Option<String>,
	/// Single-clicked file tree previews reuse one of these per window.
	pub(crate) temporary: bool,
	pub(crate) session: ReaderSession,
	pub(crate) preview: Option<crate::app::preview::Page>,
	pub(crate) geometry_bytes: usize,
	pub(crate) last_active: Instant,
}

impl ReaderTab {
	pub(crate) fn new(path: PathBuf) -> Self {
		use std::sync::atomic::{AtomicU64, Ordering};
		static NEXT_ID: AtomicU64 = AtomicU64::new(0);
		Self {
			id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
			path,
			page_title: None,
			temporary: false,
			session: ReaderSession::default(),
			preview: None,
			geometry_bytes: 0,
			last_active: Instant::now(),
		}
	}
}

#[derive(Default)]
pub(crate) struct InteractionState {
	pub(crate) selection_counts: Option<(TextSelection, TextCounts)>,
	pub(crate) panel: PanelPage,
	pub(crate) sidebar_tab: SidebarTab,
	/// The panel shell's shared page offsets and its drags.
	pub(crate) panels: crate::app::panels::Model,
	/// The overlays drawn over the reading surface, each owning its state.
	pub(crate) overlays: crate::app::overlays::Model,
	pub(crate) selection: Option<TextSelection>,
	pub(crate) widgets: markview_ui_core::Interaction,
	/// The pointer's own state: presses, hover, modifiers and the wheel.
	pub(crate) pointer: crate::app::pointer::State,
}

/// Which way a wheel gesture travels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WheelAxis {
	/// Pan the wide block under the pointer sideways.
	Horizontal,
	/// Scroll the document.
	Vertical,
}

/// What to do with one wheel event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum WheelStep {
	/// Nothing to apply yet: either the gesture has not travelled far enough
	/// to have a direction, in which case the motion is held and arrives with
	/// the deciding event, or the event carried no motion at all.
	Pending,
	/// Travel this far on this axis. Both components are reported so that a
	/// horizontal gesture with no block under the pointer can still scroll.
	Travel(WheelAxis, f32, f32),
}

/// How far a gesture travels before its direction is decided.
const WHEEL_DECISION: f32 = 6.0;
/// A pause this long starts a new gesture on platforms that never report one.
const WHEEL_GAP: Duration = Duration::from_millis(150);

/// Decides a wheel gesture's axis once, from its first few moments, and holds
/// it until the gesture ends, and inherits nothing from the one before it.
///
/// Deciding per event instead makes a diagonal gesture stutter: the events that
/// lean sideways pan the block under the pointer, and when no block is there
/// they do nothing at all, so the page stops following the hand. A reported
/// boundary separates gestures where the platform reports one, and the pause
/// between events is the fallback for the platforms that never do.
#[derive(Debug, Default)]
pub(crate) struct WheelGesture {
	axis: Option<WheelAxis>,
	/// Motion held back until the direction is unambiguous.
	held: (f32, f32),
	last: Option<Instant>,
	/// True while the platform's own gesture is in flight. A pause inside one
	/// is a slow moment, not a boundary; where no gesture is reported, the
	/// pause is the only boundary there is.
	reported: bool,
}

impl WheelGesture {
	/// Feeds one wheel delta in logical pixels. `horizontal_only` is the
	/// explicit sideways request of Shift+wheel, which skips the wait.
	pub(crate) fn feed(
		&mut self,
		dx: f32,
		dy: f32,
		now: Instant,
		horizontal_only: bool,
		phase: TouchPhase,
	) -> WheelStep {
		let starts = matches!(phase, TouchPhase::Started);
		let ends = matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled);
		// A reported start, or a pause outside a reported gesture, begins a new
		// gesture. Two gestures can follow each other faster than the pause,
		// and then only the reported boundary tells them apart.
		if starts
			|| (!self.reported
				&& self
					.last
					.is_some_and(|last| now.duration_since(last) > WHEEL_GAP))
		{
			self.axis = None;
			// Motion the finished gesture never travelled to is its own; the
			// next gesture decides what to do from its own first moments.
			self.held = (0.0, 0.0);
		}
		// A start without its end, as when a gesture is cut off by the window
		// losing focus, must not turn every later pause into a slow moment.
		self.reported = (self.reported || starts) && !ends;
		self.last = Some(now);
		if horizontal_only {
			self.axis = Some(WheelAxis::Horizontal);
			self.held = (0.0, 0.0);
		}
		self.held.0 += dx;
		self.held.1 += dy;
		let axis = match self.axis {
			Some(axis) => axis,
			None => {
				if self.held.0.abs().max(self.held.1.abs()) < WHEEL_DECISION {
					if ends {
						self.held = (0.0, 0.0);
					}
					return WheelStep::Pending;
				}
				if self.held.0.abs() > self.held.1.abs() {
					WheelAxis::Horizontal
				} else {
					WheelAxis::Vertical
				}
			}
		};
		let (held_x, held_y) = std::mem::take(&mut self.held);
		// The event that ends a gesture still belongs to it.
		self.axis = (!ends).then_some(axis);
		if held_x == 0.0 && held_y == 0.0 {
			return WheelStep::Pending;
		}
		WheelStep::Travel(axis, held_x, held_y)
	}
}

/// Which scrollbar a press grabbed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScrollbarAxis {
	/// The document's vertical scrollbar.
	Document,
	/// The horizontal scrollbar of one overflowing block.
	Overflow { block: usize, overflow: usize },
	/// The quick-open picker's list scrollbar.
	QuickOpen,
}

/// An in-flight scrollbar drag: the grabbed bar and how far inside its thumb
/// the pointer grabbed it, so the thumb never jumps under the pointer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScrollbarDrag {
	pub(crate) target: ScrollbarAxis,
	pub(crate) grab: f32,
}

impl InteractionState {
	/// Toggles the outline drawer. Opening seeds the keyboard selection from
	/// the heading at the reading position only when nothing is remembered, so
	/// Up/Down and Enter work at once and a closed drawer reopens where it was.
	/// Returns whether the drawer is now open.
	pub(crate) fn toggle_outline(
		&mut self,
		entries: usize,
		current: Option<usize>,
	) -> bool {
		self.overlays
			.outline
			.update(crate::app::outline::Message::Toggle { entries, current });
		let open = self.overlays.outline.open();
		if open {
			self.widgets.focus = None;
		}
		open
	}

	/// Closes the drawer, as Escape and the toolbar toggle do. The drawer
	/// remembers its scroll and selection for the next open.
	pub(crate) fn close_outline(&mut self) {
		self.overlays
			.outline
			.update(crate::app::outline::Message::Close);
	}

	/// Closes the drawer when a press lands outside it, except on its toggle.
	pub(crate) fn close_outline_if_outside(
		&mut self,
		inside: bool,
		on_toggle: bool,
	) -> bool {
		if self.overlays.outline.open() && !inside && !on_toggle {
			self.close_outline();
			true
		} else {
			false
		}
	}

	/// Whether the drawer answers input.
	///
	/// The drawer is an overlay, not a panel, so it stands down while a panel
	/// or a confirmation owns input: both draw over it, and the panel's
	/// scrollbar drag and outside-click dismissal must keep working where they
	/// overlap it.
	pub(crate) fn outline_owns_input(&self) -> bool {
		self.overlays.outline.open()
			&& !self.panel_open()
			&& !self.overlays.modal_open()
	}

	/// Moves the drawer's selection by `delta` entries, clamped to the
	/// outline. Returns whether there is an entry to move to.
	pub(crate) fn move_outline(
		&mut self,
		delta: isize,
		rows: &[usize],
	) -> bool {
		self.overlays
			.outline
			.update(crate::app::outline::Message::Move {
				delta,
				rows: rows.to_vec(),
			});
		let moved = self.overlays.outline.selection().is_some();
		// The visible selection is what Enter activates, so button focus has
		// to follow it; a row clicked before the move must not outrank it.
		self.widgets.focus = self
			.overlays
			.outline
			.selection()
			.map(|row| Command::Document(DocumentCommand::OutlineGoto(row)))
			.map(Command::widget_id);
		moved
	}

	/// Whether keyboard focus visibly rests on an outline control.
	pub(crate) fn outline_has_focus(&self) -> bool {
		let scope = |command: Command| command.widget_id().scope;
		let outline = scope(Command::Document(DocumentCommand::OutlineGoto(0)));
		let toggle =
			scope(Command::Document(DocumentCommand::OutlineToggle(0)));
		self.widgets.focus.is_some_and(|id| {
			id.scope == outline
				|| id.scope == toggle
				|| id.scope
					== scope(Command::Document(
						DocumentCommand::OutlineExpandAll,
					))
				|| id.scope
					== scope(Command::Document(
						DocumentCommand::OutlineCollapseAll,
					))
		})
	}

	/// Whether the arrow keys move the outline selection instead of the document.
	///
	/// A pinned outline stays out of the reading keyboard's way unless its
	/// controls visibly hold focus.
	pub(crate) fn outline_owns_keyboard(&self, pinned: bool) -> bool {
		self.outline_owns_input()
			&& (!pinned
				|| (self.widgets.focus_visible && self.outline_has_focus()))
	}

	/// The command Enter activates: the focused button while it is still on
	/// screen, otherwise the drawer's selected entry. Moving the selection
	/// keeps focus on it, so the focused button and the selection agree. The
	/// drawer only answers while no panel or confirmation owns input, so Enter
	/// never reaches the document behind one.
	#[cfg(test)]
	pub(crate) fn enter_action(
		&self,
		visible: impl Iterator<Item = (markview_ui_core::WidgetId, Command)>,
	) -> Option<Command> {
		self.enter_action_pinned(visible, false)
	}

	pub(crate) fn enter_action_pinned(
		&self,
		mut visible: impl Iterator<Item = (markview_ui_core::WidgetId, Command)>,
		pinned: bool,
	) -> Option<Command> {
		if let Some(focus) = self.widgets.focus
			&& let Some((_, action)) = visible.find(|(id, _)| *id == focus)
		{
			return Some(action);
		}
		(self.outline_owns_keyboard(pinned)
			&& !self.overlays.outline.backlinks())
		.then_some(self.overlays.outline.selection())
		.flatten()
		.map(|row| Command::Document(DocumentCommand::OutlineGoto(row)))
	}

	/// Scrolls the drawer's own list by `delta`, clamped to `max`.
	#[cfg(test)]
	pub(crate) fn scroll_outline(&mut self, delta: f32, max: f32) {
		self.overlays.outline.scroll_by(delta, max);
	}

	/// Advances keyboard focus to the next (or previous) button, wrapping at
	/// the ends. Returns the focused action, or `None` when there is nothing
	/// to focus.
	///
	/// A row the drawer marks as selected is what Enter activates when no
	/// button has focus, so focusing an entry row moves the visible selection
	/// with it; otherwise Tab would leave the marker on another heading.
	pub(crate) fn tab_focus(
		&mut self,
		layout: &markview_ui_core::Layout<Command>,
		backward: bool,
	) -> Option<Command> {
		self.widgets
			.handle(layout, markview_ui_core::Input::Navigate { backward });
		let action = self.widgets.focus.and_then(|id| layout.get(id))?.message;
		if let Command::Document(DocumentCommand::OutlineGoto(row))
		| Command::Document(DocumentCommand::OutlineToggle(row)) = action
		{
			self.overlays.outline.select(Some(row));
		}
		Some(action)
	}
}

/// The shortest and longest a discrete scroll may take, and the distance at
/// which it reaches the longest.
impl ReaderSession {
	pub(crate) fn extends_prefix(
		&self,
		reader: &crate::worker::ReaderSnapshot,
	) -> bool {
		!self.snapshot_complete
			&& self.accepted_content_id
				== reader.document.document().content_key().get()
			&& self.display.snapshot.blocks.len() <= reader.layout.blocks.len()
			&& self
				.display
				.snapshot
				.blocks
				.iter()
				.zip(&reader.layout.blocks)
				.all(|(a, b)| a.y == b.y && Arc::ptr_eq(&a.layout, &b.layout))
	}
	pub(crate) fn can_display(
		&self,
		reader: &crate::worker::ReaderSnapshot,
		viewport: f32,
	) -> bool {
		if self.saved_reading.is_some() && !reader.parse_complete {
			return false;
		}
		self.display.can_display(reader, &self.scrolling, viewport)
	}
	fn scroll_bounds(
		&self,
		viewport: f32,
	) -> markview_interaction::ScrollBounds {
		markview_interaction::ScrollBounds {
			max: if self.layout_pending {
				(self.display.snapshot.height - viewport).max(0.0)
			} else {
				self.display.snapshot.scroll_limit(viewport)
			},
			complete: !self.layout_pending,
		}
	}
	/// Clears the reading position a reader-driven scroll abandons.
	fn clear_reading_position(&mut self) {
		self.saved_reading = None;
		self.pending_anchor = None;
		self.pending_preview_action = None;
		self.follow_update = false;
		self.display.follow_end_revision = None;
	}
	fn leave_reading_position(&mut self, dy: f32) {
		if dy != 0.0 {
			self.clear_reading_position();
		}
	}
	pub(crate) fn scroll_by(&mut self, dy: f32, viewport: f32) {
		self.leave_reading_position(dy);
		self.resolve_scroll(viewport);
		self.scrolling.by(dy);
	}
	pub(crate) fn animate_scroll_by(&mut self, dy: f32, now: Instant) {
		self.leave_reading_position(dy);
		self.scrolling.animate_by(dy, now);
	}
	#[cfg(test)]
	pub(crate) fn animate_wheel_by(&mut self, dy: f32, now: Instant) {
		self.leave_reading_position(dy);
		self.scrolling.wheel_by(dy, now);
	}
	pub(crate) fn wheel(
		&mut self,
		dy: f32,
		now: Instant,
		viewport: f32,
		mode: markview_interaction::WheelMode,
	) {
		self.leave_reading_position(dy);
		self.resolve_scroll(viewport);
		self.scrolling.wheel(dy, now, mode);
	}
	pub(crate) fn animate_scroll_to(&mut self, target: f32, now: Instant) {
		self.clear_reading_position();
		self.scrolling.animate_to(target, now);
	}
	pub(crate) fn advance_scroll(
		&mut self,
		now: Instant,
		viewport: f32,
	) -> bool {
		self.resolve_scroll(viewport);
		self.scrolling.advance(now)
	}
	pub(crate) fn cancel_scroll_animation(&mut self) {
		self.display.follow_end_revision = None;
		self.scrolling.cancel();
	}
	pub(crate) fn scroll_animating(&self) -> bool {
		self.scrolling.animating()
	}

	#[cfg(test)]
	pub(crate) fn scroll_animation_deadline(
		&self,
		now: Instant,
	) -> Option<Instant> {
		self.scrolling.deadline(now)
	}
	pub(crate) fn resolve_scroll(&mut self, viewport: f32) {
		self.scrolling.fit(self.scroll_bounds(viewport));
	}
	pub(crate) fn coverage(&self, viewport: f32) -> f32 {
		self.scrolling
			.offset
			.max(self.scrolling.target.unwrap_or(self.scrolling.offset))
			+ viewport * 1.5
	}
	pub(crate) fn discard_cached_page(&mut self) {
		if self.display.cached_slice.take().is_some() {
			// The replacement layout reflows, so an absolute offset no longer
			// names the same text; keep the semantic reading position instead.
			if self.saved_reading.is_none() && self.pending_anchor.is_none() {
				self.saved_reading =
					Some(crate::app::session::Reading::capture(self));
			}
			self.display.release();
			self.snapshot_complete = false;
			self.display.horizontal.clear();
		}
	}
	pub(crate) fn release_heavy(&mut self) {
		// Without a document, `Reading::capture` cannot name source text.
		if self.document.is_some() {
			self.saved_reading =
				Some(crate::app::session::Reading::capture(self));
		}
		self.display.release();
		self.snapshot_complete = false;
		if !matches!(self.security.origin, crate::security::Origin::Web(_)) {
			self.document = None;
			self.search.document = None;
			self.parse_complete = false;
		}
		self.outline = None;
		self.outline_tree = OutlineTree::default();
		self.pending_anchor = None;
		self.pending_preview_action = None;
		self.jump_origin = None;
		self.cancel_scroll_animation();
	}

	pub(crate) fn present_disclosures(&mut self, viewport: f32) {
		let old = self.display.snapshot.clone();
		self.display
			.snapshot
			.set_disclosures(&self.details_open, false);
		self.scrolling.offset = crate::layout::anchored_scroll(
			&old,
			&self.display.snapshot,
			self.scrolling.offset,
			viewport,
			false,
		);
		self.cancel_scroll_animation();
		self.resolve_scroll(viewport);
	}

	/// Expands the `<details>` elements enclosing `anchor` and reports whether
	/// any changed.
	///
	/// A heading or footnote inside a collapsed body has retained geometry.
	/// Opening its enclosing disclosures makes that anchor visible to flow.
	pub(crate) fn open_enclosing_details(
		&mut self,
		anchor: impl document::ToAnchor,
	) -> bool {
		let Some(document) = self.document.clone() else {
			return false;
		};
		let closed: Vec<document::BlockId> = document
			.details_enclosing(anchor)
			.into_iter()
			.filter(|id| {
				let declared = document.details_declared(*id).unwrap_or(false);
				!self.details_open.get(id).copied().unwrap_or(declared)
			})
			.collect();
		if closed.is_empty() {
			return false;
		}
		let open = Arc::make_mut(&mut self.details_open);
		for id in closed {
			open.insert(id, true);
		}
		true
	}

	/// Scrolls to a queued heading anchor against the current snapshot.
	///
	/// `None` means the heading has not been laid out yet and the anchor stays
	/// queued; `Some(Ok(()))` means the scroll offset moved; `Some(Err(anchor))`
	/// means the complete layout has no such heading.
	pub(crate) fn pending_anchor_is_current(&self) -> bool {
		self.pending_anchor.as_ref().is_none_or(|pending| {
			pending.revision.is_none_or(|revision| {
				revision == self.display.snapshot.revision
			})
		})
	}

	pub(crate) fn resolve_anchor(
		&mut self,
		viewport: f32,
	) -> Option<Result<(), document::AnchorId>> {
		let anchor = self.pending_anchor.as_ref()?.target.clone();
		self.display.follow_end_revision = None;
		if !self.pending_anchor_is_current() {
			self.pending_anchor = None;
			return Some(Err(anchor));
		}
		let resolved = self.document.as_ref().map_or_else(
			|| anchor.clone(),
			|document| document.resolve_anchor(&anchor),
		);
		if let Some(y) = self.display.snapshot.anchor_target_y(&resolved) {
			self.pending_anchor = None;
			self.scrolling.target = None;
			self.follow_update = false;
			self.scrolling.offset =
				y.clamp(0.0, self.display.snapshot.scroll_limit(viewport));
			return Some(Ok(()));
		}
		if self.snapshot_complete {
			self.pending_anchor = None;
			return Some(Err(anchor));
		}
		None
	}

	pub(crate) fn accept(
		&mut self,
		mut reader: crate::worker::ReaderSnapshot,
		viewport: f32,
		counts: Option<TextCounts>,
	) -> bool {
		// A metadata-only change re-reads identical bytes; only a real content
		// change may invalidate reading positions. The reading counts arrive
		// with the update, computed off the event loop.
		let changed = reader.document.document().content_key().get()
			!= self.accepted_content_id;
		let follow_end = self.display.update_end_request(&reader);
		self.display.viewport = viewport;
		if let Some(counts) = counts {
			self.counts = counts;
			self.counts_content_id =
				Some(reader.document.document().content_key().get());
		} else if changed {
			self.counts = TextCounts::default();
			self.counts_content_id = None;
		}
		let cached = self.display.take_cached_slice();
		reader.layout.set_disclosures(&self.details_open, false);
		let extending = self.extends_prefix(&reader);
		self.scrolling.offset = if extending || follow_end {
			self.scrolling.offset
		} else if self.display.snapshot.blocks.is_empty() || cached.is_some() {
			// A released tab has no old layout to anchor against, but its
			// scroll position is still user state and should survive reloading.
			// A prefix keeps the content limit, because a position inside the
			// blank would exceed what `can_display` accepts.
			let limit = if reader.complete {
				reader.layout.scroll_limit(viewport)
			} else {
				(reader.layout.height - viewport).max(0.0)
			};
			cached
				.as_ref()
				.and_then(|slice| {
					slice.target(
						&self.display.snapshot,
						&reader.layout,
						self.scrolling.offset,
						viewport,
					)
				})
				.unwrap_or(self.scrolling.offset)
				.clamp(0.0, limit)
		} else {
			crate::layout::anchored_scroll(
				&self.display.snapshot,
				&reader.layout,
				self.scrolling.offset,
				viewport,
				self.follow_update,
			)
		};
		if reader.parse_complete
			&& let Some(source) = reader.document.source()
		{
			self.security = self.security.for_content(source);
		}
		self.accepted_content_id =
			reader.document.document().content_key().get();
		self.document = Some(reader.document);
		self.display.snapshot = reader.layout;
		self.layout_pending = !reader.complete;
		self.snapshot_complete = reader.complete;
		self.parse_complete = reader.parse_complete;
		self.remote_deferred = reader.remote_deferred;
		self.blocked_images = reader.blocked_images;
		self.resolve_scroll(viewport);
		self.accepted_revision = reader.content_version;
		self.follow_update = false;
		self.restore_reading(viewport);
		if follow_end {
			let end = self.display.snapshot.scroll_limit(viewport);
			if self.scrolling.target != Some(end) {
				self.scrolling.animate_to(end, Instant::now());
			}
			self.display.follow_end_revision = self
				.display
				.images_pending()
				.then_some(self.accepted_revision);
		}
		if changed {
			self.display.horizontal.clear();
		} else {
			clamp_horizontal_offsets(
				&self.display.snapshot,
				&mut self.display.horizontal,
			);
		}
		changed
	}
}

/// The state the selection machine keeps, reached through the accessors this
/// crate's own types already name. `cursor` and `modifiers` are the reader's
/// rather than the machine's: the tab strip, the chrome and the option lists
/// all read the same pointer, and a chord is a chord wherever it lands.
impl Host for InteractionState {
	fn cursor(&self) -> Point {
		let (x, y) = self.pointer.cursor();
		Point::new(x, y)
	}
	fn modifiers(&self) -> Modifiers {
		let modifiers = self.pointer.modifiers();
		Modifiers {
			shift: modifiers.shift_key(),
			control: modifiers.control_key(),
			alt: modifiers.alt_key(),
			meta: modifiers.meta_key(),
		}
	}
	fn selection(&self) -> Option<TextSelection> {
		self.selection
	}
	fn set_selection(&mut self, selection: Option<TextSelection>) {
		self.selection = selection;
	}
	fn drag(&self) -> Option<&Drag> {
		self.pointer.drag()
	}
	fn set_drag(&mut self, drag: Option<Drag>) {
		if let Some(drag) = drag {
			self.pointer.press(drag);
		} else {
			self.pointer.release();
		}
	}
	fn take_drag(&mut self) -> Option<Drag> {
		self.pointer.release()
	}
	fn dragged(&self) -> bool {
		self.pointer.dragged()
	}
	fn set_dragged(&mut self, dragged: bool) {
		self.pointer.set_dragged(dragged);
	}
	fn last_click(&self) -> Option<(Instant, Point, u8)> {
		self.pointer
			.last_click()
			.map(|(at, (x, y), count)| (at, Point::new(x, y), count))
	}
	fn set_last_click(&mut self, click: Option<(Instant, Point, u8)>) {
		self.pointer.set_last_click(
			click.map(|(at, point, count)| (at, (point.x, point.y), count)),
		);
	}
	fn blur(&mut self) {
		self.widgets.focus = None;
	}
	fn release_pointer(&mut self) {
		self.pointer.clear_pressed_image();
		self.pointer.end_scrollbar();
	}
}

#[cfg(test)]
pub(crate) use markview_interaction::Grain;

#[cfg(test)]
mod tests;
