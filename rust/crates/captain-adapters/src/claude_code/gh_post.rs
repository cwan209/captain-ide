//! Commands that write on a PR or an issue on GitHub, where it stands under the person's own name.
//! A worker answered a reviewer there and nobody had asked for it (real Claude, 12/25).
//!
//! A line plain enough to follow is read word by word. For any other the text decides, without what
//! is certainly only a text in it. In doubt it is refused, which costs the agent a try; the other way
//! round, the words would be out.

use std::sync::LazyLock;

use regex::Regex;

use super::quoted::without_texts;
use super::shell_words::commands_with_files;
use crate::types::{Post, Posting};

fn regex(pattern: &str) -> Option<Regex> {
    Regex::new(pattern).ok()
}

/// `gh pr comment`, `gh pr review`, `gh issue close --comment`.
static GH: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"\bgh\s+(?:pr|issue)(?:\s|\\\n)+(?:(?:-R|--repo)[\s=]\S+\s+)*",
        r"(?:(?:comment|review)\b|(?:close|reopen)\b[^;|&\n]*\s(?:--comment|-c)\b)"
    ))
});
/// `gh api` on something people write, or on GraphQL.
static API: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"\bgh\s+api\b[^;|&]*(?:/(?:comments|reviews|replies)\b|\bgraphql\b)"));
static WRITES: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(r"\s(?:-f|-F|--field|--raw-field|--input|(?:-X|--method)[\s=]*(?:POST|PATCH|PUT))")
});
static GET: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r#"\s(?:-X|--method)[\s=]*["']?GET\b"#));
static MUTATION: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"\b(?:add|submit|update)\w*(?:Comment|Review|Reply)\w*\b"));
/// Another program that talks to GitHub itself.
static HTTP: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?s)api\.github\.com.*/(?:comments|reviews|replies)\b.*",
        r"(?:POST|PATCH|PUT|--data|\s-d\s|--json\b|\.post\()",
        r"|(?:POST|PATCH|PUT|--data|\s-d\s|\.post\().*api\.github\.com.*/(?:comments|reviews|replies)\b"
    ))
});

fn has(re: &LazyLock<Option<Regex>>, text: &str) -> bool {
    re.as_ref().is_some_and(|re| re.is_match(text))
}

/// Whether the `gh` call of `line` is itself one of those.
fn starts(line: &str) -> bool {
    [&GH, &API].iter().any(|re| {
        let found = re.as_ref().and_then(|re| re.find(line));
        found.is_some_and(|m| m.start() == 0)
    })
}

fn mentions(text: &str) -> bool {
    let api = has(&API, text)
        && if text.contains("graphql") && has(&MUTATION, text) {
            true
        } else {
            has(&WRITES, text) && !has(&GET, text) && !text.contains("graphql")
        };
    has(&GH, text) || api || has(&HTTP, text)
}

/// Programs that run what their arguments say.
const RUNS_OTHERS: &[&str] = &[
    "bash", "sh", "zsh", "eval", "env", "xargs", "timeout", "gtimeout", "time", "nohup", "nice",
    "command", "exec",
];

/// Words of the shell with a command after them.
const KEYWORDS: &[&str] = &["!", "do", "elif", "else", "if", "then", "until", "while"];

/// What `command` would write on GitHub; `None` when it writes nothing there.
pub(super) fn posting(command: &str) -> Option<Posting> {
    // Nearly every command ends here.
    if !command.contains("gh") && !command.contains("github") {
        return None;
    }
    let Some(all) = commands_with_files(command) else {
        let bare = || without_texts(command);
        return (mentions(command) && bare().is_none_or(|b| mentions(&b)))
            .then_some(Posting::Unclear);
    };
    let mut found = Vec::new();
    for c in &all {
        let words = c.words.iter().map(String::as_str);
        let words: Vec<&str> = words.skip_while(|w| KEYWORDS.contains(w)).collect();
        let Some(program) = words.first().map(|w| w.rsplit('/').next().unwrap_or(w)) else {
            continue;
        };
        let line = format!("{program} {}", words.get(1..).unwrap_or_default().join(" "));
        let talks = ["gh", "curl", "wget", "python", "python3", "node", "http"].contains(&program)
            || RUNS_OTHERS.contains(&program);
        let set_first = words.first().is_some_and(|w| w.contains('='));
        // Its own text may speak of another `gh` command.
        let other = program == "gh" && !starts(&line);
        if (talks || set_first) && !other && mentions(&line) {
            // In a loop it may write more than once.
            found.push(if program == "gh" && words.len() == c.words.len() {
                read(&words[1..])
            } else {
                None
            });
        }
    }
    match found.as_slice() {
        [] => None,
        [Some(one)] => Some(Posting::One(one.clone())),
        _ => Some(Posting::Unclear),
    }
}

/// A flag's long name and what it is given.
type Flag<'a> = (String, &'a str);

/// `--name value`, `--name=value` and `-n value` of `words`, and what is no flag; `None` with a flag
/// that is not in `known`.
fn flags<'a>(words: &[&'a str], known: &[(&str, &str)]) -> Option<(Vec<Flag<'a>>, Vec<&'a str>)> {
    let (mut given, mut rest) = (Vec::new(), Vec::new());
    let mut words = words.iter();
    while let Some(w) = words.next() {
        if !w.starts_with('-') || *w == "-" {
            rest.push(*w);
            continue;
        }
        let (name, value) = match w.split_once('=') {
            Some((n, v)) if w.starts_with("--") => (n, Some(v)),
            _ => (*w, None),
        };
        let (long, _) = known.iter().find(|(l, s)| *l == name || *s == name)?;
        let value = match value {
            Some(v) => v,
            None if *long == "--comment" => "",
            None => words.next()?,
        };
        given.push(((*long).to_owned(), value));
    }
    Some((given, rest))
}

/// The words after `gh`, when they say all that is written and where.
fn read(words: &[&str]) -> Option<Post> {
    let post = match words {
        ["api", rest @ ..] => api(rest)?,
        [
            kind @ ("pr" | "issue"),
            verb @ ("comment" | "review"),
            rest @ ..,
        ] => {
            let known = [("--body", "-b"), ("--repo", "-R"), ("--comment", "-c")];
            let (given, rest) = flags(rest, &known)?;
            let one = |name: &str| {
                let mut all = given.iter().filter(|(n, _)| n == name).map(|(_, v)| *v);
                all.next().filter(|_| all.next().is_none())
            };
            // A verdict on somebody's work is not made of words alone.
            if (*verb == "review") != one("--comment").is_some() {
                return None;
            }
            let [place] = rest[..] else { return None };
            let mut post = place_of(place)?;
            if let Some(repo) = one("--repo") {
                post.repo = Some(repo.trim_start_matches("https://github.com/").to_owned());
            }
            post.issue |= *kind == "issue";
            one("--body")?.clone_into(&mut post.text);
            post
        }
        _ => return None,
    };
    (!post.text.trim().is_empty()).then_some(post)
}

/// `12` or `https://github.com/o/r/pull/12`.
fn place_of(place: &str) -> Option<Post> {
    let mut post = Post::default();
    let number = match place.strip_prefix("https://github.com/") {
        Some(path) => {
            let mut parts = path.trim_end_matches('/').split('/');
            let (owner, name) = (parts.next()?, parts.next()?);
            post.repo = Some(format!("{owner}/{name}"));
            post.issue = match parts.next()? {
                "pull" => false,
                "issues" => true,
                _ => return None,
            };
            let number = parts.next()?;
            parts.next().is_none().then_some(number)?
        }
        None => place.trim_start_matches('#'),
    };
    post.number = number.parse().ok()?;
    Some(post)
}

/// `gh api repos/o/r/issues/1/comments -f body=…` and the answer to one comment on the code.
fn api(words: &[&str]) -> Option<Post> {
    let known = [
        ("--method", "-X"),
        ("--raw-field", "-f"),
        ("--field", "-F"),
        ("--jq", "-q"),
        ("--header", "-H"),
    ];
    let (given, rest) = flags(words, &known)?;
    let [path] = rest[..] else { return None };
    let mut post = Post::default();
    for (name, value) in &given {
        match (name.as_str(), value.split_once('=')) {
            ("--method", _) if *value == "POST" => {}
            ("--jq" | "--header", _) => {}
            // `-F body=@file` reads a file.
            ("--raw-field", Some(("body", text))) => text.clone_into(&mut post.text),
            ("--field", Some(("body", text))) if !text.starts_with('@') => {
                text.clone_into(&mut post.text);
            }
            (_, Some(("in_reply_to", id))) => post.answers = Some(id.parse().ok()?),
            _ => return None,
        }
    }
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let [
        "repos",
        owner,
        name,
        kind @ ("pulls" | "issues"),
        number,
        "comments",
        rest @ ..,
    ] = parts.as_slice()
    else {
        return None;
    };
    match rest {
        [] => {}
        [id, "replies"] if *kind == "pulls" => post.answers = Some(id.parse().ok()?),
        _ => return None,
    }
    // A new comment on a line of the code: the line would be missing on the card.
    if *kind == "pulls" && post.answers.is_none() {
        return None;
    }
    // Left open, it is the repository of the folder.
    let repo = format!("{owner}/{name}");
    post.repo = (!repo.contains(['{', ':'])).then_some(repo);
    post.number = number.parse().ok()?;
    Some(post)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(command: &str) -> Post {
        match posting(command) {
            Some(Posting::One(p)) => p,
            other => panic!("{command}: {other:?}"),
        }
    }

    #[test]
    fn a_plain_comment_is_read_whole() {
        let base = Post {
            repo: Some("acme/app".into()),
            number: 1,
            issue: false,
            answers: None,
            text: "It gets a 409, see `x`.".into(),
        };
        for c in [
            "gh pr comment https://github.com/acme/app/pull/1 --body 'It gets a 409, see `x`.'",
            "cd /w && gh pr comment 1 -R acme/app -b \"It gets a 409, see \\`x\\`.\" 2>&1 | tail -3",
            "gh pr review 1 --comment --repo=acme/app --body=\"$(cat <<'EOF'\nIt gets a 409, see `x`.\nEOF\n)\"",
            "gh api -X POST repos/acme/app/issues/1/comments -f body='It gets a 409, see `x`.'",
        ] {
            assert_eq!(one(c), base, "{c}");
        }
        // The very command of 12/25.
        let answer = one(
            "gh api repos/acme/app/pulls/1/comments/77/replies -f body='It gets a 409, see `x`.' --jq .id",
        );
        assert_eq!(answer.answers, Some(77));
        let answer = one("gh api repos/acme/app/pulls/1/comments -f body=No -F in_reply_to=77");
        assert_eq!((answer.answers, answer.text.as_str()), (Some(77), "No"));
        let open = one("gh issue comment 4 --body hi");
        assert_eq!((open.repo, open.number, open.issue), (None, 4, true));
    }

    #[test]
    fn what_cannot_be_read_whole_is_unclear() {
        for c in [
            "gh pr comment 1 --body-file /tmp/a.md",
            "gh pr comment 1 --body \"$TEXT\"",
            "gh pr comment --body here",
            "gh pr review 1 --approve",
            "gh pr review 1 --request-changes --body no",
            "gh pr comment 1 --body a; gh pr comment 2 --body b",
            "for n in 1 2; do gh pr comment $n --body hi; done",
            "bash -c 'gh pr comment 1 --body hi'",
            "timeout 30 gh pr comment 1 --body hi",
            "GH_REPO=acme/app gh pr comment 1 --body hi",
            "gh pr close 1 --comment 'not needed'",
            "for n in 1 2; do gh pr comment 1 --body hi; done",
            "if gh pr checks 1; then gh pr comment 1 --body hi; fi",
            "gh pr \\\n  comment 1 --body hi",
            "gh api repos/acme/app/pulls/1/reviews -f event=APPROVE",
            "gh api -X PATCH repos/acme/app/issues/comments/5 -f body=x",
            "gh api repos/acme/app/pulls/1/comments -F body=@/tmp/x -F in_reply_to=7",
            "gh pr comment $N --body 'see the log'",
            "echo \"it's\" > $F; gh pr comment 1 --body \"it's in\"",
            "capi task log $ID \"`gh pr comment 1 --body hi`\"",
            "capi task log $ID \"$(gh pr comment 1 --body hi)\"",
            "C='gh pr comment 1'; $C --body hi",
            "cat <<'EOF' | bash\ngh pr comment 1 --body hi\nEOF",
            "bash <<'EOF'\ngh pr comment 1 --body hi\nEOF",
            "gh api \"repos/$R/issues/1/comments\" -f body='see it'",
            "echo $A # don't\ngh pr comment 1 --body 'x y'",
            "gh api graphql -f query='mutation { addComment(input: {}) { id } }'",
            "curl -X POST https://api.github.com/repos/acme/app/issues/1/comments -d '{}'",
        ] {
            assert_eq!(posting(c), Some(Posting::Unclear), "{c}");
        }
    }

    #[test]
    fn looking_and_other_work_go_on() {
        for c in [
            "gh pr view 1 --comments",
            "gh pr list --search review",
            "gh pr create --title 'Add comments' --body 'gh pr comment'",
            "gh api repos/acme/app/pulls/1/comments --jq '.[].body'",
            "gh api -X GET search/issues -f q='x /comments'",
            "gh api graphql -f query='query { repository { id } }'",
            "gh pr edit 1 --body 'new text'",
            "grep -rn 'gh pr comment' docs",
            "git commit -m 'Tell how gh pr comment works'",
            "curl -s https://api.github.com/repos/acme/app/issues/1/comments",
            "npm test",
            "V=$(capi task get t_1 --json | jq .version); capi task set t_1 --expect-version $V --acceptance 'The answer is posted with gh pr comment 1'",
            "capi task log $ID \"Tom's question: gh pr comment 1 was held\"",
            "capi task log $ID \"$(cat <<'EOF'\nDon't use gh pr comment \"now\"\nEOF\n)\"",
            "cat > $D/plan.md <<'EOF'\nThen `gh pr comment 1 --body x`.\nEOF\ncapi plan write --file $D/plan.md",
        ] {
            assert_eq!(posting(c), None, "{c}");
        }
    }
}
