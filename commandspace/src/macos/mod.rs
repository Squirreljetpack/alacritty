use objc2::MainThreadMarker;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSAlert, NSApplication};
use objc2_foundation::{NSDictionary, NSString, NSUserDefaults, ns_string};

pub mod autostart;
pub mod locale;
pub mod proc;

/// Present a modal alert. Must be called on the main thread.
pub fn show_error_alert(title: &str, message: &str) {
    let Some(mtm) = MainThreadMarker::new() else { return };

    let app = NSApplication::sharedApplication(mtm);
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);

    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(message));
    alert.runModal();
}

pub fn disable_autofill() {
    unsafe {
        NSUserDefaults::standardUserDefaults().registerDefaults(
            &NSDictionary::<NSString, AnyObject>::from_slices(
                &[ns_string!("NSAutoFillHeuristicControllerEnabled")],
                &[ns_string!("NO")],
            ),
        );
    }
}
