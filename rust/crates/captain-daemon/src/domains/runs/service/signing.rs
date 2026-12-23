//! Signed commits of a worker: `gpg` asks its agent, which holds the keys the sandbox closes.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use super::Runs;

/// It answers in milliseconds; a start must not wait for one that hangs.
const LIMIT: Duration = Duration::from_secs(5);

/// Whether the person has a gpg key to sign with.
fn has_keys(user_home: &Path) -> bool {
    std::fs::read_dir(user_home.join(".gnupg/private-keys-v1.d"))
        .is_ok_and(|mut keys| keys.next().is_some())
}

impl Runs {
    /// `gpg` starts its agent when none runs. Started by a sandboxed command it could not read the
    /// keys, and would stay as the agent of the person's own `gpg`, which then cannot sign either
    /// (Mac mini 12/23). Does nothing when one runs.
    pub(super) async fn start_gpg_agent(&self) {
        let Some(home) = self.opts.sandbox.as_ref().map(|s| s.user_home.clone()) else {
            return;
        };
        if !has_keys(Path::new(&home)) {
            return;
        }
        let path = self.opts.host_env.get("PATH").cloned().unwrap_or_default();
        let mut cmd = Command::new("gpgconf");
        cmd.args(["--launch", "gpg-agent"])
            .env_clear()
            .env("HOME", &home)
            .env("PATH", path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        match tokio::time::timeout(LIMIT, cmd.status()).await {
            Ok(Ok(s)) if s.success() => {}
            Ok(Ok(s)) => tracing::warn!(status = %s, "gpg-agent did not start"),
            // Keys without the program: nothing signs with them.
            Ok(Err(e)) => tracing::debug!(error = %e, "gpgconf cannot run"),
            Err(_) => tracing::warn!("gpg-agent did not start in time"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_key_directory_needs_no_agent() {
        let home = tempfile::tempdir().unwrap();
        assert!(!has_keys(home.path()));
        let keys = home.path().join(".gnupg/private-keys-v1.d");
        std::fs::create_dir_all(&keys).unwrap();
        assert!(!has_keys(home.path()));
        std::fs::write(keys.join("a.key"), "x").unwrap();
        assert!(has_keys(home.path()));
    }
}
