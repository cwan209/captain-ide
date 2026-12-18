//! The thin client: puts the outer terminal in raw mode, relays bytes, and restores it on exit.

use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use crossterm::terminal;

use crate::control::LayoutSpec;
use crate::proto::{self, Hello, Resize};

const ENTER: &str = "\x1b[?1049h\x1b[?1002h\x1b[?1006h\x1b[?2004h\x1b[H\x1b[2J";
const LEAVE: &str = "\x1b[=0;1u\x1b[?2004l\x1b[?1006l\x1b[?1003l\x1b[?1002l\x1b[?1l\x1b>\x1b[0m\x1b[0 q\x1b[?25h\x1b[?1049l";

/// Restores the outer terminal even when the client errors out half way.
struct RawGuard;

impl Drop for RawGuard {
    fn drop(&mut self) {
        let mut out = io::stdout();
        let _ = out.write_all(LEAVE.as_bytes());
        let _ = out.flush();
        let _ = terminal::disable_raw_mode();
    }
}

fn parse_rgb(reply: &str, osc: &str) -> Option<(u8, u8, u8)> {
    // e.g. ESC ] 11 ; rgb:1e1e/1e1e/1e1e ESC \
    let start = reply.find(&format!("]{osc};rgb:"))? + osc.len() + 6;
    let body: String = reply[start..]
        .chars()
        .take_while(|c| c.is_ascii_hexdigit() || *c == '/')
        .collect();
    let mut parts = body.split('/');
    let mut chan = || -> Option<u8> {
        let p = parts.next()?;
        let v = u32::from_str_radix(p, 16).ok()?;
        // 1–4 hex digits; scale to 8 bits.
        let digits = u32::try_from(p.len())
            .ok()
            .filter(|d| (1..=4).contains(d))?;
        let max = (1u32 << (4 * digits)) - 1;
        u8::try_from(v * 255 / max.max(1)).ok()
    };
    Some((chan()?, chan()?, chan()?))
}

/// Asks the outer terminal for its colours so programs that query (and pick a light or dark theme)
/// get the real answer. DA1 is sent last: every terminal answers it, so we never wait for nothing.
type Rgb8 = Option<(u8, u8, u8)>;

/// Removes the terminal's answers to our queries, keeping anything the user typed meanwhile.
fn strip_replies(buf: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < buf.len() {
        let rest = &buf[i..];
        if rest.starts_with(b"\x1b]1") {
            let end = rest
                .windows(2)
                .position(|w| w == b"\x1b\\")
                .map(|p| p + 2)
                .or_else(|| rest.iter().position(|&b| b == 0x07).map(|p| p + 1));
            if let Some(n) = end {
                i += n;
                continue;
            }
        }
        if rest.starts_with(b"\x1b[?")
            && let Some(p) = rest.iter().position(|&b| b == b'c')
            && rest[3..p].iter().all(|b| b.is_ascii_digit() || *b == b';')
        {
            i += p + 1;
            continue;
        }
        out.push(buf[i]);
        i += 1;
    }
    out
}

#[allow(unsafe_code)]
fn query_colors() -> (Rgb8, Rgb8, Vec<u8>) {
    let mut out = io::stdout();
    let _ = out.write_all(b"\x1b]10;?\x1b\\\x1b]11;?\x1b\\\x1b[c");
    let _ = out.flush();
    let fd = io::stdin().as_raw_fd();
    let mut buf = Vec::new();
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: pfd is a valid pollfd for the duration of the call.
        let n = unsafe {
            libc::poll(
                &raw mut pfd,
                1,
                i32::try_from(left.as_millis()).unwrap_or(500),
            )
        };
        if n <= 0 {
            break;
        }
        let mut chunk = [0u8; 256];
        // SAFETY: chunk is a valid writable buffer of the given length.
        let r = unsafe { libc::read(fd, chunk.as_mut_ptr().cast(), chunk.len()) };
        if r <= 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..r.cast_unsigned()]);
        let s = String::from_utf8_lossy(&buf);
        if s.contains("\x1b[?") && s.ends_with('c') {
            break;
        }
    }
    let s = String::from_utf8_lossy(&buf);
    (
        parse_rgb(&s, "10"),
        parse_rgb(&s, "11"),
        strip_replies(&buf),
    )
}

/// Attaches to the server at `socket`. `argv` / `layout` only matter when the session is new.
pub fn attach(socket: &Path, argv: Vec<String>, layout: Option<LayoutSpec>) -> Result<String> {
    let stream = crate::server::connect(socket).context("connect")?;
    let writer = Arc::new(Mutex::new(stream.try_clone()?));
    let mut reader = stream;

    terminal::enable_raw_mode().context("raw mode")?;
    let guard = RawGuard;
    let (fg, bg, typed) = query_colors();
    {
        let mut out = io::stdout();
        out.write_all(ENTER.as_bytes())?;
        out.flush()?;
    }
    let (cols, rows) = terminal::size().unwrap_or((80, 24));
    let hello = Hello {
        cols,
        rows,
        fg,
        bg,
        argv,
        layout,
        cwd: std::env::current_dir()
            .ok()
            .map(|p| p.to_string_lossy().into_owned()),
    };
    {
        let mut w = writer.lock().map_err(|_| anyhow::anyhow!("lock"))?;
        proto::write_frame(&mut *w, proto::HELLO, &serde_json::to_vec(&hello)?)?;
        if !typed.is_empty() {
            proto::write_frame(&mut *w, proto::INPUT, &typed)?;
        }
    }

    let w_in = Arc::clone(&writer);
    thread::Builder::new().name("stdin".into()).spawn(move || {
        let mut stdin = io::stdin().lock();
        let mut buf = [0u8; 8192];
        loop {
            match stdin.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => {
                    let Ok(mut w) = w_in.lock() else { return };
                    if proto::write_frame(&mut *w, proto::INPUT, &buf[..n]).is_err() {
                        return;
                    }
                }
            }
        }
    })?;

    let w_sz = Arc::clone(&writer);
    let mut signals = signal_hook::iterator::Signals::new([signal_hook::consts::SIGWINCH])?;
    thread::Builder::new().name("winch".into()).spawn(move || {
        for _ in signals.forever() {
            let Ok((cols, rows)) = terminal::size() else {
                continue;
            };
            let Ok(payload) = serde_json::to_vec(&Resize { cols, rows }) else {
                continue;
            };
            let Ok(mut w) = w_sz.lock() else { return };
            if proto::write_frame(&mut *w, proto::RESIZE, &payload).is_err() {
                return;
            }
        }
    })?;

    let mut out = io::stdout().lock();
    let reason = loop {
        match proto::read_frame(&mut reader) {
            Ok((proto::OUTPUT, bytes)) => {
                out.write_all(&bytes)?;
                out.flush()?;
            }
            Ok((proto::EXIT, why)) => break String::from_utf8_lossy(&why).into_owned(),
            Ok(_) => {}
            Err(_) => break "server exited".to_string(),
        }
    };
    drop(out);
    drop(guard);
    Ok(reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_osc_colour_replies() {
        let r = "\x1b]10;rgb:ffff/8080/0000\x1b\\\x1b]11;rgb:1e/1e/1e\x07\x1b[?62;c";
        assert_eq!(parse_rgb(r, "10"), Some((255, 128, 0)));
        assert_eq!(parse_rgb(r, "11"), Some((30, 30, 30)));
        assert_eq!(parse_rgb("\x1b[?1;2c", "11"), None);
    }

    #[test]
    fn keeps_typed_bytes_around_replies() {
        let r = b"ab\x1b]11;rgb:1e/1e/1e\x07cd\x1b[?62;22cef";
        assert_eq!(strip_replies(r), b"abcdef".to_vec());
    }
}
