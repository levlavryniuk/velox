//! Before-images: the content a file held before `edit` or `write` changed it, kept beside the
//! session so that an amend can put it back.
//!
//! Each image is a file named by the SHA-256 of its content, in a directory next to the session
//! file, so the images go away with the session and a content kept twice is stored once.

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use tokio::fs::{DirBuilder, OpenOptions};
use tokio::io::AsyncWriteExt as _;

use crate::ledger::sha256_hex;

/// The most a single file may hold and still have its content kept.
pub(crate) const MAX_FILE_BYTES: usize = 1024 * 1024;
/// The most content kept for one session, in bytes.
pub(crate) const MAX_SESSION_BYTES: u64 = 64 * 1024 * 1024;
/// An image holds what a file held, so only the user may read it.
const PRIVATE_FILE: u32 = 0o600;
/// Only the user may look into the directory of images.
const PRIVATE_DIR: u32 = 0o700;

/// The before-images of one session.
pub(crate) struct Checkpoints {
    dir: PathBuf,
    session_limit: u64,
}

impl Checkpoints {
    /// The images of the session stored in `session_file`.
    pub(crate) fn beside(session_file: &Path) -> Self {
        Self {
            dir: session_file.with_extension("checkpoints"),
            session_limit: MAX_SESSION_BYTES,
        }
    }

    /// Keeps `content` so that [`load`](Self::load) can give it back. Content over
    /// [`MAX_FILE_BYTES`], or that would take the session over [`MAX_SESSION_BYTES`], is not
    /// kept, and that is not an error: it is for [`load`](Self::load) to say there is none.
    ///
    /// # Errors
    ///
    /// Fails when the directory or the image cannot be written.
    pub(crate) async fn keep(&self, content: &[u8]) -> io::Result<()> {
        if content.len() > MAX_FILE_BYTES {
            return Ok(());
        }
        let image = self.path_of(&sha256_hex(content));
        if tokio::fs::try_exists(&image).await? {
            return Ok(());
        }
        let used = self.size().await?;
        if used.saturating_add(content.len() as u64) > self.session_limit {
            return Ok(());
        }
        DirBuilder::new()
            .recursive(true)
            .mode(PRIVATE_DIR)
            .create(&self.dir)
            .await?;
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(PRIVATE_FILE)
            .open(&image)
            .await?;
        file.write_all(content).await?;
        file.flush().await
    }

    /// The content whose SHA-256 is `hash`, or `None` when it was not kept or what is stored
    /// under that name is not that content.
    ///
    /// # Errors
    ///
    /// Fails when the image exists and cannot be read.
    pub(crate) async fn load(&self, hash: &str) -> io::Result<Option<Vec<u8>>> {
        match tokio::fs::read(self.path_of(hash)).await {
            Ok(content) => Ok((sha256_hex(&content) == hash).then_some(content)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Deletes the image of `hash`, if there is one. An image that cannot be deleted is left
    /// behind: it only takes room, and the session's own size limit bounds that.
    pub(crate) async fn discard(&self, hash: &str) {
        tokio::fs::remove_file(self.path_of(hash)).await.ok();
    }

    /// Where the image of `hash` is kept.
    pub(crate) fn path_of(&self, hash: &str) -> PathBuf {
        self.dir.join(hash)
    }

    /// How many bytes the images take.
    async fn size(&self) -> io::Result<u64> {
        let mut entries = match tokio::fs::read_dir(&self.dir).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        };
        let mut total = 0;
        while let Some(entry) = entries.next_entry().await? {
            total += entry.metadata().await?.len();
        }
        Ok(total)
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::{Checkpoints, MAX_FILE_BYTES};
    use crate::ledger::sha256_hex;

    fn checkpoints(dir: &TempDir) -> Checkpoints {
        Checkpoints::beside(&dir.path().join("session.jsonl"))
    }

    #[tokio::test]
    async fn content_comes_back_by_its_hash_bytes_and_all() {
        let dir = TempDir::new().unwrap();
        let images = checkpoints(&dir);
        let binary = [0u8, 159, 146, 150, 255];

        images.keep(&binary).await.unwrap();

        let loaded = images.load(&sha256_hex(&binary)).await.unwrap();
        assert_eq!(loaded.as_deref(), Some(binary.as_slice()));
    }

    #[tokio::test]
    async fn the_images_sit_beside_the_session_file_under_the_hash() {
        let dir = TempDir::new().unwrap();
        let images = checkpoints(&dir);

        images.keep(b"old").await.unwrap();

        let expected = dir
            .path()
            .join("session.checkpoints")
            .join(sha256_hex(b"old"));
        assert_eq!(images.path_of(&sha256_hex(b"old")), expected);
        assert_eq!(std::fs::read(expected).unwrap(), b"old");
    }

    #[tokio::test]
    async fn content_over_the_file_limit_is_not_kept() {
        let dir = TempDir::new().unwrap();
        let images = checkpoints(&dir);
        let big = vec![b'x'; MAX_FILE_BYTES + 1];
        let just_fits = vec![b'y'; MAX_FILE_BYTES];

        images.keep(&big).await.unwrap();
        images.keep(&just_fits).await.unwrap();

        assert_eq!(images.load(&sha256_hex(&big)).await.unwrap(), None);
        assert!(
            images
                .load(&sha256_hex(&just_fits))
                .await
                .unwrap()
                .is_some()
        );
    }

    #[tokio::test]
    async fn content_that_would_take_the_session_over_its_limit_is_not_kept() {
        let dir = TempDir::new().unwrap();
        let mut images = checkpoints(&dir);
        images.session_limit = 10;

        images.keep(b"123456").await.unwrap();
        images.keep(b"abcdef").await.unwrap();
        images.keep(b"1234").await.unwrap();

        assert!(images.load(&sha256_hex(b"123456")).await.unwrap().is_some());
        assert_eq!(images.load(&sha256_hex(b"abcdef")).await.unwrap(), None);
        assert!(images.load(&sha256_hex(b"1234")).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn content_already_kept_takes_no_further_room() {
        let dir = TempDir::new().unwrap();
        let mut images = checkpoints(&dir);
        images.session_limit = 6;

        images.keep(b"123456").await.unwrap();
        images.keep(b"123456").await.unwrap();

        assert!(images.load(&sha256_hex(b"123456")).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn an_image_that_is_not_what_its_name_says_is_not_content() {
        let dir = TempDir::new().unwrap();
        let images = checkpoints(&dir);
        images.keep(b"old").await.unwrap();
        let hash = sha256_hex(b"old");
        std::fs::write(images.path_of(&hash), b"torn").unwrap();

        assert_eq!(images.load(&hash).await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_discarded_image_is_gone_and_discarding_it_again_is_harmless() {
        let dir = TempDir::new().unwrap();
        let images = checkpoints(&dir);
        images.keep(b"old").await.unwrap();
        let hash = sha256_hex(b"old");

        images.discard(&hash).await;
        images.discard(&hash).await;

        assert_eq!(images.load(&hash).await.unwrap(), None);
    }
}
