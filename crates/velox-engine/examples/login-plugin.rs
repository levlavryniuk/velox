//! A provider that logs in by OAuth or an API key, for the protocol suite.

use std::process::ExitCode;

fn main() -> ExitCode {
    velox_test_fakes::run_login_plugin()
}
