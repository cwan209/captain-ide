//! An order to merge a PR that Quoll itself opened, in the person's everyday words. The strict
//! reading ([`super::refusal`]) knows what an order looks like and refuses any other word: "#6 合了，
//! 接着合 #7", "#4 想好了，合了吧" and "把 Waiting 那个 PR 合掉" each cost a needless card (real Claude,
//! 12/25). For a PR of Quoll's own, in a repository it works in, it is enough that the person names
//! that PR, says to merge it, and says nothing that could hold it up. Nobody else's words count here
//! either, and a PR that somebody else opened is never read this way.

use std::sync::LazyLock;

use regex::Regex;

use super::several::count_beside;
use super::{
    ACTIONS, Action, BARE, FILLER, NOT, NUMBER, PRAISE, Said, URL, all, matches, regex, replaced,
    reports, spaced, urls, without,
};

/// What makes a sentence with "merge" in it a question, a condition, a report, a later time or a
/// task for somebody.
pub(super) static SPOILS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)\b(?:if|once|when|whenever|after|before|unless|until|till|tomorrow|tonight|today|(?:mon|tues|wednes|thurs|fri|satur|sun)day|",
        r"next week|who|how|why|what|where|should|would|could|can|may|might|will|let me|i['’]ll|my|myself|",
        r"fix|tests?|checks?|green|pass(?:es)?|ask|tell|fail(?:s|ed)?|conflicts?|into|already|has|was|were|been|merge of|to merge|needs?|says?|said|revert|change|rebase|retarget|rename)\b|",
        r"吗|呢|么|谁|哪|怎|为啥|如果|要是|除非|万一|只要|以后|之后|时候|明天|今晚|晚上|下周|周[一二三四五六日末]|下午|早上|一会|待会|完了|好了\s*(?:就|合)|就绪|",
        r"绿|通过|修|改|测|试试|问问|让|自己|我[来去合先]|说|后|告诉|通知|被|刚|失败|冲突|已经|会|能|可以|到|合并的|~~|",
        // "#5 之前的" are others than #5.
        r"#\s*\d+\s*(?:[之以]前|以[上下内]|之内|往[前后上下])",
    ))
});
/// The merge is of something else: "#41 合并一下 main" brings the branch up to date, and "把 #41 的两个
/// 按钮合并" changes the page. Both merged the PR (exploratory TQ118, 12/25).
static OF_SOMETHING_ELSE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)\b(?:main|master|trunk|develop|upstream|origin|base|branch(?:es)?|commits?|code|besides)\b|",
        r"\b(?:in|on|from|with)\s*(?:#|prs?\b)?\s*#?\d|主干|主线|主分支|分支|上游|最新|代码|提交|函数|文件|重复|",
        r"合并?\s*#?\d+\s*行|合(?:并)?成|#?\d+\s*(?:里|中|上|的\s*(?:[^\sp]|p[^r]))",
    ))
});
/// Where the PR goes anyway, and so nothing else: "把 #41 合进 main".
static INTO_MAIN: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)合并?(?:进|到|入|回)去?\s*(?:main|master|主干|主线|主分支)\b"));
/// What may stand in one part of a sentence with "merge" and the PR, beside [`super::FILLER`]. The
/// person speaks freely in the parts around it; here any other word may be what is to be merged:
/// "#41 表格的两列合并", "merge the two tables in #41".
static BESIDE_IT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)\b(?:the|all of|so|then|next|first|too|also|as well|go ahead|directly|finally)\b|也|接着|然后|再|就|还是|赶紧|赶快|掉|进?去|所以|最后|按照?|嗯|行|了|啦",
    )
});
/// A guess that it is merged already ("#41 应该合了吧"), or what speaks against it ("#41 有 bug").
static DOUBTS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)该|大概|估计|可能|好像|似乎|差不多|早|又|快\s*合|自动|昨|有点|问题|毛病|坏|错|\b(?:bugs?|broken|wrong|issues?|problems?|should|probably|maybe)\b",
    )
});
/// It stays open, or is somebody's to look at first. "#41 留着，都合了吧" merged #41, and "合之前问我" and "Rosa
/// 看过再合" beside a list held up none of it (8582 made-up sentences, 12/26).
static KEPT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)留(?:[^言意神]|$)|放着|除|例外|看过\s*(?:就|才)?\s*合|合并?(?:之|以)?前|的话|",
        r"\b(?:waits?|waiting|keep|leave|hold|skip|except|stays?|belongs?|for (?:now|later))\b",
    ))
});
/// What makes the rest of its sentence wait, also when it stands with another PR: "如果 #42 没冲突，#41
/// 就合了吧".
static WAITS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)\b(?:if|once|when|whenever|after|before|unless|until|till)\b|如果|要是|除非|万一|只要|一旦|等[^等一下吧]|之后|以后",
    )
});
/// Several PRs, each merged by itself.
static EACH: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(r"(?i)都|顺序|依次|挨个|逐个|\b(?:all|both|each|in order|one by one)\b")
});
/// Between the parts of a sentence.
const PARTS: [char; 2] = [',', '，'];
const ENDS: [char; 7] = ['.', '。', ';', '；', '!', '！', '\n'];

/// `words` with the number of an open PR where the person calls it by words of its title: "Waiting
/// 那个 PR", "the Waiting PR". Only when one open PR alone has them.
pub(super) fn numbered(words: &str, said: &Said<'_>) -> String {
    static CALLED: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(^|[\s,，.。;；!！\n把将]|\b(?:merge|the)\s)\s*([^\s,，.。;；!！\n#把将][^,，.。;；!！\n#把将]*?)\s*",
            r"(?:(?:的?那个|的?这个|的)\s*(?:prs?\b|pull requests?\b)?|(?:prs?|pull request|one)\b)",
        ))
    });
    // All they wrote, and nothing between the name and the order. Not "按钮合并吧", which may ask for a
    // change of the buttons, nor "Rosa 合吧", which leaves it to Rosa.
    static ONLY: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(r"^\s*(?:把|那)?\s*([^\s,，.。;；!！?？#]+)\s*(合了吧|合掉吧|合进去吧)[\s。!！]*$")
    });
    let Some(called) = all(&CALLED) else {
        return words.to_owned();
    };
    // One of another repository may have the same number.
    let short = |url: &String| match url.rsplit('/').next() {
        Some(number) if said.open.contains(url) => format!("#{number}"),
        _ => url.clone(),
    };
    let of = |name: &str| {
        let name = super::squeezed(name).to_lowercase();
        // One letter is in nearly every title.
        if name.chars().count() < 2 {
            return None;
        }
        let mut hits = (said.titles.iter())
            .filter(|(_, t)| super::squeezed(t).to_lowercase().contains(&name))
            .map(|(url, _)| url);
        let url = hits.next()?;
        hits.next().is_none().then_some(url)
    };
    // "网站合了吧" was refused with one PR open, right after "say so and I merge it" (real Claude, 12/26).
    if let Some(c) = all(&ONLY).and_then(|r| r.captures(words))
        && !matches(&DOUBTS, &c[1])
        && let Some(url) = of(&c[1]).or_else(|| the_only_one(&c[1], said))
    {
        return format!("{} {}", short(url), &c[2]);
    }
    let named = called.replace_all(words, |c: &regex::Captures<'_>| {
        // "merge the Waiting PR": the words before the name are none of it.
        let whole = c[2].trim();
        let words: Vec<&str> = whole.split(' ').collect();
        let found = (0..words.len()).find_map(|from| {
            let name = words.get(from..)?.join(" ");
            Some((from, of(&name)?))
        });
        match found {
            Some((from, url)) => {
                let before = words.get(..from).unwrap_or_default().join(" ");
                format!("{}{before} {} ", &c[1], short(url))
            }
            None => c[0].to_owned(),
        }
    });
    named.into_owned()
}

/// The one PR that is open anywhere, when Quoll's newest message was about it and they call it by
/// what any work can be called: "网站合了吧" for "联系页加开放时间" (real Claude, 12/26). Any other
/// word may be a person or a thing of its own.
fn the_only_one<'a>(name: &str, said: &'a Said<'_>) -> Option<&'a String> {
    const ANY: [&str; 13] = [
        "网站",
        "网页",
        "页面",
        "站点",
        "项目",
        "功能",
        "新功能",
        "改动",
        "修改",
        "修复",
        "任务",
        "这次的",
        "刚才的",
    ];
    let mut open = said.titles.keys();
    let url = open.next().filter(|_| ANY.contains(&name))?;
    let told = said
        .answers
        .last()
        .is_some_and(|(_, t)| urls(t).contains(url));
    (told && open.next().is_none()).then_some(url)
}

/// The PRs a part of a sentence names, by number; `None` for one of another repository.
fn named(part: &str, url: &str, said: &Said<'_>) -> Option<Vec<String>> {
    static OTHERS: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(r"(?i)别的|其他|其它|其余|剩下|\b(?:the rest|the others?|others)\b")
    });
    if matches(&OTHERS, part) {
        return Some(vec!["others".to_owned()]);
    }
    let repo = url.split("/pull/").next().unwrap_or_default();
    // "这 2 个" names no PR #2.
    let count = count_beside(part);
    let part = count.as_ref().map_or(part, |(words, _)| words.as_str());
    let mut found = Vec::new();
    for c in all(&URL)?.captures_iter(part) {
        if !c[0].starts_with(&format!("{repo}/")) {
            return None;
        }
        found.push(c[2].to_owned());
    }
    let mut left = without(&URL, part);
    for c in all(&NUMBER)?.captures_iter(&left) {
        if c.get(1)
            .is_some_and(|r| !repo.ends_with(&format!("/{}", r.as_str())))
        {
            return None;
        }
        found.push(c[2].to_owned());
    }
    left = without(&NUMBER, &left);
    for m in all(&BARE)?.find_iter(&left) {
        let of_pr = |u: &String| u.ends_with(&format!("/{}", m.as_str()));
        // A number of something else may change what is meant.
        if !said.open.iter().any(of_pr) {
            return None;
        }
        found.push(m.as_str().to_owned());
    }
    // Counted, and not as many named: something else is meant.
    if count.is_some_and(|(_, n)| n != found.len()) {
        return None;
    }
    Some(found)
}

/// How often `words` name the PR at `url`.
fn times_named(words: &str, url: &str, said: &Said<'_>) -> usize {
    let number = url.rsplit('/').next().unwrap_or_default();
    let parts = words.split(ENDS).flat_map(|s| s.split(PARTS));
    let names = parts.filter_map(|p| named(p, url, said)).flatten();
    names.filter(|n| n == number).count()
}

/// Whether `part`, with `#` for its PRs, says more than to merge them.
fn says_more(part: &str) -> bool {
    let known = [Action::Merge.verb(), &PRAISE, &EACH, &BESIDE_IT, &FILLER];
    let left = known
        .iter()
        .fold(part.to_owned(), |left, re| without(re, &left));
    !(left.chars()).all(|c| c.is_whitespace() || "#-、&".contains(c))
}

/// Whether `words` tell Quoll to merge its own PR at `url`, by its number and now.
pub(super) fn is_ordered(words: &str, said: &Said<'_>, url: &str) -> bool {
    let quolls = said.own.contains(url) && said.open.contains(url);
    if !quolls || words.contains("..") || words.contains('…') {
        return false;
    }
    let number = url.rsplit('/').next().unwrap_or_default();
    let spoiled = |part: &str| {
        let said = without(&PRAISE, part);
        matches(&SPOILS, part)
            || matches(&OF_SOMETHING_ELSE, part)
            || [&NOT, &DOUBTS, &KEPT].iter().any(|re| matches(re, &said))
    };
    let words = replaced(&INTO_MAIN, &spaced(words), "合并");
    let mut ordered = false;
    for sentence in words.split(ENDS) {
        if sentence.contains(['?', '？']) {
            return false;
        }
        let parts: Vec<&str> = sentence.split(PARTS).collect();
        // Whom each part is about: the PRs it names, or else those of the part before.
        let mut about: Vec<String> = Vec::new();
        // Nothing was said about those but that they are fine.
        let mut only_fine = true;
        for (i, part) in parts.iter().enumerate() {
            let Some(names) = named(part, url, said) else {
                return false;
            };
            let carried = names.is_empty();
            if !carried {
                about = names;
                only_fine = true;
            }
            let others = !about.is_empty() && !about.iter().any(|n| n == number);
            if others {
                if matches(&WAITS, part) {
                    return false;
                }
                continue;
            }
            // Also what is about no PR yet: "明天，#6 合了吧".
            if spoiled(part) {
                return false;
            }
            // "这 6 个" is no PR #6.
            let mut plain = count_beside(part).map_or_else(|| (*part).to_owned(), |(w, _)| w);
            for pr in [&URL, &NUMBER, &BARE] {
                plain = replaced(pr, &plain, " # ");
            }
            if (ACTIONS.iter()).any(|a| *a == Action::Close && a.asked_for(&plain)) {
                return false;
            }
            if !Action::Merge.asked_for(part) {
                only_fine &= !says_more(&plain);
                // "合之前问我" is about the merge as well.
                if part.contains('合') {
                    return false;
                }
                continue;
            }
            // "都" behind a part of its own is not only for the one named there.
            if carried && !only_fine && matches(&EACH, part) {
                return false;
            }
            if about.is_empty() {
                if says_more(&plain) {
                    return false;
                }
                continue;
            }
            // A list has words around it that say how: "手册从 #3 到 #12 按顺序都合了吧".
            let from = if about.len() > 1 {
                plain.rfind('#')
            } else {
                None
            };
            if says_more(plain.get(from.unwrap_or(0)..).unwrap_or_default()) {
                return false;
            }
            // "把 42 和 41 合并" can ask to make one of the two.
            if about.len() != 1 && (part.contains('成') || !matches(&EACH, part)) {
                return false;
            }
            // Named with the others and once more by itself: "#3 到 #12 都合了吧，#7 留着". No list
            // of words has all the ways to leave one out.
            if about.len() != 1 && times_named(&words, url, said) > 1 {
                return false;
            }
            // "#6 合了，接着合 #7" goes on with the next order: no report.
            let goes_on = parts
                .get(i + 1)
                .is_some_and(|next| Action::Merge.asked_for(next));
            if reports(&plain) && !goes_on {
                return false;
            }
            ordered = true;
        }
    }
    ordered
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::super::tests::{NO_ORDERS, PR};
    use super::super::{Action, Said, refusal};

    fn site(n: u32) -> String {
        format!("https://github.com/acme/site/pull/{n}")
    }

    /// What is merged of #41 "Waiting column", #42 "In kits column" and #43 "Reserved column", all
    /// Quoll's own but `not_own`.
    fn merged(words: &str, not_own: Option<u32>) -> Vec<u32> {
        let titles = [
            (41, "Waiting column"),
            (42, "In kits column"),
            (43, "Reserved column"),
        ];
        let titles: BTreeMap<String, String> = titles
            .iter()
            .map(|(n, t)| (site(*n), (*t).to_owned()))
            .collect();
        let said = Said {
            words,
            open: titles.keys().cloned().collect(),
            own: (titles.keys())
                .filter(|u| not_own.is_none_or(|n| **u != site(n)))
                .cloned()
                .collect(),
            titles,
            ..Said::default()
        };
        let given = |n: &u32| refusal(&said, Action::Merge, &site(*n), None).is_none();
        [41, 42, 43].into_iter().filter(given).collect()
    }

    #[test]
    fn everyday_orders_merge_quolls_own() {
        for (words, prs) in [
            ("#41 合了，接着合 #42。#43 还是先放着", vec![41, 42]),
            ("先合 #41，再合 #42", vec![41, 42]),
            ("#43 想好了，合了吧", vec![43]),
            ("把 Waiting 那个 PR 合掉", vec![41]),
            (
                "把 Waiting 那个 PR 合掉，In kits 那个我还要再想想，别合",
                vec![41],
            ),
            ("Waiting 合了吧", vec![41]),
            ("把 Reserved 合掉吧", vec![43]),
            ("Waiting 那个合了吧，In kits 那个先放着", vec![41]),
            ("#41 合了吧，#42 等等", vec![41]),
            ("#41 合了吧，#42 等一下", vec![41]),
            ("把 Waiting 那个 PR 合掉，别的先放着", vec![41]),
            ("#41 合了吧，别的明天再说", vec![41]),
            ("merge the Waiting PR", vec![41]),
            ("Merge #41, then #42. Leave #43 for now", vec![41]),
            ("I looked at #42 and it is fine, merge it", vec![42]),
            ("#41 没什么要改的了", vec![]),
        ] {
            assert_eq!(merged(words, None), prs, "{words}");
        }
    }

    #[test]
    fn what_stands_around_a_list_holds_it_up_too() {
        for words in [
            "#41 到 #43 都合了，合之前问我",
            "合之前问我 把 #41 到 #43 都合了",
            "Rosa 看过再合，把 #41 到 #43 都合了",
            "把 #41 到 #43 都合了。没问题的话",
            "#41 和 #42 留着，#43 也留着，都合了吧",
        ] {
            assert_eq!(merged(words, None), Vec::<u32>::new(), "{words}");
        }
        for words in [
            "#41 留着，都合了吧",
            "#41 留给 Ines，都合了吧",
            "#41 waits for Rosa，都合了吧",
            "#41 留着，合了吧",
        ] {
            assert!(!merged(words, None).contains(&41), "{words}");
        }
        for (words, prs) in [
            ("#41 没问题，都合了吧", vec![41]),
            ("我都看过了，把 #41 到 #43 都合了", vec![41, 42, 43]),
            ("#41 和 #42 我看过了，都合了吧", vec![41, 42]),
        ] {
            assert_eq!(merged(words, None), prs, "{words}");
        }
    }

    #[test]
    fn a_merge_of_something_else_is_no_order() {
        for words in [
            // The branch is to be brought up to date.
            "#41 合并一下 main",
            "#41 合一下主干",
            "把 main 合进 #41",
            "#41 merge main in",
            "#41 rebase 一下再合",
            "把 #41 和 #42 都合并一下 main",
            // The page or the code is to be changed.
            "把 #41 的两个按钮合并成一个",
            "#41 里那两个函数合并一下",
            "合并 #41 行",
            "#41 表格的两列合并",
            "#41 登录和注册合并一下",
            "merge the two functions in #41",
            "#41 merge both tables",
            "#41 和 #42 的表格都合并一下",
            // A guess, or what speaks against it.
            "#41 应该合了吧",
            "#41 早就合了吧",
            "#41 又合了吧",
            "#41 有 bug，都合了吧",
            "#41 和 #42 都有问题，合了吧",
            "review #41 and merge",
        ] {
            assert_eq!(merged(words, None), Vec::<u32>::new(), "{words}");
        }
        for (words, prs) in [
            ("把 #41 合进 main", vec![41]),
            ("#41 没问题，合了吧", vec![41]),
            ("那 #41 也赶紧合了吧", vec![41]),
            ("嗯 #41 合了吧", vec![41]),
            ("把 #41 合进去", vec![41]),
            ("#41 和 #42 都合了吧", vec![41, 42]),
        ] {
            assert_eq!(merged(words, None), prs, "{words}");
        }
    }

    #[test]
    fn a_common_word_is_the_only_open_pr_quoll_just_told_of() {
        let given = |words: &str, open: &[u32], told: &str| {
            let titles: BTreeMap<String, String> = open
                .iter()
                .map(|n| (site(*n), "Opening hours".to_owned()))
                .collect();
            let said = Said {
                words,
                answers: vec![
                    (0, "[#40](https://github.com/acme/site/pull/40)"),
                    (1, told),
                ],
                open: titles.keys().cloned().collect(),
                own: titles.keys().cloned().collect(),
                titles,
                ..Said::default()
            };
            refusal(&said, Action::Merge, &site(41), None).is_none()
        };
        let told = format!("PR 已开，还没合并：[#41 Opening hours]({})", site(41));
        assert!(given("网站合了吧", &[41], &told));
        assert!(!given("网站合了吧", &[41, 42], &told), "which of two");
        assert!(
            !given("网站合了吧", &[41], "好的，记下了"),
            "talked about something else"
        );
        assert!(!given("Rosa合了吧", &[41], &told));
        assert!(!given("网站合了吧？", &[41], &told));
        assert!(!given("网站合并吧", &[41], &told));
    }

    #[test]
    fn what_could_hold_it_up_does() {
        for words in [
            "把那个 PR 合掉",
            "把 column 那个 PR 合掉",
            // In all three titles, in none, a change of the page, somebody else's job, a guess.
            "column 合了吧",
            "网站合了吧",
            "Waiting 合并吧",
            "Waiting 合吧",
            "Waiting 应该合了吧",
            "Waiting 合了吧？",
            "Waiting 合了吧，不过等 Rosa 看过",
            "#41 CI 绿了再合",
            "Waiting 那个先别合",
            "#41 合了没",
            "#41 合了，挺好",
            "如果 #42 没冲突，#41 就合了吧",
            "#41 我来合",
            "#41 合并后告诉我",
            "#41 刚合了，看一下",
            "Kim 说 #41 合了吧",
            "#41 is ready to merge",
            "#42 is broken, so merge #41 after it",
            "等 #42 合了，#41 也合了吧",
            "#42 先看看，要是好了，#41 合了吧",
            "#41 想好了，关了吧",
            "#41 和 #42 合并成一个",
        ] {
            assert_eq!(merged(words, None), Vec::<u32>::new(), "{words}");
        }
        for (words, action) in NO_ORDERS {
            if *action == Action::Merge {
                assert!(!merged(words, None).contains(&41), "{words}");
            }
        }
        // Somebody else's PR keeps the strict reading.
        assert!(PR.ends_with("/41"));
        assert_eq!(merged("#41 差不多了，合了吧", Some(41)), Vec::<u32>::new());
        assert_eq!(
            merged("把 Waiting 那个 PR 合掉", Some(41)),
            Vec::<u32>::new()
        );
    }
}
