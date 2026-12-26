use super::*;

fn trust(projects: &Value) -> (tempfile::TempDir, PathBuf, String) {
    let dir = tempfile::tempdir().unwrap();
    let ws = std::fs::canonicalize(dir.path()).unwrap().join("repos");
    std::fs::create_dir_all(&ws).unwrap();
    let file = dir.path().join(".claude.json");
    std::fs::write(&file, serde_json::to_vec(projects).unwrap()).unwrap();
    let ws = ws.display().to_string();
    (dir, file, ws)
}

#[test]
fn an_old_claude_is_flagged_and_an_unknown_version_is_not() {
    let status = |said: &str| claude_version_check("/bin/claude", said).status;
    assert_eq!(status("1.0.3 (Claude Code)"), CheckStatus::Warn);
    assert_eq!(status("2.1.99 (Claude Code)"), CheckStatus::Warn);
    assert_eq!(status("2.1.346 (Claude Code)"), CheckStatus::Ok);
    assert_eq!(status("2.2.0"), CheckStatus::Ok);
    assert_eq!(status("dev build"), CheckStatus::Ok);
}

#[test]
fn a_config_that_is_not_json_is_a_problem() {
    let d = tempfile::tempdir().unwrap();
    assert_eq!(config_check(d.path()), None);
    let write = |s: &str| std::fs::write(d.path().join("config.json"), s).unwrap();
    write(r#"{"agents":{}}"#);
    assert_eq!(config_check(d.path()), None);
    for broken in [r#"{"agents":{},}"#, "[]"] {
        write(broken);
        assert_eq!(config_check(d.path()).unwrap().status, CheckStatus::Fail);
    }
    write(r#"{"agents":{"permissionMode":"yolo"}}"#);
    let c = config_check(d.path()).unwrap();
    assert_eq!(c.status, CheckStatus::Fail);
    assert!(c.summary.contains("not one of: auto, acceptEdits"));
    write(r#"{"agnets":{}}"#);
    assert_eq!(config_check(d.path()).unwrap().status, CheckStatus::Warn);
    write(r#"{"browser":{"headed":"no"}}"#);
    let c = config_check(d.path()).unwrap();
    assert_eq!(c.status, CheckStatus::Warn);
    assert!(c.fix.unwrap().contains("all of browser is at its default"));
}

#[test]
fn an_untrusted_workspace_warns_with_both_ways_out() {
    let (_d, file, ws) =
        trust(&serde_json::json!({"projects": {"/elsewhere": {"hasTrustDialogAccepted": true}}}));
    let c = workspace_trust_check(&file, Some(&ws)).unwrap();
    assert_eq!(c.status, CheckStatus::Warn);
    let fix = c.fix.unwrap();
    assert!(fix.contains("信任") && fix.contains(&ws), "{fix}");
    // No ~/.claude.json at all: Claude never ran, so nothing is trusted.
    let c = workspace_trust_check(&file.with_file_name("none.json"), Some(&ws)).unwrap();
    assert_eq!(c.status, CheckStatus::Warn);
}

#[test]
fn the_workspace_or_a_parent_trusted_is_ok() {
    let (_d, file, ws) = trust(&serde_json::json!({}));
    for key in [
        ws.clone(),
        Path::new(&ws).parent().unwrap().display().to_string(),
    ] {
        std::fs::write(
            &file,
            serde_json::to_vec(
                &serde_json::json!({"projects": {key.clone(): {"hasTrustDialogAccepted": true}}}),
            )
            .unwrap(),
        )
        .unwrap();
        let c = workspace_trust_check(&file, Some(&ws)).unwrap();
        assert_eq!(c.status, CheckStatus::Ok, "{key}");
    }
}

#[test]
fn no_workspace_no_check() {
    let (_d, file, _) = trust(&serde_json::json!({}));
    assert!(workspace_trust_check(&file, None).is_none());
    assert!(workspace_trust_check(&file, Some("/no/such/dir")).is_none());
}

#[test]
fn the_path_line_is_for_the_shell_in_use() {
    assert!(path_line(Some("/bin/bash")).ends_with("~/.bashrc"));
    assert!(path_line(Some("/bin/zsh")).ends_with("~/.zshrc"));
    assert!(path_line(None).ends_with("~/.zshrc"));
    assert!(path_line(Some("/usr/bin/fish")).starts_with("fish_add_path"));
}

#[test]
fn the_workspace_fix_is_a_command_for_this_system() {
    let mac = workspace_check(None, true).fix.unwrap();
    assert!(mac.contains("daemon install"), "{mac}");
    let linux = workspace_check(Some("/dev/null/nope"), false).fix.unwrap();
    assert!(linux.contains("daemon run"), "{linux}");
}

#[test]
fn the_root_directory_is_no_workspace() {
    let c = workspace_check(Some("/"), true);
    assert_eq!(c.status, CheckStatus::Warn);
    assert!(c.fix.unwrap().contains("CAPTAIN_WORKSPACE="));
}

#[test]
fn a_home_too_long_for_the_agents_sockets_fails() {
    let home = |len: usize| PathBuf::from(format!("/{}", "h".repeat(len - 1)));
    assert!(home_length_check(&home(52), true).is_none());
    let c = home_length_check(&home(53), true).unwrap();
    assert_eq!(c.status, CheckStatus::Fail);
    assert!(c.summary.contains("53 bytes long, over 52"), "{c:?}");
    assert!(home_length_check(&home(56), false).is_none());
    assert!(home_length_check(&home(57), false).is_some());
}

#[test]
fn a_proxy_the_daemon_does_not_know_is_a_warning() {
    let env = Env::from_pairs([("https_proxy", "http://me:secret@proxy:1")]);
    let c = proxy_check(&env, "<plist></plist>").unwrap();
    assert_eq!(c.status, CheckStatus::Warn);
    assert!(!format!("{c:?}").contains("secret"));
    let knows = "<key>HTTPS_PROXY</key><string>http://proxy:1</string>";
    assert!(proxy_check(&env, knows).is_none());
    // Not installed under launchd: the daemon has the environment it was started in.
    assert!(proxy_check(&env, "").is_none());
    assert!(proxy_check(&Env::from_pairs([("HOME", "/h")]), "<plist>").is_none());
}

#[test]
fn a_label_of_another_home_does_not_advise_installing() {
    let plist = "<key>CAPTAIN_HOME</key><string>/a/data</string>";
    let c = label_taken_check(Path::new("/b/data"), "x.data", plist).unwrap();
    assert_eq!(c.summary, "x.data is the daemon of /a/data");
    assert!(!c.fix.unwrap().contains("daemon install"));
    assert!(label_taken_check(Path::new("/a/data"), "x.data", plist).is_none());
}

#[test]
fn a_workspace_the_daemon_may_not_read_fails() {
    let e = |said: &str| {
        CaptainError::new(captain_protocol::ErrorCode::Internal, said).with_hint("allow it")
    };
    let c = closed_check(&e("Quoll may not read /u/Documents/code")).unwrap();
    assert_eq!(c.status, CheckStatus::Fail);
    assert_eq!(c.fix.as_deref(), Some("allow it"));
    assert!(closed_check(&e("the daemon is not running")).is_none());
}
