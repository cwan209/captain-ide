use serde_json::json;

use super::*;

fn at(side: Side, line: u32, end_line: u32) -> Spot {
    Spot {
        path: "f".into(),
        side,
        line,
        end_line,
    }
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
        near: Near {
            prefix: "a".into(),
            suffix: String::new(),
        },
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
        json!({"path": "f", "side": "new", "line": 2, "endLine": 3, "quote": "B\nx",
            "prefix": "a", "suffix": "", "body": "ONE"})
    );
    let ids: Vec<u64> = d.of("t_1").iter().map(|x| x.id).collect();
    d.remove("t_1", &ids[..1]);
    assert_eq!(Drafts::load(file.clone()).of("t_1").len(), 1);

    let mut second_window = Drafts::load(file.clone());
    d.put("t_2", draft("here"));
    second_window.put("t_3", draft("there"));
    let on_disk = Drafts::load(file);
    assert_eq!((on_disk.of("t_2").len(), on_disk.of("t_3").len()), (1, 1));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_long_quote_is_cut_at_a_line() {
    let long = vec!["x".repeat(99); 50].join("\n");
    let cut = clip(&long);
    assert!(cut.len() < 4000 && cut.lines().all(|l| l.len() == 99));
}
