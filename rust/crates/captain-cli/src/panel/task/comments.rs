//! Confluence-style comments on PLAN.md (TS TUI `plancomments.ts`, #164): which field a line of
//! PLAN.md belongs to, what `c` quotes, and the document with every thread drawn under the last
//! line it quotes. Offsets are UTF-16 units, as core's anchors are (TS parity).

use std::collections::{BTreeMap, BTreeSet};

use super::markdown::{MdRow, MdSeg, MdStyle, text_width, wrap_segs};
use super::plandata::{Field, PlanData, PlanDoc, Section, Thread};

/// Same as core's anchor context: enough to tell repeats apart.
const CONTEXT_UNITS: usize = 32;

fn u16s(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// The current text of a field PLAN.md copies verbatim (core plans/markdown).
#[must_use]
pub fn field_text(d: &PlanData, doc: &PlanDoc, task: &str, field: Field) -> Option<String> {
    let t = |s: &str| s.trim_end_matches('\n').to_owned();
    match field {
        Field::PlanProse => Some(t(doc.prose())),
        Field::Node => None,
        Field::Title => d.node(task).map(|n| n.title.clone()),
        Field::Brief => d.node(task).map(|n| t(&n.brief)),
        Field::Acceptance => d.node(task).map(|n| t(&n.acceptance)),
    }
}

/// The field a PLAN.md source line belongs to, its text, and the line's index inside it.
#[must_use]
pub fn field_at<'a>(
    d: &PlanData,
    doc: &'a PlanDoc,
    line: usize,
) -> Option<(&'a Section, String, usize)> {
    doc.sections.iter().find_map(|s| {
        let text = field_text(d, doc, &s.task_id, s.field)?;
        let n = text.split('\n').count();
        (line >= s.line && line < s.line + n).then(|| (s, text, line - s.line))
    })
}

/// What `c` sends for source lines `from..=to`: whole lines of one field, with context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quote {
    pub task_id: String,
    pub field: Field,
    pub quote: String,
    pub prefix: String,
    pub suffix: String,
}

#[must_use]
pub fn quote_for(d: &PlanData, doc: &PlanDoc, from: usize, to: usize) -> Option<Quote> {
    let (section, text, index) = field_at(d, doc, from)?;
    let lines: Vec<&str> = text.split('\n').collect();
    // A selection that runs past its field keeps to it: a quote never spans two fields.
    let last = (lines.len() - 1).min(index + to.saturating_sub(from));
    let quote = lines[index..=last].join("\n");
    if quote.trim().is_empty() {
        return None;
    }
    let start: usize = lines[..index]
        .iter()
        .map(|l| l.encode_utf16().count() + 1)
        .sum();
    let all = u16s(&text);
    let end = start + quote.encode_utf16().count();
    Some(Quote {
        task_id: section.task_id.clone(),
        field: section.field,
        quote,
        prefix: String::from_utf16_lossy(&all[start.saturating_sub(CONTEXT_UNITS)..start]),
        suffix: String::from_utf16_lossy(&all[end..(end + CONTEXT_UNITS).min(all.len())]),
    })
}

/// Source lines a thread sits on now: its quote's lines, or its task's title line for `node`.
#[must_use]
pub fn thread_lines(
    d: &PlanData,
    doc: &PlanDoc,
    t: &Thread,
    field: Field,
) -> Option<(usize, usize)> {
    let title_line = || {
        doc.sections
            .iter()
            .find(|s| s.task_id == t.task_id && s.field == Field::Title)
            .map(|s| (s.line, s.line))
    };
    if field == Field::Node {
        return title_line();
    }
    let anchor = t.anchor?;
    let s = doc
        .sections
        .iter()
        .find(|s| s.task_id == t.task_id && s.field == field)?;
    let text = u16s(&field_text(d, doc, &t.task_id, field)?);
    let line_of = |i: usize| {
        s.line
            + text[..i.min(text.len())]
                .iter()
                .filter(|&&c| c == 0x0A)
                .count()
    };
    Some((
        line_of(anchor.start),
        line_of(anchor.start.max(anchor.end.saturating_sub(1))),
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Head,
    Body,
    Done,
    Orphan,
}

/// A row of the plan document as drawn: PLAN.md, or a comment shown under the line it is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanRow {
    Md {
        src: usize,
        segs: Vec<MdSeg>,
        commented: bool,
    },
    Comment {
        thread: String,
        text: String,
        tone: Tone,
    },
}

impl PlanRow {
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Self::Md { segs, .. } => segs.iter().map(|s| s.text.as_str()).collect(),
            Self::Comment { text, .. } => text.clone(),
        }
    }
}

/// PLAN.md rows with every thread drawn inline under the last line it quotes (TUI.md §3). Resolved
/// threads fold to one line; orphaned ones gather at the end, not lost.
#[must_use]
pub fn with_comments(d: &PlanData, doc: &PlanDoc, rows: &[MdRow], width: usize) -> Vec<PlanRow> {
    let mut under: BTreeMap<usize, Vec<&Thread>> = BTreeMap::new();
    let mut lit: BTreeSet<usize> = BTreeSet::new();
    let mut orphans: Vec<&Thread> = Vec::new();
    for t in &d.threads {
        // A resolved thread whose text has since changed (often by the fix it asked for) stays under
        // its task's title, so the answer can still be read.
        let at = if t.state == "orphaned" {
            None
        } else {
            thread_lines(d, doc, t, t.field).or_else(|| {
                t.resolved()
                    .then(|| thread_lines(d, doc, t, Field::Node))
                    .flatten()
            })
        };
        let Some((first, last)) = at else {
            if !t.resolved() {
                orphans.push(t);
            }
            continue;
        };
        if t.state == "open" {
            lit.extend(first..=last);
        }
        under.entry(last).or_default().push(t);
    }
    let mut out = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        out.push(PlanRow::Md {
            src: r.src,
            segs: r.segs.clone(),
            commented: lit.contains(&r.src),
        });
        // After the last row of the source line.
        if rows.get(i + 1).is_some_and(|n| n.src == r.src) {
            continue;
        }
        for t in under.get(&r.src).into_iter().flatten() {
            out.extend(thread_rows(d, t, width, false));
        }
    }
    if let Some(first) = orphans.first() {
        out.push(PlanRow::Comment {
            thread: first.id.clone(),
            text: "── 找不到原文的评论（原文改了或任务删了）──".into(),
            tone: Tone::Orphan,
        });
        for t in &orphans {
            out.extend(thread_rows(d, t, width, true));
        }
    }
    out
}

fn first_line(s: &str) -> String {
    let l = s.split('\n').next().unwrap_or("");
    if l.chars().count() > 24 {
        format!("{}…", l.chars().take(24).collect::<String>())
    } else {
        l.to_owned()
    }
}

/// Cut to `width` cells, with … when cut.
#[must_use]
pub fn truncate(s: &str, width: usize) -> String {
    if text_width(s) <= width {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = text_width(&c.to_string());
        if w + cw + 1 > width {
            break;
        }
        out.push(c);
        w += cw;
    }
    out.push('…');
    out
}

fn wrap_plain(text: &str, width: usize) -> Vec<String> {
    text.split('\n')
        .flat_map(|para| {
            wrap_segs(&[MdSeg::new(para, MdStyle::Text)], width.max(1), None)
                .into_iter()
                .map(|r| r.into_iter().map(|s| s.text).collect::<String>())
        })
        .collect()
}

fn thread_rows(d: &PlanData, t: &Thread, width: usize, orphan: bool) -> Vec<PlanRow> {
    let row = |text: String, tone: Tone| PlanRow::Comment {
        thread: t.id.clone(),
        text,
        tone,
    };
    if t.resolved() {
        let first = t.comments.first();
        // The count stays at the end however narrow the pane: the gist gives way first.
        let count = format!("（{} 条）", t.comments.len());
        let lead = format!(
            "  ✓ 已解决 · {}：",
            d.author(first.map_or("", |c| c.author.as_str()))
        );
        let room = width
            .saturating_sub(text_width(&lead) + text_width(&count))
            .max(1);
        let gist = truncate(&first_line(first.map_or("", |c| c.body.as_str())), room);
        return vec![row(format!("{lead}{gist}{count}"), Tone::Done)];
    }
    let label = t
        .label
        .as_ref()
        .map_or(String::new(), |l| format!("[{l}] "));
    let place = if t.field == Field::Node {
        "（整个节点）".to_owned()
    } else if orphan {
        format!("「{}」", first_line(&t.quote))
    } else {
        String::new()
    };
    let mut out = Vec::new();
    for (i, c) in t.comments.iter().enumerate() {
        let mut lead = if i == 0 {
            format!("  💬 {label}{place}")
        } else {
            "     ↳ ".to_owned()
        };
        let text = format!("{}：{}", d.author(&c.author), c.body);
        if width.saturating_sub(text_width(&lead)) < 8 {
            // Too narrow to share a row: the lead gets its own and the words all hang below it.
            out.push(row(
                truncate(&lead, width),
                if i == 0 { Tone::Head } else { Tone::Body },
            ));
            lead = " ".repeat(7);
        }
        let first_w = width.saturating_sub(text_width(&lead)).max(8);
        // The lead takes room on the first row only (a label can be long); later rows hang at 7.
        let head = wrap_plain(&text, first_w)
            .into_iter()
            .next()
            .unwrap_or_default();
        let tail = text.get(head.len()..).unwrap_or("").trim_start_matches(' ');
        let tail = tail.strip_prefix('\n').unwrap_or(tail);
        let mut all = vec![head];
        if !tail.is_empty() {
            all.extend(wrap_plain(tail, width.saturating_sub(7).max(8)));
        }
        for (j, l) in all.into_iter().enumerate() {
            let tone = if i == 0 && j == 0 {
                Tone::Head
            } else {
                Tone::Body
            };
            let pre = if j == 0 { lead.clone() } else { " ".repeat(7) };
            out.push(row(format!("{pre}{l}"), tone));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::markdown::render_markdown;
    use super::super::plandata::fixtures::node;
    use super::super::plandata::{Anchor, Comment, Plan};
    use super::*;

    fn data() -> (PlanData, PlanDoc) {
        let mut a = node("t_a", Some("t_r"), "后端接口");
        a.brief = "重试三次再报错\n第二行".into();
        let d = PlanData {
            root_id: "t_r".into(),
            nodes: vec![node("t_r", None, "登录改版"), a],
            ..PlanData::default()
        };
        let doc = PlanDoc {
            plan: Some(Plan {
                prose: "目标".into(),
                version: 1,
            }),
            markdown: "# 登录改版\n\n目标\n\n## 后端接口\n\n重试三次再报错\n第二行\n".into(),
            sections: vec![
                Section {
                    task_id: "t_r".into(),
                    field: Field::Title,
                    line: 0,
                },
                Section {
                    task_id: "t_r".into(),
                    field: Field::PlanProse,
                    line: 2,
                },
                Section {
                    task_id: "t_a".into(),
                    field: Field::Title,
                    line: 4,
                },
                Section {
                    task_id: "t_a".into(),
                    field: Field::Brief,
                    line: 6,
                },
            ],
        };
        (d, doc)
    }

    fn thread(
        id: &str,
        field: Field,
        anchor: Option<Anchor>,
        state: &str,
        bodies: &[&str],
    ) -> Thread {
        Thread {
            id: id.into(),
            task_id: "t_a".into(),
            field,
            quote: "重试三次再报错".into(),
            anchor,
            label: None,
            state: state.into(),
            comments: bodies
                .iter()
                .map(|b| Comment {
                    id: "c".into(),
                    author: "user".into(),
                    body: (*b).into(),
                })
                .collect(),
        }
    }

    #[test]
    fn quotes_whole_lines_of_one_field() {
        let (d, doc) = data();
        let q = quote_for(&d, &doc, 7, 9).unwrap();
        assert_eq!(q.field, Field::Brief);
        assert_eq!(q.quote, "第二行");
        assert_eq!(q.prefix, "重试三次再报错\n");
        assert_eq!(q.suffix, "");
        let q = quote_for(&d, &doc, 6, 6).unwrap();
        assert_eq!(q.suffix, "\n第二行");
        assert!(quote_for(&d, &doc, 1, 1).is_none());
        assert_eq!(quote_for(&d, &doc, 4, 4).unwrap().field, Field::Title);
    }

    #[test]
    fn threads_sit_under_their_lines_and_orphans_gather_at_the_end() {
        let (mut d, doc) = data();
        d.threads = vec![
            thread(
                "ct_1",
                Field::Brief,
                Some(Anchor { start: 0, end: 7 }),
                "open",
                &["五次吧", "好的"],
            ),
            thread("ct_2", Field::Node, None, "open", &["拆成两个"]),
            thread("ct_3", Field::Brief, None, "orphaned", &["旧的"]),
            thread(
                "ct_4",
                Field::Brief,
                Some(Anchor { start: 0, end: 7 }),
                "resolved",
                &["已改", "嗯"],
            ),
        ];
        let rows = with_comments(&d, &doc, &render_markdown(&doc.markdown, 60), 60);
        let t: Vec<String> = rows.iter().map(PlanRow::text).collect();
        let at = |s: &str| t.iter().position(|l| l.contains(s)).unwrap();
        assert_eq!(at("💬 你：五次吧"), at("重试三次再报错") + 1);
        assert!(t[at("💬 你：五次吧") + 1].contains("↳ 你：好的"));
        assert_eq!(at("（整个节点）你：拆成两个"), at("后端接口") + 1);
        assert!(t.iter().any(|l| l == "  ✓ 已解决 · 你：已改（2 条）"));
        assert!(at("找不到原文的评论") > at("第二行"));
        assert!(t[at("找不到原文的评论") + 1].contains("「重试三次再报错」你：旧的"));
        let lit = rows.iter().any(|r| {
            matches!(
                r,
                PlanRow::Md {
                    src: 6,
                    commented: true,
                    ..
                }
            )
        });
        assert!(lit);
    }

    #[test]
    fn long_comments_wrap_and_stay_in_width() {
        let (mut d, doc) = data();
        d.threads = vec![thread(
            "ct_1",
            Field::Brief,
            Some(Anchor { start: 0, end: 7 }),
            "open",
            &["这是一条很长很长很长很长很长很长很长的评论"],
        )];
        let rows = with_comments(&d, &doc, &render_markdown(&doc.markdown, 20), 20);
        let comments: Vec<String> = rows
            .iter()
            .filter(|r| matches!(r, PlanRow::Comment { .. }))
            .map(PlanRow::text)
            .collect();
        assert!(comments.len() > 2);
        for c in &comments {
            assert!(text_width(c) <= 20, "{c}");
        }
    }
}
