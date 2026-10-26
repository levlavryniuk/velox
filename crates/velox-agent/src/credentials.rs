//! Where the credential store lives.

use velox_engine::{Config, CredentialStore, HostDirs};

/// The credential store in the data directory `config` and the host point at.
pub(crate) fn store(config: &Config) -> Result<CredentialStore, String> {
    config
        .credentials_path(&HostDirs::from_process())
        .map(CredentialStore::new)
        .ok_or_else(|| {
            "no data directory for credentials: set HOME, VELOX_DATA_DIR or `data_dir` in the \
             config"
                .to_owned()
        })
}
