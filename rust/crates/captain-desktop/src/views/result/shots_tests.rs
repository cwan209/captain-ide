use std::fs::{File, create_dir_all};
use std::time::Duration;

use super::*;
use crate::store::model::Node;

/// A picture of that size, taken `minute` minutes in: its header is all that is read.
fn take(dir: &Path, run: &str, name: &str, (w, h): (u32, u32), minute: u64) {
    let dir = dir.join("artifacts/browser/shots").join(run);
    create_dir_all(&dir).unwrap();
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend(w.to_be_bytes());
    png.extend(h.to_be_bytes());
    png.extend([8, 6, 0, 0, 0]);
    let file = dir.join(name);
    std::fs::write(&file, png).unwrap();
    let at = SystemTime::UNIX_EPOCH + Duration::from_secs(minute * 60);
    let file = File::options().write(true).open(file).unwrap();
    file.set_modified(at).unwrap();
}

fn names(s: &Shots) -> [Option<&str>; 2] {
    [&s.desktop, &s.phone].map(|s| s.as_ref()?.file.file_name()?.to_str())
}

#[test]
fn the_top_of_the_page_as_it_was_last_at_each_width() {
    let home = tempfile::tempdir().unwrap();
    let take = |run, name, size, at| take(home.path(), run, name, size, at);
    let runs = ["r_1".to_owned(), "r_2".to_owned(), "r_none".to_owned()];
    assert_eq!(read(home.path(), &runs), Shots::default());

    take("r_1", "t1-2026-12-25T10-00-00-000Z.png", (1280, 800), 9);
    let shots = read(home.path(), &runs);
    assert_eq!(
        names(&shots),
        [Some("t1-2026-12-25T10-00-00-000Z.png"), None]
    );

    take("r_1", "t2-1280x900-1-old.png", (1280, 900), 2);
    take("r_2", "t3-1280x900-1-new.png", (1280, 900), 5);
    take("r_2", "t3-1280x900-2-new.png", (1280, 900), 6);
    take("r_2", "t3-390x844-1-new.png", (390, 844), 5);
    take("r_other", "t4-1280x900-1-x.png", (1280, 900), 8);
    take("r_2", "notes.txt", (1, 1), 9);
    let shots = read(home.path(), &runs);
    let want = [Some("t3-1280x900-1-new.png"), Some("t3-390x844-1-new.png")];
    assert_eq!(names(&shots), want);
}

#[test]
fn a_broken_picture_is_left_out() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("artifacts/browser/shots/r_1");
    create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("t-1280x900-1-x.png"), "no picture").unwrap();
    assert_eq!(read(home.path(), &["r_1".into()]), Shots::default());
}

#[test]
fn drawings_of_the_plan_are_no_result() {
    let list = json!({"items": [
        {"id": "r_w", "role": "worker"},
        {"id": "r_l", "role": "leader"},
        {"id": "r_v", "role": "verifier", "purpose": null},
        {"id": "r_p", "role": "verifier", "purpose": "plan_check"},
        {"id": "../r", "role": "worker"}]});
    assert_eq!(runs(&list), ["r_w", "r_v"]);
    assert!(runs(&Value::Null).is_empty());
}

#[test]
fn a_task_and_all_below_it() {
    let node = |id: &str, up: Option<&str>| Node {
        id: id.into(),
        parent_id: up.map(Into::into),
        ..Node::default()
    };
    let data = Data {
        nodes: vec![
            node("a", None),
            node("b", Some("a")),
            node("c", Some("b")),
            node("d", None),
        ],
        ..Data::default()
    };
    assert_eq!(tasks(&data, "a"), ["a", "b", "c"]);
    assert_eq!(tasks(&data, "c"), ["c"]);
}
