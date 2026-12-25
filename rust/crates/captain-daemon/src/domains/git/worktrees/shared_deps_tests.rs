use std::os::unix::fs::{MetadataExt, PermissionsExt};

use captain_core::TaskIntent;
use serde_json::json;

use super::super::tests::fx;
use super::*;
use crate::testkit::{commit_file, create, set_intent};

fn put(at: &Path, text: &str, mode: u32) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(at, text).unwrap();
    std::fs::set_permissions(at, PermissionsExt::from_mode(mode)).unwrap();
}

fn node(at: &Path) -> u64 {
    std::fs::symlink_metadata(at).unwrap().ino()
}

/// Clones only the disks that can; a copy shows the same choices.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::copy(from, to).map(drop)
}

#[test]
fn only_the_same_file_is_shared_and_a_folder_once() {
    let d = tempfile::tempdir().unwrap();
    let (a, b) = (d.path().join("a"), d.path().join("b"));
    let (long, other) = ("x".repeat(200_000), "x".repeat(199_999) + "y");
    for dir in [&a, &b] {
        put(&dir.join("pkg/same.js"), &long, 0o644);
        put(&dir.join("pkg/small.js"), "x", 0o644);
        put(&dir.join("@s/pkg/tool"), &long, 0o755);
        put(&dir.join("linked.js"), &long, 0o644);
    }
    put(&a.join("changed.js"), &long, 0o644);
    put(&b.join("changed.js"), &other, 0o644);
    put(&a.join("run"), &long, 0o644);
    put(&b.join("run"), &long, 0o755);
    put(&b.join("own.js"), &long, 0o644);
    std::fs::hard_link(b.join("linked.js"), b.join("again.js")).unwrap();
    std::os::unix::fs::symlink("pkg/same.js", b.join("link")).unwrap();

    assert_eq!(share(&a, &[], copy).unwrap(), 0);
    let names = ["pkg/small.js", "changed.js", "run", "own.js", "linked.js"];
    let before = names.map(|n| node(&b.join(n)));
    let same = node(&b.join("pkg/same.js"));
    assert_eq!(share(&b, std::slice::from_ref(&a), copy).unwrap(), 400_000);
    assert_ne!(node(&b.join("pkg/same.js")), same);
    assert_eq!(names.map(|n| node(&b.join(n))), before, "left alone");
    assert_eq!(
        std::fs::read_to_string(b.join("changed.js")).unwrap(),
        other
    );
    let tool = std::fs::metadata(b.join("@s/pkg/tool")).unwrap();
    assert_eq!(tool.permissions().mode() & 0o777, 0o755);
    assert!(b.join("link").is_symlink());
    assert!(!b.join(NEW).exists());
    assert_eq!(share(&b, &[a], copy).unwrap(), 0, "not looked at again");
}

#[test]
fn a_disk_that_cannot_leaves_every_file_as_it_is() {
    let d = tempfile::tempdir().unwrap();
    let (a, b) = (d.path().join("a"), d.path().join("b"));
    for dir in [&a, &b] {
        put(&dir.join("x.js"), &"x".repeat(9000), 0o644);
    }
    let was = node(&b.join("x.js"));
    let cannot = |_: &Path, _: &Path| Err(io::Error::from_raw_os_error(95));
    let e = share(&b, &[a], cannot).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported);
    assert_eq!(node(&b.join("x.js")), was);
}

/// On the Mac, and on Linux with `TMPDIR` on xfs or btrfs, with real clones.
#[tokio::test]
async fn finished_tasks_keep_their_dependencies_and_an_open_one_is_not_touched() {
    let f = fx();
    let mut dirs = Vec::new();
    for title in ["one", "two", "open"] {
        let id = create(&f.store, json!({"title": title})).id;
        let dir = PathBuf::from(f.wt.ensure(&id).await.unwrap().path);
        commit_file(&dir, ".gitignore", "node_modules/\n");
        put(
            &dir.join("web/node_modules/pkg/index.js"),
            &"x".repeat(300_000),
            0o644,
        );
        if title != "open" {
            set_intent(&f.store, &id, TaskIntent::Done);
        }
        dirs.push(dir);
    }
    let file = |d: &Path| d.join("web/node_modules/pkg/index.js");
    let before: Vec<u64> = dirs.iter().map(|d| node(&file(d))).collect();
    f.wt.drop_build_output(&crate::domains::git::Tidy::Finished)
        .await
        .unwrap();
    let after: Vec<u64> = dirs.iter().map(|d| node(&file(d))).collect();
    let d = tempfile::tempdir_in(&dirs[0]).unwrap();
    let can = reflink_copy::reflink(file(&dirs[0]), d.path().join("x")).is_ok();
    let changed = before.iter().zip(&after).filter(|(b, a)| b != a).count();
    assert_eq!(changed, usize::from(can));
    assert_eq!(before[2], after[2], "the open one");
    // One of them changed later leaves the other as it was.
    std::fs::write(file(&dirs[0]), "changed").unwrap();
    assert_eq!(std::fs::read(file(&dirs[1])).unwrap().len(), 300_000);
}
