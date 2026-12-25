use super::super::data::{Plan, PlanDoc, PlanNode, Section};
use super::*;

/// As core renders the parts below (`captain-core` `plans/parts.rs`).
const PROSE: &str = "Retry calls that are safe.\n\nBackground: The net drops.\n\nno PR · one doc\n\nSites for the browser: www.example.com, a.test\n\nProblem: It fails.\n\nToday: Once.\n\n```mermaid\nflowchart LR\na --> b\n```\n\nAfter: Again.\n\nApproach: The client.\n\nLeft out: x · y\n\n### Decisions\n\nTo decide: Language?\n\nBackground: New here.\n\n\
**Python**\n\nQuick to write.\n\nFor: Small\n\nEffort: A day\n\n`src/retry.py`\n\n````py\ndef f():\n    pass\n```\n````\n\nAlternative: Rust\n\n\
Against: Slow\n\n```rs\nfn f() {}\n```\n\nAlternative: Go\n\n### Risks\n\n**Done twice**\n\nTwo tasks.\n\nList them first.\n\n### Notes\n\na\n\n# b\n\nc";

pub fn sample() -> Parts {
    let code = |path: Option<&str>, code: &str| {
        Some(Snippet {
            path: path.map(Into::into),
            code: code.into(),
        })
    };
    Parts {
        goal: "Retry calls that are safe.".into(),
        background: Some("The net drops.".into()),
        opening: Some(Opening {
            problem: "It fails.".into(),
            today: Some(Picture {
                text: "Once.".into(),
                drawing: Some("flowchart LR\na --> b".into()),
            }),
            after: Some(Picture {
                text: "Again.".into(),
                drawing: None,
            }),
            approach: Some("The client.".into()),
            left_out: vec!["x".into(), "y".into()],
        }),
        facts: vec!["no PR".into(), "one doc".into()],
        browser_hosts: vec!["www.example.com".into(), "a.test".into()],
        decisions: vec![Decision {
            question: Some("Language?".into()),
            background: Some("New here.".into()),
            choice: "Python".into(),
            why: "Quick to write.".into(),
            snippet: code(Some("src/retry.py"), "def f():\n    pass\n```"),
            details: Details {
                pros: Some("Small".into()),
                effort: Some("A day".into()),
                ..Details::default()
            },
            alternatives: vec![
                Alternative {
                    page: None,
                    choice: "Rust".into(),
                    details: Details {
                        cons: Some("Slow".into()),
                        ..Details::default()
                    },
                    snippet: code(None, "fn f() {}"),
                },
                Alternative {
                    choice: "Go".into(),
                    ..Alternative::default()
                },
            ],
            ..Decision::default()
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
                mockup: None,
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
            (What::Background, "The net drops."),
            (What::Facts, "no PR · one doc"),
            (What::BrowserHosts, "www.example.com, a.test"),
            (What::Problem, "It fails."),
            (What::Today, "Once."),
            (What::TodayDrawing, "```mermaid\nflowchart LR\na --> b\n```"),
            (What::After, "Again."),
            (What::Approach, "The client."),
            (What::LeftOut(0), "x"),
            (What::LeftOut(1), "y"),
            (What::Question(0), "Language?"),
            (What::About(0), "New here."),
            (What::Side(0, 0, Cell::Name), "Python"),
            (What::Why(0), "Quick to write."),
            (What::Side(0, 0, Cell::Pros), "Small"),
            (What::Side(0, 0, Cell::Effort), "A day"),
            (
                What::Side(0, 0, Cell::Code),
                "````py\ndef f():\n    pass\n```\n````"
            ),
            (What::Side(0, 1, Cell::Name), "Rust"),
            (What::Side(0, 1, Cell::Cons), "Slow"),
            (What::Side(0, 1, Cell::Code), "```rs\nfn f() {}\n```"),
            (What::Side(0, 2, Cell::Name), "Go"),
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

/// A plan from before 1.54 has one alternative, by name.
#[test]
fn an_older_decision_has_two_options() {
    let d: Decision = serde_json::from_str(
        r#"{"choice": "Python", "why": "Quick", "alternative": "Rust", "alternativeSnippet": {"code": "x"}}"#,
    )
    .unwrap_or_default();
    let got: Vec<_> = d
        .sides()
        .iter()
        .map(|s| (s.name.to_owned(), s.snippet.is_some()))
        .collect();
    assert_eq!(got, [("Python".into(), false), ("Rust".into(), true)]);
}
