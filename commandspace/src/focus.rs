use std::time::{Duration, Instant};

/// Per-window focus tracking and recent focus-loss state for global toggle coordination.
#[derive(Debug, Default)]
pub struct FocusState {
    /// Whether the window currently holds OS keyboard focus (`WindowEvent::Focused`).
    pub is_focused: bool,
    /// Timestamp of the most recent focus loss not yet consumed by a toggle/reinitialize check.
    last_focus_lost_at: Option<Instant>,
    /// True when a `Focused(false)` auto-hid the window via `hide_on_focus_lost`.
    auto_hidden_by_focus_loss: bool,
}

/// Recent focus-loss metadata consumed by toggle / reinitialize decisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecentFocusLoss {
    /// A `Focused(false)` arrived within `lost_focus_ignore_duration`.
    pub within_ignore_window: bool,
    /// A recent focus loss (within `lost_focus_ignore_duration`) auto-hid the window via
    /// `hide_on_focus_lost`.
    pub auto_hidden: bool,
}

/// Point-in-time combination of internally tracked state and live OS window queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowSnapshot {
    pub tracked_visible: bool,
    pub tracked_focused: bool,
    /// OS-reported visibility (`window.is_visible()`), if supported on this platform.
    pub os_visible: Option<bool>,
    /// OS-reported focus (`window.has_focus()`).
    pub os_focused: bool,
}

/// Resulting action from `GlobalWindowAction::Toggle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToggleDecision {
    Show,
    Hide,
}

impl WindowSnapshot {
    /// Reconcile tracked visibility with live OS visibility so an external or
    /// failed-activation hide never leaves the app stuck thinking it is visible.
    #[inline]
    pub fn effectively_visible(self) -> bool {
        self.tracked_visible && self.os_visible.unwrap_or(true)
    }

    /// Reconcile tracked focus with live OS focus for visible windows.
    ///
    /// Uses logical OR so that if a global hotkey steals OS focus just before AppKit/winit
    /// delivers `WindowEvent::Focused(false)`, a dismiss toggle still sees the window as
    /// focused rather than accidentally re-showing it.
    #[inline]
    pub fn effectively_focused(self) -> bool {
        self.tracked_focused || self.os_focused
    }
}

impl FocusState {
    /// Record that the window gained OS focus.
    ///
    /// Only clears pending focus-loss markers when the window is logically visible; transient
    /// `Focused(true)` bounces emitted by AppKit while hiding must not erase an auto-hide marker
    /// before the global toggle arrives.
    pub fn on_focus_gained(&mut self, was_visible: bool) {
        self.is_focused = true;
        if was_visible {
            self.clear_pending_focus_loss();
        }
    }

    /// Record that the window lost OS focus. Returns `true` when `hide_on_focus_lost`
    /// should immediately dismiss the currently visible window.
    pub fn on_focus_lost(
        &mut self,
        now: Instant,
        was_visible: bool,
        hide_on_focus_lost: bool,
    ) -> bool {
        self.is_focused = false;
        self.last_focus_lost_at = Some(now);
        let should_auto_hide = hide_on_focus_lost && was_visible;
        if should_auto_hide {
            self.auto_hidden_by_focus_loss = true;
        }
        should_auto_hide
    }

    /// Clear any unconsumed focus-loss timestamp (e.g. when explicitly showing the window).
    pub fn clear_pending_focus_loss(&mut self) {
        self.last_focus_lost_at = None;
        self.auto_hidden_by_focus_loss = false;
    }

    /// Consume and classify the most recent focus loss against `ignore_duration`.
    pub fn take_recent_focus_loss(
        &mut self,
        now: Instant,
        ignore_duration: Duration,
    ) -> RecentFocusLoss {
        let within_ignore_window = self
            .last_focus_lost_at
            .take()
            .is_some_and(|at| now.saturating_duration_since(at) <= ignore_duration);
        let auto_hidden =
            std::mem::take(&mut self.auto_hidden_by_focus_loss) && within_ignore_window;
        RecentFocusLoss { within_ignore_window, auto_hidden }
    }
}

/// Decide whether `GlobalWindowAction::Toggle` should show/focus or hide the window.
pub fn decide_toggle(
    snapshot: WindowSnapshot,
    focus: &mut FocusState,
    ignore_duration: Duration,
    now: Instant,
) -> ToggleDecision {
    let recent = focus.take_recent_focus_loss(now, ignore_duration);

    let decision = if snapshot.effectively_visible() {
        // Dismiss a visible focused window, or one that only just lost focus to this hotkey.
        if snapshot.effectively_focused() || recent.within_ignore_window {
            ToggleDecision::Hide
        } else {
            ToggleDecision::Show
        }
    } else if recent.auto_hidden {
        // `hide_on_focus_lost` already dismissed the window on this hotkey press.
        ToggleDecision::Hide
    } else {
        ToggleDecision::Show
    };

    log::debug!("Toggle decision: snapshot={snapshot:?}, recent={recent:?}, decision={decision:?}");
    decision
}

/// Decide whether `GlobalWindowAction::Reinitialize` should also show/focus the window.
pub fn decide_reinitialize_show(
    snapshot: WindowSnapshot,
    focus: &mut FocusState,
    ignore_duration: Duration,
    now: Instant,
) -> bool {
    let recent = focus.take_recent_focus_loss(now, ignore_duration);
    !snapshot.effectively_visible()
        || (!snapshot.effectively_focused() && !recent.within_ignore_window)
}

#[cfg(test)]
mod tests {
    use super::*;

    const IGNORE: Duration = Duration::from_millis(150);

    fn snap(
        tracked_visible: bool,
        tracked_focused: bool,
        os_visible: Option<bool>,
        os_focused: bool,
    ) -> WindowSnapshot {
        WindowSnapshot { tracked_visible, tracked_focused, os_visible, os_focused }
    }

    #[test]
    fn toggle_shows_when_hidden() {
        let mut focus = FocusState::default();
        let now = Instant::now();
        let decision =
            decide_toggle(snap(false, false, Some(false), false), &mut focus, IGNORE, now);
        assert_eq!(decision, ToggleDecision::Show);
    }

    #[test]
    fn toggle_hides_when_visible_and_focused() {
        let mut focus = FocusState { is_focused: true, ..Default::default() };
        let now = Instant::now();
        let decision = decide_toggle(snap(true, true, Some(true), true), &mut focus, IGNORE, now);
        assert_eq!(decision, ToggleDecision::Hide);
    }

    #[test]
    fn toggle_raises_visible_unfocused_window_after_ignore_window() {
        let mut focus = FocusState::default();
        let t0 = Instant::now();
        assert!(!focus.on_focus_lost(t0, true, false));

        let later = t0 + IGNORE + Duration::from_millis(10);
        let decision =
            decide_toggle(snap(true, false, Some(true), false), &mut focus, IGNORE, later);
        assert_eq!(decision, ToggleDecision::Show);
    }

    #[test]
    fn toggle_hides_visible_window_when_hotkey_stole_focus_recently() {
        let mut focus = FocusState::default();
        let t0 = Instant::now();
        assert!(!focus.on_focus_lost(t0, true, false));

        let soon = t0 + Duration::from_millis(20);
        let decision =
            decide_toggle(snap(true, false, Some(true), false), &mut focus, IGNORE, soon);
        assert_eq!(decision, ToggleDecision::Hide);

        // Focus-loss timestamp is consumed, so a second immediate press shows again.
        let decision_next =
            decide_toggle(snap(false, false, Some(false), false), &mut focus, IGNORE, soon);
        assert_eq!(decision_next, ToggleDecision::Show);
    }

    #[test]
    fn toggle_stays_hidden_when_auto_hidden_by_recent_focus_loss() {
        let mut focus = FocusState::default();
        let t0 = Instant::now();
        assert!(focus.on_focus_lost(t0, true, true));

        let soon = t0 + Duration::from_millis(20);
        let first = decide_toggle(snap(false, false, Some(false), false), &mut focus, IGNORE, soon);
        assert_eq!(first, ToggleDecision::Hide);

        // Subsequent press brings the window back.
        let second =
            decide_toggle(snap(false, false, Some(false), false), &mut focus, IGNORE, soon);
        assert_eq!(second, ToggleDecision::Show);
    }

    #[test]
    fn toggle_stays_hidden_when_focus_regained_while_hidden_before_toggle() {
        let mut focus = FocusState::default();
        let t0 = Instant::now();
        assert!(focus.on_focus_lost(t0, true, true));

        // Transient `Focused(true)` arriving after `hide()` must not wipe the auto-hide marker.
        focus.on_focus_gained(false);

        let soon = t0 + Duration::from_millis(20);
        assert_eq!(
            decide_toggle(snap(false, true, Some(false), false), &mut focus, IGNORE, soon),
            ToggleDecision::Hide,
        );
    }

    #[test]
    fn second_focus_lost_while_hidden_preserves_auto_hidden_marker() {
        let mut focus = FocusState::default();
        let t0 = Instant::now();
        assert!(focus.on_focus_lost(t0, true, true));
        assert!(!focus.on_focus_lost(t0 + Duration::from_millis(5), false, true));

        let soon = t0 + Duration::from_millis(20);
        assert_eq!(
            decide_toggle(snap(false, false, Some(false), false), &mut focus, IGNORE, soon),
            ToggleDecision::Hide,
        );
    }

    #[test]
    fn toggle_shows_after_explicit_hide_even_with_hide_on_focus_lost() {
        let mut focus = FocusState::default();
        let t0 = Instant::now();
        // Explicit hide already set `visible = false` before `Focused(false)` arrived.
        assert!(!focus.on_focus_lost(t0, false, true));

        let soon = t0 + Duration::from_millis(20);
        let decision =
            decide_toggle(snap(false, false, Some(false), false), &mut focus, IGNORE, soon);
        assert_eq!(decision, ToggleDecision::Show);
    }

    #[test]
    fn toggle_heals_stale_tracked_visibility_when_os_reports_hidden() {
        let mut focus = FocusState::default();
        let t0 = Instant::now();
        // Tracked state thinks the window is visible, but OS reports `is_visible() == Some(false)`
        // and focus loss happened recently: must recover by showing rather than trapping hidden.
        assert!(!focus.on_focus_lost(t0, true, false));
        let soon = t0 + Duration::from_millis(20);
        let decision =
            decide_toggle(snap(true, false, Some(false), false), &mut focus, IGNORE, soon);
        assert_eq!(decision, ToggleDecision::Show);
    }

    #[test]
    fn toggle_dismisses_when_os_resigned_before_focus_event_arrived() {
        let mut focus = FocusState { is_focused: true, ..Default::default() };
        let now = Instant::now();
        // `tracked_focused` is still true while `os_focused` already flipped false in AppKit:
        // dismiss should win instead of bouncing back via Show.
        let decision = decide_toggle(snap(true, true, Some(true), false), &mut focus, IGNORE, now);
        assert_eq!(decision, ToggleDecision::Hide);
    }

    #[test]
    fn wayland_none_os_visible_falls_back_to_tracked_state() {
        let mut focus = FocusState { is_focused: true, ..Default::default() };
        let now = Instant::now();
        assert_eq!(
            decide_toggle(snap(true, true, None, true), &mut focus, IGNORE, now),
            ToggleDecision::Hide,
        );
        assert_eq!(
            decide_toggle(snap(false, false, None, false), &mut focus, IGNORE, now),
            ToggleDecision::Show,
        );
    }

    #[test]
    fn reinitialize_shows_unless_already_focused_or_recently_lost_focus() {
        let mut focus = FocusState::default();
        let t0 = Instant::now();
        assert!(decide_reinitialize_show(
            snap(false, false, Some(false), false),
            &mut focus,
            IGNORE,
            t0,
        ));

        assert!(!decide_reinitialize_show(
            snap(true, true, Some(true), true),
            &mut focus,
            IGNORE,
            t0,
        ));

        assert!(!focus.on_focus_lost(t0, true, false));
        assert!(!decide_reinitialize_show(
            snap(true, false, Some(true), false),
            &mut focus,
            IGNORE,
            t0 + Duration::from_millis(10),
        ));
    }
}
