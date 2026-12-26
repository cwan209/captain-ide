//! Whether the person said that a task's commits go to an open PR. "参考 #6 的写法", "do it like #6" and
//! "start after #6 is merged" name it too, and let an agent push to what may be a colleague's PR. So
//! it is what they want done with the PR that counts, in a shape known here; in doubt they are asked.

use std::sync::LazyLock;

use regex::{Captures, Regex};

/// Stands for the PR in question, and for any other one.
const IT: &str = "§";
const OTHER: &str = "¤";
/// Words typed in the chat rather than the text of a task.
const SHORT: usize = 200;

fn regex(pattern: &str) -> Option<Regex> {
    Regex::new(pattern).ok()
}

static NAMED: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)https://([\w./-]+)/pull/(\d+)|(?:#|\bpr\s*#?)(\d+)"));
/// "#5 和 #6": what is said of the one is said of the other.
static LISTED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(r"(?:¤\s*(?:和|跟|与|及|、|&|and)\s*)+§|§(?:\s*(?:和|跟|与|及|、|&|and)\s*¤)+")
});
static NOT: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)\b(?:no|not|never|without|don['’]?t|leave)\b|不|别|勿|先放|等"));
/// What forbids it, wherever else the PR is named.
static HANDS_OFF: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)\b(?:not|never|don['’]?t)\b.{0,20}\b(?:touch|change|edit|push|modify)\b|\bleave\b.{0,20}\balone\b|",
        r"(?:别|不要|不许|不能|不准|勿).{0,6}(?:动|改|推|碰)",
    ))
});
/// Said of the PR in a later message: its commits go elsewhere, or the person does it.
static NOT_THERE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:别|不要|不|甭)(?:再)?(?:用|往|给)\s*§|§\s*(?:就|先|都)*\s*(?:放|搁|不要了|不用了|关)|§.{0,4}我(?:来|自己)|",
        r"\b(?:don['’]?t|do not|stop) us(?:e|ing)\s+§|§\s+is\s+(?:not|\w+['’]s\b)",
    ))
});
/// A later message that names no PR: nothing is to be pushed, or not to "that PR".
static NO_PUSH: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:别|不要|不许|不能|不准|不用|勿|停)(?:再|先|急着|往|动|碰|用|给|到)*\s*(?:推|[那这]个\s*pr)|[那这]个\s*pr\s*(?:先|就)?(?:别|不要|不用)(?:动|碰|推|了)|",
        r"\b(?:don['’]?t|do not|never|stop|no more)\b.{0,12}\b(?:push(?:ing|es)?|(?:that|this) pr)\b",
    ))
});
/// Another PR was meant.
static OTHER_ONE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)(?:错了?|不对|不是|改成?|换成?|而是)(?:[\s，,。:：]|是|应该|推到?|到)*¤|\b(?:meant?|wrong|instead|oops|sorry)\b.{0,12}¤|¤\s+instead\b",
    )
});
/// A PR of its own after all: "新开一个文件" and "把设置分开成两页" are about the work.
static OWN_AFTER_ALL: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)另外?开(?:一?个|[吧。！!\s]*$)|(?:新开|开个?新|开一个新|单独开|分开).{0,8}\bpr|\b(?:separate|new|another|own) (?:pr|pull request)\b",
    )
});
/// "别推到 main" says nothing about the PR.
static MAIN: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)\b(?:main|master)\b|主分支|主干"));
/// Commits for the PR, or a change of it.
static WORK_ON_IT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        // 加到 #6 里, 推 #6
        r"(?i)(?:加|放|推送?|提交|合|并|补|写|改|塞)(?:到|进|在|入)+\s*§|推\s*§|",
        // 在 #6 上改
        r"^\s*(?:就|都|直接|请|你|还是|继续|接着|帮我)*\s*在\s*§\s*[里上]?面?\s*(?:直接|接着|继续|再|把)*\s*(?:改|加|修|补|继续|做|写|删|去掉)|",
        // 改 #6 的标题栏, 把 #6 做完
        r"(?:改|修|更新|完善|继续做?|做完|处理)(?:一下|改|好|掉)?\s*§\s*(?:$|[里上]?的|[里上]\s*$|[:：（(]|吧|就)|",
        r"把\s*§\s*(?:的\S+?|里的?\S+?)?\s*(?:改|修|做完|补|更新)|",
        // #6 改一下
        r"^\s*§\s*(?:也|再|还?要|就|直接|继续|帮我)*\s*(?:改|修|补|加|更新)|",
        r"§\s*[里上]?的?\s*(?:ci|检查|测试)\s*(?:又|都|还)?(?:挂|红|失败|坏)|(?:解决|解掉|解|处理)(?:一下|掉)?\s*§\s*[里上]?的?\s*(?:冲突|意见|评论)|",
        r"§.{0,20}(?:提|意见|评论|说的).{0,8}(?:改|加|修|处理|照做)|",
        r"\b(?:push|add|put|commit|include|apply|append)\b.{0,60}\b(?:to|on|onto|into|in)\s+(?:the\s+)?§|",
        r"^\W*(?:(?:please|then|just|and|yes|ok)\W+)*(?:fix|update|change|edit|finish|amend|rework|improve|extend|continue)\s+(?:the\s+)?§|",
        r"\b(?:fix|update|change|resolve|address|make (?:the|this|that|these|those|her|his|their) changes?|finish|handle)\b.{1,60}\b(?:in|on|of|from)\s+(?:the\s+)?§",
    ))
});
/// "Marco 刚在 #51 提了一条，照 TA 说的改": the second half is the work, the first says where. The push to
/// #51 was refused, and a card asked again (real Claude, 12/26).
static AS_THEY_SAID: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)§\s*[里上]?面?.{0,6}(?:提|留|写|说|评论|意见)[^§¤，,。;；]{0,10}[，,\s]+(?:你|就|请|帮我|直接)*",
        r"((?:(?:照着?|按照?)\s*(?:ta|他|她|这|那)[^§¤，,。;；]{0,6}(?:说|提|写|意见|评论|要求|意思)的?|(?:照着?|按照?)\s*[这那][个条])\s*(?:去|来)?(?:改|修|补|做|处理|加|弄|办|来)",
        // "照 TA 说的改 #7" and "按那个做首页" are work somewhere else.
        r"(?:一下|一改|[好掉完吧]|就行|就好|就可以)*)\s*(?:$|[，,。;；！!])",
    ))
});
/// They want to see it before it goes anywhere.
static SEE_FIRST: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)先(?:让|给|发)我|\bshow me\b"));
/// The PR is a model, a cause or a point in time, its author did it, or it is a question.
static OTHERWISE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)参考|参照|像|一样|那样|类似|一致|基础|基于|后续|[以之]后|合了|合并[了后]|坏了|引入|带来|后面|用到|撤|回滚|链接|吗|[?？]|",
        r"[改加修补做写更新提交推送](?:了|过)|§\s*[改加修补]的|",
        r"\b(?:like|same|similar|as|based|depends?|depending|builds?|building|links?|references?|refers?|related|identical|compared|",
        r"broke|broken|introduced|caused|came|after|once|since|when|until|revert|copy|match|left|will|what (?:it|is|was))\b",
    ))
});
/// Said in the same message: the work goes elsewhere.
static OWN_PR: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)另开|另外开|新开|开个?新|开一个新|单独开|分开|\b(?:separate|new|another|own) (?:pr|pull request)\b",
    )
});
/// "不另开 PR": it does not, so it goes to the one they name.
static NO_OWN_PR: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:不要?|别|无需|不用|不必)\s*(?:再|给我)?(?:另开|另外开|新开|开个?新|开一个新|单独开|分开)|",
        r"\bno (?:pr|pull request) of (?:its|their|your) own\b|",
        r"\b(?:no|not|without|don['’]?t (?:open|make|create)|instead of) (?:opening )?(?:an? )?(?:separate|new|another) (?:pr|pull request)\b",
    ))
});

fn has(re: &LazyLock<Option<Regex>>, text: &str) -> bool {
    re.as_ref().is_some_and(|re| re.is_match(text))
}

fn own_lines(words: &str) -> impl Iterator<Item = &str> {
    words.lines().filter(|l| !l.trim_start().starts_with('>'))
}

/// Whether the person's `words`, message by message and oldest first, say to work on the PR at `url`. What they quote
/// is not theirs.
pub(super) fn is_named(words: &[String], url: &str) -> bool {
    let Some((repo, number)) = url
        .strip_prefix("https://")
        .and_then(|u| u.split_once("/pull/"))
    else {
        return false;
    };
    let (Some(named), Some(listed)) = (NAMED.as_ref(), LISTED.as_ref()) else {
        return false;
    };
    let is_it = |c: &Captures<'_>| match c.get(1) {
        Some(r) => r.as_str() == repo && c.get(2).is_some_and(|n| n.as_str() == number),
        None => c.get(3).is_some_and(|n| n.as_str() == number),
    };
    let marked = |text: &str| {
        let mark = |c: &Captures<'_>| if is_it(c) { IT } else { OTHER }.to_owned();
        named.replace_all(text, mark).into_owned()
    };
    let clauses = |message: &str| -> Vec<String> {
        own_lines(message)
            .flat_map(|l| l.split_inclusive(['。', '！', '？', '；', '，', ';', '!', '?', ',']))
            .flat_map(|l| l.split(". "))
            .map(|clause| {
                let marked = marked(clause);
                let end = ['。', '！', '；', '，', ';', '!', ',', '.'];
                listed
                    .replace_all(marked.trim_end_matches(end), IT)
                    .into_owned()
            })
            .collect()
    };
    let about_it = |message: &str| -> Vec<String> {
        let all = clauses(message).into_iter();
        all.filter(|c| c.contains(IT)).collect()
    };
    let elsewhere = |message: &str| {
        let own: Vec<&str> = own_lines(message).collect();
        let left = NO_OWN_PR
            .as_ref()
            .map(|re| re.replace_all(&own.join("\n"), " ").into_owned());
        left.is_none_or(|l| has(&OWN_PR, &l))
    };
    let said = |m: &String| {
        let there = own_lines(m).any(|l| has(&NO_OWN_PR, l));
        let wanted =
            |c: &String| (there || has(&WORK_ON_IT, c)) && !has(&NOT, c) && !has(&OTHERWISE, c);
        let as_they_said = |l: &str| {
            let line = marked(l);
            let found = AS_THEY_SAID.as_ref().and_then(|re| re.captures(&line));
            let work = found.and_then(|f| f.get(1).map(|w| w.as_str()));
            work.is_some_and(|w| !has(&NOT, w) && !has(&OTHERWISE, w))
        };
        let held = |l: &str| {
            [&NO_PUSH, &HANDS_OFF, &SEE_FIRST]
                .iter()
                .any(|re| has(re, l))
        };
        let there_too = own_lines(m).any(as_they_said) && !own_lines(m).any(held);
        !elsewhere(m) && (there_too || about_it(m).iter().any(wanted))
    };
    let forbids = |m: &String| about_it(m).iter().any(|c| has(&HANDS_OFF, c));
    // "推到 #6", then "算了，另开一个 PR": what the task made later still went to #6, which nobody
    // asked for any more. In doubt it does not.
    let undoes = |m: &String| {
        // The approved text of a task tells its agent "do not push" too: Quoll does.
        let is_short = m.chars().count() <= SHORT;
        let plain =
            |c: &String| is_short && !c.contains(['§', '¤']) && has(&NO_PUSH, c) && !has(&MAIN, c);
        let own: Vec<&str> = own_lines(m).collect();
        (elsewhere(m) && own.iter().any(|l| has(&OWN_AFTER_ALL, l)))
            || has(&OTHER_ONE, &marked(&own.join("\n")))
            || clauses(m).iter().any(|c| plain(c) || has(&NOT_THERE, c))
    };
    // The newest that says either: "别动 #6" was for good, also after a "推到 #6" on the card that asked.
    let newest = (words.iter().rev()).find(|m| forbids(m) || said(m) || undoes(m));
    newest.is_some_and(|m| said(m) && !forbids(m))
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://github.com/acme/app/pull/6";

    fn named(words: &[&str]) -> bool {
        let words: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
        is_named(&words, URL)
    }

    #[test]
    fn what_they_want_done_with_the_pr_counts() {
        for words in [
            "把 Dana 说的加到 #6 里，不另开 PR",
            "Dana 在 #6 提的要改",
            "不要开新的 PR，直接改 #6",
            "#6 的 CI 挂了，修一下",
            "解决 #6 的冲突",
            "把提交推到 #5 和 #6",
            "Add her wish to PR 6",
            "Fix https://github.com/acme/app/pull/6 please",
            "Address Dana's comments on #6",
            "Push them to #6",
            "推到 #6",
            "Say hi in #6 too, no PR of its own",
            "Marco 刚在 #6 提了一条，照 TA 说的改",
            "Dana 在 #6 上留了评论，按她的意见改一下",
            "Selma 给 #6 留了个意见，按那个来",
            "Judith 在 #6 留了句话，按 TA 的意思弄好",
        ] {
            assert!(named(&[words]), "{words}");
        }
        for words in [
            "",
            "加一段说明",
            "照 #60 那样做",
            "Fix https://github.com/acme/api/pull/6",
            "别动 #6",
            "先不管 #6",
            "> 能推到 #6 吗？\n另开一个 PR",
            "Leave #6 alone",
            "> 要把提交推到 #6 吗？\n先放着",
            "参考 #6 的写法。别改 #6",
            "Marco 在 #6 提了一条，照 TA 说的改，先别推",
            "Marco 在 #6 提了一条，照 TA 说的改，另开一个 PR",
            "Marco 在 #7 提了一条，照 TA 说的改",
            "Marco 在 #6 提了一条，别照 TA 说的改",
            "Marco 在 #6 提了一条，照 #7 那样改",
            "Marco 在 #6 提了一条，照 TA 说的改吗？",
            "Marco 在 #6 提了一条，照 TA 说的改 #7",
            "Ana 在 #6 说了做法，按那个做首页",
            "Marco 在 #6 提了方案，按他的意思做，别碰他的 PR",
            "Marco 在 #6 提了一条，照 TA 说的改，改好先给我看看",
            "Dana 在 #6 写了步骤，照她写的改 README",
            "Marco 在 #6 提了命名规则，照那个改我们的接口",
        ] {
            assert!(!named(&[words]), "{words}");
        }
    }

    /// Every one of these let an agent push to #6.
    #[test]
    fn a_pr_that_is_only_mentioned_gets_no_commits() {
        for words in [
            "参考 #6 的写法加一个表格",
            "在 #6 的基础上做下一步",
            "#6 合了以后再做这个",
            "#6 把菜单弄坏了，修一下",
            "#6 改了菜单",
            "Rosa 在 #6 里做了页眉，你做页脚",
            "解决 #6 里提的问题，另开一个 PR",
            "把 #6 的测试搬过来",
            "要不要推到 #6？",
            "Do it like #6",
            "Add a page similar to #6",
            "Start after #6 is merged",
            "#6 broke the menu, fix it",
            "Rosa will push her part to #6",
            "Address #6 in a separate PR",
            "照 #6 那样做，不另开 PR",
        ] {
            assert!(!named(&[words]), "{words}");
        }
    }

    #[test]
    fn a_later_yes_counts_beside_an_earlier_own_pr() {
        assert!(named(&["修页脚，另开一个 PR", "推到 #6"]));
        assert!(!named(&["推到 #6", "别动 #6"]));
        assert!(named(&["别动 #6", "推到 #6"]));
        assert!(!named(&["推到 #6", "别动 #6", "#6 合了以后再做"]));
    }

    #[test]
    fn a_change_of_mind_need_not_name_the_pr() {
        for later in [
            "算了，另开一个 PR 吧",
            "还是单独开一个 PR 吧",
            "别往那个 PR 上推",
            "改主意了，不要动那个 PR",
            "先别推",
            "这个 PR 先别动",
            "新开一个 PR 吧",
            "打错了，是 #7",
            "改推到 #7",
            "#6 先放着",
            "不要用 #6 了",
            "#6 我自己弄",
            "actually, use a new PR",
            "don't push there",
            "sorry, I meant #7",
            "#6 is Ana's, open a new one",
        ] {
            assert!(!named(&["推到 #6", later]), "{later}");
            assert!(named(&["推到 #6", later, "还是推到 #6"]), "{later}");
        }
        for later in [
            "谢谢",
            "标题写短一点",
            "再加一个测试，别改接口",
            "不用另开 PR",
            "别推到 main",
            "#7 的标题改短一点",
            "#7 是做什么的？",
            "把按钮换成红色",
            "新开一个文件放工具函数",
            "把设置分开成两页",
            "no need for a new test",
        ] {
            assert!(named(&["推到 #6", later]), "{later}");
        }
        assert!(named(&["推到 #6，别推到 main"]));
        let brief = format!("{} Do not push: Quoll does.", "Add the footer. ".repeat(20));
        assert!(named(&["推到 #6", &brief]));
    }
}
