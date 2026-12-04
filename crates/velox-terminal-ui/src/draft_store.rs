use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::time::Instant;
use velox_engine::{Core, FileMode, replace_file};
use velox_protocol::TextWithImages;

const DELAY: Duration = Duration::from_millis(400);

/// The unsent text and images for one session, kept as JSON. Writes are atomic and never share
/// the session's JSONL.
pub(crate) struct DraftStore {
    path: Option<PathBuf>,
    observed: TextWithImages,
    saved: TextWithImages,
    deadline: Option<Instant>,
}

impl DraftStore {
    pub(crate) async fn open(core: &Core) -> io::Result<Self> {
        let path = core
            .session_path()
            .await
            .map(|path| path.with_extension("draft"));
        let saved = match &path {
            Some(path) => match fs::read(path) {
                // A file that is not a draft in this form is an older one, which is not read.
                Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
                Err(error) if error.kind() == io::ErrorKind::NotFound => TextWithImages::default(),
                Err(error) => return Err(error),
            },
            None => TextWithImages::default(),
        };
        Ok(Self {
            path,
            observed: saved.clone(),
            saved,
            deadline: None,
        })
    }

    pub(crate) fn draft(&self) -> &TextWithImages {
        &self.saved
    }

    pub(crate) fn observe(&mut self, draft: TextWithImages) {
        if draft != self.observed {
            self.observed = draft;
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
        if !self.observed.text.is_empty() {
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

fn save(path: &Path, draft: &TextWithImages) -> io::Result<()> {
    if !draft.text.is_empty() {
        let json = serde_json::to_vec(draft).map_err(io::Error::other)?;
        return replace_file(path, &json, FileMode::Exactly(0o600));
    }
    match fs::remove_file(path) {
        Ok(()) => {
            let parent = path
                .parent()
                .ok_or_else(|| io::Error::other("draft has no parent directory"))?;
            File::open(parent)?.sync_all()
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use velox_protocol::Image;

    #[test]
    fn saves_the_exact_draft_privately_and_removes_it_when_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.draft");
        let draft =
            TextWithImages::new("hello\n🌍  [image 2]").with_image(2, Image { data: vec![7] });

        save(&path, &draft).unwrap();

        let saved: TextWithImages = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved, draft);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        save(&path, &TextWithImages::new("changed")).unwrap();
        assert_eq!(
            serde_json::from_slice::<TextWithImages>(&fs::read(&path).unwrap()).unwrap(),
            TextWithImages::new("changed")
        );
        save(&path, &TextWithImages::default()).unwrap();
        assert!(!path.exists());
    }
}
