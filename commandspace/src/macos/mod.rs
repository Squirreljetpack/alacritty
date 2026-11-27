use objc2::{AllocAnyThread, MainThreadMarker};
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSAlert, NSApplication, NSImage};
use objc2_foundation::{NSData, NSDictionary, NSString, NSUserDefaults, ns_string};

pub mod autostart;
pub mod locale;
pub mod panel;
pub mod proc;
pub mod window_level;

/// Set the icon of the running process.
///
/// The bundle icon is only picked up when the process resolves as a bundle, so an instance started
/// from a bare binary would show a generic icon in the Dock.
pub fn set_app_icon() {
    const ICON: &[u8] =
        include_bytes!("../../../extra/osx/CommandSpace.app/Contents/Resources/commandspace.icns");

    let Some(mtm) = MainThreadMarker::new() else { return };
    let data = NSData::with_bytes(ICON);
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else { return };
    unsafe { NSApplication::sharedApplication(mtm).setApplicationIconImage(Some(&image)) };
}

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
