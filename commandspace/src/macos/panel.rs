//! macOS floating panel lifecycle, Space-membership recovery, and trace logging.

use std::sync::Once;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{AnyThread, MainThreadMarker, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationDidChangeScreenParametersNotification, NSScreen,
    NSStatusWindowLevel, NSWindow, NSWindowCollectionBehavior, NSWorkspace,
    NSWorkspaceActiveSpaceDidChangeNotification, NSWorkspaceDidWakeNotification,
    NSWorkspaceScreensDidSleepNotification, NSWorkspaceScreensDidWakeNotification,
    NSWorkspaceSessionDidBecomeActiveNotification,
};
use objc2_core_foundation::{CFDictionary, CFNumber, CFType};
use objc2_core_graphics::{
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGNullWindowID, kCGWindowAlpha,
    kCGWindowBounds, kCGWindowLayer, kCGWindowNumber,
};
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNotification, NSNotificationCenter, NSNotificationName,
    ns_string,
};

use super::window_level::{self, cf_dict_get, rect_from_dict};

#[allow(dead_code)]
#[derive(Debug)]
struct CgOnScreenInfo {
    index: isize,
    layer: isize,
    alpha: f64,
    bounds: (f64, f64, f64, f64),
}

/// Collection behavior shared by CommandSpace's floating panel.
///
/// Omits `Stationary` (intended for desktop-like windows) so non-normal-level panels keep AppKit's
/// default `Transient` Space behavior while joining all Spaces and overlaying fullscreen Spaces.
fn collection_behavior(space_mode: NSWindowCollectionBehavior) -> NSWindowCollectionBehavior {
    space_mode
        | NSWindowCollectionBehavior::FullScreenAuxiliary
        | NSWindowCollectionBehavior::IgnoresCycle
}

fn all_spaces_behavior() -> NSWindowCollectionBehavior {
    collection_behavior(NSWindowCollectionBehavior::CanJoinAllSpaces)
}

/// Configure a newly created `WinitPanel` for floating, multi-Space overlay behavior.
pub fn configure(window: &NSWindow) {
    window.setCollectionBehavior(all_spaces_behavior());
    // Disable AppKit window shadow on transparent/rounded windows to avoid a rectangular outline
    // misaligning with custom shader corners.
    window.setHasShadow(false);
    window.setLevel(NSStatusWindowLevel);
    // CommandSpace orders the panel in and out explicitly, so keep it out of NSApplication's hide
    // set and disable NSPanel's default hide-on-deactivate behavior.
    window.setCanHide(false);
    window.setHidesOnDeactivate(false);
    log_state("init", window);
}

/// Whether the panel is both ordered on-screen and present on the active Space.
pub fn is_visible(window: &NSWindow) -> bool {
    window.isVisible() && window.isOnActiveSpace()
}

/// Show, raise, and focus the panel on the active Space, yielding below any overlapping prompt.
pub fn show(window: &NSWindow) {
    let mtm = MainThreadMarker::new().expect("panel::show must be called on main thread");
    let app = NSApplication::sharedApplication(mtm);
    log_state("show before", window);

    // AppKit ignores window ordering inside a hidden application, and the hide set cannot restore
    // the panel because it is ordered out before the app is hidden.
    if app.isHidden() {
        log::trace!("[macos_win] show: app.unhide(None)");
        app.unhide(None);
    }

    if window.collectionBehavior() != all_spaces_behavior() || !window.isOnActiveSpace() {
        let healed = reassert_all_spaces(window, "show");
        if !healed {
            // Fallback if SkyLight still refuses CanJoinAllSpaces: switch to MoveToActiveSpace
            // before activating and ordering front; CanJoinAllSpaces is restored in `hide`.
            let move_behavior = collection_behavior(NSWindowCollectionBehavior::MoveToActiveSpace);
            log::trace!("[macos_win] show: fallback MoveToActiveSpace ({:#x})", move_behavior.0);
            window.setCollectionBehavior(move_behavior);
        }
    }

    // Cooperative `app.activate()` is ignored on macOS 14+ when another app is frontmost.
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    window.makeKeyAndOrderFront(None);
    window.orderFrontRegardless();

    // Ordering front and focusing bring the panel above any open system prompt, so sync the window
    // level afterwards.
    window_level::sync(window, true);
    log_state("show after", window);
}

/// Order the panel out and hand activation back to the previous app if CommandSpace is active.
pub fn hide(window: &NSWindow) {
    let mtm = MainThreadMarker::new().expect("panel::hide must be called on main thread");
    let app = NSApplication::sharedApplication(mtm);
    log_state("hide before", window);

    window.orderOut(None);

    // Hiding the application hands activation back to the previously frontmost app; only do so
    // while active so an out-of-band hide cannot disturb another app.
    let was_active = app.isActive();
    if was_active {
        app.hide(None);
    }
    log::trace!("[macos_win] hide: app_was_active={was_active}");

    if window.collectionBehavior() != all_spaces_behavior() {
        reassert_all_spaces(window, "hide");
    }
    log_state("hide after", window);
}

/// Force AppKit to flush its cached `collectionBehavior` and re-push `CanJoinAllSpaces` to
/// SkyLight, returning the resulting `isOnActiveSpace()`.
///
/// During sleep/wake or lock-screen transitions, WindowServer can drop a hidden window's sticky
/// Space membership while AppKit's cached `collectionBehavior` still reports `CanJoinAllSpaces`.
/// Because AppKit short-circuits identical writes, clearing to `Default` first is required.
pub fn reassert_all_spaces(window: &NSWindow, reason: &str) -> bool {
    let expected = all_spaces_behavior();
    let before_active = window.isOnActiveSpace();
    let before_behavior = window.collectionBehavior();

    window.setCollectionBehavior(NSWindowCollectionBehavior::Default);
    window.setCollectionBehavior(expected);

    let after_active = window.isOnActiveSpace();
    log::trace!(
        "[macos_win] reassert_all_spaces({reason}): wid={} vis={} active_space: \
         {before_active}->{after_active} behavior={:#x}->{:#x}",
        window.windowNumber(),
        window.isVisible(),
        before_behavior.0,
        window.collectionBehavior().0,
    );
    after_active
}

fn is_panel_window(window: &NSWindow) -> bool {
    // Only match winit's NSPanel subclass so AppKit's internal NSStatusBarWindow (tray icon)
    // and modal NSAlert windows are never touched or logged.
    window.class().name().to_str() == Ok("WinitPanel")
}

fn cg_onscreen_info(our_wid: isize) -> Option<CgOnScreenInfo> {
    if our_wid <= 0 {
        return None;
    }

    let (key_number, key_bounds, key_alpha, key_layer) =
        unsafe { (kCGWindowNumber, kCGWindowBounds, kCGWindowAlpha, kCGWindowLayer) };
    let array =
        CGWindowListCopyWindowInfo(CGWindowListOption::OptionOnScreenOnly, kCGNullWindowID)?;
    let count = array.count();

    for index in 0..count {
        let entry_ptr = unsafe { array.value_at_index(index) };
        let Some(entry_type) = (unsafe { entry_ptr.cast::<CFType>().as_ref() }) else {
            continue;
        };
        let Some(dict) = entry_type.downcast_ref::<CFDictionary>() else {
            continue;
        };
        let Some(wid) = cf_dict_get::<CFNumber>(dict, key_number).and_then(|n| n.as_isize()) else {
            continue;
        };
        if wid != our_wid {
            continue;
        }

        let layer =
            cf_dict_get::<CFNumber>(dict, key_layer).and_then(|n| n.as_isize()).unwrap_or(0);
        let alpha =
            cf_dict_get::<CFNumber>(dict, key_alpha).and_then(|n| n.as_f64()).unwrap_or(1.0);
        let bounds = cf_dict_get::<CFDictionary>(dict, key_bounds)
            .and_then(rect_from_dict)
            .map(|r| (r.origin.x, r.origin.y, r.size.width, r.size.height))
            .unwrap_or((0.0, 0.0, 0.0, 0.0));

        return Some(CgOnScreenInfo { index, layer, alpha, bounds });
    }

    None
}

fn format_screen(screen: Option<Retained<NSScreen>>) -> String {
    match screen {
        Some(screen) => {
            let f = screen.frame();
            format!(
                "{}({:.0},{:.0} {:.0}x{:.0})",
                screen.localizedName(),
                f.origin.x,
                f.origin.y,
                f.size.width,
                f.size.height,
            )
        },
        None => "none".to_owned(),
    }
}

fn format_frontmost_app() -> String {
    let workspace = NSWorkspace::sharedWorkspace();
    match workspace.frontmostApplication() {
        Some(app) => {
            let pid = app.processIdentifier();
            let id = app
                .bundleIdentifier()
                .or_else(|| app.localizedName())
                .map(|s| s.to_string())
                .unwrap_or_else(|| "?".to_owned());
            format!("{id}(pid={pid})")
        },
        None => "none".to_owned(),
    }
}

/// Emit a single-line trace snapshot of AppKit, NSScreen, NSApplication, and CGWindowList state.
pub fn log_state(tag: &str, window: &NSWindow) {
    if !log::log_enabled!(log::Level::Trace) {
        return;
    }

    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    let wid = window.windowNumber();
    let frame = window.frame();
    let win_screen = format_screen(window.screen());
    let main_screen = format_screen(NSScreen::mainScreen(mtm));
    let screens_count = NSScreen::screens(mtm).count();
    let sep_spaces = NSScreen::screensHaveSeparateSpaces(mtm);
    let frontmost = format_frontmost_app();
    let cg = cg_onscreen_info(wid);

    log::trace!(
        "[macos_win] {tag}: wid={wid} vis={} active_space={} key={} main={} mini={} \
         level={} behavior={:#x} style={:#x} occ={:#x} alpha={:.2} hides_deact={} can_hide={} \
         frame=({:.0},{:.0} {:.0}x{:.0}) win_screen={win_screen} main_screen={main_screen} \
         screens={screens_count} sep_spaces={sep_spaces} app_active={} app_hidden={} \
         app_policy={} frontmost={frontmost} cg_onscreen={cg:?}",
        window.isVisible(),
        window.isOnActiveSpace(),
        window.isKeyWindow(),
        window.isMainWindow(),
        window.isMiniaturized(),
        window.level(),
        window.collectionBehavior().0,
        window.styleMask().0,
        window.occlusionState().0,
        window.alphaValue(),
        window.hidesOnDeactivate(),
        window.canHide(),
        frame.origin.x,
        frame.origin.y,
        frame.size.width,
        frame.size.height,
        app.isActive(),
        app.isHidden(),
        app.activationPolicy().0,
    );
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "CommandSpacePanelObserver"]
    #[derive(Debug)]
    struct PanelObserver;

    impl PanelObserver {
        #[unsafe(method(onSystemNotification:))]
        fn on_system_notification(&self, notification: &NSNotification) {
            let Some(mtm) = MainThreadMarker::new() else { return };
            let name = notification.name().to_string();
            let app = NSApplication::sharedApplication(mtm);
            let is_wake_or_unlock = matches!(
                name.as_str(),
                "NSWorkspaceDidWakeNotification"
                    | "NSWorkspaceScreensDidWakeNotification"
                    | "NSWorkspaceSessionDidBecomeActiveNotification"
                    | "NSApplicationDidChangeScreenParametersNotification"
                    | "com.apple.screenIsUnlocked"
            );
            let is_space_change = name == "NSWorkspaceActiveSpaceDidChangeNotification";

            let windows = app.windows();
            let mut found_panel = false;
            for window in windows.iter() {
                if !is_panel_window(&window) {
                    continue;
                }
                found_panel = true;
                log_state(&format!("notif:{name}"), &window);

                if is_wake_or_unlock || (is_space_change && !window.isOnActiveSpace()) {
                    reassert_all_spaces(&window, &name);
                }
            }

            if !found_panel && log::log_enabled!(log::Level::Trace) {
                log::trace!(
                    "[macos_win] notif:{name}: no_panel_windows screens={} main_screen={} \
                     app_active={} app_hidden={} frontmost={}",
                    NSScreen::screens(mtm).count(),
                    format_screen(NSScreen::mainScreen(mtm)),
                    app.isActive(),
                    app.isHidden(),
                    format_frontmost_app(),
                );
            }
        }
    }
);

/// Register process-lifetime observers for macOS Space, sleep/wake, screen-unlock, and display
/// changes to repair dropped `CanJoinAllSpaces` Space membership and trace transitions.
pub fn install_space_observers() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        if MainThreadMarker::new().is_none() {
            return;
        }

        let observer: Retained<PanelObserver> =
            unsafe { msg_send![PanelObserver::alloc(), init] };
        let observer_obj: &AnyObject = observer.as_ref();
        let selector = sel!(onSystemNotification:);

        let workspace_center = NSWorkspace::sharedWorkspace().notificationCenter();
        let workspace_notifs: [&NSNotificationName; 5] = unsafe {
            [
                NSWorkspaceActiveSpaceDidChangeNotification,
                NSWorkspaceDidWakeNotification,
                NSWorkspaceScreensDidSleepNotification,
                NSWorkspaceScreensDidWakeNotification,
                NSWorkspaceSessionDidBecomeActiveNotification,
            ]
        };
        for name in workspace_notifs {
            unsafe {
                workspace_center.addObserver_selector_name_object(
                    observer_obj,
                    selector,
                    Some(name),
                    None,
                );
            }
        }

        let default_center = NSNotificationCenter::defaultCenter();
        unsafe {
            default_center.addObserver_selector_name_object(
                observer_obj,
                selector,
                Some(NSApplicationDidChangeScreenParametersNotification),
                None,
            );
        }

        let distributed_center = NSDistributedNotificationCenter::defaultCenter();
        unsafe {
            distributed_center.addObserver_selector_name_object(
                observer_obj,
                selector,
                Some(ns_string!("com.apple.screenIsUnlocked")),
                None,
            );
        }

        // Keep observer alive for the lifetime of the process.
        std::mem::forget(observer);
    });
}
