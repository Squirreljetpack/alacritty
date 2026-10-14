use cba::{bath::find_root, bog::BogUnwrapExt, expr_as_path_fn};
use std::{ffi::OsString, path::PathBuf};

pub static BINARY_FULL: &str = "commandspace";

// ---------------------- DIRS ----------------------
// config defaults
pub fn cache_dir() -> PathBuf {
    dirs::cache_dir()
        ._ebog("Failed to determine cache directory") // exit if failed to determine
        .join(BINARY_FULL)
}

pub fn state_dir() -> PathBuf {
    if let Some(ret) = dirs::state_dir() {
        ret.join(BINARY_FULL)
    } else {
        dirs::home_dir()
            ._ebog("Failed to determine state directory")
            .join(".local")
            .join("state")
            .join(BINARY_FULL)
    }
}
// --------------------------------
pub fn config_dir() -> PathBuf {
    if let Some(home) = dirs::home_dir() {
        let config = home.join(".config").join(BINARY_FULL);
        if config.exists() {
            return config;
        }
    };

    dirs::config_dir()._ebog("Failed to determine config directory").join(BINARY_FULL)
}
/// The theme presets, a directory beside the general config file. Users can drop their own TOML
/// files in here.
pub fn themes_dir() -> PathBuf {
    config_dir().join("themes")
}

pub fn settings_command() -> PathBuf {
    #[cfg(debug_assertions)]
    return __home().join("gh/_fzs/commandspace-settings/src-tauri/target/debug/app");
    #[cfg(not(debug_assertions))]
    return __home().join("gh/_fzs/commandspace-settings/src-tauri/target/release/app");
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
    dirs::home_dir()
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

/// The default program bundled into the app, resolved relative to the running executable.
pub fn bundled_fzs_path() -> Option<PathBuf> {
    // CommandSpace.app/Contents/MacOS/commandspace -> CommandSpace.app/Contents/Resources/bin/fzs
    let exe = std::env::current_exe().ok()?;
    let fzs = exe.parent()?.parent()?.join("Resources").join("bin").join("fzs");
    fzs.is_file().then_some(fzs)
}

pub fn maybe_fzs_path() -> Option<PathBuf> {
    // return a cached (static) result
    // in app, the path should be fixed.
    // non_app usage is not a priority so we just use which.
    bundled_fzs_path()
        .or_else(|| which::which("fzs").map_err(|e| eprintln!("{e}")).ok())
}

expr_as_path_fn!(
    fzs_path,
    maybe_fzs_path().unwrap_or(PathBuf::from("/home/archr/local/paths/hacks/fzs"))
);
