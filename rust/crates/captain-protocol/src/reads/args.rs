//! What a call's arguments say about it: a tool named like a read can still be handed a write.

use serde_json::Value;

use super::{WRITE, listed, name_reads, sql, words};

/// Words of a tool that runs a statement given to it.
pub(super) const STATEMENT: &str = "sql query queries statement";

/// Tools that take a statement though their name does not say so.
const ENGINES: &str = "cypher graphql mongo mongodb neo4j redis";

/// Tools whose text is words to look for, or a language that can only search.
const SEARCHES: &str = "docs documentation aql cql jql";

/// Arguments that hold the statement.
const STATEMENT_KEYS: &str = "\
    sql query queries statement statements q cypher command commands script pipeline graphql";

/// Arguments that choose what the call does.
const CHOOSES: &str = "method verb action operation op command";

/// Arguments that carry something to the other side.
const CARRIES: &str = "body payload";

/// Statement words of databases that do not speak SQL.
const CHANGES: &str = "\
    del flush flushall flushdb hset hdel lpush rpush lpop rpop sadd srem zadd incr decr expire \
    persist detach foreach out eval evalsha replace merge drop truncate alter grant revoke kill \
    shutdown mutation";

/// Whether an argument picks something other than a read (`method`), or sends a body along.
pub(super) fn asks_for_a_change(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Array(a)) => a.iter().any(|x| asks_for_a_change(Some(x))),
        Some(Value::Object(o)) => o.iter().any(|(key, x)| {
            let name = words(key);
            let mut said = Vec::new();
            if name.last().is_some_and(|w| listed(CHOOSES, w)) || name.iter().any(|w| w == "method")
            {
                strings(Some(x), &mut said);
            }
            said.iter().any(|s| !choice_reads(s))
                || (listed(CARRIES, &key.to_ascii_lowercase()) && !is_empty(x))
                || asks_for_a_change(Some(x))
        }),
        _ => false,
    }
}

/// `GET`, or an operation named like a read (`get_comments`), or a statement judged as one.
fn choice_reads(s: &str) -> bool {
    s.is_empty()
        || matches!(s.to_ascii_uppercase().as_str(), "HEAD" | "OPTIONS")
        || name_reads(&words(s))
        || sql::only_reads(s)
}

fn is_empty(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(_) => true,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        Value::Number(_) => false,
    }
}

pub(super) enum Statements {
    /// All of them, this many, only read.
    Read(usize),
    /// One changes something, or cannot be told apart from one that does.
    Unclear,
}

/// The statements a call hands to its tool.
pub(super) fn statements(tool: &[String], args: Option<&Value>) -> Statements {
    let any = |list: &str| tool.iter().any(|w| listed(list, w));
    let mut out = Vec::new();
    if any(STATEMENT) || any(ENGINES) {
        let searches = any(SEARCHES);
        let mut all = Vec::new();
        strings(args, &mut all);
        if !searches && all.iter().any(|s| !sql::only_reads(s) && says_change(s)) {
            return Statements::Unclear;
        }
        out.extend(all.into_iter().filter(|s| sql::is_statement(s)));
        if !searches {
            under(args, STATEMENT_KEYS, &mut out);
        }
    }
    // An argument called `sql` is one even when it does not look like it.
    under(args, "sql", &mut out);
    if out.iter().all(|s| sql::only_reads(s)) {
        Statements::Read(out.len())
    } else {
        Statements::Unclear
    }
}

/// `db.users.deleteMany({})`, `FLUSHALL`.
fn says_change(s: &str) -> bool {
    words(s)
        .iter()
        .any(|w| listed(CHANGES, w) || listed(WRITE, w) || w == "set")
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

/// Strings of the arguments whose name has a word in `keys`.
fn under<'a>(v: Option<&'a Value>, keys: &str, out: &mut Vec<&'a str>) {
    match v {
        Some(Value::Array(a)) => a.iter().for_each(|x| under(Some(x), keys, out)),
        Some(Value::Object(o)) => {
            for (key, x) in o {
                if words(key).iter().any(|w| listed(keys, w)) {
                    strings(Some(x), out);
                } else {
                    under(Some(x), keys, out);
                }
            }
        }
        _ => {}
    }
}

/// An argument that says where to keep what the statement returns (`destinationTable`).
pub(super) fn stores_result(v: Option<&Value>) -> bool {
    const PLACES: &str = "destination target write save file path create";
    match v {
        Some(Value::Array(a)) => a.iter().any(|x| stores_result(Some(x))),
        Some(Value::Object(o)) => o
            .iter()
            .any(|(key, x)| words(key).iter().any(|w| listed(PLACES, w)) || stores_result(Some(x))),
        _ => false,
    }
}
