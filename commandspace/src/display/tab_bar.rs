//! Tab bar rendering and geometry helpers.

use crate::config::AlacrittyConfig;
use crate::display::color::Rgb;
use crate::display::{Display, SizeInfo};
use crate::renderer::rects::RenderRect;
use crate::tab::{TabHeader, TabRect};

/// Linear interpolation between two RGB colors.
#[inline]
pub fn lerp_rgb(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    Rgb::new(
        (a.r as f32 * (1.0 - t) + b.r as f32 * t).round() as u8,
        (a.g as f32 * (1.0 - t) + b.g as f32 * t).round() as u8,
        (a.b as f32 * (1.0 - t) + b.b as f32 * t).round() as u8,
    )
}

/// Push horizontal 1px slices forming a rounded rectangle.
pub fn push_rounded_rect(
    rects: &mut Vec<RenderRect>,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
    color: Rgb,
    alpha: f32,
) {
    if width <= 0.0 || height <= 0.0 || alpha <= 0.0 {
        return;
    }
    let r = radius.min(width / 2.0).min(height / 2.0);
    if r <= 1.0 {
        rects.push(RenderRect::new(x, y, width, height, color, alpha));
        return;
    }
    let r_steps = r.ceil() as i32;
    for dy in 0..r_steps {
        let dy_f = dy as f32;
        let y_dist = r - dy_f - 0.5;
        let dx = (r - (r * r - y_dist * y_dist).max(0.0).sqrt()).max(0.0);
        let slice_w = width - 2.0 * dx;
        if slice_w > 0.0 {
            rects.push(RenderRect::new(x + dx, y + dy_f, slice_w, 1.0, color, alpha));
            rects.push(RenderRect::new(
                x + dx,
                y + height - 1.0 - dy_f,
                slice_w,
                1.0,
                color,
                alpha,
            ));
        }
    }
    let mid_y = y + r_steps as f32;
    let mid_h = height - 2.0 * (r_steps as f32);
    if mid_h > 0.0 {
        rects.push(RenderRect::new(x, mid_y, width, mid_h, color, alpha));
    }
}

/// Push horizontal slices forming a rectangle with selectively rounded top corners.
pub fn push_top_rounded_rect(
    rects: &mut Vec<RenderRect>,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
    round_left: bool,
    round_right: bool,
    color: Rgb,
    alpha: f32,
) {
    if width <= 0.0 || height <= 0.0 || alpha <= 0.0 {
        return;
    }
    let r = radius.min(width);
    if r <= 1.0 || (!round_left && !round_right) {
        rects.push(RenderRect::new(x, y, width, height, color, alpha));
        return;
    }
    let max_steps = (r.ceil() as i32).min(height.ceil() as i32);
    for dy in 0..max_steps {
        let dy_f = dy as f32;
        let y_dist = (r - dy_f - 0.5).max(0.0);
        let dx = (r - (r * r - y_dist * y_dist).max(0.0).sqrt()).max(0.0);
        let left_dx = if round_left { dx } else { 0.0 };
        let right_dx = if round_right { dx } else { 0.0 };
        let slice_w = width - left_dx - right_dx;
        if slice_w > 0.0 {
            let slice_h = if dy == max_steps - 1 && height < (max_steps as f32) {
                height - dy_f
            } else {
                1.0
            };
            rects.push(RenderRect::new(x + left_dx, y + dy_f, slice_w, slice_h, color, alpha));
        }
    }
    let mid_y = y + max_steps as f32;
    let mid_h = height - max_steps as f32;
    if mid_h > 0.0 {
        rects.push(RenderRect::new(x, mid_y, width, mid_h, color, alpha));
    }
}

/// Draw a crisp, symmetrically centered "X" cross mark into `rects`.
pub fn push_cross(
    rects: &mut Vec<RenderRect>,
    cx: f32,
    cy: f32,
    arm: f32,
    thickness: f32,
    color: Rgb,
    alpha: f32,
) {
    let half_th = thickness / 2.0;
    let i_arm = arm.round() as i32;
    for dy in -i_arm..=i_arm {
        let dy_f = dy as f32;
        let y = (cy + dy_f).round();
        // Diagonal 1: top-left to bottom-right
        let x1 = (cx + dy_f - half_th).round();
        // Diagonal 2: bottom-left to top-right
        let x2 = (cx - dy_f - half_th).round();

        if (x1 - x2).abs() < thickness {
            let left = x1.min(x2);
            let right = (x1 + thickness).max(x2 + thickness);
            rects.push(RenderRect::new(left, y, right - left, 1.0, color, alpha));
        } else {
            rects.push(RenderRect::new(x1, y, thickness, 1.0, color, alpha));
            rects.push(RenderRect::new(x2, y, thickness, 1.0, color, alpha));
        }
    }
}

/// Draw the top tab bar supporting Segmented and Pills styles.
pub fn draw_tab_bar(
    display: &mut Display,
    config: &AlacrittyConfig,
    tabs: &[TabHeader],
    active_tab_index: usize,
    hovered_tab: Option<usize>,
    hovered_close: Option<usize>,
) -> Vec<TabRect> {
    let scale_factor = display.window.scale_factor as f32;
    let frame_offset = (config.window.frame.offset * scale_factor).max(0.0);
    let frame_thickness = (config.window.frame.thickness * scale_factor).max(0.0);
    let frame_inset = frame_offset + frame_thickness;
    let inner_radius = (config.window_radius() * scale_factor - frame_inset).max(0.0);

    let tab_bar_height = if display.size_info.tab_bar_height() > 0.0 {
        display.size_info.tab_bar_height()
    } else {
        let font_height = display.tab_font_line_height();
        config.tabs.calculate_height(font_height, scale_factor)
    };

    if tab_bar_height <= 0.0 || tabs.is_empty() {
        return Vec::new();
    }

    let width = display.size_info.width();
    let start_x = frame_inset;
    let start_y = frame_inset;
    let bar_width = (width - 2.0 * frame_inset).max(10.0);
    let num_tabs = tabs.len() as f32;

    let bg = config.colors.primary.background;
    let fg = config.colors.primary.foreground;
    let is_dark = (0.299 * bg.r as f32 + 0.587 * bg.g as f32 + 0.114 * bg.b as f32) < 128.0;

    let mut tab_rects = Vec::with_capacity(tabs.len());
    let mut rects = Vec::new();

    // 1. Solid opaque base matching terminal background so underlying terminal text does not show through
    push_top_rounded_rect(
        &mut rects,
        start_x,
        start_y,
        bar_width,
        tab_bar_height,
        inner_radius,
        true,
        true,
        bg,
        1.0,
    );

    // 2. Subtle bar contrast tint across entire tab bar
    let bar_tint = if is_dark { Rgb::new(0, 0, 0) } else { Rgb::new(255, 255, 255) };
    push_top_rounded_rect(
        &mut rects,
        start_x,
        start_y,
        bar_width,
        tab_bar_height,
        inner_radius,
        true,
        true,
        bar_tint,
        0.25,
    );

    // Subtle 1px bottom divider line separating tab bar from terminal canvas
    rects.push(RenderRect::new(start_x, start_y + tab_bar_height - 1.0, bar_width, 1.0, fg, 0.12));

    // Close button sizing
    let close_size = ((tab_bar_height * 0.62).round())
        .clamp(18.0 * scale_factor, (tab_bar_height - 6.0 * scale_factor).max(16.0 * scale_factor));
    let close_radius = (close_size * 0.22).round().max(3.0 * scale_factor);
    let close_hover_bg =
        if is_dark { lerp_rgb(bg, fg, 0.22) } else { lerp_rgb(bg, Rgb::new(0, 0, 0), 0.15) };

    let style = config.tabs.style;
    let is_segmented = matches!(style, commandspace_config::tab::TabStyle::Segmented);

    if is_segmented {
        // --- Segmented Style ---
        let tab_width = bar_width / num_tabs;

        let active_bg = if is_dark {
            lerp_rgb(bg, fg, 0.08)
        } else {
            lerp_rgb(bg, Rgb::new(255, 255, 255), 0.85)
        };
        let hover_bg =
            if is_dark { lerp_rgb(bg, fg, 0.04) } else { lerp_rgb(bg, Rgb::new(0, 0, 0), 0.04) };

        for (i, _) in tabs.iter().enumerate() {
            let x = start_x + i as f32 * tab_width;
            let is_active = i == active_tab_index;
            let is_tab_hovered = hovered_tab == Some(i);
            let is_close_hovered = hovered_close == Some(i);
            let is_first = i == 0;
            let is_last = i == tabs.len() - 1;

            let close_x = x + 12.0 * scale_factor;
            let close_y = start_y + ((tab_bar_height - close_size) / 2.0).round();

            tab_rects.push(TabRect {
                tab_index: i,
                x,
                y: start_y,
                width: tab_width,
                height: tab_bar_height,
                close_x,
                close_y,
                close_width: close_size,
                close_height: close_size,
            });

            if is_active {
                // Active tab segment background conforming to top rounded corners
                push_top_rounded_rect(
                    &mut rects,
                    x,
                    start_y,
                    tab_width,
                    tab_bar_height - 1.0,
                    inner_radius,
                    is_first,
                    is_last,
                    active_bg,
                    0.95,
                );
                // Subtle top accent line
                push_top_rounded_rect(
                    &mut rects,
                    x,
                    start_y,
                    tab_width,
                    2.0 * scale_factor,
                    inner_radius,
                    is_first,
                    is_last,
                    fg,
                    0.40,
                );
            } else {
                if is_tab_hovered {
                    // Inactive tab hover highlight conforming to top corners
                    push_top_rounded_rect(
                        &mut rects,
                        x,
                        start_y,
                        tab_width,
                        tab_bar_height - 1.0,
                        inner_radius,
                        is_first,
                        is_last,
                        hover_bg,
                        0.50,
                    );
                }
                // Vertical divider between tabs
                if i > 0 {
                    rects.push(RenderRect::new(
                        x,
                        start_y + 5.0 * scale_factor,
                        1.0,
                        (tab_bar_height - 10.0 * scale_factor).max(4.0),
                        fg,
                        0.12,
                    ));
                }
            }

            // Close button: ONLY appear when hovering over the tab (positioned on the left)
            if is_tab_hovered {
                if is_close_hovered {
                    push_rounded_rect(
                        &mut rects,
                        close_x,
                        close_y,
                        close_size,
                        close_size,
                        close_radius,
                        close_hover_bg,
                        0.70,
                    );
                }

                // Symmetrically centered vector close mark
                let close_cx = close_x + close_size / 2.0;
                let close_cy = close_y + close_size / 2.0;
                let cross_arm = (close_size * 0.20).round().max(3.0 * scale_factor);
                let cross_thickness = (1.2 * scale_factor).round().max(1.0);
                let (close_cross_fg, cross_alpha) = if is_close_hovered {
                    (lerp_rgb(fg, Rgb::new(255, 255, 255), 0.35), 0.95)
                } else if is_active {
                    (lerp_rgb(fg, bg, 0.30), 0.85)
                } else {
                    (lerp_rgb(fg, bg, 0.45), 0.80)
                };

                push_cross(
                    &mut rects,
                    close_cx,
                    close_cy,
                    cross_arm,
                    cross_thickness,
                    close_cross_fg,
                    cross_alpha,
                );
            }
        }
    } else {
        // --- Floating Pills Style ---
        let pad_x = (display.size_info.padding_x().max(8.0) * scale_factor).min(bar_width / 4.0);
        let available_width = (bar_width - 2.0 * pad_x).max(10.0);
        let tab_gap = 4.0 * scale_factor;
        let total_gaps = (tabs.len().saturating_sub(1)) as f32 * tab_gap;
        let max_tab_width = 260.0 * scale_factor;
        let min_tab_width = 80.0 * scale_factor;
        let tab_width =
            ((available_width - total_gaps) / num_tabs).clamp(min_tab_width, max_tab_width);

        let pill_margin_y = start_y + 4.0 * scale_factor;
        let pill_h = (tab_bar_height - 2.0 * 4.0 * scale_factor).max(20.0);
        let pill_radius =
            (if config.tabs.radius > 0.0 { config.tabs.radius } else { 6.0 }) * scale_factor;

        let active_pill_bg = if is_dark {
            lerp_rgb(bg, fg, 0.14)
        } else {
            lerp_rgb(bg, Rgb::new(255, 255, 255), 0.75)
        };
        let hover_pill_bg =
            if is_dark { lerp_rgb(bg, fg, 0.08) } else { lerp_rgb(bg, Rgb::new(0, 0, 0), 0.06) };

        for (i, _) in tabs.iter().enumerate() {
            let x = start_x + pad_x + i as f32 * (tab_width + tab_gap);
            let is_active = i == active_tab_index;
            let is_tab_hovered = hovered_tab == Some(i);
            let is_close_hovered = hovered_close == Some(i);

            let close_x = x + 8.0 * scale_factor;
            let close_y = pill_margin_y + (pill_h - close_size) / 2.0;

            tab_rects.push(TabRect {
                tab_index: i,
                x,
                y: pill_margin_y,
                width: tab_width,
                height: pill_h,
                close_x,
                close_y,
                close_width: close_size,
                close_height: close_size,
            });

            if is_active {
                push_rounded_rect(
                    &mut rects,
                    x,
                    pill_margin_y,
                    tab_width,
                    pill_h,
                    pill_radius,
                    active_pill_bg,
                    0.95,
                );
                push_rounded_rect(
                    &mut rects,
                    x + 2.0,
                    pill_margin_y,
                    tab_width - 4.0,
                    1.0,
                    1.0,
                    fg,
                    0.15,
                );
            } else if is_tab_hovered {
                push_rounded_rect(
                    &mut rects,
                    x,
                    pill_margin_y,
                    tab_width,
                    pill_h,
                    pill_radius,
                    hover_pill_bg,
                    0.40,
                );
            }

            if is_tab_hovered {
                if is_close_hovered {
                    push_rounded_rect(
                        &mut rects,
                        close_x,
                        close_y,
                        close_size,
                        close_size,
                        close_radius,
                        close_hover_bg,
                        0.70,
                    );
                }

                // Symmetrically centered vector close mark
                let close_cx = close_x + close_size / 2.0;
                let close_cy = close_y + close_size / 2.0;
                let cross_arm = (close_size * 0.20).round().max(3.0 * scale_factor);
                let cross_thickness = (1.2 * scale_factor).round().max(1.0);
                let (close_cross_fg, cross_alpha) = if is_close_hovered {
                    (lerp_rgb(fg, Rgb::new(255, 255, 255), 0.35), 0.95)
                } else if is_active {
                    (lerp_rgb(fg, bg, 0.30), 0.85)
                } else {
                    (lerp_rgb(fg, bg, 0.45), 0.80)
                };

                push_cross(
                    &mut rects,
                    close_cx,
                    close_cy,
                    cross_arm,
                    cross_thickness,
                    close_cross_fg,
                    cross_alpha,
                );
            }
        }
    }

    // Small dot marking tabs with notifications that have not been viewed yet.
    let indicator_height = (7.0 * scale_factor).round().max(4.0);
    let indicator_inset = 9.0 * scale_factor;
    for (i, tab) in tabs.iter().enumerate() {
        if !tab.pending_notification {
            continue;
        }

        let rect = &tab_rects[i];
        let x = rect.x + rect.width - indicator_inset - indicator_height;
        let y = rect.y + (rect.height - indicator_height) / 2.0;
        push_rounded_rect(
            &mut rects,
            x,
            y,
            indicator_height,
            indicator_height,
            indicator_height / 2.0,
            config.colors.normal.blue,
            1.0,
        );
    }

    // Draw background and indicator rectangles
    let metrics = display.glyph_cache.font_metrics();
    display.renderer.draw_rects(&display.size_info, &metrics, rects);

    // 2. Draw tab titles with 1:1 pixel scale (no stretch, proportional advances)
    let tab_metrics = display.glyph_cache.tab_font_metrics;
    let tab_cell_width = 1.0_f32; // Exact pixel coordinates
    let tab_cell_height = (tab_metrics.line_height as f32).round().max(1.0);
    let tab_size_info = SizeInfo::with_tab_bar(
        display.size_info.width(),
        display.size_info.height(),
        tab_cell_width,
        tab_cell_height,
        0.0,
        0.0,
        tab_bar_height,
        false,
    );

    let y_offset = ((tab_bar_height - tab_cell_height) / 2.0).round().max(0.0);
    display.renderer.resize_tab_bar(
        display.size_info.width(),
        display.size_info.height(),
        tab_bar_height,
        start_y + y_offset,
    );

    let active_fg = fg;
    let inactive_fg = lerp_rgb(fg, bg, 0.35);
    let hovered_fg = lerp_rgb(fg, bg, 0.15);

    let mut text_cells = Vec::new();

    for (i, tab) in tabs.iter().enumerate() {
        let is_active = i == active_tab_index;
        let is_tab_hovered = hovered_tab == Some(i);

        let tab_fg = if is_active {
            active_fg
        } else if is_tab_hovered {
            hovered_fg
        } else {
            inactive_fg
        };

        let rect = &tab_rects[i];
        let x = rect.x;
        let tab_width = rect.width;
        let close_x = rect.close_x;

        let indicator_padding =
            if tab.pending_notification { indicator_height + 8.0 * scale_factor } else { 0.0 };
        let max_text_w =
            (tab_width - close_size - 32.0 * scale_factor - indicator_padding).max(10.0);
        let display_title = display.glyph_cache.truncate_tab_text(&tab.title, max_text_w);
        let title_w = display.glyph_cache.measure_tab_text(&display_title);

        let min_x = close_x + close_size + 10.0 * scale_factor;
        let centered_x = x + (tab_width - title_w) / 2.0;
        let start_x = if is_segmented { centered_x.max(min_x).round() } else { centered_x.round() };

        if !display_title.is_empty() {
            display.glyph_cache.push_tab_text_cells(
                start_x,
                tab_fg,
                bg,
                0.0,
                &display_title,
                &mut text_cells,
            );
        }
    }

    if !text_cells.is_empty() {
        display.renderer.draw_tab_cells(
            &tab_size_info,
            &mut display.glyph_cache,
            text_cells.into_iter(),
        );
    }

    // Restore terminal viewport and projection
    display.renderer.resize(&display.size_info);

    tab_rects
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_push_cross_symmetry() {
        let mut rects = Vec::new();
        let cx = 50.0;
        let cy = 20.0;
        let arm = 4.0;
        let thickness = 1.0;
        let color = Rgb::new(255, 255, 255);
        let alpha = 1.0;

        push_cross(&mut rects, cx, cy, arm, thickness, color, alpha);

        assert!(!rects.is_empty());

        // Check vertical bounds: from cy - arm to cy + arm
        let min_y = rects.iter().map(|r| r.y).fold(f32::INFINITY, f32::min);
        let max_y = rects.iter().map(|r| r.y).fold(f32::NEG_INFINITY, f32::max);
        assert_eq!(min_y, cy - arm);
        assert_eq!(max_y, cy + arm);

        // Check horizontal symmetry around cx
        let min_x = rects.iter().map(|r| r.x).fold(f32::INFINITY, f32::min);
        let max_x = rects.iter().map(|r| r.x + r.width).fold(f32::NEG_INFINITY, f32::max);
        let center_offset = ((min_x + max_x) / 2.0 - cx).abs();
        assert!(
            center_offset <= 0.5,
            "cross center should be within 0.5px of cx, got offset {center_offset}"
        );
    }

    #[test]
    fn test_lerp_rgb() {
        let a = Rgb::new(0, 100, 200);
        let b = Rgb::new(100, 200, 0);

        assert_eq!(lerp_rgb(a, b, 0.0), a);
        assert_eq!(lerp_rgb(a, b, 1.0), b);
        assert_eq!(lerp_rgb(a, b, 0.5), Rgb::new(50, 150, 100));
    }
}
