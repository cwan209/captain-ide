//! Whether the person can read what a plan's briefs say to them (what stands before "For the
//! agent"). Leaders filled the page with one long paragraph of library names and a data model in
//! code, all of it for the worker (Luke 12/25: "技术 is a blob of text now", "remember audience不是agents").

use captain_core::domains::tasks::TaskTreeParams;
use captain_core::{Core, TaskPhase};
use captain_protocol::{CaptainError, for_the_person};

use super::gaps::drawable;
use super::is_live_node;
use crate::run_control::short_id;

/// A paragraph wider than this is a block nobody reads: about four lines on the page.
const WIDEST: usize = 280;

/// All the person reads of one task, drawings not counted.
const LONGEST: usize = 1_200;

/// One sentence for each draft whose brief the person cannot read easily, and one with the way
/// out. The top task is left out: its brief is what the person asked for.
pub(super) fn hard_to_read(c: &Core, root_id: &str) -> Result<Vec<String>, CaptainError> {
    let tree = c.task_tree(&TaskTreeParams {
        root_id: Some(root_id.to_owned()),
        ..TaskTreeParams::default()
    })?;
    let drafts = tree
        .nodes
        .iter()
        .filter(|n| is_live_node(n) && n.task.phase == TaskPhase::Draft && n.task.id != root_id);
    let mut out: Vec<String> = drafts
        .filter_map(|n| {
            let found = faults(&n.task.brief);
            (!found.is_empty()).then(|| {
                let id = short_id(&n.task.id);
                format!(
                    "the brief of \"{}\" ({id}): {}",
                    n.task.title,
                    found.join("; ")
                )
            })
        })
        .collect();
    if !out.is_empty() {
        out.push("the way out for these briefs: what stands before the line `## For the agent` is for the person, who decides on results and trade-offs and reads no code. Keep there one or two sentences, the choices as short tables and a data model as a Mermaid `erDiagram`; move the rest, unchanged, below that line, where the worker and the verifier read it (`capi task set <subtask> --brief …`)".into());
    }
    Ok(out)
}

fn faults(brief: &str) -> Vec<String> {
    let person = for_the_person(brief).0;
    let (mut code, mut unknown) = (false, false);
    let (mut all, mut widest, mut paragraph) = (0, 0, 0);
    let mut fence: Option<(bool, String)> = None;
    for line in person.lines().map(str::trim) {
        if let Some(lang) = line.strip_prefix("```") {
            fence = if let Some((mermaid, drawing)) = fence.take() {
                code |= !mermaid;
                unknown |= mermaid && !drawable(&drawing);
                None
            } else {
                Some((lang.trim() == "mermaid", String::new()))
            };
            paragraph = 0;
        } else if let Some((_, drawing)) = &mut fence {
            drawing.push_str(line);
            drawing.push('\n');
        } else {
            let w = width(line);
            all += w;
            // A list item, a heading and a table's row stand on their own.
            let own = line.is_empty() || line.starts_with(['-', '*', '#', '|']) || numbered(line);
            paragraph = if own { 0 } else { paragraph } + if line.starts_with('|') { 0 } else { w };
            widest = widest.max(paragraph);
        }
    }
    [
        (code, "code, which is for the agent (a data model is an `erDiagram`)"),
        (unknown, "a drawing the app cannot show (it draws `flowchart`, `sequenceDiagram` and `erDiagram`)"),
        (widest > WIDEST, "a long block of text; make it one or two sentences, and a table where it names several things"),
        (all > LONGEST, "too long to read before a decision; draw what is a flow or a structure, and keep only what the person may want to change"),
    ]
    .into_iter()
    .filter(|(is, _)| *is)
    .map(|(_, what)| what.to_owned())
    .collect()
}

fn numbered(line: &str) -> bool {
    let rest = line.trim_start_matches(|c: char| c.is_ascii_digit());
    rest.len() < line.len() && rest.starts_with(['.', ')'])
}

/// A Chinese character says as much, and takes as much room, as two Latin letters.
fn width(text: &str) -> usize {
    text.chars()
        .map(|c| if c >= '\u{1100}' { 2 } else { 1 })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_words_tables_and_a_drawing_are_easy_to_read() {
        let brief = "老师能登录。\n\n### 技术选型\n\n| 用在 | 选了 |\n|---|---|\n| 网站 | Next.js 16 |\n\n### 数据模型\n\n```mermaid\nerDiagram\n  a ||--o{ b : \"\"\n```\n\n## For the agent\n\n```ts\nexport const a = 1;\n```\n";
        assert!(faults(brief).is_empty());
        assert!(faults("Short.").is_empty());
        // As many short points as they like, as long as the whole stays short.
        assert!(faults(&"- a point of some length\n".repeat(20)).is_empty());
    }

    #[test]
    fn code_a_block_of_text_and_too_much_of_it_are_not() {
        assert!(faults("```ts\nconst a = 1;\n```")[0].starts_with("code"));
        assert!(faults("```mermaid\nmindmap\n  a\n```")[0].starts_with("a drawing"));
        assert!(faults(&"字".repeat(200))[0].starts_with("a long block"));
        assert!(faults(&"a few words\n".repeat(40))[0].starts_with("a long block"));
        assert!(faults(&format!("1. {}", "word ".repeat(80)))[0].starts_with("a long block"));
        assert!(faults(&"- a point of some length\n".repeat(60))[0].starts_with("too long"));
        assert!(
            faults(&format!(
                "Short.\n\n## For the agent\n\n{}",
                "字".repeat(2_000)
            ))
            .is_empty()
        );
    }
}
