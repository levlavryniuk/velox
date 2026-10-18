//! The plugin as a subprocess: `velox` starts this for a third-party entry, and the tests start
//! it to check the plugin over the same transport.

use std::process::ExitCode;

fn main() -> ExitCode {
    velox_plugin_openai_compat::run()
}
