//! Periodic checks that run only while a window is visible.
//!
//! Polls exist for state the window server reports through no event, so the only way to notice a
//! change is to look. They start when a window appears and retire themselves as soon as it is
//! hidden, so a hidden window costs nothing and a visible one costs one wakeup per interval.

use std::time::Duration;

use winit::window::WindowId;

use crate::event::{Event, EventType};
use crate::scheduler::{Scheduler, TimerId, Topic};

/// A check that only has an effect while its window is on screen.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Poll {
    /// Keep the panel below a system permission prompt it would otherwise hide.
    #[cfg(target_os = "macos")]
    SystemPrompt,
}

impl Poll {
    /// Every poll a visible window runs.
    pub fn all() -> &'static [Self] {
        #[cfg(target_os = "macos")]
        {
            &[Self::SystemPrompt]
        }
        #[cfg(not(target_os = "macos"))]
        {
            &[]
        }
    }

    /// How often the check runs.
    ///
    /// This is the latency to react to a change, so it stays as coarse as the feature allows.
    pub fn interval(self) -> Duration {
        match self {
            // A permission prompt stays on screen until it is answered.
            #[cfg(target_os = "macos")]
            Self::SystemPrompt => Duration::from_secs(1),
        }
    }

    pub fn timer_id(self, window_id: WindowId) -> TimerId {
        TimerId::new(Topic::Poll(self), window_id)
    }
}

/// Start every poll that isn't already running for this window.
pub fn schedule_all(scheduler: &mut Scheduler, window_id: WindowId) {
    for &poll in Poll::all() {
        let timer_id = poll.timer_id(window_id);
        if !scheduler.scheduled(timer_id) {
            let event = Event::new(EventType::Poll(poll), window_id);
            scheduler.schedule(event, poll.interval(), true, timer_id);
        }
    }
}
