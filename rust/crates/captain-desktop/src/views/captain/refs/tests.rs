use super::super::rich::sanitize;
use super::{Known, full_id, task_id, task_link};

const A: &str = "t_01a2908e379f703083551a2b3c4d";
const B: &str = "t_01a2908e379f703083555e6f7a8b";

fn known() -> Known {
    let mut known = Known::new(
        [
            (A, "Fix login"),
            (B, "Fix login page"),
            ("t_00000001", "修复登录页面"),
            ("t_00000002", "Tests"),
            ("t_00000003", "Same name"),
            ("t_00000004", "Same name"),
        ]
        .into_iter(),
    );
    for text in [
        "see https://github.com/acme/site/pull/12/files, and (https://git.acme.test/acme/api/pull/7).",
        "[KAN-3](https://acme.atlassian.net/browse/KAN-3)",
    ] {
        known.read_addresses(text);
    }
    known
}

fn show(text: &str) -> String {
    sanitize(text, &known())
}

#[test]
fn tasks_link_by_title_and_by_either_id() {
    assert_eq!(
        show("Fix login page is done, Fix login is not."),
        format!(
            "[Fix login page](captain://task/{B}) is done, [Fix login](captain://task/{A}) is not."
        )
    );
    assert_eq!(
        show("**修复登录页面**完成了"),
        "**[修复登录页面](captain://task/t_00000001)**完成了"
    );
    assert_eq!(
        show("t_1a2b3c4d"),
        format!("[t_1a2b3c4d](captain://task/{A})")
    );
    assert_eq!(
        show("`t_1a2b3c4d`"),
        format!("[`t_1a2b3c4d`](captain://task/{A})")
    );
}

#[test]
fn pull_requests_and_tickets_link_where_the_address_is_known() {
    let site = "https://github.com/acme/site/pull/12";
    assert_eq!(
        show("#12 and PR 12."),
        format!("[#12]({site}) and [PR 12]({site}).")
    );
    assert_eq!(
        show("(acme/api#7)"),
        "([acme/api#7](https://git.acme.test/acme/api/pull/7))"
    );
    assert_eq!(
        show("KAN-3, KAN-41"),
        "[KAN-3](https://acme.atlassian.net/browse/KAN-3), [KAN-41](https://acme.atlassian.net/browse/KAN-41)"
    );
}

#[test]
fn what_is_not_known_or_not_a_name_stays_text() {
    for text in [
        "Tests are green, Same name, t_ffffffff",
        "Fix logins and xFix login",
        "#99, PR 99, o/r#12, PR review, page#12, UTF-8, ABC-1",
        "[Fix login](captain://task/t_1a2b3c4d)",
        "https://acme.atlassian.net/browse/KAN-3",
        "```text\nFix login\n```",
    ] {
        assert_eq!(show(text), text);
    }
}

#[test]
fn a_task_link_survives_any_title_and_gives_its_id_back() {
    assert_eq!(
        task_link("[ui] a\\b", A),
        format!("[\\[ui\\] a\\\\b](captain://task/{A})")
    );
    assert_eq!(show(&task_link("[ui] fix", A)), task_link("[ui] fix", A));
    assert_eq!(task_id(&format!("captain://task/{A}")), Some(A));
    for bad in [
        "captain://task/",
        "captain://task/../x",
        "captain://run/r_1",
        "https://a.b",
    ] {
        assert_eq!(task_id(bad), None);
    }
    assert_eq!(full_id("t_1a2b3c4d", [A, B].into_iter()), Some(A));
    assert_eq!(full_id("t_1a2b3c4d", [A, "t_ff1a2b3c4d"].into_iter()), None);
}

#[test]
fn a_task_link_says_how_its_task_stands() {
    let mut known = known();
    known.stands(A, "✓");
    let show = |text: &str| sanitize(text, &known);
    assert_eq!(
        show("Fix login and [the page](captain://task/t_1a2b3c4d), [other](https://a.b)"),
        format!(
            "[✓ Fix login](captain://task/{A}) and [✓ the page](captain://task/t_1a2b3c4d), [other](https://a.b)"
        )
    );
    // Not known, or in a code block: as written.
    for text in [
        "[gone](captain://task/t_0000dead)",
        "```\n[x](captain://task/t_1a2b3c4d)\n```",
    ] {
        assert_eq!(show(text), text);
    }
}
