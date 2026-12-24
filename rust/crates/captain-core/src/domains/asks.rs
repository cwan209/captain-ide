//! Asks (§5.4): questions, permission requests and events that need someone's answer.

use std::collections::HashMap;

use captain_protocol::{AskReason, IdKind};
use rusqlite::{Connection, ToSql};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::domains::tasks::all_tasks;
use crate::error::{ErrorExt, OrInternal, conflict, not_found, validation};
use crate::model::{Ask, AskKind, AskState, AskTree, Task};
use crate::sql::{
    Obj, camel_row, diff, insert_row, object, parse, query, resolve_id, to_columns, to_obj,
    update_row,
};
use crate::tx::{Ctx, Tx};
use crate::{CommandOutput, Core, Result};

mod again;
mod versions;

pub(crate) use versions::follow_pick;

pub(crate) const COLUMNS: &[&str] = &[
    "id",
    "task_id",
    "run_id",
    "kind",
    "route_to",
    "author",
    "body",
    "answer",
    "decision_wiki_id",
    "state",
    "created_at",
    "answered_at",
    "request_id",
    "closed_by",
    "close_reason",
    "options",
    "reason",
    "goes_on_with",
];

const SELECT: &str = "SELECT id, task_id, run_id, kind, route_to, author, body, answer, decision_wiki_id, \
    state, created_at, answered_at, request_id, closed_by, close_reason, options, reason, \
    goes_on_with FROM asks";

/// Rows carry `request_id`, which is not on the wire: it is dropped when parsing.
fn select_asks(conn: &Connection, where_: &str, args: &[&dyn ToSql]) -> Result<Vec<Ask>> {
    query(conn, &format!("{SELECT} {where_}"), args, |r| {
        let mut o = camel_row(r)?;
        o.remove("requestId");
        parse_ask(o)
    })
}

/// `options` is stored as JSON text; NULL means none.
fn parse_ask(mut o: Obj) -> Result<Ask> {
    let options = match o.remove("options") {
        Some(Value::String(text)) => serde_json::from_str(&text).or_internal()?,
        _ => Value::Array(Vec::new()),
    };
    o.insert("options".into(), options);
    parse(o)
}

pub(crate) fn load_ask(conn: &Connection, id: &str) -> Result<Ask> {
    select_asks(conn, "WHERE id = ?1", &[&id])?
        .into_iter()
        .next()
        .ok_or_else(|| not_found(format!("no ask {id}")))
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateAskParams {
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<AskKind>,
    /// Routing (a worker's question goes to its leader first) is decided by the daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_to: Option<String>,
    /// Answers to offer as buttons (1.29.0); the protocol caps them at four.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// One of `options`, when the asker goes on with it meanwhile (1.71.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goes_on_with: Option<String>,
    /// Why the daemon raises it (1.50.0); not in the protocol's params, so agents cannot set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<AskReason>,
    /// Permission asks: the agent's request id, so the decision reaches the hook that waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskResult {
    pub ask: Ask,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerParams {
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Allow,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecideParams {
    pub id: String,
    pub decision: Decision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
}

/// How far an allow reaches (1.39.0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Once,
    /// This exact command again, for the rest of the task.
    Task,
}

/// The recorded answer of an allow with [`Scope::Task`].
pub const ALLOWED_FOR_TASK: &str = "allow: this exact command, for the rest of the task";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteParams {
    pub id: String,
    pub route_to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RerouteParams {
    pub from: String,
    pub to: String,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RerouteResult {
    pub rerouted: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DismissParams {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<AskState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskPage {
    pub items: Vec<Ask>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskTreesResult {
    pub trees: Vec<AskTree>,
    pub loose: Vec<Ask>,
}

/// An open permission ask with the agent request it stands for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionAsk {
    pub ask: Ask,
    pub request_id: Option<String>,
}

fn closed(tx: &Tx<'_>, a: &mut Ask, reason: Option<&str>) {
    a.answered_at = Some(tx.now().to_owned());
    a.closed_by = Some(tx.actor().to_owned());
    a.close_reason = reason.map(str::to_owned);
}

fn open_ask(conn: &Connection, r: &str) -> Result<Ask> {
    let ask = load_ask(conn, &resolve_id(conn, IdKind::Ask, r)?)?;
    if ask.state != AskState::Open {
        return Err(conflict(format!("ask {} is already {}", ask.id, ask.state))
            .data(json!({ "ask": ask })));
    }
    Ok(ask)
}

fn answer(tx: &mut Tx<'_>, p: &AnswerParams, record: bool) -> Result<AskResult> {
    let before = open_ask(tx.conn, &p.id)?;
    let mut after = Ask {
        answer: Some(p.text.clone()),
        state: AskState::Answered,
        ..before.clone()
    };
    if record
        && before.kind == AskKind::Question
        && tx.actor() == "user"
        && versions::is_about_task(tx.conn, &before)?
    {
        let page = crate::domains::wiki::record_decision(tx, &before, &p.text)?;
        after.decision_wiki_id = Some(page.id);
    }
    closed(tx, &mut after, None);
    write(tx, "ask.answered", &before, &after, None)?;
    Ok(AskResult { ask: after })
}

fn write(
    tx: &mut Tx<'_>,
    kind: &str,
    before: &Ask,
    after: &Ask,
    reason: Option<&str>,
) -> Result<()> {
    let Some((b, a)) = diff(&to_obj(before)?, &to_obj(after)?) else {
        return Ok(());
    };
    update_row(tx.conn, "asks", &before.id, &to_columns(&a, COLUMNS)?)?;
    let mut payload = object(json!({ "before": b, "after": a }));
    if let Some(r) = reason {
        payload.insert("reason".into(), json!(r));
    }
    tx.emit(kind, "ask", &before.id, payload)?;
    Ok(())
}

/// Every open ask routed to `from` goes to `to` (its leader ended).
pub(crate) fn reroute_open(tx: &mut Tx<'_>, from: &str, to: &str, reason: &str) -> Result<i64> {
    let open = select_asks(
        tx.conn,
        "WHERE state = 'open' AND route_to = ?1 ORDER BY id",
        &[&from],
    )?;
    for before in &open {
        let after = Ask {
            route_to: to.to_owned(),
            ..before.clone()
        };
        write(tx, "ask.routed", before, &after, Some(reason))?;
    }
    Ok(i64::try_from(open.len()).unwrap_or(i64::MAX))
}

/// Close every open ask on these tasks (archiving a subtree, §5.9), inside the caller's command.
/// Why the cards of an archived task are closed.
pub const TASK_ARCHIVED: &str = "task archived";

pub(crate) fn dismiss_open_asks(tx: &mut Tx<'_>, task_ids: &[String], reason: &str) -> Result<i64> {
    if task_ids.is_empty() {
        return Ok(0);
    }
    let ids = serde_json::to_string(task_ids).or_internal()?;
    let open = select_asks(
        tx.conn,
        "WHERE state = 'open' AND task_id IN (SELECT value FROM json_each(?1)) ORDER BY id",
        &[&ids],
    )?;
    for before in &open {
        let mut after = Ask {
            state: AskState::Dismissed,
            ..before.clone()
        };
        closed(tx, &mut after, Some(reason));
        write(tx, "ask.dismissed", before, &after, Some(reason))?;
    }
    Ok(i64::try_from(open.len()).unwrap_or(i64::MAX))
}

impl Core {
    pub fn ask_create(
        &mut self,
        ctx: &Ctx,
        p: &CreateAskParams,
    ) -> Result<CommandOutput<AskResult>> {
        self.command("ask.create", ctx, p, |tx| {
            let conn = tx.conn;
            let ask = Ask {
                id: tx.new_id(IdKind::Ask)?,
                task_id: p
                    .task_id
                    .as_deref()
                    .map(|r| resolve_id(conn, IdKind::Task, r))
                    .transpose()?,
                run_id: p
                    .run_id
                    .as_deref()
                    .map(|r| resolve_id(conn, IdKind::Run, r))
                    .transpose()?,
                kind: p.kind.unwrap_or(AskKind::Question),
                route_to: p.route_to.clone().unwrap_or_else(|| "user".into()),
                author: tx.actor().to_owned(),
                body: p.body.clone(),
                answer: None,
                decision_wiki_id: None,
                state: AskState::Open,
                created_at: tx.now().to_owned(),
                answered_at: None,
                closed_by: None,
                close_reason: None,
                options: p.options.iter().map(|o| o.trim().to_owned()).collect(),
                goes_on_with: p.goes_on_with.as_ref().map(|o| o.trim().to_owned()),
                reason: p.reason.map(|r| r.as_str().to_owned()),
            };
            if let Some(o) = &ask.goes_on_with
                && !ask.options.contains(o)
            {
                return Err(validation(format!("\"{o}\" is not one of the options"))
                    .hint("repeat the option you go on with, word for word"));
            }
            if let Some(ask) = again::said_already(tx, &ask, p.request_id.as_deref())? {
                return Ok(AskResult { ask });
            }
            let mut row = to_obj(&ask)?;
            if let Some(o) = row.remove("options") {
                row.insert("options".into(), json!(o.to_string()));
            }
            if let Some(r) = &p.request_id {
                row.insert("requestId".into(), json!(r));
            }
            insert_row(conn, "asks", &to_columns(&row, COLUMNS)?)?;
            let mut payload = object(json!({ "ask": ask }));
            if let Some(r) = &p.request_id {
                payload.insert("requestId".into(), json!(r));
            }
            tx.emit("ask.created", "ask", &ask.id, payload)?;
            Ok(AskResult { ask })
        })
    }

    pub fn ask_answer(&mut self, ctx: &Ctx, p: &AnswerParams) -> Result<CommandOutput<AskResult>> {
        self.command("ask.answer", ctx, p, |tx| answer(tx, p, false))
    }

    /// [`Core::ask_answer`], and when the person answers a question, its decision page in the same
    /// transaction (§5.4, §5.6); what a version of an eval was told waits for its pick. The TS core never wrote one; the parity goldens keep the plain form.
    pub fn ask_answer_recording(
        &mut self,
        ctx: &Ctx,
        p: &AnswerParams,
    ) -> Result<CommandOutput<AskResult>> {
        self.command("ask.answer", ctx, p, |tx| answer(tx, p, true))
    }

    /// The user's allow/deny on a permission ask (§8.2). The answer text is what the agent is told.
    pub fn ask_decide(&mut self, ctx: &Ctx, p: &DecideParams) -> Result<CommandOutput<AskResult>> {
        self.command("ask.decide", ctx, p, |tx| {
            let before = open_ask(tx.conn, &p.id)?;
            if before.kind != AskKind::Permission {
                return Err(validation(format!(
                    "ask {} is a {}, not a permission",
                    before.id, before.kind
                ))
                .hint("answer it with ask.answer"));
            }
            let text = match (p.decision, p.message.as_deref()) {
                (Decision::Allow, _) if p.scope == Some(Scope::Task) => ALLOWED_FOR_TASK.to_owned(),
                (Decision::Allow, _) => "allow".to_owned(),
                (Decision::Deny, None | Some("")) => "deny".to_owned(),
                (Decision::Deny, Some(m)) => format!("deny: {m}"),
            };
            let mut after = Ask {
                answer: Some(text),
                state: AskState::Answered,
                ..before.clone()
            };
            closed(tx, &mut after, None);
            write(tx, "ask.answered", &before, &after, None)?;
            Ok(AskResult { ask: after })
        })
    }

    /// What an agent thinks of a permission the person handed it: the card goes back to the person
    /// with the words under it, still open, because only the person can allow it (§5.4).
    pub fn ask_advise(&mut self, ctx: &Ctx, p: &AnswerParams) -> Result<CommandOutput<AskResult>> {
        self.command("ask.answer", ctx, p, |tx| {
            let before = open_ask(tx.conn, &p.id)?;
            let after = Ask {
                route_to: "user".into(),
                body: format!(
                    "{}\n\nAdvice from {}:\n{}",
                    before.body,
                    tx.actor(),
                    p.text.trim()
                ),
                ..before.clone()
            };
            write(tx, "ask.routed", &before, &after, Some("advice given"))?;
            Ok(AskResult { ask: after })
        })
    }

    /// Hand an open ask to someone else (a leader escalating to the user, §5.4).
    pub fn ask_route(&mut self, ctx: &Ctx, p: &RouteParams) -> Result<CommandOutput<AskResult>> {
        self.command("ask.route", ctx, p, |tx| {
            let before = open_ask(tx.conn, &p.id)?;
            let after = Ask {
                route_to: p.route_to.clone(),
                ..before.clone()
            };
            write(tx, "ask.routed", &before, &after, p.reason.as_deref())?;
            Ok(AskResult { ask: after })
        })
    }

    pub fn ask_reroute(
        &mut self,
        ctx: &Ctx,
        p: &RerouteParams,
    ) -> Result<CommandOutput<RerouteResult>> {
        self.command("ask.reroute", ctx, p, |tx| {
            Ok(RerouteResult {
                rerouted: reroute_open(tx, &p.from, &p.to, &p.reason)?,
            })
        })
    }

    pub fn ask_dismiss(
        &mut self,
        ctx: &Ctx,
        p: &DismissParams,
    ) -> Result<CommandOutput<AskResult>> {
        self.command("ask.dismiss", ctx, p, |tx| {
            let before = open_ask(tx.conn, &p.id)?;
            let mut after = Ask {
                state: AskState::Dismissed,
                ..before.clone()
            };
            closed(tx, &mut after, p.reason.as_deref());
            write(tx, "ask.dismissed", &before, &after, p.reason.as_deref())?;
            Ok(AskResult { ask: after })
        })
    }

    pub fn ask_get(&self, r: &str) -> Result<AskResult> {
        Ok(AskResult {
            ask: load_ask(&self.conn, &resolve_id(&self.conn, IdKind::Ask, r)?)?,
        })
    }

    /// Newest first; the cursor is the last id of the previous page.
    pub fn ask_list(&self, p: &AskListParams) -> Result<AskPage> {
        let limit = p.limit.unwrap_or(50);
        let mut rows = self.select_listed(p, Some(limit.saturating_add(1)))?;
        let n = usize::try_from(limit).unwrap_or(0).min(rows.len());
        let more = rows.len() > n;
        rows.truncate(n);
        let next_cursor = if more {
            rows.last().map(|a| a.id.clone())
        } else {
            None
        };
        Ok(AskPage {
            items: rows,
            next_cursor,
        })
    }

    /// Every ask that matches, newest first; `limit` does not count. For the daemon's own questions
    /// ("is there a card about this?"): a task's permission requests are asks too, and a page of
    /// the newest leaves out the one it looks for.
    pub fn ask_all(&self, p: &AskListParams) -> Result<Vec<Ask>> {
        self.select_listed(p, None)
    }

    fn select_listed(&self, p: &AskListParams, limit: Option<i64>) -> Result<Vec<Ask>> {
        let mut where_: Vec<String> = Vec::new();
        let mut args: Vec<String> = Vec::new();
        let mut add = |cond: &str, v: String| {
            args.push(v);
            where_.push(format!("{cond} ?{}", args.len()));
        };
        if let Some(s) = p.state {
            add("state =", s.as_str().to_owned());
        }
        if let Some(r) = &p.route_to {
            add("route_to =", r.clone());
        }
        if let Some(t) = &p.task_id {
            add("task_id =", resolve_id(&self.conn, IdKind::Task, t)?);
        }
        if let Some(c) = &p.cursor {
            if !crate::domains::runs::is_full_id(c, "a") {
                return Err(validation("bad cursor"));
            }
            add("id <", c.clone());
        }
        let sql = format!(
            "{}{} ORDER BY id DESC{}",
            if where_.is_empty() { "" } else { "WHERE " },
            where_.join(" AND "),
            limit.map_or_else(String::new, |n| format!(" LIMIT {n}"))
        );
        let params: Vec<&dyn ToSql> = args.iter().map(|a| a as &dyn ToSql).collect();
        select_asks(&self.conn, &sql, &params)
    }

    /// Open asks grouped by top-level tree (design §2): trees in the order the task list shows
    /// them, each tree's asks in depth-first tree order and oldest first on one task.
    pub fn ask_trees(&self, route_to: Option<&str>) -> Result<AskTreesResult> {
        let route_to = route_to.unwrap_or("user");
        let open = select_asks(
            &self.conn,
            "WHERE state = 'open' AND route_to = ?1 ORDER BY id",
            &[&route_to],
        )?;
        let tasks = all_tasks(&self.conn)?;
        let mut kids: HashMap<Option<&str>, Vec<&Task>> = HashMap::new();
        for t in &tasks {
            kids.entry(t.parent_id.as_deref()).or_default().push(t);
        }
        // Position of each task in a depth-first walk, and the root it hangs under.
        let mut pos: HashMap<&str, usize> = HashMap::new();
        let mut root_of: HashMap<&str, &Task> = HashMap::new();
        let mut stack: Vec<(&Task, &Task)> = kids
            .get(&None)
            .map(|tops| tops.iter().rev().map(|t| (*t, *t)).collect())
            .unwrap_or_default();
        while let Some((t, root)) = stack.pop() {
            let n = pos.len();
            pos.insert(t.id.as_str(), n);
            root_of.insert(t.id.as_str(), root);
            if let Some(cs) = kids.get(&Some(t.id.as_str())) {
                stack.extend(cs.iter().rev().map(|c| (*c, root)));
            }
        }
        let mut groups: Vec<(&Task, Vec<Ask>)> = Vec::new();
        let mut loose = Vec::new();
        for a in open {
            match a.task_id.as_deref().and_then(|t| root_of.get(t).copied()) {
                None => loose.push(a),
                Some(root) => match groups.iter_mut().find(|(r, _)| r.id == root.id) {
                    Some((_, list)) => list.push(a),
                    None => groups.push((root, vec![a])),
                },
            }
        }
        let at = |a: &Ask| {
            a.task_id
                .as_deref()
                .and_then(|t| pos.get(t).copied())
                .unwrap_or(0)
        };
        groups.sort_by_key(|(r, _)| pos.get(r.id.as_str()).copied().unwrap_or(0));
        let trees = groups
            .into_iter()
            .map(|(root, mut asks)| {
                // Stable: asks on one task keep their oldest-first order.
                asks.sort_by_key(|a| at(a));
                AskTree {
                    root_id: root.id.clone(),
                    title: root.title.clone(),
                    asks,
                }
            })
            .collect();
        Ok(AskTreesResult { trees, loose })
    }

    /// The open permission ask standing for one agent request, if any (the hook waits on it).
    pub fn ask_open_permission(&self, run_id: &str, request_id: &str) -> Result<Option<Ask>> {
        Ok(select_asks(
            &self.conn,
            "WHERE run_id = ?1 AND request_id = ?2 AND kind = 'permission' AND state = 'open' ORDER BY id DESC LIMIT 1",
            &[&run_id, &request_id],
        )?
        .into_iter()
        .next())
    }

    /// Open permission asks of a run, oldest first, with the request each stands for.
    pub fn ask_open_permissions_of_run(&self, run_id: &str) -> Result<Vec<PermissionAsk>> {
        query(
            &self.conn,
            &format!(
                "{SELECT} WHERE run_id = ?1 AND kind = 'permission' AND state = 'open' ORDER BY id"
            ),
            &[&run_id],
            |r| {
                let mut o = camel_row(r)?;
                let request_id = o
                    .remove("requestId")
                    .and_then(|v| v.as_str().map(str::to_owned));
                Ok(PermissionAsk {
                    ask: parse_ask(o)?,
                    request_id,
                })
            },
        )
    }

    /// Every open ask about a run (its own, or about it, like a message it could not be given).
    pub fn ask_open_of_run(&self, run_id: &str) -> Result<Vec<Ask>> {
        select_asks(
            &self.conn,
            "WHERE run_id = ?1 AND state = 'open' ORDER BY id",
            &[&run_id],
        )
    }

    /// Open `stuck` asks about a run: moot once the run has ended.
    pub fn ask_open_stuck_of_run(&self, run_id: &str) -> Result<Vec<Ask>> {
        select_asks(
            &self.conn,
            "WHERE run_id = ?1 AND kind = 'stuck' AND state = 'open' ORDER BY id",
            &[&run_id],
        )
    }
}
