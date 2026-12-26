use super::*;

const PR: &str = "https://github.com/acme/site/pull/41";
const NOW: i64 = 1_800_000_000_000;

/// PRs without titles.
fn order(
    items: &[CaptainMessage],
    cards: &[Ask],
    p: &PrOrder,
    now_ms: i64,
    open: &BTreeSet<String>,
    own: &BTreeSet<String>,
) -> Result<String, String> {
    let open = open.iter().map(|u| (u.clone(), String::new())).collect();
    super::order(items, cards, p, now_ms, (&open, &open), (own, false))
}

fn row(
    id: &str,
    min_ago: i64,
    origin: Origin,
    kind: CaptainMessageKind,
    body: &str,
) -> CaptainMessage {
    CaptainMessage {
        id: id.into(),
        run_id: "r_1".into(),
        turn_id: "t".into(),
        origin,
        kind,
        body: body.into(),
        ok: None,
        created_at: crate::clock::iso_from_ms(NOW - min_ago * 60_000),
    }
}

fn said(id: &str, min_ago: i64, body: &str) -> CaptainMessage {
    row(
        id,
        min_ago,
        Origin::User,
        CaptainMessageKind::UserText,
        body,
    )
}

fn event(min_ago: i64, body: &str) -> CaptainMessage {
    row(
        "m_e",
        min_ago,
        Origin::System,
        CaptainMessageKind::Event,
        body,
    )
}

fn found(items: &[CaptainMessage], words: &str) -> Result<String, String> {
    let p = PrOrder {
        url: PR.into(),
        action: Action::Approve,
        words: words.into(),
        text: None,
    };
    order(items, &[], &p, NOW, &BTreeSet::new(), &BTreeSet::new())
}

#[test]
fn it_rests_on_what_the_person_wrote_lately() {
    let ask = format!("PR 41 is fine,\napprove it: {PR}");
    assert_eq!(
        found(&[said("m_1", 5, &ask)], "PR 41 is fine, approve it"),
        Ok("m_1".into())
    );
    // Words they never wrote, an old order, and a prompt that is not theirs.
    assert!(found(&[said("m_1", 5, &ask)], "please approve it").is_err());
    assert!(found(&[said("m_1", 5, &ask)], "").is_err());
    assert!(found(&[said("m_1", 121, &ask)], "approve it").is_err());
    for origin in [Origin::System, Origin::Agent] {
        let other = row("m_1", 5, origin, CaptainMessageKind::UserText, &ask);
        assert!(found(&[other], "approve it").is_err());
    }
}

#[test]
fn one_order_is_carried_out_once_and_can_be_taken_back() {
    let first = said("m_1", 5, &format!("approve {PR}"));
    let done = event(4, &format!("{DONE}approve {PR} m_1"));
    assert!(found(&[first.clone(), done.clone()], "approve").is_err());
    let again = said("m_2", 1, &format!("approve {PR} again"));
    assert_eq!(
        found(&[first.clone(), done, again], "approve"),
        Ok("m_2".into())
    );
    assert!(found(&[first.clone(), said("m_2", 1, "wait")], "approve").is_err());
    assert!(
        found(
            &[first.clone(), event(1, "recalled m_1 stopped")],
            "approve"
        )
        .is_err()
    );
    assert!(found(&[first, said("m_2", 1, "thanks")], "approve").is_ok());
}

#[test]
fn a_wait_does_not_wear_off_after_a_card() {
    let p = PrOrder {
        url: PR.into(),
        action: Action::Merge,
        words: "Merge".into(),
        text: None,
    };
    let card = |min_ago: i64, answer: &str| -> Ask {
        serde_json::from_value(json!({
            "id": "a_1", "author": "captain", "kind": "question", "body": format!("Merge {PR}?"),
            "routeTo": "user", "state": "answered", "answer": answer, "closedBy": "user",
            "createdAt": crate::clock::iso_from_ms(NOW - 60 * 60_000),
            "answeredAt": crate::clock::iso_from_ms(NOW - min_ago * 60_000),
        }))
        .unwrap()
    };
    let yes = card(30, "Merge");
    assert_eq!(
        order(
            &[],
            std::slice::from_ref(&yes),
            &p,
            NOW,
            &BTreeSet::new(),
            &BTreeSet::new()
        ),
        Ok("a_1".into())
    );
    let mut chat = vec![said("m_0", 20, "wait")];
    chat.extend((1..=6).map(|i| said(&format!("m_{i}"), 10 - i, "thanks")));
    assert!(
        order(
            &chat[1..],
            std::slice::from_ref(&yes),
            &p,
            NOW,
            &BTreeSet::new(),
            &BTreeSet::new()
        )
        .is_ok()
    );
    assert!(
        order(
            &chat,
            std::slice::from_ref(&yes),
            &p,
            NOW,
            &BTreeSet::new(),
            &BTreeSet::new()
        )
        .is_err()
    );
    // The click itself, as the chat has it, does not hold up what it orders (real Claude, 12/24).
    let echo = |id: &str, answer: &str| {
        let text = format!("Answer to your question {id}:\n> Merge {PR}?\n{answer}");
        [said("m_9", 29, &text)]
    };
    let yes_alone = std::slice::from_ref(&yes);
    assert_eq!(
        order(
            &echo("a_1", "Merge"),
            yes_alone,
            &p,
            NOW,
            &BTreeSet::new(),
            &BTreeSet::new()
        ),
        Ok("a_1".into())
    );
    assert!(
        order(
            &echo("a_2", "Leave it"),
            yes_alone,
            &p,
            NOW,
            &BTreeSet::new(),
            &BTreeSet::new()
        )
        .is_err()
    );
    assert!(
        order(
            &[],
            &[yes, card(5, "Leave it")],
            &p,
            NOW,
            &BTreeSet::new(),
            &BTreeSet::new()
        )
        .is_err()
    );
}

#[test]
fn the_line_is_a_link_in_their_language() {
    let en = line(
        Action::Approve,
        false,
        "Fix [x](http://e) now",
        PR,
        "",
        false,
    );
    assert_eq!(en, format!("Approved [#41 Fix x (http://e) now]({PR})"));
    let comment = line(Action::Comment, false, "Spacing", PR, "One\nTwo", false);
    assert_eq!(
        comment,
        format!("Commented on [#41 Spacing]({PR}):\n\n> One\n> Two")
    );
    let zh = line(Action::Merge, true, "Spacing", PR, "", true);
    assert_eq!(zh, format!("已合并 [#41 Spacing]({PR})"));
}

#[test]
fn the_rest_leaves_out_what_the_person_held_up() {
    let other = "https://github.com/acme/site/pull/42";
    let both: BTreeSet<String> = [PR, other].map(str::to_owned).into();
    let merges = |url: &str, before: CaptainMessage| {
        let p = PrOrder {
            url: url.into(),
            action: Action::Merge,
            words: "其余的都合了吧".into(),
            text: None,
        };
        let ready = row(
            "m_0",
            30,
            Origin::CaptainSay,
            CaptainMessageKind::AssistantText,
            &format!("{PR} and {other} are ready"),
        );
        let items = [ready, before, said("m_2", 10, "其余的都合了吧")];
        order(&items, &[], &p, NOW, &both, &both).is_ok()
    };
    assert!(merges(PR, said("m_1", 20, "42 先别合")));
    assert!(!merges(other, said("m_1", 20, "42 先别合")));
    // Quoll's own words hold nothing up.
    let quoll = CaptainMessage {
        origin: Origin::CaptainSay,
        ..said("m_1", 20, "42 先别合")
    };
    assert!(merges(other, quoll));
}

/// One turn answered a notice and the person, and has the origin of the notice (real Claude, 12/25).
#[test]
fn an_order_may_rest_on_an_answer_that_also_went_to_a_notice() {
    let other = "https://github.com/acme/site/pull/42";
    let third = "https://github.com/acme/site/pull/43";
    let open: BTreeSet<String> = [PR, other, third].map(str::to_owned).into();
    let text = CaptainMessageKind::AssistantText;
    let answer = format!("{PR} → {other}");
    let list = format!("{PR} {other} {third}");
    let items = |order: &str| {
        [
            said("m_1", 9, "#41、#42 这两个按什么顺序合？只说顺序。"),
            row("m_2", 8, Origin::Agent, text, &answer),
            row("m_3", 7, Origin::CaptainSay, text, &list),
            said("m_4", 5, order),
        ]
    };
    let merges = |url: &str, words: &str| {
        let p = PrOrder {
            url: url.into(),
            action: Action::Merge,
            words: words.into(),
            text: None,
        };
        order(&items(words), &[], &p, NOW, &open, &open)
    };
    let words = "两个按你说的顺序都合了吧，有冲突就解掉，解完接着合，不用再问我。";
    assert_eq!(merges(PR, words), Ok("m_4".into()));
    assert_eq!(merges(other, words), Ok("m_4".into()));
    assert!(merges(third, words).is_err());
}

/// "还开着哪些？" was answered in the turn of a notice, and "都合了吧" merged one PR of the list. The one they
/// put aside before stays aside (real Claude, 12/26).
#[test]
fn a_list_in_the_turn_of_a_notice_is_what_they_mean() {
    let site = |n: u32| format!("https://github.com/acme/site/pull/{n}");
    let text = CaptainMessageKind::AssistantText;
    let in_turn = |id: &str, min: i64, body: &str, kind| CaptainMessage {
        turn_id: "t_notice".into(),
        ..row(id, min, Origin::Agent, kind, body)
    };
    let list = [60, 66, 67, 68].map(site).join("\n");
    let words = "都合了吧";
    let items = [
        row(
            "m_1",
            9,
            Origin::User,
            text,
            &format!("{} is left", site(60)),
        ),
        in_turn("m_2", 8, "Task is now done", CaptainMessageKind::UserText),
        said("m_3", 7, "#67 先放着，别合"),
        said("m_4", 6, "还开着哪些？"),
        in_turn("m_5", 5, &list, text),
        said("m_6", 4, words),
    ];
    let open: BTreeSet<String> = [60, 66, 67, 68].map(site).into();
    let merges = |n: u32| {
        let p = PrOrder {
            url: site(n),
            action: Action::Merge,
            words: words.into(),
            text: None,
        };
        order(&items, &[], &p, NOW, &open, &BTreeSet::new()).is_ok()
    };
    assert_eq!([60, 66, 67, 68].map(merges), [true, true, false, true]);
}

/// "网站合了吧" for the task "重做网站首页", whose PR has an English title (real Claude, 12/26).
#[test]
fn a_word_of_the_task_names_its_pr() {
    let elsewhere = "https://github.com/acme/tools/pull/41";
    let merge = |url: &str| PrOrder {
        url: url.into(),
        action: Action::Merge,
        words: "网站合了吧".into(),
        text: None,
    };
    let p = merge(PR);
    let given = |other: &str| {
        let open = BTreeMap::from([(PR.to_owned(), "new home page".to_owned())]);
        let titles = BTreeMap::from([
            (PR.to_owned(), "new home page\n重做网站首页".to_owned()),
            (elsewhere.to_owned(), other.to_owned()),
        ]);
        let own = titles.keys().cloned().collect();
        let items = [said("m_1", 5, "网站合了吧")];
        super::order(&items, &[], &p, NOW, (&open, &titles), (&own, false)).is_ok()
    };
    assert!(given("加一个借用统计"));
    assert!(!given("网站的统计页"), "two have it");
    let not_it = merge(elsewhere);
    let open = BTreeMap::from([(elsewhere.to_owned(), "stats".to_owned())]);
    let titles = BTreeMap::from([
        (elsewhere.to_owned(), "stats".to_owned()),
        (PR.to_owned(), "重做网站首页".to_owned()),
    ]);
    let own = titles.keys().cloned().collect();
    let items = [said("m_1", 5, "网站合了吧")];
    let got = super::order(&items, &[], &not_it, NOW, (&open, &titles), (&own, false));
    assert!(got.is_err(), "the same number in another repository");
}

#[test]
fn a_click_about_one_pr_does_not_hold_up_the_others() {
    let other = "https://github.com/acme/site/pull/42";
    let both: BTreeSet<String> = [PR, other].map(str::to_owned).into();
    let merges = |question: &str, answer: &str| {
        let card: Ask = serde_json::from_value(json!({
            "id": "a_1", "author": "captain", "kind": "question", "body": question,
            "options": ["Merge", "Leave it"],
            "routeTo": "user", "state": "answered", "answer": answer, "closedBy": "user",
            "createdAt": crate::clock::iso_from_ms(NOW - 8 * 60_000),
            "answeredAt": crate::clock::iso_from_ms(NOW - 5 * 60_000),
        }))
        .unwrap();
        let ready = row(
            "m_0",
            30,
            Origin::CaptainSay,
            CaptainMessageKind::AssistantText,
            &format!("{PR} and {other} are ready"),
        );
        let click = format!("Answer to your question a_1:\n> {question}\n{answer}");
        let items = [
            ready,
            said("m_1", 10, "剩下的 PR 都合并了吧"),
            said("m_2", 5, &click),
        ];
        let p = PrOrder {
            url: other.into(),
            action: Action::Merge,
            words: "剩下的 PR 都合并了吧".into(),
            text: None,
        };
        order(&items, &[card], &p, NOW, &both, &both).is_ok()
    };
    let first = format!("Merge {PR}?");
    assert!(merges(&first, "Merge") && merges(&first, "Leave it"));
    // Typed, it may be about all of them; and one about this PR counts.
    assert!(!merges(&first, "Merge it, and wait with the others"));
    assert!(!merges(&format!("Merge {other}?"), "Leave it"));
    assert!(!merges("Is the site down?", "wait"));
}

/// Real Claude, 12/26: "合并 #2" was clicked 0.4 s before "#3 绿了就合，#4 一样" was sent, and undone.
#[test]
fn words_about_other_prs_undo_no_click() {
    let merges = |later: &str| {
        let card: Ask = serde_json::from_value(json!({
            "id": "a_1", "author": "captain", "kind": "question", "body": format!("合并 {PR} 吗？"),
            "options": ["合并 #41", "先不合"],
            "routeTo": "user", "state": "answered", "answer": "合并 #41", "closedBy": "user",
            "createdAt": crate::clock::iso_from_ms(NOW - 8 * 60_000),
            "answeredAt": crate::clock::iso_from_ms(NOW - 5 * 60_000),
        }))
        .unwrap();
        let p = PrOrder {
            url: PR.into(),
            action: Action::Merge,
            words: "合并 #41".into(),
            text: None,
        };
        let none = BTreeSet::new();
        order(&[said("m_1", 4, later)], &[card], &p, NOW, &none, &none).is_ok()
    };
    assert!(merges("#3 绿了就合，#4 一样"));
    // The last three: they clicked on the wrong one.
    for later in [
        "#41 等等",
        "等一下",
        "#3 合了，其他的放着",
        "点错了，是 #3",
        "sorry, I meant #3",
        "#3!",
    ] {
        assert!(!merges(later), "{later}");
    }
}

/// Real Claude, 12/25: both were refused, and the person had two cards to click.
#[test]
fn a_yes_to_the_words_shown_and_a_merge_go_in_one_message() {
    let two = PR.replace("41", "2");
    let quoll = format!(
        "[#41]({PR}) 的检查已通过。给 Mira 的回复草稿：\n\n> Yes, it stays.\n\n要我把这段回复到 [#2]({two}) 吗？"
    );
    let shown = |id: &str, body: &str| {
        let kind = CaptainMessageKind::AssistantText;
        row(id, 2, Origin::CaptainSay, kind, body)
    };
    let mut items = vec![
        shown("m_1", &quoll),
        said("m_2", 1, "可以，发。把 #41 合了"),
    ];
    let merge = PrOrder {
        url: PR.into(),
        action: Action::Merge,
        words: "把 #41 合了".into(),
        text: None,
    };
    let none = BTreeSet::new();
    let merge = order(&items, &[], &merge, NOW, &none, &none);
    assert_eq!(merge, Ok("m_2".to_owned()));
    let post = |text: &str| PrOrder {
        url: two.clone(),
        action: Action::Comment,
        words: "可以，发".into(),
        text: Some(text.into()),
    };
    let agreed = |items: &[CaptainMessage], text: &str| {
        super::super::pr_agreed::agreed(items, &[], &post(text), NOW)
    };
    assert_eq!(agreed(&items, "Yes, it stays.").as_deref(), Some("m_2"));
    assert_eq!(agreed(&items, "Yes, it goes."), None);
    items.push(event(0, &format!("{DONE}comment {two} m_2")));
    assert_eq!(agreed(&items, "Yes, it stays."), None, "once");
    items.truncate(2);
    items.insert(1, shown("m_3", "还有一件事。"));
    assert!(agreed(&items, "Yes, it stays.").is_some(), "news of no PR");
    // Its list of PRs, renewed with the news, is no message to answer, unless it asks something.
    let listed = event(0, "pr-list m_3 -");
    for (body, heard) in [
        ("#2 可以合了，#42 在等检查。", true),
        ("#41 可以合了，要合吗？", false),
        ("#41 可以合了。你同意我就回复 Ana。", false),
        ("#41 可以合了。\n\n> Yes, it goes.", false),
    ] {
        items[1] = shown("m_3", body);
        assert_eq!(agreed(&items, "Yes, it stays."), None, "{body}");
        items.push(listed.clone());
        let found = agreed(&items, "Yes, it stays.");
        assert_eq!(found.is_some(), heard, "{body}");
        items.pop();
    }
    // What ends a turn about news is not in the chat.
    let ends = |turn: &str, body: &str| {
        let kind = CaptainMessageKind::AssistantText;
        let end = row("m_3", 2, Origin::Agent, kind, body);
        CaptainMessage {
            turn_id: turn.into(),
            ..end
        }
    };
    for (turn, body, heard) in [
        ("t", "已告诉用户。", true),
        ("t_2", "ok", true),
        ("t_2", "好的。", true),
        ("t_2", "#2 又有新提交。", false),
    ] {
        items[1] = ends(turn, body);
        let found = agreed(&items, "Yes, it stays.");
        assert_eq!(found.is_some(), heard, "{turn} {body}");
    }
    // Told of news, it sent its list; the person wrote meanwhile, and the turn ends with the answer.
    let answer = CaptainMessage {
        turn_id: "t_3".into(),
        ..row(
            "m_5",
            2,
            Origin::Agent,
            CaptainMessageKind::AssistantText,
            &quoll,
        )
    };
    let list = CaptainMessage {
        turn_id: "t_3".into(),
        ..shown("m_4", "#41 可以合。")
    };
    let mut items = vec![list, said("m_6", 3, "Mira 问的怎么回？"), answer];
    items.push(said("m_2", 1, "发吧"));
    let yes = PrOrder {
        words: "发吧".into(),
        ..post("Yes, it stays.")
    };
    let hears =
        |items: &[CaptainMessage]| super::super::pr_agreed::agreed(items, &[], &yes, NOW).is_some();
    assert!(hears(&items));
    items.remove(1);
    assert!(!hears(&items), "nobody asked: the chat leaves it out");
}

/// Real Claude, 12/25: "合并" on one card, then "加目录" on another a moment later, and the merge was
/// refused because "the person said something against it".
#[test]
fn an_answer_about_something_else_undoes_no_click() {
    let p = PrOrder {
        url: PR.into(),
        action: Action::Merge,
        words: "合并".into(),
        text: None,
    };
    let card = |id: &str, min_ago: i64, body: &str, answer: &str| -> Ask {
        serde_json::from_value(json!({
            "id": id, "author": "captain", "kind": "question", "body": body,
            "routeTo": "user", "state": "answered", "answer": answer, "closedBy": "user",
            "createdAt": crate::clock::iso_from_ms(NOW - 60 * 60_000),
            "answeredAt": crate::clock::iso_from_ms(NOW - min_ago * 60_000),
        }))
        .unwrap()
    };
    let after = |body: &str, answer: &str| {
        let cards = [
            card("a_1", 5, &format!("要合并 {PR} 吗？"), "合并"),
            card("a_2", 4, body, answer),
        ];
        let echo = format!("Answer to your question a_2:\n> {body}\n{answer}");
        let none = (BTreeSet::new(), BTreeSet::new());
        order(&[said("m_9", 3, &echo)], &cards, &p, NOW, &none.0, &none.1)
    };
    assert_eq!(
        after("README 要不要加一个目录？", "加目录"),
        Ok("a_1".into())
    );
    assert_eq!(after("空的分类要不要显示？", "保持现状"), Ok("a_1".into()));
    assert!(after("README 要不要加一个目录？", "先别合并，等我看看").is_err());
    assert!(after("要不要等 Rosa 看过再合并？", "等 Rosa").is_err());
}

/// Real Claude, 12/26: a click was held up by later words, and the reason given came from an older
/// card with the same choice.
#[test]
fn a_refusal_gives_the_reason_of_the_newest_words() {
    let card = |id: &str, min_ago: i64, body: &str| -> Ask {
        serde_json::from_value(json!({
            "id": id, "author": "captain", "kind": "question", "body": body,
            "options": ["合并 #41", "先不合"],
            "routeTo": "user", "state": "answered", "answer": "合并 #41", "closedBy": "user",
            "createdAt": crate::clock::iso_from_ms(NOW - 60 * 60_000),
            "answeredAt": crate::clock::iso_from_ms(NOW - min_ago * 60_000),
        }))
        .unwrap()
    };
    let older = card("a_1", 30, &format!("两个都合吗？{PR} 等 #40 先合"));
    let newer = card("a_2", 5, &format!("合并 {PR} 吗？"));
    let p = PrOrder {
        url: PR.into(),
        action: Action::Merge,
        words: "合并 #41".into(),
        text: None,
    };
    let none = BTreeSet::new();
    let items = [said("m_1", 4, "#41 先等等")];
    for cards in [[older.clone(), newer.clone()], [newer, older]] {
        let no = order(&items, &cards, &p, NOW, &none, &none).unwrap_err();
        assert!(no.contains("against it afterwards"), "{no}");
    }
}

/// The first message of a new chat, before Quoll opened any PR (real Claude, 12/26).
#[test]
fn a_number_is_enough_in_the_only_repository() {
    let p = PrOrder {
        url: PR.into(),
        action: Action::Merge,
        words: "合并 #41".into(),
        text: None,
    };
    let open: BTreeMap<String, String> = [(PR.to_owned(), String::new())].into();
    let none = BTreeSet::new();
    let given = |alone: bool| {
        let items = [said("m_1", 1, "合并 #41")];
        super::order(&items, &[], &p, NOW, (&open, &open), (&none, alone)).is_ok()
    };
    assert!(given(true));
    assert!(!given(false));
}
