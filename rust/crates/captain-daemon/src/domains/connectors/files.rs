//! The two files a connector lives in: `connectors.json` and its secret.

use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use captain_protocol::{CaptainError, ErrorCode};

use super::{ConnectorSecret, Connectors, File, Stored, lock, random_b64url};

pub(super) fn io_err(path: &Path, e: &std::io::Error) -> CaptainError {
    CaptainError::new(ErrorCode::Internal, format!("{}: {e}", path.display()))
}

/// Writes `path` whole or not at all. Login, sign-in and refresh write the same files from
/// concurrent handlers: each gets its own temp file (`create_new`, never someone else's half-written
/// one), and the rename that publishes it comes after the bytes are on disk.
pub(super) fn atomic_write(path: &Path, content: &[u8]) -> Result<(), CaptainError> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", random_b64url(12)));
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(content)?;
        f.sync_all()
    };
    if let Err(e) = write() {
        let _ = std::fs::remove_file(&tmp);
        return Err(io_err(&tmp, &e));
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io_err(path, &e)
    })
}

impl Connectors {
    pub(super) fn file(&self) -> PathBuf {
        self.home.join("connectors.json")
    }

    pub(super) fn secrets_dir(&self) -> PathBuf {
        self.home.join("secrets").join("connectors")
    }

    pub(super) fn secret_file(&self, name: &str) -> PathBuf {
        self.secrets_dir().join(format!("{name}.json"))
    }

    /// Every entry, as written: for read-modify-write, so a bad entry is kept, not lost.
    pub(super) fn read_raw(&self) -> Vec<Stored> {
        std::fs::read(self.file())
            .ok()
            .and_then(|b| serde_json::from_slice::<File>(&b).ok())
            .map(|f| f.connectors)
            .unwrap_or_default()
    }

    /// The entries that may be used; the others are left out (and logged).
    pub(super) fn read_all(&self) -> Vec<Stored> {
        self.read_raw()
            .into_iter()
            .filter(|c| match c.problem() {
                None => true,
                Some(problem) => {
                    tracing::warn!(
                        connector = c.name,
                        problem,
                        "connectors.json entry left out"
                    );
                    false
                }
            })
            .collect()
    }

    pub(super) fn write_all(&self, items: Vec<Stored>) -> Result<(), CaptainError> {
        let mut text = serde_json::to_string_pretty(&File { connectors: items })
            .map_err(|e| CaptainError::new(ErrorCode::Internal, e.to_string()))?;
        text.push('\n');
        atomic_write(&self.file(), text.as_bytes())
    }

    pub(super) fn manual_client_secret(&self, name: &str) -> Option<String> {
        let f = self.secrets_dir().join(format!("{name}.client-secret"));
        let v = std::fs::read_to_string(f).ok()?;
        let v = v.trim();
        (!v.is_empty()).then(|| v.to_owned())
    }

    pub(super) fn read_secret(&self, name: &str) -> Option<ConnectorSecret> {
        let b = std::fs::read(self.secret_file(name)).ok()?;
        serde_json::from_slice(&b).ok()
    }

    /// Writes the secret of a connector that still exists: one removed during its sign-in leaves
    /// no tokens behind.
    pub(super) fn save_secret(&self, name: &str, s: &ConnectorSecret) -> Result<(), CaptainError> {
        let _g = lock(&self.files);
        self.get(name)?;
        self.write_secret(name, s)
    }

    /// Writes `after` only over `before`. False: a new sign-in or a removal came in between, and
    /// what was made from `before` (another account's tokens, maybe) must not replace it.
    pub(super) fn replace_secret(
        &self,
        name: &str,
        before: &ConnectorSecret,
        after: &ConnectorSecret,
    ) -> Result<bool, CaptainError> {
        let _g = lock(&self.files);
        if self.read_secret(name).as_ref() != Some(before) {
            return Ok(false);
        }
        self.write_secret(name, after)?;
        Ok(true)
    }

    pub(super) fn write_secret(&self, name: &str, s: &ConnectorSecret) -> Result<(), CaptainError> {
        let dir = self.secrets_dir();
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(|e| io_err(&dir, &e))?;
        let mut text = serde_json::to_string(s)
            .map_err(|e| CaptainError::new(ErrorCode::Internal, e.to_string()))?;
        text.push('\n');
        atomic_write(&self.secret_file(name), text.as_bytes())
    }
}
