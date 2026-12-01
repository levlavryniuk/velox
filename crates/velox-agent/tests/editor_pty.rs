//! `vx` on a real terminal: it runs on a pseudo-terminal. The user's own editor is a shell script
//! that reads one key the way a full-screen editor would. Unix only: so is the editor handoff.

#![cfg(test)]
#![cfg(unix)]

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use assert_cmd::Command;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use tempfile::TempDir;

/// How long to wait for anything to happen before giving up.
const PATIENCE: Duration = Duration::from_secs(30);

const CTRL_C: u8 = 0x03;
const CTRL_E: u8 = 0x05;

/// The terminal asks to stop sending pasted text apart from typed text.
const PASTE_OFF: &str = "\x1b[?2004l";
/// The terminal asks to send pasted text apart from typed text.
const PASTE_ON: &str = "\x1b[?2004h";

/// An editor that records how the terminal was when it got it, makes the terminal its own as a
/// full-screen editor does, reads one key and records it, puts the terminal back and writes
/// `edited`. It tells `vx` it is ready by creating `ready`.
fn editor_script(dir: &Path) -> String {
    let record = |name: &str| dir.join(name).display().to_string();
    format!(
        "#!/bin/sh\n\
         stty -a > '{handed}'\n\
         saved=$(stty -g)\n\
         stty raw -echo\n\
         touch '{ready}'\n\
         key=$(dd bs=1 count=1 2>/dev/null | od -An -tx1 | tr -d ' \\n')\n\
         stty \"$saved\"\n\
         printf '%s' \"$key\" > '{received}'\n\
         printf 'edited' > \"$1\"\n",
        handed = record("handed-over"),
        ready = record("ready"),
        received = record("received"),
    )
}

/// `vx` on a pseudo-terminal, and what it has written to it.
struct Session {
    typing: Box<dyn Write + Send>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    output: Arc<Mutex<Vec<u8>>>,
    dir: TempDir,
}

impl Session {
    fn start() -> Self {
        Self::start_with(&[])
    }

    /// `vx` with `args`.
    fn start_with(args: &[&str]) -> Self {
        let dir = TempDir::new().unwrap();
        let editor = dir.path().join("editor");
        fs::write(&editor, editor_script(dir.path())).unwrap();
        fs::set_permissions(&editor, fs::Permissions::from_mode(0o755)).unwrap();
        let config = dir.path().join("config.toml");
        fs::write(
            &config,
            "model = \"local/llama3.2\"\n\n\
             [[plugin]]\nid = \"openai-compat\"\n\n\
             [[plugin.config.providers]]\nid = \"local\"\n\
             base_url = \"http://127.0.0.1:9/v1\"\nmodels = [\"llama3.2\"]\n",
        )
        .unwrap();

        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let vx = Command::cargo_bin("vx").unwrap();
        let mut command = CommandBuilder::new(vx.get_program());
        command.args(args);
        command.env_clear();
        command.env("PATH", "/usr/bin:/bin");
        command.env("TERM", "xterm-256color");
        command.env("HOME", dir.path());
        command.env("VELOX_CONFIG", &config);
        command.env("VELOX_DATA_DIR", dir.path().join("data"));
        command.env("VISUAL", &editor);
        command.cwd(dir.path());
        let child = pair.slave.spawn_command(command).unwrap();
        drop(pair.slave);

        let output = Arc::new(Mutex::new(Vec::new()));
        let mut reader = pair.master.try_clone_reader().unwrap();
        let collected = Arc::clone(&output);
        std::thread::spawn(move || {
            let mut chunk = [0; 4096];
            // The read fails when the process is gone and the terminal with it.
            while let Ok(read @ 1..) = reader.read(&mut chunk) {
                collected.lock().unwrap().extend_from_slice(&chunk[..read]);
            }
        });
        Self {
            typing: pair.master.take_writer().unwrap(),
            child,
            output,
            dir,
        }
    }

    fn type_bytes(&mut self, bytes: &[u8]) {
        self.typing.write_all(bytes).unwrap();
        self.typing.flush().unwrap();
    }

    fn written(&self) -> String {
        String::from_utf8_lossy(&self.output.lock().unwrap()).into_owned()
    }

    fn recorded(&self, name: &str) -> String {
        fs::read_to_string(self.dir.path().join(name)).unwrap()
    }

    /// Waits until `done`, and fails with what the terminal showed if it takes too long.
    fn wait_until(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(
                start.elapsed() < PATIENCE,
                "no {what}; the terminal showed:\n{}",
                self.written()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn exists(&self, name: &str) -> bool {
        self.dir.path().join(name).exists()
    }
}

/// Whether `settings`, which `stty -a` printed, have `flag` on.
fn has_on(settings: &str, flag: &str) -> bool {
    settings
        .split(|c: char| c.is_whitespace() || c == ';')
        .any(|word| word == flag)
}

#[test]
fn the_editor_owns_the_terminal_and_its_keys_and_velox_has_it_back_after() {
    let mut session = Session::start();
    session.wait_until("footer", |session| session.written().contains("local/"));
    session.type_bytes(b"hello");
    session.wait_until("draft", |session| session.written().contains("hello"));

    session.type_bytes(&[CTRL_E]);
    session.wait_until("editor", |session| session.exists("ready"));
    let before_the_editor = session.written();
    session.type_bytes(&[CTRL_C]);
    session.wait_until("editor's end", |session| session.exists("received"));
    session.wait_until("draft back", |session| session.written().contains("edited"));

    // The editor got a terminal in the shell's mode, and the key meant for it.
    let handed_over = session.recorded("handed-over");
    assert!(
        has_on(&handed_over, "icanon") && has_on(&handed_over, "echo"),
        "velox left the terminal in its own mode:\n{handed_over}"
    );
    assert_eq!(session.recorded("received"), "03");
    // Velox let the terminal go before the editor ran, and took it again after.
    let left = before_the_editor.rfind(PASTE_OFF).unwrap();
    assert!(left > before_the_editor.rfind(PASTE_ON).unwrap());
    let after_the_editor = session.written();
    assert!(after_the_editor.rfind(PASTE_ON).unwrap() > after_the_editor.rfind(PASTE_OFF).unwrap());

    // The Ctrl+C was the editor's: it is not the first press of clear-or-quit, so one more does
    // not quit, and a second does. A terminal left in the shell's mode would end velox with the
    // signal at the first.
    session.type_bytes(&[CTRL_C]);
    std::thread::sleep(Duration::from_millis(500));
    assert!(session.child.try_wait().unwrap().is_none(), "velox quit");
    session.type_bytes(&[CTRL_C]);
    let status = wait_for_exit(&mut session.child);
    assert!(status.success(), "{status:?}");
}

fn wait_for_exit(
    child: &mut Box<dyn portable_pty::Child + Send + Sync>,
) -> portable_pty::ExitStatus {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        assert!(start.elapsed() < PATIENCE, "velox did not exit");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_session_file_opens_with_its_conversation() {
    let elsewhere = TempDir::new().unwrap();
    let file = elsewhere.path().join("agent.jsonl");
    fs::write(
        &file,
        concat!(
            r#"{"type":"session","version":1,"id":"s1","timestamp":"2026-12-01T00:00:00Z","cwd":"/"}"#,
            "\n",
            r#"{"type":"message","message":{"role":"user","text":"remember the milk"}}"#,
            "\n",
        ),
    )
    .unwrap();

    let mut session = Session::start_with(&["--session-file", file.to_str().unwrap()]);

    session.wait_until("the conversation", |session| {
        session.written().contains("remember the milk")
    });
    session.type_bytes(&[CTRL_C]);
    session.type_bytes(&[CTRL_C]);
    assert!(wait_for_exit(&mut session.child).success());
}
