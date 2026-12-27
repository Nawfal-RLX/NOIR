//! Keyboard shortcuts the person can choose, always written the same way: `Ctrl+Shift+S`.
//!
//! The grammar is shared with the interface (`src/services/shortcuts.ts`, which also turns a pressed key into
//! this form); `tests/fixtures/shortcuts.json` is run through both, so the two cannot drift apart. The
//! settings keep only what [`normalize_shortcut`] accepts, whatever got them there.
//!
//! * Modifiers are `Ctrl`, `Alt` and `Shift`, always written in that order. `Meta` (the Windows key) is
//!   refused: Windows keeps its combinations for itself and a page never hears them.
//! * The key is named for its place on the keyboard, not for the letter a layout prints on it: `S` is the
//!   key that makes `s` on an English keyboard and `س` on an Arabic one, so a shortcut keeps working when
//!   the layout is switched.
//! * One of Ctrl or Alt is needed (a lone letter, or Shift and a letter, is typing and the player's own
//!   keys: Space, arrows, `M`, `F`, `C`, `N`, `P`, `[`, `]`, `.`, digits ...). Function keys stand alone.
//! * What the window or the system already does with a combination is not offered: closing the window,
//!   reloading, zoom, developer tools, copy and paste, and so on.

/// Combinations the window, the web engine or the system use for themselves.
const RESERVED: &[&str] = &[
    "Alt+F4",
    "Alt+Tab",
    "Alt+ArrowLeft",
    "Alt+ArrowRight",
    "Alt+Home",
    "Ctrl+W",
    "Ctrl+Q",
    "Ctrl+R",
    "Ctrl+Shift+R",
    "Ctrl+F5",
    "Ctrl+Shift+I",
    "Ctrl+Shift+J",
    "Ctrl+Shift+C",
    "Ctrl+Tab",
    "Ctrl+Shift+Tab",
    "Ctrl+=",
    "Ctrl+-",
    "Ctrl+0",
    "Ctrl+A",
    "Ctrl+C",
    "Ctrl+V",
    "Ctrl+X",
    "Ctrl+Z",
    "Ctrl+Y",
    "Ctrl+F",
    "Ctrl+P",
    "Ctrl+U",
    "Ctrl+Alt+Delete",
    "F5",
    "F7",
    "F10",
    "F11",
    "F12",
    "Shift+F10",
];

/// Written as the interface writes them: what a key's `code` is called here.
const NAMED_KEYS: &[(&str, &[&str])] = &[
    ("Space", &["space", "spacebar"]),
    ("Enter", &["enter", "return"]),
    ("Tab", &["tab"]),
    ("Backspace", &["backspace"]),
    ("Delete", &["delete", "del"]),
    ("Insert", &["insert", "ins"]),
    ("Home", &["home"]),
    ("End", &["end"]),
    ("PageUp", &["pageup", "pgup"]),
    ("PageDown", &["pagedown", "pgdn"]),
    ("ArrowUp", &["arrowup", "up"]),
    ("ArrowDown", &["arrowdown", "down"]),
    ("ArrowLeft", &["arrowleft", "left"]),
    ("ArrowRight", &["arrowright", "right"]),
    ("PrintScreen", &["printscreen", "prtsc", "prtscn"]),
];

const PUNCTUATION: &str = "`-=[]\\;',./";

fn canonical_key(raw: &str) -> Option<String> {
    let mut chars = raw.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_alphanumeric() {
            return Some(c.to_ascii_uppercase().to_string());
        }
        if PUNCTUATION.contains(c) {
            return Some(c.to_string());
        }
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    if let Some(n) = lower.strip_prefix('f').and_then(|d| d.parse::<u8>().ok()) {
        // "f01" would parse too; the canonical spelling has no leading zero
        return ((1..=24).contains(&n) && lower.len() == 1 + n.to_string().len())
            .then(|| format!("F{n}"));
    }
    NAMED_KEYS
        .iter()
        .find(|(_, names)| names.contains(&lower.as_str()))
        .map(|(canonical, _)| (*canonical).to_string())
}

fn is_function_key(key: &str) -> bool {
    key.len() >= 2 && key.starts_with('F') && key[1..].bytes().all(|b| b.is_ascii_digit())
}

/// The shortcut in its one canonical spelling, or `None` when it is not one that can be used.
pub fn normalize_shortcut(raw: &str) -> Option<String> {
    let (mut ctrl, mut alt, mut shift) = (false, false, false);
    let mut key: Option<String> = None;
    for part in raw.split('+') {
        let part = part.trim();
        if part.is_empty() {
            return None;
        }
        let seen = match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => &mut ctrl,
            "alt" | "option" => &mut alt,
            "shift" => &mut shift,
            _ => {
                if key.is_some() {
                    return None;
                }
                key = Some(canonical_key(part)?);
                continue;
            }
        };
        if *seen {
            return None; // the same modifier twice
        }
        *seen = true;
    }
    let key = key?;
    if !(ctrl || alt || is_function_key(&key)) {
        return None;
    }
    let mut out = String::new();
    for (on, name) in [(ctrl, "Ctrl"), (alt, "Alt"), (shift, "Shift")] {
        if on {
            out.push_str(name);
            out.push('+');
        }
    }
    out.push_str(&key);
    (!RESERVED.contains(&out.as_str())).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn fixture() -> Value {
        serde_json::from_str(include_str!("../../../../tests/fixtures/shortcuts.json")).unwrap()
    }

    #[test]
    fn every_accepted_spelling_in_the_shared_list_normalises_the_same_way() {
        let f = fixture();
        let valid = f["valid"].as_array().unwrap();
        assert!(valid.len() > 20);
        for pair in valid {
            let (input, want) = (pair[0].as_str().unwrap(), pair[1].as_str().unwrap());
            assert_eq!(
                normalize_shortcut(input).as_deref(),
                Some(want),
                "{input:?}"
            );
            // normalising is idempotent: what comes out goes back in unchanged
            assert_eq!(normalize_shortcut(want).as_deref(), Some(want), "{want:?}");
        }
    }

    #[test]
    fn every_refused_spelling_in_the_shared_list_is_refused() {
        let f = fixture();
        let invalid = f["invalid"].as_array().unwrap();
        assert!(invalid.len() > 40);
        for input in invalid {
            let input = input.as_str().unwrap();
            assert_eq!(
                normalize_shortcut(input),
                None,
                "{input:?} must not be accepted"
            );
        }
    }

    #[test]
    fn the_default_is_itself_valid_and_in_canonical_form() {
        assert_eq!(
            normalize_shortcut("Ctrl+Shift+S").as_deref(),
            Some("Ctrl+Shift+S")
        );
    }

    #[test]
    fn nothing_the_player_uses_by_itself_can_be_chosen() {
        // the player's keys, bare or with Shift (see src/pages/player/usePlayerKeys.ts)
        for k in [
            "Space",
            "ArrowLeft",
            "ArrowRight",
            "ArrowUp",
            "ArrowDown",
            "M",
            "F",
            "C",
            "N",
            "P",
            "[",
            "]",
            ".",
            "/",
            "?",
            "0",
            "5",
            "Shift+ArrowLeft",
            "Shift+ArrowRight",
            "Shift+N",
            "Shift+P",
            "Escape",
        ] {
            assert_eq!(normalize_shortcut(k), None, "{k}");
        }
    }
}
