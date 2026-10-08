use serde::{Deserialize, Serialize};

/// Visual presentation style of the top tab bar.
#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabStyle {
    /// Segmented style: clean segmented tab bar spanning the window with subtle dividers.
    #[default]
    Segmented,
    /// Floating pill-style tabs with customizable corner radius.
    Pills,
}

/// Configuration for tabs.
#[derive(Deserialize, Serialize, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct TabConfig {
    /// Tab bar visual style: "Segmented" (default) or "Pills".
    pub style: TabStyle,

    /// Only show the tab bar when hovering the top area.
    pub show_on_hover: bool,

    /// Delay in milliseconds that the tab bar remains visible after tab actions
    /// (creating, closing, switching) when `show_on_hover` is enabled (default: 2000).
    /// Set to 0 to disable auto-reveal on action.
    pub visibility_delay: u64,

    /// Minimum height of the tab bar in pixels (0.0 for automatic font-based sizing).
    pub height: f32,

    /// Tab label font size in points.
    pub font_size: f32,

    /// Corner radius for tab pills (used in Pills style).
    pub radius: f32,
}

impl Default for TabConfig {
    fn default() -> Self {
        Self {
            style: TabStyle::Segmented,
            show_on_hover: false,
            visibility_delay: 2000,
            height: 0.0,
            font_size: 13.0,
            radius: 6.0,
        }
    }
}

impl TabConfig {
    /// Calculate the rendered height of the tab bar in scaled physical pixels.
    #[inline]
    pub fn calculate_height(&self, font_line_height: f32, scale_factor: f32) -> f32 {
        if self.height > 0.0 {
            (self.height * scale_factor).ceil()
        } else {
            (font_line_height + 12.0 * scale_factor).max(34.0 * scale_factor).ceil()
        }
    }
}
