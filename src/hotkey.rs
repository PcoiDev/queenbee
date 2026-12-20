//! hotkey.rs presses a macro's start key inside a bee's session, so the
//! agent can set a macro running again after restarting it. Both macros
//! listen for their keys everywhere in the session (global hotkeys), so a
//! key typed into the session reaches them even while Roblox has the focus.
//!
//! The key comes from the macro's own settings and is written two ways:
//! Revolution writes "F1" or "Ctrl+Shift+F1", and AutoHotkey uses its
//! short form, where "^", "!", "+" and "#" in front of the key stand for
//! Ctrl, Alt, Shift and Windows ("^F1"). `parse` reads both into a `Hotkey`,
//! and `press` types it with `SendInput`: modifiers down, key down, a short
//! hold, key up, modifiers up. Only function keys, letters and digits are
//! understood, which covers the keys the macros offer for Start.

use std::time::Duration;

use anyhow::bail;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_F1, VK_LWIN, VK_MENU,
    VK_SHIFT,
};

/// How long `press` holds the key down. A program that looks at the keyboard
/// from time to time, instead of being told of each key, misses a key
/// released at once.
const HOLD: Duration = Duration::from_millis(80);

/// Hotkey is one key with the modifiers held while it is pressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hotkey {
    modifiers: Vec<VIRTUAL_KEY>, // pressed in this order, released in reverse
    key: VIRTUAL_KEY,            // the key itself
}

/// parse reads a key as Revolution ("Ctrl+F1") or AutoHotkey ("^F1") writes it,
/// ignoring case and spaces. It fails on an empty text, an unknown modifier
/// or a key other than F1 to F24, a letter or a digit.
pub fn parse(text: &str) -> anyhow::Result<Hotkey> {
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let mut modifiers = Vec::new();
    let key = if text.len() > 1 && text.contains('+') && !text.starts_with('+') {
        // "Ctrl+Shift+F1": every part but the last is a modifier.
        let mut parts: Vec<&str> = text.split('+').collect();
        let key = parts.pop().unwrap_or_default();
        for part in parts {
            modifiers.push(match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => VK_CONTROL,
                "alt" => VK_MENU,
                "shift" => VK_SHIFT,
                "win" | "windows" | "meta" => VK_LWIN,
                other => bail!("unknown modifier \"{other}\" in \"{text}\""),
            });
        }
        key.to_owned()
    } else {
        // AutoHotkey's short form: modifier signs, then the key.
        let mut rest = text.as_str();
        while rest.len() > 1
            && let Some(sign) = rest.chars().next()
            && let Some(modifier) = match sign {
                '^' => Some(VK_CONTROL),
                '!' => Some(VK_MENU),
                '+' => Some(VK_SHIFT),
                '#' => Some(VK_LWIN),
                _ => None,
            }
        {
            modifiers.push(modifier);
            rest = &rest[1..];
        }
        rest.to_owned()
    };
    Ok(Hotkey {
        modifiers,
        key: virtual_key(&key).ok_or_else(|| anyhow::anyhow!("unknown key \"{text}\""))?,
    })
}

/// virtual_key returns the Windows key code of F1 to F24, a letter or a
/// digit, or `None` for any other name.
fn virtual_key(name: &str) -> Option<VIRTUAL_KEY> {
    let upper = name.to_ascii_uppercase();
    if let Some(number) = upper.strip_prefix('F').and_then(|n| n.parse::<u16>().ok())
        && (1..=24).contains(&number)
    {
        // F1 to F24 have consecutive codes.
        return Some(VIRTUAL_KEY(VK_F1.0 + number - 1));
    }
    let mut chars = upper.chars();
    match (chars.next(), chars.next()) {
        // Letters and digits use their own uppercase ASCII code.
        (Some(c), None) if c.is_ascii_alphanumeric() => Some(VIRTUAL_KEY(c as u16)),
        _ => None,
    }
}

/// press types `hotkey` into this session, as if it came from the keyboard,
/// and blocks for `HOLD`. Success only means Windows took the keys, not that
/// the macro saw them: the agent checks the macro's log for that.
///
/// It fails when Windows refuses part of the input, which happens when the
/// session has no keyboard input right now (locked, or no window shows it
/// and Windows stopped its input); the agent then tries again later.
pub fn press(hotkey: &Hotkey) -> anyhow::Result<()> {
    let event = |key: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                // SAFETY: plain call.
                wScan: unsafe { MapVirtualKeyW(u32::from(key.0), MAPVK_VK_TO_VSC) } as u16,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let keys = || hotkey.modifiers.iter().chain([&hotkey.key]);
    let down: Vec<INPUT> = keys()
        .map(|&key| event(key, KEYBD_EVENT_FLAGS(0)))
        .collect();
    let up: Vec<INPUT> = keys()
        .rev()
        .map(|&key| event(key, KEYEVENTF_KEYUP))
        .collect();
    // SAFETY: each is a valid array of INPUT structures of the size given.
    let send = |inputs: &[INPUT]| unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    let mut sent = send(&down);
    std::thread::sleep(HOLD);
    // Released even if part of the press was refused: a modifier left down
    // would change every key after it.
    sent += send(&up);
    let expected = down.len() + up.len();
    if sent as usize != expected {
        bail!("Windows refused the key ({sent} of {expected} events sent)");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// parses_both_macro_formats reads the start keys as Revolution and
    /// AutoHotkey write them. A wrong reading would press the wrong key in the
    /// bee's session, so each form and each rejection is checked.
    #[test]
    fn parses_both_macro_formats() {
        let plain = |key| Hotkey {
            modifiers: Vec::new(),
            key,
        };
        assert_eq!(parse("F1").unwrap(), plain(VK_F1));
        assert_eq!(parse(" f12 ").unwrap(), plain(VIRTUAL_KEY(VK_F1.0 + 11)));
        assert_eq!(parse("k").unwrap(), plain(VIRTUAL_KEY(b'K' as u16)));
        assert_eq!(
            parse("Ctrl+Shift+F1").unwrap(),
            Hotkey {
                modifiers: vec![VK_CONTROL, VK_SHIFT],
                key: VK_F1,
            }
        );
        assert_eq!(
            parse("^!F2").unwrap(),
            Hotkey {
                modifiers: vec![VK_CONTROL, VK_MENU],
                key: VIRTUAL_KEY(VK_F1.0 + 1),
            }
        );
        assert_eq!(
            parse("+F3").unwrap(),
            Hotkey {
                modifiers: vec![VK_SHIFT],
                key: VIRTUAL_KEY(VK_F1.0 + 2),
            }
        );
        assert!(parse("").is_err());
        assert!(parse("F25").is_err());
        assert!(parse("Hyper+F1").is_err());
        assert!(parse("Enter").is_err());
    }
}
