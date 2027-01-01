use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey};

pub const ALT_PREFIX: u8 = 0x1b;

/// Terminal modes that change how keys are encoded.
#[derive(Debug, Clone, Copy)]
pub struct KeyModes {
    pub app_cursor: bool,
    pub newline: bool,
}

/// Translate a key press into bytes for the PTY.
/// Returns `None` for keys that should not be sent (bare modifiers, dead keys).
pub fn encode_key(event: &KeyEvent, mods: ModifiersState, modes: KeyModes) -> Option<Vec<u8>> {
    let ctrl = mods.control_key();
    let alt = mods.alt_key();
    let shift = mods.shift_key();
    let mod_param = 1 + (shift as u8) + (alt as u8) * 2 + (ctrl as u8) * 4;

    if let Key::Named(named) = &event.logical_key {
        return encode_named(named, ctrl, alt, shift, mod_param, modes);
    }

    let Key::Character(chars) = &event.logical_key else {
        return None;
    };

    // Ctrl+letter and friends produce C0 control bytes.
    if ctrl && !alt {
        if let Some(byte) = ctrl_byte(chars) {
            return Some(vec![byte]);
        }
    }

    // Prefer winit's text so dead keys and layouts are handled by the OS.
    let text = match event.text.as_ref() {
        Some(text) if !text.is_empty() && !text.chars().any(char::is_control) => text.to_string(),
        _ => chars.to_string(),
    };
    if text.is_empty() {
        return None;
    }

    let mut bytes = Vec::with_capacity(text.len() + 1);
    // Alt (but not AltGr, which reports ctrl+alt) acts as an ESC prefix.
    if alt && !ctrl {
        bytes.push(ALT_PREFIX);
    }
    bytes.extend_from_slice(text.as_bytes());
    Some(bytes)
}

fn encode_named(
    named: &NamedKey,
    ctrl: bool,
    alt: bool,
    shift: bool,
    mod_param: u8,
    modes: KeyModes,
) -> Option<Vec<u8>> {
    let bytes = match named {
        NamedKey::Enter => {
            if modes.newline {
                b"\r\n".to_vec()
            } else {
                b"\r".to_vec()
            }
        }
        NamedKey::Tab => {
            if shift {
                b"\x1b[Z".to_vec()
            } else {
                b"\t".to_vec()
            }
        }
        NamedKey::Backspace => {
            if ctrl {
                vec![0x08]
            } else {
                vec![0x7f]
            }
        }
        NamedKey::Escape => vec![0x1b],
        NamedKey::Space => {
            if ctrl {
                vec![0x00]
            } else {
                vec![b' ']
            }
        }
        NamedKey::ArrowUp => cursor_key('A', mod_param, modes.app_cursor),
        NamedKey::ArrowDown => cursor_key('B', mod_param, modes.app_cursor),
        NamedKey::ArrowRight => cursor_key('C', mod_param, modes.app_cursor),
        NamedKey::ArrowLeft => cursor_key('D', mod_param, modes.app_cursor),
        NamedKey::Home => cursor_key('H', mod_param, modes.app_cursor),
        NamedKey::End => cursor_key('F', mod_param, modes.app_cursor),
        NamedKey::Insert => tilde_key(2, mod_param),
        NamedKey::Delete => tilde_key(3, mod_param),
        NamedKey::PageUp => tilde_key(5, mod_param),
        NamedKey::PageDown => tilde_key(6, mod_param),
        NamedKey::F1 => function_key('P', mod_param),
        NamedKey::F2 => function_key('Q', mod_param),
        NamedKey::F3 => function_key('R', mod_param),
        NamedKey::F4 => function_key('S', mod_param),
        NamedKey::F5 => tilde_key(15, mod_param),
        NamedKey::F6 => tilde_key(17, mod_param),
        NamedKey::F7 => tilde_key(18, mod_param),
        NamedKey::F8 => tilde_key(19, mod_param),
        NamedKey::F9 => tilde_key(20, mod_param),
        NamedKey::F10 => tilde_key(21, mod_param),
        NamedKey::F11 => tilde_key(23, mod_param),
        NamedKey::F12 => tilde_key(24, mod_param),
        _ => return None,
    };

    let mut out = bytes;
    if alt
        && !ctrl
        && !matches!(
            named,
            NamedKey::ArrowUp
                | NamedKey::ArrowDown
                | NamedKey::ArrowLeft
                | NamedKey::ArrowRight
                | NamedKey::Home
                | NamedKey::End
        )
    {
        out.insert(0, ALT_PREFIX);
    }
    Some(out)
}

/// Ctrl+char -> C0 byte. Returns None when the char has no control form.
fn ctrl_byte(chars: &str) -> Option<u8> {
    let ch = chars.chars().next()?.to_ascii_lowercase();
    match ch {
        'a'..='z' => Some(ch as u8 - b'a' + 1),
        '@' | ' ' => Some(0x00),
        '[' => Some(0x1b),
        '\\' => Some(0x1c),
        ']' => Some(0x1d),
        '^' => Some(0x1e),
        '_' => Some(0x1f),
        '?' => Some(0x7f),
        _ => None,
    }
}

fn cursor_key(final_byte: char, mod_param: u8, app_cursor: bool) -> Vec<u8> {
    if mod_param == 1 {
        if app_cursor {
            format!("\x1bO{final_byte}").into_bytes()
        } else {
            format!("\x1b[{final_byte}").into_bytes()
        }
    } else {
        format!("\x1b[1;{mod_param}{final_byte}").into_bytes()
    }
}

fn tilde_key(code: u8, mod_param: u8) -> Vec<u8> {
    if mod_param == 1 {
        format!("\x1b[{code}~").into_bytes()
    } else {
        format!("\x1b[{code};{mod_param}~").into_bytes()
    }
}

fn function_key(final_byte: char, mod_param: u8) -> Vec<u8> {
    if mod_param == 1 {
        format!("\x1bO{final_byte}").into_bytes()
    } else {
        format!("\x1b[1;{mod_param}{final_byte}").into_bytes()
    }
}

/// Encode a mouse event for the PTY.
/// `code` follows xterm button numbering (0 left, 1 middle, 2 right, 64 wheel up, 65 wheel down).
pub fn mouse_report(code: u8, col: usize, row: usize, pressed: bool, sgr: bool) -> Vec<u8> {
    if sgr {
        let final_byte = if pressed { 'M' } else { 'm' };
        return format!("\x1b[<{code};{};{}{}", col + 1, row + 1, final_byte).into_bytes();
    }

    let button = if pressed { code } else { 3 };
    vec![
        0x1b,
        b'[',
        b'M',
        32u8.saturating_add(button),
        (33u16 + col.min(222) as u16).min(255) as u8,
        (33u16 + row.min(222) as u16).min(255) as u8,
    ]
}

pub fn mouse_modifier_bits(mods: ModifiersState) -> u8 {
    let mut bits = 0;
    if mods.shift_key() {
        bits |= 4;
    }
    if mods.alt_key() {
        bits |= 8;
    }
    if mods.control_key() {
        bits |= 16;
    }
    bits
}

/// Normalize clipboard text to CR line endings and wrap it in bracketed paste markers when asked.
pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let normalized = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r");

    if bracketed {
        let mut out = Vec::with_capacity(normalized.len() + 12);
        out.extend_from_slice(b"\x1b[200~");
        out.extend_from_slice(normalized.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        return out;
    }
    normalized.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_letters_become_control_bytes() {
        assert_eq!(ctrl_byte("c"), Some(3));
        assert_eq!(ctrl_byte("A"), Some(1));
        assert_eq!(ctrl_byte("["), Some(27));
        assert_eq!(ctrl_byte("?"), Some(127));
        assert_eq!(ctrl_byte("1"), None);
    }

    #[test]
    fn arrows_follow_cursor_mode() {
        let normal = KeyModes {
            app_cursor: false,
            newline: false,
        };
        let app = KeyModes {
            app_cursor: true,
            newline: false,
        };
        assert_eq!(cursor_key('A', 1, normal.app_cursor), b"\x1b[A");
        assert_eq!(cursor_key('A', 1, app.app_cursor), b"\x1bOA");
        assert_eq!(cursor_key('A', 6, normal.app_cursor), b"\x1b[1;6A");
    }

    #[test]
    fn tilde_and_function_keys() {
        assert_eq!(tilde_key(3, 1), b"\x1b[3~");
        assert_eq!(tilde_key(3, 2), b"\x1b[3;2~");
        assert_eq!(function_key('P', 1), b"\x1bOP");
        assert_eq!(function_key('P', 6), b"\x1b[1;6P");
    }

    #[test]
    fn mouse_reports_sgr_and_normal() {
        assert_eq!(mouse_report(0, 4, 2, true, true), b"\x1b[<0;5;3M");
        assert_eq!(mouse_report(0, 4, 2, false, true), b"\x1b[<0;5;3m");
        assert_eq!(mouse_report(0, 4, 2, true, false), b"\x1b[M\x20\x25\x23");
    }

    #[test]
    fn paste_normalizes_newlines_and_wraps() {
        assert_eq!(paste_bytes("a\nb\r\nc", false), b"a\rb\rc");
        assert_eq!(paste_bytes("hi", true), b"\x1b[200~hi\x1b[201~");
    }
}
