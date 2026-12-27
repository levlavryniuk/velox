//! Editing the draft in the user's own editor: the terminal is handed over for as long as the
//! editor runs, and the TUI goes on taking in what the run and the plugins do meanwhile.

use std::io::{self, Write};
use std::process::ExitStatus;

use velox_engine::Core;

use crate::app::Action;
use crate::background::Background;
use crate::console::Console;
use crate::draft_file::DraftFile;
use crate::tui::{Options, Terminal, Tui};

impl<W: Write> Tui<W> {
    /// Edits `draft` in the user's editor, which has the terminal until it exits, and brings the
    /// screen back after. What the editor hands back is the draft, unsent; whatever goes wrong,
    /// the draft stays as it was and the user is told why.
    ///
    /// # Errors
    ///
    /// Fails when the terminal could not be taken back from the editor: the draft is then kept
    /// in files for the user to get at, and nothing more is read or drawn.
    pub(crate) async fn edit_draft(
        &mut self,
        core: &Core,
        terminal: &mut Console<impl Terminal>,
        options: &Options,
        background: &mut Background<'_>,
        draft: &str,
    ) -> io::Result<()> {
        let editor = match options.editor.command() {
            Ok(editor) => editor,
            Err(error) => {
                self.app.fail(&error.to_string());
                return self.present();
            }
        };
        let file = match DraftFile::create(draft) {
            Ok(file) => file,
            Err(message) => {
                self.app.fail(&message);
                return self.present();
            }
        };
        self.restore_background(terminal)?;
        self.app.begin_external_edit();
        let (exit, deferred) = match terminal.hand_off() {
            Ok(()) => {
                let editing = editor.run(file.path(), &options.cwd);
                self.keep_up(core, terminal, background, editing).await
            }
            Err(error) => (Err(error), Vec::new()),
        };
        let size = match terminal.take_back() {
            Ok(size) => size,
            Err(error) => return Err(restore_failed(&error, &exit, &file.retain())),
        };
        self.retake_background(terminal).await?;
        self.canvas.resize(size);
        let settled = file.settle(&editor, exit);
        if let Some(text) = settled.replacement {
            self.app.edited_externally(&text);
        }
        self.app.end_external_edit();
        if let Some(failure) = settled.failure {
            self.app.fail(&failure);
        }
        if let Some(warning) = settled.warning {
            self.app.warn(&warning);
        }
        for action in deferred {
            self.carry_out(core, terminal, options, &mut background.commands, action)
                .await?;
        }
        self.present()
    }

    /// Takes in what the run, the plugins and the commands do until `editing` is over, and
    /// returns what it came to, with what that asks for meanwhile. Nothing is drawn, and what is
    /// asked of the user or the terminal waits: the terminal is not ours. The multiplexer is told
    /// all the same, which is not through the terminal.
    async fn keep_up<T>(
        &mut self,
        core: &Core,
        terminal: &mut impl Terminal,
        background: &mut Background<'_>,
        editing: impl Future<Output = T>,
    ) -> (T, Vec<Action>) {
        let mut editing = std::pin::pin!(editing);
        let mut deferred = Vec::new();
        loop {
            tokio::select! {
                done = &mut editing => return (done, deferred),
                // The editor was stopped by the same Ctrl+Z, or the same job control, as this.
                // Failing to stop is not worth ending the edit for: the process is simply not
                // stopped.
                () = std::future::poll_fn(|cx| terminal.poll_stop(cx)) => {
                    terminal.stop().await.ok();
                    self.shell_had_the_terminal();
                    self.report_to_multiplexer(core).await;
                }
                happened = background.next() => {
                    deferred.extend(self.happened(core, terminal, happened));
                    self.report_to_multiplexer(core).await;
                }
            }
        }
    }
}

/// The error that ends the TUI when the terminal could not be taken back from the editor, which
/// ended as `exit` says. Both errors are told, with where the draft is kept.
fn restore_failed(restore: &io::Error, exit: &io::Result<ExitStatus>, kept: &str) -> io::Error {
    let editor = match exit {
        Ok(status) if status.success() => String::new(),
        Ok(status) => format!(" The editor ended with {status}."),
        Err(error) => format!(" The editor failed too: {error}."),
    };
    io::Error::other(format!(
        "could not take the terminal back from the editor: {restore}.{editor} {kept}"
    ))
}
