//! The credential store: one file in the data directory, owned by the Core.
//!
//! Plugins never touch it. The Core reads a provider's credential, renews it when it is about to
//! expire or the provider rejected it, and passes it into every `models` and `stream` call.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions, TryLockError};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use velox_plugin::Plugin;
use velox_protocol::{Credential, ProviderError, ProviderErrorKind};

use crate::load::ProviderHandle;
use crate::replace::{FileMode, replace_file};

/// Owner-only: a credential is as good as a password.
const FILE_MODE: u32 = 0o600;
/// A credential expiring within this long is renewed before it is used.
const RENEW_MARGIN: Duration = Duration::from_mins(1);
/// How long a renewal gets to finish, counting the wait for another process's renewal.
const RENEW_TIMEOUT: Duration = Duration::from_secs(30);
/// How often a process looks whether another one has let go of the store's lock.
const LOCK_POLL: Duration = Duration::from_millis(50);

/// Why a credential could not be read, written or renewed.
#[derive(Debug, thiserror::Error)]
pub enum CredentialError {
    /// The provider needs a credential and none is stored.
    #[error("no credential for {provider}: run `vx login {provider}`, or /login in the TUI")]
    Missing {
        /// The provider id.
        provider: String,
    },
    /// The store could not be read or written.
    #[error("{}: {source}", .path.display())]
    Io {
        /// The store or its lock file.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// The store is not a JSON object of credentials.
    #[error("{}: not a credential store: {message}", .path.display())]
    Corrupt {
        /// The store.
        path: PathBuf,
        /// What is wrong.
        message: String,
    },
    /// The provider could not renew its credential.
    #[error("could not renew the credential for {provider}: {source}")]
    Renew {
        /// The provider id.
        provider: String,
        /// What the provider said.
        source: ProviderError,
    },
}

impl CredentialError {
    fn io(path: &Path) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.to_owned();
        move |source| Self::Io { path, source }
    }
}

/// The credentials file: a JSON object of credentials by provider id, mode 0600.
#[derive(Debug, Clone)]
pub struct CredentialStore {
    path: PathBuf,
}

impl CredentialStore {
    /// A store kept in the file at `path`, which is created on the first write.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The credential stored for `provider`.
    ///
    /// # Errors
    ///
    /// Returns [`CredentialError`] when the file cannot be read or is not a credential store.
    pub fn get(&self, provider: &str) -> Result<Option<Credential>, CredentialError> {
        Ok(self.read_all()?.remove(provider))
    }

    /// Stores `credential` for `provider`, replacing the one it had. The file is replaced
    /// atomically and is readable by its owner only.
    ///
    /// Waits for the store's lock, which another velox process may hold while it renews a
    /// credential, so that neither change is lost.
    ///
    /// # Errors
    ///
    /// Returns [`CredentialError`] when the file cannot be read or written.
    pub async fn put(&self, provider: &str, credential: Credential) -> Result<(), CredentialError> {
        let lock = self.lock().await?;
        self.put_locked(&lock, provider, credential)
    }

    /// Forgets the credential stored for `provider`; a provider with none is left as it is.
    /// Waits for the store's lock, as [`put`](Self::put) does.
    ///
    /// # Errors
    ///
    /// Returns [`CredentialError`] when the file cannot be read or written.
    pub async fn remove(&self, provider: &str) -> Result<(), CredentialError> {
        let lock = self.lock().await?;
        let mut all = self.read_all()?;
        if all.remove(provider).is_some() {
            self.write_all(&lock, &all)?;
        }
        Ok(())
    }

    fn put_locked(
        &self,
        lock: &StoreLock,
        provider: &str,
        credential: Credential,
    ) -> Result<(), CredentialError> {
        let mut all = self.read_all()?;
        all.insert(provider.to_owned(), credential);
        self.write_all(lock, &all)
    }

    fn read_all(&self) -> Result<BTreeMap<String, Credential>, CredentialError> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(BTreeMap::new());
            }
            Err(error) => return Err(CredentialError::io(&self.path)(error)),
        };
        serde_json::from_slice(&bytes).map_err(|error| self.corrupt(&error))
    }

    fn corrupt(&self, error: &serde_json::Error) -> CredentialError {
        CredentialError::Corrupt {
            path: self.path.clone(),
            message: error.to_string(),
        }
    }

    /// Replaces the store with `all`. Only under the lock, which `_lock` proves is held.
    fn write_all(
        &self,
        _lock: &StoreLock,
        all: &BTreeMap<String, Credential>,
    ) -> Result<(), CredentialError> {
        let json = serde_json::to_vec_pretty(all).map_err(|error| self.corrupt(&error))?;
        replace_file(&self.path, &json, FileMode::Exactly(FILE_MODE))
            .map_err(CredentialError::io(&self.path))
    }

    /// Takes the lock that serialises every change of the store across velox processes, waiting
    /// for whoever holds it.
    ///
    /// The lock belongs to the open file, not the process: taking it again in a process that
    /// holds it waits forever, so a change made while holding it goes through the
    /// [`StoreLock`] it already has.
    async fn lock(&self) -> Result<StoreLock, CredentialError> {
        let path = self.path.with_extension("lock");
        ensure_parent_dir(&path)?;
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(FILE_MODE)
            .open(&path)
            .map_err(CredentialError::io(&path))?;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(StoreLock { _file: file }),
                Err(TryLockError::WouldBlock) => tokio::time::sleep(LOCK_POLL).await,
                Err(TryLockError::Error(error)) => return Err(CredentialError::io(&path)(error)),
            }
        }
    }
}

/// The store's lock, held until it is dropped.
struct StoreLock {
    _file: File,
}

fn ensure_parent_dir(path: &Path) -> Result<(), CredentialError> {
    match path.parent() {
        Some(parent) => std::fs::create_dir_all(parent).map_err(CredentialError::io(parent)),
        None => Ok(()),
    }
}

/// Whether `credential` expires within [`RENEW_MARGIN`] (or already has).
fn is_stale(credential: &Credential) -> bool {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    credential
        .expires_at
        .is_some_and(|at| Duration::from_secs(at) <= now + RENEW_MARGIN)
}

/// Hands out fresh credentials: reads the store and renews through the provider.
pub(crate) struct Credentials {
    store: CredentialStore,
}

impl Credentials {
    pub(crate) fn new(store: CredentialStore) -> Self {
        Self { store }
    }

    /// The credential to call `provider` with, renewed first if it is about to expire. `None`
    /// when nothing is stored.
    pub(crate) async fn current(
        &self,
        provider: &ProviderHandle,
    ) -> Result<Option<Credential>, CredentialError> {
        match self.store.get(provider.id())? {
            Some(stored) if is_stale(&stored) => self.renew(provider, stored).await.map(Some),
            stored => Ok(stored),
        }
    }

    /// Whether a credential is stored for `provider`.
    pub(crate) fn is_stored(&self, provider: &ProviderHandle) -> Result<bool, CredentialError> {
        Ok(self.store.get(provider.id())?.is_some())
    }

    /// Stores `credential` as the one for `provider`.
    pub(crate) async fn store(
        &self,
        provider: &ProviderHandle,
        credential: Credential,
    ) -> Result<(), CredentialError> {
        self.store.put(provider.id(), credential).await
    }

    /// Forgets the credential of `provider`.
    pub(crate) async fn forget(&self, provider: &ProviderHandle) -> Result<(), CredentialError> {
        self.store.remove(provider.id()).await
    }

    /// Like [`current`](Self::current), but a provider that needs a credential and has none is
    /// an error.
    pub(crate) async fn required(
        &self,
        provider: &ProviderHandle,
    ) -> Result<Option<Credential>, CredentialError> {
        match self.current(provider).await? {
            None if provider.declaration.needs_credential() => Err(CredentialError::Missing {
                provider: provider.id().to_owned(),
            }),
            credential => Ok(credential),
        }
    }

    /// Replaces `stale`, a credential that is about to expire or was rejected, with a renewed
    /// one. Under the store's lock: if another velox process renewed it while this one waited,
    /// that one is used, so rotating refresh tokens are spent once.
    ///
    /// The renewal runs on a task of its own, so dropping this call (an aborted run stops
    /// waiting) does not stop it: a provider that already spent the old refresh token must get
    /// the new credential stored. A renewal that takes longer than [`RENEW_TIMEOUT`] is given up
    /// on, which leaves the stored credential as it was for the next request to renew again.
    pub(crate) async fn renew(
        &self,
        provider: &ProviderHandle,
        stale: Credential,
    ) -> Result<Credential, CredentialError> {
        let renewal = Renewal {
            store: self.store.clone(),
            plugin: Arc::clone(&provider.plugin),
            provider: provider.id().to_owned(),
        };
        tokio::spawn(renewal.run(stale))
            .await
            .unwrap_or_else(|crashed| {
                let source = ProviderError::new(ProviderErrorKind::Other, crashed.to_string());
                Err(renew_failure(provider.id().to_owned(), source))
            })
    }
}

fn renew_failure(provider: String, source: ProviderError) -> CredentialError {
    CredentialError::Renew { provider, source }
}

/// One renewal of a provider's credential, owning all it needs to outlive the request it is for.
struct Renewal {
    store: CredentialStore,
    plugin: Arc<dyn Plugin>,
    provider: String,
}

impl Renewal {
    async fn run(self, stale: Credential) -> Result<Credential, CredentialError> {
        let renewing = self.renew_exclusively(stale);
        tokio::time::timeout(RENEW_TIMEOUT, renewing)
            .await
            .unwrap_or_else(|_| Err(self.timed_out()))
    }

    fn timed_out(&self) -> CredentialError {
        let limit = humantime::format_duration(RENEW_TIMEOUT);
        let source = ProviderError::new(
            ProviderErrorKind::Network,
            format!("no answer within {limit}"),
        );
        renew_failure(self.provider.clone(), source)
    }

    async fn renew_exclusively(&self, stale: Credential) -> Result<Credential, CredentialError> {
        let lock = self.store.lock().await?;
        if let Some(stored) = self
            .store
            .get(&self.provider)?
            .filter(|stored| *stored != stale)
        {
            return Ok(stored);
        }
        let renewed = self
            .plugin
            .refresh(&self.provider, stale)
            .await
            .map_err(|source| renew_failure(self.provider.clone(), source))?;
        self.store
            .put_locked(&lock, &self.provider, renewed.clone())?;
        Ok(renewed)
    }
}
