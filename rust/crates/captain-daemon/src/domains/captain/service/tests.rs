use std::path::Path;

use super::launch::resume_brief;
use super::upkeep::hours;
use super::*;

#[test]
fn language_nudge_needs_two_han_characters() {
    assert!(language_nudge("hello").is_none());
    assert!(language_nudge("a 中 b").is_none());
    assert!(language_nudge("你好").is_some());
}

#[test]
fn captain_policy_refuses_writes() {
    let p = captain_policy();
    let deny = p.deny_rules.unwrap_or_default();
    assert!(deny.iter().any(|r| r == "Bash(gh pr create*)"));
    assert!(deny.iter().any(|r| r.starts_with("Bash(git commit")));
    let p = with_drafts(captain_policy(), Path::new("/h/captain/drafts"));
    assert!(
        p.allow_rules
            .unwrap_or_default()
            .contains(&"Write(//h/captain/drafts/**)".to_owned())
    );
    assert_eq!(p.writes_only_in.as_deref(), Some("/h/captain/drafts"));
}

#[test]
fn labels_and_hours() {
    assert_eq!(
        actor_label("run:r_0123456789abcdef0123456789abcdef"),
        "run r_89abcdef"
    );
    assert_eq!(creator_label("user"), "the person, by hand");
    assert_eq!(hours(72 * 3_600_000), "72 h");
    assert_eq!(hours(1500), "2 s");
    assert_eq!(resume_brief(&[]), "");
}
