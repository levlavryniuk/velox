//! The directory third-party plugins are installed in: one root per plugin, which the plugin's
//! `cargo install` owns, and the scratch space a plugin is built in before it is trusted.

use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::ask::Stop;

/// Where a plugin is built before it has been checked. Its name is no valid plugin id.
const STAGING: &str = ".staging";
/// Where the plugin that an update replaces waits until the new one is in place.
const REPLACED: &str = ".replaced";
/// The file a running install holds a lock on. Its name is no valid plugin id either.
const LOCK: &str = ".lock";
/// The file in which cargo records what an install root holds.
const CARGO_RECORD: &str = ".crates2.json";

/// The directory plugins are installed in, `<data dir>/plugins`.
pub(crate) struct Installs {
    dir: PathBuf,
}

impl Installs {
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// The install root of the plugin `id`. The id becomes a directory name, so one that could
    /// point elsewhere is refused.
    pub(super) fn root_of(&self, id: &str) -> Result<PathBuf, Stop> {
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
        if id.is_empty() || id.starts_with('.') || !id.chars().all(plain) {
            return Err(Stop::failed(format!(
                "`{id}` cannot be a plugin id: use letters, digits, `-`, `_` and `.`, and do \
                 not start with a dot"
            )));
        }
        Ok(self.dir.join(id))
    }

    /// An empty directory to install a plugin into, which is deleted unless the plugin is
    /// [kept](Rollback::commit). Only one install at a time can hold it, as they share the
    /// directory they build in.
    pub(super) fn staging(&self) -> Result<Rollback, Stop> {
        let lock = self.lock()?;
        Rollback::fresh(self.dir.join(STAGING), lock)
    }

    /// The lock on the install directory, which the operating system releases when the file is
    /// closed or the process dies.
    fn lock(&self) -> Result<File, Stop> {
        let path = self.dir.join(LOCK);
        let io_error = |error: io::Error| Stop::failed(format!("{}: {error}", path.display()));
        fs::create_dir_all(&self.dir).map_err(io_error)?;
        let file = File::create(&path).map_err(io_error)?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(TryLockError::WouldBlock) => Err(Stop::failed(
                "another `vx plugin add` or `vx plugin update` is installing a plugin: wait for \
                 it to finish",
            )),
            Err(TryLockError::Error(error)) => Err(io_error(error)),
        }
    }

    /// Puts the plugin built in `staging` in the place of the installed plugin `id`, which is
    /// kept until the new one is in place and put back if it cannot be.
    pub(super) fn replace(&self, id: &str, mut staging: Rollback) -> Result<(), Stop> {
        let root = self.root_of(id)?;
        let aside = self.dir.join(REPLACED);
        let io_error = |error: io::Error| Stop::failed(format!("{}: {error}", root.display()));
        remove_tree(&aside).map_err(io_error)?;
        let had_one = root.exists();
        if had_one {
            fs::rename(&root, &aside).map_err(io_error)?;
        }
        if let Err(error) = staging.move_to(&root) {
            if had_one {
                // The old plugin is still the one that works.
                fs::rename(&aside, &root).ok();
            }
            return Err(error);
        }
        staging.commit();
        // The old build is no use to anyone; a failure to delete it only wastes space.
        remove_tree(&aside).ok();
        Ok(())
    }

    /// The version cargo recorded when it installed the plugin `id`, if it did. A root holds
    /// one crate; `crate_name` picks it if it does not.
    pub(crate) fn version_of(&self, id: &str, crate_name: Option<&str>) -> Option<String> {
        let record = fs::read_to_string(self.dir.join(id).join(CARGO_RECORD)).ok()?;
        installed_version(&record, crate_name)
    }
}

/// A directory that is removed when this is dropped, unless it was [committed](Self::commit):
/// whatever fails between making it and committing leaves nothing behind.
pub(super) struct Rollback {
    path: PathBuf,
    committed: bool,
    /// Keeps other installs out until the directory is committed or removed.
    _lock: File,
}

impl Rollback {
    /// An empty directory at `path`, replacing what a failed run left there.
    fn fresh(path: PathBuf, lock: File) -> Result<Self, Stop> {
        let made = remove_tree(&path).and_then(|()| fs::create_dir_all(&path));
        made.map_err(|error| Stop::failed(format!("{}: {error}", path.display())))?;
        Ok(Self {
            path,
            committed: false,
            _lock: lock,
        })
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// Where the executable `bin` is, once cargo has installed it into the directory.
    pub(super) fn program(&self, bin: &str) -> PathBuf {
        self.path.join("bin").join(bin)
    }

    /// Moves the directory to `to`, which must not exist, and rolls back there from now on.
    pub(super) fn move_to(&mut self, to: &Path) -> Result<(), Stop> {
        fs::rename(&self.path, to).map_err(|error| {
            Stop::failed(format!(
                "could not move {} to {}: {error}",
                self.path.display(),
                to.display()
            ))
        })?;
        to.clone_into(&mut self.path);
        Ok(())
    }

    /// Keeps the directory.
    pub(super) fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for Rollback {
    fn drop(&mut self) {
        if !self.committed {
            // Nothing can be done about a directory that will not go, and the error that made
            // the rollback is the one to report.
            remove_tree(&self.path).ok();
        }
    }
}

/// Deletes the directory at `path`, which is fine if it is not there.
pub(super) fn remove_tree(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

/// The executables an install root holds, by name.
pub(super) fn executables(root: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(root.join("bin")) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The executable that is the plugin among those `cargo install` put in the root: the one asked
/// for with `--bin`, else the one named like the crate, else the only one.
pub(super) fn choose_bin(
    installed: &[String],
    asked_for: Option<&str>,
    crate_name: Option<&str>,
) -> Result<String, Stop> {
    let named = asked_for.or(crate_name);
    if let Some(found) = installed.iter().find(|name| Some(name.as_str()) == named) {
        return Ok(found.clone());
    }
    match (installed, asked_for) {
        ([only], None) => Ok(only.clone()),
        ([], _) => Err(Stop::failed("cargo installed no executable")),
        (_, Some(missing)) => Err(Stop::failed(format!(
            "cargo installed no executable called `{missing}`, only {}",
            installed.join(", ")
        ))),
        (_, None) => Err(Stop::failed(format!(
            "cargo installed several executables ({}): choose the plugin with `--bin`",
            installed.join(", ")
        ))),
    }
}

/// The version in cargo's record of an install root: its `installs` are keyed
/// `<crate> <version> (<source>)`.
fn installed_version(record: &str, crate_name: Option<&str>) -> Option<String> {
    let record: Value = serde_json::from_str(record).ok()?;
    let installs: Vec<(&str, &str)> = record
        .get("installs")?
        .as_object()?
        .keys()
        .filter_map(|key| {
            let mut words = key.split_whitespace();
            Some((words.next()?, words.next()?))
        })
        .collect();
    installs
        .iter()
        .find(|(name, _)| Some(*name) == crate_name)
        .or_else(|| installs.first())
        .map(|(_, version)| (*version).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn the_plugin_is_the_executable_asked_for_or_the_one_named_like_the_crate_or_the_only_one() {
        let pick = |installed: &[&str], bin, krate| choose_bin(&names(installed), bin, krate);

        assert_eq!(pick(&["a", "b"], Some("b"), Some("a")).unwrap(), "b");
        assert_eq!(pick(&["a", "b"], None, Some("b")).unwrap(), "b");
        assert_eq!(pick(&["lint"], None, None).unwrap(), "lint");
        assert_eq!(pick(&["lint"], None, Some("velox-lint")).unwrap(), "lint");
    }

    #[test]
    fn an_executable_that_cannot_be_told_from_the_others_must_be_chosen() {
        let pick =
            |installed: &[&str], bin, krate| choose_bin(&names(installed), bin, krate).unwrap_err();

        let several = pick(&["a", "b"], None, Some("c"));
        assert!(
            matches!(&several, Stop::Failed(m) if m.contains("--bin")),
            "{several:?}"
        );
        let missing = pick(&["a"], Some("z"), None);
        assert!(
            matches!(&missing, Stop::Failed(m) if m.contains("`z`")),
            "{missing:?}"
        );
        assert!(matches!(pick(&[], None, None), Stop::Failed(_)));
    }

    #[test]
    fn the_version_is_read_from_the_record_cargo_leaves_in_the_root() {
        let record = r#"{"v1": {}, "installs": {
            "velox-lint 0.2.1 (registry+https://github.com/rust-lang/crates.io-index)": {},
            "other 1.0.0 (git+https://example.com/other#abc)": {}
        }}"#;

        assert_eq!(
            installed_version(record, Some("other")).as_deref(),
            Some("1.0.0")
        );
        assert_eq!(
            installed_version(record, Some("velox-lint")).as_deref(),
            Some("0.2.1")
        );
        let single = r#"{"installs": {"lint 3.0.0 (git+https://example.com/lint#abc)": {}}}"#;
        assert_eq!(installed_version(single, None).as_deref(), Some("3.0.0"));
        assert_eq!(installed_version("{}", None), None);
        assert_eq!(installed_version("not json", None), None);
    }

    #[test]
    fn an_id_that_could_point_elsewhere_is_not_a_plugin_id() {
        let installs = Installs::new(PathBuf::from("/data/plugins"));

        for id in ["", ".staging", "..", "a/b", "a b", "../x"] {
            assert!(installs.root_of(id).is_err(), "{id:?}");
        }
        assert_eq!(
            installs.root_of("my-lint_2.0").unwrap(),
            Path::new("/data/plugins/my-lint_2.0")
        );
    }

    #[test]
    fn a_staging_directory_that_is_not_committed_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let installs = Installs::new(dir.path().to_owned());

        let staging = installs.staging().unwrap();
        let path = staging.path().to_owned();
        assert!(path.exists());
        drop(staging);
        assert!(!path.exists());

        let kept = installs.staging().unwrap();
        kept.commit();
        assert!(path.exists());
    }

    #[test]
    fn a_second_install_is_refused_while_the_first_holds_the_staging_directory() {
        let dir = tempfile::tempdir().unwrap();
        let installs = Installs::new(dir.path().to_owned());

        let first = installs.staging().unwrap();
        fs::write(first.path().join("built"), "").unwrap();
        let refused = installs.staging().err().unwrap();
        assert!(
            matches!(&refused, Stop::Failed(m) if m.contains("another")),
            "{refused:?}"
        );
        assert!(
            first.path().join("built").exists(),
            "the first install's build is untouched"
        );

        drop(first);
        installs.staging().unwrap();
    }
}
