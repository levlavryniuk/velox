use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::time::Instant;
use velox_engine::Core;

const DELAY: Duration = Duration::from_millis(400);

/// The unsent text for one session. Writes are atomic and never share the session's JSONL.
pub(crate) struct DraftStore {
    path: Option<PathBuf>,
    observed: String,
    saved: String,
    deadline: Option<Instant>,
}

impl DraftStore {
    pub(crate) async fn open(core: &Core) -> io::Result<Self> {
        let path = core
            .session_path()
            .await
            .map(|path| path.with_extension("draft"));
        let saved = match &path {
            Some(path) => match fs::read_to_string(path) {
                Ok(text) => text,
                Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
                Err(error) => return Err(error),
            },
            None => String::new(),
        };
        Ok(Self {
            path,
            observed: saved.clone(),
            saved,
            deadline: None,
        })
    }

    pub(crate) fn text(&self) -> &str {
        &self.saved
    }

    pub(crate) fn observe(&mut self, text: String) {
        if text != self.observed {
            self.observed = text;
            self.deadline = if self.observed == self.saved {
                None
            } else {
                Some(Instant::now() + DELAY)
            };
        }
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub(crate) async fn flush(&mut self, core: &Core) -> Result<(), String> {
        if self.observed == self.saved {
            self.deadline = None;
            return Ok(());
        }
        let Some(path) = &self.path else {
            self.deadline = None;
            return Ok(());
        };
        if !self.observed.is_empty() {
            core.persist_session()
                .await
                .map_err(|error| error.to_string())?;
        }
        save(path, &self.observed).map_err(|error| format!("{}: {error}", path.display()))?;
        self.saved.clone_from(&self.observed);
        self.deadline = None;
        Ok(())
    }

    pub(crate) fn retry_later(&mut self) {
        self.deadline = Some(Instant::now() + Duration::from_secs(5));
    }
}

fn save(path: &Path, text: &str) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("draft has no parent directory"))?;
    if text.is_empty() {
        match fs::remove_file(path) {
            Ok(()) => File::open(parent)?.sync_all(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    } else {
        let mut file = tempfile::Builder::new()
            .prefix(".draft-")
            .tempfile_in(parent)?;
        file.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
        file.write_all(text.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist(path).map_err(|error| error.error)?;
        File::open(parent)?.sync_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn saves_exact_text_privately_and_removes_it_when_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.draft");
        save(&path, "hello\n🌍  ").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "hello\n🌍  ");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        save(&path, "changed").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "changed");
        save(&path, "").unwrap();
        assert!(!path.exists());
    }
}
