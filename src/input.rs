//! Translating key presses and mouse actions into the bytes programs expect.

use alacritty_terminal::term::TermMode;
use winit::keyboard::{Key, ModifiersState, NamedKey};

/// xterm modifier parameter: 1 + shift(1) + alt(2) + ctrl(4).
fn modifier_code(mods: ModifiersState) -> u8 {
    1 + u8::from(mods.shift_key()) + 2 * u8::from(mods.alt_key()) + 4 * u8::from(mods.control_key())
}

/// Encode a key press. `base` is the key without modifiers applied and `text`
/// is what the keyboard layout produced.
pub fn encode_key(
    key: &Key,
    base: &Key,
    text: Option<&str>,
    mods: ModifiersState,
    mode: TermMode,
    alt_is_meta: bool,
) -> Option<Vec<u8>> {
    let code = modifier_code(mods);
    let alt = mods.alt_key();
    let ctrl = mods.control_key();

    if let Key::Named(named) = key {
        // Keys of the form CSI/SS3 <letter>.
        let letter = match named {
            NamedKey::ArrowUp => Some('A'),
            NamedKey::ArrowDown => Some('B'),
            NamedKey::ArrowRight => Some('C'),
            NamedKey::ArrowLeft => Some('D'),
            NamedKey::Home => Some('H'),
            NamedKey::End => Some('F'),
            _ => None,
        };
        if let Some(l) = letter {
            return Some(if code > 1 {
                format!("\x1b[1;{code}{l}").into_bytes()
            } else if mode.contains(TermMode::APP_CURSOR) {
                format!("\x1bO{l}").into_bytes()
            } else {
                format!("\x1b[{l}").into_bytes()
            });
        }
        let ss3 = match named {
            NamedKey::F1 => Some('P'),
            NamedKey::F2 => Some('Q'),
            NamedKey::F3 => Some('R'),
            NamedKey::F4 => Some('S'),
            _ => None,
        };
        if let Some(l) = ss3 {
            return Some(if code > 1 {
                format!("\x1b[1;{code}{l}").into_bytes()
            } else {
                format!("\x1bO{l}").into_bytes()
            });
        }
        let tilde = match named {
            NamedKey::Insert => Some(2),
            NamedKey::Delete => Some(3),
            NamedKey::PageUp => Some(5),
            NamedKey::PageDown => Some(6),
            NamedKey::F5 => Some(15),
            NamedKey::F6 => Some(17),
            NamedKey::F7 => Some(18),
            NamedKey::F8 => Some(19),
            NamedKey::F9 => Some(20),
            NamedKey::F10 => Some(21),
            NamedKey::F11 => Some(23),
            NamedKey::F12 => Some(24),
            _ => None,
        };
        if let Some(n) = tilde {
            return Some(if code > 1 {
                format!("\x1b[{n};{code}~").into_bytes()
            } else {
                format!("\x1b[{n}~").into_bytes()
            });
        }
        let simple: &[u8] = match named {
            NamedKey::Enter => b"\r",
            NamedKey::Escape => b"\x1b",
            NamedKey::Tab if mods.shift_key() => b"\x1b[Z",
            NamedKey::Tab => b"\t",
            NamedKey::Backspace if ctrl => b"\x08",
            NamedKey::Backspace => b"\x7f",
            NamedKey::Space if ctrl => b"\0",
            NamedKey::Space => b" ",
            _ => return None,
        };
        let mut out = Vec::new();
        if alt {
            out.push(0x1b);
        }
        out.extend_from_slice(simple);
        return Some(out);
    }

    // AltGr is reported as Ctrl+Alt on Windows; keep the produced character.
    if cfg!(windows)
        && ctrl
        && alt
        && let Some(t) = text.filter(|t| t.chars().all(|c| !c.is_control()))
    {
        return Some(t.as_bytes().to_vec());
    }

    if ctrl {
        let Key::Character(s) = base else { return None };
        let c = s.chars().next()?.to_ascii_lowercase();
        let byte = match c {
            'a'..='z' => c as u8 - b'a' + 1,
            '@' | '2' => 0,
            '[' | '3' => 27,
            '\\' | '4' => 28,
            ']' | '5' => 29,
            '^' | '6' => 30,
            '_' | '-' | '/' | '7' => 31,
            '?' | '8' => 127,
            _ => return None,
        };
        return Some(if alt { vec![0x1b, byte] } else { vec![byte] });
    }

    if alt && alt_is_meta {
        let Key::Character(s) = base else { return None };
        let s = if mods.shift_key() {
            s.to_uppercase()
        } else {
            s.to_string()
        };
        return Some([&[0x1b], s.as_bytes()].concat());
    }

    text.map(|t| t.as_bytes().to_vec())
}

/// Encode pasted text. Control characters that could escape bracketed paste or
/// trigger actions are removed.
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    let clean: String = text
        .replace("\r\n", "\r")
        .replace('\n', "\r")
        .chars()
        .filter(|&c| c == '\r' || c == '\t' || !c.is_control())
        .collect();
    if bracketed {
        format!("\x1b[200~{clean}\x1b[201~").into_bytes()
    } else {
        clean.into_bytes()
    }
}

/// Encode a mouse report. `button`: 0 left, 1 middle, 2 right, 64/65 wheel.
pub fn encode_mouse(
    button: u8,
    col: usize,
    row: usize,
    pressed: bool,
    motion: bool,
    mods: ModifiersState,
    mode: TermMode,
) -> Vec<u8> {
    let mut b = button;
    if motion {
        b += 32;
    }
    b += 4 * u8::from(mods.shift_key())
        + 8 * u8::from(mods.alt_key())
        + 16 * u8::from(mods.control_key());
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if pressed { 'M' } else { 'm' };
        format!("\x1b[<{b};{};{}{end}", col + 1, row + 1).into_bytes()
    } else {
        let b = if pressed { b } else { 3 };
        let clamp = |v: usize| (v + 33).min(255) as u8;
        vec![0x1b, b'[', b'M', b + 32, clamp(col), clamp(row)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(s: &str) -> Key {
        Key::Character(s.into())
    }

    fn named(k: NamedKey, mods: ModifiersState, mode: TermMode) -> Vec<u8> {
        encode_key(&Key::Named(k), &Key::Named(k), None, mods, mode, true).unwrap()
    }

    #[test]
    fn arrows_follow_cursor_mode() {
        let none = ModifiersState::empty();
        assert_eq!(named(NamedKey::ArrowUp, none, TermMode::empty()), b"\x1b[A");
        assert_eq!(
            named(NamedKey::ArrowUp, none, TermMode::APP_CURSOR),
            b"\x1bOA"
        );
        assert_eq!(
            named(
                NamedKey::ArrowLeft,
                ModifiersState::CONTROL,
                TermMode::empty()
            ),
            b"\x1b[1;5D"
        );
    }

    #[test]
    fn control_and_alt_characters() {
        let k = ch("c");
        let out = encode_key(
            &k,
            &k,
            Some("\x03"),
            ModifiersState::CONTROL,
            TermMode::empty(),
            true,
        );
        assert_eq!(out.unwrap(), [3]);
        let out = encode_key(
            &k,
            &k,
            Some("c"),
            ModifiersState::ALT,
            TermMode::empty(),
            true,
        );
        assert_eq!(out.unwrap(), b"\x1bc");
    }

    #[test]
    fn paste_cannot_break_out_of_brackets() {
        let out = encode_paste("a\x1b[201~rm -rf /\n", true);
        assert_eq!(out, b"\x1b[200~a[201~rm -rf /\r\x1b[201~");
    }

    #[test]
    fn sgr_mouse() {
        let out = encode_mouse(
            0,
            4,
            2,
            false,
            false,
            ModifiersState::empty(),
            TermMode::SGR_MOUSE,
        );
        assert_eq!(out, b"\x1b[<0;5;3m");
    }
}
