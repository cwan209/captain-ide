//! Row helpers shared by the domains, as `sql.ts`: rows become camelCase JSON objects (booleans
//! restored) that serde turns into the entity types, and entity objects become column maps.

use captain_protocol::{CaptainError, Id, IdKind};
use rusqlite::types::{Value as SqlValue, ValueRef};
use rusqlite::{Connection, Row, ToSql, params_from_iter};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Number, Value};

use crate::Result;
use crate::error::{ErrorExt, OrInternal, err, internal, not_found, validation};

pub(crate) type Obj = Map<String, Value>;

/// Columns stored as INTEGER 0/1 but exposed as booleans.
const BOOL_COLUMNS: &[&str] = &[
    "by_person",
    "taken_over",
    "cost_is_estimate",
    "enabled",
    "paused",
    "rotate",
    "is_option",
    "no_repo",
    "pr_per_subtask",
];

pub(crate) fn snake(key: &str) -> String {
    let mut out = String::with_capacity(key.len() + 4);
    for c in key.chars() {
        if c.is_ascii_uppercase() {
            out.push('_');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

pub(crate) fn camel(col: &str) -> String {
    let mut out = String::with_capacity(col.len());
    let mut chars = col.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '_' && chars.peek().is_some_and(char::is_ascii_lowercase) {
            if let Some(n) = chars.next() {
                out.push(n.to_ascii_uppercase());
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub(crate) fn sql_to_json(v: ValueRef<'_>) -> Result<Value> {
    Ok(match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::Number(Number::from(i)),
        ValueRef::Real(f) => crate::json::js_number(f),
        ValueRef::Text(t) => Value::String(String::from_utf8(t.to_vec()).map_err(internal)?),
        ValueRef::Blob(_) => return Err(internal("unexpected blob column")),
    })
}

/// A row with its column names as they are (`snake_case`), values as JSON.
pub(crate) fn raw_row(row: &Row<'_>) -> Result<Obj> {
    let stmt = row.as_ref();
    let mut out = Obj::new();
    for i in 0..stmt.column_count() {
        let name = stmt.column_name(i).or_internal()?.to_owned();
        out.insert(name, sql_to_json(row.get_ref(i).or_internal()?)?);
    }
    Ok(out)
}

/// DB row → camelCase object with booleans restored. Callers parse the result with serde.
pub(crate) fn camel_row(row: &Row<'_>) -> Result<Obj> {
    let mut out = Obj::new();
    for (col, v) in raw_row(row)? {
        let v = if BOOL_COLUMNS.contains(&col.as_str()) && !v.is_null() {
            Value::Bool(v.as_i64() == Some(1))
        } else {
            v
        };
        out.insert(camel(&col), v);
    }
    Ok(out)
}

pub(crate) fn parse<T: DeserializeOwned>(o: Obj) -> Result<T> {
    serde_json::from_value(Value::Object(o)).or_internal()
}

pub(crate) fn to_obj<T: Serialize>(v: &T) -> Result<Obj> {
    match serde_json::to_value(v).or_internal()? {
        Value::Object(o) => Ok(o),
        _ => Err(internal("expected an object")),
    }
}

/// Run a query and collect every row through `f`.
pub(crate) fn query<T>(
    conn: &Connection,
    sql: &str,
    params: &[&dyn ToSql],
    mut f: impl FnMut(&Row<'_>) -> Result<T>,
) -> Result<Vec<T>> {
    let mut stmt = conn.prepare_cached(sql).or_internal()?;
    let mut rows = stmt.query(params).or_internal()?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().or_internal()? {
        out.push(f(row)?);
    }
    Ok(out)
}

/// The first row through `f`, or None.
pub(crate) fn query_one<T>(
    conn: &Connection,
    sql: &str,
    params: &[&dyn ToSql],
    mut f: impl FnMut(&Row<'_>) -> Result<T>,
) -> Result<Option<T>> {
    let mut stmt = conn.prepare_cached(sql).or_internal()?;
    let mut rows = stmt.query(params).or_internal()?;
    match rows.next().or_internal()? {
        Some(row) => f(row).map(Some),
        None => Ok(None),
    }
}

/// Rows as camelCase objects parsed into `T`.
pub(crate) fn select<T: DeserializeOwned>(
    conn: &Connection,
    sql: &str,
    params: &[&dyn ToSql],
) -> Result<Vec<T>> {
    query(conn, sql, params, |r| parse(camel_row(r)?))
}

pub(crate) fn select_one<T: DeserializeOwned>(
    conn: &Connection,
    sql: &str,
    params: &[&dyn ToSql],
) -> Result<Option<T>> {
    query_one(conn, sql, params, |r| parse(camel_row(r)?))
}

/// First column of every row as text.
pub(crate) fn pluck_strings(
    conn: &Connection,
    sql: &str,
    params: &[&dyn ToSql],
) -> Result<Vec<String>> {
    query(conn, sql, params, |r| r.get::<_, String>(0).or_internal())
}

/// First column of the first row as a JSON value (null when there is no row).
pub(crate) fn scalar(conn: &Connection, sql: &str, params: &[&dyn ToSql]) -> Result<Value> {
    Ok(query_one(conn, sql, params, |r| {
        sql_to_json(r.get_ref(0).or_internal()?)
    })?
    .unwrap_or(Value::Null))
}

pub(crate) fn execute(conn: &Connection, sql: &str, params: &[&dyn ToSql]) -> Result<usize> {
    conn.prepare_cached(sql)
        .or_internal()?
        .execute(params)
        .or_internal()
}

/// camelCase object → (column, value) pairs. Only columns in `allowed` pass: names are spliced
/// into SQL.
pub(crate) fn to_columns(obj: &Obj, allowed: &[&str]) -> Result<Vec<(String, SqlValue)>> {
    let mut out = Vec::with_capacity(obj.len());
    for (key, v) in obj {
        let col = snake(key);
        if !allowed.contains(&col.as_str()) {
            return Err(internal(format!("unknown column {col}")));
        }
        out.push((col, json_to_sql(v)?));
    }
    Ok(out)
}

pub(crate) fn json_to_sql(v: &Value) -> Result<SqlValue> {
    Ok(match v {
        Value::Null => SqlValue::Null,
        Value::Bool(b) => SqlValue::Integer(i64::from(*b)),
        Value::Number(n) => match n.as_i64() {
            Some(i) => SqlValue::Integer(i),
            None => SqlValue::Real(n.as_f64().ok_or_else(|| internal("number out of range"))?),
        },
        Value::String(s) => SqlValue::Text(s.clone()),
        Value::Array(_) | Value::Object(_) => {
            return Err(internal("cannot store a list or object in a column"));
        }
    })
}

pub(crate) fn insert_row(
    conn: &Connection,
    table: &str,
    cols: &[(String, SqlValue)],
) -> Result<()> {
    let names: Vec<&str> = cols.iter().map(|(c, _)| c.as_str()).collect();
    let marks: Vec<String> = (1..=cols.len()).map(|i| format!("?{i}")).collect();
    let sql = format!(
        "INSERT INTO {table} ({}) VALUES ({})",
        names.join(", "),
        marks.join(", ")
    );
    conn.prepare_cached(&sql)
        .or_internal()?
        .execute(params_from_iter(cols.iter().map(|(_, v)| v)))
        .or_internal()?;
    Ok(())
}

pub(crate) fn update_row(
    conn: &Connection,
    table: &str,
    id: &str,
    cols: &[(String, SqlValue)],
) -> Result<()> {
    if cols.is_empty() {
        return Ok(());
    }
    let sets: Vec<String> = cols
        .iter()
        .enumerate()
        .map(|(i, (c, _))| format!("{c} = ?{}", i + 1))
        .collect();
    let sql = format!(
        "UPDATE {table} SET {} WHERE id = ?{}",
        sets.join(", "),
        cols.len() + 1
    );
    let mut args: Vec<SqlValue> = cols.iter().map(|(_, v)| v.clone()).collect();
    args.push(SqlValue::Text(id.to_owned()));
    let n = conn
        .prepare_cached(&sql)
        .or_internal()?
        .execute(params_from_iter(args.iter()))
        .or_internal()?;
    if n == 1 {
        Ok(())
    } else {
        Err(internal(format!("{table} {id}: expected one row updated")))
    }
}

/// Which fields differ, as `(before, after)` restricted to those fields, in `after`'s key order.
/// A key `before` lacks is left out of `before`, as `undefined` is in TS.
pub(crate) fn diff(before: &Obj, after: &Obj) -> Option<(Obj, Obj)> {
    let mut b = Obj::new();
    let mut a = Obj::new();
    for (k, v) in after {
        let old = before.get(k);
        if old != Some(v) {
            if let Some(old) = old {
                b.insert(k.clone(), old.clone());
            }
            a.insert(k.clone(), v.clone());
        }
    }
    if a.is_empty() { None } else { Some((b, a)) }
}

/// `^[a-z]{1,2}_[0-9a-f]{4,32}$`: a full id or an id fragment (protocol `IdRefSchema`).
pub(crate) fn is_id_ref(s: &str) -> bool {
    let Some((p, hex)) = s.split_once('_') else {
        return false;
    };
    (1..=2).contains(&p.len())
        && p.bytes().all(|b| b.is_ascii_lowercase())
        && (4..=32).contains(&hex.len())
        && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn table_of(kind: IdKind) -> Option<&'static str> {
    Some(match kind {
        IdKind::Task => "tasks",
        IdKind::Run => "runs",
        IdKind::Ask => "asks",
        IdKind::Source => "sources",
        IdKind::Subscription => "subscriptions",
        IdKind::CommentThread => "comment_threads",
        IdKind::Trial => "trials",
        IdKind::Lesson => "lessons",
        IdKind::Wiki => "wiki_pages",
        IdKind::Artifact => "artifacts",
        _ => return None,
    })
}

/// The display form of an id: its last 8 hex digits.
/// `t_` plus the last 8 hex digits, as people see ids (protocol `shortId`).
pub(crate) fn short_id(id: &str) -> String {
    let kind = id.split_once('_').map_or("", |(k, _)| k);
    let tail = id.get(id.len().saturating_sub(8)..).unwrap_or(id);
    format!("{kind}_{tail}")
}

/// Resolve what a user or agent typed (full id, unique prefix or unique tail of the hex part) to a
/// full id. Short ids are tails (ids made in the same minute share their first digits), so both
/// directions are accepted.
pub(crate) fn resolve_id(conn: &Connection, kind: IdKind, r: &str) -> Result<String> {
    let table = table_of(kind)
        .ok_or_else(|| validation(format!("{} ids cannot be looked up", kind.name())))?;
    let prefix = kind.prefix();
    let Some(frag) = r.strip_prefix(prefix).and_then(|x| x.strip_prefix('_')) else {
        return Err(bad_ref(kind, r));
    };
    if !is_id_ref(r) {
        return Err(bad_ref(kind, r));
    }
    // Nearly every id comes whole, and by its key it is found at once. The search below reads every
    // id there is: with a year of runs (20,000) that kept an idle daemon at 20 % of a core.
    let whole = format!("SELECT id FROM {table} WHERE id = ?1");
    if let Some(id) = pluck_strings(conn, &whole, &[&r])?.pop() {
        return Ok(id);
    }
    // Hex only (checked above), so LIKE needs no escaping.
    let ids = pluck_strings(
        conn,
        &format!("SELECT id FROM {table} WHERE id LIKE ?1 OR id LIKE ?2 LIMIT 6"),
        &[&format!("{prefix}_{frag}%"), &format!("{prefix}_%{frag}")],
    )?;
    match ids.as_slice() {
        [] => Err(not_found(format!("no {} matches {r}", kind.name()))),
        [one] => Ok(one.clone()),
        many => Err(err(
            captain_protocol::ErrorCode::AmbiguousId,
            format!("{r} matches more than one {}", kind.name()),
        )
        .hint("type more digits")
        .data(serde_json::json!({
            "candidates": many.iter().map(|x| short_id(x)).collect::<Vec<_>>()
        }))),
    }
}

fn bad_ref(kind: IdKind, r: &str) -> CaptainError {
    let name = kind.name();
    let a = if name.starts_with('a') { "an" } else { "a" };
    err(
        captain_protocol::ErrorCode::Validation,
        format!("\"{r}\" is not {a} {name} id"),
    )
    .hint(format!("expected {}_…", kind.prefix()))
}

/// A fresh id of `kind` checked to be one (the generator may be a test's).
pub(crate) fn check_id(id: &str, kind: IdKind) -> Result<String> {
    Id::parse_kind(id, kind).map(|i| i.to_string())
}

/// `json!({...})` as an object; anything else is a bug.
pub(crate) fn object(v: Value) -> Obj {
    match v {
        Value::Object(o) => o,
        other => {
            let mut o = Obj::new();
            o.insert("value".into(), other);
            o
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_conversion() {
        assert_eq!(snake("parentId"), "parent_id");
        assert_eq!(camel("leader_run_id"), "leaderRunId");
        assert_eq!(camel("ctx_pct"), "ctxPct");
    }

    #[test]
    fn diff_keeps_only_changes() {
        let b: Obj = serde_json::from_str(r#"{"a":1,"b":2}"#).unwrap();
        let a: Obj = serde_json::from_str(r#"{"a":1,"b":3,"c":4}"#).unwrap();
        let (x, y) = diff(&b, &a).unwrap();
        assert_eq!(Value::Object(x).to_string(), r#"{"b":2}"#);
        assert_eq!(Value::Object(y).to_string(), r#"{"b":3,"c":4}"#);
        assert!(diff(&b, &b).is_none());
    }

    #[test]
    fn id_refs() {
        assert!(is_id_ref("t_abcd"));
        assert!(is_id_ref("ct_0123456789abcdef0123456789abcdef"));
        assert!(!is_id_ref("t_abc"));
        assert!(!is_id_ref("T_abcd"));
        assert!(!is_id_ref("abc_abcd"));
    }
}
