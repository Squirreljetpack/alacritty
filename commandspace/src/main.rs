//! Alacritty - The GPU Enhanced Terminal.

#![warn(rust_2018_idioms, future_incompatible)]
#![deny(clippy::all, clippy::if_not_else, clippy::enum_glob_use)]
#![cfg_attr(clippy, deny(warnings))]
// With the default subsystem, 'console', windows creates an additional console
// window for the program.
// This is silently ignored on non-windows systems.
// See https://msdn.microsoft.com/en-us/library/4cc7ya5b.aspx for more details.
#![windows_subsystem = "windows"]

#[cfg(not(any(feature = "x11", feature = "wayland", target_os = "macos", windows)))]
compile_error!(r#"at least one of the "x11"/"wayland" features must be enabled"#);

use std::error::Error;
use std::io::{self, Write};
use std::path::PathBuf;
use std::{env, fs};

use cba::{_dbg, bog};
use log::{info, warn};
#[cfg(windows)]
use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use winit::event_loop::EventLoop;
#[cfg(target_os = "macos")]
use winit::platform::macos::EventLoopBuilderExtMacOS;
#[cfg(all(feature = "x11", not(any(target_os = "macos", windows))))]
use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};

use alacritty_terminal::tty;

pub mod autostart;
mod cli;
mod clipboard;
pub use commandspace_config as config;
use commandspace_config::paths;
mod daemon;
mod display;
mod event;
mod focus;
mod input;
mod logging;
#[cfg(target_os = "macos")]
mod macos;
mod message_bar;
#[cfg(windows)]
mod panic;
mod poll;
// mod rdev;
mod renderer;
mod scheduler;
#[cfg(all(test, unix))]
mod sixel_e2e;
mod string;
pub mod tab;
mod window_context;

mod global_hotkey;
mod global_tray;

mod config_monitor;

mod gl {
    #![allow(clippy::all, unsafe_op_in_unsafe_fn)]
    include!(concat!(env!("OUT_DIR"), "/gl_bindings.rs"));
}

use crate::cli::Options;
use crate::config_monitor::ConfigMonitor;
use crate::event::{EventLoopProxy, Processor};
#[cfg(target_os = "macos")]
use crate::macos::locale;

fn main() -> Result<(), Box<dyn Error>> {
    #[cfg(windows)]
    panic::attach_handler();

    // When linked with the windows subsystem windows won't automatically attach
    // to the console of the parent process, so we do it explicitly. This fails
    // silently if the parent has no console.
    #[cfg(windows)]
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }

    // Load command line options.
    let options = <Options as clap::Parser>::parse();

    // match options.subcommands {
    //     #[cfg(unix)]
    //     Some(Subcommands::Msg(options)) => msg(options)?,
    //     Some(Subcommands::Migrate(options)) => migrate::migrate(options),
    //     None => alacritty(options)?,
    // }

    alacritty(options)?;

    Ok(())
}

/// `msg` subcommand entrypoint.
// #[cfg(unix)]
// #[allow(unused_mut)]
// fn msg(mut _options: MessageOptions) -> Result<(), Box<dyn Error>> {
//     // unimplemented
//     Ok(())
// }

/// Temporary files stored for Alacritty.
///
/// This stores temporary files to automate their destruction through its `Drop` implementation.
struct TemporaryFiles {
    log_file: Option<PathBuf>,
}

impl Drop for TemporaryFiles {
    fn drop(&mut self) {
        // Clean up logfile.
        if let Some(log_file) = &self.log_file {
            if fs::remove_file(log_file).is_ok() {
                let _ = writeln!(io::stdout(), "Deleted log file at \"{}\"", log_file.display());
            }
        }
    }
}

/// Run main Alacritty entrypoint.
///
/// Creates a window, the terminal state, PTY, I/O event loop, input processor,
/// config change monitor, and runs the main display loop.
fn alacritty(mut options: Options) -> Result<(), Box<dyn Error>> {
    // Setup winit event loop. macOS applications get a default menu bar from winit, whose
    // `Cmd+Q` terminates the process and takes the tray icon and global bindings with it, so the
    // menu bar is left empty and quitting goes through the tray menu.
    #[cfg(target_os = "macos")]
    let window_event_loop = EventLoop::builder().with_default_menu(false).build()?;
    #[cfg(not(target_os = "macos"))]
    let window_event_loop = EventLoop::new()?;
    #[cfg(target_os = "macos")]
    macos::set_app_icon();
    #[cfg(target_os = "macos")]
    macos::panel::install_space_observers();
    let (tx, rx) = std::sync::mpsc::channel();
    let proxy = EventLoopProxy::new(tx, window_event_loop.create_proxy());

    // Initialize the logger as soon as possible as to capture output from other subsystems.
    let log_file =
        logging::initialize(&options, proxy.clone()).expect("Unable to initialize logger");
    bog::init_bogger(true, false);
    bog::init_filter(options.bog_level());

    info!("Welcome to Commandspace");
    info!("Version {}", env!("VERSION"));

    #[cfg(all(feature = "x11", not(any(target_os = "macos", windows))))]
    info!(
        "Running on {}",
        if matches!(
            window_event_loop.display_handle().unwrap().as_raw(),
            RawDisplayHandle::Wayland(_)
        ) {
            "Wayland"
        } else {
            "X11"
        }
    );
    #[cfg(not(any(feature = "x11", target_os = "macos", windows)))]
    info!("Running on Wayland");

    // Load configuration file.
    let (config, general_cfg, mut cb_cfg, cb_sync_cfg) = cli::config::load(&mut options);
    let lost_focus_ignore_duration = general_cfg.misc.lost_focus_ignore_duration;

    // Update the log level from config.
    log::set_max_level(config.debug.log_level);

    // Configure process environment before spawning any background threads so `env::set_var` is
    // single-threaded and every child process inherits the resolved variables.
    tty::setup_env();

    let resolved_env = commandspace_config::env::resolve_env(&config.env, &config.env_scrape);
    for (key, value) in &resolved_env {
        unsafe { env::set_var(key, value) };
    }

    // Switch to home directory.
    #[cfg(target_os = "macos")]
    env::set_current_dir(home::home_dir().unwrap()).unwrap();

    // Set macOS locale.
    #[cfg(target_os = "macos")]
    locale::set_locale_environment();

    // Create the data directory up front so the files written into it later (the clipboard database
    // and the usage stats) always have a parent to be written to.
    if let Err(err) = fs::create_dir_all(&general_cfg.data_dir) {
        warn!("Failed to create data directory {}: {err}", general_cfg.data_dir.display());
    }

    let marker_dir = general_cfg.marker_dir();
    if let Err(err) = fs::create_dir_all(&marker_dir) {
        warn!("Failed to create marker directory {}: {err}", marker_dir.display());
    }
    cb_cfg.marker_dir = Some(marker_dir);

    let general_cfg = std::sync::Arc::new(general_cfg);

    // Start clipboard logger.
    let cb_path = general_cfg.clipboard_db();
    let cb_full_cfg = mm_clipboard_config::Config {
        server: cb_cfg,
        client: Default::default(),
        sync: cb_sync_cfg,
    };
    std::thread::spawn(move || mm_clipboard_server::run_logger_sync(cb_path, cb_full_cfg));

    // Force the window toggle onto its dedicated key, replacing any binding the user put there.
    let mut global_bindings = general_cfg.bindings.clone();
    let toggle = commandspace_config::global_bindings::GlobalAction::Window(
        commandspace_config::global_bindings::GlobalWindowAction::Toggle,
    );
    global_bindings.0.insert(general_cfg.bindings.1, toggle);

    _dbg!(&config.window);

    #[cfg(target_os = "macos")]
    macos::disable_autofill();

    if let Err(err) = autostart::set_start_at_login(general_cfg.misc.start_at_login) {
        warn!("Failed to setup start at login: {err}");
    }

    // Setup automatic RAII cleanup for our files.
    let log_cleanup = log_file.filter(|_| !config.debug.persistent_logging);
    let mut files = TemporaryFiles { log_file: log_cleanup };

    // hotkey manager
    let (hotkey_tx, hotkey_rx) = tokio::sync::watch::channel(global_bindings.0);
    // commandspace-shot sets COMMANDSPACE_SHOT: the capture driver owns the
    // keyboard, and a global toggle would steal keys from the app under test.
    if std::env::var_os("COMMANDSPACE_SHOT").is_some() {
        drop(hotkey_rx);
    } else {
        crate::global_hotkey::start_hotkeys_task(hotkey_rx, proxy.clone());
    }

    // Event processor.
    let extra =
        Extra { hotkey_tx, lost_focus_ignore_duration, stats_path: general_cfg.stats_path() };
    let processor = Processor::new(config, options, &window_event_loop, proxy, rx, extra);

    // Start event loop and block until shutdown.
    let result = processor.run(window_event_loop);

    info!("Goodbye");

    if let Err(err) = &result {
        log::error!("{err}");

        #[cfg(target_os = "macos")]
        macos::show_error_alert("Commandspace failed to start", &err.to_string());

        // Exiting with an error is exactly when the log is most useful, so keep it around.
        if let Some(log_file) = files.log_file.take() {
            log::error!("Log file kept at {}", log_file.display());
        }
    }

    result
}

pub struct Extra {
    pub hotkey_tx: tokio::sync::watch::Sender<crate::config::global_bindings::GlobalBindingsMap>,
    pub lost_focus_ignore_duration: std::time::Duration,
    pub stats_path: PathBuf,
}
