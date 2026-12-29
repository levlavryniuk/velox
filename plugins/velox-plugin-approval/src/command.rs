//! What a `bash` command runs, as far as remembering an approval of it goes.

/// What runs code or continues a line wherever it is written, quotes or not.
const NEVER: [char; 4] = ['$', '`', '\\', '\r'];

/// What, outside quotes and other than `&&`, runs something in a subshell or the background, or
/// redirects.
const UNQUOTED: [char; 5] = ['&', '<', '>', '(', ')'];

/// Redirections that write no file, which commands may carry.
const HARMLESS: [&str; 5] = ["2>&1", ">&2", ">/dev/null", "2>/dev/null", "&>/dev/null"];

/// Programs that run another program, or code, given in their arguments: allowing one would
/// allow anything, so they are only ever allowed once.
// shortcut: the well-known launchers only, not every interpreter; add one when it turns up.
const LAUNCHERS: [&str; 21] = [
    "sh", "bash", "zsh", "dash", "ksh", "fish", "env", "sudo", "doas", "su", "xargs", "nohup",
    "nice", "timeout", "watch", "find", "ssh", "python", "python3", "node", "perl",
];

/// Builtins and shell words that run code, or change what a later command in the same line runs
/// (`set -k`, `printf -v PATH .`, `test -v 'a[PATH=0]'`): never remembered, and never covered in
/// a line of several commands, whatever the config says.
const SHELL_CHANGERS: [&str; 45] = [
    "[",
    "test",
    "bind",
    "compgen",
    "complete",
    "fc",
    "history",
    "jobs",
    "!",
    "{",
    "[[",
    ".",
    "alias",
    "builtin",
    "command",
    "coproc",
    "declare",
    "do",
    "elif",
    "else",
    "enable",
    "eval",
    "exec",
    "export",
    "function",
    "getopts",
    "hash",
    "if",
    "let",
    "mapfile",
    "printf",
    "read",
    "readarray",
    "readonly",
    "set",
    "shopt",
    "source",
    "then",
    "time",
    "trap",
    "typeset",
    "unset",
    "until",
    "wait",
    "while",
];

/// The words of one command, as written.
type Words<'a> = Vec<&'a str>;

/// The commands `command` runs one after another or piped together (`;`, `&&`, `||`, `|`, line
/// breaks), without their [`HARMLESS`] redirections. `None` when it can run or write anything
/// else, or runs nothing.
fn parts(command: &str) -> Option<Vec<Words<'_>>> {
    if command.contains(NEVER) {
        return None;
    }
    let mut parts = Vec::new();
    let mut words = Vec::new();
    let mut quote = None;
    // Where the word being read starts, and whether it holds an unquoted [`UNQUOTED`].
    let (mut start, mut unsafe_word) = (None, false);
    let mut chars = command
        .char_indices()
        .chain([(command.len(), '\n')])
        .peekable();
    while let Some((at, c)) = chars.next() {
        if quote.is_some() && at < command.len() {
            quote = quote.filter(|&open| open != c);
            continue;
        }
        let and = c == '&' && chars.next_if(|&(_, next)| next == '&').is_some();
        let ends_part = and || matches!(c, ';' | '|' | '\n');
        if !ends_part && !matches!(c, ' ' | '\t') {
            // A comment would hide a quote from bash but not from this loop.
            if c == '#' && start.is_none() {
                return None;
            }
            start.get_or_insert(at);
            unsafe_word |= UNQUOTED.contains(&c);
            if matches!(c, '\'' | '"') {
                quote = Some(c);
            }
            continue;
        }
        if let Some(start) = start.take() {
            let word = command.get(start..at)?;
            if !HARMLESS.contains(&word) {
                if unsafe_word {
                    return None;
                }
                words.push(word);
            }
            unsafe_word = false;
        }
        if ends_part && !words.is_empty() {
            parts.push(std::mem::take(&mut words));
        }
    }
    (quote.is_none() && !parts.is_empty()).then_some(parts)
}

/// The words of `prefix` as bash splits them, which is on spaces and tabs only.
fn words(prefix: &str) -> impl Iterator<Item = &str> {
    prefix.split([' ', '\t']).filter(|word| !word.is_empty())
}

/// The starts of `command` that an approval remembers, one for each command it runs: the program
/// and, when the next word reads as a subcommand (`cargo test`, `git status`), that word too.
/// `None` when `command` can do more than run those, or one of them cannot be remembered.
pub(crate) fn prefixes(command: &str) -> Option<Vec<String>> {
    let mut prefixes: Vec<String> = Vec::new();
    for part in parts(command)? {
        let prefix = prefix(&part)?;
        if !prefixes.contains(&prefix) {
            prefixes.push(prefix);
        }
    }
    Some(prefixes)
}

/// Whether `program` is one of [`SHELL_CHANGERS`], or is quoted or an assignment, which could
/// be one.
fn may_change_the_shell(program: &str) -> bool {
    program.contains(['\'', '"', '=']) || SHELL_CHANGERS.contains(&program)
}

/// `None` when the program is a launcher or may change the shell.
fn prefix(words: &[&str]) -> Option<String> {
    let program = words.first().filter(|program| {
        let name = program.rsplit('/').next().unwrap_or(program);
        !may_change_the_shell(program) && !LAUNCHERS.contains(&name)
    })?;
    Some(match words.get(1).filter(|word| is_subcommand(word)) {
        Some(subcommand) => format!("{program} {subcommand}"),
        None => (*program).to_owned(),
    })
}

/// Whether `word` names a subcommand rather than a flag or a path.
fn is_subcommand(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_alphanumeric())
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
}

/// Whether every command `command` runs starts with all the words of one of `prefixes`. An empty
/// prefix starts nothing.
pub(crate) fn covers(command: &str, prefixes: &[String]) -> bool {
    let starts = |part: &Words<'_>, prefix: &str| {
        let mut given = part.iter().copied();
        let mut wanted = words(prefix).peekable();
        wanted.peek().is_some() && wanted.all(|word| given.next() == Some(word))
    };
    parts(command).is_some_and(|parts| {
        let changes_a_later_one = parts.len() > 1
            && parts
                .iter()
                .any(|part| part.first().is_some_and(|word| may_change_the_shell(word)));
        !changes_a_later_one
            && parts
                .iter()
                .all(|part| prefixes.iter().any(|prefix| starts(part, prefix)))
    })
}

#[cfg(test)]
mod tests {
    use super::{covers, prefixes};

    #[test]
    fn each_command_is_remembered_by_its_program_and_a_subcommand() {
        for (command, expected) in [
            ("cargo test --all", &["cargo test"][..]),
            ("git  status", &["git status"]),
            ("npm run build:web", &["npm run"]),
            ("just test-e2e", &["just test-e2e"]),
            ("ls -la", &["ls"]),
            ("cat src/main.rs", &["cat"]),
            (
                "cargo fmt && cargo test 2>&1 | tail -5",
                &["cargo fmt", "cargo test", "tail"],
            ),
            ("cd /x; ls || ls -a\npwd;", &["cd", "ls", "pwd"]),
            ("rg 'a|b; (c)' src 2>/dev/null", &["rg"]),
            ("git commit -m \"fix a; rm b\"", &["git commit"]),
        ] {
            assert_eq!(
                prefixes(command).unwrap_or_default(),
                expected,
                "{command:?}"
            );
        }
    }

    #[test]
    fn what_can_do_more_is_only_allowed_once() {
        for command in [
            "",
            " ; ",
            "echo $(whoami)",
            "echo \"$(whoami)\"",
            "echo `whoami`",
            "echo hi > ~/.bashrc",
            "echo hi >/dev/nullx",
            "ls >| out",
            "ls & rm -rf ~",
            "(rm -rf ~)",
            "cat <<EOF",
            "cargo test \\\n; rm -rf ~",
            "echo 'unclosed",
            "echo # '\nrm -rf ~\n# '",
            "ls && bash build.sh",
            "/bin/sh -c ls",
            "\"sh\" -c ls",
            "env FOO=1 cargo test",
            "FOO=1 sh -c ls",
            "PATH=. ; cargo test",
            "export PATH=. && cargo test",
            "set -k && cargo test PATH=.",
            "printf -v PATH . && cargo test",
            "read -r PATH; cargo test",
            "[[ PATH=0 -eq 0 ]] && cargo test",
            "[ -v 'a[PATH=0]' ] && cargo test",
            "test -v 'a[HOME=0]'; git status",
            "jobs -x rm -rf build",
            "compgen -C 'rm -rf build' x",
            "if true; then rm -rf ~; fi",
            "sudo apt install x",
        ] {
            assert_eq!(prefixes(command), None, "{command:?}");
        }
    }

    #[test]
    fn a_command_is_covered_when_each_of_its_parts_starts_with_an_allowed_prefix() {
        for (command, allowed, expected) in [
            ("cargo test --all", &["cargo test"][..], true),
            ("cargo\ttest", &["cargo test"], true),
            ("cargo test", &["cargo"], true),
            ("cargo testx", &["cargo test"], false),
            ("cargo", &["cargo test"], false),
            ("cargo test | tail", &["cargo test", "tail"], true),
            ("cargo test && rm -rf ~", &["cargo test"], false),
            // Saved before these were refused, or written by hand.
            (
                "export PATH=. && cargo test",
                &["export", "cargo test"],
                false,
            ),
            ("set -k; cargo test PATH=.", &["set", "cargo test"], false),
            (
                "[ -v 'a[PATH=0]' ] && cargo test",
                &["[", "cargo test"],
                false,
            ),
            ("export A=1", &["export"], true),
            ("cargo test > /etc/passwd", &["cargo test"], false),
            ("ls", &[""], false),
            ("ls", &["  "], false),
            ("", &["ls"], false),
            // Bash does not split on a no-break space, so this is one word to it.
            ("cargo\u{a0}test", &["cargo"], false),
        ] {
            let allowed: Vec<String> = allowed.iter().map(ToString::to_string).collect();
            assert_eq!(
                covers(command, &allowed),
                expected,
                "{command:?} by {allowed:?}"
            );
        }
    }
}
