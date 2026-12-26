//! "合了吧，有冲突就先解决": what an order to merge may say about conflicts.

use std::sync::LazyLock;

use regex::Regex;

use super::several::{prs_by_number, several};
use super::{
    Action, NUMBER, URL, all, is_plain, matches, own_lines, regex, replaced, spaced, urls, without,
};

/// Only what to do about them. "Solve it or leave it" and "解决不了就算了" leave words over, and those
/// make it no plain order.
static SOLVE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:如果|要是|若)?还?有(?:合并)?冲突(?:的话)?[，, ]*(?:你|就|请|先|自己|直接)*(?:解决|处理|修|解)(?:一下|掉|好|了)?[，, ]*(?:(?:之?后)?再)?|",
        r"(?:还?有)?冲突(?:的话)?(?:就|都|由|让|请)*你(?:来|去|先|自己|看着)*(?:解决|处理|搞定|修|解)(?:一下|掉|好|就行|就好|吧)?|",
        r"解(?:决)?完(?:了|之?后)?(?:就|再)?(?:接着|继续)合并?|",
        r"(?:你|请|先|自己)*(?:把冲突|解决冲突|处理冲突)(?:解决|处理)?(?:一下|掉|好|了)?[，, ]*(?:然后)?(?:(?:之?后)?再)?|",
        r"\b(?:and |but )?if (?:there (?:is|are)|there['’]s|it has|they have) (?:an?y? )?(?:merge )?conflicts?,? (?:please |just |first )*(?:resolve|fix|solve) (?:it|them|those|that)\b(?: first)?|",
        r"\b(?:and |then |but )?(?:please )?(?:resolve|fix|solve) (?:any |the |all )?(?:merge )?conflicts?\b(?: first)?(?: if (?:there are )?any\b)?(?:,? (?:and )?then\b)?",
    ))
});

/// That nobody has to ask them again. "三个都合了吧，有冲突就解掉，不用再问我" was refused, and so it was
/// asked about (real Claude, 12/25).
static UNASKED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:就|都)?(?:不用|不必|不需要|无需|别|不要)\s*再?(?:来|回来)?(?:问我|找我确认|跟我确认|和我确认|问|确认)了?(?:[，, ]|$|[。；;！!\n])|",
        r"\b(?:and |then )?(?:no need to|you (?:do not|don['’]?t) (?:need|have) to|(?:do not|don['’]?t)) (?:ask|check with) (?:me )?(?:again|first)?\b",
    ))
});

/// `words` without these two, where the order is to merge.
pub(super) fn without_solving(words: &str, action: Action) -> String {
    if action == Action::Merge {
        without(&UNASKED, &without(&SOLVE, words))
    } else {
        words.to_owned()
    }
}

/// "四个都合了，冲突你处理" orders it: of PRs that are merged nobody says what to do about conflicts. One
/// with "合了" alone may be a report, and this was read as one (real Claude, 12/26).
pub(super) fn as_order(words: &str, action: Action) -> String {
    static ALL_MERGED: LazyLock<Option<Regex>> =
        LazyLock::new(|| regex(r"(都合并?了)(\s*(?:[，,。；;！!\n]|$))"));
    if action == Action::Merge && says_to_solve(words) {
        replaced(&ALL_MERGED, words, "$1吧$2")
    } else {
        words.to_owned()
    }
}

/// Whether the person said to solve conflicts first: the solution is then what they asked for, and
/// needs no new word (real Claude, 12/25: "#8 也合了吧，有冲突就先解决" was asked about again).
#[must_use]
pub fn says_to_solve(words: &str) -> bool {
    all(&SOLVE).is_some_and(|r| r.is_match(&own_lines(words)))
}

/// Whether the person tells Quoll in `words` to solve the conflicts of the PR at `url`, and names no
/// other one there.
#[must_use]
pub fn solves_only(words: &str, url: &str) -> bool {
    let own = own_lines(words);
    let ours = url.rsplit('/').next().unwrap_or_default();
    let named = urls(&own);
    let numbers = prs_by_number(&without(&URL, &own));
    let only = named.iter().all(|u| u == url)
        && numbers.iter().all(|n| n == ours)
        && !(named.is_empty() && numbers.is_empty());
    // "有冲突你解决吗？" asks; so may "能不能".
    let asks = own.contains(['?', '？', '吗']);
    let marked = replaced(&NUMBER, &replaced(&URL, &own, " § "), " § ");
    let wants_a_look = matches(&LOOK_FIRST, &without(&UNASKED, &marked));
    only && !asks && !wants_a_look && matches(&TOLD_TO, &marked)
}

/// The conflicts of the PR, which is "§" here, and that Quoll is to solve them, with nothing else in
/// that clause. "#41 先别解决冲突", "Rosa 会解决 #41 的冲突" and "#41 没有冲突，先处理一下评论" have the words
/// too, and let a task push to #41 (exploratory TQ132, 12/26).
static TOLD_TO: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?im)(?:^|[，,。；;！!])\s*(?:(?:那|就|也|请|麻烦|帮我|帮忙|你|先|直接|如果|要是|若|§|的|又|[那这]?[边个]|(?:跟|和|与)\s*(?:main|master|主分支|主干)\s*)\s*)*(?:",
        r"还?有(?:合并)?冲突(?:的话|了)?[，, ]*(?:你|就|也|都|请|先|自己|直接|由|让|来|去|帮我)*(?:解决|处理|搞定|修|解)|",
        r"(?:合并)?冲突(?:的话)?(?:就|都|也|由|让|请|先|直接)*你(?:来|去|先|自己|直接|看着)*(?:解决|处理|搞定|修|解)|",
        r"(?:解决|处理|解掉|解)(?:一下|掉)?\s*(?:§\s*[里上]?的?\s*)?(?:合并)?冲突|",
        r"把\s*(?:§\s*[里上]?的?\s*)?(?:合并)?冲突(?:都|先|直接|给)*(?:解决|处理|搞定|修|解)",
        r")(?:一下|掉|好|吧|就行|就好)*\s*(?:(?:之?后)?再(?:合并?|说)?\s*)?(?:$|[，,。；;！!])|",
        r"(?:^|[.;!,:])\s*(?:(?:and|then|but|please|just|yes|ok|first|on|in|for|§|if (?:there (?:is|are)|there['’]s|it has) (?:an?y? )?(?:merge )?conflicts?)[\s,:]+)*",
        r"(?:resolve|fix|solve|handle)\s+(?:(?:any|the|all|its|merge|§['’]s)\s+)*(?:conflicts?|them|it|those)(?:\s+(?:in|on|of|for)\s+(?:pr\s*)?§)?",
        r"(?:\s+(?:first|yourself|if there are any))*\s*(?:$|[.,;!])",
    ))
});

/// They want to see or say something before it goes there.
static LOOK_FIRST: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:别|不要|不用|先不|不准|不许)\S{0,4}推|推\S{0,4}[之以]?前|先\S{0,3}(?:问|告诉|通知|给)我|问过我|等我|让我(?:先)?看|我(?:先|来|要)看|",
        r"\b(?:(?:don['’]?t|do not|not) push|before (?:you )?push|(?:ask|tell|show) me|let me|wait)\b",
    ))
});

/// Whether `later`, written after they left the conflicts of the PR at `url` to Quoll, may keep Quoll
/// off that PR: they or somebody else solve them, or nothing is to go there. None of it is about
/// merging, which is what `undoes_green` looks for.
#[must_use]
pub fn keeps_off(later: &str, url: &str) -> bool {
    static KEEPS_OFF: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)冲突\s*(?:就|还是|先|也|都|让|由)*\s*(?:我|别|不|放|留)|(?:我|他|她|[a-z]\w+)\s*(?:自己|来|去|会|在|已经|正在|先)+\s*(?:解决|处理|解|弄|搞定|修)|",
            r"(?:别|不要|不用|不必|不许|先不)\s*(?:再|去|自己|往|急着)*\s*(?:解决?|处理|推|动|碰)|(?:别|不要|不用).{0,4}[那这]个\s*pr|[那这]个\s*pr.{0,4}(?:别|不要|不用|放)|",
            r"另外?开|(?:新开|开个?新|开一个新|单独开).{0,6}pr|",
            r"\b(?:don['’]?t|do not|stop|never|no need to)\b.{0,12}\b(?:solv|resolv|fix|push|touch)|\b(?:i|we|he|she|they|[a-z]+)(?:['’]ll| will|['’]m| am| is|['’]s)\b.{0,12}\b(?:solv|resolv|fix|handl)|",
            r"\bleave (?:it|that|this)(?: pr| one)?(?: alone)?\b|\b(?:separate|new|another|own) (?:pr|pull request)\b|\bpr of its own\b|\bmyself\b",
        ))
    });
    let own = own_lines(later);
    let ours = url.rsplit('/').next().unwrap_or_default();
    let named = prs_by_number(&own);
    (named.is_empty() || named.contains(ours)) && matches(&KEEPS_OFF, &own)
}

/// Whether `words` say to merge now and to solve what is in the way, and nothing else.
#[must_use]
pub fn merges_and_solves(words: &str) -> bool {
    let words = &as_order(words, Action::Merge);
    let left = spaced(&without_solving(&own_lines(words), Action::Merge));
    let left = several(&left).map_or(left, |(words, _)| words);
    says_to_solve(words) && Action::Merge.asked_for(&left) && is_plain(&left, Action::Merge)
}

/// Whether the card `question` told the person that conflicts are solved on the way, without asking
/// them again: their yes is one to that too. A card said so, and they were asked again after the click
/// (real Claude, 12/25).
#[must_use]
pub fn promises_to_solve(question: &str) -> bool {
    static GOES_ON: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(
            r"(?i)(?:接着|继续)合|不(?:会|用|必)?再(?:来|另外|单独|额外|另)*(?:问|找)你|\b(?:without asking|(?:won['’]t|will not|not) ask you)\b",
        )
    });
    static ASKS: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(
            r"(?i)问你|找你|再点|要你再|你再|等你|\bask you\b|\byour (?:yes|ok|okay|word|click)\b|\bclick again\b",
        )
    });
    static NO_ASKING: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(
            r"(?i)不(?:会|用|必)?再(?:来|另外|单独|额外|另)*(?:问|找)你|\b(?:without asking you|(?:won['’]t|will not|not) ask you)\b",
        )
    });
    // Quoll speaks of itself on a card: "如果有冲突，我先解决再合，不再问你" was not known, and neither
    // was the sentence its own hint gives in English (real Claude, 12/26). Said by the person it
    // means that they solve them.
    static BY_QUOLL: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(
            r"(?i)(冲突(?:的话)?[，, ]*)(?:由?我|quoll)(?:会|来|就)*|(\bconflicts?,? )(?:i|quoll)(?:['’]ll| will)? ",
        )
    });
    let mine = |r: &Regex| r.replace_all(question, "$1$2").into_owned();
    let question = &all(&BY_QUOLL).map_or_else(|| question.to_owned(), mine);
    let asks = all(&ASKS).is_none_or(|r| r.is_match(&without(&NO_ASKING, question)));
    says_to_solve(question) && !asks && all(&GOES_ON).is_some_and(|r| r.is_match(question))
}

#[cfg(test)]
mod tests {
    use super::super::takes_back;
    use super::super::tests::{PR, ok};
    use super::{
        Action, keeps_off, merges_and_solves, promises_to_solve, says_to_solve, solves_only,
    };

    #[test]
    fn the_conflicts_of_one_pr() {
        for words in [
            "#41 能合的话给我张卡片，有冲突你直接解决，别再问我",
            "#41 有冲突就先解决",
            "resolve any conflicts in #41",
            "#41 的冲突你解决一下",
            "#41 又有冲突了，解决一下",
            "#41 跟 main 有冲突，你解决一下",
            "解决 #41 的冲突",
            "帮我把 #41 的冲突解决掉",
            "please fix the merge conflicts in #41",
            "#41: if there are conflicts, fix them",
        ] {
            assert!(solves_only(words, PR), "{words}");
        }
        for words in [
            "有冲突你直接解决",
            "#42 有冲突你解决",
            "#41 和 #42 有冲突你解决",
            "#41 有冲突你解决吗？",
            "#41 有冲突，我来解决",
            "#41 有冲突你别管",
            "#41 能合的话给我张卡片",
            "> #41 有冲突你解决\n先放着",
            "#41 先别解决冲突",
            "#41 不用解决冲突了，我关掉",
            "Rosa 会解决 #41 的冲突",
            "#41 我来解决冲突",
            "#41 有冲突，解决好了",
            "#41 的冲突你解决了，谢谢",
            "#41 没有冲突，先处理一下评论",
            "#41 有冲突你解决，推之前给我看",
            "#41 有冲突你解决，先别推",
            "加一个能解决冲突的页面，参考 #41",
            "don't resolve the conflicts in #41",
            "I'll resolve the conflicts in #41",
            "Rosa will resolve the conflicts in #41",
            "#41 shows how to resolve conflicts",
            "resolve the conflicts in #41, but ask me before you push",
        ] {
            assert!(!solves_only(words, PR), "{words}");
        }
    }

    #[test]
    fn what_keeps_quoll_off_the_pr() {
        for words in [
            "冲突我自己解决",
            "还是我来解决",
            "Rosa 已经在解决了",
            "先别推",
            "不要动那个 PR",
            "另开一个 PR",
            "#41 别动",
            "I'll solve the conflicts myself",
            "don't push there",
            "leave that PR alone",
            "Open a PR of its own",
        ] {
            assert!(keeps_off(words, PR), "{words}");
        }
        for words in [
            "谢谢",
            "再加一个搜索框",
            "#42 别动",
            "把标题改短一点",
            "add a search box",
            "推到 #41",
            "#41 有冲突你解决",
        ] {
            assert!(!keeps_off(words, PR), "{words}");
        }
    }

    #[test]
    fn a_card_may_promise_to_solve_conflicts() {
        // The two cards of the real run.
        let promised = "合并 #3、#12 和 #7 这三个 PR 吗？\n按这个顺序合。中途有冲突就先解掉，解完接着合，不再问你。你已经在聊天里说过要合，但合并命令认不出那句话指哪三个，所以要在这里点一次。";
        let warned = "合并 #8、#9 和 #11 这三个 PR 吗？\n#9 有冲突，先解完\n按这个顺序合。解冲突会加新的提交，那之后合并命令可能还要你为那个 PR 再点一次。";
        assert!(promises_to_solve(promised));
        assert!(promises_to_solve(
            "Merge #3 and #7? If there are conflicts, resolve them first, without asking you again."
        ));
        for q in [
            "合并 #2、#3 和 #4 吗？\n#4 在 #3 之后合。\n如果有冲突，我先解决再合，不再问你。",
            "合并 #3 吗？有冲突的话我会先解掉，接着合。",
            "把这三个 PR 合了吗？有冲突我先解掉，补齐后的那一份也是 tuple，不再另外问你。",
            "Merge #2 and #3? If there are conflicts, I resolve them first, without asking you again.",
            "Merge #3? If there are conflicts, I'll fix them first. I won't ask you again.",
        ] {
            assert!(promises_to_solve(q), "{q}");
        }
        for q in [
            "合并 #3 吗？有冲突的话我先解决，解完再问你。",
            warned,
            "合并 #3 吗？",
            "合并 #3 吗？有冲突就先解决，解完再问你。",
            "合并 #3 吗？有冲突就先解决，解完接着合，要是解不好再来找你。",
            "合并 #3 吗？没有冲突，不再问你。",
            "Merge #3? If there are conflicts, resolve them first, then I ask you again.",
        ] {
            assert!(!promises_to_solve(q), "{q}");
        }
    }

    /// The order of the real run.
    #[test]
    fn nobody_has_to_ask_again() {
        let chat = [format!("{PR} is ready")];
        let chat = [chat[0].as_str()];
        for words in ["合了吧，不用再问我了", "merge 41, no need to ask me again"] {
            assert!(ok(words, &chat, Action::Merge, None), "{words}");
            assert!(!takes_back(words, Action::Merge), "{words}");
        }
        for words in [
            "不用再问我",
            "41 先别合，不用再问我",
            "合并 41 前别问我以外的人",
        ] {
            assert!(!ok(words, &chat, Action::Merge, None), "{words}");
        }
    }

    #[test]
    fn an_order_may_say_to_solve_conflicts_first() {
        let chat = [format!("{PR} is ready")];
        let chat = [chat[0].as_str()];
        for words in [
            "#41 也合了吧，有冲突就先解决",
            "合并 41，如果有冲突的话你先解决一下",
            "41 有冲突就先处理掉再合并",
            "先解决冲突再合并 41",
            "合了吧，要是有合并冲突就直接解决",
            "merge 41, and resolve any conflicts first",
            "Merge it. If there are conflicts, fix them first",
            "fix the merge conflicts, then merge 41",
            "41 合了吧，有冲突就解掉，不用再问我",
        ] {
            assert!(ok(words, &chat, Action::Merge, None), "{words}");
            assert!(says_to_solve(words), "{words}");
            assert!(!takes_back(words, Action::Merge), "{words}");
        }
        for words in [
            "41 有合并冲突，处理一下",
            "先解决冲突",
            "解决 41 的冲突",
            "合并 41，有冲突就先别合",
            "合并 41，有冲突就先解决，解决不了就算了",
            "合并 41，有冲突就先问我",
            "fix the merge conflicts on 41",
            "resolve conflicts, then ask me",
            "merge 41 if there are no conflicts",
            "merge 41, if there are conflicts leave it",
        ] {
            assert!(!ok(words, &chat, Action::Merge, None), "{words}");
        }
        assert!(!says_to_solve("合了吧") && !says_to_solve("> 有冲突就先解决\n合了吧"));
        assert!(!says_to_solve("合并 41，有冲突就先别合"));
        assert!(!says_to_solve("合并 41，有冲突我先解决"), "they do it");
    }

    #[test]
    fn who_solves_them_may_be_said_in_other_words() {
        let four = [41, 42, 43, 44].map(|n| format!("https://github.com/acme/site/pull/{n}"));
        let chat = [four.join(" ")];
        let chat = [chat[0].as_str()];
        for words in [
            // The order of the real run.
            "四个都合了，冲突你处理",
            "四个都合了，有冲突就解掉",
            "都合了吧，冲突你来解决",
            "全部合并，冲突你自己解决一下",
        ] {
            assert!(ok(words, &chat, Action::Merge, None), "{words}");
            assert!(says_to_solve(words) && merges_and_solves(words), "{words}");
        }
        for words in [
            "四个都合了",
            "四个都合了，冲突我处理",
            "四个都合了吗，冲突你处理",
            "四个都合了，冲突你处理了吗",
            "三个都合了，冲突你处理",
            "冲突你处理",
            "先别合，冲突你处理",
            "四个都合了，冲突你处理完我再看",
        ] {
            assert!(!ok(words, &chat, Action::Merge, None), "{words}");
        }
    }
}
