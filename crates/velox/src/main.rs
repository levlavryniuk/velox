//! The `velox` binary.

use clap::Parser;

/// A pi-inspired coding agent.
#[derive(Parser)]
#[command(version)]
struct Cli {}

fn main() {
    Cli::parse();
}
