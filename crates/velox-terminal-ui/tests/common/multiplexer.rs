//! A multiplexer that keeps what the Front-end tells it.

use std::sync::Mutex;

use velox_terminal_ui::{Multiplexer, PaneReport};

/// One thing a multiplexer was told.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Heard {
    Report(PaneReport),
    Released,
}

/// A multiplexer that keeps what it is told, in order.
#[derive(Default)]
pub(crate) struct Listening(Mutex<Vec<Heard>>);

impl Listening {
    pub(crate) fn heard(&self) -> Vec<Heard> {
        self.0.lock().unwrap().clone()
    }
}

impl Multiplexer for Listening {
    fn report(&self, report: &PaneReport) {
        self.0.lock().unwrap().push(Heard::Report(report.clone()));
    }

    fn release(&self) {
        self.0.lock().unwrap().push(Heard::Released);
    }
}
