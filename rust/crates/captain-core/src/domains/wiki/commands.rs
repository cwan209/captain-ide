//! Writing pages and links. Two rules the permission table can't express (§22.7): only the person
//! writes `decision` pages, and an agent never changes or replaces a page the person wrote, so one
//! injected run can't rewrite what later briefs are built from.

use captain_protocol::IdKind;
use serde::{Deserialize, Serialize};

use super::queries::resolve_page;
use super::{
    Link, LinkResult, PageResult, WikiPage, emit_link, emit_page, find_page, put_link, put_page,
};
use crate::domains::tasks::load_task;
use crate::error::{ErrorExt, conflict, forbidden, validation};
use crate::model::Ask;
use crate::sql::{execute, resolve_id, scalar};
use crate::tx::{Ctx, Tx};
use crate::{CommandOutput, Core, Result};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WikiCreateParams {
    pub title: String,
    pub kind: String,
    pub body: String,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub labels: Option<Vec<String>>,
    #[serde(default)]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WikiEditParams {
    pub id: String,
    pub expect_version: i64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub labels: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WikiSupersedeParams {
    pub id: String,
    pub by: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WikiLinkParams {
    pub id: String,
    pub task_id: String,
    #[serde(default)]
    pub role: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removed {
    pub removed: i64,
}

const USER: &str = "user";

fn decision_is_users(actor: &str, kind: &str) -> Result<()> {
    if kind == "decision" && actor != USER {
        return Err(forbidden("only the person writes decision pages")
            .hint("ask them (capi ask create); their answer is recorded as a decision"));
    }
    Ok(())
}

fn not_the_users(actor: &str, page: &WikiPage, verb: &str) -> Result<()> {
    if actor != USER && page.author == USER {
        return Err(forbidden(format!(
            "{} was written by the person; agents may not {verb} it",
            page.slug
        ))
        .hint("write a new page and link it, or ask the person"));
    }
    Ok(())
}

/// Readable and stable: letters and digits of any script, the rest folded into dashes.
pub(crate) fn slugify(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.chars().count() >= 60 {
            break;
        }
    }
    let s = out.trim_end_matches('-').to_owned();
    if s.is_empty() { "page".to_owned() } else { s }
}

fn check_slug(slug: &str) -> Result<()> {
    if slug.starts_with("w_") || !slug.chars().all(|c| c.is_alphanumeric() || c == '-') {
        return Err(validation(format!(
            "slug \"{slug}\" must be letters, digits and dashes, not starting with w_"
        )));
    }
    Ok(())
}

fn slug_taken(tx: &Tx<'_>, slug: &str) -> Result<bool> {
    Ok(!scalar(
        tx.conn,
        "SELECT 1 FROM wiki_pages WHERE slug = ?1",
        &[&slug],
    )?
    .is_null())
}

fn free_slug(tx: &Tx<'_>, base: &str) -> Result<String> {
    let mut slug = base.to_owned();
    let mut n = 2;
    while slug_taken(tx, &slug)? {
        slug = format!("{base}-{n}");
        n += 1;
    }
    Ok(slug)
}

/// The link between a page and a task: `source` points page → task (made from it), `uses` task →
/// page (relies on it), so a page's outgoing links are what it came from.
pub(crate) fn task_link(page_id: &str, task_id: &str, title: &str, role: &str, now: &str) -> Link {
    let (src, dst) = if role == "source" {
        (("wiki", page_id), ("task", task_id))
    } else {
        (("task", task_id), ("wiki", page_id))
    };
    Link {
        src_kind: src.0.to_owned(),
        src_id: src.1.to_owned(),
        dst_kind: dst.0.to_owned(),
        dst_id: dst.1.to_owned(),
        role: role.to_owned(),
        task_title: Some(title.to_owned()),
        created_at: now.to_owned(),
    }
}

impl Core {
    pub fn wiki_create(
        &mut self,
        ctx: &Ctx,
        p: &WikiCreateParams,
    ) -> Result<CommandOutput<PageResult>> {
        self.command("wiki.create", ctx, p, |tx| create(tx, p))
    }

    pub fn wiki_edit(
        &mut self,
        ctx: &Ctx,
        p: &WikiEditParams,
    ) -> Result<CommandOutput<PageResult>> {
        self.command("wiki.edit", ctx, p, |tx| {
            let mut page = resolve_page(tx.conn, &p.id)?;
            not_the_users(tx.actor(), &page, "edit")?;
            if page.version != p.expect_version {
                return Err(conflict(format!(
                    "{} is at version {}, not {}",
                    page.slug, page.version, p.expect_version
                ))
                .hint("read it again (capi wiki show) and redo the edit")
                .data(serde_json::json!({ "version": page.version })));
            }
            if let Some(k) = &p.kind {
                decision_is_users(tx.actor(), k)?;
                page.kind.clone_from(k);
            }
            if let Some(t) = &p.title {
                page.title.clone_from(t);
            }
            if let Some(b) = &p.body {
                page.body.clone_from(b);
            }
            if let Some(l) = &p.labels {
                page.labels.clone_from(l);
            }
            page.version += 1;
            page.updated_at = tx.now().to_owned();
            put_page(tx.conn, &page)?;
            emit_page(tx, "wiki.edited", &page, None)?;
            Ok(PageResult { page })
        })
    }

    pub fn wiki_supersede(
        &mut self,
        ctx: &Ctx,
        p: &WikiSupersedeParams,
    ) -> Result<CommandOutput<PageResult>> {
        self.command("wiki.supersede", ctx, p, |tx| {
            let mut page = resolve_page(tx.conn, &p.id)?;
            let by = resolve_page(tx.conn, &p.by)?;
            if page.id == by.id {
                return Err(validation("a page can't supersede itself"));
            }
            not_the_users(tx.actor(), &page, "supersede")?;
            "superseded".clone_into(&mut page.state);
            page.superseded_by = Some(by.id.clone());
            page.superseded_reason = Some(p.reason.clone());
            page.version += 1;
            tx.now().clone_into(&mut page.updated_at);
            put_page(tx.conn, &page)?;
            let link = Link {
                src_kind: "wiki".into(),
                src_id: by.id,
                dst_kind: "wiki".into(),
                dst_id: page.id.clone(),
                role: "supersedes".into(),
                task_title: None,
                created_at: tx.now().to_owned(),
            };
            put_link(tx.conn, &link)?;
            emit_page(tx, "wiki.superseded", &page, Some(&link))?;
            Ok(PageResult { page })
        })
    }

    pub fn wiki_link(
        &mut self,
        ctx: &Ctx,
        p: &WikiLinkParams,
    ) -> Result<CommandOutput<LinkResult>> {
        self.command("wiki.link", ctx, p, |tx| {
            let page = resolve_page(tx.conn, &p.id)?;
            let task = load_task(tx.conn, &resolve_id(tx.conn, IdKind::Task, &p.task_id)?)?;
            let role = p.role.as_deref().unwrap_or("uses");
            if role == "supersedes" {
                return Err(validation("a task can't supersede a page")
                    .hint("use capi wiki supersede between pages"));
            }
            let link = task_link(&page.id, &task.id, &task.title, role, tx.now());
            if put_link(tx.conn, &link)? {
                emit_link(tx, "wiki.linked", &page.id, &link)?;
            }
            Ok(LinkResult { link })
        })
    }

    pub fn wiki_unlink(&mut self, ctx: &Ctx, p: &WikiLinkParams) -> Result<CommandOutput<Removed>> {
        self.command("wiki.unlink", ctx, p, |tx| {
            let page = resolve_page(tx.conn, &p.id)?;
            // The task may be gone already: a full id still names it.
            let task_id =
                resolve_id(tx.conn, IdKind::Task, &p.task_id).unwrap_or(p.task_id.clone());
            let roles: Vec<&str> = p
                .role
                .as_deref()
                .map_or(vec!["source", "uses"], |r| vec![r]);
            let mut removed = 0;
            for role in roles {
                let link = task_link(&page.id, &task_id, "", role, tx.now());
                let n = execute(
                    tx.conn,
                    "DELETE FROM links WHERE src_kind = ?1 AND src_id = ?2 AND dst_kind = ?3
                       AND dst_id = ?4 AND role = ?5",
                    &[
                        &link.src_kind,
                        &link.src_id,
                        &link.dst_kind,
                        &link.dst_id,
                        &link.role,
                    ],
                )?;
                if n > 0 {
                    emit_link(tx, "wiki.unlinked", &page.id, &link)?;
                    removed += 1;
                }
            }
            Ok(Removed { removed })
        })
    }
}

/// A `decision` page from the person's answer to a question, linked to the question's task.
pub(crate) fn record_decision(tx: &mut Tx<'_>, ask: &Ask, answer: &str) -> Result<WikiPage> {
    let question = as_asked(&ask.body);
    let first = question
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("Decision");
    // Lists show titles alone: a question without its answer says nothing was decided (Mac mini
    // 12/22).
    let cut = |s: &str, max: usize| {
        let s = s.trim();
        let mut out: String = s.chars().take(max).collect();
        if s.chars().count() > max {
            out.push('…');
        }
        out
    };
    let said = answer.lines().find(|l| !l.trim().is_empty());
    let title = match said {
        Some(a) => format!("{} · {}", cut(first, 80), cut(a, 40)),
        None => cut(first, 80),
    };
    // The task may be gone by now (an ask outlives a deleted task only as history, but be safe).
    let task_id = ask.task_id.clone().filter(|t| {
        crate::domains::tasks::find_task(tx.conn, t)
            .ok()
            .flatten()
            .is_some()
    });
    // People read this page: no run or ask ids, in the product's language.
    let body = format!(
        "**问题**\n\n{}\n\n**回答**（{}）\n\n{}\n",
        with_line_breaks(question.trim()),
        ask.answered_at.as_deref().unwrap_or(tx.now()),
        with_line_breaks(answer)
    );
    let p = WikiCreateParams {
        title,
        kind: "decision".to_owned(),
        body,
        slug: None,
        labels: Some(vec!["from-ask".to_owned()]),
        task_id,
    };
    // The person's words, also when an agent's pick of a version makes them the task's.
    create_as(tx, &p, USER).map(|r| r.page)
}

/// The card showed the text line by line; as Markdown, a single line break would join two lines.
fn with_line_breaks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        out.push_str(line.trim_end());
        let Some(next) = lines.peek() else { break };
        if !line.trim().is_empty() && !next.trim().is_empty() {
            out.push_str("  ");
        }
        out.push('\n');
    }
    out
}

/// The question without what the daemon puts before it: `[trial tr_…]` where a version of an eval
/// asks, and a line that names the task where a leader ended its turn with a question
/// (`scheduler/leader_questions.rs`). As the page's title that line hid what was decided.
pub(crate) fn as_asked(body: &str) -> &str {
    let body = body
        .strip_prefix("[trial ")
        .and_then(|b| b.split_once("] "))
        .map_or(body, |(_, rest)| rest);
    body.split_once('\n')
        .filter(|(l, _)| l.starts_with("The leader of ") && l.ends_with(" is waiting on you:"))
        .map_or(body, |(_, rest)| rest)
}

/// The decision's version of an eval is no longer the picked one: the page stays, out of briefs.
pub(crate) fn withdraw_decision(tx: &mut Tx<'_>, id: &str) -> Result<()> {
    set_standing(tx, id, "current", "superseded", Some(NOT_PICKED))
}

/// Its version was picked again. A page the person superseded themselves stays superseded.
pub(crate) fn restore_decision(tx: &mut Tx<'_>, id: &str) -> Result<()> {
    set_standing(tx, id, "superseded", "current", None)
}

/// Read by people on the page.
const NOT_PICKED: &str = "评测里最后选定的不是这个版本";

fn set_standing(
    tx: &mut Tx<'_>,
    id: &str,
    from: &str,
    to: &str,
    reason: Option<&str>,
) -> Result<()> {
    let Some(mut page) = find_page(tx.conn, id)? else {
        return Ok(());
    };
    if page.state != from || (to == "current" && page.superseded_by.is_some()) {
        return Ok(());
    }
    to.clone_into(&mut page.state);
    page.superseded_reason = reason.map(str::to_owned);
    page.version += 1;
    tx.now().clone_into(&mut page.updated_at);
    put_page(tx.conn, &page)?;
    emit_page(tx, "wiki.edited", &page, None)
}

fn create(tx: &mut Tx<'_>, p: &WikiCreateParams) -> Result<PageResult> {
    decision_is_users(tx.actor(), &p.kind)?;
    let author = tx.actor().to_owned();
    create_as(tx, p, &author)
}

fn create_as(tx: &mut Tx<'_>, p: &WikiCreateParams, author: &str) -> Result<PageResult> {
    let task = match &p.task_id {
        Some(r) => Some(load_task(tx.conn, &resolve_id(tx.conn, IdKind::Task, r)?)?),
        None => None,
    };
    let slug = match &p.slug {
        Some(s) => {
            check_slug(s)?;
            if slug_taken(tx, s)? {
                return Err(conflict(format!("slug \"{s}\" is taken")).hint("pick another --slug"));
            }
            s.clone()
        }
        None => free_slug(tx, &slugify(&p.title))?,
    };
    let page = WikiPage {
        id: tx.new_id(IdKind::Wiki)?,
        slug,
        title: p.title.clone(),
        kind: p.kind.clone(),
        author: author.to_owned(),
        labels: p.labels.clone().unwrap_or_default(),
        body: p.body.clone(),
        state: "current".to_owned(),
        superseded_by: None,
        superseded_reason: None,
        version: 1,
        created_at: tx.now().to_owned(),
        updated_at: tx.now().to_owned(),
    };
    put_page(tx.conn, &page)?;
    emit_page(tx, "wiki.created", &page, None)?;
    if let Some(t) = task {
        let link = task_link(&page.id, &t.id, &t.title, "source", tx.now());
        put_link(tx.conn, &link)?;
        emit_link(tx, "wiki.linked", &page.id, &link)?;
        super::artifacts::add(tx, &t.id, "wiki", &page.id, Some(&page.title), "final")?;
    }
    Ok(PageResult { page })
}
