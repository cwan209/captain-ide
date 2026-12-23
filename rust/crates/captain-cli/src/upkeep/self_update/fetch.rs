//! Downloads for `capi upgrade`.

use std::io::Read;
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::time::Duration;

/// How long a server may take to accept, then to begin its answer, and then between two pieces of it.
const ANSWER: Duration = Duration::from_secs(30);

const LIMIT: u64 = 512 * 1024 * 1024;

/// Network access self-update needs; tests stand in for it.
pub trait Fetch {
    fn get(&self, url: &str) -> Result<Vec<u8>, String>;
}

/// Trusts what the system trusts, as curl does: a company network that inspects HTTPS answers with
/// certificates of its own root, which only the system's store knows. What gets installed is still
/// decided by the package signature.
#[derive(Debug)]
pub struct Https;

impl Fetch for Https {
    fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        let tls = ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        // A proxy or firewall that swallows the request must not hold the upgrade for good.
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_connect(Some(ANSWER))
            .timeout_recv_response(Some(ANSWER))
            .build()
            .into();
        let res = agent
            .get(url)
            .header("accept", "application/vnd.github+json")
            .header("user-agent", "captain-self-update")
            .call()
            .map_err(|e| format!("{url}: {e}"))?;
        let body = res.into_body().into_with_config().limit(LIMIT).reader();
        read_all(body, ANSWER).map_err(|e| format!("{url}: {e}"))
    }
}

/// The whole body, however long it takes, as long as something keeps coming: a slow line may need
/// minutes, but a connection that died half way (Wi-Fi gone, the laptop slept) sends no word of it.
fn read_all(mut body: impl Read + Send + 'static, silence: Duration) -> Result<Vec<u8>, String> {
    let (tx, rx) = sync_channel(4);
    // Left behind when it hangs: the command ends right after.
    std::thread::spawn(move || {
        loop {
            let mut piece = vec![0; 64 * 1024];
            let read = body.read(&mut piece).map(|n| {
                piece.truncate(n);
                piece
            });
            let last = read.as_ref().map_or(true, Vec::is_empty);
            if tx.send(read).is_err() || last {
                return;
            }
        }
    });
    let mut all = Vec::new();
    loop {
        match rx.recv_timeout(silence) {
            Ok(Ok(piece)) if piece.is_empty() => return Ok(all),
            Ok(Ok(piece)) => all.extend(piece),
            Ok(Err(e)) => return Err(e.to_string()),
            Err(RecvTimeoutError::Timeout) => {
                return Err(format!(
                    "the download stopped after {} KB: nothing came for {} s",
                    all.len() / 1024,
                    silence.as_secs()
                ));
            }
            Err(RecvTimeoutError::Disconnected) => return Err("the download broke off".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives a piece per turn after a pause; `None` hangs.
    struct Line(Vec<Option<&'static [u8]>>);

    impl Read for Line {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.0.is_empty() {
                return Ok(0);
            }
            let Some(piece) = self.0.remove(0) else {
                std::thread::sleep(Duration::from_secs(60));
                return Ok(0);
            };
            std::thread::sleep(Duration::from_millis(100));
            buf[..piece.len()].copy_from_slice(piece);
            Ok(piece.len())
        }
    }

    #[test]
    fn a_slow_line_is_waited_for_and_a_dead_one_is_not() {
        let silence = Duration::from_millis(400);
        // Longer in all than one silence may be.
        let slow = Line(vec![Some(b"ab"); 6]);
        assert_eq!(read_all(slow, silence).unwrap(), b"abababababab");
        let dead = Line(vec![Some(b"ab"), None]);
        let e = read_all(dead, silence).unwrap_err();
        assert!(e.contains("the download stopped"), "{e}");
    }
}
