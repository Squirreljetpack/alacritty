# Window Toggling, Focus Management, and Window Levels

This document specifies how CommandSpace summons, focuses, lowers, and dismisses
its floating terminal panel across global hotkeys, the system tray, and local
window events.

---

## 1. Invariants

1. **Always Summonable:** Pressing the global toggle/focus hotkey or clicking
   **toggle** in the tray menu when the panel is hidden, closed, unfocused, or
   stranded on another Space always surfaces and focuses the panel on the active
   Space/monitor.
2. **Clean Focus Handback:** Dismissing a focused panel returns keyboard focus
   to whichever application was active immediately before CommandSpace was
   summoned.
3. **Focus-Loss Coalescing:** When a global hotkey or tray click steals OS focus
   milliseconds before the `Toggle` event arrives, `Toggle` treats that focus
   loss as part of the same dismissal rather than bouncing the panel back open.
4. **Fullscreen & Multi-Space Overlay:** When summoned, the panel overlays the
   active workspace—including native macOS fullscreen Spaces—without switching
   Spaces.
5. **Non-Blocking System Prompts:** When an OS permission or authentication
   prompt overlaps the panel, the panel steps directly beneath it until the
   prompt closes, then restores its overlay level.
6. **Zero Idle Cost When Hidden:** Window-state polls (`Poll::SystemPrompt`) run
   only while the panel is visible.

---

## 2. Entry Points

| Source | Trigger | Event / Action | Handler |
| :--- | :--- | :--- | :--- |
| **Global Hotkey** | Toggle chord (`bindings.1`) or user bindings (`bindings.0`) | `EventType::Global(GlobalWindowAction::{Toggle, Focus, Reinitialize})` | `Processor::proxy_wake_up` (`event.rs`) |
| **System Tray Menu** | `"toggle"` / `"close"` | `GlobalWindowAction::Toggle` / `TerminalEvent::Exit` | `Processor::proxy_wake_up` (`event.rs`) |
| **CLI Startup** | `--show-on-start` | `EventType::CreateWindow` | `Processor::proxy_wake_up` (`event.rs`) |
| **Local Keybinding** | `WindowAction::Hide` (`Cmd+H`) | `display.hide()` | `input::Execute` (`input/mod.rs`) |
| **Tab Lifecycle** | Last tab exits or closes | `EventType::CloseWindow` | `Processor::remove_window` (`event.rs`) |
| **Window Focus Change** | `WindowEvent::Focused(bool)` | Update `FocusState`, optional `hide_on_focus_lost`, sync level | `input::Processor::handle_event` (`event.rs`) |

---

## 3. Logical Window States & Toggle Decision

The panel is always in one of four states:

- **`Absent`**: No `WindowContext` allocated; any global window action creates
  and shows it.
- **`Hidden`**: `WindowContext` and PTYs remain alive; the OS window is ordered
  out, polls are retired, and focus has been returned to the previous app.
- **`ShownFocused`**: On screen on the active Space, key window, at
  `NSStatusWindowLevel` (25) unless yielding to a prompt.
- **`ShownUnfocused`**: Reachable when `window.hide_on_focus_lost == false`;
  remains visible at `NSFloatingWindowLevel` (3) with unfocused cursor and IME
  disabled.

### State Ownership & Event Ordering

- `Display` owns `visible: bool` (logical intent) and `focus: FocusState`
  (`commandspace/src/focus.rs`).
- `WindowContext::occluded: bool` is strictly a rendering gate; `Occluded(true)`
  never hides the window.
- `WindowContext::handle_event` flushes `event_queue` immediately on
  `WindowEvent::Focused` and `WindowEvent::Occluded` so global actions in
  `proxy_wake_up` never race against queued lifecycle transitions.

### Decision Logic (`focus::decide_toggle`)

`WindowContext::window_snapshot()` combines tracked state (`display.visible`,
`display.focus.is_focused`) with live OS queries (`Window::is_visible()`,
`Window::has_focus()`):

- `effectively_visible = tracked_visible && os_visible.unwrap_or(true)`
- `effectively_focused = tracked_focused || os_focused`

Let `within_ignore_window` be true when `WindowEvent::Focused(false)` arrived
within `misc.lost_focus_ignore_duration`, and `auto_hidden` be true when that
recent focus loss auto-hid the window via `window.hide_on_focus_lost`:

| State | `within_ignore_window` | `auto_hidden` | `Toggle` | `Focus` | `Reinitialize` |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **`Absent`** | any | any | Create & Show | Create & Show | Create & Show |
| **`Hidden`** | any | `false` | Show | Show | Reinit ephemeral + Show |
| **`Hidden`** | `true` | `true` | Hide (no-op) | Show | Reinit ephemeral + Show |
| **`ShownFocused`** | any | any | Hide | Show / Focus | Reinit active |
| **`ShownUnfocused`** | `true` | `false` | Hide | Show / Focus | Reinit active |
| **`ShownUnfocused`** | `false` | `false` | Show / Focus | Show / Focus | Reinit ephemeral + Show |

Focus-loss markers are consumed on read (`take_recent_focus_loss`), cleared on
explicit `Display::show()`, and preserved across transient `Focused(true)`
bounces while hidden.

---

## 4. macOS Panel, Spaces, and Window Levels

macOS panel behavior lives in [`commandspace/src/macos/panel.rs`](../commandspace/src/macos/panel.rs)
and [`commandspace/src/macos/window_level.rs`](../commandspace/src/macos/window_level.rs).

### Panel Configuration (`macos::panel::configure`)

CommandSpace runs as an agent app (`LSUIElement = 1` in `Info.plist`) hosting a
`WinitPanel` (`NSPanel` with `NSWindowStyleMask::NonactivatingPanel`):

- `collectionBehavior`: `CanJoinAllSpaces | FullScreenAuxiliary | IgnoresCycle`
  (omits `Stationary` so the non-normal-level panel uses AppKit's default
  `Transient` Space behavior instead of desktop-window pinning).
- `hasShadow = false` (custom shader handles rounded corners).
- `level = NSStatusWindowLevel` (25).
- `canHide = false`, `hidesOnDeactivate = false` (CommandSpace manages ordering
  in and out explicitly).

### Show, Hide, and Visibility (`macos::panel`)

- **`is_visible`**: `window.isVisible() && window.isOnActiveSpace()`.
- **`show`**:
  1. `app.unhide(None)` if `app.isHidden()`.
  2. If `collectionBehavior` drifted or `!window.isOnActiveSpace()`, call
     `reassert_all_spaces()` (clears `collectionBehavior` to `Default` before
     re-applying `CanJoinAllSpaces | FullScreenAuxiliary | IgnoresCycle` so
     AppKit's cache does not short-circuit the SkyLight update). If SkyLight
     still reports `!isOnActiveSpace()`, fall back to `MoveToActiveSpace` for
     this activation.
  3. `app.activateIgnoringOtherApps(true)` (macOS 14+ cooperative `activate()`
     is ignored when another app is frontmost).
  4. `window.makeKeyAndOrderFront(None)` and `window.orderFrontRegardless()`.
  5. `window_level::sync(window, true)`.
- **`hide`**:
  1. `window.orderOut(None)`.
  2. If `app.isActive()`, call `app.hide(None)` to hand activation back to the
     previously frontmost app without disturbing focus when already inactive.
  3. If `collectionBehavior` is not `CanJoinAllSpaces | ...`, restore it while
     hidden via `reassert_all_spaces()`.

### Sleep / Wake Space Recovery (`macos::panel::install_space_observers`)

WindowServer can drop a hidden panel's sticky `CanJoinAllSpaces` tag across
display sleep, screen lock (`loginwindow`), and wake while AppKit's cached
`collectionBehavior` still reads `CanJoinAllSpaces`. A process-lifetime observer
watches `NSWorkspaceDidWakeNotification`, `NSWorkspaceScreensDidWakeNotification`,
`NSWorkspaceSessionDidBecomeActiveNotification`,
`NSApplicationDidChangeScreenParametersNotification`,
`com.apple.screenIsUnlocked`, and `NSWorkspaceActiveSpaceDidChangeNotification`,
calling `reassert_all_spaces()` on `WinitPanel` instances on wake/unlock/display
change or whenever a Space switch observes `!isOnActiveSpace()`.

### System Prompt Yielding (`macos::window_level::sync`)

| Panel State | Overlapping Prompt? | Target `NSWindowLevel` | Relative Ordering |
| :--- | :--- | :--- | :--- |
| **`ShownFocused`** | No | `NSStatusWindowLevel` (25) | `orderFrontRegardless()` |
| **`ShownUnfocused`** | No | `NSFloatingWindowLevel` (3) | Preserved |
| **Any visible** | Yes (`layer <= base_level`) | `prompt.layer` | `orderWindow(Below, prompt.window_id)` |

- Recognized prompt owners: `universalAccessAuthWarn`, `UserNotificationCenter`,
  `SecurityAgent`, `CoreServicesUIAgent`, `LocalAuthentication`, `coreautha`.
- `pick_yield_target` selects the overlapping on-screen prompt with the lowest
  `layer` (ties broken toward the backmost z-order index) and holds the lowered
  level until the prompt leaves `CGWindowListOption::OptionOnScreenOnly`.
- Triggered after `panel::show`, on `WindowEvent::Focused` while visible, and
  every `1s` via `Poll::SystemPrompt` while visible.
