//! What `@` in Captain's input box finds, and how it is written: a plain Markdown link, the form
//! Captain writes too, so the task or pull request is named by its id and nobody has to search.
//! `[Fix login](captain://task/t_…)`, `[#12 Fix login](https://github.com/o/r/pull/12 "task t_…")`.

use std::collections::HashSet;
use std::ops::Range;

use serde::Deserialize;
use serde_json::Value;

use super::refs::{self, TASK};
use crate::store::model::Data;
use crate::views::status::Status;
use crate::views::task::pr_track::pr_key;

/// Characters typed after the `@` before it is taken for ordinary text.
const MAX_TYPED: usize = 40;

/// Rows in the list: what fits above the box without hiding the conversation.
pub const MAX: usize = 7;

/// Something `@` can name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// What the chip and the link say.
    pub label: String,
    pub url: String,
    /// Tells two of the same name apart: the main task, or the task a pull request is of.
    pub of: String,
    /// The task a pull request is of, by id; empty for a task.
    task: String,
    /// A task with no task above it.
    main: bool,
    /// A task's state; none for a pull request.
    pub status: Option<Status>,
    /// Short enough to be typed: a task's id, a pull request's number.
    number: String,
    changed: String,
}

impl Target {
    /// The Markdown that goes into the message. A pull request says which task it is of: Captain
    /// acts on tasks, and could not tell from the address (seen with real Claude 12/22).
    #[must_use]
    pub fn link(&self) -> String {
        if self.task.is_empty() {
            return refs::link(&self.label, &self.url);
        }
        refs::link(&self.label, &format!("{} \"task {}\"", self.url, self.task))
    }
}

/// The `@…` the cursor is at the end of. A letter or digit before the `@` makes it part of a word
/// (`luke@example.com`). Titles have spaces, so a space does not end it: ordinary text closes the
/// list by matching nothing.
#[must_use]
pub fn query(text: &str, cursor: usize) -> Option<(Range<usize>, &str)> {
    let before = text.get(..cursor)?;
    let (at, sign) = before.rmatch_indices(['@', '＠']).next()?;
    let typed = &before[at + sign.len()..];
    let in_word = before[..at]
        .chars()
        .next_back()
        .is_some_and(|c| c.is_ascii_alphanumeric() || "_-./".contains(c));
    let name = !typed.starts_with(char::is_whitespace)
        && !typed.contains('\n')
        && typed.chars().count() <= MAX_TYPED;
    (!in_word && name).then_some((at..cursor, typed))
}

/// The tasks and pull requests `typed` names: an exact number, then main tasks, then the best.
/// For a bare `@`, the main tasks only, the latest first: one task's many subtasks filled the
/// list (Luke 12/25). A bare `#` lists the pull requests.
#[must_use]
pub fn find(d: &Data, prs: &[Target], typed: &str) -> Vec<Target> {
    let want = typed.trim_start_matches('#').to_lowercase();
    if want.is_empty() && !typed.is_empty() && typed != "#" {
        return Vec::new();
    }
    // `#` is how a pull request is written.
    let only_prs = typed.starts_with('#');
    let tasks = tasks(d).filter(|_| !only_prs);
    let mut found: Vec<(u8, Target)> = tasks
        .chain(prs.iter().cloned())
        .filter(|t| t.main || !typed.is_empty())
        .filter_map(|t| rank(&t, &want).map(|r| (r, t)))
        .collect();
    let place = |r: u8, t: &Target| (r > 0, !t.main, r);
    found.sort_by(|(a, s), (b, t)| {
        let order = place(*a, s).cmp(&place(*b, t));
        order.then_with(|| t.changed.cmp(&s.changed))
    });
    found.into_iter().map(|(_, t)| t).collect()
}

fn rank(t: &Target, want: &str) -> Option<u8> {
    if want.is_empty() {
        return Some(0);
    }
    let is_pr = t.status.is_none();
    let label = t.label.to_lowercase();
    // `#12 Fix login` is found by "fix" as by "12".
    let title = label.trim_start_matches(|c: char| is_pr && (c == '#' || c.is_ascii_digit()));
    if t.number == want {
        Some(0)
    } else if title.trim_start().starts_with(want) {
        Some(1)
    } else if title.contains(want) || (is_pr && t.number.starts_with(want)) {
        Some(2)
    } else {
        // Part of an id, not a word that happens to be made of a to f.
        (!is_pr && want.len() >= 4 && t.number.contains(want)).then_some(3)
    }
}

fn tasks(d: &Data) -> impl Iterator<Item = Target> + '_ {
    let live = |n: &&crate::store::model::Node| n.archived_at.is_none() && !n.title.is_empty();
    d.nodes.iter().filter(live).map(|n| Target {
        label: n.title.clone(),
        url: format!("{TASK}{}", n.id),
        of: n
            .parent_id
            .as_deref()
            .and_then(|p| d.node(p))
            .map(|p| p.title.clone())
            .unwrap_or_default(),
        task: String::new(),
        main: n.parent_id.is_none(),
        status: Some(Status::of(d, n)),
        number: n.id.to_lowercase(),
        changed: n.updated_at.clone().unwrap_or_default(),
    })
}

#[derive(Deserialize)]
struct Listed {
    items: Vec<Pr>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[derive(Default)]
struct Pr {
    task_id: String,
    #[serde(rename = "ref")]
    reference: String,
    title: Option<String>,
    created_at: String,
}

/// The pull requests in `artifact.list`'s answer, each once.
#[must_use]
pub fn prs(listed: &Value, d: &Data) -> Vec<Target> {
    let mut seen = HashSet::new();
    let items = Listed::deserialize(listed).map_or_else(|_| Vec::new(), |l| l.items);
    items
        .into_iter()
        .filter_map(|p| {
            let key = pr_key(&p.reference)?;
            let (repo, number) = key.split_once('#')?;
            let of = d.node(&p.task_id).map(|n| n.title.clone());
            let of = of.unwrap_or_default();
            // What the daemon records is only "o/r#4", and a card said that for a title (12/25).
            let title = p.title.filter(|t| !t.trim().is_empty() && *t != key);
            let target = Target {
                label: format!("#{number} {}", title.unwrap_or_else(|| of.clone()))
                    .trim_end()
                    .to_owned(),
                url: format!("https://github.com/{repo}/pull/{number}"),
                of,
                task: p.task_id,
                main: false,
                status: None,
                number: number.to_owned(),
                changed: p.created_at,
            };
            seen.insert(key).then_some(target)
        })
        .collect()
}

/// A link to a task or a pull request in a message, for a chip in its place.
#[derive(Debug, PartialEq, Eq)]
pub struct Link<'a> {
    pub range: Range<usize>,
    pub label: String,
    pub url: &'a str,
}

/// Every link in `text` that `@` could have written.
#[must_use]
pub fn links(text: &str) -> Vec<Link<'_>> {
    let mut out: Vec<Link<'_>> = Vec::new();
    let mut open: Option<(usize, String)> = None;
    let mut chars = text.char_indices();
    while let Some((i, c)) = chars.next() {
        match (c, &mut open) {
            ('[', _) => open = Some((i, String::new())),
            ('\n', _) => open = None,
            ('\\', Some((_, label))) => label.extend(chars.next().map(|(_, c)| c)),
            (']', Some(_)) => {
                let Some((start, label)) = open.take() else {
                    continue;
                };
                let rest = &text[i + 1..];
                let to = rest.strip_prefix('(').and_then(|r| r.split_once(')'));
                // The address, and maybe a title after it.
                let to = to
                    .map(|(to, _)| (to, to.split(' ').next().unwrap_or(to)))
                    .filter(|(_, url)| url.starts_with(TASK) || pr_key(url).is_some());
                // An image's text is not a chip, nor is an empty one.
                if let Some((to, url)) = to
                    && !label.trim().is_empty()
                    && !text[..start].ends_with('!')
                {
                    out.push(Link {
                        range: start..i + 1 + to.len() + 2,
                        label,
                        url,
                    });
                }
            }
            (c, Some((_, label))) => label.push(c),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::store::model::Node;

    fn node(id: &str, title: &str, at: &str) -> Node {
        Node {
            id: id.into(),
            title: title.into(),
            updated_at: Some(at.into()),
            ..Node::default()
        }
    }

    fn data() -> Data {
        Data {
            nodes: vec![
                node("t_0000aaaa11112222", "Fix login", "2026-12-01"),
                Node {
                    parent_id: Some("t_0000aaaa11112222".into()),
                    ..node("t_0000bbbb33334444", "写登录测试", "2026-12-03")
                },
                Node {
                    archived_at: Some("2026-12-02".into()),
                    ..node("t_0000cccc", "Old login", "2026-12-02")
                },
            ],
            ..Data::default()
        }
    }

    fn listed(d: &Data) -> Vec<Target> {
        let pr = |n: u32, title: Option<&str>| {
            json!({"taskId": "t_0000aaaa11112222", "kind": "pr", "title": title,
                "ref": format!("https://github.com/o/r/pull/{n}"), "createdAt": "2026-12-02"})
        };
        let v =
            json!({"items": [pr(12, Some("feat: login")), pr(12, None), pr(120, Some("o/r#120"))]});
        prs(&v, d)
    }

    #[test]
    fn an_at_inside_a_word_or_before_a_space_is_ordinary_text() {
        let q = |t: &'static str| query(t, t.len()).map(|(r, s)| (r.start, s));
        assert_eq!(q("@"), Some((0, "")));
        assert_eq!(q("看一下@登录"), Some((9, "登录")));
        assert_eq!(q("看＠12"), Some((3, "12")));
        assert_eq!(q("(@fix"), Some((1, "fix")));
        for t in ["luke@example.com", "npm i a/@b", "@ x", "hi", "@a\n"] {
            assert_eq!(q(t), None, "{t}");
        }
        assert_eq!(q("@fix login"), Some((0, "fix login")));
        assert_eq!(q("@a very long line of text that names nothing"), None);
        // Only what is before the cursor counts.
        assert_eq!(query("@fix it", 4), Some((0..4, "fix")));
        assert_eq!(query("字", 1), None);
    }

    #[test]
    fn tasks_and_prs_are_found_by_name_or_number() {
        let d = data();
        let prs = listed(&d);
        let f = |t: &str| -> Vec<String> {
            let found = find(&d, &prs, t);
            found.into_iter().map(|t| t.label).collect()
        };
        assert_eq!(
            f("LOGIN"),
            ["Fix login", "#12 feat: login", "#120 Fix login"]
        );
        assert_eq!(f("fix login"), ["Fix login", "#120 Fix login"]);
        assert_eq!(f("12"), ["#12 feat: login", "#120 Fix login"]);
        assert_eq!(f("#120"), ["#120 Fix login"]);
        assert_eq!(f("登录"), ["写登录测试"]);
        assert_eq!(f("bbbb3333"), ["写登录测试"]);
        assert_eq!(f(""), ["Fix login"], "main tasks only");
        assert_eq!(f("#"), ["#12 feat: login", "#120 Fix login"]);
        for text in ["types/node", "bob hello", "fix login please"] {
            assert!(f(text).is_empty(), "{text}");
        }
        assert_eq!(
            prs[0].link(),
            r#"[#12 feat: login](https://github.com/o/r/pull/12 "task t_0000aaaa11112222")"#
        );
        assert_eq!(find(&d, &prs, "测试")[0].of, "Fix login");
    }

    #[test]
    fn a_link_reads_back_as_it_was_written() {
        let d = Data {
            nodes: vec![node("t_1", "[ui] a\\b", "")],
            ..Data::default()
        };
        let link = find(&d, &[], "ui")[0].link();
        assert_eq!(link, "[\\[ui\\] a\\\\b](captain://task/t_1)");
        let text = format!("看 {link}，和 [#12 x](https://github.com/o/r/pull/12 \"task t_2\")");
        let got = links(&text);
        assert_eq!(got.len(), 2);
        assert_eq!(
            (got[0].label.as_str(), got[0].url),
            ("[ui] a\\b", "captain://task/t_1")
        );
        assert_eq!(&text[got[0].range.clone()], link);
        assert_eq!(
            (got[1].label.as_str(), got[1].url),
            ("#12 x", "https://github.com/o/r/pull/12")
        );
        assert!(text[got[1].range.clone()].ends_with("t_2\")"));
        for other in [
            "[a](https://a.b)",
            "![a](captain://task/t_1)",
            "[a]",
            "[a\n](captain://task/t_1)",
        ] {
            assert!(links(other).is_empty(), "{other}");
        }
    }
}
