//! Plan review comments (§5.5): Confluence-style threads anchored to quoted text, not to an
//! offset into PLAN.md, which is regenerated and would drift.

mod carried;
mod review;

use captain_protocol::IdKind;
use rusqlite::{Connection, ToSql};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::domains::tasks::{find_task, load_task, subtree_ids};
use crate::error::{ErrorExt, OrInternal, not_found, validation};
use crate::model::{
    CodeSpot, Comment, CommentAnchor, CommentField, CommentThread, CommentThreadState, MockupSpot,
};
use crate::sql::{
    Obj, camel_row, execute, insert_row, object, parse, query, resolve_id, scalar, select,
    to_columns, to_obj,
};
use crate::tx::{Ctx, Tx};
use crate::{CommandOutput, Core, Result};
pub(crate) use carried::open_on;
pub use review::{CodeCommentInput, ReviewParams, ReviewResult};

const THREAD_COLUMNS: &[&str] = &[
    "id",
    "task_id",
    "root_id",
    "field",
    "code",
    "spot",
    "quote",
    "prefix",
    "suffix",
    "state",
    "label",
    "created_at",
    "updated_at",
];

pub(crate) const COMMENT_COLUMNS: &[&str] = &["id", "thread_id", "author", "body", "created_at"];

/// How much text either side of a quote is kept to tell repeats apart (UTF-16 units).
const CONTEXT_CHARS: usize = 32;

// ---- anchoring, in UTF-16 code units as JS strings index ----

/// JS `/\s/`.
fn is_js_space(u: u16) -> bool {
    matches!(
        u,
        0x09..=0x0d
            | 0x20
            | 0xa0
            | 0x1680
            | 0x2000..=0x200a
            | 0x2028
            | 0x2029
            | 0x202f
            | 0x205f
            | 0x3000
            | 0xfeff
    )
}

fn occurrences(text: &[u16], quote: &[u16]) -> Vec<usize> {
    if quote.is_empty() || quote.len() > text.len() {
        return Vec::new();
    }
    (0..=text.len() - quote.len())
        .filter(|&i| text[i..i + quote.len()] == *quote)
        .collect()
}

fn common_suffix(a: &[u16], b: &[u16]) -> usize {
    a.iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(x, y)| x == y)
        .count()
}

fn common_prefix(a: &[u16], b: &[u16]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

fn best(
    text: &[u16],
    cands: &[CommentAnchor],
    prefix: &[u16],
    suffix: &[u16],
) -> Option<CommentAnchor> {
    let mut top = None;
    let mut top_score = None;
    for c in cands {
        let score = common_suffix(&text[..c.start], prefix) + common_prefix(&text[c.end..], suffix);
        if top_score.is_none_or(|s| score > s) {
            top = Some(*c);
            top_score = Some(score);
        }
    }
    top
}

/// Whitespace runs → one space; `map[i]` is the index in the original of collapsed unit `i`.
fn collapse(s: &[u16]) -> (Vec<u16>, Vec<usize>) {
    let mut text = Vec::with_capacity(s.len());
    let mut map = Vec::with_capacity(s.len());
    let mut in_space = false;
    for (i, &u) in s.iter().enumerate() {
        if is_js_space(u) {
            if in_space {
                continue;
            }
            in_space = true;
            text.push(0x20);
        } else {
            in_space = false;
            text.push(u);
        }
        map.push(i);
    }
    (text, map)
}

fn trim_js(s: &[u16]) -> &[u16] {
    let start = s.iter().position(|&u| !is_js_space(u)).unwrap_or(s.len());
    let end = s
        .iter()
        .rposition(|&u| !is_js_space(u))
        .map_or(start, |e| e + 1);
    &s[start..end.max(start)]
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Find a quote in a field's current text (§5.5). Exact occurrences first, the one whose
/// surroundings best match prefix/suffix; then the same with whitespace runs collapsed, so
/// re-wrapping a paragraph does not orphan its comments. None when the quote is gone.
#[must_use]
pub fn locate(text: &str, quote: &str, prefix: &str, suffix: &str) -> Option<CommentAnchor> {
    if quote.is_empty() {
        return None;
    }
    let (t, q, p, s) = (utf16(text), utf16(quote), utf16(prefix), utf16(suffix));
    let exact: Vec<CommentAnchor> = occurrences(&t, &q)
        .into_iter()
        .map(|start| CommentAnchor {
            start,
            end: start + q.len(),
        })
        .collect();
    if let Some(pick) = best(&t, &exact, &p, &s) {
        return Some(pick);
    }
    let (norm, map) = collapse(&t);
    let (cq, _) = collapse(&q);
    let cq = trim_js(&cq);
    if cq.is_empty() {
        return None;
    }
    let loose: Vec<CommentAnchor> = occurrences(&norm, cq)
        .into_iter()
        .map(|i| CommentAnchor {
            start: map.get(i).copied().unwrap_or(0),
            end: map.get(i + cq.len() - 1).copied().unwrap_or(0) + 1,
        })
        .collect();
    best(&t, &loose, &p, &s)
}

/// Context to store with a new quote, so a later edit can still tell repeats apart.
fn context_at(text: &[u16], a: CommentAnchor) -> (String, String) {
    let from = a.start.saturating_sub(CONTEXT_CHARS);
    let to = (a.end + CONTEXT_CHARS).min(text.len());
    (
        String::from_utf16_lossy(&text[from..a.start]),
        String::from_utf16_lossy(&text[a.end.min(text.len())..to]),
    )
}

// ---- rows ----

/// The stored half of a thread: what is written, before its state is read against the text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadRow {
    id: String,
    task_id: String,
    root_id: String,
    field: CommentField,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code: Option<CodeSpot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    spot: Option<MockupSpot>,
    quote: String,
    prefix: String,
    suffix: String,
    /// `open` or `resolved`; `orphaned` is never stored.
    state: CommentThreadState,
    label: Option<String>,
    created_at: String,
    updated_at: String,
}

const SELECT_THREAD: &str = "SELECT id, task_id, root_id, field, code, spot, quote, prefix, suffix, state, label, \
    created_at, updated_at FROM comment_threads";

fn thread_rows(conn: &Connection, where_: &str, args: &[&dyn ToSql]) -> Result<Vec<ThreadRow>> {
    query(
        conn,
        &format!("{SELECT_THREAD} WHERE {where_} ORDER BY created_at, id"),
        args,
        |r| {
            let mut o = camel_row(r)?;
            if o.get("state").and_then(|v| v.as_str()) != Some("resolved") {
                o.insert("state".into(), json!("open"));
            }
            for place in ["code", "spot"] {
                if let Some(Value::String(text)) = o.remove(place) {
                    o.insert(place.into(), serde_json::from_str(&text).or_internal()?);
                }
            }
            parse(o)
        },
    )
}

/// A thread's columns from its JSON form (the event payload's too): `code` and
/// `spot` are stored as JSON text.
pub(crate) fn thread_columns(thread: &Obj) -> Result<Vec<(String, rusqlite::types::Value)>> {
    let mut o = thread.clone();
    for place in ["code", "spot"] {
        if let Some(at) = o.get_mut(place).filter(|c| c.is_object()) {
            *at = json!(at.to_string());
        }
    }
    to_columns(&o, THREAD_COLUMNS)
}

fn find_thread_row(conn: &Connection, id: &str) -> Result<Option<ThreadRow>> {
    Ok(thread_rows(conn, "id = ?1", &[&id])?.into_iter().next())
}

fn comments_of(conn: &Connection, thread_id: &str) -> Result<Vec<Comment>> {
    select(
        conn,
        "SELECT id, thread_id, author, body, created_at FROM comments WHERE thread_id = ?1 ORDER BY created_at, id",
        &[&thread_id],
    )
}

/// The current text of what a thread is on; None when its task is gone or archived (an orphan).
/// Plan prose that was never written reads as empty.
fn field_text(conn: &Connection, task_id: &str, field: CommentField) -> Result<Option<String>> {
    let Some(task) = find_task(conn, task_id)?.filter(|t| t.archived_at.is_none()) else {
        return Ok(None);
    };
    Ok(Some(match field {
        CommentField::Title => task.title,
        CommentField::Brief => task.brief,
        CommentField::Acceptance => task.acceptance,
        CommentField::Node | CommentField::Code | CommentField::Mockup => String::new(),
        CommentField::PlanProse => scalar(
            conn,
            "SELECT prose FROM plans WHERE task_id = ?1",
            &[&task_id],
        )?
        .as_str()
        .unwrap_or("")
        .to_owned(),
    }))
}

/// A stored thread read against the text as it is now: anchor found, or orphaned.
fn thread_of(conn: &Connection, row: ThreadRow) -> Result<CommentThread> {
    let text = field_text(conn, &row.task_id, row.field)?;
    // The diff lives in git, not here: whoever shows a `code` thread finds its lines by the quote.
    // A mockup's words are in a file: a comment on it holds until the leader has answered.
    let unanchored = matches!(
        row.field,
        CommentField::Node | CommentField::Code | CommentField::Mockup
    );
    let anchor = match &text {
        Some(t) if !unanchored => locate(t, &row.quote, &row.prefix, &row.suffix),
        _ => None,
    };
    let lost = text.is_none() || (!unanchored && anchor.is_none());
    let state = if row.state == CommentThreadState::Open && lost {
        CommentThreadState::Orphaned
    } else {
        row.state
    };
    Ok(CommentThread {
        comments: comments_of(conn, &row.id)?,
        id: row.id,
        task_id: row.task_id,
        root_id: row.root_id,
        field: row.field,
        code: row.code,
        spot: row.spot,
        quote: row.quote,
        prefix: row.prefix,
        suffix: row.suffix,
        state,
        label: row.label,
        anchor,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

/// The top of a task's tree.
fn root_of(conn: &Connection, task_id: &str) -> Result<String> {
    let mut cur = find_task(conn, task_id)?;
    let mut seen = std::collections::HashSet::new();
    while let Some(t) = &cur {
        let Some(pid) = t.parent_id.clone() else {
            break;
        };
        if !seen.insert(t.id.clone()) {
            break;
        }
        match find_task(conn, &pid)? {
            Some(parent) => cur = Some(parent),
            None => break,
        }
    }
    Ok(cur.map_or_else(|| task_id.to_owned(), |t| t.id))
}

pub(crate) fn task_of_thread(conn: &Connection, id: &str) -> Result<Option<String>> {
    Ok(scalar(
        conn,
        "SELECT task_id FROM comment_threads WHERE id = ?1",
        &[&id],
    )?
    .as_str()
    .map(str::to_owned))
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommentListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<CommentThreadState>,
}

/// A tree's threads: those on tasks under the root now, plus those made in this tree whose task
/// was since deleted or moved away (orphans stay where people last saw them). Oldest first.
pub(crate) fn list(conn: &Connection, p: &CommentListParams) -> Result<Vec<CommentThread>> {
    let rows = match (&p.root_id, &p.task_id) {
        (None, Some(t)) => {
            let id = resolve_id(conn, IdKind::Task, t)?;
            thread_rows(conn, "task_id = ?1", &[&id])?
        }
        (Some(r), None) => {
            let root = resolve_id(conn, IdKind::Task, r)?;
            let ids = serde_json::to_string(&subtree_ids(conn, &root)?).or_internal()?;
            thread_rows(
                conn,
                "root_id = ?1 OR task_id IN (SELECT value FROM json_each(?2))",
                &[&root, &ids],
            )?
        }
        _ => return Err(validation("comment.list: give rootId or taskId")),
    };
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let t = thread_of(conn, r)?;
        if p.state.is_none_or(|s| s == t.state) {
            out.push(t);
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddCommentParams {
    pub task_id: String,
    pub field: CommentField,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suffix: Option<String>,
    /// Where on the mockup; goes with that field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spot: Option<MockupSpot>,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadResult {
    pub thread: CommentThread,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyParams {
    pub thread_id: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplyResult {
    pub comment: Comment,
    pub thread: CommentThread,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadIdParams {
    pub thread_id: String,
}

fn insert_comment(tx: &mut Tx<'_>, thread_id: &str, body: &str) -> Result<Comment> {
    if body.is_empty() {
        return Err(validation("a comment needs a body"));
    }
    let comment = Comment {
        id: tx.new_id(IdKind::Comment)?,
        thread_id: thread_id.to_owned(),
        author: tx.actor().to_owned(),
        body: body.to_owned(),
        created_at: tx.now().to_owned(),
    };
    insert_row(
        tx.conn,
        "comments",
        &to_columns(&to_obj(&comment)?, COMMENT_COLUMNS)?,
    )?;
    Ok(comment)
}

/// Writes a new thread with its first comment.
fn open_thread(tx: &mut Tx<'_>, row: ThreadRow, body: &str) -> Result<CommentThread> {
    insert_row(tx.conn, "comment_threads", &thread_columns(&to_obj(&row)?)?)?;
    let comment = insert_comment(tx, &row.id, body)?;
    tx.emit(
        "comment.added",
        "task",
        &row.task_id,
        object(json!({ "threadId": row.id, "thread": row, "comment": comment })),
    )?;
    thread_of(tx.conn, row)
}

fn load_thread(conn: &Connection, r: &str) -> Result<ThreadRow> {
    let id = resolve_id(conn, IdKind::CommentThread, r)?;
    find_thread_row(conn, &id)?.ok_or_else(|| not_found(format!("no comment thread {r}")))
}

fn set_state(tx: &mut Tx<'_>, r: &str, state: CommentThreadState) -> Result<ThreadResult> {
    let row = load_thread(tx.conn, r)?;
    // Asking for the state it is in already is a no-op, not an error: two people may click at once.
    if row.state == state {
        return Ok(ThreadResult {
            thread: thread_of(tx.conn, row)?,
        });
    }
    let now = tx.now().to_owned();
    execute(
        tx.conn,
        "UPDATE comment_threads SET state = ?1, updated_at = ?2 WHERE id = ?3",
        &[&state.as_str(), &now, &row.id],
    )?;
    let kind = if state == CommentThreadState::Resolved {
        "comment.resolved"
    } else {
        "comment.reopened"
    };
    tx.emit(
        kind,
        "task",
        &row.task_id,
        object(json!({ "threadId": row.id, "state": state, "updatedAt": now })),
    )?;
    Ok(ThreadResult {
        thread: thread_of(
            tx.conn,
            ThreadRow {
                state,
                updated_at: now,
                ..row
            },
        )?,
    })
}

impl Core {
    /// Open a thread (§5.5). The author is the caller. The quote must be in the field now; a
    /// quote that appears more than once needs prefix or suffix to say which.
    pub fn comment_add(
        &mut self,
        ctx: &Ctx,
        p: &AddCommentParams,
    ) -> Result<CommandOutput<ThreadResult>> {
        self.command("comment.add", ctx, p, |tx| {
            let conn = tx.conn;
            let task = load_task(conn, &resolve_id(conn, IdKind::Task, &p.task_id)?)?;
            if task.archived_at.is_some() {
                return Err(
                    validation(format!("task {} is archived", task.id)).hint("restore it first")
                );
            }
            if p.field == CommentField::Code {
                return Err(validation("a comment on code needs its file and lines")
                    .hint("use comment.review"));
            }
            if p.spot.is_some() != (p.field == CommentField::Mockup) {
                return Err(
                    validation("a comment on the mockup says where, and no other does")
                        .hint("--field mockup --spot '{\"page\":\"#home\"}'"),
                );
            }
            let (mut quote, mut prefix, mut suffix) = (String::new(), String::new(), String::new());
            if p.field == CommentField::Mockup {
                quote = p.quote.clone().unwrap_or_default();
            } else if p.field != CommentField::Node {
                quote = p.quote.clone().unwrap_or_default();
                if quote.is_empty() {
                    return Err(validation(format!(
                        "a comment on {} quotes the text it is about",
                        p.field
                    ))
                    .hint("pass --quote, or use --field node"));
                }
                let text = field_text(conn, &task.id, p.field)?.unwrap_or_default();
                let given_prefix = p.prefix.clone().unwrap_or_default();
                let given_suffix = p.suffix.clone().unwrap_or_default();
                let t16 = utf16(&text);
                if given_prefix.is_empty()
                    && given_suffix.is_empty()
                    && occurrences(&t16, &utf16(&quote)).len() > 1
                {
                    return Err(validation(format!(
                        "\"{quote}\" appears more than once in the {}",
                        p.field
                    ))
                    .hint(
                        "pass --prefix or --suffix (text just before or after it) to say which",
                    ));
                }
                let anchor =
                    locate(&text, &quote, &given_prefix, &given_suffix).ok_or_else(|| {
                        validation(format!("\"{quote}\" is not in the task's {}", p.field))
                            .hint("quote the text as it is now (capi plan show)")
                    })?;
                quote = String::from_utf16_lossy(&t16[anchor.start..anchor.end]);
                (prefix, suffix) = context_at(&t16, anchor);
            }
            let row = ThreadRow {
                id: tx.new_id(IdKind::CommentThread)?,
                root_id: root_of(conn, &task.id)?,
                task_id: task.id.clone(),
                field: p.field,
                code: None,
                spot: p.spot.clone(),
                quote,
                prefix,
                suffix,
                state: CommentThreadState::Open,
                label: p.label.clone(),
                created_at: tx.now().to_owned(),
                updated_at: tx.now().to_owned(),
            };
            let thread = open_thread(tx, row, &p.body)?;
            Ok(ThreadResult { thread })
        })
    }

    pub fn comment_reply(
        &mut self,
        ctx: &Ctx,
        p: &ReplyParams,
    ) -> Result<CommandOutput<ReplyResult>> {
        self.command("comment.reply", ctx, p, |tx| {
            let row = load_thread(tx.conn, &p.thread_id)?;
            let comment = insert_comment(tx, &row.id, &p.body)?;
            let now = tx.now().to_owned();
            execute(
                tx.conn,
                "UPDATE comment_threads SET updated_at = ?1 WHERE id = ?2",
                &[&now, &row.id],
            )?;
            tx.emit(
                "comment.replied",
                "task",
                &row.task_id,
                object(json!({ "threadId": row.id, "comment": comment })),
            )?;
            let thread = thread_of(
                tx.conn,
                ThreadRow {
                    updated_at: now,
                    ..row
                },
            )?;
            Ok(ReplyResult { comment, thread })
        })
    }

    pub fn comment_resolve(
        &mut self,
        ctx: &Ctx,
        p: &ThreadIdParams,
    ) -> Result<CommandOutput<ThreadResult>> {
        self.command("comment.resolve", ctx, p, |tx| {
            set_state(tx, &p.thread_id, CommentThreadState::Resolved)
        })
    }

    pub fn comment_reopen(
        &mut self,
        ctx: &Ctx,
        p: &ThreadIdParams,
    ) -> Result<CommandOutput<ThreadResult>> {
        self.command("comment.reopen", ctx, p, |tx| {
            set_state(tx, &p.thread_id, CommentThreadState::Open)
        })
    }

    pub fn comment_list(&self, p: &CommentListParams) -> Result<Vec<CommentThread>> {
        list(&self.conn, p)
    }

    /// One thread by id, whatever became of its task; None when there is no such thread.
    pub fn comment_get(&self, id: &str) -> Result<Option<CommentThread>> {
        find_thread_row(&self.conn, id)?
            .map(|r| thread_of(&self.conn, r))
            .transpose()
    }

    /// The task a thread is on (None for an unknown thread).
    pub fn comment_task_of_thread(&self, r: &str) -> Result<Option<String>> {
        task_of_thread(
            &self.conn,
            &resolve_id(&self.conn, IdKind::CommentThread, r)?,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locates_exact_and_by_context() {
        let text = "do A then A again";
        assert_eq!(
            locate(text, "A", "do ", ""),
            Some(CommentAnchor { start: 3, end: 4 })
        );
        assert_eq!(
            locate(text, "A", "then ", ""),
            Some(CommentAnchor { start: 10, end: 11 })
        );
        assert_eq!(locate(text, "B", "", ""), None);
    }

    #[test]
    fn locates_across_rewrapping() {
        let text = "one two\n   three";
        let a = locate(text, "two three", "", "").unwrap();
        assert_eq!((a.start, a.end), (4, 16));
    }

    #[test]
    fn counts_utf16_units() {
        // "😀" is two UTF-16 units in JS.
        let a = locate("😀 hi", "hi", "", "").unwrap();
        assert_eq!((a.start, a.end), (3, 5));
    }
}
