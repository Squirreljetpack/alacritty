use cba::{bath::find_root, birs, bog::BogUnwrapExt, expr_as_path_fn};
use std::{ffi::OsString, path::PathBuf};

pub static BINARY_FULL: &str = "commandspace";

// ---------------------- DIRS ----------------------
expr_as_path_fn!(
    cache_dir,
    birs::cache_dir(BINARY_FULL)._ebog("Failed to determine cache directory")
);

expr_as_path_fn!(
    state_dir,
    birs::state_dir(BINARY_FULL)._ebog("Failed to determine state directory")
);

expr_as_path_fn!(
    config_dir,
    birs::config_dir(BINARY_FULL)._ebog("Failed to determine config directory")
);

/// The theme presets, a directory beside the general config file. Users can drop their own TOML
/// files in here.
pub fn themes_dir() -> PathBuf {
    config_dir().join("themes")
}

/// The settings app, launched knowing the `commandshell` path this process resolved.
pub fn settings_command() -> std::process::Command {
    let mut command = std::process::Command::new(settings_app_path());
    command.env(COMMANDSHELL_PATH_ENV, commandshell_path());
    command
}

// CommandSpace.app/Contents/MacOS/commandspace -> Contents/Helpers/Commandspace Settings.app
#[cfg(target_os = "macos")]
fn bundled_settings_app_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let settings = exe
        .parent()?
        .parent()?
        .join("Helpers")
        .join("Commandspace Settings.app")
        .join("Contents")
        .join("MacOS")
        .join("app");
    settings.is_file().then_some(settings)
}

// the settings app shipped inside the bundle, or the one a checkout builds for unbundled runs
fn settings_app_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    if let Some(settings) = bundled_settings_app_path() {
        return settings;
    }

    let tauri_target = __home().join("gh/_fzs/commandspace-settings/src-tauri/target");

    #[cfg(debug_assertions)]
    {
        let debug = tauri_target.join("debug/app");
        if debug.is_file() {
            return debug;
        }
    }

    #[cfg(target_os = "macos")]
    {
        let macos_bundle = tauri_target
            .join("release/bundle/macos")
            .join("Commandspace Settings.app")
            .join("Contents")
            .join("MacOS")
            .join("app");
        if macos_bundle.is_file() {
            return macos_bundle;
        }
    }

    tauri_target.join("release/app")
}

pub fn current_exe() -> std::ffi::OsString {
    std::env::current_exe().map(OsString::from).unwrap_or(BINARY_FULL.into())
}

pub fn commandspace_app_path() -> Option<PathBuf> {
    if let Ok(path) = std::env::current_exe() {
        #[cfg(target_os = "macos")]
        if let Some(app_dir) = path.parent().and_then(|p| p.parent()).and_then(|p| p.parent()) {
            if app_dir.extension().is_some_and(|ext| ext == "app") {
                return Some(app_dir.to_path_buf());
            }
        }
        return Some(path);
    }

    which::which(BINARY_FULL).ok()
}


// the absolute home directory, or root
expr_as_path_fn!(
    __home,
    birs::home_dir()
        .or_else(find_root)
        .unwrap_or_else(|| PathBuf::from(std::path::MAIN_SEPARATOR_STR))
);

// ---------------------- FILES ----------------------

expr_as_path_fn!(cb_config_path, config_dir().join("cb.toml"));

#[cfg(debug_assertions)]
expr_as_path_fn!(config_path, config_dir().join("dev.toml"));
#[cfg(not(debug_assertions))]
expr_as_path_fn!(config_path, config_dir().join("config.toml"));

#[cfg(debug_assertions)]
expr_as_path_fn!(alacritty_config_path, config_dir().join("alacritty.dev.toml"));
#[cfg(not(debug_assertions))]
expr_as_path_fn!(alacritty_config_path, config_dir().join("alacritty.toml"));

/// Set for child processes, which cannot rediscover the binary their parent runs: a child's own
/// executable is not inside CommandSpace.app, and a process started outside a shell only sees
/// launchd's PATH.
pub const COMMANDSHELL_PATH_ENV: &str = "COMMANDSPACE_COMMANDSHELL_PATH";

/// The `commandshell` path handed down by the parent process.
pub fn env_commandshell_path() -> Option<PathBuf> {
    std::env::var_os(COMMANDSHELL_PATH_ENV).map(PathBuf::from).filter(|path| path.is_file())
}

/// The default program bundled into the app, resolved relative to the running executable.
fn bundled_commandshell_path() -> Option<PathBuf> {
    // CommandSpace.app/Contents/MacOS/commandspace -> CommandSpace.app/Contents/Resources/bin/commandshell
    let exe = std::env::current_exe().ok()?;
    let commandshell = exe.parent()?.parent()?.join("Resources").join("bin").join("commandshell");
    commandshell.is_file().then_some(commandshell)
}

// the native commandshell running on this machine
fn maybe_commandshell_path() -> Option<PathBuf> {
    // return a cached (static) result
    // in app, the path should be fixed.
    // non_app usage is not a priority so we just use which.
    bundled_commandshell_path()
        .or_else(|| which::which("commandshell").map_err(|e| eprintln!("{e}")).ok())
}

// the cached commandshell this program uses (with env override)
expr_as_path_fn!(
    commandshell_path,
    env_commandshell_path()
        .or_else(maybe_commandshell_path)
        .unwrap_or(PathBuf::from("/home/archr/local/paths/hacks/commandshell"))
);
