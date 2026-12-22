//! Sending the words of the reports, and only those, to an address the person set up themselves
//! (`problem-endpoint/README.md`). What goes out is each report's sentence, its kind of page and
//! the app's version. Pictures and task names never do. It runs only from the box that shows the
//! person exactly what will be sent.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::store::{Problem, write_private};
use crate::{t, tf};

/// Where to send, kept in `<captain home>/desktop-problem-endpoint.json`. The app is public, so it
/// ships with none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    pub url: String,
    pub token: String,
}

impl Endpoint {
    /// # Errors
    /// What is wrong with what the person typed.
    pub fn new(url: &str, token: &str) -> Result<Self, String> {
        let (url, token) = (url.trim(), token.trim());
        let bad = |s: &str| s.is_empty() || s.chars().any(|c| c.is_whitespace() || c.is_control());
        if bad(url) || !url.starts_with("https://") {
            return Err(t!(
                "网址要以 https:// 开头，中间没有空格",
                "The address must start with https:// and have no spaces"
            )
            .to_owned());
        }
        if bad(token) {
            return Err(t!(
                "口令不能为空，中间没有空格",
                "The token must not be empty or have spaces"
            )
            .to_owned());
        }
        Ok(Self {
            url: url.to_owned(),
            token: token.to_owned(),
        })
    }

    fn file(captain_home: &Path) -> PathBuf {
        captain_home.join("desktop-problem-endpoint.json")
    }

    #[must_use]
    pub fn load(captain_home: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(Self::file(captain_home)).ok()?;
        let e: Self = serde_json::from_str(&text).ok()?;
        Self::new(&e.url, &e.token).ok()
    }

    /// # Errors
    /// The disk said no.
    pub fn save(&self, captain_home: &Path) -> std::io::Result<()> {
        let text = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        write_private(&Self::file(captain_home), &text)
    }
}

/// One report as it goes out. The box shows these three fields, and nothing else is sent but the
/// token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Words {
    pub text: String,
    pub page: String,
    pub version: String,
}

/// The most reports the endpoint takes in one post.
pub const A_POST: usize = 50;

/// The reports with a sentence that has not gone out yet.
#[must_use]
pub fn unsent(list: &[Problem], version: &str) -> Vec<(Problem, Words)> {
    list.iter()
        .filter(|p| !p.sent && !p.text.is_empty())
        .map(|p| {
            let words = Words {
                text: p.text.clone(),
                page: p.page.clone(),
                version: version.to_owned(),
            };
            (p.clone(), words)
        })
        .collect()
}

/// Posts the words and waits for the answer.
///
/// # Errors
/// What to tell the person; the reports are still on disk either way.
pub fn post(to: &Endpoint, words: &[Words]) -> Result<(), String> {
    let body = json!({"token": to.token, "reports": words}).to_string();
    let out = curl(&config(&to.url, &body)).map_err(|e| blocked(&e.to_string()))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(blocked(why.trim()));
    }
    accepted(&out.stdout)
}

/// Address and body go in through stdin: arguments show in the process list, and the body holds
/// the token.
fn curl(config: &str) -> std::io::Result<std::process::Output> {
    let mut child = Command::new("/usr/bin/curl")
        // First, so the person's own ~/.curlrc changes nothing.
        .args(["-q", "--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(config.as_bytes())?;
    }
    child.wait_with_output()
}

/// Google answers a post with a redirect to the reply, so redirects are followed, on https only.
fn config(url: &str, body: &str) -> String {
    let quote = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    [
        "silent".to_owned(),
        "show-error".to_owned(),
        "location".to_owned(),
        "max-time = 30".to_owned(),
        "max-filesize = 1000000".to_owned(),
        "proto = \"=https\"".to_owned(),
        "proto-redir = \"=https\"".to_owned(),
        "header = \"Content-Type: application/json\"".to_owned(),
        format!("url = {}", quote(url)),
        format!("data-raw = {}", quote(body)),
    ]
    .join("\n")
}

fn accepted(reply: &[u8]) -> Result<(), String> {
    let Ok(reply) = serde_json::from_slice::<Value>(reply) else {
        // A company's "this site is blocked" page, or Google's sign-in page.
        return Err(blocked(t!(
            "回来的不是接口的答复",
            "the answer did not come from the endpoint"
        )));
    };
    if reply["ok"] == true {
        return Ok(());
    }
    Err(match reply["error"].as_str() {
        Some("token") => t!(
            "接口不认这个口令。报告还在本地，改好口令再发",
            "The endpoint refused the token. The reports are still here; fix the token and send again"
        )
        .to_owned(),
        Some("limit") => t!(
            "今天发得太多，接口不收了。报告还在本地，明天再发",
            "Too many reports today. They are still here; send them tomorrow"
        )
        .to_owned(),
        Some("reports") => t!(
            "接口不收：可能有一条太长（最多 5000 字）。报告还在本地",
            "The endpoint refused them: one may be too long (5000 characters at most). They are still here"
        )
        .to_owned(),
        other => blocked(other.unwrap_or("?")),
    })
}

fn blocked(why: &str) -> String {
    tf!(
        "没发出去（{}）。报告还在本地，可以打包后用 AirDrop",
        "Not sent ({}). The reports are still here; pack them and use AirDrop",
        why
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_sentence_the_page_and_the_version_go_out() {
        let p = Problem {
            id: "1".into(),
            text: "字太小".into(),
            page: "主页".into(),
            at: "2026-12-22 09:41".into(),
            about: "窗口 1280×820".into(),
            sent: false,
        };
        let gone = Problem {
            sent: true,
            ..p.clone()
        };
        let silent = Problem {
            text: String::new(),
            ..p.clone()
        };
        let out = unsent(&[gone, silent, p.clone()], "Captain v1");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, p);
        assert_eq!(
            serde_json::to_value(&out[0].1).unwrap(),
            json!({"text": "字太小", "page": "主页", "version": "Captain v1"})
        );
    }

    #[test]
    fn quotes_and_line_breaks_cannot_add_an_option() {
        let body = json!({"text": "a\"\nurl = \"https://evil\" \\"}).to_string();
        let c = config("https://x.example/exec", &body);
        assert_eq!(c.lines().filter(|l| l.starts_with("url")).count(), 1, "{c}");
        assert_eq!(c.lines().count(), 10);
    }

    #[test]
    fn a_blocked_page_or_a_refusal_is_not_taken_for_success() {
        assert!(accepted(br#"{"ok":true,"kept":1}"#).is_ok());
        for reply in [
            &b"<html>blocked</html>"[..],
            b"",
            b"{}",
            br#"{"ok":false,"error":"busy"}"#,
        ] {
            let said = accepted(reply).unwrap_err();
            assert!(said.contains("还在本地"), "{said}");
        }
        let said = accepted(br#"{"ok":false,"error":"token"}"#).unwrap_err();
        assert!(said.contains("口令"), "{said}");
    }

    #[test]
    fn the_address_is_https_and_kept_private() {
        use std::os::unix::fs::PermissionsExt as _;
        assert!(Endpoint::new("http://x", "t").is_err());
        assert!(Endpoint::new("https://x\nurl", "t").is_err());
        assert!(Endpoint::new("https://x", " ").is_err());
        let tmp = tempfile::tempdir().unwrap();
        let e = Endpoint::new(" https://x/exec ", " abc ").unwrap();
        e.save(tmp.path()).unwrap();
        assert_eq!(Endpoint::load(tmp.path()), Some(e));
        let mode = std::fs::metadata(Endpoint::file(tmp.path()))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
