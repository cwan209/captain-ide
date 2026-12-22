//! Which model and effort names Claude Code takes. Only Claude itself knows every model an account
//! or a gateway offers, so a name is called wrong here only when it is plainly a typo.

/// What `claude --effort` takes (`claude --help`, 2.1.354).
pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// The names Claude Code itself gives its models.
const ALIASES: [&str; 6] = ["default", "sonnet", "opus", "haiku", "fable", "opusplan"];

/// The alias a name is one slip away from: `sonet` is `sonnet`. A name with anything but letters
/// in it (`gpt-9`, `my.gateway/model`) may be a real one somewhere, so nothing is said about it.
#[must_use]
pub fn misspelled(name: &str) -> Option<&'static str> {
    // `sonnet[1m]` is sonnet with the long context.
    let name = name.strip_suffix("[1m]").unwrap_or(name).to_lowercase();
    if !name.chars().all(char::is_alphabetic) || ALIASES.contains(&name.as_str()) {
        return None;
    }
    ALIASES.into_iter().find(|a| one_slip(&name, a))
}

/// One letter missing, extra, wrong, or two neighbours swapped.
fn one_slip(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let (a, b) = (a.split_at(start).1, b.split_at(start).1);
    let end = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let left = |s: &[char]| s.split_at(s.len() - end).0.to_vec();
    match (left(a).as_slice(), left(b).as_slice()) {
        ([_], [] | [_]) | ([], [_]) => true,
        ([a1, a2], [b1, b2]) => a1 == b2 && a2 == b1,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::misspelled;

    #[test]
    fn one_slip_from_an_alias_is_a_typo() {
        for (typo, meant) in [
            ("sonet", "sonnet"),
            ("Sonet", "sonnet"),
            ("sonnnet", "sonnet"),
            ("sonnte", "sonnet"),
            ("ops", "opus"),
            ("opsu", "opus"),
            ("hiaku", "haiku"),
            ("haikuu", "haiku"),
            ("sonet[1m]", "sonnet"),
        ] {
            assert_eq!(misspelled(typo), Some(meant), "{typo}");
        }
    }

    #[test]
    fn a_name_that_may_be_real_is_left_to_claude() {
        for name in [
            "sonnet",
            "Opus",
            "opus[1m]",
            "opusplan",
            "claude-opus-5-6",
            "gpt-9",
            "opus4",
            "us.anthropic.claude-x:0",
            "best",
            "llama",
            "模型",
        ] {
            assert_eq!(misspelled(name), None, "{name}");
        }
    }
}
