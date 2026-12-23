use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::AbsentNotices;
use crate::testkit::Harness;

const FAST: [(&str, &str); 3] = [
    ("CAPTAIN_NOTIFY_GATHER_S", "0.3"),
    ("CAPTAIN_NOTIFY_PAUSE_S", "1.5"),
    ("CAPTAIN_NOTIFY_AGAIN_S", "0.3"),
];

/// A home whose last app writes down what it was called with. It tells of a card unless a file
/// `not-yet` lies there.
async fn home(vars: &[(&str, &str)]) -> (Harness, PathBuf) {
    let h = Harness::with_vars(vars).await;
    let home = &h.rt.config.home;
    std::fs::create_dir_all(home).unwrap();
    let (app, calls) = (home.join("app.sh"), home.join("calls"));
    let script = format!(
        "#!/bin/sh\ncd '{}' || exit 1\necho \"$@\" >>calls\n[ -e not-yet ] && exit 0\nshift\nfor a; do echo \"$a\"; done\n",
        home.display()
    );
    std::fs::write(&app, script).unwrap();
    std::fs::set_permissions(&app, std::fs::Permissions::from_mode(0o755)).unwrap();
    let saved = json!({ "program": app }).to_string();
    std::fs::write(home.join("desktop-app.json"), saved).unwrap();
    (h, calls)
}

async fn ask(h: &Harness, body: &str) -> String {
    let made = h.ok("ask.create", json!({ "body": body })).await;
    made["ask"]["id"].as_str().unwrap().to_owned()
}

fn calls(file: &PathBuf) -> Vec<String> {
    let said = std::fs::read_to_string(file).unwrap_or_default();
    said.lines().map(str::to_owned).collect()
}

async fn until(file: &PathBuf, n: usize) -> Vec<String> {
    for _ in 0..200 {
        if calls(file).len() >= n {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    calls(file)
}

async fn pass(s: f64) {
    tokio::time::sleep(Duration::from_secs_f64(s)).await;
}

#[tokio::test]
async fn cards_close_together_make_one_notification_and_the_next_one_waits() {
    let (h, file) = home(&FAST).await;
    let (one, gone, two) = (
        ask(&h, "Which port?").await,
        ask(&h, "Which day?").await,
        ask(&h, "Which name?").await,
    );
    h.ok("ask.dismiss", json!({ "id": gone })).await;
    let first = until(&file, 1).await;
    assert_eq!(first.len(), 1, "{first:?}");
    assert!(first[0].starts_with("--notify "), "{first:?}");
    assert!(first[0].contains(&one) && first[0].contains(&two));
    assert!(!first[0].contains(&gone), "it was settled meanwhile");
    let three = ask(&h, "Which colour?").await;
    pass(0.7).await;
    assert_eq!(calls(&file).len(), 1, "too soon after the last one");
    assert_eq!(until(&file, 2).await[1], format!("--notify {three}"));
}

#[tokio::test]
async fn an_open_app_is_left_to_tell_it_itself() {
    let (h, file) = home(&FAST).await;
    let here = h.rt.apps.enter();
    ask(&h, "Which port?").await;
    drop(here);
    ask(&h, "Which day?").await;
    let opened = h.rt.apps.enter();
    pass(1.0).await;
    drop(opened);
    pass(0.5).await;
    assert!(calls(&file).is_empty(), "{:?}", calls(&file));
    ask(&h, "Which name?").await;
    assert_eq!(until(&file, 1).await.len(), 1);
}

#[tokio::test]
async fn it_can_be_turned_off_and_a_misspelled_switch_counts_as_off() {
    for cfg in [r#"{"whenClosed":false}"#, r#"{"whenclosed":false}"#] {
        let (h, file) = home(&FAST).await;
        let cfg = format!(r#"{{"notifications":{cfg}}}"#);
        std::fs::write(h.rt.config.home.join("config.json"), cfg).unwrap();
        ask(&h, "Which port?").await;
        pass(1.0).await;
        assert!(calls(&file).is_empty());
    }
}

#[tokio::test]
async fn a_card_the_app_does_not_show_yet_is_tried_again() {
    let (h, file) = home(&FAST).await;
    let not_yet = h.rt.config.home.join("not-yet");
    std::fs::write(&not_yet, "").unwrap();
    ask(&h, "Which port?").await;
    until(&file, 2).await;
    std::fs::remove_file(not_yet).unwrap();
    pass(1.0).await;
    let told = calls(&file).len();
    pass(1.0).await;
    assert_eq!(calls(&file).len(), told, "told once is enough");
}

#[tokio::test]
async fn a_card_nobody_was_told_of_outlives_the_daemon() {
    let (h, file) = home(&[
        ("CAPTAIN_NOTIFY_GATHER_S", "30"),
        ("CAPTAIN_NOTIFY_AGAIN_S", "0.3"),
    ])
    .await;
    let card = ask(&h, "Which port?").await;
    let kept = h.rt.config.home.join("untold-cards.json");
    until(&kept, 1).await;
    let next = AbsentNotices::new(Arc::clone(&h.rt), Arc::clone(&h.store));
    // The one that ran is gone; what the next one starts with is what it kept.
    assert_eq!(next.left_over(), BTreeSet::from([card.clone()]));
    assert!(calls(&file).is_empty());
    std::fs::write(&kept, "not a list").unwrap();
    assert_eq!(
        next.left_over(),
        BTreeSet::from([card]),
        "it came since this daemon started"
    );
}
