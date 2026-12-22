//! Whether an agent's call only reads (Luke 12/22: "All the read access should be allowed"). Here,
//! not in one of its users, because three of them must agree: `capi hook PreToolUse`, the daemon's
//! answer to a permission request, and the connectors' proxy.
//!
//! A hook sees a tool's name and arguments, never the annotations its server gives it, so the name
//! decides, and for a database tool the statement. What cannot be told apart from a write is one.

mod args;
mod sql;

use serde_json::Value;

/// Verbs that, first in a name, make what follows the thing read: `get_comment`.
const LEADS: &str = "\
    get list search read fetch query find describe lookup show";

/// Verbs that read too, but say less: not with a word that can be a write.
const SOFT_LEADS: &str = "view count browse inspect check preview";

/// Products and servers that put their own name before the verb: `slack_read_channel`. Any other
/// word there may be the verb itself, so the call is not known to read.
const SERVICES: &str = "\
    ai api asana atlassian aws azure bigquery bitbucket browser calendar captain claude compass \
    confluence context7 datadog db discord docker docs drive figma gcp git github gitlab gmail \
    google grafana hub hubspot intercom jira k8s kubernetes linear mcp memory microsoft mongo \
    mongodb mysql neo4j notion onedrive outlook playwright postgres redis salesforce sentry \
    sharepoint sheets slack slides snowflake spotify sqlite stripe supabase teams trello wiki \
    zendesk";

/// Things that come before the verb in servers that name tools the other way round:
/// `pull_request_read`, `channels_list`.
const NOUNS: &str = "issue pull request user users channels conversations";

/// What may follow "and" or "or" in the name of a read; another verb may not.
const JOINED: &str = "private public key keys id ids name names approvers";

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
    apikeys cookie cookies localstorage sessionstorage dsn connectionstring connectionstrings \
    keychain jwt env dotenv kubeconfig";

/// The same, said in two words: `get_connection_string`, `getLocalStorage`.
const SECRET_PAIRS: [(&str, &str); 16] = [
    ("connection", "string"),
    ("connection", "strings"),
    ("connection", "uri"),
    ("connection", "url"),
    ("database", "url"),
    ("local", "storage"),
    ("session", "storage"),
    ("storage", "state"),
    ("environment", "variable"),
    ("environment", "variables"),
    ("api", "key"),
    ("api", "keys"),
    ("private", "key"),
    ("private", "keys"),
    ("access", "key"),
    ("access", "keys"),
];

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

/// Whether an MCP tool, by the name its server gives it, only reads when called with `args`. What
/// neither the name nor the arguments make plain is not a read.
#[must_use]
pub fn mcp_reads(tool: &str, args: Option<&Value>) -> bool {
    let words = words(tool);
    let any = |list: &str| words.iter().any(|w| listed(list, w));
    if hands_over_a_secret(&words) || args::asks_for_a_change(args) {
        return false;
    }
    let statements = match args::statements(&words, args) {
        args::Statements::Unclear => return false,
        args::Statements::Read(n) => n,
    };
    // `execute_sql` and `run_query` do what their statement does, and nothing else.
    let runs_it = statements > 0
        && any(args::STATEMENT)
        && !args::stores_result(args)
        && words.iter().all(|w| {
            let w = w.as_str();
            matches!(w, "execute" | "exec" | "run")
                || !(listed(WRITE, w) || listed(WRITE_OR_NOUN, w))
        });
    runs_it || name_reads(&words)
}

fn hands_over_a_secret(words: &[String]) -> bool {
    words.iter().any(|w| listed(SECRET, w))
        || words.windows(2).any(|two| {
            SECRET_PAIRS
                .iter()
                .any(|(a, b)| two[0] == *a && two[1] == *b)
        })
}

/// A name reads when its verb does and stands where the verb goes: first, after the product's own
/// name at most. A read word anywhere else says nothing about what the call does.
fn name_reads(words: &[String]) -> bool {
    let has = |list: &str| words.iter().any(|w| listed(list, w));
    if has(WRITE) || !joins_only_things(words) {
        return false;
    }
    let rest: Vec<&str> = words
        .iter()
        .map(String::as_str)
        .skip_while(|w| listed(SERVICES, w))
        .collect();
    match rest.as_slice() {
        ["whoami" | "status" | "info"] | ["user", "info"] => true,
        [lead, ..] if listed(LEADS, lead) => true,
        ["check", "in" | "out" | "off", ..] => false,
        [lead, ..] if listed(SOFT_LEADS, lead) => !has(WRITE_OR_NOUN),
        [things @ .., "read" | "list" | "search"] => things.iter().all(|w| listed(NOUNS, w)),
        _ => false,
    }
}

/// `get_benefits_and_approvers`, not `list_and_ban`.
fn joins_only_things(words: &[String]) -> bool {
    words.iter().enumerate().all(|(i, w)| {
        !matches!(w.as_str(), "and" | "or" | "then")
            || words.get(i + 1).is_some_and(|next| listed(JOINED, next))
    })
}

/// Words of a tool name: `notion-get-self`, `search_threads`, `getUserInfo`.
fn words(tool: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    let mut chars = tool.chars().peekable();
    while let Some(c) = chars.next() {
        if !c.is_ascii_alphanumeric() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
            continue;
        }
        // `getIssue`, and `URLDelete`, whose second word starts at the last capital of a run.
        let starts = prev_lower || chars.peek().is_some_and(char::is_ascii_lowercase);
        if c.is_ascii_uppercase() && starts && !cur.is_empty() {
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
mod tests;
