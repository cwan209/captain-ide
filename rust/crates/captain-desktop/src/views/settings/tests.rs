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
    let lines: Vec<_> = s.lines.iter().map(|l| (l.text.as_str(), l.key)).collect();
    assert_eq!(
        lines,
        [
            ("{", None),
            ("  \"git\": {", None),
            ("    \"pullRequest\": \"ready\"", Some("git.pullRequest")),
            ("  },", None),
            ("  \"verify\": {", None),
            (
                "    \"commands\": [\"cargo test\", \"pnpm lint\"]",
                Some("verify.commands")
            ),
            ("  },", None),
            ("  \"browser\": {", None),
            ("    \"headed\": true,", Some("browser.headed")),
            ("    \"maxRunning\": 2", Some("browser.maxRunning")),
            ("  },", None),
            ("  \"replyStyle\": …,", Some("replyStyle")),
            ("  \"mcp\": {", None),
            ("    \"servers\": { \"db\": … }", Some("mcp.servers")),
            ("  },", None),
            ("  \"connectorsBeta\": …", None),
            ("}", None),
        ]
    );
    assert!(s.browser_headed());
    let all = format!("{s:?}");
    assert!(
        !all.contains("hunter2") && !all.contains("secret-value"),
        "{all}"
    );
}

#[test]
fn a_file_the_daemon_cannot_read_says_so_and_shows_what_agents_run_with() {
    for raw in ["{", "[1]", r#"{"agents":{"permissionMode":"yolo"}}"#] {
        let s = parsed(raw);
        let said = s.problem.unwrap_or_default();
        assert!(said.contains("acceptEdits、sandbox"), "{raw}: {said}");
        for (key, value) in [
            ("agents.permissionMode", "acceptEdits"),
            ("agents.workerLimits", "sandbox"),
        ] {
            let row = s.rows.iter().find(|r| r.key == key).unwrap();
            assert_eq!(row.value, value, "{raw}: {key}");
        }
    }
    assert!(parsed("{").lines.is_empty());
}

#[test]
fn a_typo_is_named_and_the_file_still_shows() {
    let s = parsed(r#"{"agnets":{}}"#);
    assert_eq!(
        s.problem.as_deref(),
        Some("没有 agnets 这个设置，可能拼错了")
    );
    assert!(!s.lines.is_empty());
}

#[test]
fn a_section_left_out_for_one_wrong_value_shows_its_defaults() {
    let raw = r#"{"browser":{"headed":"no","idleMinutes":5},"git":{"pullRequest":"ready"}}"#;
    let s = parsed(raw);
    let said = s.problem.clone().unwrap_or_default();
    assert!(said.contains("browser.headed 不能是"), "{said}");
    assert!(said.contains("browser 整段按默认值"), "{said}");
    for key in ["browser.headed", "browser.idleMinutes"] {
        assert!(s.get(key).unwrap().default, "{key}");
    }
    assert!(s.browser_headed(), "the daemon opens a window");
    assert!(!s.get("git.pullRequest").unwrap().default);
    // The file still shows what is written.
    assert!(s.lines.iter().any(|l| l.text.contains("\"no\"")));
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

#[test]
fn the_editor_row_says_what_applies() {
    let s = parsed(r#"{"editor":"zed"}"#);
    let env = captain_client::Env::from_pairs([
        ("CAPTAIN_EDITOR", "/x/cursor"),
        ("HOME", "/nonexistent"),
    ]);
    let r = s.with_editor_env(&env);
    let row = r.get("editor").unwrap();
    assert!(row.value.starts_with("/x/cursor"), "{}", row.value);
    assert!(row.value.contains("CAPTAIN_EDITOR"));
    assert!(!row.default);

    // No variable: a set value stays as written.
    let none =
        captain_client::Env::from_pairs([("HOME", "/nonexistent"), ("PATH", "/nonexistent")]);
    assert_eq!(
        parsed(r#"{"editor":"zed"}"#)
            .with_editor_env(&none)
            .get("editor")
            .unwrap()
            .value,
        "zed"
    );
    // Auto says what it found now (on Linux nothing; on macOS the `open` fallback).
    let auto = parsed("{}").with_editor_env(&none);
    let row = auto.get("editor").unwrap();
    assert!(row.default);
    assert!(
        row.value.starts_with(t!("自动：", "auto: ")),
        "{}",
        row.value
    );
}

/// What the page tells the person to write must be read back as that setting.
#[test]
fn every_example_sets_its_own_row() {
    for r in Settings::load(Path::new("/nonexistent/config.json")).rows {
        let s = parsed(&format!("{{{}}}", r.example));
        assert!(s.problem.is_none(), "{}: {}", r.key, r.example);
        let set: Vec<_> = s
            .rows
            .iter()
            .filter(|x| !x.default)
            .map(|x| x.key)
            .collect();
        assert_eq!(set, [r.key]);
        assert!(s.lines.iter().any(|l| l.key == Some(r.key)), "{}", r.key);
    }
}

#[test]
fn the_models_of_the_roles_are_shown_in_the_file() {
    let s = parsed(r#"{"agents": {"models": {"worker": "codex", "leader": ["x"]}}}"#);
    let shown = s.lines.iter().map(|l| l.text.trim()).collect::<Vec<_>>();
    assert!(
        shown.contains(&r#""models": { "worker": "codex" }"#),
        "{shown:?}"
    );
}

#[test]
fn the_ai_of_each_role_counts_as_changed() {
    let s = parsed(r#"{"agents": {"models": {"worker": "gpt-6.2-sol", "verifier": "codex"}}}"#);
    let row = s.get("agents.models").unwrap();
    assert!(!row.default);
    assert!(row.value.contains("worker: gpt-6.2-sol") && row.value.contains("verifier: codex"));
    assert!(
        parsed(r#"{"agents": {"models": {}}}"#)
            .rows
            .iter()
            .all(|r| r.default)
    );
}
