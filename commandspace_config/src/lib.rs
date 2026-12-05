pub mod paths;

pub mod action;
pub mod bell;
pub mod bg;
pub mod color;
pub mod configs;
pub mod cursor;
pub mod debug;
pub mod env;
pub mod font;
pub mod hint;
pub mod rgb;
pub mod scrolling;
pub mod selection;
pub mod serde_utils;
pub mod stats;
pub mod terminal;
pub mod types;
pub mod window;
pub mod tab;

mod bindings;
pub mod global_bindings;
pub mod key_overrides;
mod mouse;

pub use action::{Action, MouseAction, SearchAction, ViAction};
pub use key_overrides::{KeyOverride, KeyOverrides};
pub use tab::TabConfig;
// #[cfg(test)]
pub use bindings::Binding;
pub use bindings::{BindingKey, BindingMode, KeyBinding, MouseEvent};
pub use configs::{AlacrittyConfig, Config};
pub use window::SwapCmd;

/// Logging target for configuration errors.
///
/// The logger matches and prints only the first `:`-separated segment of a target, so this has to stay
/// a single segment to be recognized as a config message.
pub const LOG_TARGET_CONFIG: &str = env!("CARGO_PKG_NAME");
