#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;

fn decision(options: &[&str], text: &str, code: &str) -> Block {
    let mut keys = vec!["怎么标？".to_owned()];
    keys.extend(options.iter().map(|o| (*o).to_owned()));
    Block {
        place: Place::Decision(0),
        text: text.into(),
        drawings: String::new(),
        code: code.into(),
        keys,
    }
}

#[test]
fn an_option_in_other_words_reads_so_and_is_named_once() {
    let was = decision(&["大写文字，并排到最前"], "**大写文字，并排到最前**\n", "");
    let now = decision(&["写已过期，并排到最前"], "**写已过期，并排到最前**\n", "");
    assert_eq!(gone(&was, &now), ["这里原来写的是「大写文字，并排到最前」"]);
    // It is still there to choose: the plan goes with another one now.
    let now = decision(
        &["写已过期，并排到最前", "大写文字，并排到最前"],
        "**写已过期，并排到最前**\n",
        "",
    );
    assert_eq!(gone(&was, &now), ["原来选的是「大写文字，并排到最前」"]);
}

#[test]
fn folded_code_is_told_of_but_not_shown() {
    let was = decision(&["甲"], "Why: 一样\n", "```\ndue soon: 2\n```");
    let now = decision(&["甲"], "Why: 一样\n", "```\n快到期：2\n```");
    assert!(!was.same(&now));
    assert_eq!(gone(&was, &now), ["「看代码的区别」里的代码和原来不一样"]);
}

#[test]
fn only_the_sentences_that_went_are_shown() {
    let now = "现在：工具有四个命令。提示是中文。";
    let gone = |was: &str| sentences_gone(was, now);
    assert_eq!(
        gone("现在：工具有四个命令。提示是英文。").unwrap(),
        "现在：…提示是英文。"
    );
    assert_eq!(
        gone("现在：只有两个。提示是中文。").unwrap(),
        "现在：只有两个。…"
    );
    assert_eq!(sentences_gone("6. 测试通过", "7. 测试通过"), None);
    assert!(sentences_gone("3.5 秒", "4.5 秒").is_some());
    // Only added to, or in another order: nothing went.
    assert_eq!(gone("现在：工具有四个命令"), None);
    assert_eq!(gone("提示是中文。工具有四个命令。"), None);
}

#[test]
fn a_task_shows_the_sentences_that_went_too() {
    let change = Change {
        kind: Kind::Edited,
        what: String::new(),
        task: Some("t".into()),
        lines: vec![
            (Mark::Removed, "加日期。写英文。".into()),
            (Mark::Added, "加日期。写中文。".into()),
            (Mark::Note, "effort：低 → 高".into()),
        ],
    };
    let spots = spots(&[], &[], &[change]);
    assert_eq!(spots[0].was, ["…写英文。", "effort：低 → 高"]);
}
