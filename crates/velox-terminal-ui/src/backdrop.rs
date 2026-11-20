//! The terminal's background while velox has it: set to the theme's, and given back.
//!
//! This is best effort. A terminal may ignore the control sequences, or a multiplexer may keep
//! them to itself, and nothing says whether a set worked. So a background that was set is always
//! restored, whether or not it is known to have taken.

use std::io::{self, Write};

use crate::console::Console;
use crate::terminal_background::{RESET, Rgb};
use crate::tui::{Terminal, Tui};

/// What velox has done to the terminal's background, and what it was before.
#[derive(Debug)]
pub(crate) struct Backdrop {
    /// The colour the terminal had before velox: `None` when it could not be told.
    original: Option<Rgb>,
    /// The colour velox has set, while it has set one.
    shown: Option<Rgb>,
}

impl Backdrop {
    pub(crate) fn new(original: Option<Rgb>) -> Self {
        Self {
            original,
            shown: None,
        }
    }

    /// What to write for the terminal to show `wanted`, the theme's background, or its own when
    /// that is `None`. Nothing is written when it already does, and a terminal that was never
    /// changed is not written to just to be told to be itself.
    pub(crate) fn show(&mut self, wanted: Option<Rgb>) -> Vec<u8> {
        match wanted {
            Some(colour) if self.shown == Some(colour) => Vec::new(),
            Some(colour) => {
                self.shown = Some(colour);
                colour.set()
            }
            None => self.restore(),
        }
    }

    /// What to write to give the terminal's background back, if velox has changed it.
    pub(crate) fn restore(&mut self) -> Vec<u8> {
        let bytes = self.restoring();
        self.shown = None;
        bytes
    }

    /// What [`restore`](Self::restore) would write.
    pub(crate) fn restoring(&self) -> Vec<u8> {
        match (self.shown, self.original) {
            (None, _) => Vec::new(),
            (Some(_), Some(original)) => original.set(),
            (Some(_), None) => RESET.to_vec(),
        }
    }
}

impl<W: Write> Tui<W> {
    /// Makes the terminal's background the theme's, or lets it be its own if the theme has no
    /// colour for it.
    pub(crate) fn show_background(&mut self, terminal: &mut impl Terminal) -> io::Result<()> {
        let wanted = self.canvas.theme().background();
        let Some(backdrop) = self.backdrop.as_mut() else {
            return Ok(());
        };
        let bytes = backdrop.show(wanted);
        self.write_background(&bytes, terminal)
    }

    /// Gives the terminal's background back, for the terminal to be left to another program or
    /// to the shell.
    pub(crate) fn restore_background(&mut self, terminal: &mut impl Terminal) -> io::Result<()> {
        let Some(backdrop) = self.backdrop.as_mut() else {
            return Ok(());
        };
        let bytes = backdrop.restore();
        self.write_background(&bytes, terminal)
    }

    /// Takes the background back from what had the terminal, which may have changed it: asks for
    /// it again, picks the variant of the theme that suits it, and shows that theme's.
    pub(crate) async fn retake_background<T: Terminal>(
        &mut self,
        terminal: &mut Console<T>,
    ) -> io::Result<()> {
        if self.backdrop.is_none() {
            return Ok(());
        }
        let original = terminal.background(self.canvas.out()).await?;
        let tone = Rgb::tone_of(original);
        self.canvas.set_theme(self.canvas.theme().for_tone(tone));
        self.backdrop = Some(Backdrop::new(original));
        self.show_background(terminal)
    }

    /// Writes what changes the background, and tells the terminal what puts it right again, in
    /// case this is gone before it can.
    fn write_background(&mut self, bytes: &[u8], terminal: &mut impl Terminal) -> io::Result<()> {
        if !bytes.is_empty() {
            self.canvas.write_raw(bytes)?;
        }
        let restoring = self.backdrop.as_ref().map(Backdrop::restoring);
        terminal.guard_background(restoring.as_deref().filter(|bytes| !bytes.is_empty()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(red: u8, green: u8, blue: u8) -> Rgb {
        Rgb::from_8bit(red, green, blue)
    }

    #[test]
    fn a_background_is_set_once_and_restored_to_what_it_was() {
        let original = rgb(1, 2, 3);
        let mut backdrop = Backdrop::new(Some(original));

        assert_eq!(backdrop.show(Some(rgb(9, 9, 9))), rgb(9, 9, 9).set());
        assert_eq!(backdrop.show(Some(rgb(9, 9, 9))), b"", "already shown");
        assert_eq!(backdrop.restore(), original.set());
        assert_eq!(backdrop.restore(), b"", "and only once");
    }

    #[test]
    fn a_new_colour_replaces_the_one_before_and_the_original_is_still_what_comes_back() {
        let original = rgb(1, 2, 3);
        let mut backdrop = Backdrop::new(Some(original));
        backdrop.show(Some(rgb(9, 9, 9)));

        assert_eq!(backdrop.show(Some(rgb(8, 8, 8))), rgb(8, 8, 8).set());
        assert_eq!(backdrop.restore(), original.set());
    }

    #[test]
    fn when_the_original_was_not_known_it_is_reset_to_the_terminals_default() {
        let mut backdrop = Backdrop::new(None);
        backdrop.show(Some(rgb(9, 9, 9)));

        assert_eq!(backdrop.restore(), RESET);
    }

    #[test]
    fn a_theme_with_no_background_leaves_an_untouched_terminal_alone() {
        let mut backdrop = Backdrop::new(Some(rgb(1, 2, 3)));

        assert_eq!(backdrop.show(None), b"");
        assert_eq!(backdrop.restore(), b"");
        assert_eq!(backdrop.restoring(), b"");
    }

    #[test]
    fn going_transparent_restores_once_and_then_leaves_the_terminal_alone() {
        let original = rgb(1, 2, 3);
        let mut backdrop = Backdrop::new(Some(original));
        backdrop.show(Some(rgb(9, 9, 9)));

        assert_eq!(backdrop.show(None), original.set());
        assert_eq!(backdrop.show(None), b"");
        assert_eq!(
            backdrop.show(Some(rgb(9, 9, 9))),
            rgb(9, 9, 9).set(),
            "until a colour is chosen again"
        );
    }

    #[test]
    fn what_would_restore_it_is_known_while_the_background_is_changed() {
        let mut backdrop = Backdrop::new(Some(rgb(1, 2, 3)));
        assert_eq!(backdrop.restoring(), b"");

        backdrop.show(Some(rgb(9, 9, 9)));

        assert_eq!(backdrop.restoring(), rgb(1, 2, 3).set());
    }
}
