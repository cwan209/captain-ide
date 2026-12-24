//! What a task does in a few words, and whether it can start at once: the two things the person
//! reads a plan for (Luke 12/24). Size, model and effort are behind the row's arrow.

use super::super::data::PlanData;

/// The first paragraph of a brief as one line: what the task does. Headings and code before it are
/// skipped, and Markdown's list and bold marks go, for the row shows plain words.
#[must_use]
pub fn says(brief: &str) -> String {
    let mut out = String::new();
    let mut code = false;
    for line in brief.lines() {
        let line = line.trim();
        if line.starts_with("```") {
            code = !code;
        }
        let words = !(code || line.is_empty() || line.starts_with("```") || line.starts_with('#'));
        if !words {
            if out.is_empty() {
                continue;
            }
            break;
        }
        let line = ["- ", "* ", "> "]
            .iter()
            .find_map(|m| line.strip_prefix(m))
            .unwrap_or(line)
            .replace("**", "");
        // Chinese wrapped over two lines has no space there.
        let spaced = |c: Option<char>| c.is_some_and(|c| c.is_ascii());
        if spaced(out.chars().last()) || !out.is_empty() && spaced(line.chars().next()) {
            out.push(' ');
        }
        out.push_str(&line);
    }
    out
}

/// Whether nothing has to finish before this task: neither it nor a group it is in waits.
#[must_use]
pub fn starts_at_once(d: &PlanData, id: &str) -> bool {
    let mut at = d.node(id);
    // Bad data with a cycle must not hang a render.
    for _ in 0..32 {
        let Some(n) = at else { return true };
        if d.deps.iter().any(|x| x.blocked_id == n.id) {
            return false;
        }
        at = n.parent_id.as_deref().and_then(|p| d.node(p));
    }
    false
}

/// How many tasks there are to do, and in how many steps: tasks of one step can run at once.
#[must_use]
pub fn tasks_and_steps(d: &PlanData) -> (usize, usize) {
    let is_group = |id: &str| d.live().any(|n| n.parent_id.as_deref() == Some(id));
    let leaves: Vec<_> = d
        .live()
        .filter(|n| n.id != d.root_id && !n.is_option && !is_group(&n.id))
        .collect();
    let mut waves: Vec<u32> = leaves.iter().filter_map(|n| n.wave).collect();
    waves.sort_unstable();
    waves.dedup();
    (leaves.len(), waves.len())
}

#[cfg(test)]
#[path = "says_tests.rs"]
mod tests;
