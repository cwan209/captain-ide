//! Deliver one frame to an agent's inbox socket: one JSON line, then close (M0 spike §2).

use std::path::Path;
use std::time::Duration;

use serde::Serialize;
use tokio::io::AsyncWriteExt as _;

pub async fn deliver_to_inbox<T: Serialize>(
    path: &Path,
    frame: &T,
    timeout: Duration,
) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(frame).map_err(std::io::Error::other)?;
    line.push(b'\n');
    let send = async {
        let mut sock = tokio::net::UnixStream::connect(path).await?;
        sock.write_all(&line).await?;
        sock.shutdown().await
    };
    tokio::time::timeout(timeout, send).await.map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            format!("inbox {}: timed out", path.display()),
        )
    })?
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt as _;

    #[tokio::test]
    async fn one_json_line() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("inbox.sock");
        let l = tokio::net::UnixListener::bind(&p).unwrap();
        let got = tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).await.unwrap();
            out
        });
        deliver_to_inbox(
            &p,
            &serde_json::json!({"t": "msg", "text": "hi"}),
            Duration::from_secs(2),
        )
        .await
        .unwrap();
        assert_eq!(got.await.unwrap(), "{\"t\":\"msg\",\"text\":\"hi\"}\n");
        assert!(
            deliver_to_inbox(&dir.path().join("none"), &1, Duration::from_secs(1))
                .await
                .is_err()
        );
    }
}
