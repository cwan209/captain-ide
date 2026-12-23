use serde_json::json;

use super::*;

const URL: &str = "https://github.com/cwan209/captain-ide/pull/730";

#[test]
fn pr_keys() {
    assert_eq!(pr_key(URL).as_deref(), Some("cwan209/captain-ide#730"));
    assert_eq!(
        pr_key(&format!("{URL}/files")).as_deref(),
        Some("cwan209/captain-ide#730")
    );
    assert_eq!(pr_key("https://github.com/o/r/issues/3"), None);
    assert_eq!(pr_key("https://gitlab.com/o/r/pull/3"), None);
}

#[test]
fn first_click_adds_the_source_without_the_persons_own_prs() {
    let c = follow_call(&json!({"items": []}), URL).expect("call");
    assert_eq!(c.method, "source.add");
    assert_eq!(
        c.params,
        json!({"name": "desktop-prs", "kind": "github-pr",
               "config": {"mine": false, "prs": ["cwan209/captain-ide#730"]}})
    );
}

#[test]
fn later_clicks_extend_its_list_once() {
    let have = json!({"items": [
        {"name": "gh-mine", "config": {"mine": true}},
        {"name": "desktop-prs", "config": {"mine": false, "prs": ["o/r#1"], "trustedLogins": ["bot"]}}
    ]});
    let c = follow_call(&have, URL).expect("call");
    assert_eq!(c.method, "source.set");
    assert_eq!(
        c.params,
        json!({"source": "desktop-prs", "config": {"mine": false,
               "prs": ["o/r#1", "cwan209/captain-ide#730"], "trustedLogins": ["bot"]}})
    );
    let done =
        json!({"items": [{"name": "desktop-prs", "config": {"prs": ["cwan209/captain-ide#730"]}}]});
    assert!(follow_call(&done, URL).is_none());
    assert!(follow_call(&have, "https://x/pull/1").is_none());
}

#[test]
fn found_means_tracked() {
    assert!(tracked(&json!({"found": true})));
    assert!(!tracked(&json!({"found": false})));
    assert!(!tracked(&json!("garbage")));
    assert_eq!(poll_call(SOURCE).params, json!({"source": "desktop-prs"}));
}

#[test]
fn only_enabled_sources_that_may_read_the_pr_are_polled_first() {
    let list = json!({"items": [
        {"name": "gh-mine", "kind": "github-pr", "enabled": true, "config": {}},
        {"name": "off", "kind": "github-pr", "enabled": false, "config": {"mine": true}},
        {"name": "desktop-prs", "kind": "github-pr", "enabled": true, "config": {"mine": false}},
        {"name": "script", "kind": "exec", "enabled": true, "config": {}}
    ]});
    assert_eq!(readers(&list), ["gh-mine", "desktop-prs"]);
    assert!(readers(&json!("garbage")).is_empty());
}
