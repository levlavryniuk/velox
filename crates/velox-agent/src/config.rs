//! Where the config file is.

use std::path::{Path, PathBuf};

use velox_engine::resolve_config_path;

/// The config file `--config`, `VELOX_CONFIG` or the home default names.
pub(crate) fn path(flag: Option<&Path>) -> Result<PathBuf, String> {
    resolve_config_path(
        flag.map(Path::to_owned),
        std::env::var_os("VELOX_CONFIG").map(Into::into),
        std::env::home_dir(),
    )
    .ok_or_else(|| "no config file: set HOME, VELOX_CONFIG or --config".to_owned())
}
