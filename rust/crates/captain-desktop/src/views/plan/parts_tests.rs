use super::super::data::{Plan, PlanDoc, PlanNode, Section};
use super::*;

/// As core renders the parts below (`captain-core` `plans/parts.rs`).
const PROSE: &str = "Retry calls that are safe.\n\nno PR · one doc\n\n### Decisions\n\n**Python**\n\n\
Quick to write.\n\n`src/retry.py`\n\n````py\ndef f():\n    pass\n```\n````\n\nAlternative: Rust\n\n\
```rs\nfn f() {}\n```\n\n### Risks\n\n**Done twice**\n\nTwo tasks.\n\nList them first.\n\n### Notes\n\na\n\n# b\n\nc";

pub fn sample() -> Parts {
    let code = |path: Option<&str>, code: &str| {
        Some(Snippet {
            path: path.map(Into::into),
            code: code.into(),
        })
    };
    Parts {
        goal: "Retry calls that are safe.".into(),
        facts: vec!["no PR".into(), "one doc".into()],
        decisions: vec![Decision {
            choice: "Python".into(),
            why: "Quick to write.".into(),
            alternative: Some("Rust".into()),
            snippet: code(Some("src/retry.py"), "def f():\n    pass\n```"),
            alternative_snippet: code(None, "fn f() {}"),
        }],
        risks: vec![Risk {
            what: "Done twice".into(),
            consequence: "Two tasks.".into(),
            guard: Some("List them first.".into()),
        }],
        notes: Some("a\n\n# b\n\nc".into()),
    }
}

fn data(parts: Option<Parts>) -> PlanData {
    let head = "# T\n\nbrief\n\n## Plan\n\n";
    PlanData {
        root_id: "t_1".into(),
        nodes: vec![PlanNode {
            id: "t_1".into(),
            title: "T".into(),
            ..PlanNode::default()
        }],
        doc: Some(PlanDoc {
            plan: Some(Plan {
                prose: PROSE.into(),
                version: 1,
                parts,
            }),
            markdown: format!("{head}{PROSE}\n"),
            sections: [(Field::Title, 0, 2), (Field::PlanProse, 6, 0)]
                .into_iter()
                .map(|(field, line, col)| Section {
                    task_id: "t_1".into(),
                    field,
                    line,
                    col,
                })
                .collect(),
        }),
        ..PlanData::default()
    }
}

#[test]
fn every_part_is_found_in_the_text() {
    let d = data(Some(sample()));
    let md = &d
        .doc
        .as_ref()
        .map(|x| x.markdown.clone())
        .unwrap_or_default();
    let got: Vec<(What, &str)> = pieces(&d, None)
        .into_iter()
        .map(|(w, r)| (w, md[r].trim()))
        .collect();
    assert_eq!(
        got,
        [
            (What::Title, "T"),
            (What::Brief, "brief"),
            (What::Goal, "Retry calls that are safe."),
            (What::Facts, "no PR · one doc"),
            (What::Choice(0), "Python"),
            (What::Why(0), "Quick to write."),
            (What::Code(0), "````py\ndef f():\n    pass\n```\n````"),
            (What::Alternative(0), "Rust"),
            (What::OtherCode(0), "```rs\nfn f() {}\n```"),
            (What::Risk(0), "Done twice"),
            (What::Consequence(0), "Two tasks."),
            (What::Guard(0), "List them first."),
            (What::Notes, "a"),
            (What::Notes, "# b\n\nc"),
        ]
    );
}

#[test]
fn parts_the_text_does_not_say_show_as_prose() {
    let mut other = sample();
    other.decisions[0].why = "Slow.".into();
    for parts in [None, Some(other)] {
        let d = data(parts);
        assert!(by_part(&d).is_none());
        assert!(pieces(&d, None).iter().all(|(w, _)| *w == What::Text));
    }
}

#[test]
fn only_a_change_has_added_and_removed_lines() {
    let block = "```diff\n a\n-b\n+cc\n\n }\n```\n";
    let got: Vec<(&str, bool)> = diff_lines(block)
        .into_iter()
        .map(|(r, added)| (&block[r], added))
        .collect();
    assert_eq!(got, [("-b", false), ("+cc", true)]);
    assert!(diff_lines("```py\nx = (\n  -1\n- 2)\n```").is_empty());
    assert!(diff_lines("").is_empty());
}
