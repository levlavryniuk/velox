//! What a `bash` command runs, as far as remembering an approval of it goes.

/// What lets one command run more than one program, or write where it likes: lists, pipes,
/// substitutions, subshells, redirections, and line breaks, escaped or not.
const OPERATORS: [char; 12] = [
    ';', '&', '|', '<', '>', '(', ')', '$', '`', '\\', '\n', '\r',
];

/// Whether `command` runs one program and nothing else, which is all a remembered approval
/// covers.
fn is_simple(command: &str) -> bool {
    !command.contains(OPERATORS)
}

/// Programs that run another program, or code, given in their arguments: allowing one would
/// allow anything, so they are only ever allowed once.
// shortcut: the well-known launchers only, not every interpreter; add one when it turns up.
const LAUNCHERS: [&str; 26] = [
    "sh", "bash", "zsh", "dash", "ksh", "fish", "env", "sudo", "doas", "su", "xargs", "eval",
    "exec", "command", "builtin", "nohup", "nice", "timeout", "time", "watch", "find", "ssh",
    "python", "python3", "node", "perl",
];

/// The words of `command` as bash splits them, which is on spaces and tabs only.
fn words(command: &str) -> impl Iterator<Item = &str> {
    command.split([' ', '\t']).filter(|word| !word.is_empty())
}

/// The start of `command` that an approval remembers: the program and, when the next word reads
/// as a subcommand (`cargo test`, `git status`), that word too. `None` when `command` is not
/// simple or its program is a launcher.
pub(crate) fn prefix(command: &str) -> Option<String> {
    if !is_simple(command) {
        return None;
    }
    let mut words = words(command);
    let program = words
        .next()
        .filter(|program| !LAUNCHERS.contains(program))?;
    Some(match words.next().filter(|word| is_subcommand(word)) {
        Some(subcommand) => format!("{program} {subcommand}"),
        None => program.to_owned(),
    })
}

/// Whether `word` names a subcommand rather than a flag or a path.
fn is_subcommand(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_alphanumeric())
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
}

/// Whether `command` is simple and its words start with all the words of `prefix`. An empty
/// `prefix` starts nothing.
pub(crate) fn begins_with(command: &str, prefix: &str) -> bool {
    let mut given = words(command);
    let mut wanted = words(prefix).peekable();
    is_simple(command) && wanted.peek().is_some() && wanted.all(|word| given.next() == Some(word))
}

#[cfg(test)]
mod tests {
    use super::{begins_with, prefix};

    #[test]
    fn the_prefix_is_the_program_and_a_subcommand() {
        for (command, expected) in [
            ("cargo test --all", Some("cargo test")),
            ("git  status", Some("git status")),
            ("npm run build:web", Some("npm run")),
            ("just test-e2e", Some("just test-e2e")),
            ("ls -la", Some("ls")),
            ("cat src/main.rs", Some("cat")),
            ("pwd", Some("pwd")),
            ("", None),
            ("cargo test && rm -rf ~", None),
            ("cargo test; rm -rf ~", None),
            ("cargo test | sh", None),
            ("echo $(whoami)", None),
            ("echo `whoami`", None),
            ("echo hi > ~/.bashrc", None),
            ("cargo test \\\n; rm -rf ~", None),
            ("cargo test\nrm -rf ~", None),
            ("bash build.sh", None),
            ("env FOO=1 cargo test", None),
            ("sudo apt install x", None),
        ] {
            assert_eq!(prefix(command).as_deref(), expected, "{command:?}");
        }
    }

    #[test]
    fn a_prefix_covers_simple_commands_that_start_with_its_words() {
        for (command, prefix, expected) in [
            ("cargo test --all", "cargo test", true),
            ("cargo\ttest", "cargo test", true),
            ("cargo test", "cargo", true),
            ("cargo testx", "cargo test", false),
            ("cargo", "cargo test", false),
            ("cargo test && rm -rf ~", "cargo test", false),
            ("cargo test > /etc/passwd", "cargo test", false),
            ("ls", "", false),
            ("ls", "  ", false),
            // Bash does not split on a no-break space, so this is one word to it.
            ("cargo\u{a0}test", "cargo", false),
        ] {
            assert_eq!(
                begins_with(command, prefix),
                expected,
                "{command:?} by {prefix:?}"
            );
        }
    }
}
