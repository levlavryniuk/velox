//! A plugin that breaks the protocol on purpose, for the protocol suite.

use std::process::ExitCode;

fn main() -> ExitCode {
    velox_test_fakes::run_rogue_plugin()
}
