use super::runs::{local_label, short};
use super::*;

fn lines(cols: usize, color: bool) -> String {
    let Ok(r) = Report::parse(&fixtures::report()) else {
        panic!("fixture parses")
    };
    plain(&render(&r, Lang::Zh, cols, color))
}

#[test]
fn an_estimated_cost_says_why_it_is_one() {
    let mut v = fixtures::report();
    v["tasks"][0]["subtree"]["costIsEstimate"] = serde_json::json!(true);
    let Ok(r) = Report::parse(&v) else {
        panic!("fixture parses")
    };
    assert!(plain(&render(&r, Lang::Zh, 100, false)).contains("~$ 是估算"));
    assert!(!lines(100, false).contains("~$ 是估算"));
}

/// They are in no run and no task's figures, so the total said less than was spent.
#[test]
fn plan_checks_are_named_with_what_everything_cost() {
    let mut v = fixtures::report();
    v["tasks"][0]["subtree"]["costUsd"] = serde_json::json!(1.5);
    let mut plan = v["tasks"][0]["subtree"].clone();
    plan["runs"] = serde_json::json!(2);
    plan["costUsd"] = serde_json::json!(0.25);
    v["planning"] = plan;
    let Ok(r) = Report::parse(&v) else {
        panic!("fixture parses")
    };
    let text = plain(&render(&r, Lang::Zh, 100, false));
    assert!(
        text.contains("另有 2 次计划检查 $0.25 · 加上共 $1.75"),
        "{text}"
    );
    assert!(!lines(100, false).contains("计划检查"), "none, no line");
}

#[test]
fn the_fixture_matches_the_protocol_snapshot() {
    let Ok(api) = captain_protocol::Api::get() else {
        panic!("api")
    };
    if let Err(e) = api.check_result("task.report", &fixtures::report()) {
        panic!("{e:?}");
    }
}

#[test]
fn golden_100_columns_plain() {
    if std::env::var_os("CAPTAIN_BLESS").is_some() {
        let _ = std::fs::write(
            concat!(env!("CARGO_MANIFEST_DIR"), "/src/report_golden_100.txt"),
            format!("{}\n", lines(100, false)),
        );
        let _ = std::fs::write(
            concat!(env!("CARGO_MANIFEST_DIR"), "/src/report_golden_60.txt"),
            format!("{}\n", lines(60, false)),
        );
    }
    let out = lines(100, false);
    let want = include_str!("../report_golden_100.txt");
    assert_eq!(out, want.trim_end(), "\n{out}");
    let narrow = lines(60, false);
    let want = include_str!("../report_golden_60.txt");
    assert_eq!(narrow, want.trim_end(), "\n{narrow}");
}

#[test]
fn no_line_is_wider_than_asked() {
    for cols in [40, 60, 80, 120] {
        for l in lines(cols, false).lines() {
            assert!(l.width() <= cols, "{cols}: {l:?} is {}", l.width());
        }
    }
}

#[test]
fn without_colour_kinds_have_their_own_glyphs_and_with_colour_one() {
    let plain = lines(80, false);
    assert!(plain.contains('▓') && plain.contains('░'), "{plain}");
    let col = lines(80, true);
    assert!(!col.contains('▓'), "{col}");
}

#[test]
fn ansi_only_adds_escape_codes() {
    let Ok(report) = Report::parse(&fixtures::report()) else {
        panic!("parse")
    };
    let rendered = render(&report, Lang::Zh, 80, true);
    let a = ansi(&rendered);
    assert!(a.contains("\x1b[35m"));
    let stripped: String = {
        let mut s = String::new();
        let mut esc = false;
        for c in a.chars() {
            match (esc, c) {
                (false, '\x1b') => esc = true,
                (true, 'm') => esc = false,
                (true, _) => {}
                (false, c) => s.push(c),
            }
        }
        s
    };
    assert_eq!(stripped, plain(&rendered));
}

#[test]
fn helpers() {
    assert_eq!(dur(400), "0.4s");
    assert_eq!(dur(12_400), "12s");
    assert_eq!(dur(185_000), "3m05s");
    assert_eq!(dur(3_720_000), "1h02m");
    assert_eq!(count(850), "850");
    assert_eq!(count(12_345), "12.3k");
    assert_eq!(count(1_250_000), "1.2M");
    assert_eq!(money(0.004, false), "<$0.01");
    assert_eq!(money(1.5, true), "~$1.50");
    assert_eq!(epoch_ms("1970-01-02T00:00:01.5Z"), Some(86_400_000 + 1500));
    assert_eq!(epoch_ms("2026-12-19T07:40:02Z").map(|t| t % 1000), Some(0));
    assert_eq!(epoch_ms("nope"), None);
    assert_eq!(shares(&[90, 10, 0, 1], 10), vec![8, 1, 0, 1]);
    assert_eq!(shares(&[0, 0], 10), vec![0, 0]);
    assert_eq!(mini_bar(50, 100, 8), "████");
    assert_eq!(mini_bar(1, 100, 8), "▏");
    assert_eq!(short("r_000000000000000000000000aaaa1111"), "r_aaaa1111");
}

#[test]
fn parser_labels_read_in_the_ui_language() {
    assert_eq!(local_label("waiting for input", Lang::Zh), "等输入");
    assert_eq!(local_label("reply: Built it.", Lang::Zh), "回复：Built it.");
    assert_eq!(local_label("→ Bash ×2", Lang::Zh), "调用 Bash ×2");
    assert_eq!(local_label("sleep 0.3", Lang::Zh), "sleep 0.3");
}

#[test]
fn an_empty_report_says_so() {
    let r = Report::default();
    assert_eq!(
        plain(&render(&r, Lang::Zh, 80, false)),
        "这个任务还没有报告"
    );
}

#[test]
fn in_english_no_chinese_is_left_but_the_persons_own() {
    let mut v = fixtures::report();
    v["tasks"][0]["subtree"]["costIsEstimate"] = serde_json::json!(true);
    let mut plan = v["tasks"][0]["subtree"].clone();
    plan["runs"] = serde_json::json!(1);
    v["planning"] = plan;
    // Titles, labels and hints are the task's own words or the daemon's.
    let Ok(mut r) = Report::parse(&v) else {
        panic!("fixture parses")
    };
    r.tasks.iter_mut().for_each(|t| t.title = "t".into());
    r.hints.iter_mut().for_each(|h| h.message = "h".into());
    for s in r.runs.iter_mut().flat_map(|x| &mut x.segments) {
        s.label = "l".into();
    }
    let han = |s: &str| {
        s.chars().any(|c| {
            ('\u{3000}'..='\u{9fff}').contains(&c) || ('\u{ff00}'..='\u{ffef}').contains(&c)
        })
    };
    for cols in [60, 100] {
        let text = plain(&render(&r, Lang::En, cols, false));
        let left: Vec<&str> = text.lines().filter(|l| han(l)).collect();
        assert!(left.is_empty(), "{left:#?}");
        assert!(text.contains("plus 1 plan check "), "{text}");
    }
    r.runs.clear();
    assert!(!han(&plain(&render(&r, Lang::En, 100, false))));
}
