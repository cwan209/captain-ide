//! Whether an agent's call only reads (Luke 12/22: "All the read access should be allowed"). Here,
//! not in one of its users, because three of them must agree: `capi hook PreToolUse`, the daemon's
//! answer to a permission request, and the connectors' proxy.
//!
//! A hook sees a tool's name and arguments, never the annotations its server gives it, so the name
//! decides, and for a database tool the statement. What cannot be told apart from a write is one.

mod sql;

use serde_json::Value;

/// Verbs of a call that only reads.
const READ: &str = "\
    get list search read fetch query find describe view lookup show count browse inspect check \
    status whoami info preview";

/// Read verbs that, first in a name, make what follows the thing read: `get_comment`.
const LEADS: &str = "\
    get list search read fetch query find describe lookup show";

/// Words that say a call changes something; they win over a read verb (`get_or_create`).
const WRITE: &str = "\
    create update delete remove send write edit move trash add insert append upload rename \
    duplicate publish spawn stop cancel complete resolve apply save put clear restore respond \
    invite assign execute exec click navigate press fill drag drop select upgrade convert \
    replace reset approve reject submit enable disable transfer grant revoke kill terminate \
    deploy trigger retry rerun install uninstall pay purchase buy subscribe unsubscribe upsert \
    modify destroy purge truncate alter";

/// Words that are a write as a verb and a thing to read as a noun: `merge_pull_request` changes,
/// `get_merge_request` looks.
const WRITE_OR_NOUN: &str = "\
    post share set reply forward comment archive copy label mark patch draft merge close open \
    start run type link lock import export sync release book order schedule";

/// A call that hands over a secret is no plain read: the person still decides.
const SECRET: &str = "\
    secret secrets password passwords passcode credential credentials token tokens otp apikey \
    apikeys";

/// Words of a tool that runs a statement given to it.
const STATEMENT: &str = "sql query queries statement";

/// Longer than any address a person would call a lookup; past it, it may be carrying data out.
const MAX_URL: usize = 512;

/// Whether `word` is in a list written as words with spaces between them.
fn listed(list: &str, word: &str) -> bool {
    list.split(' ').any(|w| w == word)
}

/// Whether a call of `tool` (its full name, as the agent's hooks give it) with `input` reads the
/// web or an MCP server and changes nothing.
#[must_use]
pub fn only_reads(tool: &str, input: Option<&Value>) -> bool {
    match tool {
        "WebSearch" => true,
        "WebFetch" => input
            .and_then(|i| i.get("url"))
            .and_then(Value::as_str)
            .is_some_and(plain_url),
        _ => tool
            .strip_prefix("mcp__")
            .and_then(|rest| rest.split_once("__"))
            .is_some_and(|(_, name)| mcp_reads(name, input)),
    }
}

/// An address to look at: http(s), no sign-in in it, and short.
#[must_use]
pub fn plain_url(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    let host = rest.and_then(|r| r.split(['/', '?', '#']).next());
    url.len() <= MAX_URL && host.is_some_and(|h| !h.is_empty() && !h.contains('@'))
}

/// Whether an MCP tool, by the name its server gives it, only reads when called with `args`.
#[must_use]
pub fn mcp_reads(tool: &str, args: Option<&Value>) -> bool {
    let words = words(tool);
    let any = |list: &str| words.iter().any(|w| listed(list, w));
    if any(SECRET) {
        return false;
    }
    let mut statements = Vec::new();
    if any(STATEMENT) {
        strings(args, &mut statements);
        statements.retain(|s| sql::is_statement(s));
    }
    // An argument called `sql` is one even when it does not look like it.
    named_sql(args, &mut statements);
    if !statements.iter().all(|s| sql::only_reads(s)) {
        return false;
    }
    // `execute_sql` and `run_query` do what their statement does, and nothing else.
    let runs_it = !statements.is_empty()
        && any(STATEMENT)
        && !stores_result(args)
        && words.iter().all(|w| {
            let w = w.as_str();
            matches!(w, "execute" | "exec" | "run")
                || !(listed(WRITE, w) || listed(WRITE_OR_NOUN, w))
        });
    runs_it || name_reads(&words)
}

fn name_reads(words: &[String]) -> bool {
    let has = |list: &str| words.iter().any(|w| listed(list, w));
    if !has(READ) || has(WRITE) {
        return false;
    }
    let verb = words
        .iter()
        .map(String::as_str)
        .find(|w| listed(READ, w) || listed(WRITE_OR_NOUN, w));
    !has(WRITE_OR_NOUN) || (verb.is_some_and(|v| listed(LEADS, v)) && !has("and or then"))
}

/// Every string in `v`, however deep: servers name their statement argument as they like.
fn strings<'a>(v: Option<&'a Value>, out: &mut Vec<&'a str>) {
    match v {
        Some(Value::String(s)) => out.push(s),
        Some(Value::Array(a)) => a.iter().for_each(|x| strings(Some(x), out)),
        Some(Value::Object(o)) => o.values().for_each(|x| strings(Some(x), out)),
        _ => {}
    }
}

/// An argument that says where to keep what the statement returns (`destinationTable`).
fn stores_result(v: Option<&Value>) -> bool {
    const PLACES: &str = "destination target write save file path create";
    match v {
        Some(Value::Array(a)) => a.iter().any(|x| stores_result(Some(x))),
        Some(Value::Object(o)) => o
            .iter()
            .any(|(key, x)| words(key).iter().any(|w| listed(PLACES, w)) || stores_result(Some(x))),
        _ => false,
    }
}

fn named_sql<'a>(v: Option<&'a Value>, out: &mut Vec<&'a str>) {
    match v {
        Some(Value::Array(a)) => a.iter().for_each(|x| named_sql(Some(x), out)),
        Some(Value::Object(o)) => {
            for (key, x) in o {
                if words(key).iter().any(|w| w == "sql") {
                    strings(Some(x), out);
                } else {
                    named_sql(Some(x), out);
                }
            }
        }
        _ => {}
    }
}

/// Words of a tool name: `notion-get-self`, `search_threads`, `getUserInfo`.
fn words(tool: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for c in tool.chars() {
        if !c.is_ascii_alphanumeric() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
            continue;
        }
        if c.is_ascii_uppercase() && prev_lower && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        cur.push(c.to_ascii_lowercase());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn lookups_by_name() {
        for tool in [
            "notion-get-self",
            "notion-get-comments",
            "search_threads",
            "get_message",
            "list_events",
            "read_file_content",
            "getUserInfo",
            "getJiraIssue",
            "searchJiraIssuesUsingJql",
            "getIssueLinkTypes",
            "lookupJiraAccountId",
            "atlassianUserInfo",
            "get_merge_request",
            "get_draft",
            "list_labels",
            "search",
            "fetch",
        ] {
            assert!(mcp_reads(tool, None), "{tool}");
        }
    }

    #[test]
    fn writes_and_the_unclear_are_not_reads() {
        for tool in [
            "send_message",
            "create_draft",
            "trash_file",
            "notion-update-page",
            "get_or_create",
            "find_and_replace",
            "search_and_merge",
            "merge_pull_request",
            "post_info",
            "comment_on_view",
            "run_check",
            "check_and_close",
            "browser_click",
            "resolve-library-id",
            "frobnicate",
            "execute_sql",
            "run_query",
            "",
        ] {
            assert!(!mcp_reads(tool, None), "{tool}");
        }
    }

    #[test]
    fn handing_over_a_secret_still_asks() {
        for tool in [
            "get_secret",
            "read-password",
            "getAccessToken",
            "list_credentials",
        ] {
            assert!(!mcp_reads(tool, None), "{tool}");
        }
    }

    #[test]
    fn a_database_tool_reads_when_its_statement_does() {
        for (tool, args) in [
            ("run_query", json!({"sql": "SELECT count(*) FROM t"})),
            (
                "execute_sql",
                json!({"project": "p", "query": "with a as (select 1) select * from a"}),
            ),
            ("query", json!({"statement": "show tables"})),
            // Words to look for, not a statement: the tool does not run any.
            ("search_threads", json!({"query": "delete the old report"})),
            ("query_docs", json!({"text": "how do I page results"})),
        ] {
            assert!(mcp_reads(tool, Some(&args)), "{tool} {args}");
        }
        for (tool, args) in [
            ("run_query", json!({"sql": "DELETE FROM t"})),
            ("query", json!({"sql": "drop table t"})),
            ("query", json!({"sql": "frob the table"})),
            ("get_rows", json!({"options": {"sqlText": "delete from t"}})),
            ("query", json!({"sql": "select 1; drop table t"})),
            (
                "query",
                json!({"batch": [{"q": "select 1"}, {"q": "delete from t"}]}),
            ),
            ("query", json!({"query": "mutation { deleteAll }"})),
            ("execute_sql", json!({"file": "/tmp/x.sql"})),
            ("execute_script", json!({"sql": "select 1"})),
            ("update_query", json!({"sql": "select 1"})),
            ("save_query", json!({"sql": "select 1"})),
            (
                "run_query",
                json!({"sql": "select 1", "destinationTable": "t"}),
            ),
        ] {
            assert!(!mcp_reads(tool, Some(&args)), "{tool} {args}");
        }
    }

    #[test]
    fn web_pages() {
        let fetch = |url: &str| only_reads("WebFetch", Some(&json!({"url": url, "prompt": "x"})));
        assert!(fetch("https://example.com/a?b=c"));
        assert!(only_reads("WebSearch", Some(&json!({"query": "x"}))));
        for url in [
            "",
            "https://",
            "file:///etc/passwd",
            "ftp://example.com",
            "https://user:pw@example.com",
        ] {
            assert!(!fetch(url), "{url}");
        }
        assert!(!fetch(&format!(
            "https://example.com/?d={}",
            "x".repeat(600)
        )));
        assert!(!only_reads("WebFetch", None));
        for other in ["Bash", "Write", "Task", "mcp__x", "get_x"] {
            assert!(!only_reads(other, None), "{other}");
        }
    }
}
