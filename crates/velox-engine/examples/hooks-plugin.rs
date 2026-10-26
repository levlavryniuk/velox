//! A plugin that uses every hook and observes every event, for the protocol suite.

use std::process::ExitCode;

fn main() -> ExitCode {
    velox_test_fakes::run_hooks_plugin()
}
