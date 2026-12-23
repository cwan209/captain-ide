//! The two files a connector lives in: `connectors.json` and its secret.

use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use captain_protocol::{CaptainError, ErrorCode};

use super::{ConnectorSecret, Connectors, File, Stored, lock};
use crate::files::write_private;

pub(super) fn io_err(path: &Path, e: &std::io::Error) -> CaptainError {
    CaptainError::new(ErrorCode::Internal, format!("{}: {e}", path.display()))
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

    /// Why the file there cannot be read, if so. Its connectors then look gone, and a file written
    /// from what was read would really lose them.
    pub(super) fn readable(&self) -> Result<(), CaptainError> {
        let why = match std::fs::read(self.file()) {
            Ok(b) if b.trim_ascii().is_empty() => return Ok(()),
            Ok(b) => match serde_json::from_slice::<File>(&b) {
                Ok(_) => return Ok(()),
                Err(e) => e.to_string(),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => e.to_string(),
        };
        Err(CaptainError::new(
            ErrorCode::Conflict,
            format!("{} cannot be read: {why}", self.file().display()),
        )
        .with_hint("correct the file, or move it away and add the connectors again"))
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
        self.readable()?;
        let mut text = serde_json::to_string_pretty(&File { connectors: items })
            .map_err(|e| CaptainError::new(ErrorCode::Internal, e.to_string()))?;
        text.push('\n');
        write_private(&self.file(), text.as_bytes()).map_err(|e| io_err(&self.file(), &e))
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
        write_private(&self.secret_file(name), text.as_bytes())
            .map_err(|e| io_err(&self.secret_file(name), &e))
    }
}
