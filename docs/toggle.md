# Window Toggling, Focus Management, and Window Levels

This document specifies the desired runtime behavior for summoning, focusing,
lowering, and dismissing the CommandSpace window across all entry points,
diagnoses the failure modes in naive implementations, and defines the
target architecture that guarantees the panel can never become permanently
un-summonable.

`path:line` references anchor the current implementation; treat type and
function names as authoritative.

---

## 1. Design Goals & User-Visible Invariants

CommandSpace is a resident, single-window quake/spotlight-style terminal
emulator driven by a global hotkey and a system tray menu. Its window lifecycle
must uphold six invariants at all times:

1. **Always Summonable:** Pressing the global toggle/focus hotkey or clicking
   **toggle** in the tray menu when the panel is hidden, closed, or unfocused
   must **always** result in the panel appearing on the active Space/monitor
   with keyboard focus—regardless of how the panel was previously dismissed or
   which application is currently frontmost.
2. **Clean Focus Handback:** Dismissing a focused panel (via the toggle hotkey,
   in-app `WindowAction::Hide`, tray **toggle**, or closing the last tab) must
   return keyboard focus to whichever application was active immediately before
   CommandSpace was summoned.
3. **Focus-Loss Coalescing:** When a global hotkey chord or tray menu click
   causes the OS to steal focus from the panel milliseconds before the `Toggle`
   event is processed, `Toggle` must treat that focus loss as part of the same
   user action—never double-toggling (hiding on focus loss and immediately
   re-showing on the hotkey event).
4. **Fullscreen & Multi-Space Overlay:** When summoned, the panel must overlay
   the user's current workspace, including native macOS fullscreen Spaces and
   other always-on-top utility windows, without yanking the user to a different
   Space.
5. **Non-Blocking System Prompts:** When a command inside the terminal triggers
   an OS permission or authentication dialog that overlaps the panel, the panel
   must step directly beneath that prompt until the prompt is answered, then
   restore its overlay level.
6. **Zero Idle Cost When Hidden:** While the panel is hidden or closed, all
   window-state polling timers and redraws must be retired so the background
   daemon consumes zero CPU.

---

## 2. Entry Points & Trigger Sources

Window visibility and focus are controlled from three distinct trigger classes.
Global triggers and local in-app triggers are strictly separated at the type
level (see [`%%KEYBINDS_ARCHITECTURE.md`](../%%KEYBINDS_ARCHITECTURE.md)).

| Source | Trigger | Action / Event | Executed In |
| :--- | :--- | :--- | :--- |
| **Global Hotkey** (`config.toml` `bindings.1`) | Dedicated toggle chord (`Cmd+Space` on macOS, `Ctrl+Space` elsewhere) | `EventType::Global(GlobalWindowAction::Toggle)` | `Processor::proxy_wake_up` (`event.rs:480`) |
| **Global Hotkey** (`config.toml` `bindings.0`) | User-configured global chords | `EventType::Global(GlobalWindowAction::{Focus, Toggle, Reinitialize})` | `Processor::proxy_wake_up` (`event.rs:480`) |
| **System Tray Menu** (`global_tray.rs:63`) |Menu item `"toggle"` | `EventType::Global(GlobalWindowAction::Toggle)` | `Processor::proxy_wake_up` (`event.rs:480`) |
| **System Tray Menu** (`global_tray.rs:75`) | Menu item `"close"` | `EventType::Terminal(TerminalEvent::Exit)` (`window_id: None`) | `Processor::proxy_wake_up` (`event.rs:561`) |
| **CLI Startup Flag** (`cli/mod.rs:35`) | `--show-on-start` | `EventType::CreateWindow` on `StartCause::Init` | `Processor::new_events` → `proxy_wake_up` (`event.rs:341, 448`) |
| **Local Keybinding** (`alacritty.toml`) | `WindowAction::Hide` (`Cmd+H` default on macOS) | `ctx.display().hide()` | `Execute for Action` (`input/mod.rs:404`) |
| **Tab Lifecycle** (`window_context.rs:830`) | Last tab exits (`TerminalEvent::Exit`) or closes (`TabOp::Close`) | `EventType::CloseWindow` → `Processor::remove_window` | `Processor::proxy_wake_up` (`event.rs:207, 570, 627`) |
| **Window Focus Change** (`winit`) | `WindowEvent::Focused(bool)` | Focus state update, `hide_on_focus_lost`, level sync | `input::Processor::handle_event` (`event.rs:2264`) |

---

## 3. Desired Behavioral Specification

### 3.1 Logical Window States

From the user's perspective, the CommandSpace terminal panel is always in one
of four logical states:

```
                  ┌──────────────────────────────┐
                  │            Absent            │ (no window allocated;
                  │   (daemon + tray + hotkeys)  │  startup without --show-on-start,
                  └──────────────┬───────────────┘  or after last tab / window close)
                                 │
              Summon (Toggle / Focus / Reinitialize / CreateWindow)
                                 │
                                 ▼
                  ┌──────────────────────────────┐
       ┌─────────►│         ShownFocused         │◄─────────┐
       │          │ (visible, key window, level  │          │
       │          │  = NSStatusWindowLevel / 25) │          │
       │          └──┬────────────────────────┬──┘          │
       │             │                        │             │
       │     Dismiss (Toggle,         Focus lost to         │ Summon (Toggle after
       │     Hide, or FocusLost       another app           │ ignore window, Focus,
       │     with hide_on_focus_lost) (hide_on_focus_lost   │ or direct click)
       │             │                 == false)            │
       │             ▼                        ▼             │
       │   ┌───────────────────┐    ┌───────────────────┐   │
       └───┤      Hidden       │◄───┤  ShownUnfocused   ├───┘
           │ (ordered out, app │    │ (visible, not key,│
           │  deactivated,     │    │  level = Floating │
           │  polls retired)   │    │  WindowLevel / 3) │
           └───────────────────┘    └───────────────────┘
```

- **`Absent`**: `Processor::windows` is empty. The process runs as a background
  agent with its tray icon and global hotkeys active. Any global window action
  (`Toggle`, `Focus`, `Reinitialize`) allocates a window and transitions
  directly to `ShownFocused`.
- **`Hidden`**: The `WindowContext` and its tabs/PTYs remain alive in memory,
  but the OS window is ordered out (`set_visible(false)`), all periodic window
  polls (`Poll::SystemPrompt`) are unscheduled, and focus has been handed back
  to the previously active application.
- **`ShownFocused`**: The OS window is on screen, holds keyboard focus, and
  runs periodic polls. If notifications arrived while `Hidden`, the tab bar is
  briefly surfaced (`WindowContext::show`, `window_context.rs:235`).
- **`ShownUnfocused`**: Only reachable when `window.hide_on_focus_lost == false`
  and another application becomes active. The window remains visible on screen
  at `NSFloatingWindowLevel` (3) with an unfocused cursor (hollow block if
  `cursor.unfocused_hollow == true`) and IME disabled.

### 3.2 `GlobalWindowAction` Decision Table

Let `focus_lost_recently` be `true` iff `WindowEvent::Focused(false)` arrived
within `misc.lost_focus_ignore_duration` (default `200ms`), and `auto_hidden` be
`true` iff that recent focus loss also auto-hid the window via
`window.hide_on_focus_lost`:

| Current State | `focus_lost_recently` | `auto_hidden` | `GlobalWindowAction::Toggle` | `GlobalWindowAction::Focus` | `GlobalWindowAction::Reinitialize` |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **`Absent`** | any | any | **Create & Show** (`ShownFocused`) | **Create & Show** (`ShownFocused`) | **Create & Show** (`ShownFocused`) |
| **`Hidden`** | any | `false` | **Show** (`ShownFocused`) | **Show** (`ShownFocused`) | Reinit ephemeral tab + **Show** |
| **`Hidden`** | `true` | `true` *(auto-hid on this press)* | **Stay `Hidden`** *(no-op)* | **Show** (`ShownFocused`) | Reinit ephemeral tab + **Show** |
| **`ShownFocused`** | any | any | **Hide** (`Hidden`) | **Show / Ensure Focused** | Reinit active tab *(stay `ShownFocused`)* |
| **`ShownUnfocused`** | `true` *(hotkey stole focus)* | `false` | **Hide** (`Hidden`) | **Show / Focus** (`ShownFocused`) | Reinit active tab + **Stay visible** |
| **`ShownUnfocused`** | `false` *(unfocused earlier)* | `false` | **Show / Focus** (`ShownFocused`) | **Show / Focus** (`ShownFocused`) | Reinit ephemeral tab + **Show / Focus** |

#### Why `focus_lost_recently` is required in two places

1. **When `hide_on_focus_lost == true` and the panel was `ShownFocused`:**
   On platforms where the global hotkey grab or clicking the tray icon steals
   focus before delivering the `Toggle` event, `WindowEvent::Focused(false)`
   fires first and immediately hides the panel (`ShownFocused → Hidden`). When
   the `Toggle` event arrives a few milliseconds later, the panel is already
   `Hidden`. Because `focus_lost_recently` is `true`, `Toggle` recognizes that
   the focus-loss handler already performed the dismissal for this trigger and
   leaves the panel `Hidden` instead of bouncing it back onto the screen.
2. **When `hide_on_focus_lost == false` and the panel was `ShownFocused`:**
   When a global hotkey or tray click steals focus just before `Toggle`
   arrives, `WindowEvent::Focused(false)` transitions the panel from
   `ShownFocused` to `ShownUnfocused`. Because `focus_lost_recently` is `true`,
   `Toggle` treats the panel as having been focused when the user initiated the
   action and **hides** it (`ShownUnfocused → Hidden`). Conversely, if the
   panel has been `ShownUnfocused` for longer than
   `lost_focus_ignore_duration` (the user switched to another window earlier),
   pressing `Toggle` **summons and focuses** the panel
   (`ShownUnfocused → ShownFocused`) rather than hiding an unfocused background
   window the user is trying to bring back.

### 3.3 Window Levels, Spaces, and System Prompt Yielding (macOS)

On macOS, CommandSpace runs as an agent application (`LSUIElement = 1` in
`Info.plist`, so it has no Dock icon or application menu bar) and hosts its
terminal inside an `NSPanel` configured with:

- `NSWindowStyleMask::NonactivatingPanel`
- `NSWindowCollectionBehavior::CanJoinAllSpaces | Stationary | FullScreenAuxiliary | IgnoresCycle`

Its vertical z-order (`NSWindow.level`) is governed by `macos::window_level::sync`
(`commandspace/src/macos/window_level.rs:20`):

| Panel State | Overlapping System Prompt? | Target `NSWindowLevel` | Relative Ordering | Rationale |
| :--- | :--- | :--- | :--- | :--- |
| **`ShownFocused`** | No | `NSStatusWindowLevel` (`25`) | `orderFrontRegardless()` | Overlays normal windows, floating palettes, and native fullscreen Spaces across all monitors. |
| **`ShownUnfocused`** | No | `NSFloatingWindowLevel` (`3`) | Preserved | Stays visible above standard app windows (`0`) when `hide_on_focus_lost = false`, without sitting at status-bar height while inactive. |
| **`ShownFocused` or `ShownUnfocused`** | Yes (at `prompt.layer <= base_level`) | `prompt.layer` (typically `0` or `8`) | `orderWindow(Below, prompt.window_id)` | Steps directly beneath the permission/auth prompt so the user can see and answer it without losing sight of surrounding windows. |

#### System Prompt Yielding Rules (`macos/window_level.rs`)

1. **Recognized prompt owners:** `universalAccessAuthWarn`,
   `UserNotificationCenter`, `SecurityAgent`, `CoreServicesUIAgent`,
   `LocalAuthentication`, and `coreautha`.
2. **Candidate filtering:** On-screen windows (`CGWindowListOption::OptionOnScreenOnly`)
   owned by a recognized prompt process with `kCGWindowAlpha > 0.0`, non-zero
   bounds intersecting the panel's screen bounds, and `kCGWindowLayer <= base_level`.
3. **Target selection (`pick_yield_target`):** Picks the overlapping prompt
   with the **lowest `layer`**, breaking ties toward the **backmost z-order
   index (`Reverse(index)`)**. Ordering directly below that target guarantees
   the panel sits below *every* overlapping prompt while staying above normal
   windows behind the prompt.
4. **Holding the yield until close:** Once the panel orders itself below a
   prompt, the prompt is now in front of the panel (`prompt.index < our_index`).
   The detector continues matching overlapping prompts in front of the panel so
   the panel **holds** the lowered level until the prompt closes and leaves the
   window list. Only when no overlapping prompt remains does `sync` restore
   `base_level` (and `orderFrontRegardless()` if focused).
5. **Sync triggers:**
   - Immediately after showing and focusing the window (`Window::set_visible(true)`).
   - Immediately on focus change (`WindowEvent::Focused(is_focused)` while visible).
   - Every `1s` via `Poll::SystemPrompt` (`poll.rs:42`) while the window is visible.

---

## 4. Failure Modes in Naive / Previous Implementations

Understanding why previous fixes still allowed the app to permanently lose its
ability to pop up requires tracing four interacting flaws across `winit`,
AppKit, and CommandSpace's event loop.

### 4.1 The macOS `NSPanel` + Cooperative `NSApp.activate()` Deadlock

```
  app.isHidden() == false, another app is active
        │
        ▼
  Window::set_visible(true)
    ├─► NSApp.activate()               ──▶ Cooperative in macOS 14+; ignored when another
    │                                      app is frontmost. NSApp.isActive stays false.
    ├─► winit set_visible(true)        ──▶ Calls makeKeyAndOrderFront / orderFrontRegardless
    │   + orderFrontRegardless()           on WinitPanel (NSPanel). Because NSPanel defaults
    │                                      to hidesOnDeactivate = YES and NSApp.isActive is
    │                                      false, AppKit keeps/orders the panel out
    │                                      (window.isVisible() == false).
    └─► winit focus_window()           ──▶ Checks `if !is_minimized && window.isVisible()`
                                           before calling activateIgnoringOtherApps(true).
                                           Because isVisible() is false, activation is SKIPPED!
        │
        ▼
  Display { visible: true, is_focused: false }
        │
        ▼
  Next GlobalWindowAction::Toggle:
    display.visible == true && display.is_focused == false
    ──▶ computes `show = true` ──▶ calls show() again (never hide()) ──▶ PERMANENT LOOP
```

Three details combine to make this lockout **permanent** until restart:

1. **`NSPanel.hidesOnDeactivate` defaults to `YES`:** `winit` creates a
   `WinitPanel` (subclass of `NSPanel`) when `.with_panel(true)` is set. Unlike
   `NSWindow` (where `hidesOnDeactivate` defaults to `NO`), `NSPanel` sets
   `hidesOnDeactivate = YES`. `Window::initialize_platform_window_handle` sets
   `ns_window.setCanHide(false)` (`display/window.rs:233`) but never calls
   `ns_window.setHidesOnDeactivate(false)`.
2. **`NSApp.activate()` is cooperative on macOS 14+:** In `NSApplication.h`,
   Apple documents that `-[NSApplication activate]` does *not* activate the app
   unless the currently active application yielded activation via
   `yieldActivationToApplication:`. Force-activating a background hotkey agent
   requires `activateIgnoringOtherApps(true)` (which `winit` uses inside
   `focus_window()`, but gates behind `self.window().isVisible()`).
3. **Unconditional `display.visible = true` prevents recovery:**
   `Display::show()` sets `self.visible = true` unconditionally
   (`display/mod.rs:597`). Once `display.visible` is `true` and
   `display.is_focused` is `false`, `GlobalWindowAction::Toggle`
   (`event.rs:510-514`) evaluates `show = !is_focused && !focus_lost_recently = true`
   on **every** subsequent hotkey press and tray menu click. It never enters
   the `hide()` branch and never recovers.

### 4.2 Split-Brain Event Ordering: Immediate `proxy_wake_up` vs. Batched `event_queue`

`Processor::proxy_wake_up` executes `EventType::Global(GlobalWindowAction::Toggle)`
**immediately** when the event loop wakes up (`event.rs:480`). In contrast,
`Processor::window_event` forwards `WindowEvent`s to
`WindowContext::handle_event`, which **queues** them in `self.event_queue`
until `AboutToWait` or `RedrawRequested` (`window_context.rs:741-754`).

Furthermore, inside `winit-appkit`, any AppKit delegate callback triggered
synchronously while `proxy_wake_up` is running (when `event_handler.in_use()`
is `true`) is deferred onto `CFRunLoop` via `run_loop.queue_closure(...)`.

This creates two race conditions:

1. **Stale `Occluded(true)` hiding a freshly shown window:**
   Calling `display.hide()` calls `orderOut(None)`, which causes AppKit to emit
   `windowDidChangeOcclusionState:` → `WindowEvent::Occluded(true)`. That event
   is queued in `event_queue`. If `show()` runs before `event_queue` is
   flushed (or if `Occluded(true)` arrives on the next runloop turn after a
   fast hide/show), `input::Processor::handle_event` processes
   `WindowEvent::Occluded(true)` (`event.rs:2303-2308`) and executes
   `if occluded { self.ctx.display().hide(); }`—immediately hiding the window
   that was just shown.
2. **Deferred `Focused(false)` missing the `Toggle` check:**
   Because `LOST_FOCUS` is only written when `WindowEvent::Focused(false)` is
   drained from `event_queue` during `AboutToWait`, a `Focused(false)` event
   that is still sitting in `event_queue` when `proxy_wake_up` runs has not yet
   updated `display.is_focused` or `LOST_FOCUS`.

### 4.3 Conflating Rendering Occlusion (`WindowEvent::Occluded`) with Logical Hiding

In `event.rs:2303-2308`:

```rust
WindowEvent::Occluded(occluded) => {
    *self.ctx.occluded = occluded;
    if occluded {
        self.ctx.display().hide();
    }
}
```

`WindowEvent::Occluded(true)` is a **rendering hint** from the OS meaning 100%
of the window's pixels are currently covered or off-screen (e.g., display
sleep, lock screen, Mission Control, switching Spaces, or `window_level::sync`
ordering the panel beneath a large system dialog). Treating `Occluded(true)` as
a command to call `display.hide()` causes two bugs:

- Any temporary occlusion (screen lock, display sleep, overlapping prompt)
  destroys the panel's visible state and calls `NSApp.hide(None)`.
- When `display.hide()` itself calls `orderOut(None)`, AppKit fires
  `Occluded(true)` as a *consequence* of hiding, triggering a redundant second
  `display.hide()` call (and a second `NSApp.hide(None)` call).

### 4.4 Calling `NSApp.hide(None)` When CommandSpace Is Already Inactive

In `Window::set_visible(false)` (`display/window.rs:428`),
`NSApplication::sharedApplication(mtm).hide(None)` is called unconditionally
whenever the panel is hidden.

- When CommandSpace **is** the active application (`app.isActive() == true`)
  and the user dismisses it via the hotkey or `Cmd+H`, `app.hide(None)` is
  what tells macOS to deactivate CommandSpace and hand focus back to the
  previously frontmost application.
- However, when `hide_on_focus_lost == true` and the user clicks *another*
  application (e.g. Safari), **Safari is already the active application** by
  the time `WindowEvent::Focused(false)` fires in CommandSpace. Calling
  `app.hide(None)` when `app.isActive() == false` does not hand focus back to
  anyone; it only transitions `NSApp` into `isHidden = true` after another app
  has already taken focus.

---

## 5. Clean Architectural Design

To support all desired behaviors cleanly without platform hacks leaking across
the codebase, the window visibility and focus architecture is structured around
four principles:

1. **Immediate Window-Lifecycle State Tracking** (never queued behind terminal
   PTY/input batching).
2. **Strict Separation of Logical Visibility (`visible`) from Rendering
   Occlusion (`occluded`)**.
3. **Self-Healing OS State Reconciliation** on every `Toggle`.
4. **Atomic Platform Show/Hide Primitives** behind `display::window::Window`.

### 5.1 State Ownership (`focus::FocusState` on `Display`)

Remove the process-global `static LOST_FOCUS: Mutex<Option<Instant>>` from
`global_hotkey.rs`. Focus state and focus-loss timestamps are encapsulated in
`commandspace/src/focus.rs` (`FocusState`) and owned per-window by `Display`:

```rust
pub struct FocusState {
    /// Whether the window currently holds OS keyboard focus (`WindowEvent::Focused`).
    pub is_focused: bool,
    /// Timestamp of the most recent focus loss not yet consumed by a toggle/reinitialize check.
    last_focus_lost_at: Option<Instant>,
    /// True when a `Focused(false)` auto-hid the window via `hide_on_focus_lost`.
    auto_hidden_by_focus_loss: bool,
}
```

`Display` owns:
- `pub visible: bool` — logical visibility intent (`true` after `show()`,
  `false` after `hide()`).
- `pub focus: FocusState` — authoritative focus and focus-loss timing.
- `WindowContext::occluded: bool` — strictly a **rendering gate** (skips OpenGL
  `draw()` while `true`; reset to `false` inside `show()`).

### 5.2 Immediate Lifecycle Events vs. Batched Input Events

`WindowContext::handle_event` flushes `event_queue` immediately upon receiving
`WindowEvent::Focused` or `WindowEvent::Occluded` (instead of waiting for
`AboutToWait`), never leaving focus or occlusion transitions sitting behind
unflushed events when a `GlobalWindowAction` runs on `proxy_wake_up`:

```
Processor::window_event -> WindowContext::handle_event (flush_immediately)
  ├─► WindowEvent::Focused(is_focused)  ──▶ Apply immediately to FocusState,
  │                                         auto-hide if hide_on_focus_lost,
  │                                         sync_window_level, update IME/cursor
  ├─► WindowEvent::Occluded(occluded)   ──▶ Update `*self.ctx.occluded = occluded` ONLY
  │                                         (tail of `handle_event` requests redraw when
  │                                          `!occluded && dirty`; NEVER call `display.hide()`)
  └─► Input / Resize / IME events       ──▶ Batch in `event_queue` until AboutToWait
```

### 5.3 Self-Healing `Toggle` Algorithm (`focus.rs`)

Before deciding whether `Toggle` should show or hide, `WindowContext::window_snapshot()`
combines tracked `Display` state with live OS window queries (`Window::is_visible()`,
`Window::has_focus()`), and passes the `WindowSnapshot` to pure decision helpers
in `focus.rs` (`decide_toggle`, `decide_reinitialize_show`):

```rust
impl WindowSnapshot {
    pub fn effectively_visible(self) -> bool {
        self.tracked_visible && self.os_visible.unwrap_or(true)
    }

    pub fn effectively_focused(self) -> bool {
        self.tracked_focused || self.os_focused
    }
}

pub fn decide_toggle(
    snapshot: WindowSnapshot,
    focus: &mut FocusState,
    ignore_duration: Duration,
    now: Instant,
) -> ToggleDecision {
    let recent = focus.take_recent_focus_loss(now, ignore_duration);

    if snapshot.effectively_visible() {
        if snapshot.effectively_focused() || recent.within_ignore_window {
            ToggleDecision::Hide
        } else {
            ToggleDecision::Show
        }
    } else if recent.auto_hidden {
        ToggleDecision::Hide
    } else {
        ToggleDecision::Show
    }
}
```

Why this is self-healing:
- If the OS ever hides or drops the window behind our back
  (`window.is_visible() == Some(false)`), `effectively_visible()` returns
  `false` even if `display.visible` was `true`, so the very next `Toggle`
  returns `ToggleDecision::Show`.
- `effectively_focused()` uses `tracked_focused || os_focused` so that if a
  hotkey triggers before AppKit delivers `Focused(false)` (or right after
  activation before `Focused(true)` arrives), a visible focused panel still
  dismisses cleanly (`ToggleDecision::Hide`) instead of bouncing back via `Show`.
- `on_focus_gained(was_visible)` only clears pending focus-loss markers when
  `was_visible` is `true`, and `on_focus_lost` never clears
  `auto_hidden_by_focus_loss` until `take_recent_focus_loss` or explicit `show()`.
- Consuming `last_focus_lost_at.take()` and `auto_hidden_by_focus_loss` guarantees
  that the ignore window can suppress at most **one** `Toggle` press and never
  blocks a second press.

### 5.4 Platform Window Primitives (`display/window.rs`)

#### 1. macOS Panel Initialization (`Window::initialize_platform_window_handle`)

Configure the `NSPanel` so AppKit never orders it in or out automatically:

```rust
let ns_window = appkit_window(window).expect("NSView has no window");

let behavior = NSWindowCollectionBehavior::CanJoinAllSpaces
    | NSWindowCollectionBehavior::Stationary
    | NSWindowCollectionBehavior::FullScreenAuxiliary
    | NSWindowCollectionBehavior::IgnoresCycle;

ns_window.setCollectionBehavior(behavior);
ns_window.setHasShadow(false);
ns_window.setLevel(NSStatusWindowLevel);

// CommandSpace manages panel visibility explicitly:
// 1. Keep the panel out of NSApplication's hide set so `app.hide` / `app.unhide`
//    only transfers application activation.
// 2. Disable NSPanel's default `hidesOnDeactivate = YES` so AppKit neither
//    orders the panel out on deactivation nor blocks `orderFront` while the
//    application is activating.
ns_window.setCanHide(false);
ns_window.setHidesOnDeactivate(false);
```

#### 2. Atomic Show & Focus (`Window::set_visible(true)`)

On macOS, showing the panel must unhide the app, force-activate it ignoring
other apps, order the panel front and key, and then synchronize its window
level against any overlapping system prompts:

```rust
#[cfg(target_os = "macos")]
{
    let mtm = MainThreadMarker::new().expect("set_visible must be called on main thread");
    let app = NSApplication::sharedApplication(mtm);
    if app.isHidden() {
        app.unhide(None);
    }
    // `NSApp.activate()` (macOS 14+) is cooperative and is ignored whenever
    // another app is frontmost. Force activation so the hotkey/tray summon
    // always succeeds.
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
}

self.window.set_visible(true);

#[cfg(target_os = "macos")]
if let Some(ns_window) = appkit_window(&*self.window) {
    ns_window.makeKeyAndOrderFront(None);
    ns_window.orderFrontRegardless();
}

self.window.focus_window();

#[cfg(target_os = "macos")]
self.sync_window_level(true);
```

And inside `WindowContext::show()`:
- Clear `self.occluded = false` and request a redraw if `self.dirty` so the
  panel never waits on a delayed `WindowEvent::Occluded(false)` to paint its
  first frame after being unhidden.

#### 3. Atomic Hide & Focus Handback (`Window::set_visible(false)`)

When hiding the panel:

```rust
self.window.set_visible(false); // calls `ns_window.orderOut(None)` on macOS

#[cfg(target_os = "macos")]
{
    let mtm = MainThreadMarker::new().expect("set_visible must be called on main thread");
    let app = NSApplication::sharedApplication(mtm);
    // Only hide NSApplication when CommandSpace is currently the active app:
    // hiding the active app makes macOS hand activation back to whichever app
    // was frontmost before CommandSpace was summoned. When CommandSpace is
    // already inactive (e.g. `hide_on_focus_lost` after the user clicked
    // another app), that other app already owns focus.
    if app.isActive() {
        app.hide(None);
    }
}
```

#### 4. Existing-Window `EventType::CreateWindow`

In `Processor::proxy_wake_up` (`event.rs:448-455`), when `EventType::CreateWindow`
is received while `self.windows` is non-empty, call `window_context.show()`
(plus `poll::schedule_all`) rather than `window.display.window.focus()`, so
`CreateWindow` can also summon a hidden window.

---

## 6. End-to-End Sequence Traces

### 6.1 Summon via Global Hotkey or Tray Menu (`Hidden → ShownFocused`)

1. User presses `Cmd+Space` (or clicks **toggle** in the tray menu) while
   another application (e.g. Safari, possibly in a native fullscreen Space) is
   active.
2. `global_hotkey` (or `global_tray`) sends
   `EventType::Global(GlobalWindowAction::Toggle)` through `EventLoopProxy`.
3. `Processor::proxy_wake_up` calls `window_context.toggle(ignore_duration)`.
4. `effectively_visible()` is `false` and `recent.auto_hidden` is `false` → calls `window_context.show()`.
5. `Window::set_visible(true)`:
   - Calls `app.unhide(None)` if `app.isHidden()`.
   - Calls `app.activateIgnoringOtherApps(true)`.
   - Calls `self.window.set_visible(true)`, `ns_window.makeKeyAndOrderFront(None)`,
     and `ns_window.orderFrontRegardless()`.
   - Calls `self.sync_window_level(true)`, setting `NSStatusWindowLevel` (`25`)
     (or yielding below an overlapping system prompt).
6. `WindowContext::show()` resets `self.occluded = false`, surfaces the tab bar
   if `pending_notifications` was set, and `Processor` schedules
   `Poll::SystemPrompt`.
7. AppKit delivers `windowDidBecomeKey:` → `WindowEvent::Focused(true)` →
   `display.focus.on_focus_gained(visible)`.

### 6.2 Dismiss via Global Hotkey (`ShownFocused → Hidden`)

1. While typing in CommandSpace, user presses `Cmd+Space`.
2. **Case A (macOS Carbon hotkey, no focus steal):** `Global(Toggle)` arrives
   while `effectively_visible() == true` and `effectively_focused() == true`.
   Decision is `ToggleDecision::Hide` → `display.hide()` runs:
   - `ns_window.orderOut(None)` removes the panel from the screen.
   - `app.isActive()` is `true`, so `app.hide(None)` deactivates CommandSpace
     and macOS restores focus to Safari.
   - Next tick of `Poll::SystemPrompt` sees `!display.visible` and unschedules
     itself.
3. **Case B (Platform where hotkey or tray click steals focus first):**
   - `WindowEvent::Focused(false)` fires first: records
     `last_focus_lost_at = Some(now)`.
   - If `hide_on_focus_lost == true`, immediately calls `hide()` and sets
     `auto_hidden_by_focus_loss = true`. When `Global(Toggle)` arrives `<200ms`
     later, `recent.auto_hidden` is `true`, so `Toggle` keeps the window `Hidden`.
   - If `hide_on_focus_lost == false`, the window transitions to
     `ShownUnfocused` and drops to `NSFloatingWindowLevel`. When
     `Global(Toggle)` arrives `<200ms` later,
     `recent.within_ignore_window` is `true`, so `Toggle` returns `Hide`.

### 6.3 System Permission Prompt While Focused

1. User runs a command in CommandSpace that triggers a macOS permission dialog
   from `SecurityAgent` or `universalAccessAuthWarn` at `layer = 0`.
2. Within `<= 1s`, `Poll::SystemPrompt` runs `macos::window_level::sync(ns_window, true)`.
3. `find_overlapping_prompt` detects the prompt intersecting the panel's bounds.
4. `sync` drops the panel's level from `NSStatusWindowLevel` (`25`) to
   `prompt.layer` (`0`) and calls
   `orderWindow_relativeTo(NSWindowOrderingMode::Below, prompt.window_id)`.
5. Even if the prompt covers the panel, `WindowEvent::Occluded(true)` only pauses
   rendering (`self.occluded = true`); it never hides the panel or deactivates
   the app.
6. User answers the prompt; the prompt window closes.
7. On the next `Poll::SystemPrompt` tick (or focus event),
   `find_overlapping_prompt` returns `None`, and `sync` restores
   `NSStatusWindowLevel` (`25`) and calls `orderFrontRegardless()`.

---

## 7. Summary of Required Code Changes

| File | Change |
| :--- | :--- |
| [`commandspace/src/focus.rs`](../commandspace/src/focus.rs) | New module owning `FocusState`, `WindowSnapshot`, `ToggleDecision`, `decide_toggle`, `decide_reinitialize_show`, and unit tests covering the toggle state machine. |
| [`commandspace/src/main.rs`](../commandspace/src/main.rs) | Declare `mod focus;`. |
| [`commandspace/src/display/window.rs`](../commandspace/src/display/window.rs) | 1. Call `ns_window.setHidesOnDeactivate(false)` in `initialize_platform_window_handle`.<br>2. In `set_visible(true)`, call `app.activateIgnoringOtherApps(true)` instead of cooperative `app.activate()`, followed by `makeKeyAndOrderFront(None)` and `orderFrontRegardless()`.<br>3. In `set_visible(false)`, only call `app.hide(None)` when `app.isActive()`. |
| [`commandspace/src/display/mod.rs`](../commandspace/src/display/mod.rs) | Replace `is_focused: bool` and global `LOST_FOCUS` with per-window `focus: FocusState` on `Display`, clearing pending focus loss in `Display::show()`. |
| [`commandspace/src/window_context.rs`](../commandspace/src/window_context.rs) | 1. Add `window_snapshot()`, `toggle()`, and `decide_reinitialize()`.<br>2. Reset `self.occluded = false` and request redraw when dirty in `WindowContext::show()`.<br>3. Flush `event_queue` immediately on `WindowEvent::Focused` and `WindowEvent::Occluded`. |
| [`commandspace/src/event.rs`](../commandspace/src/event.rs) | 1. In `WindowEvent::Occluded(occluded)`, stop calling `self.ctx.display().hide()`; only update `*self.ctx.occluded = occluded`.<br>2. In `WindowEvent::Focused`, update `display.focus.on_focus_gained(visible)` / `on_focus_lost(...)` and auto-hide when returned `true`.<br>3. In `EventType::CreateWindow` when a window already exists, call `window_context.show()` + `poll::schedule_all`.<br>4. Route `GlobalWindowAction::Toggle` and `Reinitialize` through `WindowContext`. |
| [`commandspace/src/global_hotkey.rs`](../commandspace/src/global_hotkey.rs) | Remove `pub static LOST_FOCUS: Mutex<Option<Instant>>`. |
