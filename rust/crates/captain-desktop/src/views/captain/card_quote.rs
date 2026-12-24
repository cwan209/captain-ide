//! What a message that answered a Needs-you card quotes. The daemon quotes the card's English
//! text, for Claude; the person reads what the card said to them (Mac mini 12/23).

use crate::store::model::Ask;
use crate::tf;
use crate::views::asks::daemon_text;

/// The start of a quoted card (`captain/service/answers.rs`), before the task and the text.
const CARD: &str = "> Needs-you card";
/// How the daemon quotes a question whose asker went on without the answer, up to its own words.
const WENT_ON: (&str, &str) = ("went on with “", "”: ");
/// Texts that name their task in quotes; elsewhere a quoted word is not a title.
const NAMED: [&str; 2] = ["Quoll could not start ", "Task "];

/// `asked`, the message's first line, in the app's language; as it was when it quotes no card.
pub fn in_words(asked: &str) -> String {
    let Some((_, card)) = asked
        .strip_prefix(CARD)
        .and_then(|rest| rest.split_once(": "))
    else {
        return asked.to_owned();
    };
    if let Some((went, question)) = card
        .strip_prefix(WENT_ON.0)
        .and_then(|rest| rest.split_once(WENT_ON.1))
    {
        return tf!(
            "> {question}（之前先按「{went}」做了）",
            "> {question} (went on with “{went}” before)"
        );
    }
    // Which kinds and runs reach Captain this way does not matter to the words.
    let ask = Ask {
        kind: "stuck".to_owned(),
        body: card.trim_end_matches('…').to_owned(),
        ..Ask::default()
    };
    let Some(said) = daemon_text::said(&ask) else {
        return format!("> {card}");
    };
    let label = said.label;
    let line = said.text.lines().next().unwrap_or_default();
    let title = NAMED
        .iter()
        .find(|start| captain_protocol::renamed(card).starts_with(**start))
        .and_then(|_| card.split('"').nth(1));
    match title {
        Some(title) => tf!(
            "> {label}「{title}」· {line}",
            "> {label}: “{title}” · {line}"
        ),
        None => format!("> {label} · {line}"),
    }
}

#[cfg(test)]
mod tests {
    use super::in_words;
    use crate::ui::language::set_for_this_thread;

    #[test]
    fn a_quoted_card_reads_as_the_card_did() {
        // As the daemon cuts it, at 400 characters: its end, which the card's words look for, is
        // gone.
        let start = "> Needs-you card of task t_ad09c300: Quoll could not start \"换价格牌\": \"换价格牌\" (t_01a2) has no repository to run in: /w/bakery does not exist. Fix: capi task set t_01a2 --repo <directory under the workspace> --expect-version 1, or --no-repo when the work is not code in a repository (`ca…";
        let ci = "> Needs-you card of task t_9c4af06d: Task t_9c4af06d \"页脚\" passed verification. Its PR needs you: PR acme/app#27: CI failed on 1a2b3c4. An agent already tried to fix it 2 times. Reopen the task and say what to do, or fix the PR yourself.…";
        let comment = "> Needs-you card: PR acme/app#23: new comment by @leo https://github.com/acme/app/pull/23";
        assert_eq!(
            in_words(start),
            "> 启动不了「换价格牌」· 原因：找不到文件夹 /w/bakery，可能被移走或删掉了，放回原处就能继续。"
        );
        assert_eq!(
            in_words(ci),
            "> CI 没过「页脚」· 任务做完了，但 PR #27 的 CI 没过。agent 已经试着修了 2 次。"
        );
        assert_eq!(
            in_words(comment),
            "> PR 有新评论 · PR #23 有 @leo 的新评论。"
        );
        set_for_this_thread(Some(true));
        let english = in_words(start);
        set_for_this_thread(None);
        assert!(english.contains("“换价格牌”"), "{english}");
        assert!(!english.contains("t_"), "{english}");
    }

    /// Real Claude, 12/25: "went on with “…”" stood in English in a Chinese chat.
    #[test]
    fn a_question_that_was_gone_on_with_reads_in_the_apps_language() {
        let quote = "> Needs-you card of task t_1: went on with “按字母”: 怎么排序？";
        assert_eq!(in_words(quote), "> 怎么排序？（之前先按「按字母」做了）");
        set_for_this_thread(Some(true));
        let english = in_words(quote);
        set_for_this_thread(None);
        assert_eq!(english, "> 怎么排序？ (went on with “按字母” before)");
    }

    #[test]
    fn other_quotes_stay() {
        assert_eq!(in_words("> Which database?"), "> Which database?");
        let unknown = "> Needs-you card of task t_1: Something new.";
        assert_eq!(in_words(unknown), "> Something new.");
    }
}
