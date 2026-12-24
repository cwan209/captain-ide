//! A command line split as bash and zsh split it, for commands plain enough to follow.

/// Commands whose arguments may hold `*`, `~` and `$HOME`. They only name files, and what the shell
/// puts there starts with the path in front of it, so it is never a flag.
const TAKES_PATHS: &[&str] = &["ls", "du", "df", "stat", "find", "cd"];

/// One simple command.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Simple {
    pub words: Vec<String>,
    /// Reads what the command before it prints.
    pub piped: bool,
}

/// Characters that mean only themselves outside quotes, in bash and zsh.
fn plain(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-_=./,:@%+".contains(c)
}

/// What follows `$HOME` in `rest`, when that is the variable's whole name.
fn after_home(rest: &str) -> Option<&str> {
    rest.strip_prefix("$HOME")
        .filter(|r| !r.starts_with(|c: char| c.is_ascii_alphanumeric() || "_[:".contains(c)))
}

/// The simple commands of a line joined by `|`, `&&`, `||` and `;`, or `None` when the shell would
/// do anything besides running them: expand, substitute, redirect to a file, or put a command in
/// the background.
pub(super) fn commands(line: &str) -> Option<Vec<Simple>> {
    split(line, false)
}

/// [`commands`], also of several lines and with the ways agents write a long text as an argument:
/// escapes in double quotes, and `"$(cat <<'EOF' … EOF)"`. Not for a line that is allowed without
/// the person's yes: macOS's old bash can read such a text differently.
pub(super) fn commands_with_text(line: &str) -> Option<Vec<Simple>> {
    split(line, true)
}

/// The text of a double-quoted word that `rest` is the inside of, and what follows the word.
fn quoted_text(rest: &str) -> Option<(String, &str)> {
    if let Some(doc) = rest.strip_prefix("$(cat <<'") {
        let (end, body) = doc.split_once("'\n")?;
        if end.is_empty() || !end.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return None;
        }
        let mut at = 0;
        for line in body.split_inclusive('\n') {
            if line.trim_end_matches('\n') == end {
                let after = body[at + line.len()..].trim_start().strip_prefix(")\"")?;
                return Some((body[..at].trim_end_matches('\n').to_owned(), after));
            }
            at += line.len();
        }
        return None;
    }
    let mut text = String::new();
    let mut chars = rest.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((text, &rest[i + 1..])),
            '$' | '`' => return None,
            '\\' => match chars.next()?.1 {
                e @ ('"' | '\\' | '$' | '`') => text.push(e),
                '\n' => {}
                e => text.extend(['\\', e]),
            },
            c => text.push(c),
        }
    }
    None
}

fn split(line: &str, texts: bool) -> Option<Vec<Simple>> {
    let mut out = vec![Simple::default()];
    let mut word: Option<String> = None;
    let mut rest = line.trim();
    while let Some(c) = rest.chars().next() {
        // Error output joined or dropped, as agents write it by habit.
        if word.is_none()
            && let Some(r) = rest
                .strip_prefix("2>&1")
                .or_else(|| rest.strip_prefix("2>/dev/null"))
        {
            if !(r.is_empty() || r.starts_with([' ', '|', ';'])) {
                return None;
            }
            rest = r;
            continue;
        }
        let joint = ["&&", "||", "|", ";", "\n"]
            .into_iter()
            .find(|j| rest.starts_with(j) && (texts || *j != "\n"));
        if let Some(j) = joint {
            out.last_mut()?.words.extend(word.take());
            rest = rest[j.len()..].trim_start_matches([' ', '\t']);
            if texts {
                rest = rest.trim_start();
            }
            // `;;`, `|&` and a line that starts with one leave an empty command behind.
            if out.last()?.words.is_empty() {
                return None;
            }
            if j == ";" && rest.is_empty() {
                break;
            }
            out.push(Simple {
                words: Vec::new(),
                piped: j == "|",
            });
            continue;
        }
        let paths = out
            .last()?
            .words
            .first()
            .is_some_and(|w| TAKES_PATHS.contains(&w.as_str()));
        if paths && let Some(r) = after_home(rest) {
            word.get_or_insert_default().push_str("$HOME");
            rest = r;
            continue;
        }
        rest = &rest[c.len_utf8()..];
        match c {
            ' ' | '\t' => out.last_mut()?.words.extend(word.take()),
            '\'' => {
                let (text, after) = rest.split_once('\'')?;
                word.get_or_insert_default().push_str(text);
                rest = after;
            }
            '"' if texts => {
                let (text, after) = quoted_text(rest)?;
                word.get_or_insert_default().push_str(&text);
                rest = after;
            }
            '"' => {
                let (text, after) = rest.split_once('"')?;
                let bare = match after_home(text) {
                    Some(r) if paths => r,
                    _ => text,
                };
                if bare.contains(['$', '`', '\\', '!']) {
                    return None;
                }
                word.get_or_insert_default().push_str(text);
                rest = after;
            }
            // zsh replaces a word that starts with `=` by a program's path.
            '=' if word.is_none() => return None,
            // `gh` fills in `{owner}` and `{repo}` itself; the shell leaves them alone.
            '{' => {
                let name = ["owner}", "repo}", "branch}"]
                    .into_iter()
                    .find(|n| rest.starts_with(n))?;
                let w = word.get_or_insert_default();
                w.push('{');
                w.push_str(name);
                rest = &rest[name.len()..];
            }
            '~' if paths && word.is_none() && (rest.is_empty() || rest.starts_with(['/', ' '])) => {
                word = Some("~".to_owned());
            }
            '*' if paths && word.as_ref().is_some_and(|w| w.contains('/')) => {
                word.get_or_insert_default().push('*');
            }
            c if plain(c) => word.get_or_insert_default().push(c),
            _ => return None,
        }
    }
    out.last_mut()?.words.extend(word);
    out.iter().all(|s| !s.words.is_empty()).then_some(out)
}
