use super::*;

fn dir(kind: &str, note: Option<&str>) -> Dir {
    Dir {
        path: "/w/t_1".into(),
        kind: kind.into(),
        note: note.map(str::to_owned),
    }
}

#[test]
fn opened_names_the_editor_and_why_it_is_the_checkout() {
    assert_eq!(
        opened("Cursor", false, &dir("worktree", None), false),
        "已在 Cursor 打开"
    );
    let never = opened(
        "Zed",
        false,
        &dir(
            "repo",
            Some("it has not run yet: this is the repository checkout"),
        ),
        false,
    );
    assert_eq!(never, "已在 Zed 打开仓库目录（任务还没跑过）");
    let gone = opened(
        "Zed",
        false,
        &dir(
            "repo",
            Some(
                "its worktree was cleaned up: this is the repository checkout; its work is on branch captain/t_1",
            ),
        ),
        false,
    );
    assert!(gone.contains("改动在分支 captain/t_1"), "{gone}");
}

#[test]
fn opened_says_how_to_choose_when_detected_and_when_the_line_was_lost() {
    let s = opened("open", true, &dir("plain", None), true);
    assert!(s.contains("不支持跳到某一行"), "{s}");
    assert!(s.contains("config.json"), "{s}");
}

#[test]
fn first_changed_line_skips_context_and_headers() {
    let patch = "diff --git a/m.rs b/m.rs\n--- a/m.rs\n+++ b/m.rs\n@@ -10,4 +12,5 @@ fn x\n ctx\n ctx\n+new\n ctx\n";
    assert_eq!(first_changed_line(patch), Some(14));
    let deleted = "@@ -1,2 +1 @@\n-gone\n kept\n";
    assert_eq!(first_changed_line(deleted), Some(1));
    let new_file = "--- /dev/null\n+++ b/a\n@@ -0,0 +1,2 @@\n+a\n+b\n";
    assert_eq!(first_changed_line(new_file), Some(1));
    assert_eq!(first_changed_line(""), None);
}

#[test]
fn dir_parses_code_dir() {
    let d: Dir = serde_json::from_value(serde_json::json!({
        "path": "/w", "kind": "worktree", "taskId": "t_1", "note": null
    }))
    .unwrap();
    assert_eq!(d, dir("worktree", None).clone_with_path("/w"));
}

impl Dir {
    fn clone_with_path(mut self, p: &str) -> Self {
        p.clone_into(&mut self.path);
        self
    }
}

#[test]
fn open_is_named_for_what_it_does() {
    let s = opened("open", false, &dir("worktree", None), false);
    assert_eq!(s, "已在 系统默认程序（文件夹在访达） 打开");
}
