//! OSC 7501 "program status": a program says whether it is working, blocked on the user, or done
//! (spec rev 0.4). Claude Code ≥ 2.1.295 sends it, but only after the terminal answered its probe
//! (`OSC 7501 ; ?`) before the device-attributes reply that follows it, within two seconds; a late
//! answer is ignored for the rest of the session.

use base64::Engine as _;
use serde::{Deserialize, Serialize};

/// What the terminal answers to `OSC 7501 ; ?`. It lists only what we read.
pub const PROBE_REPLY: &[u8] =
    b"\x1b]7501;?:states=idle,working,blocked,done,error:kinds=permission,question,auth\x1b\\";

/// The spec's bound on a whole report; longer ones are dropped.
pub const MAX_REPORT: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusState {
    Idle,
    Working,
    Blocked,
    Done,
    Error,
    /// Removes the addressed record (all records without an id); not a state of its own.
    Clear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusKind {
    Permission,
    Question,
    Auth,
}

/// One report. `id` addresses a sub-record (`a/b`); `None` is the program itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramStatus {
    pub state: StatusState,
    pub kind: Option<StatusKind>,
    pub id: Option<String>,
    pub app: Option<String>,
    pub progress: Option<u8>,
    pub title: Option<String>,
    pub msg: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Osc7501 {
    Probe,
    Report(ProgramStatus),
}

/// Reads an OSC body (between `ESC ]` and its terminator). `None` for other OSCs and for reports
/// the spec says to discard (no state, bad base64, control characters in text).
#[must_use]
pub fn parse(body: &[u8]) -> Option<Osc7501> {
    let rest = body.strip_prefix(b"7501;")?;
    if body.len() > MAX_REPORT {
        return None;
    }
    if rest == b"?" {
        return Some(Osc7501::Probe);
    }
    let text = std::str::from_utf8(rest).ok()?;
    let mut state = None;
    let mut st = ProgramStatus {
        state: StatusState::Idle,
        kind: None,
        id: None,
        app: None,
        progress: None,
        title: None,
        msg: None,
    };
    for pair in text.split(':') {
        // A malformed pair is skipped, a repeated key takes its last value.
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        match key {
            "state" => state = state_of(value),
            "kind" => st.kind = kind_of(value),
            "id" => st.id = plain(value, 128).map(str::to_owned),
            "app" => st.app = plain(value, 32).map(str::to_owned),
            "progress" => st.progress = value.parse::<u8>().ok().filter(|p| *p <= 100),
            "title" => st.title = Some(decoded(value, 192)?),
            "msg" => st.msg = Some(decoded(value, 2048)?),
            _ => {}
        }
    }
    st.state = state?;
    if st.state != StatusState::Blocked {
        st.kind = None;
    }
    Some(Osc7501::Report(st))
}

fn state_of(v: &str) -> Option<StatusState> {
    Some(match v {
        "idle" => StatusState::Idle,
        "working" => StatusState::Working,
        "blocked" => StatusState::Blocked,
        "done" => StatusState::Done,
        "error" => StatusState::Error,
        "clear" => StatusState::Clear,
        _ => return None,
    })
}

fn kind_of(v: &str) -> Option<StatusKind> {
    Some(match v {
        "permission" => StatusKind::Permission,
        "question" => StatusKind::Question,
        "auth" => StatusKind::Auth,
        _ => return None,
    })
}

fn plain(v: &str, max: usize) -> Option<&str> {
    (!v.is_empty() && v.len() <= max && !v.chars().any(char::is_control)).then_some(v)
}

/// Base64 UTF-8 text without control characters; anything else voids the whole report.
fn decoded(v: &str, max: usize) -> Option<String> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(v).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    (text.len() <= max && !text.chars().any(char::is_control)).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(body: &[u8]) -> ProgramStatus {
        match parse(body) {
            Some(Osc7501::Report(r)) => r,
            other => unreachable!("{other:?}"),
        }
    }

    #[test]
    fn reads_claude_codes_reports() {
        let r = report(b"7501;state=idle:app=claude-code");
        assert_eq!(r.state, StatusState::Idle);
        assert_eq!(r.app.as_deref(), Some("claude-code"));
        let r = report(b"7501;state=blocked:kind=permission:msg=UnVuIGxzPw==");
        assert_eq!(r.msg.as_deref(), Some("Run ls?"));
        // Claude Code 2.1.353 at its trust dialog.
        let r = report(
            b"7501;state=blocked:app=claude-code:kind=permission:msg=dHJ1c3QgdGhpcyBmb2xkZXI=",
        );
        assert_eq!(r.state, StatusState::Blocked);
        assert_eq!(r.kind, Some(StatusKind::Permission));
        assert_eq!(r.msg.as_deref(), Some("trust this folder"));
        assert_eq!(parse(b"7501;?"), Some(Osc7501::Probe));
    }

    #[test]
    fn skips_bad_pairs_and_keeps_the_last_value() {
        let r = report(b"7501;junk:state=working:progress=101:state=done:kind=question");
        assert_eq!(r.state, StatusState::Done);
        assert_eq!(r.progress, None);
        // kind only means something while blocked.
        assert_eq!(r.kind, None);
    }

    #[test]
    fn discards_what_the_spec_discards() {
        assert_eq!(parse(b"7501;app=x"), None, "no state");
        assert_eq!(parse(b"7501;state=asleep"), None);
        assert_eq!(parse(b"7501;state=idle:msg=!!!"), None, "bad base64");
        // "a\x1bb" in base64: an escape must never reach a screen through a message.
        assert_eq!(parse(b"7501;state=idle:title=YRti"), None);
        assert_eq!(parse(b"0;title"), None);
        let mut long = b"7501;state=idle:app=".to_vec();
        long.resize(MAX_REPORT + 1, b'a');
        assert_eq!(parse(&long), None);
    }

    #[test]
    fn a_screen_answers_the_probe_before_the_device_attributes_that_follow() {
        let mut s = crate::screen::Screen::new(80, 24, 0);
        // Claude Code 2.1.353 sends exactly this at start-up.
        let out = s.write(b"\x1b]11;?\x07\x1b[c\x1b[>0q\x1b[?u\x1b]7501;?\x07\x1b[c");
        let reply = String::from_utf8_lossy(&out.reply).into_owned();
        let probe = reply.find("]7501;?:").unwrap_or(usize::MAX);
        let last_da = reply.rfind("\x1b[?6").unwrap_or(0);
        let first_da = reply.find("\x1b[?6").unwrap_or(usize::MAX);
        assert!(first_da < probe && probe < last_da, "{reply:?}");
    }

    #[test]
    fn a_screen_hands_reports_back_split_or_whole() {
        let mut s = crate::screen::Screen::new(80, 24, 0);
        assert!(s.write(b"hi\x1b]7501;state=work").status.is_empty());
        let out = s.write(b"ing:app=claude-code\x1b\\x\x1b]7501;state=idle\x07");
        let states: Vec<_> = out.status.iter().map(|r| r.state).collect();
        assert_eq!(states, [StatusState::Working, StatusState::Idle]);
        assert!(out.reply.is_empty());
        assert_eq!(s.probe().lines[0], "hix");
    }
}
