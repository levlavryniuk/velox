//! The models each provider last listed, kept on disk so that the next launch need not wait for
//! the network to know them.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use velox_protocol::Model;

/// One file per provider, `<provider>.json`, in the `models` directory of the cache.
#[derive(Debug, Clone, Default)]
pub(crate) struct ModelCache {
    dir: Option<PathBuf>,
}

impl ModelCache {
    /// The cache inside `cache_dir`; without one, nothing is kept.
    pub(crate) fn in_dir(cache_dir: Option<&Path>) -> Self {
        Self {
            dir: cache_dir.map(|dir| dir.join("models")),
        }
    }

    /// What `provider` listed last. Empty when it never did, or when the file is unreadable: a
    /// cache that cannot be trusted is a cache that is cold.
    pub(crate) fn read(&self, provider: &str) -> Vec<Model> {
        self.file(provider)
            .and_then(|file| fs::read(file).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Keeps `models` as what `provider` lists. A cache that cannot be written stays cold, which
    /// costs the next launch a wait and nothing else, so the failure is dropped.
    pub(crate) fn write(&self, provider: &str, models: &[Model]) {
        if let Some(file) = self.file(provider) {
            Self::replace(&file, models).ok();
        }
    }

    /// Writes beside the file and renames over it, so that a launch reading while another writes
    /// sees one list or the other, never half of one.
    fn replace(file: &Path, models: &[Model]) -> io::Result<()> {
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        let staged = file.with_extension(format!("json.{}", std::process::id()));
        fs::write(&staged, serde_json::to_vec(models)?)?;
        fs::rename(&staged, file)
    }

    fn file(&self, provider: &str) -> Option<PathBuf> {
        let name: String = provider
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        Some(self.dir.as_ref()?.join(format!("{name}.json")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cache() -> (tempfile::TempDir, ModelCache) {
        let dir = tempfile::tempdir().unwrap();
        let cache = ModelCache::in_dir(Some(dir.path()));
        (dir, cache)
    }

    #[test]
    fn a_provider_that_never_listed_has_nothing_cached() {
        let (_dir, cache) = cache();

        assert_eq!(cache.read("openrouter").len(), 0);
    }

    #[test]
    fn a_file_that_is_not_a_model_list_is_a_cold_cache() {
        let (dir, cache) = cache();
        std::fs::create_dir_all(dir.path().join("models")).unwrap();
        std::fs::write(dir.path().join("models/broken.json"), "{not json").unwrap();

        assert_eq!(cache.read("broken").len(), 0);
    }

    #[test]
    fn without_a_directory_nothing_is_kept() {
        let cache = ModelCache::in_dir(None);

        cache.write("fake", &[]);

        assert_eq!(cache.read("fake").len(), 0);
    }

    #[test]
    fn a_provider_id_cannot_name_a_file_outside_the_cache() {
        let (dir, cache) = cache();

        cache.write("../../escape", &[]);

        let file = cache.file("../../escape").unwrap();
        assert_eq!(file.parent().unwrap(), dir.path().join("models"));
        assert!(file.exists());
    }
}
