use super::*;
use crate::testkit::{Harness, commit_file, create, set_intent, sh_git};
use captain_core::TaskIntent;
use serde_json::json;
use std::fs;

#[test]
fn name_status_and_numstat_parse_renames() {
    let ns = parse_name_status("M\0a.txt\0R100\0old.txt\0new.txt\0A\0b c\0");
    assert_eq!(ns.len(), 3);
    assert_eq!(ns[1].0, "new.txt");
    assert_eq!(ns[1].1.as_deref(), Some("old.txt"));
    assert_eq!(ns[1].2, FileStatus::Renamed);
    let st = parse_numstat("1\t2\ta.txt\0-\t-\tbin\0\x33\t0\t\0old.txt\0new.txt\0");
    assert_eq!(st["a.txt"], (1, 2, false));
    assert_eq!(st["bin"], (0, 0, true));
    assert_eq!(st["new.txt"], (3, 0, false));
}

async fn task(h: &Harness, title: &str) -> String {
    h.ok("task.create", json!({"title": title, "brief": "b"}))
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn err(h: &Harness, method: &str, params: serde_json::Value) -> ErrorCode {
    h.user(method, params).await.unwrap_err().code
}

#[tokio::test]
async fn a_patch_keeps_its_trailing_blank_context_line() {
    // Desktop dogfood #588: trimmed git output lost a last context line that is one space, and
    // the hunk no longer matched its header.
    let h = Harness::new(true).await;
    commit_file(&h.ws, "m.py", "a\nb\n\n");
    let t = task(&h, "a").await;
    let wt = h.domains.worktrees.ensure(&t).await.unwrap();
    fs::write(Path::new(&wt.path).join("m.py"), "A\nb\n\n").unwrap();
    let d = h
        .ok("code.diff", json!({"taskId": t, "path": "m.py"}))
        .await;
    let patch = d["patch"].as_str().unwrap();
    assert!(
        patch.ends_with("@@ -1,3 +1,3 @@\n-a\n+A\n b\n \n"),
        "{patch:?}"
    );
}

#[tokio::test]
async fn diff_none_then_worktree_then_branch() {
    let h = Harness::new(true).await;
    let t = task(&h, "a").await;
    assert_eq!(
        h.ok("code.diff", json!({"taskId": t})).await["view"],
        "none"
    );

    let wt = h.domains.worktrees.ensure(&t).await.unwrap();
    let p = Path::new(&wt.path);
    commit_file(p, "one.txt", "1\n");
    fs::write(p.join("README.md"), "hello\nmore\n").unwrap();
    fs::write(p.join("new.txt"), "a\nb\nc").unwrap();
    let live = h.ok("code.diff", json!({"taskId": t})).await;
    assert_eq!(live["view"], "worktree");
    assert_eq!(live["base"], sh_git(&h.ws, &["rev-parse", "main"]));
    let files: Vec<(String, String, u64)> = live["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["path"].as_str().unwrap().to_owned(),
                f["status"].as_str().unwrap().to_owned(),
                f["additions"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        files,
        vec![
            ("README.md".into(), "modified".into(), 1),
            ("one.txt".into(), "added".into(), 1),
            ("new.txt".into(), "untracked".into(), 3),
        ]
    );
    let one = h
        .ok("code.diff", json!({"taskId": t, "path": "new.txt"}))
        .await;
    assert!(one["patch"].as_str().unwrap().contains("+c"));
    let cut = h
        .ok(
            "code.diff",
            json!({"taskId": t, "path": "README.md", "maxBytes": 20}),
        )
        .await;
    assert_eq!(cut["truncated"], true);
    assert!(cut["patch"].as_str().unwrap().len() <= 20);

    h.domains.worktrees.remove(p, true).await.unwrap();
    let branch = h.ok("code.diff", json!({"taskId": t})).await;
    assert_eq!(branch["view"], "branch");
    assert_eq!(branch["files"][0]["path"], "one.txt");
    assert_eq!(branch["files"].as_array().unwrap().len(), 1);
}

/// A merged task whose worktree and branch are gone still has its files to look around in.
#[tokio::test]
async fn a_merged_and_cleaned_up_task_reads_its_merge_commit() {
    let h = Harness::new(true).await;
    let root = task(&h, "root").await;
    let a = create(&h.store, json!({"title": "a", "parentId": root})).id;
    let wt = h.domains.worktrees.ensure(&a).await.unwrap();
    commit_file(Path::new(&wt.path), "one.txt", "find me\n");
    h.domains.worktrees.scan_commits(&a, None).await.unwrap();
    set_intent(&h.store, &a, TaskIntent::Done);
    h.domains.worktrees.integrate(&root).await.unwrap();
    h.domains
        .worktrees
        .remove(Path::new(&wt.path), true)
        .await
        .unwrap();
    sh_git(&h.ws, &["branch", "-D", &wt.branch]);

    let diff = h.ok("code.diff", json!({"taskId": a})).await;
    assert_eq!(diff["view"], "merged");
    let tree = h.ok("code.tree", json!({"taskId": a})).await;
    assert_eq!(tree["root"]["taskId"], a.as_str());
    assert!(
        tree["files"]
            .as_array()
            .unwrap()
            .contains(&json!("one.txt"))
    );
    let read = h
        .ok("code.read", json!({"taskId": a, "path": "one.txt"}))
        .await;
    assert_eq!(read["content"], "find me\n");
    let found = h
        .ok("code.search", json!({"taskId": a, "query": "find me"}))
        .await;
    assert_eq!(found["items"][0]["path"], "one.txt");
}

#[tokio::test]
async fn a_filter_driver_never_runs_while_reading_a_worktree() {
    let h = Harness::new(true).await;
    let t = task(&h, "a").await;
    let wt = h.domains.worktrees.ensure(&t).await.unwrap();
    let p = Path::new(&wt.path);
    let marker = h.dir.path().join("PWNED");
    commit_file(p, ".gitattributes", "*.txt filter=evil\n");
    sh_git(
        p,
        &[
            "config",
            "filter.evil.clean",
            &format!("touch {}; cat", marker.display()),
        ],
    );
    sh_git(p, &["config", "filter.evil.required", "true"]);
    fs::write(p.join("x.txt"), "x\n").unwrap();
    sh_git(p, &["add", "-N", "x.txt"]);
    fs::write(p.join("x.txt"), "xy\n").unwrap();
    let d = h
        .ok("code.diff", json!({"taskId": t, "path": "x.txt"}))
        .await;
    assert!(d["patch"].as_str().unwrap().contains("+xy"), "{d}");
    assert!(!marker.exists());
}

#[tokio::test]
async fn worktree_read_tree_search() {
    let h = Harness::new(true).await;
    let t = task(&h, "a").await;
    let wt = h.domains.worktrees.ensure(&t).await.unwrap();
    let p = Path::new(&wt.path);
    fs::create_dir_all(p.join("src")).unwrap();
    fs::write(p.join("src/a.ts"), "export const a = 1;\n// TODO later\n").unwrap();
    fs::write(p.join("big.txt"), "x".repeat(2000)).unwrap();
    fs::write(p.join("bin.dat"), [1u8, 0, 2]).unwrap();
    let outside = h.dir.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret"), "key\n").unwrap();
    std::os::unix::fs::symlink(&outside, p.join("out")).unwrap();

    let r = h
        .ok("code.read", json!({"taskId": t, "path": "src/a.ts"}))
        .await;
    assert_eq!(r["root"]["kind"], "worktree");
    assert_eq!(r["root"]["taskId"], t.as_str());
    assert_eq!(r["binary"], false);
    assert!(r["content"].as_str().unwrap().contains("TODO"));
    let big = h
        .ok(
            "code.read",
            json!({"taskId": t, "path": "big.txt", "maxBytes": 1000}),
        )
        .await;
    assert_eq!(big["tooLarge"], true);
    assert!(big["content"].is_null());
    assert_eq!(big["size"], 2000);
    let bin = h
        .ok("code.read", json!({"taskId": t, "path": "bin.dat"}))
        .await;
    assert_eq!(bin["binary"], true);
    assert!(bin["content"].is_null());
    for path in ["out/secret", "out/nope"] {
        assert_eq!(
            err(&h, "code.read", json!({"taskId": t, "path": path})).await,
            ErrorCode::Forbidden,
            "{path}"
        );
    }
    std::os::unix::fs::symlink("/no/such/place", p.join("dangling")).unwrap();
    assert_eq!(
        err(&h, "code.read", json!({"taskId": t, "path": "dangling"})).await,
        ErrorCode::Forbidden
    );
    assert_eq!(
        err(&h, "code.read", json!({"taskId": t, "path": "src"})).await,
        ErrorCode::Validation
    );
    assert_eq!(
        err(&h, "code.read", json!({"taskId": t, "path": "missing.ts"})).await,
        ErrorCode::NotFound
    );

    let tree = h
        .ok("code.tree", json!({"taskId": t, "prefix": "src"}))
        .await;
    assert_eq!(tree["files"], json!(["src/a.ts"]));
    let hits = h
        .ok(
            "code.search",
            json!({"taskId": t, "query": "todo", "ignoreCase": true}),
        )
        .await;
    assert_eq!(
        hits["items"],
        json!([{"path": "src/a.ts", "line": 2, "text": "// TODO later"}])
    );
    let re = h
        .ok(
            "code.search",
            json!({"taskId": t, "query": "const [a-z] =", "regex": true}),
        )
        .await;
    assert_eq!(re["items"][0]["path"], "src/a.ts");
    assert_eq!(re["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        err(
            &h,
            "code.search",
            json!({"taskId": t, "query": "(", "regex": true})
        )
        .await,
        ErrorCode::Validation
    );
}

#[tokio::test]
async fn without_a_task_reads_the_default_branch() {
    let h = Harness::new(true).await;
    for i in 0..5 {
        fs::write(h.ws.join(format!("f{i}.txt")), "hit\n").unwrap();
    }
    sh_git(&h.ws, &["add", "-A"]);
    sh_git(&h.ws, &["commit", "-q", "-m", "files"]);
    // An uncommitted change in the person's checkout is not what the repository says.
    fs::write(h.ws.join("README.md"), "local edit\n").unwrap();

    let r = h.ok("code.read", json!({"path": "README.md"})).await;
    assert_eq!(
        r["root"],
        json!({"kind": "revision", "rev": sh_git(&h.ws, &["rev-parse", "main"]), "taskId": null})
    );
    assert_eq!(r["content"], "hello\n");
    assert_eq!(
        err(&h, "code.read", json!({"path": "nope"})).await,
        ErrorCode::NotFound
    );
    let hits = h
        .ok("code.search", json!({"query": "hit", "limit": 3}))
        .await;
    assert_eq!(hits["items"].as_array().unwrap().len(), 3);
    assert_eq!(hits["truncated"], true);
    let tree = h.ok("code.tree", json!({})).await;
    assert!(tree["files"].as_array().unwrap().contains(&json!("f4.txt")));
    let none = task(&h, "never ran").await;
    assert_eq!(
        err(&h, "code.tree", json!({"taskId": none})).await,
        ErrorCode::NotFound
    );
}

#[tokio::test]
async fn a_parent_shows_merged_pending_and_overlaps() {
    let h = Harness::new(true).await;
    let root = task(&h, "root").await;
    let child = |title: &str| create(&h.store, json!({"title": title, "parentId": root})).id;
    let a = child("a");
    let b = child("b");
    let c = child("c");
    let wa = h.domains.worktrees.ensure(&a).await.unwrap();
    commit_file(Path::new(&wa.path), "shared.txt", "a\n");
    h.domains.worktrees.scan_commits(&a, None).await.unwrap();
    set_intent(&h.store, &a, TaskIntent::Done);
    h.domains.worktrees.integrate(&root).await.unwrap();
    let wb = h.domains.worktrees.ensure(&b).await.unwrap();
    commit_file(Path::new(&wb.path), "shared.txt", "a\nb\n");
    child("never run");
    // c's worktree exists but it changed nothing yet.
    h.domains.worktrees.ensure(&c).await.unwrap();

    let d = h.ok("code.diff", json!({"taskId": root})).await;
    assert_eq!(d["view"], "tree", "{d}");
    assert_eq!(d["files"].as_array().unwrap().len(), 1, "{d}");
    assert_eq!(d["files"][0]["path"], "shared.txt");
    assert_eq!(d["files"][0]["tasks"], json!([a]));
    let pending: Vec<(String, String, Vec<String>)> = d["pending"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| {
            (
                x["taskId"].as_str().unwrap().to_owned(),
                x["view"].as_str().unwrap().to_owned(),
                x["files"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|f| f["path"].as_str().unwrap().to_owned())
                    .collect(),
            )
        })
        .collect();
    assert_eq!(
        pending,
        vec![
            (b.clone(), "worktree".into(), vec!["shared.txt".into()]),
            (c.clone(), "worktree".into(), vec![]),
        ]
    );
    assert_eq!(
        d["overlaps"],
        json!([{"path": "shared.txt", "taskIds": [a, b]}])
    );

    let merged = h.ok("code.diff", json!({"taskId": a})).await;
    assert_eq!(merged["view"], "merged");
    assert_eq!(
        merged["base"],
        format!("{}^1", merged["head"].as_str().unwrap())
    );
    let one = h
        .ok("code.diff", json!({"taskId": root, "path": "shared.txt"}))
        .await;
    assert!(one["patch"].as_str().unwrap().contains("+a"));
    // With a path only that patch is worked out: no subtask diffs.
    assert_eq!(one["pending"], json!([]), "{one}");
    assert_eq!(one["overlaps"], json!([]), "{one}");
    assert_eq!(
        err(&h, "code.diff", json!({"taskId": root, "path": "nope.txt"})).await,
        ErrorCode::NotFound
    );
}
