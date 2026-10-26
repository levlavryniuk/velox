//! A plugin that asks the user things and shows them state, for the protocol suite.

use std::process::ExitCode;

fn main() -> ExitCode {
    velox_test_fakes::run_ui_plugin()
}
