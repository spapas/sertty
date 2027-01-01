//! Configurable keyboard shortcuts: action names, default bindings, parser, matcher.

use std::collections::HashMap;

use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    NewTab,
    ClosePane,
    SplitRight,
    SplitDown,
    NextTab,
    PrevTab,
    FocusLeft,
    FocusRight,
    FocusUp,
    FocusDown,
    ResizeLeft,
    ResizeRight,
    ResizeUp,
    ResizeDown,
    Copy,
    Paste,
    Find,
    NextTheme,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ScrollPageUp,
    ScrollPageDown,
    Fullscreen,
    CloseWindow,
}

/// Action name in config, plus default key specification (comma-separated combos).
pub const ACTIONS: &[(Action, &str, &str)] = &[
    (Action::NewTab, "new_tab", "Ctrl+Shift+T"),
    (Action::ClosePane, "close_pane", "Ctrl+Shift+W"),
    (Action::SplitRight, "split_right", "Ctrl+Shift+D"),
    (Action::SplitDown, "split_down", "Ctrl+Shift+E"),
    (Action::NextTab, "next_tab", "Ctrl+Tab"),
    (Action::PrevTab, "prev_tab", "Ctrl+Shift+Tab"),
    (Action::FocusLeft, "focus_left", "Alt+Left"),
    (Action::FocusRight, "focus_right", "Alt+Right"),
    (Action::FocusUp, "focus_up", "Alt+Up"),
    (Action::FocusDown, "focus_down", "Alt+Down"),
    (Action::ResizeLeft, "resize_left", "Alt+Shift+Left"),
    (Action::ResizeRight, "resize_right", "Alt+Shift+Right"),
    (Action::ResizeUp, "resize_up", "Alt+Shift+Up"),
    (Action::ResizeDown, "resize_down", "Alt+Shift+Down"),
    (Action::Copy, "copy", "Ctrl+Shift+C, Ctrl+Insert"),
    (Action::Paste, "paste", "Ctrl+Shift+V, Shift+Insert"),
    (Action::Find, "find", "Ctrl+Shift+F"),
    (Action::NextTheme, "next_theme", "Ctrl+Shift+Y"),
    (Action::ZoomIn, "zoom_in", "Ctrl+Shift+="),
    (Action::ZoomOut, "zoom_out", "Ctrl+Shift+-"),
    (Action::ZoomReset, "zoom_reset", "Ctrl+Shift+0"),
    (Action::ScrollPageUp, "scroll_page_up", "Shift+PageUp"),
    (Action::ScrollPageDown, "scroll_page_down", "Shift+PageDown"),
    (Action::Fullscreen, "fullscreen", "F11"),
    (Action::CloseWindow, "close_window", "Alt+F4"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamedToken {
    Enter,
    Tab,
    Escape,
    Space,
    Backspace,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    Left,
    Right,
    Up,
    Down,
    F(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComboKey {
    Char(char),
    Named(NamedToken),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Combo {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: ComboKey,
}

impl Combo {
    pub fn matches(&self, event: &KeyEvent, mods: ModifiersState) -> bool {
        self.matches_key(
            &event.logical_key,
            mods.control_key(),
            mods.alt_key(),
            mods.shift_key(),
            mods.super_key(),
        )
    }

    pub fn matches_key(
        &self,
        key: &Key,
        ctrl: bool,
        alt: bool,
        shift: bool,
        super_key: bool,
    ) -> bool {
        if super_key || ctrl != self.ctrl || alt != self.alt || shift != self.shift {
            return false;
        }
        match self.key {
            ComboKey::Char(expected) => match key {
                Key::Character(text) => text
                    .chars()
                    .next()
                    .is_some_and(|c| normalize_char(c) == normalize_char(expected)),
                Key::Named(NamedKey::Space) => normalize_char(' ') == normalize_char(expected),
                _ => false,
            },
            ComboKey::Named(token) => named_matches(key, token),
        }
    }
}

/// Map shifted punctuation back to its base key so `Ctrl+Shift+=` matches `+` too.
pub fn normalize_char(c: char) -> char {
    let mapped = match c {
        '!' => '1',
        '@' => '2',
        '#' => '3',
        '$' => '4',
        '%' => '5',
        '^' => '6',
        '&' => '7',
        '*' => '8',
        '(' => '9',
        ')' => '0',
        '_' => '-',
        '+' => '=',
        '{' => '[',
        '}' => ']',
        ':' => ';',
        '"' => '\'',
        '<' => ',',
        '>' => '.',
        '?' => '/',
        '~' => '`',
        '|' => '\\',
        other => other,
    };
    mapped.to_lowercase().next().unwrap_or(mapped)
}

pub struct Bindings {
    entries: Vec<(Action, Vec<Combo>)>,
}

impl Bindings {
    pub fn from_config(overrides: &HashMap<String, String>) -> Self {
        let lower: HashMap<String, &str> = overrides
            .iter()
            .map(|(name, spec)| (name.to_ascii_lowercase(), spec.as_str()))
            .collect();
        let mut entries = Vec::with_capacity(ACTIONS.len());

        for (action, name, default_spec) in ACTIONS {
            let (spec, is_override) = match lower.get(*name) {
                Some(spec) => (*spec, true),
                None => (*default_spec, false),
            };
            let mut combos = parse_spec(name, spec);
            if is_override && !spec.trim().is_empty() && combos.is_empty() {
                eprintln!("sertty: falling back to default for key action '{name}'");
                combos = parse_spec(name, default_spec);
            }
            entries.push((*action, combos));
        }

        for key in lower.keys() {
            let known = ACTIONS
                .iter()
                .any(|(_, name, _)| name.eq_ignore_ascii_case(key));
            if !known {
                eprintln!("sertty: unknown key action '{key}' in config");
            }
        }

        Self { entries }
    }

    pub fn action_for(&self, event: &KeyEvent, mods: ModifiersState) -> Option<Action> {
        self.entries
            .iter()
            .find(|(_, combos)| combos.iter().any(|combo| combo.matches(event, mods)))
            .map(|(action, _)| *action)
    }
}

fn parse_spec(name: &str, spec: &str) -> Vec<Combo> {
    let mut combos = Vec::new();
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        match parse_combo(part) {
            Ok(combo) => combos.push(combo),
            Err(err) => eprintln!("sertty: bad key binding {name} = {part:?}: {err}"),
        }
    }
    combos
}

pub fn parse_combo(spec: &str) -> Result<Combo, String> {
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut key = None;

    for raw in spec.split('+') {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        match token.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" => alt = true,
            "shift" => shift = true,
            "win" | "super" | "meta" => return Err("Win/Super modifier is not supported".into()),
            _ => {
                if key.is_some() {
                    return Err("more than one key token".into());
                }
                key = Some(parse_key(token)?);
            }
        }
    }

    let Some(key) = key else {
        return Err("missing key".into());
    };
    if matches!(key, ComboKey::Char(_)) && !ctrl && !alt {
        return Err("character keys need Ctrl or Alt".into());
    }

    Ok(Combo {
        ctrl,
        alt,
        shift,
        key,
    })
}

fn parse_key(token: &str) -> Result<ComboKey, String> {
    let lower = token.to_ascii_lowercase();
    let named = match lower.as_str() {
        "enter" | "return" => Some(NamedToken::Enter),
        "tab" => Some(NamedToken::Tab),
        "esc" | "escape" => Some(NamedToken::Escape),
        "space" => Some(NamedToken::Space),
        "backspace" | "bksp" => Some(NamedToken::Backspace),
        "delete" | "del" => Some(NamedToken::Delete),
        "insert" | "ins" => Some(NamedToken::Insert),
        "home" => Some(NamedToken::Home),
        "end" => Some(NamedToken::End),
        "pageup" | "pgup" => Some(NamedToken::PageUp),
        "pagedown" | "pgdn" => Some(NamedToken::PageDown),
        "left" | "arrowleft" => Some(NamedToken::Left),
        "right" | "arrowright" => Some(NamedToken::Right),
        "up" | "arrowup" => Some(NamedToken::Up),
        "down" | "arrowdown" => Some(NamedToken::Down),
        _ => None,
    };
    if let Some(named) = named {
        return Ok(ComboKey::Named(named));
    }

    let symbol = match lower.as_str() {
        "plus" => Some('+'),
        "minus" => Some('-'),
        "equals" | "equal" => Some('='),
        "comma" => Some(','),
        "period" | "dot" => Some('.'),
        "slash" => Some('/'),
        "backslash" => Some('\\'),
        "semicolon" => Some(';'),
        "quote" => Some('\''),
        "backtick" => Some('`'),
        "bracketleft" => Some('['),
        "bracketright" => Some(']'),
        _ => None,
    };
    if let Some(symbol) = symbol {
        return Ok(ComboKey::Char(symbol));
    }

    if let Some(rest) = lower.strip_prefix('f') {
        if let Ok(number) = rest.parse::<u8>() {
            if (1..=12).contains(&number) {
                return Ok(ComboKey::Named(NamedToken::F(number)));
            }
            return Err(format!("unsupported function key F{number} (F1-F12 only)"));
        }
    }

    let mut chars = token.chars();
    if let (Some(ch), None) = (chars.next(), chars.next()) {
        let ch = if ch.is_alphabetic() {
            normalize_char(ch)
        } else {
            ch
        };
        return Ok(ComboKey::Char(ch));
    }
    Err(format!("unknown key '{token}'"))
}

fn named_matches(key: &Key, token: NamedToken) -> bool {
    match token {
        NamedToken::Enter => matches!(key, Key::Named(NamedKey::Enter)),
        NamedToken::Tab => matches!(key, Key::Named(NamedKey::Tab)),
        NamedToken::Escape => matches!(key, Key::Named(NamedKey::Escape)),
        NamedToken::Space => {
            matches!(key, Key::Named(NamedKey::Space))
                || matches!(key, Key::Character(text) if text.as_str() == " ")
        }
        NamedToken::Backspace => matches!(key, Key::Named(NamedKey::Backspace)),
        NamedToken::Delete => matches!(key, Key::Named(NamedKey::Delete)),
        NamedToken::Insert => matches!(key, Key::Named(NamedKey::Insert)),
        NamedToken::Home => matches!(key, Key::Named(NamedKey::Home)),
        NamedToken::End => matches!(key, Key::Named(NamedKey::End)),
        NamedToken::PageUp => matches!(key, Key::Named(NamedKey::PageUp)),
        NamedToken::PageDown => matches!(key, Key::Named(NamedKey::PageDown)),
        NamedToken::Left => matches!(key, Key::Named(NamedKey::ArrowLeft)),
        NamedToken::Right => matches!(key, Key::Named(NamedKey::ArrowRight)),
        NamedToken::Up => matches!(key, Key::Named(NamedKey::ArrowUp)),
        NamedToken::Down => matches!(key, Key::Named(NamedKey::ArrowDown)),
        NamedToken::F(1) => matches!(key, Key::Named(NamedKey::F1)),
        NamedToken::F(2) => matches!(key, Key::Named(NamedKey::F2)),
        NamedToken::F(3) => matches!(key, Key::Named(NamedKey::F3)),
        NamedToken::F(4) => matches!(key, Key::Named(NamedKey::F4)),
        NamedToken::F(5) => matches!(key, Key::Named(NamedKey::F5)),
        NamedToken::F(6) => matches!(key, Key::Named(NamedKey::F6)),
        NamedToken::F(7) => matches!(key, Key::Named(NamedKey::F7)),
        NamedToken::F(8) => matches!(key, Key::Named(NamedKey::F8)),
        NamedToken::F(9) => matches!(key, Key::Named(NamedKey::F9)),
        NamedToken::F(10) => matches!(key, Key::Named(NamedKey::F10)),
        NamedToken::F(11) => matches!(key, Key::Named(NamedKey::F11)),
        NamedToken::F(12) => matches!(key, Key::Named(NamedKey::F12)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modifiers_and_named_keys() {
        let combo = parse_combo("Ctrl+Shift+Left").unwrap();
        assert!(combo.ctrl && combo.shift && !combo.alt);
        assert_eq!(combo.key, ComboKey::Named(NamedToken::Left));

        let combo = parse_combo("F11").unwrap();
        assert!(!combo.ctrl && !combo.alt && !combo.shift);
        assert_eq!(combo.key, ComboKey::Named(NamedToken::F(11)));

        let combo = parse_combo("Ctrl+Shift+Plus").unwrap();
        assert_eq!(combo.key, ComboKey::Char('+'));
    }

    #[test]
    fn rejects_invalid_combos() {
        assert!(parse_combo("Ctrl").is_err());
        assert!(parse_combo("A").is_err());
        assert!(parse_combo("Ctrl+A+B").is_err());
        assert!(parse_combo("Super+A").is_err());
        assert!(parse_combo("Ctrl+F13").is_err());
    }

    #[test]
    fn shifted_symbols_normalize() {
        assert_eq!(normalize_char('+'), '=');
        assert_eq!(normalize_char('_'), '-');
        assert_eq!(normalize_char(')'), '0');
        assert_eq!(normalize_char('C'), 'c');
        assert_eq!(normalize_char('Ω'), 'ω');
    }

    #[test]
    fn all_default_bindings_parse() {
        let bindings = Bindings::from_config(&HashMap::new());
        for (action, name, _) in ACTIONS {
            let combos = bindings
                .entries
                .iter()
                .find(|(a, _)| a == action)
                .map(|(_, combos)| combos)
                .unwrap_or_else(|| panic!("missing action {name}"));
            assert!(!combos.is_empty(), "default for {name} must parse");
        }
    }

    #[test]
    fn overrides_and_empty_disable() {
        let mut overrides = HashMap::new();
        overrides.insert("new_tab".to_string(), "Ctrl+Alt+N".to_string());
        overrides.insert("copy".to_string(), String::new());
        let bindings = Bindings::from_config(&overrides);
        let new_tab = bindings
            .entries
            .iter()
            .find(|(a, _)| *a == Action::NewTab)
            .unwrap();
        assert_eq!(new_tab.1.len(), 1);
        assert!(new_tab.1[0].ctrl && new_tab.1[0].alt && !new_tab.1[0].shift);
        let copy = bindings
            .entries
            .iter()
            .find(|(a, _)| *a == Action::Copy)
            .unwrap();
        assert!(copy.1.is_empty());
    }

    #[test]
    fn matches_keys_and_modifiers() {
        let new_tab = parse_combo("Ctrl+Shift+T").unwrap();
        assert!(new_tab.matches_key(&Key::Character("T".into()), true, false, true, false));
        assert!(!new_tab.matches_key(&Key::Character("t".into()), true, false, false, false));
        assert!(!new_tab.matches_key(&Key::Character("t".into()), true, true, true, false));

        let zoom = parse_combo("Ctrl+Shift+=").unwrap();
        assert!(zoom.matches_key(&Key::Character("+".into()), true, false, true, false));
        assert!(zoom.matches_key(&Key::Character("=".into()), true, false, true, false));

        let f11 = parse_combo("F11").unwrap();
        assert!(f11.matches_key(&Key::Named(NamedKey::F11), false, false, false, false));
        assert!(!f11.matches_key(&Key::Named(NamedKey::F12), false, false, false, false));

        let alt_left = parse_combo("Alt+Left").unwrap();
        assert!(alt_left.matches_key(&Key::Named(NamedKey::ArrowLeft), false, true, false, false));
    }

    #[test]
    fn invalid_override_falls_back_to_default() {
        let mut overrides = HashMap::new();
        overrides.insert("new_tab".to_string(), "Ctrl+".to_string());
        let bindings = Bindings::from_config(&overrides);
        let new_tab = bindings
            .entries
            .iter()
            .find(|(a, _)| *a == Action::NewTab)
            .unwrap();
        assert_eq!(new_tab.1.len(), 1);
        assert_eq!(new_tab.1[0].key, ComboKey::Char('t'));
    }
}
