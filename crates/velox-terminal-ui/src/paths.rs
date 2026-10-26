//! Finding the paths that an `@` in the editor can be completed to.
//!
//! A query is matched as a literal, case-insensitive piece of a name, or of the whole path when
//! it holds a slash. Nothing is matched by scattered letters: typing the exact name of a
//! directory finds that directory, not every path that happens to contain its letters.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ignore::{WalkBuilder, WalkState};
use velox_engine::Cancel;

/// The most candidates a search returns.
const RESULTS: usize = 20;
/// How many candidates a search thread keeps before it drops the ones that can no longer make
/// the cut.
const KEPT_PER_THREAD: usize = RESULTS * 8;

/// Points for a name that is the query.
const EXACT_NAME: u32 = 100;
/// Points for a name that starts with the query.
const NAME_PREFIX: u32 = 80;
/// Points for a name that contains the query.
const NAME_CONTAINS: u32 = 50;
/// Points for a path that contains the query, though its name does not.
const PATH_CONTAINS: u32 = 30;
/// Points added to a directory, which is more often what is being looked for.
const DIRECTORY_BONUS: u32 = 10;

/// The directories a typed path can start from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Roots {
    /// What a path with no root of its own is relative to.
    cwd: PathBuf,
    /// What `~/` stands for, when the home directory is known.
    home: Option<PathBuf>,
}

impl Roots {
    pub(crate) fn new(cwd: &Path, home: Option<&Path>) -> Self {
        Self {
            cwd: cwd.to_path_buf(),
            home: home.map(Path::to_path_buf),
        }
    }

    /// `typed_directory` as a directory that exists.
    fn resolve(&self, typed_directory: &str) -> Option<PathBuf> {
        let directory = match typed_directory.strip_prefix("~/") {
            Some(under_home) => self.home.as_ref()?.join(under_home),
            None => self.cwd.join(typed_directory),
        };
        directory.is_dir().then_some(directory)
    }
}

/// What to look for, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PathSearch {
    /// The directory that is walked.
    directory: PathBuf,
    /// What was typed up to and including the last slash that named `directory`; candidates
    /// are shown behind it.
    typed_directory: String,
    /// What is matched.
    query: String,
}

impl PathSearch {
    /// The search for `typed`, the text after an `@`. A directory typed before the last slash
    /// (relative to the working directory, absolute, or under home with a `~/`) is where to
    /// look; otherwise the whole of `typed` is looked for under the working directory.
    pub(crate) fn new(roots: &Roots, typed: &str) -> Self {
        let (typed_directory, query) =
            typed.split_at(typed.rfind('/').map_or(0, |slash| slash + 1));
        if !typed_directory.is_empty()
            && let Some(directory) = roots.resolve(typed_directory)
        {
            return Self {
                directory,
                typed_directory: typed_directory.to_owned(),
                query: query.to_owned(),
            };
        }
        Self {
            directory: roots.cwd.clone(),
            typed_directory: String::new(),
            query: typed.to_owned(),
        }
    }

    /// The best matches, best first, each written the way it is inserted: behind what was typed
    /// of its directory, with a slash after a directory. With nothing to match, the entries of
    /// the directory. Stops early, returning nothing, once `cancel` is cancelled.
    pub(crate) fn run(&self, cancel: &Cancel) -> Vec<String> {
        let mut found = if self.query.is_empty() {
            self.walk(1, cancel)
        } else {
            self.walk(usize::MAX, cancel)
        };
        if cancel.is_cancelled() {
            return Vec::new();
        }
        found.sort_unstable_by(Entry::best_first);
        found.truncate(RESULTS);
        found
            .into_iter()
            .map(|entry| format!("{}{}", self.typed_directory, entry.relative))
            .collect()
    }

    fn walk(&self, depth: usize, cancel: &Cancel) -> Vec<Entry> {
        let query = self.query.to_lowercase();
        let sink = Arc::new(Mutex::new(Vec::new()));
        WalkBuilder::new(&self.directory)
            .max_depth(Some(depth))
            .build_parallel()
            .run(|| {
                let mut collector = Collector {
                    kept: Vec::new(),
                    sink: Arc::clone(&sink),
                };
                let (directory, query, cancel) = (&self.directory, &query, cancel);
                Box::new(move |entry| {
                    if cancel.is_cancelled() {
                        return WalkState::Quit;
                    }
                    if let Ok(entry) = entry
                        && let Some(found) = Entry::of(directory, &entry, query)
                    {
                        collector.keep(found);
                    }
                    WalkState::Continue
                })
            });
        std::mem::take(&mut *sink.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// A path that matched.
#[derive(Debug, PartialEq, Eq)]
struct Entry {
    score: u32,
    /// Relative to the searched directory, with a slash after a directory.
    relative: String,
}

impl Entry {
    /// What `entry` is worth for the lowercase `query`, or `None` when it does not match, or is
    /// the searched `directory` itself. With an empty query everything is worth the same.
    fn of(directory: &Path, entry: &ignore::DirEntry, query: &str) -> Option<Self> {
        let relative = entry.path().strip_prefix(directory).ok()?;
        if relative.as_os_str().is_empty() {
            return None;
        }
        let is_directory = entry.file_type().is_some_and(|kind| kind.is_dir());
        let mut relative = relative.to_string_lossy().replace('\\', "/");
        let score = score(&relative, query, is_directory)?;
        if is_directory {
            relative.push('/');
        }
        Some(Self { score, relative })
    }

    /// Higher scores first, then the shallower, then the alphabetical, so that the same
    /// matches always come in the same order.
    fn best_first(first: &Self, second: &Self) -> std::cmp::Ordering {
        second
            .score
            .cmp(&first.score)
            .then_with(|| first.depth().cmp(&second.depth()))
            .then_with(|| first.relative.cmp(&second.relative))
    }

    fn depth(&self) -> usize {
        self.relative.trim_end_matches('/').matches('/').count()
    }
}

/// How well `relative` (no slash after a directory) matches the lowercase `query`.
fn score(relative: &str, query: &str, is_directory: bool) -> Option<u32> {
    let path = relative.to_lowercase();
    let name = path.rsplit('/').next().unwrap_or(&path);
    let points = if query.is_empty() {
        1
    } else if name == query {
        EXACT_NAME
    } else if name.starts_with(query) {
        NAME_PREFIX
    } else if name.contains(query) {
        NAME_CONTAINS
    } else if path.contains(query) {
        PATH_CONTAINS
    } else {
        return None;
    };
    Some(points + if is_directory { DIRECTORY_BONUS } else { 0 })
}

/// What one walker thread keeps: only the best entries it has seen, handed over when the thread
/// is done.
struct Collector {
    kept: Vec<Entry>,
    sink: Arc<Mutex<Vec<Entry>>>,
}

impl Collector {
    fn keep(&mut self, entry: Entry) {
        self.kept.push(entry);
        if self.kept.len() >= KEPT_PER_THREAD * 2 {
            self.kept.sort_unstable_by(Entry::best_first);
            self.kept.truncate(KEPT_PER_THREAD);
        }
    }
}

impl Drop for Collector {
    fn drop(&mut self) {
        self.sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .append(&mut self.kept);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory holding `files` (a trailing slash makes a directory).
    fn tree(files: &[&str]) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for file in files {
            let path = root.path().join(file);
            if file.ends_with('/') {
                std::fs::create_dir_all(path).unwrap();
            } else {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, "").unwrap();
            }
        }
        root
    }

    fn found(root: &Path, typed: &str) -> Vec<String> {
        PathSearch::new(&Roots::new(root, None), typed).run(&Cancel::new())
    }

    #[test]
    fn the_exact_name_of_a_directory_comes_first() {
        let root = tree(&[
            "Games/battlenet/Hearthstone/Aether.log",
            "Wallpapers/Aether/",
            "Wallpapers/Aether/sky.png",
            "notes/wallpapers.txt",
        ]);

        assert_eq!(
            found(root.path(), "Wallpapers")[0],
            "Wallpapers/",
            "not a deeper path that only contains the name"
        );
    }

    #[test]
    fn letters_scattered_across_a_path_do_not_match() {
        let root = tree(&["Games/Blizzard Entertainment/Hearthstone/Player-prev.log"]);

        assert_eq!(found(root.path(), "Aether"), Vec::<String>::new());
    }

    #[test]
    fn names_rank_exact_then_prefix_then_contains_then_path() {
        let root = tree(&[
            "docs/readme",
            "docs/readme.md",
            "docs/my-readme",
            "readme/intro.md",
        ]);

        assert_eq!(
            found(root.path(), "readme"),
            [
                "readme/",
                "docs/readme",
                "docs/readme.md",
                "docs/my-readme",
                "readme/intro.md"
            ]
        );
    }

    #[test]
    fn case_does_not_matter() {
        let root = tree(&["Wallpapers/"]);

        assert_eq!(found(root.path(), "wALLpap"), ["Wallpapers/"]);
    }

    #[test]
    fn hidden_and_gitignored_paths_are_left_out() {
        let root = tree(&[
            ".git/",
            ".hidden/Wallpaper.qml",
            "ignored/Wallpaper.qml",
            "Wallpapers/Aether.png",
            ".gitignore",
        ]);
        std::fs::write(root.path().join(".gitignore"), "ignored/\n").unwrap();

        assert_eq!(
            found(root.path(), "wallpaper"),
            ["Wallpapers/", "Wallpapers/Aether.png"]
        );
    }

    #[test]
    fn a_typed_directory_is_where_to_look_and_stays_in_front() {
        let root = tree(&["src/main.rs", "src/lib.rs", "main.rs"]);

        assert_eq!(found(root.path(), "src/ma"), ["src/main.rs"]);
    }

    #[test]
    fn a_typed_directory_alone_lists_its_entries_directories_first() {
        let root = tree(&["src/b.rs", "src/a.rs", "src/deep/c.rs", "other.rs"]);

        assert_eq!(
            found(root.path(), "src/"),
            ["src/deep/", "src/a.rs", "src/b.rs"]
        );
    }

    #[test]
    fn nothing_typed_lists_the_working_directory() {
        let root = tree(&["b.rs", "a/", "a/inner.rs"]);

        assert_eq!(found(root.path(), ""), ["a/", "b.rs"]);
    }

    #[test]
    fn a_path_with_no_such_directory_matches_the_whole_path() {
        let root = tree(&["crates/core/src/main.rs"]);

        assert_eq!(
            found(root.path(), "core/src/ma"),
            ["crates/core/src/main.rs"]
        );
    }

    #[test]
    fn a_directory_under_home_is_where_to_look() {
        let home = tree(&["notes/todo.md"]);
        let elsewhere = tree(&[]);

        let roots = Roots::new(elsewhere.path(), Some(home.path()));
        let search = PathSearch::new(&roots, "~/notes/to");

        assert_eq!(search.run(&Cancel::new()), ["~/notes/todo.md"]);
    }

    #[test]
    fn a_cancelled_search_finds_nothing() {
        let root = tree(&["a.rs"]);
        let cancel = Cancel::new();
        cancel.cancel();

        let search = PathSearch::new(&Roots::new(root.path(), None), "a");

        assert_eq!(search.run(&cancel), Vec::<String>::new());
    }

    #[test]
    fn at_most_a_screenful_is_returned() {
        let names: Vec<String> = (0..100).map(|n| format!("file{n:03}.rs")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let root = tree(&names);

        let results = found(root.path(), "file");

        assert_eq!(results.len(), RESULTS);
        assert_eq!(results[0], "file000.rs");
    }
}
