//! Choosing the session a run belongs to.

use std::path::Path;

use velox_engine::{Config, HostDirs, Session, SessionInfo, SessionStore};

use crate::cli::SessionChoice;

/// Opens (or prepares) the session `choice` names, stored where `config` and the host say.
pub(crate) fn open(choice: SessionChoice, config: &Config, cwd: &Path) -> Result<Session, String> {
    let session = match choice {
        SessionChoice::Ephemeral => return Ok(Session::ephemeral()),
        SessionChoice::Pick => {
            return Err("choosing a session needs the interactive mode".to_owned());
        }
        SessionChoice::New => Ok(store(config)?.create(cwd)),
        SessionChoice::Latest => {
            let store = store(config)?;
            store
                .open_latest(cwd)
                .map(|latest| latest.unwrap_or_else(|| store.create(cwd)))
        }
        SessionChoice::Id(id) => store(config)?.open(&id),
        SessionChoice::File(path) => {
            // Kept absolute, so that plugins find what they keep beside it from anywhere.
            let path = std::path::absolute(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            Session::at(&path, cwd)
        }
    };
    session.map_err(|error| error.to_string())
}

/// The sessions of `cwd`, most recently written first, for the user to choose among.
pub(crate) fn list(config: &Config, cwd: &Path) -> Result<Vec<SessionInfo>, String> {
    store(config)?
        .list_sessions(cwd)
        .map_err(|error| error.to_string())
}

/// Where the sessions are kept.
pub(crate) fn store(config: &Config) -> Result<SessionStore, String> {
    config
        .sessions_dir(&HostDirs::from_process())
        .map(SessionStore::new)
        .ok_or_else(|| {
            "no data directory for sessions: set HOME, VELOX_DATA_DIR or `data_dir` in the config"
                .to_owned()
        })
}
