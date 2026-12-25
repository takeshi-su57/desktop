//! What can be done on the computer. Every action names the capture it was
//! decided on, and points are pixels in that capture's image: the caller never
//! needs to know about displays or scaling. `src/api.ts` has the same shapes.

use serde::Deserialize;

const MAX_TEXT: usize = 2000;
const MAX_SCROLL: u32 = 20;
/// How often one `press` may repeat its keys.
const MAX_TIMES: u32 = 20;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    fn name(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Action {
    Move {
        capture_id: String,
        x: u32,
        y: u32,
    },
    /// `hold` names modifiers kept down for the click: `ctrl`, `shift`, `ctrl+shift`.
    Click {
        capture_id: String,
        x: u32,
        y: u32,
        #[serde(default)]
        hold: Option<String>,
    },
    DoubleClick {
        capture_id: String,
        x: u32,
        y: u32,
    },
    TripleClick {
        capture_id: String,
        x: u32,
        y: u32,
    },
    RightClick {
        capture_id: String,
        x: u32,
        y: u32,
    },
    MiddleClick {
        capture_id: String,
        x: u32,
        y: u32,
    },
    /// Presses the left button at `x`, `y`, and lets go at `to_x`, `to_y`.
    Drag {
        capture_id: String,
        x: u32,
        y: u32,
        to_x: u32,
        to_y: u32,
    },
    /// `amount` is in wheel notches.
    Scroll {
        capture_id: String,
        x: u32,
        y: u32,
        direction: Direction,
        amount: u32,
    },
    Type {
        capture_id: String,
        text: String,
    },
    /// `times` presses the same keys again and again, 1 when left out.
    Press {
        capture_id: String,
        keys: String,
        #[serde(default)]
        times: Option<u32>,
    },
}

impl Action {
    /// Reads an action from outside and checks its limits.
    pub fn parse(value: serde_json::Value) -> Result<Self, String> {
        let action: Self =
            serde_json::from_value(value).map_err(|_| "That is not a valid action.".to_owned())?;
        let within_limits = match &action {
            Self::Scroll { amount, .. } => (1..=MAX_SCROLL).contains(amount),
            Self::Type { text, .. } => !text.is_empty() && text.chars().count() <= MAX_TEXT,
            Self::Click { hold: Some(hold), .. } => Modifier::parse_all(hold).is_ok(),
            Self::Press { times: Some(times), .. } => (1..=MAX_TIMES).contains(times),
            Self::Drag { x, y, to_x, to_y, .. } => (x, y) != (to_x, to_y),
            _ => true,
        };
        if within_limits { Ok(action) } else { Err("That is not a valid action.".to_owned()) }
    }

    pub fn capture_id(&self) -> &str {
        match self {
            Self::Move { capture_id, .. }
            | Self::Click { capture_id, .. }
            | Self::DoubleClick { capture_id, .. }
            | Self::TripleClick { capture_id, .. }
            | Self::RightClick { capture_id, .. }
            | Self::MiddleClick { capture_id, .. }
            | Self::Drag { capture_id, .. }
            | Self::Scroll { capture_id, .. }
            | Self::Type { capture_id, .. }
            | Self::Press { capture_id, .. } => capture_id,
        }
    }

    /// Where it happens, in pixels of the capture: both ends of a drag. None
    /// for typing and keys, which go to whatever has the focus.
    pub fn points(&self) -> Vec<(u32, u32)> {
        match self {
            Self::Move { x, y, .. }
            | Self::Click { x, y, .. }
            | Self::DoubleClick { x, y, .. }
            | Self::TripleClick { x, y, .. }
            | Self::RightClick { x, y, .. }
            | Self::MiddleClick { x, y, .. }
            | Self::Scroll { x, y, .. } => vec![(*x, *y)],
            Self::Drag { x, y, to_x, to_y, .. } => vec![(*x, *y), (*to_x, *to_y)],
            Self::Type { .. } | Self::Press { .. } => vec![],
        }
    }

    /// The action in words for the activity list. Typed text is never repeated.
    pub fn describe(&self) -> String {
        match self {
            Self::Move { x, y, .. } => format!("move to {x}, {y}"),
            // Only valid modifiers are repeated, as for `press` below.
            Self::Click { x, y, hold: Some(hold), .. } if Modifier::parse_all(hold).is_ok() => {
                format!("{} click at {x}, {y}", hold.to_lowercase())
            }
            Self::Click { x, y, .. } => format!("click at {x}, {y}"),
            Self::DoubleClick { x, y, .. } => format!("double click at {x}, {y}"),
            Self::TripleClick { x, y, .. } => format!("triple click at {x}, {y}"),
            Self::RightClick { x, y, .. } => format!("right click at {x}, {y}"),
            Self::MiddleClick { x, y, .. } => format!("middle click at {x}, {y}"),
            Self::Drag { x, y, to_x, to_y, .. } => {
                format!("drag from {x}, {y} to {to_x}, {to_y}")
            }
            Self::Scroll { x, y, direction, amount, .. } => {
                format!("scroll {} {amount} at {x}, {y}", direction.name())
            }
            Self::Type { text, .. } => format!("type {} characters", text.chars().count()),
            // Only a valid combination is repeated: anything else could be misplaced text.
            Self::Press { keys, times, .. } => match (Keys::parse(keys), times) {
                (Ok(_), Some(times @ 2..)) => {
                    format!("press {} {times} times", keys.to_lowercase())
                }
                (Ok(_), _) => format!("press {}", keys.to_lowercase()),
                (Err(_), _) => "press unknown keys".to_owned(),
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modifier {
    Ctrl,
    Alt,
    Shift,
}

impl Modifier {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "ctrl" => Self::Ctrl,
            "alt" => Self::Alt,
            "shift" => Self::Shift,
            _ => return None,
        })
    }

    /// `ctrl+shift` to its parts: at least one, none twice.
    pub fn parse_all(input: &str) -> Result<Vec<Self>, String> {
        let unknown = || "Unknown keys to hold: use ctrl, alt or shift.".to_owned();
        let mut modifiers = Vec::new();
        for part in input.to_lowercase().split('+') {
            let modifier = Self::parse(part.trim()).ok_or_else(unknown)?;
            if modifiers.contains(&modifier) {
                return Err(unknown());
            }
            modifiers.push(modifier);
        }
        Ok(modifiers)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    /// F1 to F12.
    Function(u8),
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
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keys {
    pub modifiers: Vec<Modifier>,
    pub key: Key,
}

impl Keys {
    /// `ctrl+shift+t` to its parts. The Windows key is left out on purpose.
    pub fn parse(input: &str) -> Result<Self, String> {
        let unknown = || "Unknown keys: use ctrl, alt or shift, then one key.".to_owned();
        let lower = input.to_lowercase();
        let mut parts: Vec<&str> = lower.split('+').map(str::trim).collect();
        let key = parts.pop().and_then(parse_key).ok_or_else(unknown)?;
        let mut modifiers = Vec::new();
        for part in parts {
            let modifier = Modifier::parse(part).ok_or_else(unknown)?;
            if modifiers.contains(&modifier) {
                return Err(unknown());
            }
            modifiers.push(modifier);
        }
        Ok(Self { modifiers, key })
    }
}

fn parse_key(name: &str) -> Option<Key> {
    Some(match name {
        "enter" => Key::Enter,
        "tab" => Key::Tab,
        "escape" => Key::Escape,
        "space" => Key::Space,
        "backspace" => Key::Backspace,
        "delete" => Key::Delete,
        "insert" => Key::Insert,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        _ => {
            let mut chars = name.chars();
            let first = chars.next()?;
            let rest = chars.as_str();
            if rest.is_empty() {
                let known = first.is_ascii_lowercase()
                    || first.is_ascii_digit()
                    || "-=,./;'[]\\`".contains(first);
                return known.then_some(Key::Char(first));
            }
            let number: u8 = rest.parse().ok()?;
            return (first == 'f' && (1..=12).contains(&number)).then_some(Key::Function(number));
        }
    })
}

/// Text that is a private key or a recovery phrase (same rule as the server's page control).
pub fn looks_like_secret(text: &str) -> bool {
    let text = text.trim();
    let hex = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")).unwrap_or(text);
    if hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return true;
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    matches!(words.len(), 12 | 15 | 18 | 21 | 24)
        && words
            .iter()
            .all(|w| (3..=8).contains(&w.len()) && w.chars().all(|c| c.is_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn splits_modifiers_from_the_key() {
        assert_eq!(
            Keys::parse("Ctrl+Shift+T"),
            Ok(Keys { modifiers: vec![Modifier::Ctrl, Modifier::Shift], key: Key::Char('t') })
        );
        assert_eq!(Keys::parse("f12"), Ok(Keys { modifiers: vec![], key: Key::Function(12) }));
    }

    #[test]
    fn refuses_unknown_keys() {
        for keys in ["", "ctrl", "win+r", "meta+l", "ctrl+ctrl+a", "a+b", "f13", "f0", "\u{e9}"] {
            assert!(Keys::parse(keys).is_err(), "{keys}");
        }
        assert!(Keys::parse("ctrl+;").is_ok() && Keys::parse("alt+`").is_ok());
        assert_eq!(Modifier::parse_all("Shift+ctrl"), Ok(vec![Modifier::Shift, Modifier::Ctrl]));
        for held in ["", "a", "ctrl+a", "shift+shift", "win"] {
            assert!(Modifier::parse_all(held).is_err(), "{held}");
        }
    }

    #[test]
    fn takes_known_actions_and_refuses_everything_else() {
        let ok = |value| Action::parse(value).is_ok();
        assert!(ok(json!({ "type": "double_click", "captureId": "a", "x": 1, "y": 2 })));
        assert!(!ok(json!({ "type": "click", "captureId": "a", "x": -1, "y": 2 })));
        assert!(!ok(json!({ "type": "click", "captureId": "a", "x": 1.5, "y": 2 })));
        assert!(!ok(json!({ "type": "click", "captureId": "a", "x": 1, "y": 2, "extra": 1 })));
        assert!(!ok(json!({ "type": "click", "x": 1, "y": 2 })));
        assert!(!ok(json!({ "type": "run", "captureId": "a", "command": "calc" })));
        assert!(!ok(json!({ "type": "type", "captureId": "a", "text": "" })));
        assert!(ok(
            json!({ "type": "click", "captureId": "a", "x": 1, "y": 2, "hold": "Ctrl+Shift" })
        ));
        assert!(!ok(json!({ "type": "click", "captureId": "a", "x": 1, "y": 2, "hold": "win" })));
        assert!(!ok(json!({ "type": "click", "captureId": "a", "x": 1, "y": 2, "hold": "" })));
        assert!(!ok(json!({ "type": "move", "captureId": "a", "x": 1, "y": 2, "hold": "ctrl" })));
        assert!(ok(json!({ "type": "triple_click", "captureId": "a", "x": 1, "y": 2 })));
        assert!(ok(json!({ "type": "middle_click", "captureId": "a", "x": 1, "y": 2 })));
        assert!(ok(
            json!({ "type": "drag", "captureId": "a", "x": 1, "y": 2, "toX": 30, "toY": 2 })
        ));
        assert!(!ok(
            json!({ "type": "drag", "captureId": "a", "x": 1, "y": 2, "toX": 1, "toY": 2 })
        ));
        assert!(!ok(json!({ "type": "drag", "captureId": "a", "x": 1, "y": 2 })));
        assert!(ok(json!({ "type": "press", "captureId": "a", "keys": "tab", "times": 20 })));
        assert!(!ok(json!({ "type": "press", "captureId": "a", "keys": "tab", "times": 0 })));
        assert!(!ok(json!({ "type": "press", "captureId": "a", "keys": "tab", "times": 21 })));
        assert!(ok(json!({
            "type": "scroll", "captureId": "a", "x": 1, "y": 2, "direction": "left", "amount": 2
        })));
        assert!(!ok(json!({
            "type": "scroll", "captureId": "a", "x": 1, "y": 2, "direction": "up", "amount": 21
        })));
    }

    #[test]
    fn recognises_keys_and_recovery_phrases() {
        assert!(looks_like_secret(&format!("0x{}", "ab".repeat(32))));
        assert!(looks_like_secret(&["apple"; 12].join(" ")));
        assert!(!looks_like_secret("hello there"));
    }

    #[test]
    fn never_repeats_text() {
        let text = Action::Type { capture_id: "a".into(), text: "private".into() };
        assert_eq!(text.describe(), "type 7 characters");
        let press =
            |keys: &str, times| Action::Press { capture_id: "a".into(), keys: keys.into(), times };
        assert_eq!(press("private", None).describe(), "press unknown keys");
        assert_eq!(press("Tab", Some(3)).describe(), "press tab 3 times");
        assert_eq!(press("tab", Some(1)).describe(), "press tab");
        let click = |hold: &str| Action::Click {
            capture_id: "a".into(),
            x: 1,
            y: 2,
            hold: Some(hold.into()),
        };
        assert_eq!(click("private").describe(), "click at 1, 2");
        assert_eq!(click("Shift").describe(), "shift click at 1, 2");
    }
}
