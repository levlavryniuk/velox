//! Where fetched pages and images are kept: files beside the session, so `read` can page through them and
//! they go away with it.

use std::fs::{self, DirBuilder, File};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use reqwest::Url;
use sha2::{Digest as _, Sha256};
use tempfile::TempDir;

use crate::limits::{SESSION_BUDGET, STALE_AFTER};

/// The extension of the directory that holds a session's pages, next to the session's own file.
const SESSION_DIR_EXTENSION: &str = "web";

/// The start of the name of a temporary directory, which is how a stale one is recognised.
const TEMP_PREFIX: &str = "velox-web-";

/// The start of the name of a file being written: not a page yet, so eviction leaves it alone.
const SCRATCH_PREFIX: &str = ".";

/// The longest readable part of a file's name.
const SLUG_CHARS: usize = 48;

pub(crate) struct Store {
    /// Where temporary directories go.
    temp_root: PathBuf,
    /// The most one directory of pages holds, about.
    budget: u64,
    /// The directory of a session that is not saved, made when it is first needed and removed
    /// with the store.
    unsaved: Mutex<Option<TempDir>>,
}

impl Store {
    pub(crate) fn new() -> Self {
        Self::in_root(std::env::temp_dir(), SESSION_BUDGET)
    }

    fn in_root(temp_root: PathBuf, budget: u64) -> Self {
        Self {
            temp_root,
            budget,
            unsaved: Mutex::new(None),
        }
    }

    /// Writes `content` as the stored copy of `url`, replacing the one from an earlier read, and
    /// answers where it is. `session_file` is where the session is saved, if it is, and
    /// `extension` is how the file ends: what `read` and the model take it for.
    pub(crate) async fn save(
        self: &Arc<Self>,
        session_file: Option<&Path>,
        url: &Url,
        extension: &str,
        content: impl Into<Vec<u8>>,
    ) -> io::Result<PathBuf> {
        let store = Arc::clone(self);
        let session_file = session_file.map(Path::to_path_buf);
        let name = file_name(url, extension);
        let content = content.into();
        tokio::task::spawn_blocking(move || {
            let dir = store.directory(session_file.as_deref())?;
            let path = write_private(&dir, &name, &content)?;
            evict_oldest(&dir, &path, store.budget)?;
            Ok(path)
        })
        .await
        .map_err(io::Error::other)?
    }

    /// The directory for a session saved at `session_file`; a temporary one when it is not.
    fn directory(&self, session_file: Option<&Path>) -> io::Result<PathBuf> {
        match session_file {
            Some(file) => Ok(file.with_extension(SESSION_DIR_EXTENSION)),
            None => self.unsaved_directory(),
        }
    }

    fn unsaved_directory(&self) -> io::Result<PathBuf> {
        let mut unsaved = self.unsaved.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(dir) = unsaved.as_ref() {
            return Ok(dir.path().to_path_buf());
        }
        sweep_stale(&self.temp_root);
        let dir = tempfile::Builder::new()
            .prefix(TEMP_PREFIX)
            .tempdir_in(&self.temp_root)?;
        let path = dir.path().to_path_buf();
        *unsaved = Some(dir);
        Ok(path)
    }
}

/// A hash of the URL, so one URL is always one file, and a slug of it to recognise it by.
fn file_name(url: &Url, extension: &str) -> String {
    let hash = Sha256::digest(url.as_str().as_bytes());
    let prefix = hash.as_slice().first_chunk().copied().unwrap_or_default();
    let hash = format!("{:016x}", u64::from_be_bytes(prefix));
    let readable = format!("{}{}", url.host_str().unwrap_or_default(), url.path());
    let slug = readable
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>();
    let slug = slug
        .split('-')
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug: String = slug.chars().take(SLUG_CHARS).collect();
    format!("{hash}-{}.{extension}", slug.trim_end_matches('-'))
}

/// Writes `content` to `dir/name` for its owner only, through a temporary name so a reader never
/// sees half of it. The directory is made, for its owner only, when it is not there.
fn write_private(dir: &Path, name: &str, content: &[u8]) -> io::Result<PathBuf> {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    let unique = WRITES.fetch_add(1, Ordering::Relaxed);
    let temporary = dir.join(format!(
        "{SCRATCH_PREFIX}{name}.{}-{unique}.tmp",
        std::process::id()
    ));
    let path = dir.join(name);
    let written = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)
        .and_then(|mut file| file.write_all(content))
        .and_then(|()| fs::rename(&temporary, &path));
    if written.is_err() {
        fs::remove_file(&temporary).ok();
    }
    written.map(|()| path)
}

/// Removes the oldest pages of `dir` until it holds at most `budget` bytes, never `keep`.
///
/// Other calls write, replace and evict pages in `dir` meanwhile: their scratch files are left
/// alone, and a page that is gone by the time it is looked at or removed is taken as evicted.
fn evict_oldest(dir: &Path, keep: &Path, budget: u64) -> io::Result<()> {
    let mut pages = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(SCRATCH_PREFIX)
        {
            continue;
        }
        let Some(metadata) = unless_vanished(entry.metadata())? else {
            continue;
        };
        if metadata.is_file() {
            pages.push((metadata.modified()?, entry.path(), metadata.len()));
        }
    }
    pages.sort();
    let mut total: u64 = pages.iter().map(|(_, _, size)| size).sum();
    for (_, path, size) in pages {
        if total <= budget {
            break;
        }
        if path != keep {
            unless_vanished(fs::remove_file(&path))?;
            total -= size;
        }
    }
    Ok(())
}

/// What `result` holds, or `None` when the file it was about is not there any more.
fn unless_vanished<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Removes the temporary directories in `root` that nobody has written to for [`STALE_AFTER`]:
/// the ones a process that was killed could not remove.
fn sweep_stale(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.filter_map(Result::ok) {
        let is_ours = entry.file_name().to_string_lossy().starts_with(TEMP_PREFIX);
        let idle = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok());
        if is_ours && idle.is_some_and(|idle| idle >= STALE_AFTER) {
            fs::remove_dir_all(entry.path()).ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn age(path: &Path, by: Duration) {
        let file = File::options().read(true).open(path).unwrap();
        file.set_modified(SystemTime::now() - by).unwrap();
    }

    fn store(root: &Path, budget: u64) -> Arc<Store> {
        Arc::new(Store::in_root(root.to_path_buf(), budget))
    }

    #[test]
    fn a_name_is_a_hash_of_the_url_and_a_slug_of_where_it_points() {
        let name = file_name(&url("https://Docs.Example.com/guide/Intro?x=1#top"), "txt");
        assert!(
            name.ends_with("-docs-example-com-guide-intro.txt"),
            "{name}"
        );
        let hash = name.split('-').next().unwrap();
        assert_eq!(hash.len(), 16);
        assert_ne!(
            name,
            file_name(&url("https://docs.example.com/guide/Intro?x=2"), "txt")
        );
    }

    #[test]
    fn a_long_url_gets_a_bounded_name() {
        let name = file_name(
            &url(&format!("https://example.com/{}", "a".repeat(500))),
            "txt",
        );
        assert!(name.len() < 80, "{name}");
    }

    #[tokio::test]
    async fn pages_of_a_saved_session_sit_beside_it_privately() {
        let sessions = tempfile::tempdir().unwrap();
        let session = sessions.path().join("2026_abc.jsonl");
        let store = store(sessions.path(), SESSION_BUDGET);

        let path = store
            .save(
                Some(&session),
                &url("https://example.com/a"),
                "txt",
                "text".to_owned(),
            )
            .await
            .unwrap();

        assert_eq!(path.parent().unwrap(), sessions.path().join("2026_abc.web"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "text");
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
    }

    #[tokio::test]
    async fn reading_a_url_again_replaces_its_file_and_leaves_no_temporary_one() {
        let sessions = tempfile::tempdir().unwrap();
        let session = sessions.path().join("s.jsonl");
        let store = store(sessions.path(), SESSION_BUDGET);
        let page = url("https://example.com/a");

        let first = store
            .save(Some(&session), &page, "txt", "one".to_owned())
            .await
            .unwrap();
        let second = store
            .save(Some(&session), &page, "txt", "two".to_owned())
            .await
            .unwrap();

        assert_eq!(first, second);
        assert_eq!(fs::read_to_string(&second).unwrap(), "two");
        assert_eq!(fs::read_dir(second.parent().unwrap()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn the_oldest_pages_go_first_when_a_session_holds_too_much() {
        let sessions = tempfile::tempdir().unwrap();
        let session = sessions.path().join("s.jsonl");
        let store = store(sessions.path(), 25);
        let mut saved = Vec::new();
        for (index, page) in ["a", "b", "c"].iter().enumerate() {
            let path = store
                .save(
                    Some(&session),
                    &url(&format!("https://example.com/{page}")),
                    "txt",
                    "x".repeat(10),
                )
                .await
                .unwrap();
            age(&path, Duration::from_secs(100 - index as u64));
            saved.push(path);
        }
        let newest = store
            .save(
                Some(&session),
                &url("https://example.com/d"),
                "txt",
                "x".repeat(10),
            )
            .await
            .unwrap();

        let present: Vec<bool> = saved.iter().map(|path| path.exists()).collect();
        assert_eq!(present, [false, false, true]);
        assert!(newest.exists());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 8)]
    async fn saves_at_once_never_fail_on_what_another_one_evicts() {
        let sessions = tempfile::tempdir().unwrap();
        let session = sessions.path().join("s.jsonl");
        let store = store(sessions.path(), 64);

        let saves: Vec<_> = (0..400)
            .map(|page| {
                let store = Arc::clone(&store);
                let session = session.clone();
                tokio::spawn(async move {
                    let page = url(&format!("https://example.com/{page}"));
                    store
                        .save(Some(&session), &page, "txt", "x".repeat(40))
                        .await
                })
            })
            .collect();

        for save in saves {
            save.await.unwrap().unwrap();
        }
    }

    #[test]
    fn the_scratch_file_of_a_write_under_way_is_not_evicted() {
        let dir = tempfile::tempdir().unwrap();
        let kept = dir.path().join("kept.txt");
        let scratch = dir.path().join(".other.txt.1-1.tmp");
        fs::write(&kept, "x".repeat(10)).unwrap();
        fs::write(&scratch, "x".repeat(10)).unwrap();

        evict_oldest(dir.path(), &kept, 5).unwrap();

        assert!(scratch.exists());
        assert!(kept.exists());
    }

    #[tokio::test]
    async fn a_page_over_the_budget_by_itself_is_kept() {
        let sessions = tempfile::tempdir().unwrap();
        let session = sessions.path().join("s.jsonl");
        let store = store(sessions.path(), 5);

        let path = store
            .save(
                Some(&session),
                &url("https://example.com/big"),
                "txt",
                "x".repeat(50),
            )
            .await
            .unwrap();

        assert!(path.exists());
    }

    #[tokio::test]
    async fn an_unsaved_session_gets_a_private_temporary_directory_that_goes_with_the_store() {
        let root = tempfile::tempdir().unwrap();
        let store = store(root.path(), SESSION_BUDGET);

        let path = store
            .save(
                None,
                &url("https://example.com/a"),
                "txt",
                "text".to_owned(),
            )
            .await
            .unwrap();
        let dir = path.parent().unwrap().to_path_buf();

        assert_eq!(dir.parent().unwrap(), root.path());
        assert_eq!(mode(&dir), 0o700);
        drop(store);
        assert!(!dir.exists(), "the directory outlived the store");
    }

    #[tokio::test]
    async fn the_next_start_sweeps_a_stale_temporary_directory_and_leaves_fresh_ones() {
        let root = tempfile::tempdir().unwrap();
        let stale = root.path().join(format!("{TEMP_PREFIX}stale"));
        let fresh = root.path().join(format!("{TEMP_PREFIX}fresh"));
        let unrelated = root.path().join("other-stale");
        for dir in [&stale, &fresh, &unrelated] {
            fs::create_dir(dir).unwrap();
        }
        age(&stale, STALE_AFTER + Duration::from_secs(60));
        age(&unrelated, STALE_AFTER + Duration::from_secs(60));

        store(root.path(), SESSION_BUDGET)
            .save(
                None,
                &url("https://example.com/a"),
                "txt",
                "text".to_owned(),
            )
            .await
            .unwrap();

        assert!(!stale.exists());
        assert!(fresh.exists());
        assert!(unrelated.exists());
    }
}
