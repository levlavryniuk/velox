//! The favourite models: the user's own list of models to cycle through, kept in the config file.
//!
//! The Core is the only writer. Each change is made to the file as it is when the change is made
//! and not to a copy read earlier, so what another session or the user's editor changed in the
//! meantime stays; the file is locked while that happens, which orders the changes of sessions
//! that run at once; and a file that does not load is never written over.

use std::fs::File;
use std::path::{Path, PathBuf};

use crate::config::{Config, ConfigError, Favourite};
use crate::config_file::ConfigFile;
use crate::error::FavouriteError;

/// Makes `change` to the config file at `path` and returns the favourites the file holds after it.
/// It waits for another session's change to the file to be done, which is why it is made off the
/// async threads.
///
/// # Errors
///
/// Returns [`FavouriteError`] and leaves the file as it was when it does not load, or cannot be
/// written.
pub(crate) async fn edit(
    path: PathBuf,
    change: impl FnOnce(&mut ConfigFile) + Send + 'static,
) -> Result<Vec<Favourite>, FavouriteError> {
    let unwritten = path.clone();
    tokio::task::spawn_blocking(move || edit_locked(&path, change))
        .await
        .unwrap_or_else(|error| {
            Err(ConfigError::Read {
                path: unwritten,
                source: std::io::Error::other(error),
            }
            .into())
        })
}

fn edit_locked(
    path: &Path,
    change: impl FnOnce(&mut ConfigFile),
) -> Result<Vec<Favourite>, FavouriteError> {
    let _locked = lock(path).map_err(|source| ConfigError::Read {
        path: path.to_owned(),
        source,
    })?;
    match Config::load(path) {
        Ok(_) | Err(ConfigError::NotFound { .. }) => {}
        Err(error) => return Err(error.into()),
    }
    let mut file = ConfigFile::open(path)?;
    change(&mut file);
    file.save()?;
    Ok(Config::parse(&file.to_toml(), path)?.favourites)
}

/// Takes the lock that orders changes to the config file, which is held until the returned file
/// is dropped. The lock is on the directory the file is in: the file itself is replaced by each
/// write, and a lock on what was replaced orders nothing.
fn lock(path: &Path) -> std::io::Result<File> {
    let target = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let directory: PathBuf = target.parent().map(Path::to_owned).unwrap_or_default();
    std::fs::create_dir_all(&directory)?;
    let locked = File::open(&directory)?;
    locked.lock()?;
    Ok(locked)
}
