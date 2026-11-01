//! A plugin crate on disk, for tests of linked plugins: the smallest crate that cargo builds into
//! something that speaks the protocol. It answers `initialize` by hand, with no dependencies, so
//! building it is quick and needs no network.

use std::path::Path;

/// The crate's `main`, which declares a plugin `{id_}` with one tool `{tool}`.
const MAIN: &str = r##"use std::io::BufRead;

fn main() {
    let mut stdin = std::io::stdin().lock();
    let mut request = String::new();
    stdin.read_line(&mut request).unwrap();
    let rest = &request[request.find("\"id\":").unwrap() + 5..];
    let id = &rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap()];
    println!(
        r#"{{"jsonrpc":"2.0","id":{id},"result":{{"id":"{id_}","protocol":"4.0","providers":[],"tools":[{{"name":"{tool}","description":"A tool.","parameters":{{"type":"object"}}}}]}}}}"#
    );
    for _ in stdin.lines() {}
}
"##;

/// Writes into `dir` a crate called `package` whose executable is the plugin `id`, with one tool
/// called `tool`. Writing it again with another tool is how a test edits the plugin.
///
/// # Panics
///
/// Panics when the files cannot be written; this is test support.
#[expect(
    clippy::expect_used,
    reason = "test support: a directory that cannot be written should fail the test loudly"
)]
pub fn write_raw_plugin(dir: &Path, package: &str, id: &str, tool: &str) {
    std::fs::create_dir_all(dir.join("src")).expect("create the crate's directory");
    let manifest = format!(
        "[package]\nname = \"{package}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n"
    );
    std::fs::write(dir.join("Cargo.toml"), manifest).expect("write Cargo.toml");
    let main = MAIN.replace("{id_}", id).replace("{tool}", tool);
    std::fs::write(dir.join("src/main.rs"), main).expect("write main.rs");
}
