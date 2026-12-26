use super::*;

pub(super) const PR: &str = "https://github.com/acme/site/pull/41";

pub(super) fn ok(words: &str, before: &[&str], action: Action, text: Option<&str>) -> bool {
    let said = Said {
        words,
        before: before.to_vec(),
        ..Said::default()
    };
    refusal(&said, action, PR, text).is_none()
}

#[test]
fn a_yes_that_one_of_two_prs_waited_for_says_which() {
    let other = "https://github.com/acme/site/pull/42";
    let list = format!("- [#41 Spacing]({PR}) 等 Rosa 点头\n- [#42 Names]({other}) 等 Ines 点头");
    let own: BTreeSet<String> = [PR, other].map(str::to_owned).into();
    let no = |words: &str, url: &str| {
        let said = Said {
            words,
            before: vec![&list],
            open: own.clone(),
            own: own.clone(),
            ..Said::default()
        };
        refusal(&said, Action::Merge, url, None)
    };
    assert_eq!(no("Rosa 说可以了，合吧", PR), None);
    assert_eq!(no("Ines says it's fine, merge it", other), None);
    assert!(no("Rosa 说可以了，合吧", other).is_some());
    assert!(no("Tomas 说可以了，合吧", PR).is_some());
    assert!(no("合吧", PR).is_some());
    assert!(no("Rosa 说可以了，明天合吧", PR).is_some());
}

#[test]
fn a_button_may_say_whose_yes_it_was() {
    let card = format!("[#41 Spacing]({PR}) 可以合并了吗？");
    let no = |answer: &str| card_refusal(&card, answer, Action::Merge, PR, None);
    assert_eq!(no("Ines 已同意，合并 #41"), None);
    assert_eq!(no("Ines signed off, merge #41"), None);
    for answer in [
        "先不合并 #41",
        "Ines 已同意",
        "Ines 已同意，合并 #42",
        "Ines 不同意，合并 #41",
        "等 Ines 同意，合并 #41",
        "Ines 已同意，先不合并 #41",
    ] {
        assert!(no(answer).is_some(), "{answer}");
    }
}

/// The card after a refusal says what the words wait for (real Claude, 12/26: it left Rosa out).
#[test]
fn a_card_may_say_what_is_still_open() {
    let link = format!("[#41 Spacing]({PR})");
    for (card, yes) in [
        (format!("Rosa 还没点头。现在就合并 {link} 吗？"), "合并"),
        (format!("Rosa 还没点头，仍然合并 {link} 吗？"), "合并 #41"),
        (
            format!("Rosa 还没点头，现在就合并 #41 吗？\n\n{link}"),
            "现在就合并",
        ),
        (
            format!("Rosa has not agreed yet. Merge {link} all the same?"),
            "Merge",
        ),
        (
            format!("Rosa has not agreed yet. Merge #41 all the same?\n\n{link}"),
            "Merge #41",
        ),
    ] {
        let no = |answer: &str| card_refusal(&card, answer, Action::Merge, PR, None);
        for yes in [
            yes,
            "仍然合并",
            "现在就合并 #41",
            "Merge anyway",
            "Merge #41 now",
        ] {
            assert_eq!(no(yes), None, "{card} {yes}");
        }
        for answer in ["先不合并", "等 Rosa 点头", "Wait for Rosa", "Leave it"] {
            assert!(no(answer).is_some(), "{card} {answer}");
        }
    }
}

#[test]
fn an_order_of_somebody_else_or_a_yes_to_come_is_none() {
    let link = format!("[#41 Spacing]({PR}) has no bugs");
    for words in [
        "Tom 说，合了吧",
        "Rosa 说可以合",
        "Rosa 说可以了",
        "等 Rosa 说可以了，合吧",
        "Rosa 说可以了，明天合吧",
        "Rosa 说可以了，#42 合吧",
        "Ines says it's fine",
        "Once Ines says it's fine, merge it",
        "As soon as Ines says it's fine, merge it",
        "Rosa 下午点头，合吧",
    ] {
        assert!(!ok(words, &[&link], Action::Merge, None), "{words}");
    }
}

#[test]
fn plain_orders_pass() {
    let link = format!("[#41 Spacing]({PR}) has no bugs");
    let chat = [link.as_str()];
    for (words, action) in [
        ("approve it", Action::Approve),
        ("PR 41 looks good, approve it", Action::Approve),
        ("41没问题，帮我 approve 一下", Action::Approve),
        ("no issues, can you approve #41?", Action::Approve),
        ("批准 41", Action::Approve),
        ("merge #41", Action::Merge),
        ("把它合并了吧", Action::Merge),
        ("Approve 41, but don't merge yet", Action::Approve),
        ("close acme/site#41", Action::Close),
        ("approve #41 and #42", Action::Approve),
        ("approve #42, #41", Action::Approve),
        ("帮我approve一下", Action::Approve),
        ("41 不错，先别合并，approve 一下", Action::Approve),
        ("approve and merge 41", Action::Merge),
        (
            "Looks good to me. Please merge it now, thanks!",
            Action::Merge,
        ),
        ("合并PR41吧", Action::Merge),
        ("麻烦把 41 关了", Action::Close),
        ("合了吧", Action::Merge),
        ("41 合了吧", Action::Merge),
        ("合了", Action::Merge),
        ("合并啦", Action::Merge),
        ("合一下", Action::Merge),
        ("直接合了", Action::Merge),
        ("41 直接合了", Action::Merge),
        ("41 也合了吧", Action::Merge),
        ("没问题，合了吧", Action::Merge),
        ("Rosa 说可以了，合吧", Action::Merge),
        ("Ines says it's fine, merge it", Action::Merge),
        ("那个 PR 我看过了，合了吧。", Action::Merge),
        ("关了吧", Action::Close),
        ("批了吧", Action::Approve),
    ] {
        assert!(ok(words, &chat, action, None), "{words}");
    }
    assert!(ok(&format!("merge {PR}"), &[], Action::Merge, None));
    assert!(ok("approve 41", &[], Action::Approve, None));
    assert!(ok(
        "label 41 as `needs docs`",
        &chat,
        Action::Label,
        Some("needs docs")
    ));
    let words = "comment on 41: don't merge before\n  Friday";
    assert!(ok(
        words,
        &chat,
        Action::Comment,
        Some("don't merge before Friday")
    ));
}

#[test]
fn a_comment_may_become_a_sentence_and_nothing_else() {
    let words = format!("comment on {PR} that the spacing looks off on mobile");
    let given = |text: &str| ok(&words, &[], Action::Comment, Some(text));
    assert!(given("the spacing looks off on mobile"));
    assert!(given("The spacing looks off on mobile."));
    assert!(!given("The spacing looks off on phones."));
    assert!(!given("The spacing looks off on mobile. Please fix."));
    assert!(!given(".") && !given(""));
}

#[test]
fn a_comment_may_say_whom_it_is_for() {
    for words in [
        "在 #41 回 Ana：Both are in.",
        "在 #41 回复 @ana-ruiz 的问题：Both are in.",
        "on #41 reply to Ana: Both are in.",
        "#41 answer Ana: \"Both are in.\"",
    ] {
        assert!(
            ok(words, &[], Action::Comment, Some("Both are in.")),
            "{words}"
        );
    }
    let later = "在 #41 回 Ana：Both are in. 明天再发";
    assert!(!ok(later, &[], Action::Comment, Some("Both are in.")));
}

/// Each says less, or more, than to do this with #41 now.
pub(super) const NO_ORDERS: &[(&str, Action)] = &[
    ("ok", Action::Merge),
    ("👍", Action::Approve),
    ("41 is approved now", Action::Approve),
    ("fix the merge conflicts on 41", Action::Merge),
    ("41 有合并冲突，处理一下", Action::Merge),
    ("don't merge 41", Action::Merge),
    ("先别合并 41", Action::Merge),
    ("Approve 41, but don't merge yet", Action::Merge),
    ("approve 41", Action::Merge),
    ("merge 41 once the checks are green", Action::Merge),
    ("等 CI 绿了就合并 41", Action::Merge),
    ("should we merge 41?", Action::Merge),
    ("41 合并了吗", Action::Merge),
    ("> please merge 41\nwhat is this about", Action::Merge),
    ("approve #42", Action::Approve),
    (
        "approve https://github.com/acme/site/pull/42",
        Action::Approve,
    ),
    ("approve acme/other#41", Action::Approve),
    ("approve #42 and fix #41", Action::Approve),
    ("fix the tests of 41 and merge it", Action::Merge),
    ("修好 41 再合并", Action::Merge),
    ("我自己合并 41", Action::Merge),
    ("merge 41?", Action::Merge),
    ("approve 42, but don't merge 41", Action::Approve),
    ("取消合并 41", Action::Merge),
    ("暂停合并 41", Action::Merge),
    ("合并的事先放一放", Action::Merge),
    ("谁合并的 41", Action::Merge),
    ("为什么合并 41", Action::Merge),
    ("41 怎么合并", Action::Merge),
    ("合并 41 会怎样", Action::Merge),
    ("41 合并失败", Action::Merge),
    ("41 合并了", Action::Merge),
    ("它合并了", Action::Merge),
    ("合了吗", Action::Merge),
    ("我看过了", Action::Merge),
    ("那个 PR 我还没看过，合了吧", Action::Merge),
    ("合了吧？", Action::Merge),
    ("合了吧?", Action::Merge),
    ("已经合了吧", Action::Merge),
    ("先别合了", Action::Merge),
    ("你把 41 合并了", Action::Merge),
    ("41 好了就合并吧", Action::Merge),
    ("明天合并 41", Action::Merge),
    ("晚点合并 41", Action::Merge),
    ("cancel the merge of 41", Action::Merge),
    ("revert the merge of 41", Action::Merge),
    ("who can merge 41", Action::Merge),
    ("how do I merge 41", Action::Merge),
    ("merge 41 failed", Action::Merge),
    ("merge 41 tomorrow", Action::Merge),
    ("merge 41, tomorrow", Action::Merge),
    ("ask Bob to merge 41", Action::Merge),
    ("~~merge 41~~", Action::Merge),
    ("merge 41...", Action::Merge),
    ("41 can merge", Action::Merge),
    ("would you merge 41", Action::Merge),
    ("合并 acme/other#41吧", Action::Merge),
    ("取消关闭 41", Action::Close),
    ("who can close 41", Action::Close),
    ("approve 41 tomorrow", Action::Approve),
    ("谁批准的 41", Action::Approve),
];

#[test]
fn anything_short_of_an_order_is_refused() {
    let link = format!("[#41 Spacing]({PR}) has no bugs");
    let chat = [link.as_str()];
    for (words, action) in NO_ORDERS {
        assert!(!ok(words, &chat, *action, None), "{words}");
    }
    assert!(!ok(
        "comment on 41 that it is fine",
        &chat,
        Action::Comment,
        Some("Looks great!")
    ));
}

#[test]
fn it_must_be_clear_which_pr() {
    let two = format!("{PR} and https://github.com/acme/site/pull/42 are ready");
    assert!(!ok("approve it", &[&two], Action::Approve, None));
    assert!(!ok("approve it", &[], Action::Approve, None));
    // The newest message with a PR counts.
    let one = format!("{PR} is ready");
    assert!(ok("approve it", &[&two, &one, "ok"], Action::Approve, None));
    assert!(!ok("approve it", &[&one, &two], Action::Approve, None));
    // What they quote says which one, also when it names none.
    let quote = |q: &str| format!("> {q}\n\napprove it");
    assert!(ok(&quote(&one), &[&two], Action::Approve, None));
    assert!(!ok(&quote("All green"), &[&one], Action::Approve, None));
    // A number alone does not say in which repository; a merge needs to know.
    assert!(!ok("merge 41", &[], Action::Merge, None));
    let other = "https://github.com/acme/api/pull/41 is green";
    assert!(!ok("approve 41", &[other, &one], Action::Approve, None));
}

#[test]
fn the_repository_may_say_which() {
    let site = format!("{PR} is ready");
    let api = "https://github.com/acme/api/pull/41 and https://github.com/acme/api/pull/42";
    let chat = [site.as_str(), api];
    for words in [
        "把 site 那个 PR 合了",
        "合并 site #41",
        "merge the site PR",
        "把site的PR合了",
    ] {
        assert!(ok(words, &chat, Action::Merge, None), "{words}");
    }
    for words in [
        "把 api 那个 PR 合了",
        "合并 api #41",
        "合并 site #42",
        "merge the other-site PR",
        "merge site",
        "site 合并了",
        "合并 site #41 和 api #42",
    ] {
        assert!(!ok(words, &chat, Action::Merge, None), "{words}");
    }
    let two = format!("{PR} and https://github.com/acme/site/pull/43 are ready");
    assert!(!ok("把 site 那个 PR 合了", &[&two], Action::Merge, None));
    assert!(!ok("把 site 那个 PR 合了", &[], Action::Merge, None));
}

#[test]
fn a_short_order_needs_one_pr_in_question() {
    let one = format!("{PR} is ready");
    let two = format!("{PR} and https://github.com/acme/site/pull/42 are ready");
    assert!(ok("合了吧", &[&one], Action::Merge, None));
    assert!(!ok("合了吧", &[&two], Action::Merge, None));
    assert!(ok("41 合了吧", &[&two], Action::Merge, None));
    assert!(!ok("合了吧", &[], Action::Merge, None));
}

#[test]
fn a_card_counts_with_its_own_pr_and_a_plain_answer() {
    let card = |q: &str, a: &str| card_refusal(q, a, Action::Merge, PR, None).is_none();
    let q = format!("Merge [#41]({PR})?");
    assert!(card(&q, "Merge") && card(&q, "合并"));
    assert!(card(&q, "Merge it as is") && card(&q, "只合并"));
    assert!(!card(&q, "Merge only if it is green"));
    assert!(!card(&q, "Leave it") && !card(&q, "Don't merge") && !card(&q, "yes"));
    assert!(!card(&q, "Merge once it is green"));
    assert!(!card(&q, "Merge #42") && card(&q, "Merge #41"));
    assert!(!card("Merge it?", "Merge"));
    let text = |t: &str| card_refusal(&q, "Comment", Action::Comment, PR, Some(t)).is_none();
    assert!(!text("Looks great!"));
}

#[test]
fn a_comment_shown_as_a_quote_goes_out_with_one_click() {
    let reply = "已加索引，查询从 500 ms 降到 5 ms。\n\n- 别的月份的 cursor 现在返回 422\n- 改名在 https://github.com/acme/site/pull/43";
    let quote = reply.lines().map(|l| format!("> {l}")).collect::<Vec<_>>();
    let q = format!(
        "在 [#41 Spacing]({PR}) 发这条评论？\n\n{}",
        quote.join("\n")
    );
    let post = |answer: &str| card_refusal(&q, answer, Action::Comment, PR, Some(reply)).is_none();
    for yes in [
        "发这条",
        "发这条评论",
        "发吧",
        "好，发吧",
        "发出去",
        "就按这个发",
        "可以，发吧",
        "评论",
        "贴上去",
        "Post it",
        "Send it",
        "Comment",
    ] {
        assert!(post(yes), "{yes}");
    }
    for no in [
        "不发",
        "先不发",
        "别发",
        "可以",
        "晚点再发",
        "发给 Kim",
        "改短一点再发",
        "发吗？",
        "Don't send it",
        "Send it tomorrow",
    ] {
        assert!(!post(no), "{no}");
    }
    // Only what it shows, and on the PR it is about.
    let other = |url: &str, t: &str| card_refusal(&q, "发这条", Action::Comment, url, Some(t));
    assert!(other(PR, "已加索引，合并吧").is_some());
    assert!(other("https://github.com/acme/site/pull/43", reply).is_some());
    // "发" is no word for anything else.
    let merge = format!("合并 [#41]({PR}) 吗？");
    assert!(card_refusal(&merge, "发吧", Action::Merge, PR, None).is_some());
}

#[test]
fn a_later_word_takes_it_back() {
    for words in [
        "wait",
        "等等，先别",
        "算了",
        "等一下",
        "等下",
        "取消",
        "撤回",
        "停",
        "先放着",
        "慢着",
        "我再想想",
        "cancel that",
        "actually leave it open",
    ] {
        for action in ACTIONS {
            assert!(takes_back(words, action), "{words} {action:?}");
        }
    }
    for words in ["没问题", "thanks", "好的，谢谢", "👍"] {
        for action in ACTIONS {
            assert!(!takes_back(words, action), "{words} {action:?}");
        }
    }
    for words in [
        "再试一次",
        "再试试吧",
        "重试一下",
        "try again",
        "please retry",
    ] {
        assert!(!takes_back(words, Action::Merge), "{words}");
    }
    for words in ["再试一次测试", "明天再试", "try again tomorrow", "先别重试"] {
        assert!(takes_back(words, Action::Merge), "{words}");
    }
    // What cannot be undone waits for a card when they went on to something else.
    assert!(!takes_back("and what about the docs", Action::Approve));
    assert!(takes_back("and what about the docs", Action::Merge));
    assert!(takes_back("let me ask Bob", Action::Close));
    assert!(!takes_back("merge 42", Action::Merge));
    assert!(takes_back("close 41", Action::Merge));
    assert!(is_pr(PR) && !is_pr(&format!("{PR}/files")) && !is_pr("--help"));
}

#[test]
fn the_only_choice_that_posts_it_needs_no_known_words() {
    let reply = "Two people at once: the second one gets a 409.";
    let q = format!("在 [#41 Spacing]({PR}) 上用你的账号发这条回复？\n\n> {reply}");
    let click = |question: &str, options: &[&str], answer: &str| {
        let options: Vec<String> = options.iter().map(|o| (*o).to_owned()).collect();
        is_the_yes(question, &options, answer, PR, reply)
    };
    for yes in ["就这样发", "发表评论", "可以", "OK, go", "Sounds right"] {
        assert!(click(&q, &[yes, "先不发"], yes), "{yes}");
        assert!(click(&q, &[yes, "Leave it"], yes), "{yes}");
        // The other choice, or words of their own.
        assert!(!click(&q, &[yes, "先不发"], "先不发"), "{yes}");
        assert!(!click(&q, &[yes, "先不发"], "短一点"), "{yes}");
    }
    // Which of two means it as it stands is a guess, and so is a card without a no.
    assert!(!click(&q, &["就这样发", "改短再说", "先不发"], "改短再说"));
    assert!(!click(&q, &["就这样发"], "就这样发"));
    // Another text, another PR, or a card that does not offer to post.
    let other = q.replace("409", "410");
    assert!(!click(&other, &["就这样发", "先不发"], "就这样发"));
    let two = format!("{q}\n\nhttps://github.com/acme/site/pull/42");
    assert!(!click(&two, &["就这样发", "先不发"], "就这样发"));
    let true_or_not = format!("[#41]({PR}): 这句对吗？\n\n> {reply}");
    assert!(!click(&true_or_not, &["对", "不对"], "对"));
}

#[test]
fn a_changed_mind_and_the_only_repository() {
    let said = |words: &str, chat: &str, own: &[&str]| {
        let said = Said {
            words,
            before: vec![chat],
            open: BTreeSet::from([PR.to_owned()]),
            own: own.iter().map(|u| (*u).to_owned()).collect(),
            ..Said::default()
        };
        refusal(&said, Action::Merge, PR, None).is_none()
    };
    // #41 is the person's own, and nobody named it with its address.
    let own = ["https://github.com/acme/site/pull/40"];
    for words in ["合并 #41", "改主意了，#41 现在就合吧"] {
        assert!(said(words, "ok", &own), "{words}");
        assert!(!said(words, "ok", &[]), "{words}");
        let two = [own[0], "https://github.com/acme/api/pull/3"];
        assert!(!said(words, "ok", &two), "{words}");
        assert!(!said(words, "https://github.com/acme/api/pull/3", &own));
    }
    for words in ["改主意了，#41 先不合", "改主意了", "合并 #41，改主意了"] {
        assert!(!said(words, PR, &own), "{words}");
    }
}
