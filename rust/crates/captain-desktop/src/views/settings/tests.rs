use std::path::Path;

use captain_protocol::Api;

use super::browser::{Open, open};
use super::*;

const ID: &str = "t_0123456789abcdef0123456789abcdef";

fn parsed(raw: &str) -> Settings {
    Settings::parse(Path::new("/h/.captain/config.json"), raw)
}

#[test]
fn missing_keys_show_the_defaults() {
    let s = Settings::load(Path::new("/nonexistent/config.json"));
    assert!(!s.exists);
    assert!(s.rows.iter().all(|r| r.default));
    assert_eq!(
        s.get("git.pullRequest").map(|r| r.value.as_str()),
        Some("draft")
    );
    // On by default (Luke 12/20: a real Chrome window).
    assert!(s.browser_headed());
    assert!(!parsed(r#"{"browser": {"headed": false}}"#).browser_headed());
}

#[test]
fn set_keys_show_plainly_and_secrets_never() {
    let s = parsed(
        r#"{"git": {"pullRequest": "ready"},
            "verify": {"commands": ["cargo test", "pnpm lint"]},
            "browser": {"headed": true, "maxRunning": 2},
            "replyStyle": {"forbid": [{"pattern": "x", "message": "y"}]},
            "mcp": {"servers": {"db": {"command": "pg", "env": {"PGPASSWORD": "hunter2"}}}},
            "connectorsBeta": {"token": "secret-value"}}"#,
    );
    let v = |k: &str| s.get(k).map(|r| (r.value.clone(), r.default));
    assert_eq!(v("git.pullRequest"), Some(("ready".into(), false)));
    assert_eq!(
        v("verify.commands"),
        Some(("cargo test ; pnpm lint".into(), false))
    );
    assert_eq!(v("browser.maxRunning"), Some(("2".into(), false)));
    assert_eq!(v("replyStyle"), Some(("自定义".into(), false)));
    assert_eq!(v("mcp.servers"), Some(("db".into(), false)));
    assert_eq!(s.other, ["connectorsBeta"]);
    assert!(s.browser_headed());
    let all = format!("{s:?}");
    assert!(
        !all.contains("hunter2") && !all.contains("secret-value"),
        "{all}"
    );
}

#[test]
fn a_broken_file_says_so() {
    assert!(
        parsed("{")
            .problem
            .is_some_and(|p| p.contains("不是合法 JSON"))
    );
    assert!(
        parsed("[1]")
            .problem
            .is_some_and(|p| p.contains("JSON 对象"))
    );
}

#[test]
fn ensure_file_writes_an_empty_object_once() {
    let dir = std::env::temp_dir().join(format!("captain-desktop-settings-{}", std::process::id()));
    let path = config_path(&dir.join("home"));
    assert!(ensure_file(&path).is_ok());
    assert_eq!(std::fs::read_to_string(&path).ok().as_deref(), Some("{}\n"));
    assert!(std::fs::write(&path, r#"{"git": {}}"#).is_ok());
    assert!(ensure_file(&path).is_ok());
    assert_eq!(
        std::fs::read_to_string(&path).ok().as_deref(),
        Some(r#"{"git": {}}"#)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn only_the_waiting_line_stays_up() {
    assert!(super::browser::is_pending(super::browser::opening()));
    assert!(!super::browser::is_pending(super::browser::opened()));
}

#[test]
fn browser_entry_opens_only_a_visible_chrome() {
    let Open::Headless(why) = open(&parsed(r#"{"browser": {"headed": false}}"#), ID, "") else {
        panic!("headless must not start an invisible Chrome");
    };
    assert!(why.contains("browser.headed"));
    let Open::Call(c) = open(&parsed(r#"{"browser": {"headed": true}}"#), ID, " ") else {
        panic!("expected a call");
    };
    assert_eq!(c.params["url"], "about:blank");
    assert!(
        Api::get()
            .and_then(|a| a.check_params(c.method, &c.params))
            .is_ok()
    );
}
