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
        let line = ["- [ ] ", "- [x] ", "- ", "* ", "> "]
            .iter()
            .find_map(|m| line.strip_prefix(m))
            .unwrap_or(line);
        let line = without_links(line).replace("**", "");
        let line = line.trim();
        // It held only a picture.
        if line.is_empty() {
            continue;
        }
        // Chinese wrapped over two lines has no space there.
        let spaced = |c: Option<char>| c.is_some_and(|c| c.is_ascii());
        if spaced(out.chars().last()) || !out.is_empty() && spaced(line.chars().next()) {
            out.push(' ');
        }
        out.push_str(line);
    }
    out
}

/// Links as their words, and no pictures: a row has no room for addresses.
fn without_links(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        let found = rest[open + 1..]
            .split_once("](")
            .and_then(|(words, after)| {
                let (_, after) = after.split_once(')')?;
                // Brackets of their own before a link are words.
                (!words.contains(['[', ']'])).then_some((words, after))
            });
        let before = &rest[..open];
        let Some((words, after)) = found else {
            out.push_str(&rest[..=open]);
            rest = &rest[open + 1..];
            continue;
        };
        if let Some(before) = before.strip_suffix('!') {
            out.push_str(before);
        } else {
            out.push_str(before);
            out.push_str(words);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Whether nothing has to finish before this task: neither it nor a group it is in waits.
#[must_use]
pub fn starts_at_once(d: &PlanData, id: &str) -> bool {
    let mut at = d.node(id);
    // The tree names only waits within the plan; a wait for a task outside it shows in the batch.
    // Such a task may be done already, so the row then says nothing at all.
    if at.and_then(|n| n.wave).is_some_and(|w| w > 0) {
        return false;
    }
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
