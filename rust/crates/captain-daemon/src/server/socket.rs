//! The control socket: `<home>/captaind.sock`, mode 0600. The socket is also the single-instance
//! lock (TECH_DESIGN §7.1): bind; if the path is taken, probe it; a daemon answers → it wins;
//! nobody answers → remove the stale file and bind again.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::time::Duration;

use captain_protocol::frame::{FrameDecoder, encode_frame};
use captain_protocol::{CaptainError, ErrorCode, PROTOCOL_VERSION};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};

#[derive(Debug)]
pub enum Acquired {
    /// We own the socket; `inode` tells whether the file is still ours later.
    Bound {
        listener: UnixListener,
        inode: u64,
    },
    AnotherDaemon,
}

/// Is a daemon answering on `path`? Connect and hello; any reply means yes.
pub async fn probe_daemon(path: &Path, timeout: Duration) -> bool {
    tokio::time::timeout(timeout, async {
        let Ok(mut sock) = UnixStream::connect(path).await else {
            return false;
        };
        let Ok(hello) = encode_frame(&json!({
            "t": "hello",
            "protocol": PROTOCOL_VERSION,
            "buildHash": "probe",
            "client": { "kind": "cli", "version": "probe" },
            "mode": "control",
        })) else {
            return false;
        };
        if sock.write_all(&hello).await.is_err() {
            return false;
        }
        let mut dec = FrameDecoder::default();
        let mut buf = [0u8; 4096];
        loop {
            match sock.read(&mut buf).await {
                Ok(0) | Err(_) => return false,
                Ok(n) => {
                    dec.feed(buf.get(..n).unwrap_or_default());
                    // Garbage is still somebody answering.
                    if !matches!(dec.next_message(), Ok(None)) {
                        return true;
                    }
                }
            }
        }
    })
    .await
    .unwrap_or(false)
}

pub async fn acquire_socket(path: &Path) -> Result<Acquired, CaptainError> {
    // The system's own words are "path must be shorter than SUN_LEN".
    if let Err(e) = std::os::unix::net::SocketAddr::from_pathname(path)
        && e.kind() == std::io::ErrorKind::InvalidInput
    {
        return Err(CaptainError::new(
            ErrorCode::Usage,
            format!(
                "the path of Captain's folder is too long for the system: {} ({} bytes)",
                path.display(),
                path.as_os_str().len()
            ),
        )
        .with_hint("set CAPTAIN_HOME to a folder with a shorter path, such as ~/.captain"));
    }
    let io = |what: &str, e: &std::io::Error| {
        CaptainError::new(
            ErrorCode::Internal,
            format!("{what} {}: {e}", path.display()),
        )
    };
    for _ in 0..3 {
        match UnixListener::bind(path) {
            Ok(listener) => {
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
                    .map_err(|e| io("chmod", &e))?;
                let inode = std::fs::metadata(path).map_err(|e| io("stat", &e))?.ino();
                return Ok(Acquired::Bound { listener, inode });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                if probe_daemon(path, Duration::from_secs(1)).await {
                    return Ok(Acquired::AnotherDaemon);
                }
                let _ = std::fs::remove_file(path);
            }
            Err(e) => return Err(io("bind", &e)),
        }
    }
    Ok(Acquired::AnotherDaemon)
}

/// Is the socket file at `path` still the one we bound? Two daemons racing over a stale file can
/// both bind; the one whose file was replaced finds out here and leaves.
#[must_use]
pub fn still_owner(path: &Path, inode: u64) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.ino() == inode)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_path_too_long_for_a_socket_says_what_to_do() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("d".repeat(120)).join("captaind.sock");
        let Err(e) = acquire_socket(&path).await else {
            panic!("bound a path that is too long");
        };
        assert_eq!(e.code(), ErrorCode::Usage);
        assert!(e.to_string().contains("too long"), "{e}");
        assert!(
            e.body
                .hint
                .as_deref()
                .is_some_and(|h| h.contains("CAPTAIN_HOME"))
        );
    }
}
