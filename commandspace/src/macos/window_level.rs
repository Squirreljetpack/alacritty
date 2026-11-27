//! The level the panel's window sits at.
//!
//! The panel overlays other applications and fullscreen Spaces at `NSStatusWindowLevel`, which also
//! puts it over a system prompt asking for a permission: the prompt asks, the panel covers it, and
//! the program that triggered it looks broken. Prompts are ordinary windows at their own level, so
//! while any prompt overlaps the panel, the panel drops to that prompt's level and orders itself
//! directly beneath it until the prompt closes.

use std::cmp::Reverse;

use objc2_app_kit::{NSFloatingWindowLevel, NSStatusWindowLevel, NSWindow, NSWindowOrderingMode};
use objc2_core_foundation::{CFDictionary, CFNumber, CFString, CFType, CGRect, ConcreteType};
use objc2_core_graphics::{
    CGWindowListCopyWindowInfo, CGWindowListOption, CGRectMakeWithDictionaryRepresentation,
    kCGNullWindowID, kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer, kCGWindowNumber,
    kCGWindowOwnerName,
};

/// Put the panel at the level its focus calls for, yielding to any overlapping system prompt.
pub fn sync(window: &NSWindow, focused: bool) {
    let base_level = if focused { NSStatusWindowLevel } else { NSFloatingWindowLevel };
    let our_wid = window.windowNumber();

    if our_wid > 0 {
        if let Some(prompt) = find_overlapping_prompt(our_wid, base_level) {
            let prev_level = window.level();
            let level_changed = prev_level != prompt.layer;
            if level_changed {
                window.setLevel(prompt.layer);
            }
            if level_changed || prompt.behind_panel {
                log::trace!(
                    "[macos_win] window_level::sync yield: wid={our_wid} focused={focused} \
                     prev_level={prev_level} prompt_wid={} prompt_layer={} behind_panel={}",
                    prompt.window_id,
                    prompt.layer,
                    prompt.behind_panel,
                );
                window.orderWindow_relativeTo(NSWindowOrderingMode::Below, prompt.window_id);
            }
            return;
        }
    }

    let prev_level = window.level();
    if prev_level != base_level {
        log::trace!(
            "[macos_win] window_level::sync restore: wid={our_wid} focused={focused} \
             prev_level={prev_level} base_level={base_level}",
        );
        window.setLevel(base_level);
        if focused {
            window.orderFrontRegardless();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OverlappingPrompt {
    window_id: isize,
    layer: isize,
    behind_panel: bool,
}

#[derive(Clone, Copy)]
struct PromptCandidate {
    index: isize,
    window_id: isize,
    layer: isize,
    bounds: CGRect,
}

pub(super) fn rect_from_dict(dict: &CFDictionary) -> Option<CGRect> {
    let mut rect = CGRect::default();
    let ok = unsafe { CGRectMakeWithDictionaryRepresentation(Some(dict), &mut rect) };
    (ok && rect.size.width > 0.0 && rect.size.height > 0.0).then_some(rect)
}

fn rects_intersect(a: CGRect, b: CGRect) -> bool {
    a.origin.x < b.origin.x + b.size.width
        && a.origin.x + a.size.width > b.origin.x
        && a.origin.y < b.origin.y + b.size.height
        && a.origin.y + a.size.height > b.origin.y
}

pub(super) fn cf_dict_get<'a, T: ConcreteType>(
    dict: &'a CFDictionary,
    key: &CFString,
) -> Option<&'a T> {
    let ptr = unsafe { dict.value((key as *const CFString).cast()) };
    let cf_type = unsafe { ptr.cast::<CFType>().as_ref() }?;
    cf_type.downcast_ref::<T>()
}

/// Processes that ask for a permission in a window of their own.
fn is_system_prompt_owner(owner: &str) -> bool {
    matches!(
        owner,
        "universalAccessAuthWarn"
            | "UserNotificationCenter"
            | "SecurityAgent"
            | "CoreServicesUIAgent"
            | "LocalAuthentication"
            | "coreautha"
    )
}

fn matches_system_prompt_owner(owner: &CFString) -> bool {
    // SAFETY: The dictionary from `CGWindowListCopyWindowInfo` is immutable.
    if let Some(s) = unsafe { owner.as_str_unchecked() } {
        is_system_prompt_owner(s)
    } else {
        is_system_prompt_owner(&owner.to_string())
    }
}

/// Choose the prompt to yield to among overlapping system prompts at or below `base_level`.
///
/// Picking the lowest layer ensures no lower prompt stays covered; breaking ties toward the
/// backmost prompt (`Reverse(index)`) ensures ordering directly below it clears every prompt at
/// that layer.
fn pick_yield_target(
    candidates: impl IntoIterator<Item = PromptCandidate>,
    our_index: isize,
    our_bounds: CGRect,
    base_level: isize,
) -> Option<OverlappingPrompt> {
    candidates
        .into_iter()
        .filter(|c| c.layer <= base_level && rects_intersect(c.bounds, our_bounds))
        .min_by_key(|c| (c.layer, Reverse(c.index)))
        .map(|c| OverlappingPrompt {
            window_id: c.window_id,
            layer: c.layer,
            behind_panel: c.index > our_index,
        })
}

/// The system prompt the panel must yield to, read from the window server's on-screen list.
fn find_overlapping_prompt(our_wid: isize, base_level: isize) -> Option<OverlappingPrompt> {
    let (key_number, key_bounds, key_alpha, key_owner, key_layer) = unsafe {
        (kCGWindowNumber, kCGWindowBounds, kCGWindowAlpha, kCGWindowOwnerName, kCGWindowLayer)
    };

    let array =
        CGWindowListCopyWindowInfo(CGWindowListOption::OptionOnScreenOnly, kCGNullWindowID)?;
    let count = array.count();
    let mut our_index = None;
    let mut our_bounds = None;
    let mut candidates = Vec::new();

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

        if wid == our_wid {
            our_index = Some(index);
            our_bounds =
                cf_dict_get::<CFDictionary>(dict, key_bounds).and_then(rect_from_dict);
            continue;
        }

        let alpha =
            cf_dict_get::<CFNumber>(dict, key_alpha).and_then(|n| n.as_f64()).unwrap_or(1.0);
        if alpha <= 0.0 {
            continue;
        }

        let Some(owner) = cf_dict_get::<CFString>(dict, key_owner) else {
            continue;
        };
        if !matches_system_prompt_owner(owner) {
            continue;
        }

        let layer =
            cf_dict_get::<CFNumber>(dict, key_layer).and_then(|n| n.as_isize()).unwrap_or(0);
        if layer > base_level {
            continue;
        }

        let Some(bounds) = cf_dict_get::<CFDictionary>(dict, key_bounds).and_then(rect_from_dict)
        else {
            continue;
        };

        candidates.push(PromptCandidate { index, window_id: wid, layer, bounds });
    }

    pick_yield_target(candidates, our_index?, our_bounds?, base_level)
}

#[cfg(test)]
mod tests {
    use objc2_core_foundation::{CGPoint, CGSize};

    use super::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    #[test]
    fn holds_yield_when_prompt_is_already_in_front() {
        let our_bounds = rect(0.0, 0.0, 400.0, 300.0);
        let candidates = [PromptCandidate {
            index: 2,
            window_id: 42,
            layer: 0,
            bounds: rect(50.0, 50.0, 100.0, 100.0),
        }];

        assert_eq!(
            pick_yield_target(candidates, 5, our_bounds, 25),
            Some(OverlappingPrompt { window_id: 42, layer: 0, behind_panel: false }),
        );
    }

    #[test]
    fn prefers_lowest_layer_and_backmost_tie() {
        let our_bounds = rect(0.0, 0.0, 400.0, 300.0);
        let candidates = [
            PromptCandidate { index: 1, window_id: 10, layer: 8, bounds: our_bounds },
            PromptCandidate { index: 3, window_id: 20, layer: 0, bounds: our_bounds },
            PromptCandidate { index: 7, window_id: 30, layer: 0, bounds: our_bounds },
        ];

        assert_eq!(
            pick_yield_target(candidates, 5, our_bounds, 25),
            Some(OverlappingPrompt { window_id: 30, layer: 0, behind_panel: true }),
        );
    }

    #[test]
    fn ignores_non_overlapping_and_higher_layer_prompts() {
        let our_bounds = rect(0.0, 0.0, 400.0, 300.0);
        let candidates = [
            PromptCandidate {
                index: 8,
                window_id: 10,
                layer: 0,
                bounds: rect(500.0, 0.0, 100.0, 100.0),
            },
            PromptCandidate { index: 9, window_id: 20, layer: 26, bounds: our_bounds },
        ];

        assert_eq!(pick_yield_target(candidates, 5, our_bounds, 25), None);
    }
}
