//! Whether the terminal draws Thumbnails: an allowlist, with no setting, worked out from the
//! environment (ADR 0007) and, for foot, from the name the terminal gives (ADR 0008).

use std::process::Command;

use velox_terminal_ui::GraphicsSupport;

/// What support is worked out from.
#[derive(Debug, Default)]
struct Environment {
    /// `TERM_PROGRAM`.
    program: Option<String>,
    /// `TERM`.
    term: Option<String>,
    /// Whether `KITTY_WINDOW_ID` is set.
    kitty_window: bool,
    /// Whether velox runs inside tmux, which hides the terminal behind it.
    in_tmux: bool,
    /// What tmux says, when it was asked and answered.
    tmux: Option<Tmux>,
    /// What the terminal calls itself, when it was asked and answered.
    version: Option<String>,
}

/// What tmux says of the terminal it runs in, and of passing escape sequences on to it.
#[derive(Debug)]
struct Tmux {
    /// `#{client_termname}`: the `TERM` of the terminal the client runs in.
    client_term: String,
    /// `allow-passthrough`.
    passthrough: String,
}

/// Whether the terminal velox runs in draws Thumbnails, and how it is reached.
pub(crate) fn support() -> GraphicsSupport {
    let var = |name| std::env::var(name).ok().filter(|value| !value.is_empty());
    let in_tmux = var("TMUX").is_some();
    let mut environment = Environment {
        program: var("TERM_PROGRAM"),
        term: var("TERM"),
        kitty_window: var("KITTY_WINDOW_ID").is_some(),
        in_tmux,
        tmux: if in_tmux { ask_tmux() } else { None },
        version: None,
    };
    // Foot sets nothing that names it, and its `TERM` is often set to another, so a terminal the
    // environment does not place is asked. Not under tmux, which would answer for itself.
    if !in_tmux && detect(&environment) == GraphicsSupport::None {
        environment.version = velox_terminal_ui::terminal_version();
    }
    detect(&environment)
}

fn detect(environment: &Environment) -> GraphicsSupport {
    if environment.in_tmux {
        return match &environment.tmux {
            Some(tmux)
                if matches!(tmux.client_term.as_str(), "xterm-ghostty" | "xterm-kitty")
                    && matches!(tmux.passthrough.as_str(), "on" | "all") =>
            {
                GraphicsSupport::Tmux
            }
            Some(_) | None => GraphicsSupport::None,
        };
    }
    let ghostty = environment.program.as_deref() == Some("ghostty");
    let kitty = environment.term.as_deref() == Some("xterm-kitty") || environment.kitty_window;
    let foot = matches!(environment.term.as_deref(), Some("foot" | "foot-extra"))
        || environment
            .version
            .as_deref()
            .is_some_and(|version| version.starts_with("foot("));
    if ghostty || kitty {
        GraphicsSupport::Direct
    } else if foot {
        GraphicsSupport::Sixel
    } else {
        GraphicsSupport::None
    }
}

/// What the tmux server velox runs in says; `None` when it cannot be asked.
fn ask_tmux() -> Option<Tmux> {
    let output = Command::new("tmux")
        .args([
            "display-message",
            "-p",
            "#{client_termname}\t#{allow-passthrough}",
        ])
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    let answer = String::from_utf8(output.stdout).ok()?;
    let (client_term, passthrough) = answer.trim_end().split_once('\t')?;
    Some(Tmux {
        client_term: client_term.to_owned(),
        passthrough: passthrough.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn direct(program: &str, term: &str, kitty_window: bool) -> Environment {
        Environment {
            program: Some(program.to_owned()).filter(|value| !value.is_empty()),
            term: Some(term.to_owned()).filter(|value| !value.is_empty()),
            kitty_window,
            ..Environment::default()
        }
    }

    fn tmux(client_term: &str, passthrough: &str) -> Environment {
        Environment {
            program: Some("tmux".to_owned()),
            term: Some("tmux-256color".to_owned()),
            in_tmux: true,
            tmux: Some(Tmux {
                client_term: client_term.to_owned(),
                passthrough: passthrough.to_owned(),
            }),
            ..Environment::default()
        }
    }

    #[test]
    fn support_follows_an_allowlist_of_terminals_and_tmux_passing_images_on() {
        let table = [
            (
                "Ghostty",
                direct("ghostty", "xterm-ghostty", false),
                GraphicsSupport::Direct,
            ),
            (
                "kitty by TERM",
                direct("", "xterm-kitty", false),
                GraphicsSupport::Direct,
            ),
            (
                "kitty by its window",
                direct("", "xterm-256color", true),
                GraphicsSupport::Direct,
            ),
            (
                "foot by TERM",
                direct("", "foot", false),
                GraphicsSupport::Sixel,
            ),
            (
                "foot by the name it gives",
                Environment {
                    version: Some("foot(1.28.0)".to_owned()),
                    ..direct("", "xterm-256color", false)
                },
                GraphicsSupport::Sixel,
            ),
            (
                "another terminal that gives its name",
                Environment {
                    version: Some("XTerm(390)".to_owned()),
                    ..direct("", "xterm-256color", false)
                },
                GraphicsSupport::None,
            ),
            ("foot in tmux", tmux("foot", "on"), GraphicsSupport::None),
            (
                "Ghostty in tmux",
                tmux("xterm-ghostty", "on"),
                GraphicsSupport::Tmux,
            ),
            (
                "kitty in tmux, all",
                tmux("xterm-kitty", "all"),
                GraphicsSupport::Tmux,
            ),
            (
                "tmux without passthrough",
                tmux("xterm-ghostty", "off"),
                GraphicsSupport::None,
            ),
            (
                "another terminal in tmux",
                tmux("alacritty", "on"),
                GraphicsSupport::None,
            ),
            (
                "tmux that did not answer",
                Environment {
                    in_tmux: true,
                    kitty_window: true,
                    ..Environment::default()
                },
                GraphicsSupport::None,
            ),
            (
                "WezTerm",
                direct("WezTerm", "xterm-256color", false),
                GraphicsSupport::None,
            ),
            (
                "Alacritty",
                direct("", "alacritty", false),
                GraphicsSupport::None,
            ),
            (
                "Konsole",
                direct("", "xterm-256color", false),
                GraphicsSupport::None,
            ),
        ];

        for (name, environment, expected) in table {
            assert_eq!(detect(&environment), expected, "{name}: {environment:?}");
        }
    }
}
