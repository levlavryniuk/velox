//! Offline documentation, compiled from the same files authors read in the repository.

use std::io::{self, Write};
use std::process::ExitCode;

use crate::print;

struct Topic {
    name: &'static str,
    text: &'static str,
    files: &'static [SourceFile],
}

struct SourceFile {
    path: &'static str,
    language: &'static str,
    text: &'static str,
}

macro_rules! page {
    ($name:literal, $path:literal) => {
        Topic {
            name: $name,
            text: include_str!(concat!("../../../docs/user/", $path)),
            files: &[],
        }
    };
}

macro_rules! example {
    ($name:literal) => {
        example!($name, "Cargo.toml" => "toml", "src/main.rs" => "rust")
    };
    ($name:literal, $($path:literal => $language:literal),+) => {
        Topic {
            name: concat!("examples/", $name),
            text: concat!("# Example: ", $name, "\n"),
            files: &[
                SourceFile {
                    path: "README.md",
                    language: "markdown",
                    text: include_str!(concat!("../../../docs/user/examples/", $name, "/README.md")),
                },
                $(SourceFile {
                    path: $path,
                    language: $language,
                    text: include_str!(concat!("../../../docs/user/examples/", $name, "/", $path)),
                }),+
            ],
        }
    };
}

const TOPICS: &[Topic] = &[
    page!("readme", "README.md"),
    page!("sdk", "sdk.md"),
    page!("protocol", "protocol.md"),
    page!("schema", "schema.json"),
    page!("config", "config.md"),
    page!("keybinds", "keybinds.md"),
    page!("theme", "theme.md"),
    page!("skills", "skills.md"),
    page!("providers", "providers.md"),
    page!("stats", "stats.md"),
    page!("skill", "skills/velox/SKILL.md"),
    example!("rust-tool"),
    example!("rust-hook"),
    example!("rust-provider"),
    example!("python", "plugin.py" => "python"),
];

pub(crate) fn run(name: &str) -> ExitCode {
    let mut output = io::stdout().lock();
    let written = if name == "list" {
        TOPICS
            .iter()
            .try_for_each(|topic| writeln!(output, "{}", topic.name))
    } else {
        let Some(topic) = TOPICS.iter().find(|topic| topic.name == name) else {
            return print::fail(
                &format!("unknown docs topic `{name}`; run `vx docs list`"),
                print::EXIT_USAGE,
            );
        };
        write_topic(topic, &mut output)
    };
    match written.and_then(|()| output.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => print::fail(
            &format!("could not write docs: {error}"),
            print::EXIT_FAILURE,
        ),
    }
}

fn write_topic(topic: &Topic, output: &mut impl Write) -> io::Result<()> {
    output.write_all(topic.text.as_bytes())?;
    for file in topic.files {
        let longest = file
            .text
            .split(|character| character != '`')
            .map(str::len)
            .max()
            .unwrap_or(0);
        let fence = "`".repeat(3.max(longest + 1));
        writeln!(output, "\n### {}\n\n{fence}{}", file.path, file.language)?;
        output.write_all(file.text.as_bytes())?;
        if !file.text.ends_with('\n') {
            writeln!(output)?;
        }
        writeln!(output, "{fence}")?;
    }
    Ok(())
}
