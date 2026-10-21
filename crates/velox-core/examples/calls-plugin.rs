//! A plugin that makes every call a plugin may make to the Core, for the protocol suite.

use std::process::ExitCode;

fn main() -> ExitCode {
    velox_test_fakes::run_calls_plugin()
}
