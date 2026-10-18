//! The fake provider plugin as a third-party plugin: the tests install this binary.

use std::process::ExitCode;

fn main() -> ExitCode {
    velox_test_fakes::run_fake_plugin()
}
