//! Multi-tab terminal management.

use std::error::Error;
#[cfg(not(windows))]
use std::os::unix::io::{AsRawFd, RawFd};
use std::sync::Arc;
use std::time::Instant;

use log::info;
use winit::window::WindowId;

use alacritty_terminal::event::Event as TerminalEvent;
use alacritty_terminal::event_loop::{EventLoop as PtyEventLoop, Msg, Notifier};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::Term;
use alacritty_terminal::tty;

use crate::config::AlacrittyConfig;
use crate::display::SizeInfo;
use crate::event::{EventLoopProxy, EventProxy, InlineSearchState, Mouse, SearchState};

/// Identifier for a single tab within a window.
pub type TabId = usize;

/// Operations requested from input processing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabOp {
    Create,
    Close,
    CloseAt(usize),
    SelectNext,
    SelectPrev,
    Select(usize),
}

/// Hit-testing rectangle for a tab in the top tab bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TabRect {
    pub tab_index: usize,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub close_x: f32,
    pub close_y: f32,
    pub close_width: f32,
    pub close_height: f32,
}

impl TabRect {
    pub fn contains_tab(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }

    pub fn contains_close(&self, x: f32, y: f32) -> bool {
        x >= self.close_x
            && x < self.close_x + self.close_width
            && y >= self.close_y
            && y < self.close_y + self.close_height
    }
}

/// Header metadata for rendering a tab in the top tab bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabHeader {
    pub pinned: bool,
    pub pending_notification: bool,
    pub title: String,
}

/// A single tab holding terminal state, PTY process, and search/mouse state.
pub struct Tab {
    pub id: TabId,
    pub terminal: Arc<FairMutex<Term<EventProxy>>>,
    pub notifier: Notifier,
    #[cfg(not(windows))]
    pub master_fd: RawFd,
    #[cfg(not(windows))]
    pub shell_pid: u32,
    pub title: String,
    pub preserve_title: bool,
    pub search_state: SearchState,
    pub inline_search_state: InlineSearchState,
    pub cursor_blink_timed_out: bool,
    pub prev_bell_cmd: Option<Instant>,
    pub mouse: Mouse,
    pub pinned: bool,
    /// Whether the tab is the target of a notification that has not been viewed yet.
    pub pending_notification: bool,
    pub dirty: bool,
}

struct PtySession {
    terminal: Arc<FairMutex<Term<EventProxy>>>,
    notifier: Notifier,
    #[cfg(not(windows))]
    master_fd: RawFd,
    #[cfg(not(windows))]
    shell_pid: u32,
}

impl Tab {
    /// Helper to spawn a new PTY session and IO event loop.
    fn spawn_session(
        id: TabId,
        window_id: WindowId,
        config: &AlacrittyConfig,
        size_info: &SizeInfo,
        proxy: EventLoopProxy,
        shell_override: Option<crate::config::types::Program>,
    ) -> Result<PtySession, Box<dyn Error>> {
        let mut pty_config = config.pty_config();
        if let Some(program) = shell_override {
            pty_config.shell = Some(program.into());
        }
        let event_proxy = EventProxy::new(proxy, window_id, id);

        let terminal = Term::new(config.term_options(), size_info, event_proxy.clone());
        let terminal = Arc::new(FairMutex::new(terminal));

        let pty = tty::new(&pty_config, (*size_info).into(), window_id.into_raw() as u64)?;

        #[cfg(not(windows))]
        let master_fd = pty.file().as_raw_fd();
        #[cfg(not(windows))]
        let shell_pid = pty.child().id();

        let event_loop = PtyEventLoop::new(
            Arc::clone(&terminal),
            event_proxy.clone(),
            pty,
            pty_config.drain_on_exit,
            config.debug.ref_test,
        )?;

        let loop_tx = event_loop.channel();
        let _io_thread = event_loop.spawn();

        if config.cursor.style().blinking {
            event_proxy.send_event(TerminalEvent::CursorBlinkingChange.into());
        }

        Ok(PtySession {
            terminal,
            notifier: Notifier(loop_tx),
            #[cfg(not(windows))]
            master_fd,
            #[cfg(not(windows))]
            shell_pid,
        })
    }

    /// Create a new tab and start its PTY I/O loop.
    pub fn new(
        id: TabId,
        window_id: WindowId,
        config: &AlacrittyConfig,
        size_info: &SizeInfo,
        proxy: EventLoopProxy,
        pinned: bool,
    ) -> Result<Self, Box<dyn Error>> {
        Self::new_with_command(id, window_id, config, size_info, proxy, pinned, None)
    }

    /// Create a new tab running an optional command override instead of the default shell.
    pub fn new_with_command(
        id: TabId,
        window_id: WindowId,
        config: &AlacrittyConfig,
        size_info: &SizeInfo,
        proxy: EventLoopProxy,
        pinned: bool,
        shell_override: Option<crate::config::types::Program>,
    ) -> Result<Self, Box<dyn Error>> {
        info!("Creating tab {id} (pinned: {pinned})");
        let session = Self::spawn_session(id, window_id, config, size_info, proxy, shell_override)?;
        let title = config.window.identity.title.clone();

        Ok(Self {
            id,
            terminal: session.terminal,
            notifier: session.notifier,
            #[cfg(not(windows))]
            master_fd: session.master_fd,
            #[cfg(not(windows))]
            shell_pid: session.shell_pid,
            title,
            preserve_title: false,
            search_state: Default::default(),
            inline_search_state: Default::default(),
            cursor_blink_timed_out: false,
            prev_bell_cmd: None,
            mouse: Default::default(),
            pinned,
            pending_notification: false,
            dirty: true,
        })
    }

    /// Replace the PTY with a fresh instance (for reinitialization).
    pub fn replace_pty(
        &mut self,
        window_id: WindowId,
        config: &AlacrittyConfig,
        size_info: &SizeInfo,
        proxy: EventLoopProxy,
    ) -> Result<(), Box<dyn Error>> {
        self.shutdown();
        let session = Self::spawn_session(self.id, window_id, config, size_info, proxy, None)?;

        self.terminal = session.terminal;
        #[cfg(not(windows))]
        {
            self.master_fd = session.master_fd;
            self.shell_pid = session.shell_pid;
        }
        self.notifier = session.notifier;
        self.cursor_blink_timed_out = false;
        self.prev_bell_cmd = None;
        self.inline_search_state = Default::default();
        self.search_state = Default::default();
        self.mouse = Default::default();
        self.dirty = true;
        if !self.preserve_title {
            self.title = config.window.identity.title.clone();
        }

        Ok(())
    }

    /// Shut down the PTY process.
    pub fn shutdown(&mut self) {
        let _ = self.notifier.0.send(Msg::Shutdown);
    }

    /// Display title for the tab bar.
    pub fn display_title(&self) -> &str {
        let title = self.title.trim();
        if title.is_empty() { "Commandspace" } else { title }
    }

    /// Header metadata for tab bar rendering.
    pub fn header(&self) -> TabHeader {
        TabHeader {
            pinned: self.pinned,
            pending_notification: self.pending_notification,
            title: self.display_title().to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tab_rect_hit_testing() {
        let rect = TabRect {
            tab_index: 0,
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 36.0,
            close_x: 12.0,
            close_y: 9.0,
            close_width: 18.0,
            close_height: 18.0,
        };

        // Tab area hit tests
        assert!(rect.contains_tab(50.0, 18.0));
        assert!(rect.contains_tab(0.0, 0.0));
        assert!(rect.contains_tab(199.9, 35.9));
        assert!(!rect.contains_tab(200.0, 18.0));
        assert!(!rect.contains_tab(50.0, 36.0));
        assert!(!rect.contains_tab(-1.0, 10.0));

        // Close button hit tests
        assert!(rect.contains_close(15.0, 15.0));
        assert!(rect.contains_close(12.0, 9.0));
        assert!(rect.contains_close(29.9, 26.9));
        assert!(!rect.contains_close(30.0, 15.0));
        assert!(!rect.contains_close(10.0, 15.0));
        assert!(!rect.contains_close(15.0, 27.0));
    }
}
