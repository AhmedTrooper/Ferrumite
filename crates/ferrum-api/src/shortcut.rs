//! Normalizes user-defined key combinations to prevent unhandled variations in modifier inputs.

use std::collections::HashMap;
use winit::keyboard::{Key, ModifiersState, NamedKey};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ShortcutAction {
    Reload,
    ToggleFullscreen,
    ExitFullscreen,
    Close,
    Custom(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Shortcut {
    pub key: Key,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub logo: bool,
}

impl Shortcut {
    pub fn parse(pattern: &str) -> Option<Self> {
        let parts: Vec<&str> = pattern.split('+').map(|s| s.trim()).collect();
        if parts.is_empty() {
            return None;
        }

        let mut ctrl = false;
        let mut shift = false;
        let mut alt = false;
        let mut logo = false;
        let mut key_str = None;

        for part in parts {
            let lower = part.to_lowercase();
            match lower.as_str() {
                "ctrl" | "control" => ctrl = true,
                "shift" => shift = true,
                "alt" => alt = true,
                "meta" | "super" | "cmd" | "command" | "logo" => logo = true,
                other => {
                    if key_str.is_some() {
                        return None;
                    }
                    key_str = Some(other.to_string());
                }
            }
        }

        let key_str = key_str?;
        let parsed_key = parse_key(&key_str)?;

        // Normalize character keys to lowercase to ensure matching works case-insensitively
        let normalized_key = match parsed_key {
            Key::Character(c) => Key::Character(c.to_lowercase().into()),
            other => other,
        };

        Some(Shortcut {
            key: normalized_key,
            ctrl,
            shift,
            alt,
            logo,
        })
    }
}

fn parse_key(s: &str) -> Option<Key> {
    let lower = s.to_lowercase();
    match lower.as_str() {
        "f1" => Some(Key::Named(NamedKey::F1)),
        "f2" => Some(Key::Named(NamedKey::F2)),
        "f3" => Some(Key::Named(NamedKey::F3)),
        "f4" => Some(Key::Named(NamedKey::F4)),
        "f5" => Some(Key::Named(NamedKey::F5)),
        "f6" => Some(Key::Named(NamedKey::F6)),
        "f7" => Some(Key::Named(NamedKey::F7)),
        "f8" => Some(Key::Named(NamedKey::F8)),
        "f9" => Some(Key::Named(NamedKey::F9)),
        "f10" => Some(Key::Named(NamedKey::F10)),
        "f11" => Some(Key::Named(NamedKey::F11)),
        "f12" => Some(Key::Named(NamedKey::F12)),
        "escape" | "esc" => Some(Key::Named(NamedKey::Escape)),
        "enter" | "return" => Some(Key::Named(NamedKey::Enter)),
        "tab" => Some(Key::Named(NamedKey::Tab)),
        "space" => Some(Key::Named(NamedKey::Space)),
        "backspace" => Some(Key::Named(NamedKey::Backspace)),
        "delete" | "del" => Some(Key::Named(NamedKey::Delete)),
        "insert" | "ins" => Some(Key::Named(NamedKey::Insert)),
        "home" => Some(Key::Named(NamedKey::Home)),
        "end" => Some(Key::Named(NamedKey::End)),
        "pageup" | "pgup" => Some(Key::Named(NamedKey::PageUp)),
        "pagedown" | "pgdn" => Some(Key::Named(NamedKey::PageDown)),
        "arrowup" | "up" => Some(Key::Named(NamedKey::ArrowUp)),
        "arrowdown" | "down" => Some(Key::Named(NamedKey::ArrowDown)),
        "arrowleft" | "left" => Some(Key::Named(NamedKey::ArrowLeft)),
        "arrowright" | "right" => Some(Key::Named(NamedKey::ArrowRight)),
        character if character.chars().count() == 1 => Some(Key::Character(character.into())),
        _ => None,
    }
}

pub struct ShortcutManager {
    shortcuts: HashMap<Shortcut, ShortcutAction>,
}

impl ShortcutManager {
    pub fn new() -> Self {
        Self {
            shortcuts: HashMap::new(),
        }
    }

    pub fn register(&mut self, pattern: &str, action: ShortcutAction) -> Result<(), String> {
        let shortcut = Shortcut::parse(pattern)
            .ok_or_else(|| format!("Invalid shortcut pattern: {}", pattern))?;
        self.shortcuts.insert(shortcut, action);
        Ok(())
    }

    pub fn get_action(&self, key: &Key, modifiers: &ModifiersState) -> Option<&ShortcutAction> {
        let lookup_key = match key {
            Key::Character(c) => Key::Character(c.to_lowercase().into()),
            other => other.clone(),
        };

        let shortcut = Shortcut {
            key: lookup_key,
            ctrl: modifiers.control_key(),
            shift: modifiers.shift_key(),
            alt: modifiers.alt_key(),
            logo: modifiers.super_key(),
        };

        self.shortcuts.get(&shortcut)
    }
}

impl Default for ShortcutManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::keyboard::{Key, ModifiersState, NamedKey};

    #[test]
    fn test_shortcut_parsing() {
        let sc = Shortcut::parse("Ctrl+Shift+R").unwrap();
        assert_eq!(sc.key, Key::Character("r".into()));
        assert!(sc.ctrl);
        assert!(sc.shift);
        assert!(!sc.alt);
        assert!(!sc.logo);

        let sc2 = Shortcut::parse("F5").unwrap();
        assert_eq!(sc2.key, Key::Named(NamedKey::F5));
        assert!(!sc2.ctrl);
        assert!(!sc2.shift);

        let sc3 = Shortcut::parse("ctrl+alt+escape").unwrap();
        assert_eq!(sc3.key, Key::Named(NamedKey::Escape));
        assert!(sc3.ctrl);
        assert!(sc3.alt);
        assert!(!sc3.shift);
    }

    #[test]
    fn test_shortcut_matching() {
        let mut manager = ShortcutManager::new();
        manager.register("Ctrl+R", ShortcutAction::Reload).unwrap();
        manager
            .register("Escape", ShortcutAction::ExitFullscreen)
            .unwrap();

        // Match Ctrl+R
        let modifiers = ModifiersState::CONTROL;
        let action = manager.get_action(&Key::Character("r".into()), &modifiers);
        assert_eq!(action, Some(&ShortcutAction::Reload));

        // Match case-insensitively "R"
        let action_cap = manager.get_action(&Key::Character("R".into()), &modifiers);
        assert_eq!(action_cap, Some(&ShortcutAction::Reload));

        // Unmatched key
        let action_other = manager.get_action(&Key::Character("x".into()), &modifiers);
        assert_eq!(action_other, None);

        // Escape with no modifiers
        let action_esc =
            manager.get_action(&Key::Named(NamedKey::Escape), &ModifiersState::empty());
        assert_eq!(action_esc, Some(&ShortcutAction::ExitFullscreen));
    }
}
