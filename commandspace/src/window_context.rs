//! Terminal window context.

use std::error::Error;
use std::fs::File;
use std::io::Write;
use std::mem;
use std::rc::Rc;

#[cfg(all(feature = "x11", not(any(target_os = "macos", windows))))]
use glutin::platform::x11::X11GlConfigExt;
use serde_json as json;
use winit::event::{ElementState, Modifiers, MouseButton, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::raw_window_handle::HasDisplayHandle;
use winit::window::WindowId;

use alacritty_terminal::event::{Event as TerminalEvent, OnResize};
use alacritty_terminal::event_loop::Notifier;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::Direction;
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Term, TermMode};

use std::time::{Duration, Instant};

use crate::cli::WindowOptions;
use crate::clipboard::Clipboard;
use crate::config::AlacrittyConfig;
use crate::display::Display;
use crate::display::SizeInfo;
use crate::display::window::Window;
use crate::event::{
    ActionContext, Event, EventLoopProxy, EventProxy, EventType, SearchState, TouchPurpose,
    WinitEvent,
};
use crate::focus::{self, ToggleDecision, WindowSnapshot};
use crate::message_bar::MessageBuffer;
use crate::scheduler::{Scheduler, TimerId, Topic};
use crate::tab::{Tab, TabId, TabOp, TabRect};
use crate::{input, renderer};

/// Event context for one individual Alacritty window.
pub struct WindowContext {
    pub message_buffer: MessageBuffer,
    pub display: Display,
    pub dirty: bool,
    event_queue: Vec<WinitEvent>,
    pub tabs: Vec<Tab>,
    pub active_tab_index: usize,
    pub next_tab_id: usize,
    pub tab_rects: Vec<TabRect>,
    pub hovered_tab: Option<usize>,
    pub hovered_close: Option<usize>,
    pub tab_bar_hovered: bool,
    pub tab_bar_visible_until: Option<Instant>,
    /// Notifications arrived while the window was hidden and have not been surfaced yet.
    pub pending_notifications: bool,
    pub proxy: EventLoopProxy,
    modifiers: Modifiers,
    touch: TouchPurpose,
    occluded: bool,
    config: Rc<AlacrittyConfig>,
}

impl WindowContext {
    /// Create initial window context that does bootstrapping the graphics API we're going to use.
    pub fn initial(
        event_loop: &dyn ActiveEventLoop,
        proxy: EventLoopProxy,
        config: Rc<AlacrittyConfig>,
        mut options: WindowOptions,
        shell_override: Option<crate::config::types::Program>,
    ) -> Result<Self, Box<dyn Error>> {
        let raw_display_handle = event_loop.display_handle().unwrap().as_raw();

        let identity = config.window.identity.clone();

        // Windows has different order of GL platform initialization compared to any other platform;
        // it requires the window first.
        #[cfg(windows)]
        let window = Window::new(event_loop, &config, &identity, &mut options)?;
        #[cfg(windows)]
        let raw_window_handle = Some(window.raw_window_handle());

        #[cfg(not(windows))]
        let raw_window_handle = None;

        let gl_display = renderer::platform::create_gl_display(
            raw_display_handle,
            raw_window_handle,
            config.debug.prefer_egl,
        )?;
        let gl_config = renderer::platform::pick_gl_config(&gl_display, raw_window_handle)?;

        #[cfg(not(windows))]
        let window = Window::new(
            event_loop,
            &config,
            &identity,
            &mut options,
            #[cfg(all(feature = "x11", not(any(target_os = "macos", windows))))]
            gl_config.x11_visual(),
        )?;

        // Create context.
        let gl_context =
            renderer::platform::create_gl_context(&gl_display, &gl_config, raw_window_handle)?;

        let display = Display::new(window, gl_context, &config)?;

        Self::new(display, config, options, proxy, shell_override)
    }

    /// Create additional context with the graphics platform other windows are using.
    pub fn additional(
        gl_config: &glutin::config::Config,
        event_loop: &dyn ActiveEventLoop,
        proxy: EventLoopProxy,
        config: Rc<AlacrittyConfig>,
        shell_override: Option<crate::config::types::Program>,
    ) -> Result<Self, Box<dyn Error>> {
        use glutin::display::GetGlDisplay;
        let gl_display = gl_config.display();
        let mut options = WindowOptions::default();

        let identity = config.window.identity.clone();

        let window = Window::new(
            event_loop,
            &config,
            &identity,
            &mut options,
            #[cfg(all(feature = "x11", not(any(target_os = "macos", windows))))]
            gl_config.x11_visual(),
        )?;

        // Create context.
        let raw_window_handle = window.raw_window_handle();
        let gl_context =
            renderer::platform::create_gl_context(&gl_display, gl_config, Some(raw_window_handle))?;

        let display = Display::new(window, gl_context, &config)?;

        let window_context = Self::new(display, config, options, proxy, shell_override)?;

        Ok(window_context)
    }

    /// Create a new terminal window context.
    fn new(
        display: Display,
        config: Rc<AlacrittyConfig>,
        _options: WindowOptions,
        proxy: EventLoopProxy,
        shell_override: Option<crate::config::types::Program>,
    ) -> Result<Self, Box<dyn Error>> {
        let initial_tab = Tab::new_with_command(
            0,
            display.window.id(),
            &config,
            &display.size_info,
            proxy.clone(),
            false, // Initial tab is ephemeral
            shell_override,
        )?;

        Ok(WindowContext {
            display,
            config,
            proxy,
            tabs: vec![initial_tab],
            active_tab_index: 0,
            next_tab_id: 1,
            tab_rects: Vec::new(),
            hovered_tab: None,
            hovered_close: None,
            tab_bar_hovered: false,
            tab_bar_visible_until: None,
            pending_notifications: false,
            message_buffer: Default::default(),
            event_queue: Default::default(),
            modifiers: Default::default(),
            touch: Default::default(),
            occluded: Default::default(),
            dirty: Default::default(),
        })
    }

    #[inline]
    pub fn active_tab(&self) -> &Tab {
        &self.tabs[self.active_tab_index]
    }

    #[inline]
    pub fn active_tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active_tab_index]
    }

    #[inline]
    pub fn tab_by_id_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    #[inline]
    pub fn has_pinned_tab(&self) -> bool {
        self.tabs.iter().any(|t| t.pinned)
    }

    #[inline]
    pub fn tab_bar_visible(&self) -> bool {
        if self.tabs.len() <= 1 && !self.has_pinned_tab() {
            return false;
        }
        if self.config.tabs.show_on_hover {
            self.tab_bar_hovered || self.is_tab_bar_temporarily_visible()
        } else {
            true
        }
    }

    #[inline]
    pub fn is_tab_bar_temporarily_visible(&self) -> bool {
        self.tab_bar_visible_until.is_some_and(|deadline| Instant::now() < deadline)
    }

    /// Briefly show the tab bar when a tab action occurs (create/close/switch).
    pub fn trigger_tab_bar_temporary_visibility(&mut self) {
        let delay_ms = self.config.tabs.visibility_delay;
        if delay_ms > 0
            && self.config.tabs.show_on_hover
            && (self.has_pinned_tab() || self.tabs.len() > 1)
        {
            self.tab_bar_visible_until = Some(Instant::now() + Duration::from_millis(delay_ms));
            self.dirty = true;
            self.display.window.request_redraw();
        }
    }

    /// Show the window, surfacing notification activity that happened while it was hidden.
    pub fn show(&mut self) {
        let was_visible = self.display.visible;
        self.occluded = false;
        self.display.show();

        if self.dirty && self.display.window.has_frame {
            self.display.window.request_redraw();
        }

        if !was_visible && self.pending_notifications {
            self.pending_notifications = false;
            self.trigger_tab_bar_temporary_visibility();
        }
    }

    /// Build a point-in-time snapshot combining tracked state with live OS window queries.
    pub fn window_snapshot(&self) -> WindowSnapshot {
        WindowSnapshot {
            tracked_visible: self.display.visible,
            tracked_focused: self.display.focus.is_focused,
            os_visible: self.display.window.is_visible(),
            os_focused: self.display.window.has_focus(),
        }
    }

    /// Toggle visibility/focus according to tracked + OS state and recent focus loss.
    /// Returns `true` if the window was shown.
    pub fn toggle(&mut self, lost_focus_ignore_duration: Duration) -> bool {
        self.display.window.log_macos_state("toggle");
        let snapshot = self.window_snapshot();
        let decision = focus::decide_toggle(
            snapshot,
            &mut self.display.focus,
            lost_focus_ignore_duration,
            Instant::now(),
        );

        match decision {
            ToggleDecision::Show => {
                self.show();
                true
            },
            ToggleDecision::Hide => {
                self.display.hide();
                false
            },
        }
    }

    /// Decide whether a reinitialize request should also raise/show the window afterward.
    pub fn decide_reinitialize(&mut self, lost_focus_ignore_duration: Duration) -> bool {
        let snapshot = self.window_snapshot();
        focus::decide_reinitialize_show(
            snapshot,
            &mut self.display.focus,
            lost_focus_ignore_duration,
            Instant::now(),
        )
    }

    /// Handle a desktop notification request from a tab.
    pub fn notify(&mut self, tab_id: Option<TabId>, title: String, body: String) {
        log::info!("Notification from tab {tab_id:?}: {title:?} {body:?}");

        let index = match tab_id {
            Some(id) => match self.tabs.iter().position(|tab| tab.id == id) {
                Some(index) => index,
                None => return,
            },
            None => self.active_tab_index,
        };
        self.tabs[index].pending_notification = true;
        self.dirty = true;

        if self.display.visible {
            // Surface the tab bar with the same auto-hide delay as tab actions.
            self.trigger_tab_bar_temporary_visibility();
        } else {
            // The notification can only be surfaced once the window is visible again.
            self.pending_notifications = true;
        }

        if !self.display.visible || !self.display.focus.is_focused {
            self.display.window.set_urgent(true);
        }

        if self.display.window.has_frame {
            self.display.window.request_redraw();
        }
    }

    /// Computed tab bar height based on configuration and tab font metrics.
    #[inline]
    pub fn computed_tab_bar_height(&self) -> f32 {
        let scale_factor = self.display.window.scale_factor as f32;
        let font_height = self.display.tab_font_line_height();
        self.config.tabs.calculate_height(font_height, scale_factor)
    }

    /// Synchronize tab bar visibility and viewport layout.
    pub fn sync_tab_bar_visibility(&mut self) {
        // When show_on_hover is enabled, the terminal content is NOT resized or shifted.
        // The tab bar overlays and slides in from the top without moving the main window.
        let target_tab_bar_height = if self.config.tabs.show_on_hover {
            0.0
        } else if self.tab_bar_visible() {
            self.computed_tab_bar_height()
        } else {
            0.0
        };

        if (self.display.size_info.tab_bar_height() - target_tab_bar_height).abs() > f32::EPSILON {
            let padding = self.config.window.padding(self.display.window.scale_factor as f32);
            let new_size = SizeInfo::with_tab_bar(
                self.display.size_info.width(),
                self.display.size_info.height(),
                self.display.size_info.cell_width(),
                self.display.size_info.cell_height(),
                padding.0,
                padding.1,
                target_tab_bar_height,
                true,
            );
            self.display.size_info = new_size;
            self.display.resize_renderer();
            self.display.damage_tracker.resize(new_size.screen_lines(), new_size.columns());

            // Resize all tabs to the new size
            for tab in &mut self.tabs {
                tab.notifier.on_resize(new_size.into());
                tab.terminal.lock().resize(new_size);
            }
            self.dirty = true;
        }
    }

    /// Create a new tab (pins current context, spawns new ephemeral tab on right).
    pub fn create_tab(&mut self) -> Result<(), Box<dyn Error>> {
        self.create_tab_with_command(None)
    }

    /// Create a new tab running an optional command override instead of the default shell.
    pub fn create_tab_with_command(
        &mut self,
        shell_override: Option<crate::config::types::Program>,
    ) -> Result<(), Box<dyn Error>> {
        let id = self.next_tab_id;

        let tab = Tab::new_with_command(
            id,
            self.display.window.id(),
            &self.config,
            &self.display.size_info,
            self.proxy.clone(),
            false,
            shell_override,
        )?;

        if let Some(current) = self.tabs.get_mut(self.active_tab_index) {
            current.pinned = true;
        }
        self.next_tab_id += 1;

        self.tabs.push(tab);
        self.active_tab_index = self.tabs.len() - 1;

        self.trigger_tab_bar_temporary_visibility();
        self.sync_tab_bar_visibility();

        let title = self.active_tab().title.clone();
        if !self.active_tab().preserve_title {
            self.display.window.set_title(title);
        }

        self.dirty = true;
        self.display.window.request_redraw();

        Ok(())
    }

    /// Close tab at specified index. Returns true if this was the last tab and the window should close.
    pub fn close_tab_at(&mut self, index: usize) -> bool {
        if self.tabs.len() <= 1 {
            return true;
        }

        if index < self.tabs.len() {
            let mut tab = self.tabs.remove(index);

            // Drain the graphics queues before the tab is dropped; the
            // renderer applies them at the next draw, when the GL context is
            // current.
            if let Some(queues) = tab.terminal.lock().graphics_take_queues() {
                self.display.defer_graphics_teardown(queues);
            }

            tab.shutdown();

            if self.active_tab_index > index {
                self.active_tab_index -= 1;
            } else if self.active_tab_index >= self.tabs.len() {
                self.active_tab_index = self.tabs.len() - 1;
            }

            self.trigger_tab_bar_temporary_visibility();
            self.sync_tab_bar_visibility();

            let title = self.active_tab().title.clone();
            if !self.active_tab().preserve_title {
                self.display.window.set_title(title);
            }

            self.dirty = true;
            self.display.window.request_redraw();
        }

        false
    }

    /// Close the active tab.
    pub fn close_active_tab(&mut self) -> bool {
        self.close_tab_at(self.active_tab_index)
    }

    /// Close tab by its unique id.
    pub fn close_tab_by_id(&mut self, tab_id: TabId) -> bool {
        if let Some(pos) = self.tabs.iter().position(|t| t.id == tab_id) {
            self.close_tab_at(pos)
        } else {
            false
        }
    }

    /// Select tab by index.
    pub fn select_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }

        let was_pending = mem::take(&mut self.tabs[index].pending_notification);
        self.pending_notifications = false;

        if index != self.active_tab_index {
            self.active_tab_index = index;
            let title = self.active_tab().title.clone();
            if !self.active_tab().preserve_title {
                self.display.window.set_title(title);
            }
            self.trigger_tab_bar_temporary_visibility();
            self.dirty = true;
            self.display.window.request_redraw();
        } else if was_pending {
            self.dirty = true;
            self.display.window.request_redraw();
        }
    }

    /// Select next tab.
    pub fn select_next_tab(&mut self) {
        if self.tabs.len() > 1 {
            let next = (self.active_tab_index + 1) % self.tabs.len();
            self.select_tab(next);
        }
    }

    /// Select previous tab.
    pub fn select_prev_tab(&mut self) {
        if self.tabs.len() > 1 {
            let prev = if self.active_tab_index == 0 {
                self.tabs.len() - 1
            } else {
                self.active_tab_index - 1
            };
            self.select_tab(prev);
        }
    }

    /// Reinitialize action:
    /// - When focused: reloads the active tab.
    /// - When not focused: only ever reinitializes/recreates the ephemeral tab (rightmost).
    pub fn reinitialize(&mut self, is_focused: bool) -> Result<(), Box<dyn Error>> {
        if is_focused {
            let window_id = self.display.window.id();
            let config = self.config.clone();
            let size_info = self.display.size_info;
            let proxy = self.proxy.clone();
            self.active_tab_mut().replace_pty(window_id, &config, &size_info, proxy)?;
        } else {
            let has_ephemeral = self.tabs.last().is_some_and(|t| !t.pinned);
            if has_ephemeral {
                let idx = self.tabs.len() - 1;
                self.active_tab_index = idx;
                let window_id = self.display.window.id();
                let config = self.config.clone();
                let size_info = self.display.size_info;
                let proxy = self.proxy.clone();
                self.tabs[idx].replace_pty(window_id, &config, &size_info, proxy)?;
            } else {
                let id = self.next_tab_id;
                self.next_tab_id += 1;
                let tab = Tab::new(
                    id,
                    self.display.window.id(),
                    &self.config,
                    &self.display.size_info,
                    self.proxy.clone(),
                    false,
                )?;
                self.tabs.push(tab);
                self.active_tab_index = self.tabs.len() - 1;
                self.sync_tab_bar_visibility();
            }
        }

        let title = self.active_tab().title.clone();
        if !self.active_tab().preserve_title {
            self.display.window.set_title(title);
        }
        self.dirty = true;
        self.display.window.request_redraw();
        Ok(())
    }

    /// Update the terminal window to the latest config.
    pub fn update_config(&mut self, new_config: Rc<AlacrittyConfig>) {
        let old_config = mem::replace(&mut self.config, new_config);

        self.display.update_config(&self.config);
        if (old_config.tabs.font_size - self.config.tabs.font_size).abs() > f32::EPSILON {
            self.display.update_tab_font_size(self.config.tabs.font_size);
        }
        for tab in &mut self.tabs {
            tab.terminal.lock().set_options(self.config.term_options());
        }

        // Reload cursor if its thickness has changed.
        if (old_config.cursor.thickness() - self.config.cursor.thickness()).abs() > f32::EPSILON {
            self.display.pending_update.set_cursor_dirty();
        }

        if old_config.font != self.config.font {
            let scale_factor = self.display.window.scale_factor as f32;
            // Do not update font size if it has been changed at runtime.
            if self.display.font_size == old_config.font.size().scale(scale_factor) {
                self.display.font_size = self.config.font.size().scale(scale_factor);
            }

            let font = self.config.font.clone().with_size(self.display.font_size);
            self.display.pending_update.set_font(font);
        }

        // Update display if either padding options or resize increments were changed.
        let window_config = &old_config.window;
        if window_config.padding(1.) != self.config.window.padding(1.)
            || window_config.resize_increments != self.config.window.resize_increments
        {
            self.display.pending_update.dirty = true;
        }

        let old_transparent = old_config.window_opacity() < 1. || window_config.radius > 0;
        let new_transparent = self.config.window_opacity() < 1. || self.config.window.radius > 0;
        if old_transparent != new_transparent {
            self.display.window.set_transparent(new_transparent);
        }
        if window_config.blur != self.config.window.blur {
            self.display.window.set_blur(self.config.window.blur);
        }
        #[cfg(target_os = "macos")]
        if window_config.option_as_alt() != self.config.window.option_as_alt() {
            self.display.window.set_option_as_alt(self.config.window.option_as_alt());
        }

        self.sync_tab_bar_visibility();

        if !self.active_tab().preserve_title
            && self.display.window.title() == old_config.window.identity.title
        {
            self.display.window.set_title(self.config.window.identity.title.clone());
        }

        // Update cursor blinking.
        let event = Event::new(TerminalEvent::CursorBlinkingChange.into(), None);
        self.event_queue.push(event.into());

        self.display.damage_tracker.frame().mark_fully_damaged();
        self.display.window.request_redraw();
        self.dirty = true;
    }

    /// Draw the window.
    pub fn draw(&mut self, scheduler: &mut Scheduler) {
        self.display.window.requested_redraw = false;

        if self.occluded {
            return;
        }

        self.dirty = false;

        // Force the display to process any pending display update.
        self.display.process_renderer_update();

        // Request immediate re-draw if visual bell animation is not finished yet.
        if !self.display.visual_bell.completed() {
            if self.display.window.has_frame {
                self.display.window.request_redraw();
            } else {
                self.dirty = true;
            }
        }

        // Redraw the window.
        let terminal = self.tabs[self.active_tab_index].terminal.clone();
        let terminal_lock = terminal.lock();

        let is_visible = self.tab_bar_visible();
        let tab_headers: Option<Vec<_>> =
            if is_visible { Some(self.tabs.iter().map(|t| t.header()).collect()) } else { None };
        let tabs_info = tab_headers.as_ref().map(|headers| {
            (headers.as_slice(), self.active_tab_index, self.hovered_tab, self.hovered_close)
        });
        self.tab_rects = self.display.draw(
            terminal_lock,
            scheduler,
            &self.message_buffer,
            &self.config,
            &mut self.tabs[self.active_tab_index].search_state,
            tabs_info,
        );

        // Schedule timer to hide tab bar after action delay if temporary visibility is active
        if let Some(deadline) = self.tab_bar_visible_until {
            let now = Instant::now();
            if deadline > now {
                let remaining = deadline - now;
                let timer_id = TimerId::new(Topic::TabBarHide, self.display.window.id());
                scheduler.unschedule(timer_id);
                scheduler.schedule(
                    Event::new(EventType::TabBarHide, self.display.window.id()),
                    remaining,
                    false,
                    timer_id,
                );
            } else {
                self.tab_bar_visible_until = None;
            }
        }
    }

    /// Process events for this terminal window.
    pub fn handle_event(
        &mut self,
        clipboard: &mut Clipboard,
        scheduler: &mut Scheduler,
        event: WinitEvent,
    ) {
        // Intercept mouse clicks, hide events, and hover on the top tab bar.
        if self.has_pinned_tab() || self.tabs.len() > 1 {
            let trigger_height = self.computed_tab_bar_height();
            let is_interactive = self.tab_bar_visible();

            match &event {
                WinitEvent::UserEvent(Event { payload: EventType::TabBarHide, .. }) => {
                    let now = Instant::now();
                    if self.tab_bar_visible_until.is_some_and(|deadline| now >= deadline) {
                        self.tab_bar_visible_until = None;
                        self.sync_tab_bar_visibility();
                        self.dirty = true;
                        self.display.window.request_redraw();
                    }
                },
                WinitEvent::WindowEvent(WindowEvent::PointerMoved { position, .. }) => {
                    let (x, y) = (position.x as f32, position.y as f32);
                    let in_tab_bar_zone = y < trigger_height;

                    if self.config.tabs.show_on_hover && self.tab_bar_hovered != in_tab_bar_zone {
                        self.tab_bar_hovered = in_tab_bar_zone;
                        self.sync_tab_bar_visibility();
                        self.dirty = true;
                        self.display.window.request_redraw();
                    }

                    if is_interactive && y < trigger_height {
                        self.display.window.set_mouse_cursor(winit::cursor::CursorIcon::Pointer);

                        let mut new_hovered_tab = None;
                        let mut new_hovered_close = None;
                        for tab_rect in &self.tab_rects {
                            if tab_rect.contains_tab(x, y) {
                                new_hovered_tab = Some(tab_rect.tab_index);
                                if tab_rect.contains_close(x, y) {
                                    new_hovered_close = Some(tab_rect.tab_index);
                                }
                                break;
                            }
                        }

                        if self.hovered_tab != new_hovered_tab
                            || self.hovered_close != new_hovered_close
                        {
                            self.hovered_tab = new_hovered_tab;
                            self.hovered_close = new_hovered_close;
                            self.dirty = true;
                            self.display.window.request_redraw();
                        }
                    } else if self.hovered_tab.is_some() || self.hovered_close.is_some() {
                        self.hovered_tab = None;
                        self.hovered_close = None;
                        self.dirty = true;
                        self.display.window.request_redraw();
                    }
                },
                WinitEvent::WindowEvent(WindowEvent::PointerLeft { .. }) => {
                    let mut needs_redraw = false;
                    if self.tab_bar_hovered {
                        self.tab_bar_hovered = false;
                        if self.config.tabs.show_on_hover {
                            self.sync_tab_bar_visibility();
                        }
                        needs_redraw = true;
                    }
                    if self.hovered_tab.is_some() || self.hovered_close.is_some() {
                        self.hovered_tab = None;
                        self.hovered_close = None;
                        needs_redraw = true;
                    }
                    if needs_redraw {
                        self.dirty = true;
                        self.display.window.request_redraw();
                    }
                },
                WinitEvent::WindowEvent(WindowEvent::PointerButton {
                    state,
                    position,
                    button,
                    ..
                }) if is_interactive => {
                    let (x, y) = (position.x as f32, position.y as f32);
                    if y < trigger_height {
                        if *state == ElementState::Pressed {
                            if let Some(mouse_button) = button.clone().mouse_button() {
                                for tab_rect in &self.tab_rects {
                                    if tab_rect.contains_tab(x, y) {
                                        // Close button is only accessible when tab is hovered
                                        if self.hovered_tab == Some(tab_rect.tab_index)
                                            && tab_rect.contains_close(x, y)
                                            && mouse_button == MouseButton::Left
                                        {
                                            if self.close_tab_at(tab_rect.tab_index) {
                                                self.proxy.send_event(Event::new(
                                                    EventType::CloseWindow,
                                                    self.id(),
                                                ));
                                            }
                                            return;
                                        } else if mouse_button == MouseButton::Left {
                                            self.select_tab(tab_rect.tab_index);
                                            return;
                                        } else if mouse_button == MouseButton::Middle {
                                            if self.close_tab_at(tab_rect.tab_index) {
                                                self.proxy.send_event(Event::new(
                                                    EventType::CloseWindow,
                                                    self.id(),
                                                ));
                                            }
                                            return;
                                        }
                                    }
                                }
                            }
                        }
                        return;
                    }
                },
                _ => {},
            }
        }

        let is_redraw = matches!(event, WinitEvent::WindowEvent(WindowEvent::RedrawRequested));
        // Process focus and occlusion changes immediately so global hotkey/tray toggles queued via
        // `proxy_wake_up` never race against stale state in `event_queue`.
        let flush_immediately = matches!(
            event,
            WinitEvent::AboutToWait
                | WinitEvent::WindowEvent(
                    WindowEvent::RedrawRequested
                        | WindowEvent::Focused(_)
                        | WindowEvent::Occluded(_),
                )
        );

        match event {
            WinitEvent::AboutToWait | WinitEvent::WindowEvent(WindowEvent::RedrawRequested) => {
                // Skip further event handling with no staged updates.
                if self.event_queue.is_empty() {
                    return;
                }

                // Continue to process all pending events.
            },
            event => {
                self.event_queue.push(event);
                if !flush_immediately {
                    return;
                }
            },
        }

        let mut tab_op = None;
        let active_tab_index = self.active_tab_index;
        let terminal_arc = self.tabs[active_tab_index].terminal.clone();
        let mut terminal = terminal_arc.lock();
        let active_tab = &mut self.tabs[active_tab_index];

        let old_is_searching = active_tab.search_state.regex().is_some();

        let context = ActionContext {
            cursor_blink_timed_out: &mut active_tab.cursor_blink_timed_out,
            prev_bell_cmd: &mut active_tab.prev_bell_cmd,
            message_buffer: &mut self.message_buffer,
            inline_search_state: &mut active_tab.inline_search_state,
            search_state: &mut active_tab.search_state,
            modifiers: &mut self.modifiers,
            notifier: &mut active_tab.notifier,
            display: &mut self.display,
            proxy: &self.proxy,
            mouse: &mut active_tab.mouse,
            touch: &mut self.touch,
            dirty: &mut self.dirty,
            occluded: &mut self.occluded,
            terminal: &mut terminal,
            #[cfg(not(windows))]
            master_fd: active_tab.master_fd,
            #[cfg(not(windows))]
            shell_pid: active_tab.shell_pid,
            preserve_title: active_tab.preserve_title,
            tab_op: &mut tab_op,
            config: &self.config,
            clipboard,
            scheduler,
        };
        let mut processor = input::Processor::new(context);

        for event in self.event_queue.drain(..) {
            processor.handle_event(event);
        }

        drop(processor);

        // Process DisplayUpdate events.
        if self.display.pending_update.dirty {
            Self::submit_display_update(
                &mut terminal,
                &mut self.display,
                &mut active_tab.notifier,
                &self.message_buffer,
                &mut active_tab.search_state,
                old_is_searching,
                &self.config,
            );
            self.dirty = true;
        }

        if self.dirty || active_tab.mouse.hint_highlight_dirty {
            self.dirty |= self.display.update_highlighted_hints(
                &terminal,
                &self.config,
                &active_tab.mouse,
                self.modifiers.state(),
            );
            active_tab.mouse.hint_highlight_dirty = false;
        }

        drop(terminal);

        if let Some(op) = tab_op {
            match op {
                TabOp::Create => {
                    if let Err(e) = self.create_tab() {
                        log::error!("Failed to create tab: {e:?}");
                    }
                },
                TabOp::Close => {
                    if self.close_active_tab() {
                        self.proxy.send_event(Event::new(EventType::CloseWindow, self.id()));
                    }
                },
                TabOp::CloseAt(idx) => {
                    if self.close_tab_at(idx) {
                        self.proxy.send_event(Event::new(EventType::CloseWindow, self.id()));
                    }
                },
                TabOp::Select(idx) => self.select_tab(idx),
                TabOp::SelectNext => self.select_next_tab(),
                TabOp::SelectPrev => self.select_prev_tab(),
            }
        }

        // Don't call `request_redraw` when event is `RedrawRequested`.
        if self.dirty && self.display.window.has_frame && !self.occluded && !is_redraw {
            self.display.window.request_redraw();
        }
    }

    /// ID of this terminal context.
    pub fn id(&self) -> WindowId {
        self.display.window.id()
    }

    /// Write the ref test results to the disk.
    #[allow(unused)]
    pub fn write_ref_test_results(&self) {
        // Dump grid state.
        let mut grid = self.active_tab().terminal.lock().grid().clone();
        grid.initialize_all();
        grid.truncate();

        let serialized_grid = json::to_string(&grid).expect("serialize grid");

        let size_info = &self.display.size_info;
        let size = TermSize::new(size_info.columns(), size_info.screen_lines());
        let serialized_size = json::to_string(&size).expect("serialize size");

        let serialized_config = format!("{{\"history_size\":{}}}", grid.history_size());

        File::create("./grid.json")
            .and_then(|mut f| f.write_all(serialized_grid.as_bytes()))
            .expect("write grid.json");

        File::create("./size.json")
            .and_then(|mut f| f.write_all(serialized_size.as_bytes()))
            .expect("write size.json");

        File::create("./config.json")
            .and_then(|mut f| f.write_all(serialized_config.as_bytes()))
            .expect("write config.json");
    }

    /// Submit the pending changes to the `Display`.
    fn submit_display_update(
        terminal: &mut Term<EventProxy>,
        display: &mut Display,
        notifier: &mut Notifier,
        message_buffer: &MessageBuffer,
        search_state: &mut SearchState,
        old_is_searching: bool,
        config: &AlacrittyConfig,
    ) {
        // Compute cursor positions before resize.
        let num_lines = terminal.screen_lines();
        let cursor_at_bottom = terminal.grid().cursor.point.line + 1 == num_lines;
        let origin_at_bottom = if terminal.mode().contains(TermMode::VI) {
            terminal.vi_mode_cursor.point.line == num_lines - 1
        } else {
            search_state.direction == Direction::Left
        };

        display.handle_update(terminal, notifier, message_buffer, search_state, config);

        let new_is_searching = search_state.history_index.is_some();
        if !old_is_searching && new_is_searching {
            let display_offset = terminal.grid().display_offset();
            if display_offset == 0 && cursor_at_bottom && !origin_at_bottom {
                terminal.scroll_display(Scroll::Delta(1));
            } else if display_offset != 0 && origin_at_bottom {
                terminal.scroll_display(Scroll::Delta(-1));
            }
        }
    }
}

impl Drop for WindowContext {
    fn drop(&mut self) {
        for tab in &mut self.tabs {
            tab.shutdown();
        }
    }
}
