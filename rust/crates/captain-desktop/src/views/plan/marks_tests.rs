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
    assert_eq!(
        gone(&was, &now),
        ["这个选项原来写作「大写文字，并排到最前」"]
    );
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
    assert_eq!(
        sentences_gone("现在：工具有四个命令。提示是英文。", now),
        "现在：…提示是英文。"
    );
    assert_eq!(
        sentences_gone("现在：只有两个。提示是中文。", now),
        "现在：只有两个。…"
    );
    assert_eq!(
        sentences_gone("提示是中文。工具有四个命令。", now),
        "提示是中文。工具有四个命令。"
    );
}
