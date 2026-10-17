//! Choosing the session a run belongs to.

use std::path::Path;

use velox_core::{Config, HostDirs, Session, SessionStore};

use crate::cli::SessionChoice;

/// Opens (or prepares) the session `choice` names, stored where `config` and the host say.
pub(crate) fn open(choice: SessionChoice, config: &Config, cwd: &Path) -> Result<Session, String> {
    let session = match choice {
        SessionChoice::Ephemeral => return Ok(Session::ephemeral()),
        SessionChoice::New => Ok(store(config)?.create(cwd)),
        SessionChoice::Latest => {
            let store = store(config)?;
            store
                .open_latest(cwd)
                .map(|latest| latest.unwrap_or_else(|| store.create(cwd)))
        }
        SessionChoice::Id(id) => store(config)?.open(&id),
    };
    session.map_err(|error| error.to_string())
}

fn store(config: &Config) -> Result<SessionStore, String> {
    config
        .sessions_dir(&HostDirs::from_process())
        .map(SessionStore::new)
        .ok_or_else(|| {
            "no data directory for sessions: set HOME, VELOX_DATA_DIR or `data_dir` in the config"
                .to_owned()
        })
}
