use std::fmt::{self, Formatter};

use log::{error, warn};
use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

#[cfg(target_os = "macos")]
use winit::platform::macos::OptionAsAlt as WinitOptionAsAlt;
use winit::window::Theme as WinitTheme;

use super::LOG_TARGET_CONFIG;
use super::rgb::Rgb;
use super::types::{Delta, Percentage};

/// Default Alacritty name, used for window title and class.
pub const DEFAULT_NAME: &str = "Commandspace";

#[derive(serde::Deserialize, Serialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct FrameConfig {
    /// Frame thickness in pixels.
    pub thickness: f32,

    /// Frame offset in pixels.
    pub offset: f32,

    /// Frame color.
    pub color: Rgb,

    /// Frame opacity from 0.0 to 1.0.
    pub opacity: Percentage,

    /// Directional ambient lighting gradient on the frame stroke.
    pub directional_lighting: bool,
}

impl Default for FrameConfig {
    fn default() -> Self {
        Self {
            thickness: 0.0,
            offset: 0.0,
            color: Default::default(),
            opacity: Default::default(),
            directional_lighting: true,
        }
    }
}

#[derive(serde::Deserialize, Serialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields, default)]
#[matchmaker_partial_macros::partial(derive(Deserialize, Serialize, Debug, Clone, PartialEq))]
pub struct WindowConfig {
    /// Information to identify a particular window.
    pub identity: Identity,

    /// Background opacity from 0.0 to 1.0.
    pub opacity: Percentage,

    /// Radius size in pixels.
    pub radius: u16,

    /// Frame settings.
    pub frame: FrameConfig,

    /// Request blur behind the window.
    pub blur: bool,

    /// Controls which `Option` key should be treated as `Alt`.
    option_as_alt: OptionAsAlt,

    /// On macOS, swap Command modifier with Ctrl or Alt when forwarding key events to the terminal.
    pub swap_cmd: SwapCmd,

    /// Resize increments.
    pub resize_increments: bool,

    /// Hide the window whenever it loses focus.
    pub hide_on_focus_lost: bool,

    /// Pixel padding.
    padding: Delta<u16>,

    /// Initial dimensions.
    dimensions: Dimensions,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            blur: true,
            padding: Default::default(),
            radius: 5,
            frame: Default::default(),
            opacity: Default::default(),
            identity: Default::default(),
            dimensions: Default::default(),
            resize_increments: Default::default(),
            hide_on_focus_lost: false,
            option_as_alt: Default::default(),
            swap_cmd: Default::default(),
        }
    }
}

impl WindowConfig {
    #[inline]
    pub fn dimensions(&self) -> Dimensions {
        let lines = self.dimensions.lines;
        let columns = self.dimensions.columns;

        Dimensions {
            lines: if lines == 0 { 24 } else { lines },
            columns: if columns == 0 { 86 } else { columns },
        }
    }

    #[inline]
    pub fn padding(&self, scale_factor: f32) -> (f32, f32) {
        let padding_x = (f32::from(self.padding.x) * scale_factor).floor();
        let padding_y = (f32::from(self.padding.y) * scale_factor).floor();
        (padding_x, padding_y)
    }

    #[cfg(target_os = "macos")]
    pub fn option_as_alt(&self) -> WinitOptionAsAlt {
        match self.option_as_alt {
            OptionAsAlt::OnlyLeft => WinitOptionAsAlt::OnlyLeft,
            OptionAsAlt::OnlyRight => WinitOptionAsAlt::OnlyRight,
            OptionAsAlt::Both => WinitOptionAsAlt::Both,
            OptionAsAlt::None => WinitOptionAsAlt::None,
        }
    }

    #[inline]
    pub fn swap_cmd(&self) -> SwapCmd {
        self.swap_cmd
    }
}

#[derive(serde::Deserialize, Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    /// Window title.
    pub title: String,

    /// Window class.
    pub class: Class,
}

impl Default for Identity {
    fn default() -> Self {
        Self { title: DEFAULT_NAME.into(), class: Default::default() }
    }
}

/// Window Dimensions.
///
/// Newtype to avoid passing values incorrectly.
#[derive(serde::Deserialize, Serialize, Default, Debug, Copy, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Dimensions {
    /// Window width in character columns.
    pub columns: usize,

    /// Window Height in character lines.
    pub lines: usize,
}

/// Window class hint.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct Class {
    pub general: String,
    pub instance: String,
}

impl Class {
    pub fn new(general: impl ToString, instance: impl ToString) -> Self {
        Self { general: general.to_string(), instance: instance.to_string() }
    }
}

impl Default for Class {
    fn default() -> Self {
        Self::new(DEFAULT_NAME, DEFAULT_NAME)
    }
}

impl<'de> Deserialize<'de> for Class {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ClassVisitor;
        impl<'a> Visitor<'a> for ClassVisitor {
            type Value = Class;

            fn expecting(&self, f: &mut Formatter<'_>) -> fmt::Result {
                f.write_str("a mapping")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(Self::Value { instance: value.into(), ..Self::Value::default() })
            }

            fn visit_map<M>(self, mut map: M) -> Result<Self::Value, M::Error>
            where
                M: MapAccess<'a>,
            {
                let mut class = Self::Value::default();

                while let Some((key, value)) = map.next_entry::<String, toml::Value>()? {
                    match key.as_str() {
                        "instance" => match String::deserialize(value) {
                            Ok(instance) => class.instance = instance,
                            Err(err) => {
                                error!(target: LOG_TARGET_CONFIG, "Config error: class.instance: {err}");
                            },
                        },
                        "general" => match String::deserialize(value) {
                            Ok(general) => class.general = general,
                            Err(err) => {
                                error!(target: LOG_TARGET_CONFIG, "Config error: class.instance: {err}");
                            },
                        },
                        key => warn!(target: LOG_TARGET_CONFIG, "Unrecognized class field: {key}"),
                    }
                }

                Ok(class)
            }
        }

        deserializer.deserialize_any(ClassVisitor)
    }
}

#[derive(
    serde::Deserialize,
    Serialize,
    Default,
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    strum_macros::EnumIter,
    strum_macros::IntoStaticStr,
)]
pub enum OptionAsAlt {
    /// The left `Option` key is treated as `Alt`.
    OnlyLeft,

    /// The right `Option` key is treated as `Alt`.
    OnlyRight,

    /// Both `Option` keys are treated as `Alt`.
    Both,

    /// No special handling is applied for `Option` key.
    #[default]
    None,
}

#[derive(
    serde::Deserialize,
    Serialize,
    Default,
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    strum_macros::EnumIter,
    strum_macros::IntoStaticStr,
)]
pub enum SwapCmd {
    /// No swapping applied.
    #[default]
    #[serde(alias = "none")]
    None,

    /// Swap Command with Control.
    #[serde(alias = "ctrl")]
    Ctrl,

    /// Swap Command with Alt / Option.
    #[serde(alias = "alt")]
    Alt,
}

/// System decorations theme variant.
#[derive(serde::Deserialize, Serialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Theme {
    Light,
    Dark,
}

impl From<Theme> for WinitTheme {
    fn from(theme: Theme) -> Self {
        match theme {
            Theme::Light => WinitTheme::Light,
            Theme::Dark => WinitTheme::Dark,
        }
    }
}
