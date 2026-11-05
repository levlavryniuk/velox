//! One stroke of the keyboard as the keymap knows it, and how a user writes it down: `mod+mod+key`.
//!
//! Matching is exact and literal. Modifiers must be the ones written, and the key is the one the
//! terminal reports, with no translation for the keyboard layout. The one normalisation is that
//! a shifted letter is the lowercase letter with Shift, so `shift+e` matches whatever way the
//! terminal reports Shift+E.

use std::fmt;
use std::str::FromStr;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// The modifiers in the order a key is written, which is its canonical form.
const MODIFIERS: [(&str, KeyModifiers); 4] = [
    ("ctrl", KeyModifiers::CONTROL),
    ("alt", KeyModifiers::ALT),
    ("shift", KeyModifiers::SHIFT),
    ("super", KeyModifiers::SUPER),
];

/// The keys that have a name rather than a character.
const NAMED: [(&str, KeyCode); 14] = [
    ("enter", KeyCode::Enter),
    ("escape", KeyCode::Esc),
    ("tab", KeyCode::Tab),
    ("backspace", KeyCode::Backspace),
    ("delete", KeyCode::Delete),
    ("up", KeyCode::Up),
    ("down", KeyCode::Down),
    ("left", KeyCode::Left),
    ("right", KeyCode::Right),
    ("home", KeyCode::Home),
    ("end", KeyCode::End),
    ("pageup", KeyCode::PageUp),
    ("pagedown", KeyCode::PageDown),
    ("insert", KeyCode::Insert),
];

/// How the named keys read in a hint.
const LABELS: [(KeyCode, &str); 14] = [
    (KeyCode::Enter, "Enter"),
    (KeyCode::Esc, "Esc"),
    (KeyCode::Tab, "Tab"),
    (KeyCode::Backspace, "Backspace"),
    (KeyCode::Delete, "Delete"),
    (KeyCode::Up, "↑"),
    (KeyCode::Down, "↓"),
    (KeyCode::Left, "←"),
    (KeyCode::Right, "→"),
    (KeyCode::Home, "Home"),
    (KeyCode::End, "End"),
    (KeyCode::PageUp, "PageUp"),
    (KeyCode::PageDown, "PageDown"),
    (KeyCode::Insert, "Insert"),
];

/// The highest function key that can be bound.
const LAST_FUNCTION_KEY: u8 = 12;

/// A key and the modifiers held with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    code: KeyCode,
    modifiers: KeyModifiers,
}

impl Key {
    /// The key a terminal reported.
    pub(crate) fn from_event(event: KeyEvent) -> Self {
        let KeyEvent {
            code, modifiers, ..
        } = event;
        if code == KeyCode::BackTab {
            return Self {
                code: KeyCode::Tab,
                modifiers: modifiers | KeyModifiers::SHIFT,
            };
        }
        if let KeyCode::Char(c) = code
            && let Some(lower) = lowercase(c).filter(|lower| *lower != c)
        {
            return Self {
                code: KeyCode::Char(lower),
                modifiers: modifiers | KeyModifiers::SHIFT,
            };
        }
        Self { code, modifiers }
    }

    /// The key as a person reads it, for a hint: `Ctrl+Shift+P`, `Esc`, `↑`.
    pub(crate) fn label(self) -> String {
        let mut label = String::new();
        for (name, modifier) in MODIFIERS {
            if self.modifiers.contains(modifier) {
                label.push_str(&capitalised(name));
                label.push('+');
            }
        }
        label.push_str(&self.key_label());
        label
    }

    /// The key without its modifiers, as a person reads it.
    fn key_label(self) -> String {
        if let KeyCode::Char(c) = self.code {
            return match c {
                ' ' => "Space".to_owned(),
                c if self.modifiers.is_empty() => c.to_string(),
                c => c.to_uppercase().collect(),
            };
        }
        if let KeyCode::F(number) = self.code {
            return format!("F{number}");
        }
        let named = LABELS.iter().find(|(code, _)| *code == self.code);
        named.map_or_else(|| self.code.to_string(), |(_, text)| (*text).to_owned())
    }

    /// The character `event` types, if it is a key that produces text.
    pub(crate) fn typed(event: KeyEvent) -> Option<char> {
        let KeyCode::Char(c) = event.code else {
            return None;
        };
        Self::from_event(event).types_text().then_some(c)
    }

    /// Whether the key produces text, which the keymap leaves to typing outside the one Focus
    /// where such keys are answers.
    pub(super) fn types_text(self) -> bool {
        matches!(self.code, KeyCode::Char(_)) && shift_or_nothing(self.modifiers)
    }
}

fn shift_or_nothing(modifiers: KeyModifiers) -> bool {
    modifiers.difference(KeyModifiers::SHIFT).is_empty()
}

/// `word` with its first letter in capitals.
fn capitalised(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// `c` in lowercase, when that is a single character.
fn lowercase(c: char) -> Option<char> {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(only), None) => Some(only),
        _ => None,
    }
}

/// Why a key could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KeyError {
    Empty,
    MissingKey,
    UnknownModifier(String),
    RepeatedModifier(&'static str),
    UnknownKey(String),
    /// An uppercase letter, which is written as shift and the lowercase letter.
    Uppercase(char),
}

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "the key is empty"),
            Self::MissingKey => write!(f, "there is no key after the last `+`"),
            Self::UnknownModifier(name) => write!(
                f,
                "unknown modifier `{name}`: the modifiers are ctrl, alt, shift and super"
            ),
            Self::RepeatedModifier(name) => write!(f, "the modifier `{name}` is given twice"),
            Self::UnknownKey(name) => write!(
                f,
                "unknown key `{name}`: write one character, a name such as `enter` or `pageup`, \
                 or f1 to f{LAST_FUNCTION_KEY}"
            ),
            Self::Uppercase(c) => write!(
                f,
                "`{c}` is an uppercase letter: write `shift+{}`",
                c.to_lowercase()
            ),
        }
    }
}

impl FromStr for Key {
    type Err = KeyError;

    fn from_str(written: &str) -> Result<Self, KeyError> {
        let (modifiers, key) = split(written)?;
        let mut held = KeyModifiers::NONE;
        for name in modifiers {
            let (canonical, modifier) =
                modifier_named(name).ok_or_else(|| KeyError::UnknownModifier(name.to_owned()))?;
            if held.contains(modifier) {
                return Err(KeyError::RepeatedModifier(canonical));
            }
            held |= modifier;
        }
        Ok(Self {
            code: code_of(key)?,
            modifiers: held,
        })
    }
}

/// The modifiers and the key of a written key. The key is the last part, so `ctrl++` is Ctrl
/// and the plus key.
fn split(written: &str) -> Result<(Vec<&str>, &str), KeyError> {
    if written.is_empty() {
        return Err(KeyError::Empty);
    }
    if written == "+" {
        return Ok((Vec::new(), written));
    }
    if let Some(modifiers) = written.strip_suffix("++") {
        return Ok((modifiers.split('+').collect(), "+"));
    }
    let mut parts: Vec<&str> = written.split('+').collect();
    let key = parts.pop().filter(|key| !key.is_empty());
    key.map(|key| (parts, key)).ok_or(KeyError::MissingKey)
}

fn modifier_named(name: &str) -> Option<(&'static str, KeyModifiers)> {
    MODIFIERS
        .into_iter()
        .find(|(canonical, _)| canonical.eq_ignore_ascii_case(name))
}

fn code_of(key: &str) -> Result<KeyCode, KeyError> {
    if let Some((_, code)) = NAMED
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
    {
        return Ok(*code);
    }
    if key.eq_ignore_ascii_case("space") {
        return Ok(KeyCode::Char(' '));
    }
    if let Some(number) = function_key(key) {
        return Ok(KeyCode::F(number));
    }
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if lowercase(c) != Some(c) => Err(KeyError::Uppercase(c)),
        (Some(c), None) => Ok(KeyCode::Char(c)),
        _ => Err(KeyError::UnknownKey(key.to_owned())),
    }
}

fn function_key(key: &str) -> Option<u8> {
    let digits = key.strip_prefix(['f', 'F'])?;
    let number: u8 = digits.parse().ok()?;
    (1..=LAST_FUNCTION_KEY).contains(&number).then_some(number)
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (name, modifier) in MODIFIERS {
            if self.modifiers.contains(modifier) {
                write!(f, "{name}+")?;
            }
        }
        if let KeyCode::Char(c) = self.code {
            return if c == ' ' {
                f.write_str("space")
            } else {
                write!(f, "{c}")
            };
        }
        if let KeyCode::F(number) = self.code {
            return write!(f, "f{number}");
        }
        match NAMED.iter().find(|(_, named)| *named == self.code) {
            Some((name, _)) => f.write_str(name),
            None => write!(f, "{}", self.code),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(written: &str) -> Key {
        written.parse().unwrap()
    }

    fn event(code: KeyCode, modifiers: KeyModifiers) -> Key {
        Key::from_event(KeyEvent::new(code, modifiers))
    }

    #[test]
    fn modifiers_come_in_any_order_and_case_and_are_written_back_in_one() {
        for written in ["ctrl+shift+p", "Shift+Ctrl+p", "SHIFT+CTRL+p"] {
            assert_eq!(key(written).to_string(), "ctrl+shift+p");
        }
        assert_eq!(
            key("super+alt+ctrl+shift+x").to_string(),
            "ctrl+alt+shift+super+x"
        );
    }

    #[test]
    fn named_keys_and_function_keys_ignore_case() {
        assert_eq!(key("Ctrl+PageUp"), key("ctrl+pageup"));
        assert_eq!(key("F5").to_string(), "f5");
        assert_eq!(key("ctrl+space").to_string(), "ctrl+space");
    }

    #[test]
    fn the_plus_key_is_a_key_like_any_other() {
        assert_eq!(key("ctrl++").to_string(), "ctrl++");
        assert_eq!(key("ctrl+alt++").to_string(), "ctrl+alt++");
        assert_eq!(key("ctrl+alt++"), key("alt+ctrl++"));
    }

    #[test]
    fn modifiers_must_match_exactly() {
        let ctrl_e = key("ctrl+e");

        assert_eq!(event(KeyCode::Char('e'), KeyModifiers::CONTROL), ctrl_e);
        assert_ne!(
            event(
                KeyCode::Char('e'),
                KeyModifiers::CONTROL | KeyModifiers::ALT
            ),
            ctrl_e
        );
        assert_ne!(event(KeyCode::Enter, KeyModifiers::CONTROL), key("enter"));
    }

    #[test]
    fn a_shifted_letter_is_the_same_key_however_the_terminal_reports_it() {
        let shift_e = key("shift+e");

        assert_eq!(event(KeyCode::Char('E'), KeyModifiers::SHIFT), shift_e);
        assert_eq!(event(KeyCode::Char('e'), KeyModifiers::SHIFT), shift_e);
        assert_eq!(event(KeyCode::Char('E'), KeyModifiers::NONE), shift_e);
    }

    #[test]
    fn back_tab_is_shift_tab() {
        assert_eq!(
            event(KeyCode::BackTab, KeyModifiers::SHIFT),
            key("shift+tab")
        );
        assert_eq!(
            event(KeyCode::BackTab, KeyModifiers::NONE),
            key("shift+tab")
        );
    }

    #[test]
    fn a_key_that_types_text_has_no_modifier_but_shift() {
        for typing in ["e", "shift+e", "space", "!", "shift+1"] {
            assert!(key(typing).types_text(), "{typing}");
        }
        for silent in [
            "ctrl+e",
            "alt+e",
            "super+e",
            "enter",
            "shift+tab",
            "ctrl+space",
            "f5",
        ] {
            assert!(!key(silent).types_text(), "{silent}");
        }
    }

    #[test]
    fn only_a_plain_or_shifted_character_is_typed() {
        let typed = |code, modifiers| Key::typed(KeyEvent::new(code, modifiers));

        assert_eq!(typed(KeyCode::Char('a'), KeyModifiers::NONE), Some('a'));
        assert_eq!(typed(KeyCode::Char('A'), KeyModifiers::SHIFT), Some('A'));
        assert_eq!(typed(KeyCode::Char('a'), KeyModifiers::CONTROL), None);
        assert_eq!(typed(KeyCode::Char('a'), KeyModifiers::ALT), None);
        assert_eq!(typed(KeyCode::Char('a'), KeyModifiers::SUPER), None);
        assert_eq!(typed(KeyCode::Enter, KeyModifiers::NONE), None);
    }

    #[test]
    fn a_key_reads_as_a_person_would_say_it_in_a_hint() {
        let labels: Vec<String> = [
            "ctrl+c",
            "escape",
            "enter",
            "shift+tab",
            "ctrl+shift+p",
            "alt+backspace",
            "up",
            "y",
            "shift+y",
            "space",
            "f5",
            "pagedown",
            "ctrl+left",
        ]
        .iter()
        .map(|written| key(written).label())
        .collect();

        assert_eq!(
            labels,
            [
                "Ctrl+C",
                "Esc",
                "Enter",
                "Shift+Tab",
                "Ctrl+Shift+P",
                "Alt+Backspace",
                "↑",
                "y",
                "Shift+Y",
                "Space",
                "F5",
                "PageDown",
                "Ctrl+←"
            ]
        );
    }

    #[test]
    fn every_way_to_write_a_key_wrongly_says_what_is_wrong() {
        let errors: Vec<String> = [
            "",
            "ctrl+",
            "meta+e",
            "ctrl+ctrl+e",
            "ctrl+E",
            "ctrl+f13",
            "ctrl+home2",
        ]
        .iter()
        .map(|written| format!("{written:?}: {}", written.parse::<Key>().unwrap_err()))
        .collect();

        insta::assert_snapshot!(errors.join("\n"), @r#"
        "": the key is empty
        "ctrl+": there is no key after the last `+`
        "meta+e": unknown modifier `meta`: the modifiers are ctrl, alt, shift and super
        "ctrl+ctrl+e": the modifier `ctrl` is given twice
        "ctrl+E": `E` is an uppercase letter: write `shift+e`
        "ctrl+f13": unknown key `f13`: write one character, a name such as `enter` or `pageup`, or f1 to f12
        "ctrl+home2": unknown key `home2`: write one character, a name such as `enter` or `pageup`, or f1 to f12
        "#);
    }
}
