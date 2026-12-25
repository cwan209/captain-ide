//! A brief has two readers. The person who approves the plan reads what it opens with; the agent
//! that does the work also reads what follows a heading of its own. Both are one text, so an agent
//! misses nothing, and the plan page shows only the first (Luke 12/25: "remember audience不是agents").

/// The heading over what only the agent needs, the same in every language so that code finds it.
pub const FOR_THE_AGENT: &str = "## For the agent";

/// What the person reads of `brief`, and what follows for the agent only. A brief without the
/// heading, such as one from before it, is all the person's.
#[must_use]
pub fn for_the_person(brief: &str) -> (&str, Option<&str>) {
    let mut fenced = false;
    let mut at = 0;
    for line in brief.split_inclusive('\n') {
        let words = line.trim();
        if words.starts_with("```") {
            fenced = !fenced;
        } else if !fenced && is_the_heading(words) {
            return (
                brief[..at].trim_end(),
                Some(brief[at + line.len()..].trim()),
            );
        }
        at += line.len();
    }
    (brief, None)
}

/// Agents write the level, the case and a colon as they like.
fn is_the_heading(line: &str) -> bool {
    let words = line.trim_start_matches('#');
    let name = FOR_THE_AGENT.trim_start_matches(['#', ' ']);
    words.len() < line.len()
        && words
            .trim()
            .trim_end_matches([':', '：'])
            .eq_ignore_ascii_case(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_person_reads_up_to_the_agents_heading() {
        let (person, agent) = for_the_person(
            "老师能登录。\n\n## For the agent\n\n`requireTeacher()` 在每个接口里。\n",
        );
        assert_eq!(person, "老师能登录。");
        assert_eq!(agent, Some("`requireTeacher()` 在每个接口里。"));
        for other in [
            "### for the agent:",
            "# For the Agent",
            "## For the agent：",
        ] {
            assert_eq!(for_the_person(&format!("a\n{other}\nb")), ("a", Some("b")));
        }
    }

    #[test]
    fn without_the_heading_all_of_it_is_the_persons() {
        for whole in [
            "",
            "a\n\nb",
            "For the agent",
            "```\n## For the agent\n```\nb",
            "## For the agents",
        ] {
            assert_eq!(for_the_person(whole), (whole, None));
        }
        assert_eq!(for_the_person("## For the agent\nb"), ("", Some("b")));
    }
}
