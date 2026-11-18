//! The terminal's own background colour: asking for it with OSC 11, and recognising the answer.
//!
//! The terminal answers on its input, as `ESC ] 11 ; rgb:RRRR/GGGG/BBBB` and then `ESC \` or BEL.
//! The key parser the TUI reads input with does not know the sequence: it reports `ESC ]` as Alt
//! and `]`, the text after it as the keys that type it, and the terminator as Alt and `\` or
//! Ctrl and `g`. So the answer is recognised among those key events, and kept from the user.

use crossterm::event::{Event as Input, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::theme::Tone;

/// Asks the terminal for its background colour.
pub(crate) const QUERY: &[u8] = b"\x1b]11;?\x1b\\";

/// Puts the terminal's background back to its own default, whatever it was before.
pub(crate) const RESET: &[u8] = b"\x1b]111\x1b\\";

/// What follows `ESC ]` in an answer to [`QUERY`].
const ANSWER_PREFIX: &str = "11;";

/// The most keys an answer can be: past it, what was taken for one is the user's.
const LONGEST_ANSWER: usize = 64;

/// A colour, with each channel's 16 bits as OSC 11 carries them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rgb {
    red: u16,
    green: u16,
    blue: u16,
}

impl Rgb {
    /// The colour of three 8-bit channels.
    pub(crate) fn from_8bit(red: u8, green: u8, blue: u8) -> Self {
        let widen = |channel: u8| u16::from(channel) * 0x101;
        Self {
            red: widen(red),
            green: widen(green),
            blue: widen(blue),
        }
    }

    /// Makes the terminal's background this colour.
    pub(crate) fn set(self) -> Vec<u8> {
        format!(
            "\x1b]11;rgb:{:04x}/{:04x}/{:04x}\x1b\\",
            self.red, self.green, self.blue
        )
        .into_bytes()
    }

    /// The colour of `text`, the part of an answer after `11;`: `rgb:` and three channels of one
    /// to four hex digits, which are fractions of full intensity whatever their length.
    fn parse(text: &str) -> Option<Self> {
        let channels = text.strip_prefix("rgb:")?;
        let mut channels = channels.split('/').map(channel);
        let rgb = Self {
            red: channels.next()??,
            green: channels.next()??,
            blue: channels.next()??,
        };
        channels.next().is_none().then_some(rgb)
    }

    /// The tone of a terminal whose background is `background`: dark when it could not be told.
    pub(crate) fn tone_of(background: Option<Self>) -> Tone {
        background.map_or(Tone::Dark, Self::tone)
    }

    /// Whether this is the background of a light terminal or of a dark one: light at a relative
    /// luminance of 0.5 or above.
    pub(crate) fn tone(self) -> Tone {
        let linear = |channel: u16| {
            let level = f64::from(channel) / f64::from(u16::MAX);
            if level <= 0.04045 {
                level / 12.92
            } else {
                ((level + 0.055) / 1.055).powf(2.4)
            }
        };
        let luminance =
            0.2126 * linear(self.red) + 0.7152 * linear(self.green) + 0.0722 * linear(self.blue);
        if luminance >= 0.5 {
            Tone::Light
        } else {
            Tone::Dark
        }
    }
}

/// One channel of an answer: one to four hex digits, scaled to 16 bits.
fn channel(digits: &str) -> Option<u16> {
    let width = u32::try_from(digits.len())
        .ok()
        .filter(|width| (1..=4).contains(width))?;
    let value = u32::from_str_radix(digits, 16).ok()?;
    let largest = 16_u32.pow(width) - 1;
    u16::try_from(value * u32::from(u16::MAX) / largest).ok()
}

/// What the filter makes of an input.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// Part of what may be an answer: kept until it is known to be one.
    Held,
    /// An answer, with the colour in it when it could be read.
    Answered(Option<Rgb>),
    /// What the user did, with whatever was held back for an answer that turned out not to be.
    Pass(Vec<Input>),
}

/// Takes the answers to the background queries that were sent out of the user's input, including
/// those that arrive after the wait for them was given up.
#[derive(Debug, Default)]
pub(crate) struct Replies {
    /// How many queries have not been answered.
    unanswered: usize,
    /// The keys that may be the start of an answer, from its `ESC ]`.
    held: Vec<Input>,
}

impl Replies {
    /// A query has been sent, so an answer to it may arrive.
    pub(crate) fn expect(&mut self) {
        self.unanswered += 1;
    }

    pub(crate) fn accept(&mut self, input: Input) -> Step {
        if self.unanswered == 0 {
            return Step::Pass(vec![input]);
        }
        let Some(key) = pressed(&input) else {
            return self.release(input);
        };
        if self.held.is_empty() {
            return if is_alt(key, ']') {
                self.hold(input)
            } else {
                Step::Pass(vec![input])
            };
        }
        if is_terminator(key) {
            return self.finish(input);
        }
        match plain_char(key) {
            Some(typed) if self.fits(typed) => self.hold(input),
            Some(_) | None => self.release(input),
        }
    }

    fn hold(&mut self, input: Input) -> Step {
        self.held.push(input);
        Step::Held
    }

    /// What was held was not an answer: it is the user's, followed by `input`.
    fn release(&mut self, input: Input) -> Step {
        let mut inputs = std::mem::take(&mut self.held);
        inputs.push(input);
        Step::Pass(inputs)
    }

    /// `terminator` has come: what was held is an answer to a query, or it is not one.
    fn finish(&mut self, terminator: Input) -> Step {
        let text = self.held_text();
        let Some(answer) = text.strip_prefix(ANSWER_PREFIX) else {
            return self.release(terminator);
        };
        let colour = Rgb::parse(answer);
        self.held.clear();
        self.unanswered -= 1;
        Step::Answered(colour)
    }

    /// What the held keys type, after the `ESC ]`.
    fn held_text(&self) -> String {
        self.held
            .iter()
            .skip(1)
            .filter_map(|input| pressed(input).and_then(plain_char))
            .collect()
    }

    /// Whether `typed` could be the next character of an answer after what is held. Everything
    /// held has been checked already, so it begins the prefix or goes on past it.
    fn fits(&self, typed: char) -> bool {
        if self.held.len() >= LONGEST_ANSWER {
            return false;
        }
        let typed_so_far = self.held_text().chars().count();
        ANSWER_PREFIX
            .chars()
            .nth(typed_so_far)
            .is_none_or(|expected| expected == typed)
    }
}

/// The key of a key press, if that is what `input` is.
fn pressed(input: &Input) -> Option<&KeyEvent> {
    match input {
        Input::Key(key) if key.kind == KeyEventKind::Press => Some(key),
        Input::Key(_)
        | Input::Paste(_)
        | Input::Resize(..)
        | Input::FocusGained
        | Input::FocusLost
        | Input::Mouse(_) => None,
    }
}

/// Whether `key` is `typed` with Alt, which is how `ESC` and a character arrive.
fn is_alt(key: &KeyEvent, typed: char) -> bool {
    key.code == KeyCode::Char(typed) && key.modifiers == KeyModifiers::ALT
}

/// `ESC \`, or BEL: how the terminal ends an answer.
fn is_terminator(key: &KeyEvent) -> bool {
    is_alt(key, '\\') || (key.code == KeyCode::Char('g') && key.modifiers == KeyModifiers::CONTROL)
}

/// The character `key` types by itself.
fn plain_char(key: &KeyEvent) -> Option<char> {
    let KeyCode::Char(typed) = key.code else {
        return None;
    };
    key.modifiers
        .difference(KeyModifiers::SHIFT)
        .is_empty()
        .then_some(typed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(red: u16, green: u16, blue: u16) -> Rgb {
        Rgb { red, green, blue }
    }

    #[test]
    fn channels_of_every_width_are_fractions_of_full_intensity() {
        assert_eq!(
            Rgb::parse("rgb:ffff/0000/8080"),
            Some(rgb(0xffff, 0, 0x8080))
        );
        assert_eq!(Rgb::parse("rgb:ff/00/80"), Some(rgb(0xffff, 0, 0x8080)));
        assert_eq!(Rgb::parse("rgb:f/0/8"), Some(rgb(0xffff, 0, 0x8888)));
        assert_eq!(Rgb::parse("rgb:fff/000/800"), Some(rgb(0xffff, 0, 0x8007)));
    }

    #[test]
    fn what_is_not_a_colour_is_not_read_as_one() {
        for text in [
            "",
            "rgb:",
            "rgb:ff/00",
            "rgb:ff/00/80/12",
            "rgb:fffff/00/00",
            "rgb:zz/00/00",
            "rgb:/00/00",
            "#112233",
        ] {
            assert_eq!(Rgb::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn light_is_a_relative_luminance_of_half_or_more() {
        let tone = |red: u8, green: u8, blue: u8| {
            Rgb::parse(&format!("rgb:{red:02x}/{green:02x}/{blue:02x}"))
                .unwrap()
                .tone()
        };

        assert_eq!(tone(0x1e, 0x1e, 0x2e), Tone::Dark, "Catppuccin Mocha");
        assert_eq!(tone(0, 0, 0), Tone::Dark);
        assert_eq!(
            tone(0x80, 0x80, 0x80),
            Tone::Dark,
            "mid grey is not half the light"
        );
        assert_eq!(tone(0xef, 0xf1, 0xf5), Tone::Light, "Catppuccin Latte");
        assert_eq!(tone(0xff, 0xff, 0xff), Tone::Light);
        assert_eq!(tone(0xbc, 0xbc, 0xbc), Tone::Light, "just above the line");
        assert_eq!(tone(0xba, 0xba, 0xba), Tone::Dark, "just below it");
    }

    fn key(code: KeyCode, modifiers: KeyModifiers) -> Input {
        Input::Key(KeyEvent::new(code, modifiers))
    }

    fn typed(text: &str) -> Vec<Input> {
        text.chars()
            .map(|typed| {
                let modifiers = if typed.is_uppercase() {
                    KeyModifiers::SHIFT
                } else {
                    KeyModifiers::NONE
                };
                key(KeyCode::Char(typed), modifiers)
            })
            .collect()
    }

    /// The keys the terminal's answer arrives as, with `terminator` at the end.
    fn answer(body: &str, terminator: Input) -> Vec<Input> {
        let mut keys = vec![key(KeyCode::Char(']'), KeyModifiers::ALT)];
        keys.extend(typed(body));
        keys.push(terminator);
        keys
    }

    fn string_terminator() -> Input {
        key(KeyCode::Char('\\'), KeyModifiers::ALT)
    }

    fn bell() -> Input {
        key(KeyCode::Char('g'), KeyModifiers::CONTROL)
    }

    /// Feeds `inputs`, and returns what came out of the last and everything passed on before.
    fn feed(replies: &mut Replies, inputs: Vec<Input>) -> (Step, Vec<Input>) {
        let mut passed = Vec::new();
        let mut last = Step::Held;
        for input in inputs {
            last = replies.accept(input);
            if let Step::Pass(inputs) = &mut last {
                passed.append(inputs);
            }
        }
        (last, passed)
    }

    fn asked() -> Replies {
        let mut replies = Replies::default();
        replies.expect();
        replies
    }

    #[test]
    fn an_answer_ended_either_way_is_read_and_none_of_it_is_passed_on() {
        for terminator in [string_terminator(), bell()] {
            let mut replies = asked();

            let (step, passed) = feed(&mut replies, answer("11;rgb:1e1e/1e1e/2e2E", terminator));

            assert_eq!(step, Step::Answered(Some(rgb(0x1e1e, 0x1e1e, 0x2e2e))));
            assert!(passed.is_empty(), "{passed:?}");
        }
    }

    #[test]
    fn an_answer_that_cannot_be_read_is_still_not_the_users() {
        let mut replies = asked();

        let (step, passed) = feed(&mut replies, answer("11;gibberish", string_terminator()));

        assert_eq!(step, Step::Answered(None));
        assert!(passed.is_empty());
    }

    #[test]
    fn an_answer_that_comes_late_is_taken_just_the_same() {
        let mut replies = asked();

        let (_, passed) = feed(&mut replies, typed("ab"));
        let (step, later) = feed(
            &mut replies,
            answer("11;rgb:0000/0000/0000", string_terminator()),
        );

        assert_eq!(passed.len(), 2, "what was typed before it went through");
        assert_eq!(step, Step::Answered(Some(rgb(0, 0, 0))));
        assert!(later.is_empty());
    }

    #[test]
    fn with_no_query_unanswered_everything_is_the_users() {
        let mut replies = Replies::default();
        let keys = answer("11;rgb:0000/0000/0000", string_terminator());

        let (_, passed) = feed(&mut replies, keys.clone());

        assert_eq!(passed, keys);
    }

    #[test]
    fn each_answer_settles_one_query() {
        let mut replies = asked();
        replies.expect();
        let both = [
            answer("11;rgb:0000/0000/0000", bell()),
            answer("11;rgb:ffff/ffff/ffff", bell()),
        ]
        .concat();

        let (_, passed) = feed(&mut replies, both);
        let third = answer("11;rgb:0000/0000/0000", bell());
        let (_, after) = feed(&mut replies, third.clone());

        assert!(passed.is_empty());
        assert_eq!(after, third, "a third is the user's");
    }

    #[test]
    fn typing_that_starts_like_an_answer_goes_through_whole() {
        for typed_keys in [
            answer("12;rgb:0/0/0", bell()),
            vec![
                key(KeyCode::Char(']'), KeyModifiers::ALT),
                key(KeyCode::Char('1'), KeyModifiers::NONE),
                key(KeyCode::Enter, KeyModifiers::NONE),
            ],
            vec![
                key(KeyCode::Char(']'), KeyModifiers::ALT),
                key(KeyCode::Char('1'), KeyModifiers::NONE),
                key(KeyCode::Char('x'), KeyModifiers::CONTROL),
            ],
            vec![key(KeyCode::Char(']'), KeyModifiers::ALT), bell()],
        ] {
            let mut replies = asked();

            let (_, passed) = feed(&mut replies, typed_keys.clone());

            assert_eq!(passed, typed_keys);
        }
    }

    #[test]
    fn an_answer_that_never_ends_is_given_back_to_the_user() {
        let mut replies = asked();
        let endless = answer(&format!("11;{}", "f".repeat(100)), string_terminator());

        let (_, passed) = feed(&mut replies, endless.clone());

        assert_eq!(passed, endless);
    }
}
