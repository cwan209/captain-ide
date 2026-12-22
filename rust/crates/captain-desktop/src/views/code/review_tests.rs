use serde_json::json;

use super::*;

const PATCH: &str =
    "--- a/f\n+++ b/f\n@@ -1,4 +1,5 @@\n a\n-b\n+B\n+x\n c\n d\n@@ -20,2 +21,3 @@\n p\n+x\n q\n";

fn at(side: Side, line: u32, end_line: u32) -> Spot {
    Spot {
        path: "f".into(),
        side,
        line,
        end_line,
    }
}

#[test]
fn a_comment_quotes_its_side_and_finds_its_lines_after_they_move() {
    assert_eq!(quote(PATCH, &at(Side::New, 2, 3)), "B\nx");
    assert_eq!(quote(PATCH, &at(Side::Old, 2, 3)), "b\nc");
    assert_eq!(place(PATCH, &at(Side::New, 2, 3), "B\nx"), Some(3));
    // Written when the lines were elsewhere; the nearest of two equal ones wins.
    assert_eq!(place(PATCH, &at(Side::New, 5, 5), "x"), Some(3));
    assert_eq!(place(PATCH, &at(Side::New, 30, 30), "x"), Some(22));
    // Changed, on the other side, or only equal across a hunk border.
    assert_eq!(place(PATCH, &at(Side::New, 2, 2), "b"), None);
    assert_eq!(place(PATCH, &at(Side::New, 5, 6), "d\np"), None);
    assert_eq!(place("", &at(Side::New, 1, 1), "a"), None);
    // An empty line is a line.
    let blank = "@@ -1,1 +1,2 @@\n a\n+\n";
    assert_eq!(place(blank, &at(Side::New, 2, 2), ""), Some(2));
}

#[test]
fn threads_are_the_diffs_only_and_files_left_out_of_the_diff_are_named() {
    let reply = json!({"threads": [
        {"id": "ct_1", "field": "node", "quote": "", "state": "open", "comments": []},
        {"id": "ct_2", "field": "code", "quote": "B", "state": "open",
         "code": {"path": "f", "side": "new", "line": 2, "endLine": 2},
         "comments": [{"author": "user", "body": "why"}]},
        {"id": "ct_3", "field": "code", "quote": "z", "state": "resolved",
         "code": {"path": "g", "side": "old", "line": 2, "endLine": 2}, "comments": []}]});
    let all = threads(&reply);
    assert_eq!(all.len(), 2);
    let draft = Draft {
        at: Spot {
            path: "h".into(),
            ..Spot::default()
        },
        ..Draft::default()
    };
    let n = counts(&all, std::slice::from_ref(&draft));
    assert_eq!(
        (n.get("f"), n.get("g"), n.get("h")),
        (Some(&1), None, Some(&1))
    );
    assert_eq!(gone(&all, &[draft], &["f"]), vec!["h".to_owned()]);
}

#[test]
fn unsent_comments_survive_a_restart_until_sent() {
    let dir = std::env::temp_dir().join(format!("captain-desktop-cc-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let file = Drafts::path(&dir);
    let mut d = Drafts::load(file.clone());
    let draft = |body: &str| Draft {
        at: at(Side::New, 2, 3),
        quote: "B\nx".into(),
        body: body.into(),
        ..Draft::default()
    };
    d.put("t_1", draft("one"));
    d.put("t_1", draft("two"));
    let mut edited = d.of("t_1")[0].clone();
    edited.body = "ONE".into();
    d.put("t_1", edited);

    let mut d = Drafts::load(file.clone());
    let bodies: Vec<&str> = d.of("t_1").iter().map(|x| x.body.as_str()).collect();
    assert_eq!(bodies, ["ONE", "two"]);
    let call = send_call("t_1", d.of("t_1"));
    assert_eq!(
        call.params["comments"][0],
        json!({"path": "f", "side": "new", "line": 2, "endLine": 3, "quote": "B\nx", "body": "ONE"})
    );
    let ids: Vec<u64> = d.of("t_1").iter().map(|x| x.id).collect();
    d.remove("t_1", &ids[..1]);
    assert_eq!(Drafts::load(file).of("t_1").len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_long_quote_is_cut_at_a_line() {
    let long = vec!["x".repeat(99); 50].join("\n");
    let cut = clip(&long);
    assert!(cut.len() < 4000 && cut.lines().all(|l| l.len() == 99));
}
