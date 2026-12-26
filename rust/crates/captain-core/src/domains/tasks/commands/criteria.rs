//! Acceptance criteria as a numbered list, one that moves whole: a task is split and merged by its
//! criteria, so that none gets lost or reworded on the way. The brief says what moved, for the agent.

use crate::model::Task;

/// The line of a brief below which only agents read (the Plan page shows what is above it).
const FOR_AGENTS: &str = "## For the agent";

/// Where a line's own number ends ("3. ", "3) ", "3、"), if it has one.
fn numbered(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches(|c: char| c.is_ascii_digit());
    if rest.len() == line.len() {
        return None;
    }
    let after = rest.strip_prefix(['.', ')', '、', '．'])?;
    // "1.5 s at most" is no first criterion.
    (after.starts_with(char::is_whitespace) || rest.starts_with(['、', '．']))
        .then(|| after.trim_start())
}

/// The criteria of `text`, without their numbers. Where some are numbered, a line without a number
/// goes on with the criterion above it; where none is, each line is one (`--acceptance a
/// --acceptance b` is stored that way).
pub(super) fn read(text: &str) -> Vec<String> {
    if !text.lines().any(|l| numbered(l).is_some()) {
        let line = |l: &str| {
            let l = l.trim();
            let bullet = l.strip_prefix("- ").or_else(|| l.strip_prefix("* "));
            bullet.unwrap_or(l).trim().to_owned()
        };
        return text.lines().map(line).filter(|l| !l.is_empty()).collect();
    }
    let mut out: Vec<String> = Vec::new();
    for line in text.trim().lines() {
        match (numbered(line), out.last_mut()) {
            (Some(new), _) => out.push(new.to_owned()),
            (None, Some(last)) => {
                last.push('\n');
                last.push_str(line);
            }
            (None, None) => out.push(line.to_owned()),
        }
    }
    for c in &mut out {
        c.truncate(c.trim_end().len());
    }
    out.retain(|c| !c.is_empty());
    out
}

/// One criterion stays as it stands; several are numbered from 1.
fn write(criteria: &[String]) -> String {
    if let [only] = criteria {
        return only.clone();
    }
    criteria
        .iter()
        .enumerate()
        .map(|(i, c)| format!("{}. {c}", i + 1))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A brief as what the person and what only the agents read of it.
fn halves(brief: &str) -> (&str, &str) {
    let at = brief
        .match_indices(FOR_AGENTS)
        .map(|(i, _)| i)
        .find(|i| *i == 0 || brief[..*i].ends_with('\n'));
    at.map_or((brief.trim(), ""), |i| {
        (brief[..i].trim(), brief[i + FOR_AGENTS.len()..].trim())
    })
}

fn whole(person: &str, agents: &str) -> String {
    format!("{person}\n\n{FOR_AGENTS}\n\n{agents}")
        .trim_start()
        .to_owned()
}

fn joined(parts: &[&str]) -> String {
    let some: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
    some.join("\n\n")
}

/// A task without some of its criteria: they are `gone`, as the acceptance of another.
pub(super) struct Cut {
    pub(super) gone: String,
    pub(super) kept: String,
    pub(super) brief: String,
}

/// Takes the criteria `moving` (from 1) out of `t`, for `other`. None where one is not there or
/// none would be left. `left` is its brief from now on, where the leader wrote one.
pub(super) fn cut(t: &Task, other: &str, moving: &[usize], left: Option<&str>) -> Option<Cut> {
    let all = read(&t.acceptance);
    let known = moving.iter().all(|n| (1..=all.len()).contains(n));
    let (gone, stay): (Vec<_>, Vec<_>) = all
        .into_iter()
        .enumerate()
        .partition(|(i, _)| moving.contains(&(i + 1)));
    if !known || gone.is_empty() || stay.is_empty() {
        return None;
    }
    // The brief may say how to check each one by its number.
    let numbers: Vec<String> = stay
        .iter()
        .enumerate()
        .filter(|(now, (was, _))| now != was)
        .map(|(now, (was, _))| format!("{} is {} now", was + 1, now + 1))
        .collect();
    let texts = |list: Vec<(usize, String)>| list.into_iter().map(|(_, c)| c).collect::<Vec<_>>();
    let gone = texts(gone);
    let mut said = format!(
        "Not part of this task any more, \"{}\" does it:\n- {}",
        other.trim(),
        gone.join("\n- ")
    );
    if !numbers.is_empty() {
        said = format!(
            "{said}\n\nThe criteria that stay have new numbers: {}.",
            numbers.join(", ")
        );
    }
    let (person, agents) = halves(left.unwrap_or(&t.brief));
    Some(Cut {
        brief: whole(person, &joined(&[agents, &said])),
        gone: write(&gone),
        kept: write(&texts(stay)),
    })
}

/// Acceptance and brief of `t` with all of `more` in it. A criterion both have is there once.
pub(super) fn together(t: &Task, more: &Task) -> (String, String) {
    let mut all = read(&t.acceptance);
    let mut places = Vec::new();
    for (i, c) in read(&more.acceptance).into_iter().enumerate() {
        let at = all.iter().position(|x| *x == c).unwrap_or_else(|| {
            all.push(c);
            all.len() - 1
        });
        places.push(format!("{} is {}", i + 1, at + 1));
    }
    let head = format!(
        "### Also this: {}\n\nIts criteria by their numbers here: {}.",
        more.title,
        places.join(", ")
    );
    let (person, agents) = halves(&t.brief);
    let (also, how) = halves(&more.brief);
    (
        write(&all),
        whole(&joined(&[person, also]), &joined(&[agents, &head, how])),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_comes_back_as_it_was() {
        let list = "1. Signed out, nobody gets in\n2. The page opens in 1.5 s\n   1.5 s at most\n3. 退出后不能进";
        let read_back = read(list);
        assert_eq!(read_back.len(), 3);
        assert_eq!(write(&read_back), list);
        assert_eq!(read("1、甲\n2) b"), ["甲", "b"]);
        assert_eq!(read("Tests pass\n\n- lint too"), ["Tests pass", "lint too"]);
        assert!(read(" \n").is_empty());
        assert_eq!(write(&["only".to_owned()]), "only");
    }
}
