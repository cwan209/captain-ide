use super::super::tests::{PR, ok};
use super::super::{Said, refusal};
use super::*;

const API: &str = "https://github.com/acme/api/pull/7";

fn site(n: u32) -> String {
    format!("https://github.com/acme/site/pull/{n}")
}

#[test]
fn one_order_may_be_for_all_of_them() {
    let three = format!("{PR}, {} and {} are ready", site(42), site(43));
    for words in [
        "那三个按顺序都合了吧",
        "那三个 PR 都合了吧",
        "把这三个合了",
        "把 3 个都合并",
        "site 那三个按顺序都合了吧",
        "都合了吧",
        "全部合并",
        "merge all three",
        "merge those three PRs in order",
        "please merge them all",
        "merge them",
        "approve and merge all of them",
    ] {
        assert!(ok(words, &[&three, "ok"], Action::Merge, None), "{words}");
    }
    for words in [
        "那两个都合了吧",
        "merge both",
        "第三个合了吧",
        "前三个合了吧",
        "三个里合一个",
        "那三个都合了",
        "都合了吗",
        "都合了吧？",
        "三个小时后合并",
        "那三个都先别合",
        "除了 41 都合了吧",
        "都合了吧，41 关掉",
        "merge them, close it",
        "merge all three tomorrow",
        "merge the two green ones",
        "merge the third",
        "merge three of them if green",
        "approve all three, merge those two",
        "merge two, close the other three",
        "api 那三个都合了吧",
    ] {
        assert!(!ok(words, &[&three], Action::Merge, None), "{words}");
    }
    assert!(!ok("merge all three", &[], Action::Merge, None));
    // Told one at a time, they count together; a fourth makes it unclear.
    let (a, b, c) = (site(42), site(43), format!("{PR} is ready"));
    let words = "那三个都合了吧";
    assert!(ok(words, &[&c, &a, &b], Action::Merge, None));
    assert!(!ok(
        words,
        &[&c, &a, &format!("{API} {b}")],
        Action::Merge,
        None
    ));
    // Without a number, only the newest message.
    assert!(!ok("都合了吧", &[&c, &a], Action::Merge, None));
    // One of the list came up once more after it: the list is still what they mean.
    let words = "看过了，现在都合了吧，有冲突你解决";
    assert!(ok(words, &[&three, &a], Action::Merge, None));
    assert!(!ok(words, &[&three, &a, API], Action::Merge, None));
    assert!(!ok(words, &[&three, API, &a], Action::Merge, None));
    // Others' PRs do not count when they name the repository.
    let words = "site 那三个都合了吧";
    assert!(ok(words, &[&three, API], Action::Merge, None));
}

#[test]
fn a_digit_is_a_pr_unless_it_counts() {
    let given = |words: &str, chat: &[u32]| {
        let urls: Vec<String> = chat.iter().map(|n| site(*n)).collect();
        let before = urls.join(" and ");
        let said = Said {
            words,
            before: vec![&before],
            ..Said::default()
        };
        let yes = |n: &&u32| refusal(&said, Action::Merge, &site(**n), None).is_none();
        chat.iter().filter(yes).copied().collect::<Vec<_>>()
    };
    for words in [
        "merge #2",
        "merge 2",
        "merge PR 2",
        "合并 #2",
        "把 2 合并了",
    ] {
        for chat in [&[2][..], &[2, 5], &[2, 5, 7]] {
            assert_eq!(given(words, chat), [2], "{words} {chat:?}");
        }
        assert!(given(words, &[5, 7]).is_empty(), "{words}");
    }
    for words in [
        "merge 2 PRs",
        "merge the 2",
        "merge those 2 PRs",
        "把 2 个都合并",
    ] {
        assert_eq!(given(words, &[2, 5]), [2, 5], "{words}");
        assert!(given(words, &[2, 5, 7]).is_empty(), "{words}");
    }
}

#[test]
fn what_is_open_in_the_repository_may_settle_it() {
    let yes = |words: &str, before: &[&str], open: &[u32]| {
        let said = Said {
            words,
            before: before.to_vec(),
            open: open.iter().map(|n| site(*n)).collect(),
            ..Said::default()
        };
        refusal(&said, Action::Merge, PR, None).is_none()
    };
    let two = format!("{PR} and {}", site(42));
    for before in [&[][..], &[API][..], &[two.as_str()][..]] {
        assert!(yes("把 site 那个 PR 合了", before, &[41]));
        assert!(!yes("把 site 那个 PR 合了", before, &[41, 42]));
        assert!(!yes("把 site 那个 PR 合了", before, &[42]));
    }
    assert!(yes("site 那三个都合了吧", &[], &[41, 42, 43]));
    assert!(!yes("site 那三个都合了吧", &[], &[41, 42]));
    assert!(yes("合并 site #41", &[], &[41, 42]));
    // They did not name it: what is open there says nothing.
    for words in ["合了吧", "merge 41", "那三个都合了吧", "都合了吧"] {
        assert!(!yes(words, &[], &[41]), "{words}");
        assert!(!yes(words, &[], &[41, 42, 43]), "{words}");
    }
}

/// Real Claude, 12/25: one sentence and seven clicks merged four of five PRs.
#[test]
fn the_rest_are_those_named_and_still_open() {
    let yes = |words: &str, before: &[&str], open: &[u32], own: &[u32]| {
        let all = |n: &[u32]| n.iter().map(|n| site(*n)).collect();
        let said = Said {
            words,
            before: before.to_vec(),
            open: all(open),
            own: all(own),
            ..Said::default()
        };
        refusal(&said, Action::Merge, PR, None).is_none()
    };
    let (a, b, done) = (format!("{PR} is ready"), site(42), site(40));
    let chat = [done.as_str(), &a, &b, "ok"];
    let own = [40, 41, 42];
    for words in [
        "剩下的 PR 按该有的顺序都合并了吧",
        "剩下的都合了吧",
        "其余的按顺序合并吧",
        "把剩下的两个都合了",
        "merge the rest",
        "please merge the remaining two PRs in order",
        "merge all the others",
        "merge the other PRs",
        "merge the other 2",
        "merge the other two PRs",
    ] {
        assert!(yes(words, &chat, &[41, 42], &own), "{words}");
        // Where GitHub was not asked, nothing says what is open.
        assert!(!yes(words, &chat, &[], &own), "{words}");
        // One of them is somebody else's.
        assert!(!yes(words, &chat, &[41, 42], &[40, 41]), "{words}");
        assert!(!yes(words, &[&a, API, &b], &[41, 42], &own), "{words}");
        // Already merged, or never spoken of.
        assert!(!yes(words, &chat, &[42], &own), "{words}");
        assert!(!yes(words, &[&done, &b], &[41, 42], &own), "{words}");
    }
    for words in [
        "merge the other PR",
        "merge the other one",
        "merge the other",
        "merge the remaining PR",
        "剩下的三个都合了吧",
        "剩下的都合了吗",
        "剩下的都合并了",
        "剩下的先别合",
        "剩下的明天合并",
        "剩下的里面绿的都合了吧",
        "剩下的合并，41 关掉",
        "剩下的冲突处理一下再合并",
        "merge the rest tomorrow",
        "merge the rest?",
    ] {
        assert!(!yes(words, &chat, &[41, 42], &own), "{words}");
    }
    for words in ["merge the other PR", "merge the other one"] {
        assert!(yes(words, &chat, &[41], &own), "{words}");
    }
}

#[test]
fn a_pr_they_held_up_is_none_of_the_rest() {
    let given = |words: &str, mine: &[&str]| {
        let all: BTreeSet<String> = [41, 42, 43].map(site).into();
        let ready = format!("{} {} {}", site(41), site(42), site(43));
        let mut before = vec![ready.as_str()];
        before.extend(mine);
        let said = Said {
            alone: false,
            titles: std::collections::BTreeMap::new(),
            words,
            before,
            mine: mine.to_vec(),
            open: all.clone(),
            own: all.clone(),
            answers: vec![],
        };
        let yes = |n: &u32| refusal(&said, Action::Merge, &site(*n), None).is_none();
        [41, 42, 43].into_iter().filter(yes).collect::<Vec<_>>()
    };
    let card = format!(
        "Answer to your question a_1:\n> Merge {}?\nLeave it",
        site(43)
    );
    for words in ["其余的都合了吧", "剩下的都合并", "merge the rest"] {
        for held in ["43 先别合", "don't merge #43 yet", "#43 等 CI", &card] {
            assert_eq!(given(words, &[held, "ok"]), [41, 42], "{words} {held}");
        }
        // Which one is not said.
        assert!(given(words, &["这个先别合"]).is_empty(), "{words}");
        for fine in ["43 没问题", "不用改名", "先看看日志", "#43 合不合？"] {
            assert_eq!(given(words, &[fine]), [41, 42, 43], "{words} {fine}");
        }
    }
    // Said before there was such a PR, or the number of a point.
    for words in ["剩下的 PR 都合并了吧", "都合了吧"] {
        let wish = "先给我看计划。\n42. 导出\n43、不要改名";
        assert_eq!(given(words, &[wish, "ok"]), [41, 42, 43], "{words}");
    }
    let wish = "bits 两件事，两个 PR，不要叠在一起：42) hhmm 带秒；43）名字变短";
    assert_eq!(given("都合了吧，有冲突就解掉", &[wish]), [41, 42, 43]);
    let held = "先别合：42、43";
    assert_eq!(given("都合了吧，有冲突就解掉", &[held]), [41]);
    for words in ["都合了吧", "merge them all"] {
        assert_eq!(given(words, &["43 先别合"]), [41, 42], "{words}");
    }
    let words = "那三个都合了吧";
    assert_eq!(given(words, &["43 先别合"]), [41, 42, 43]);
}

#[test]
fn the_rest_may_be_in_two_repositories() {
    let given = |words: &str, not_own: Option<&str>| {
        let here: BTreeSet<String> = [41, 42].map(site).into();
        let every: BTreeSet<String> = here.iter().cloned().chain([API.to_owned()]).collect();
        let ready = format!("{} {} {API}", site(41), site(42));
        let said = Said {
            alone: false,
            words,
            before: vec![&ready, "先别合：#41"],
            mine: vec!["先别合：#41"],
            open: here,
            own: (every.iter())
                .filter(|u| Some(u.as_str()) != not_own)
                .cloned()
                .collect(),
            titles: every.iter().map(|u| (u.clone(), String::new())).collect(),
            answers: vec![],
        };
        [41, 42].map(|n| refusal(&said, Action::Merge, &site(n), None).is_none())
    };
    assert_eq!(given("其余的都合了吧", None), [false, true]);
    assert_eq!(given("其余的都合了吧", Some(API)), [false, false]);
    assert_eq!(given("其余的都合了吧", Some(&site(42))), [false, false]);
    assert_eq!(given("剩下的四个都合了吧", None), [false, false]);
}

#[test]
fn a_card_may_list_the_prs_it_counts() {
    use super::super::card_refusal;
    let yes = |question: &str, answer: &str| {
        card_refusal(question, answer, Action::Merge, PR, None).is_none()
    };
    let (b, c) = (site(42), site(43));
    for question in [
        format!("按这个顺序合并这 3 个 PR 吗？{PR} 、{b} 、{c}"),
        format!("Merge these 3 PRs in this order?\n- {PR}\n- {b}\n- {c}"),
        format!("合并这三个 PR？\n{b}\n{PR}\n{c}"),
        format!("合并 #41 和 #42 吗？\n{PR}\n{b}"),
        format!("Merge #41 and #42? {PR} {b}"),
    ] {
        assert!(
            yes(&question, "合并") && yes(&question, "Merge"),
            "{question}"
        );
        assert!(!yes(&question, "先不合") && !yes(&question, "Merge #42"));
    }
    // The card and the choices of the real run.
    let real = format!(
        "要合并 #41 和 #42 吗？[#41 categories 加 --csv]({PR}) 和 [#42 reservations]({b}) 都检查过，与 main 没有冲突，互不依赖。"
    );
    for fine in ["两个都合并", "只合并 #41", "合并", "都合并", "Merge both"] {
        assert!(yes(&real, fine), "{fine}");
    }
    for no in ["只合并 #42", "都先不合并", "三个都合并", "剩下的都合并"] {
        assert!(!yes(&real, no), "{no}");
    }
    // What it says about them may name another PR.
    for (question, others) in [
        (
            format!("合并 #41 吗？它和 #42 一起检查过 {PR} {b}"),
            vec![&b],
        ),
        (
            format!("合并 #41 和 #42 吗？{PR} {b}\n[#43 fees]({c}) 叠在它们上面"),
            vec![&c],
        ),
        (format!("Merge {PR}? {b} builds on it"), vec![&b]),
    ] {
        assert!(yes(&question, "合并"), "{question}");
        for url in others {
            let no = card_refusal(&question, "合并", Action::Merge, url, None);
            assert!(no.is_some(), "{question}");
        }
    }
    for question in [
        format!("合并这 2 个 PR 吗？{PR} {b} {c}"),
        format!("合并这些 PR 吗？{PR} {b}"),
        format!("合并 #41 和 #43 吗？{PR} {b}"),
        format!("Merge #41 on top of #42? {PR} {b}"),
        format!("Shall I merge #41 and close #42? {PR} {b}"),
        format!("合并 #42，关闭 #41 吗？{PR} {b}"),
        format!("#41 和 #42 都好了。先看看吗？{PR} {b}"),
        format!("Merge {b}? It builds on {PR}"),
        format!("关闭这两个 PR 吗？{PR} {b}"),
        format!("合并这两个 PR 吗？{b} {c}"),
        format!("这两个 PR 先别合并？{PR} {b}"),
    ] {
        assert!(!yes(&question, "合并"), "{question}");
    }
}

#[test]
fn a_choice_on_a_card_may_name_its_prs() {
    use super::super::card_refusal;
    let (two, three) = (site(2), site(3));
    // The card of the real run.
    let q = format!(
        "要合并 #2 和 #3 吗？\n\n- [#2 member birthday]({two})：打印是几月\n- [#3 hours]({three})：只打印不开门的日子\n\n两个都通过了验收，和 main 没有冲突。"
    );
    let given = |answer: &str| {
        let to = |url: &str| card_refusal(&q, answer, Action::Merge, url, None).is_none();
        (to(&two), to(&three))
    };
    for both in [
        "#2 和 #3 都合并",
        "合并 #2 和 #3",
        "Merge #2 and #3",
        "两个都合并",
    ] {
        assert_eq!(given(both), (true, true), "{both}");
    }
    assert_eq!(given("只合并 #2"), (true, false));
    assert_eq!(given("只合并 #3"), (false, true));
    assert_eq!(given("合并 #2，#3 先等等"), (true, false));
    for none in [
        "都先不合并",
        "#2 和 #3 都先别合并",
        "#2 和 #4 都合并",
        "合并 #4",
    ] {
        assert_eq!(given(none), (false, false), "{none}");
    }
    assert_eq!(given("合并 #2，关闭 #3"), (true, false));
    // One number for the PRs of two repositories says neither.
    let same = format!("Merge these 2 PRs? {API} {}", site(7));
    assert!(card_refusal(&same, "Merge #7", Action::Merge, API, None).is_some());
    assert!(card_refusal(&same, "Merge both", Action::Merge, API, None).is_none());
}
