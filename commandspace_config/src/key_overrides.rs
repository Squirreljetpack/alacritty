use keyboard_types::{Code, Modifiers};
use winit::keyboard::{Key, ModifiersState, NamedKey};

use crate::action::Action;
use crate::bindings::{BindingKey, BindingMode, KeyBinding, KeyLocation};
use crate::global_bindings::HotKey;

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct KeyOverride {
    pub hotkey: HotKey,
    pub action: Action,
}

impl KeyOverride {
    pub fn to_key_binding(&self) -> KeyBinding {
        KeyBinding {
            trigger: code_to_binding_key(self.hotkey.key),
            mods: hotkey_mods_to_winit(self.hotkey.mods),
            action: self.action.clone(),
            mode: BindingMode::empty(),
            notmode: BindingMode::empty(),
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(transparent)]
pub struct KeyOverrides(pub Vec<KeyOverride>);

impl Default for KeyOverrides {
    fn default() -> Self {
        #[cfg(target_os = "macos")]
        let mut defaults = vec![
            KeyOverride {
                hotkey: HotKey::new(Modifiers::META, Code::KeyT),
                action: Action::CreateTab,
            },
            KeyOverride {
                hotkey: HotKey::new(Modifiers::META, Code::KeyW),
                action: Action::CloseTab,
            },
            KeyOverride {
                hotkey: HotKey::new(Modifiers::CONTROL, Code::Tab),
                action: Action::SelectNextTab,
            },
            KeyOverride {
                hotkey: HotKey::new(Modifiers::CONTROL | Modifiers::SHIFT, Code::Tab),
                action: Action::SelectPreviousTab,
            },
            KeyOverride {
                hotkey: HotKey::new(Modifiers::META, Code::KeyL),
                action: Action::Window(crate::action::WindowAction::ToggleMaximized),
            },
        ];

        #[cfg(not(target_os = "macos"))]
        let mut defaults = vec![
            KeyOverride {
                hotkey: HotKey::new(Modifiers::CONTROL | Modifiers::SHIFT, Code::KeyT),
                action: Action::CreateTab,
            },
            KeyOverride {
                hotkey: HotKey::new(Modifiers::CONTROL | Modifiers::SHIFT, Code::KeyW),
                action: Action::CloseTab,
            },
            KeyOverride {
                hotkey: HotKey::new(Modifiers::CONTROL, Code::Tab),
                action: Action::SelectNextTab,
            },
            KeyOverride {
                hotkey: HotKey::new(Modifiers::CONTROL | Modifiers::SHIFT, Code::Tab),
                action: Action::SelectPreviousTab,
            },
            KeyOverride {
                hotkey: HotKey::new(Modifiers::CONTROL | Modifiers::SHIFT, Code::KeyL),
                action: Action::Window(crate::action::WindowAction::ToggleMaximized),
            },
        ];

        defaults.push(KeyOverride {
            hotkey: HotKey::new(Modifiers::CONTROL, Code::KeyV),
            action: Action::Paste,
        });

        Self(defaults)
    }
}

impl KeyOverrides {
    /// Apply these overrides to modify Alacritty bindings (default mode only).
    pub fn apply_to(&self, bindings: &mut Vec<KeyBinding>) {
        for over in &self.0 {
            let target = over.to_key_binding();
            bindings.retain(|existing| {
                if !existing.triggers_match(&target) {
                    return true;
                }
                // Do not remove bindings that strictly require specialized modes
                let requires_special_mode = existing.mode.contains(BindingMode::VI)
                    || existing.mode.contains(BindingMode::SEARCH);
                requires_special_mode
            });
            bindings.insert(0, target);
        }
    }
}

pub fn hotkey_mods_to_winit(mods: Modifiers) -> ModifiersState {
    let mut state = ModifiersState::empty();
    if mods.contains(Modifiers::SHIFT) {
        state |= ModifiersState::SHIFT;
    }
    if mods.contains(Modifiers::CONTROL) {
        state |= ModifiersState::CONTROL;
    }
    if mods.contains(Modifiers::ALT) {
        state |= ModifiersState::ALT;
    }
    if mods.contains(Modifiers::SUPER) || mods.contains(Modifiers::META) {
        state |= ModifiersState::META;
    }
    state
}

pub fn code_to_binding_key(code: Code) -> BindingKey {
    match code {
        Code::KeyA => BindingKey::Keycode { key: Key::Character("a".into()), location: KeyLocation::Any },
        Code::KeyB => BindingKey::Keycode { key: Key::Character("b".into()), location: KeyLocation::Any },
        Code::KeyC => BindingKey::Keycode { key: Key::Character("c".into()), location: KeyLocation::Any },
        Code::KeyD => BindingKey::Keycode { key: Key::Character("d".into()), location: KeyLocation::Any },
        Code::KeyE => BindingKey::Keycode { key: Key::Character("e".into()), location: KeyLocation::Any },
        Code::KeyF => BindingKey::Keycode { key: Key::Character("f".into()), location: KeyLocation::Any },
        Code::KeyG => BindingKey::Keycode { key: Key::Character("g".into()), location: KeyLocation::Any },
        Code::KeyH => BindingKey::Keycode { key: Key::Character("h".into()), location: KeyLocation::Any },
        Code::KeyI => BindingKey::Keycode { key: Key::Character("i".into()), location: KeyLocation::Any },
        Code::KeyJ => BindingKey::Keycode { key: Key::Character("j".into()), location: KeyLocation::Any },
        Code::KeyK => BindingKey::Keycode { key: Key::Character("k".into()), location: KeyLocation::Any },
        Code::KeyL => BindingKey::Keycode { key: Key::Character("l".into()), location: KeyLocation::Any },
        Code::KeyM => BindingKey::Keycode { key: Key::Character("m".into()), location: KeyLocation::Any },
        Code::KeyN => BindingKey::Keycode { key: Key::Character("n".into()), location: KeyLocation::Any },
        Code::KeyO => BindingKey::Keycode { key: Key::Character("o".into()), location: KeyLocation::Any },
        Code::KeyP => BindingKey::Keycode { key: Key::Character("p".into()), location: KeyLocation::Any },
        Code::KeyQ => BindingKey::Keycode { key: Key::Character("q".into()), location: KeyLocation::Any },
        Code::KeyR => BindingKey::Keycode { key: Key::Character("r".into()), location: KeyLocation::Any },
        Code::KeyS => BindingKey::Keycode { key: Key::Character("s".into()), location: KeyLocation::Any },
        Code::KeyT => BindingKey::Keycode { key: Key::Character("t".into()), location: KeyLocation::Any },
        Code::KeyU => BindingKey::Keycode { key: Key::Character("u".into()), location: KeyLocation::Any },
        Code::KeyV => BindingKey::Keycode { key: Key::Character("v".into()), location: KeyLocation::Any },
        Code::KeyW => BindingKey::Keycode { key: Key::Character("w".into()), location: KeyLocation::Any },
        Code::KeyX => BindingKey::Keycode { key: Key::Character("x".into()), location: KeyLocation::Any },
        Code::KeyY => BindingKey::Keycode { key: Key::Character("y".into()), location: KeyLocation::Any },
        Code::KeyZ => BindingKey::Keycode { key: Key::Character("z".into()), location: KeyLocation::Any },

        Code::Digit0 => BindingKey::Keycode { key: Key::Character("0".into()), location: KeyLocation::Standard },
        Code::Digit1 => BindingKey::Keycode { key: Key::Character("1".into()), location: KeyLocation::Standard },
        Code::Digit2 => BindingKey::Keycode { key: Key::Character("2".into()), location: KeyLocation::Standard },
        Code::Digit3 => BindingKey::Keycode { key: Key::Character("3".into()), location: KeyLocation::Standard },
        Code::Digit4 => BindingKey::Keycode { key: Key::Character("4".into()), location: KeyLocation::Standard },
        Code::Digit5 => BindingKey::Keycode { key: Key::Character("5".into()), location: KeyLocation::Standard },
        Code::Digit6 => BindingKey::Keycode { key: Key::Character("6".into()), location: KeyLocation::Standard },
        Code::Digit7 => BindingKey::Keycode { key: Key::Character("7".into()), location: KeyLocation::Standard },
        Code::Digit8 => BindingKey::Keycode { key: Key::Character("8".into()), location: KeyLocation::Standard },
        Code::Digit9 => BindingKey::Keycode { key: Key::Character("9".into()), location: KeyLocation::Standard },

        Code::Enter => BindingKey::Keycode { key: Key::Named(NamedKey::Enter), location: KeyLocation::Standard },
        Code::NumpadEnter => BindingKey::Keycode { key: Key::Named(NamedKey::Enter), location: KeyLocation::Numpad },
        Code::Tab => BindingKey::Keycode { key: Key::Named(NamedKey::Tab), location: KeyLocation::Any },
        Code::Space => BindingKey::Keycode { key: Key::Character(" ".into()), location: KeyLocation::Any },
        Code::Backspace => BindingKey::Keycode { key: Key::Named(NamedKey::Backspace), location: KeyLocation::Any },
        Code::Escape => BindingKey::Keycode { key: Key::Named(NamedKey::Escape), location: KeyLocation::Any },
        Code::Home => BindingKey::Keycode { key: Key::Named(NamedKey::Home), location: KeyLocation::Any },
        Code::End => BindingKey::Keycode { key: Key::Named(NamedKey::End), location: KeyLocation::Any },
        Code::PageUp => BindingKey::Keycode { key: Key::Named(NamedKey::PageUp), location: KeyLocation::Any },
        Code::PageDown => BindingKey::Keycode { key: Key::Named(NamedKey::PageDown), location: KeyLocation::Any },
        Code::ArrowUp => BindingKey::Keycode { key: Key::Named(NamedKey::ArrowUp), location: KeyLocation::Any },
        Code::ArrowDown => BindingKey::Keycode { key: Key::Named(NamedKey::ArrowDown), location: KeyLocation::Any },
        Code::ArrowLeft => BindingKey::Keycode { key: Key::Named(NamedKey::ArrowLeft), location: KeyLocation::Any },
        Code::ArrowRight => BindingKey::Keycode { key: Key::Named(NamedKey::ArrowRight), location: KeyLocation::Any },

        Code::Minus => BindingKey::Keycode { key: Key::Character("-".into()), location: KeyLocation::Standard },
        Code::Equal => BindingKey::Keycode { key: Key::Character("=".into()), location: KeyLocation::Standard },
        Code::BracketLeft => BindingKey::Keycode { key: Key::Character("[".into()), location: KeyLocation::Any },
        Code::BracketRight => BindingKey::Keycode { key: Key::Character("]".into()), location: KeyLocation::Any },
        Code::Backslash => BindingKey::Keycode { key: Key::Character("\\".into()), location: KeyLocation::Any },
        Code::Semicolon => BindingKey::Keycode { key: Key::Character(";".into()), location: KeyLocation::Any },
        Code::Quote => BindingKey::Keycode { key: Key::Character("'".into()), location: KeyLocation::Any },
        Code::Comma => BindingKey::Keycode { key: Key::Character(",".into()), location: KeyLocation::Standard },
        Code::Period => BindingKey::Keycode { key: Key::Character(".".into()), location: KeyLocation::Standard },
        Code::Slash => BindingKey::Keycode { key: Key::Character("/".into()), location: KeyLocation::Standard },

        Code::F1 => BindingKey::Keycode { key: Key::Named(NamedKey::F1), location: KeyLocation::Any },
        Code::F2 => BindingKey::Keycode { key: Key::Named(NamedKey::F2), location: KeyLocation::Any },
        Code::F3 => BindingKey::Keycode { key: Key::Named(NamedKey::F3), location: KeyLocation::Any },
        Code::F4 => BindingKey::Keycode { key: Key::Named(NamedKey::F4), location: KeyLocation::Any },
        Code::F5 => BindingKey::Keycode { key: Key::Named(NamedKey::F5), location: KeyLocation::Any },
        Code::F6 => BindingKey::Keycode { key: Key::Named(NamedKey::F6), location: KeyLocation::Any },
        Code::F7 => BindingKey::Keycode { key: Key::Named(NamedKey::F7), location: KeyLocation::Any },
        Code::F8 => BindingKey::Keycode { key: Key::Named(NamedKey::F8), location: KeyLocation::Any },
        Code::F9 => BindingKey::Keycode { key: Key::Named(NamedKey::F9), location: KeyLocation::Any },
        Code::F10 => BindingKey::Keycode { key: Key::Named(NamedKey::F10), location: KeyLocation::Any },
        Code::F11 => BindingKey::Keycode { key: Key::Named(NamedKey::F11), location: KeyLocation::Any },
        Code::F12 => BindingKey::Keycode { key: Key::Named(NamedKey::F12), location: KeyLocation::Any },

        Code::Copy => BindingKey::Keycode { key: Key::Named(NamedKey::Copy), location: KeyLocation::Any },
        Code::Paste => BindingKey::Keycode { key: Key::Named(NamedKey::Paste), location: KeyLocation::Any },
        Code::Cut => BindingKey::Keycode { key: Key::Named(NamedKey::Cut), location: KeyLocation::Any },

        _ => BindingKey::Keycode { key: Key::Named(NamedKey::Unidentified), location: KeyLocation::Any },
    }
}
