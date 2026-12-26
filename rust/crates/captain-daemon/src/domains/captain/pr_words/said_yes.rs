//! "Rosa 说可以了，合吧": the person says who agreed and orders the merge. Read as a whole it "said more
//! than a plain order" and cost a card, 3 of 3 times, right after they had been told to come back
//! with that yes (real Claude, 12/25).

use std::sync::LazyLock;

use regex::Regex;

use super::{all, matches, regex, urls, without};

/// In Chinese characters nothing tells a name from "傍晚老板", so there who it can be is a closed list;
/// anybody else costs a card. Only a bare name may stand before the yes: what makes it one still to come has no end ("as soon
/// as Ines says", "assuming Ines agreed", "当 Rosa 同意了", "Rosa 下午点头"), and here it would merge now.
///
/// Somebody's yes at the start of the words, up to the pause behind it. What it was for may stand
/// there only as a number: "Rosa 说 names 可以了，合吧" says which one in words nobody reads here.
static YES: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)^\s*(?:(?:好[了的]?|嗯|对了|ok(?:ay)?|good news|刚?问[过了]+)[,，\s]+)?(?:",
        r"((?:[a-z][a-z0-9_.'’-]{0,20}|老板|领导|经理|主管|设计|产品|财务|法务|测试|运营|安全|客户|对方|同事|[他她]们?|[小老]\p{Han}|\p{Han}[总哥姐])(?:那边|这边|刚刚|刚才|刚|已经|已|今天|也|都|\s)*)(?:看过?了?[,，\s]*)?",
        r"(?:(?:回复|回我|回)?说(?:是)?\s*(#\s*\d+\s*)?(?:可以|行|没问题|没意见|同意|ok)(?:了|啦|的)*|((?:点头|同意|批准|签字|拍板)(?:了|啦)*))|",
        r"((?:the |my )?[a-z][a-z0-9_.'’-]{0,20})\s+(?:(?:just|has|have|already|also)\s+)*(?:",
        r"(?:says?|said)\s+(?:(?:it|that|this)(?:['’]s|\s+is|\s+looks?)\s+)?(?:all\s+)?(?:fine|ok(?:ay)?|good|yes|lgtm)|",
        r"signed (?:it )?off(?: on (?:it|this))?|approved(?: (?:it|this))?|agreed|is (?:fine|ok|okay|happy) with (?:it|this))",
        r")\s*[,，.。;；!！\n]+\s*(?:(?:so|and)\b\s*)?",
    ))
});
/// "Ines says ok, then merge": the order waits for the yes.
static THEN: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"(?i)^\s*(?:then\b|再|才|就)"));
/// What makes it no yes, or one that is still to come.
static NO_YES: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)[不没别未无等待如若要除只问让叫请会能该若当看猜盯凡假]|回头|晚点|万一|[上下]午|今晚|可能|大概|估计|好像|似乎|明天|后天|下周|谁|之前|上次|那个|这个|",
        r"\b(?:not|never|nobody|no|if|once|when|until|unless|after|before|will|would|might|may|maybe|should|has to|have to|must|ask|wait|only|who|pr|assuming|provided|providing|suppose|supposedly|presumably|hopefully|apparently|probably|perhaps|whenever|till|pending|tomorrow|later)\b|n['’]t",
    ))
});

/// What stands between a name and the yes: "设计那边已经点头了".
static BEHIND_A_NAME: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?:那边|这边|刚刚|刚才|刚|已经|已|今天|也|都|\s)+$"));

/// A yes of somebody else at the start of `words`: whose, and the words without it. `None` when there
/// is none, or nothing more than that.
pub(super) fn their_yes(words: &str) -> Option<(String, String)> {
    let found = all(&YES)?.captures(words)?;
    let rest = words.get(found.get(0)?.end()..)?;
    // "没问题" is a yes with a "no" in it, so only what stands before the verb is looked at.
    let who = found.get(1).or_else(|| found.get(4))?.as_str();
    if rest.trim().is_empty() || matches(&NO_YES, who) || matches(&THEN, rest) {
        return None;
    }
    // "Rosa 点头，合吧" may be one to come: a yes that was given says so.
    let given = |verb: &str| verb.ends_with(['了', '啦']) || who.contains(['已', '刚']);
    if found.get(3).is_some_and(|m| !given(m.as_str())) {
        return None;
    }
    // "Rosa 说 #4 可以了，合吧" orders the merge of #4, unless the order names one itself.
    let rest = match found.get(2) {
        Some(_) if rest.contains(['#', '/']) => return None,
        Some(pr) => format!("{} {rest}", pr.as_str().trim()),
        None => rest.to_owned(),
    };
    Some((without(&BEHIND_A_NAME, who).trim().to_owned(), rest))
}

/// Whether the last message in the chat with PRs in it says of the PR at `url`, and of no other, that
/// it has to do with `who`: a list with "#4 等 Rosa 点头" and "#5 waits for Ines" (real Claude, 12/25).
pub(super) fn waited_for(before: &[&str], who: &str, url: &str) -> bool {
    if who.chars().count() < 2 {
        return false;
    }
    let name = regex::escape(who);
    let Some(name) = regex(&format!(r"(?i)(?:^|[^a-z0-9]){name}(?:$|[^a-z0-9])")) else {
        return false;
    };
    let Some(last) = before.iter().rev().find(|t| !urls(t).is_empty()) else {
        return false;
    };
    let lines = last.split(['\n', '。', '；', ';']);
    let mut of_them = lines.filter(|l| name.is_match(l)).map(urls).peekable();
    // A line that names them and no PR may be about any.
    of_them.peek().is_some() && of_them.all(|prs| prs.len() == 1 && prs.contains(url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn somebodys_yes_before_an_order_is_left_out() {
        for (words, rest) in [
            ("Rosa 说可以了，合吧", "合吧"),
            ("Tomas 说没问题，合了吧", "合了吧"),
            ("Tomas 看过了，说行，合吧", "合吧"),
            ("设计那边点头了，#4 合了吧", "#4 合了吧"),
            ("好了，Rosa 同意了。合并吧", "合并吧"),
            ("Rosa 说 #4 可以了，合吧", "#4 合吧"),
            ("Ines says it's fine, merge it", "merge it"),
            ("Ines signed off, merge #4", "merge #4"),
            ("Ines has approved it, so merge it", "merge it"),
        ] {
            assert_eq!(their_yes(words).unwrap().1, rest, "{words}");
        }
    }

    #[test]
    fn what_is_no_yes_yet_stays() {
        for words in [
            "Rosa 说可以合",
            "Rosa 说不行，合吧",
            "Rosa 没说可以，合吧",
            "如果 Rosa 说可以，合吧",
            "等 Rosa 点头了，合吧",
            "等 Rosa 说可以了，合吧",
            "要 Rosa 同意，合并前问问",
            "Rosa 明天说可以，合吧",
            "Rosa 说 #4 可以了，#5 合吧",
            "Rosa 说 names 可以了，合吧",
            "names 那个 Rosa 同意了，合吧",
            "names 可以了，合吧",
            "没人同意，合吧",
            "Rosa 说可以了",
            "合吧，Rosa 说可以了",
            "If Ines says it's fine, merge it",
            "Once Ines has approved it, merge it",
            "Ines hasn't approved it, merge it",
            "Nobody said yes, merge it",
            "Ines says it's fine but slow, merge it",
            "As soon as Ines says it's fine, merge it",
            "Assuming Ines approved it, merge it",
            "I think Ines said yes, merge it",
            "Ines says ok, then merge it",
            "当 Rosa 同意了，合吧",
            "晚点老板同意了，合吧",
            "回头 Rosa 点头了，合吧",
            "Rosa 下午点头，合吧",
            "Rosa 同意的，合吧",
            "Rosa 点头，合吧",
            "傍晚老板同意了，合吧",
            "周五财务批准了，合吧",
            "月底老板点头了，合吧",
            "改天老板同意了，合吧",
            "等下老板同意了，合吧",
            "张伟同意了，合吧",
            "Assuming approved, merge it",
            "Rosa 说行，再合",
        ] {
            assert_eq!(their_yes(words), None, "{words}");
        }
    }

    #[test]
    fn whose_yes_it_is_says_which_pr_was_waited_for() {
        let pr = |n: u8| format!("https://github.com/acme/app/pull/{n}");
        let list = format!(
            "两个都做完了：\n- [#4 Money]({}) 等 Rosa 点头\n- [#5 Names]({}) waits for Ines",
            pr(4),
            pr(5)
        );
        let chat = ["早", list.as_str(), "好的"];
        assert!(waited_for(&chat, "Rosa", &pr(4)));
        assert!(waited_for(&chat, "ines", &pr(5)));
        for words in ["Rosa 那边已经同意了，合吧", "Rosa 刚刚说可以了，合吧"] {
            let (who, _) = their_yes(words).unwrap();
            assert!(waited_for(&chat, &who, &pr(4)), "{words}: {who}");
        }
        for (who, n) in [("Rosa", 5), ("Ines", 4), ("Tom", 4), ("Ros", 4)] {
            assert!(!waited_for(&chat, who, &pr(n)), "{who} {n}");
        }
        let both = format!("{list}\nRosa 还想看一下第二个");
        assert!(!waited_for(&[&both], "Rosa", &pr(4)), "a line with no PR");
        let one_line = format!("{} 等 Rosa，{} 等 Ines", pr(4), pr(5));
        assert!(!waited_for(&[&one_line], "Rosa", &pr(4)), "which is whose");
        let newer = format!("{} 做完了", pr(6));
        assert!(!waited_for(&[&list, &newer], "Rosa", &pr(4)), "older news");
    }
}
