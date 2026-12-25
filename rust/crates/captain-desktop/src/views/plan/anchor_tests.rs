use super::super::data::fixtures::node;
use super::super::data::{Anchor, Plan, Section};
use super::*;

fn section(task: &str, field: Field, line: usize, col: usize) -> Section {
    Section {
        task_id: task.into(),
        field,
        line,
        col,
    }
}

/// The shape core writes: `# title`, the prose, then `### 1 title` and the brief.
fn data() -> (PlanData, PlanDoc) {
    let mut a = node("t_a", Some("t_r"), "后端接口");
    a.brief = "重试三次再报错，🙂 第二句\n第二行".into();
    let d = PlanData {
        root_id: "t_r".into(),
        nodes: vec![node("t_r", None, "登录改版"), a],
        ..PlanData::default()
    };
    let doc = PlanDoc {
        plan: Some(Plan {
            mockup: None,
            prose: "目标：两周内上线".into(),
            version: 1,
            parts: None,
        }),
        markdown: "# 登录改版\n\n## Plan\n\n目标：两周内上线\n\n## Tasks\n\n### 1 后端接口\n\n重试三次再报错，🙂 第二句\n第二行\n"
            .into(),
        sections: vec![
            section("t_r", Field::Title, 0, 2),
            section("t_r", Field::PlanProse, 4, 0),
            section("t_a", Field::Title, 8, 6),
            section("t_a", Field::Brief, 10, 0),
        ],
    };
    (d, doc)
}

fn range_of(doc: &PlanDoc, s: &str) -> Range<usize> {
    let i = doc.markdown.find(s).unwrap_or(usize::MAX);
    i..i + s.len()
}

fn thread(id: &str, field: Field, anchor: Option<Anchor>, state: &str) -> Thread {
    Thread {
        spot: None,
        id: id.into(),
        task_id: "t_a".into(),
        field,
        quote: String::new(),
        anchor,
        label: None,
        state: state.into(),
        comments: Vec::new(),
    }
}

#[test]
fn every_field_is_found_where_core_put_it() {
    let (d, doc) = data();
    let all = spans(&d, &doc);
    let got: Vec<(&str, Field, &str)> = all
        .iter()
        .map(|s| (s.task_id.as_str(), s.field, &doc.markdown[s.range.clone()]))
        .collect();
    assert_eq!(
        got,
        [
            ("t_r", Field::Title, "登录改版"),
            ("t_r", Field::PlanProse, "目标：两周内上线"),
            ("t_a", Field::Title, "后端接口"),
            ("t_a", Field::Brief, "重试三次再报错，🙂 第二句\n第二行"),
        ]
    );
}

#[test]
fn a_stale_section_is_left_out_not_misplaced() {
    let (mut d, doc) = data();
    // The tree moved on before PLAN.md was read again.
    d.nodes[1].brief = "别的".into();
    assert!(!spans(&d, &doc).iter().any(|s| s.field == Field::Brief));
}

#[test]
fn a_selection_quotes_exactly_its_words_with_context() {
    let (d, doc) = data();
    let q = quote_at(&d, &doc, range_of(&doc, "三次再报错")).unwrap_or_else(|| unreachable!());
    assert_eq!((q.task_id.as_str(), q.field), ("t_a", Field::Brief));
    assert_eq!(q.quote, "三次再报错");
    assert_eq!(q.prefix, "重试");
    assert_eq!(q.suffix, "，🙂 第二句\n第二行");
    let p = q.params("五次吧 ");
    assert_eq!(p["body"], "五次吧");
    assert_eq!(p["field"], "brief");
    // A drag that starts on the line break still anchors on the words.
    let q = quote_at(&d, &doc, range_of(&doc, "\n第二行")).unwrap_or_else(|| unreachable!());
    assert_eq!(q.quote, "第二行");
}

#[test]
fn a_selection_never_spans_two_fields_and_headings_alone_quote_nothing() {
    let (d, doc) = data();
    // From the task title down into its brief: most of it is the brief.
    let from = range_of(&doc, "后端接口").start;
    let to = range_of(&doc, "第二行").end;
    let q = quote_at(&d, &doc, from..to).unwrap_or_else(|| unreachable!());
    assert_eq!(q.field, Field::Brief);
    assert!(q.quote.starts_with("重试") && q.quote.ends_with("第二行"));
    // "## Tasks" is PLAN.md's own words.
    assert!(quote_at(&d, &doc, range_of(&doc, "## Tasks")).is_none());
    // Starting in a heading quotes the field the drag reaches most of.
    let from = range_of(&doc, "### 1").start;
    let q = quote_at(&d, &doc, from..range_of(&doc, "重试").end).unwrap_or_else(|| unreachable!());
    assert_eq!((q.field, q.quote.as_str()), (Field::Title, "后端接口"));
}

#[test]
fn context_is_cut_at_32_utf16_units() {
    let (mut d, mut doc) = data();
    let long = "甲".repeat(40);
    doc.plan = Some(Plan {
        mockup: None,
        prose: format!("{long}乙{long}"),
        version: 1,
        parts: None,
    });
    doc.markdown = format!("# 登录改版\n\n## Plan\n\n{long}乙{long}\n");
    doc.sections.truncate(2);
    d.nodes.truncate(1);
    let q = quote_at(&d, &doc, range_of(&doc, "乙")).unwrap_or_else(|| unreachable!());
    assert_eq!(q.prefix, "甲".repeat(32));
    assert_eq!(q.suffix, "甲".repeat(32));
}

#[test]
fn threads_map_back_to_source_bytes() {
    let (mut d, doc) = data();
    // "三次再报错" is UTF-16 units 2..7; "🙂" is two units (8..10).
    d.threads = vec![
        thread(
            "ct_1",
            Field::Brief,
            Some(Anchor { start: 2, end: 7 }),
            "open",
        ),
        thread(
            "ct_2",
            Field::Brief,
            Some(Anchor { start: 8, end: 10 }),
            "open",
        ),
        thread("ct_3", Field::Node, None, "open"),
        thread(
            "ct_4",
            Field::Brief,
            Some(Anchor { start: 0, end: 2 }),
            "resolved",
        ),
        thread(
            "ct_5",
            Field::Brief,
            Some(Anchor { start: 0, end: 2 }),
            "orphaned",
        ),
        // Half a surrogate pair: refused, not drawn across a character.
        thread(
            "ct_6",
            Field::Brief,
            Some(Anchor { start: 9, end: 10 }),
            "open",
        ),
        thread(
            "ct_7",
            Field::Brief,
            Some(Anchor { start: 0, end: 999 }),
            "open",
        ),
    ];
    let got: Vec<(String, &str)> = highlights(&d, &doc)
        .into_iter()
        .map(|(id, r)| (id, &doc.markdown[r]))
        .collect();
    assert_eq!(
        got,
        [
            ("ct_3".to_owned(), "后端接口"),
            ("ct_1".to_owned(), "三次再报错"),
            ("ct_2".to_owned(), "🙂"),
        ]
    );
}

#[test]
fn a_new_quote_lands_where_core_will_anchor_it() {
    let (mut d, doc) = data();
    let sel = range_of(&doc, "第二行");
    let q = quote_at(&d, &doc, sel.clone()).unwrap_or_else(|| unreachable!());
    // Core anchors at prefix's length in UTF-16 units (the quote is unique here).
    let start = q.prefix.encode_utf16().count();
    let end = start + q.quote.encode_utf16().count();
    d.threads = vec![thread(
        "ct_1",
        Field::Brief,
        Some(Anchor { start, end }),
        "open",
    )];
    assert_eq!(highlights(&d, &doc), [("ct_1".to_owned(), sel)]);
}
