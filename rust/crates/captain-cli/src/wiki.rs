//! `capi wiki` for a person (§5.6, §9.5): a page reads as markdown with where it came from and
//! what replaced it, search hits as one line each, and `capi wiki edit <page>` with nothing else
//! opens the page in `$EDITOR` and saves it against the version it showed.

use std::fmt::Write as _;
use std::path::Path;
use std::process::Command as Process;

use captain_client::{CallOptions, Connection, Env};
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use crate::output::short_id;

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn page_line(p: &Value) -> String {
    let mark = if s(p, "state") == "superseded" {
        " (superseded)"
    } else {
        ""
    };
    format!(
        "{}  {:<8} {}{mark}  [{}]",
        short_id(s(p, "id")),
        s(p, "kind"),
        s(p, "title"),
        s(p, "slug")
    )
}

fn link_line(l: &Value) -> String {
    let what = match (s(l, "direction"), s(l, "role")) {
        ("out", "source") => "made from",
        ("in", "uses") => "used by",
        ("out", "supersedes") => "replaces",
        ("in", "supersedes") => "replaced by",
        (_, role) => role,
    };
    let title = l.get("title").and_then(Value::as_str).unwrap_or("?");
    let gone = if l.get("deleted").and_then(Value::as_bool) == Some(true) {
        format!("deleted {} ", s(l, "kind"))
    } else {
        String::new()
    };
    format!("  {what} {gone}{} {title}", short_id(s(l, "id")))
}

/// The person's view of a wiki result, or None for anything else (printed as usual).
#[must_use]
pub fn render(method: &str, result: &Value) -> Option<String> {
    let mut out = String::new();
    match method {
        "wiki.show" => {
            let p = result.get("page")?;
            let _ = writeln!(out, "# {}", s(p, "title"));
            let _ = writeln!(
                out,
                "{} · {} · by {} · v{} · {}",
                short_id(s(p, "id")),
                s(p, "kind"),
                s(p, "author"),
                p.get("version").and_then(Value::as_i64).unwrap_or(0),
                s(p, "updatedAt")
            );
            if s(p, "state") == "superseded" {
                let by = short_id(s(p, "supersededBy"));
                let why = s(p, "supersededReason");
                let _ = writeln!(out, "SUPERSEDED by {by}: {why}");
            }
            for l in result.get("links")?.as_array()? {
                let _ = writeln!(out, "{}", link_line(l));
            }
            let _ = write!(out, "\n{}", s(p, "body"));
        }
        "wiki.list" => {
            let items = result.get("items")?.as_array()?;
            if items.is_empty() {
                return Some("(no pages)".to_owned());
            }
            out = items.iter().map(page_line).collect::<Vec<_>>().join("\n");
        }
        "wiki.search" => {
            let items = result.get("items")?.as_array()?;
            if items.is_empty() {
                return Some("(nothing found)".to_owned());
            }
            for i in items {
                let _ = writeln!(out, "{}", page_line(i.get("page")?));
                let _ = writeln!(out, "    {}", plain_snippet(s(i, "snippet")));
            }
        }
        // The brief is the text an agent starts with: print it as text, not a quoted string.
        "task.brief" => result.get("brief")?.as_str()?.clone_into(&mut out),
        _ => return None,
    }
    Some(out.trim_end().to_owned())
}

/// A search snippet on one line without markdown marks (`**`, backticks, heading `#`s, `>`),
/// so `**Answer**` reads as Answer; the `[hit]` brackets stay.
#[must_use]
pub fn plain_snippet(snippet: &str) -> String {
    snippet
        .lines()
        .map(|l| {
            l.trim_start()
                .trim_start_matches('#')
                .trim_start_matches('>')
                .trim()
                .replace("**", "")
                .replace("__", "")
                .replace('`', "")
        })
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The editor command: `$VISUAL`, then `$EDITOR`, then `vi`. Run through `sh` so `code --wait`
/// works; the file is a separate argument, never spliced into the line.
#[must_use]
pub fn editor_command(env: &Env, file: &Path) -> Process {
    let ed = env
        .get("VISUAL")
        .or_else(|| env.get("EDITOR"))
        .filter(|e| !e.trim().is_empty())
        .unwrap_or("vi")
        .to_owned();
    let mut cmd = Process::new("sh");
    cmd.arg("-c")
        .arg(format!("{ed} \"$1\""))
        .arg("sh")
        .arg(file);
    cmd
}

/// Edit one page's body in the editor and save it as the next version. Ok(None): nothing changed.
pub fn edit_in_editor(
    env: &Env,
    conn: &Connection,
    page_ref: &str,
) -> Result<Option<Value>, CaptainError> {
    let io = |e: std::io::Error| CaptainError::new(ErrorCode::Internal, e.to_string());
    let shown = conn.call(
        "wiki.show",
        &json!({ "id": page_ref }),
        &CallOptions::default(),
    )?;
    let page = shown.get("page").cloned().unwrap_or(Value::Null);
    let file = std::env::temp_dir().join(format!(
        "capi-wiki-{}-{}.md",
        std::process::id(),
        short_id(s(&page, "id"))
    ));
    let before = s(&page, "body").to_owned();
    {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt;
        // Private: /tmp is shared, and a page may hold what only this person should read.
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&file)
            .map_err(io)?;
        f.write_all(before.as_bytes()).map_err(io)?;
    }
    let status = editor_command(env, &file).status().map_err(io)?;
    let after = std::fs::read(&file).map_err(io)?;
    if after == before.as_bytes() {
        let _ = std::fs::remove_file(&file);
        return if status.success() {
            Ok(None)
        } else {
            Err(editor_failed(status))
        };
    }
    let saved = if status.success() {
        save(conn, &page, after)
    } else {
        Err(editor_failed(status))
    };
    match saved {
        Ok(r) => {
            let _ = std::fs::remove_file(&file);
            Ok(Some(r))
        }
        Err(e) => Err(still_there(e, &file, &page)),
    }
}

fn editor_failed(status: std::process::ExitStatus) -> CaptainError {
    CaptainError::new(
        ErrorCode::Validation,
        format!("the editor ended with {status}; nothing saved"),
    )
}

fn save(conn: &Connection, page: &Value, body: Vec<u8>) -> Result<Value, CaptainError> {
    let body = String::from_utf8(body)
        .map_err(|_| CaptainError::new(ErrorCode::Validation, "the text is not UTF-8"))?;
    let params = json!({
        "id": s(page, "id"),
        "expectVersion": page.get("version").cloned().unwrap_or(Value::Null),
        "body": body,
    });
    conn.call("wiki.edit", &params, &CallOptions::default())
}

/// The person's text stays in the file the editor had, whatever went wrong: only a conflict kept it,
/// and an hour of work was gone when the daemon stopped meanwhile (exploratory I64, 12/23).
fn still_there(e: CaptainError, file: &Path, page: &Value) -> CaptainError {
    let why = if e.code() == ErrorCode::Conflict {
        "someone saved it meanwhile; your"
    } else {
        "your"
    };
    let (file, slug) = (file.display(), s(page, "slug"));
    e.with_hint(format!(
        "{why} text is in {file}; to save it: `capi wiki edit {slug} --body-file {file} --expect-version <n>`, where `capi wiki show {slug}` says the version"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippets_lose_markdown_marks_and_keep_hits() {
        assert_eq!(
            plain_snippet("…\n**Answer** (user):\n\n## 加，默认 [10] 分钟 `ttl`"),
            "… Answer (user): 加，默认 [10] 分钟 ttl"
        );
    }

    #[test]
    fn a_brief_prints_as_text() {
        let r = json!({ "brief": "# Task\n\nline two\n" });
        assert_eq!(
            render("task.brief", &r).as_deref(),
            Some("# Task\n\nline two")
        );
    }

    #[test]
    fn a_superseded_page_says_so_and_names_its_links() {
        let r = json!({
            "page": {"id": "w_0123456789abcdef0123456789abcdef", "slug": "cache", "title": "Cache",
                "kind": "design", "author": "user", "version": 2, "updatedAt": "t",
                "state": "superseded", "supersededBy": "w_00000000000000000000000011111111",
                "supersededReason": "load test", "body": "Use SQLite."},
            "links": [{"direction": "out", "role": "source", "kind": "task",
                "id": "t_000000000000000000000000aaaaaaaa", "title": "Cache layer", "deleted": true}]
        });
        let text = render("wiki.show", &r).unwrap();
        assert!(text.starts_with("# Cache\nw_89abcdef · design · by user · v2"));
        assert!(text.contains("SUPERSEDED by w_11111111: load test"));
        assert!(text.contains("made from deleted task t_aaaaaaaa Cache layer"));
        assert!(text.ends_with("\n\nUse SQLite."));
        assert_eq!(render("task.get", &r), None);
    }

    #[test]
    fn editor_line_keeps_the_file_out_of_the_shell() {
        let env = Env::from_pairs([("EDITOR", "code --wait")]);
        let cmd = editor_command(&env, Path::new("/tmp/a b;rm.md"));
        let args: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, ["-c", "code --wait \"$1\"", "sh", "/tmp/a b;rm.md"]);
    }
}
