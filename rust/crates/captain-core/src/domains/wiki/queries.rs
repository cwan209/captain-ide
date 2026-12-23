//! Reading the wiki: list, one page with its links both ways, and search.

use std::ops::Range;

use captain_protocol::IdKind;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::{Link, WikiPage, find_page, select_pages};
use crate::Core;
use crate::Result;
use crate::domains::tasks::find_task;
use crate::error::{OrInternal, not_found};
use crate::sql::{is_id_ref, query, resolve_id, scalar, select};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WikiListParams {
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
}

/// One link seen from a page (wire `LinkView`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkView {
    pub direction: String,
    pub role: String,
    pub kind: String,
    pub id: String,
    pub title: Option<String>,
    pub state: Option<String>,
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiShow {
    pub page: WikiPage,
    pub links: Vec<LinkView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHit {
    pub page: WikiPage,
    pub snippet: String,
}

/// A page by id, unique short id, or slug.
pub(crate) fn resolve_page(conn: &Connection, r: &str) -> Result<WikiPage> {
    let id = if r.starts_with("w_") && is_id_ref(r) {
        resolve_id(conn, IdKind::Wiki, r)?
    } else {
        let v = scalar(conn, "SELECT id FROM wiki_pages WHERE slug = ?1", &[&r])?;
        v.as_str()
            .map(str::to_owned)
            .ok_or_else(|| not_found(format!("no wiki page {r}")))?
    };
    find_page(conn, &id)?.ok_or_else(|| not_found(format!("no wiki page {r}")))
}

/// A list leaves the body out (the wire summary has none).
fn summary(mut p: WikiPage) -> WikiPage {
    p.body.clear();
    p
}

/// What a page's link points at, as it is now.
fn view(conn: &Connection, l: Link, page_id: &str) -> Result<LinkView> {
    let out = l.src_kind == "wiki" && l.src_id == page_id;
    let (kind, id) = if out {
        (l.dst_kind, l.dst_id)
    } else {
        (l.src_kind, l.src_id)
    };
    let (title, state, deleted) = match kind.as_str() {
        "task" => match find_task(conn, &id)? {
            Some(t) => (Some(t.title), Some(t.intent.as_str().to_owned()), false),
            None => (l.task_title, None, true),
        },
        "wiki" => match find_page(conn, &id)? {
            Some(p) => (Some(p.title), Some(p.state), false),
            None => (None, None, true),
        },
        _ => {
            let row: Vec<(Option<String>, String)> = query(
                conn,
                "SELECT title, state FROM artifacts WHERE id = ?1",
                &[&id],
                |r| Ok((r.get(0).or_internal()?, r.get(1).or_internal()?)),
            )?;
            match row.into_iter().next() {
                Some((t, s)) => (t, Some(s), false),
                None => (None, None, true),
            }
        }
    };
    Ok(LinkView {
        direction: if out { "out" } else { "in" }.to_owned(),
        role: l.role,
        kind,
        id,
        title,
        state,
        deleted,
    })
}

/// Search terms for FTS5: each a quoted phrase, so user text is never query syntax.
fn fts_query(terms: &[&str]) -> String {
    terms
        .iter()
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Where `term` first stands in `body`, whatever the case, as bytes.
fn place(body: &str, term: &str) -> Option<Range<usize>> {
    let same = |a: char, b: char| a == b || a.to_lowercase().eq(b.to_lowercase());
    body.char_indices().find_map(|(at, _)| {
        let rest = &body[at..];
        let mut end = 0;
        let mut chars = rest.chars();
        for want in term.chars() {
            let c = chars.next().filter(|c| same(*c, want))?;
            end += c.len_utf8();
        }
        Some(at..at + end)
    })
}

/// The text around `hit`, with `[` `]` around the hit itself when `marked`. Not FTS5's
/// `snippet()`: it compares every match in a page with every other, and "error" in a few long logs
/// held the whole daemon for seconds (exploratory LD55, 12/23).
fn excerpt(page: &WikiPage, hit: Option<Range<usize>>, marked: bool) -> String {
    let body = &page.body;
    let Some(hit) = hit else {
        return body.chars().take(80).collect();
    };
    let start = body[..hit.start]
        .char_indices()
        .rev()
        .nth(30)
        .map_or(0, |(i, _)| i);
    let cut = |from: &str, n: usize| from.chars().take(n).collect::<String>();
    let before = &body[start..hit.start];
    let dots = if start > 0 { "…" } else { "" };
    if !marked {
        return format!("{dots}{}", cut(&body[start..], 90));
    }
    let left = 90usize.saturating_sub(body[start..hit.end].chars().count());
    let (found, after) = (&body[hit.clone()], &body[hit.end..]);
    format!("{dots}{before}[{found}]{}", cut(after, left))
}

impl Core {
    pub fn wiki_list(&self, p: &WikiListParams) -> Result<Vec<WikiPage>> {
        // A deleted task's full id still finds the pages linked to it.
        let task = p
            .task_id
            .as_ref()
            .map(|r| resolve_id(&self.conn, IdKind::Task, r).unwrap_or(r.clone()));
        let pages = select_pages(
            &self.conn,
            "WHERE (?1 IS NULL OR kind = ?1) AND (?2 IS NULL OR state = ?2)
               AND (?3 IS NULL OR EXISTS (SELECT 1 FROM json_each(labels) WHERE value = ?3))
               AND (?4 IS NULL OR id IN (
                 SELECT src_id FROM links WHERE src_kind = 'wiki' AND dst_kind = 'task' AND dst_id = ?4
                 UNION SELECT dst_id FROM links WHERE dst_kind = 'wiki' AND src_kind = 'task' AND src_id = ?4))
             ORDER BY updated_at DESC, id DESC",
            &[&p.kind, &p.state, &p.label, &task],
        )?;
        Ok(pages.into_iter().map(summary).collect())
    }

    pub fn wiki_show(&self, r: &str) -> Result<WikiShow> {
        let page = resolve_page(&self.conn, r)?;
        let links: Vec<Link> = select(
            &self.conn,
            "SELECT * FROM links WHERE (src_kind = 'wiki' AND src_id = ?1)
               OR (dst_kind = 'wiki' AND dst_id = ?1) ORDER BY created_at, role",
            &[&page.id],
        )?;
        let links = links
            .into_iter()
            .map(|l| view(&self.conn, l, &page.id))
            .collect::<Result<_>>()?;
        Ok(WikiShow { page, links })
    }

    /// Superseded pages are found too (§5.6); the caller greys them. Trigram FTS finds substrings
    /// of three characters or more in any script; a shorter term (two-character Chinese words are
    /// common) falls back to a plain scan, which a personal wiki can afford.
    pub fn wiki_search(&self, text: &str, limit: Option<i64>) -> Result<Vec<SearchHit>> {
        let limit = limit.unwrap_or(20).clamp(1, 50);
        let terms: Vec<&str> = text.split_whitespace().collect();
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let max = usize::try_from(limit).unwrap_or(20);
        let mut hits = if terms.iter().all(|t| t.chars().count() >= 3) {
            let found: Vec<String> = query(
                &self.conn,
                "SELECT page_id FROM wiki_fts WHERE wiki_fts MATCH ?1 ORDER BY rank LIMIT ?2",
                &[&fts_query(&terms), &limit],
                |r| r.get(0).or_internal(),
            )?;
            let mut hits = Vec::new();
            for id in found {
                if let Some(p) = find_page(&self.conn, &id)? {
                    let hit = terms.iter().find_map(|t| place(&p.body, t));
                    hits.push(SearchHit {
                        snippet: excerpt(&p, hit, true),
                        page: summary(p),
                    });
                }
            }
            hits
        } else {
            let pages = select_pages(&self.conn, "ORDER BY updated_at DESC, id DESC", &[])?;
            pages
                .into_iter()
                .filter(|p| terms.iter().all(|t| contains(p, t)))
                .take(max)
                .map(|p| SearchHit {
                    snippet: excerpt(&p, place(&p.body, terms[0]), false),
                    page: summary(p),
                })
                .collect()
        };
        if hits.len() < max
            && terms
                .iter()
                .any(|t| cjk_runs(t).iter().any(|r| r.len() > 1))
        {
            let more = self.cjk_fallback(&terms, &hits)?;
            hits.extend(more.into_iter().take(max - hits.len()));
        }
        Ok(hits)
    }

    /// Chinese has no spaces between words, so a query misses a page that puts a particle between
    /// its words. Without a segmenter, a page qualifies when it has every CJK character of the
    /// query, ranked by how many of the query's adjacent pairs it keeps.
    fn cjk_fallback(&self, terms: &[&str], seen: &[SearchHit]) -> Result<Vec<SearchHit>> {
        let pages = select_pages(&self.conn, "ORDER BY updated_at DESC, id DESC", &[])?;
        let bigrams: Vec<String> = terms
            .iter()
            .flat_map(|t| cjk_runs(t))
            .flat_map(|r| {
                r.windows(2)
                    .map(|w| w.iter().collect::<String>())
                    .collect::<Vec<_>>()
            })
            .collect();
        let mut found: Vec<(usize, WikiPage)> = pages
            .into_iter()
            .filter(|p| !seen.iter().any(|h| h.page.id == p.id))
            .filter(|p| terms.iter().all(|t| loosely_contains(p, t)))
            .map(|p| (bigrams.iter().filter(|b| contains(&p, b)).count(), p))
            .collect();
        // Stable: equal scores keep the newest-first order.
        found.sort_by_key(|f| std::cmp::Reverse(f.0));
        Ok(found
            .into_iter()
            .map(|(_, p)| {
                let first = terms
                    .iter()
                    .flat_map(|t| cjk_runs(t))
                    .flatten()
                    .map(String::from)
                    .find(|c| p.body.contains(c.as_str()));
                let first = first.as_deref().unwrap_or(terms[0]);
                SearchHit {
                    snippet: excerpt(&p, place(&p.body, first), false),
                    page: summary(p),
                }
            })
            .collect())
    }
}

fn contains(p: &WikiPage, t: &str) -> bool {
    let t = t.to_lowercase();
    p.title.to_lowercase().contains(&t) || p.body.to_lowercase().contains(&t)
}

fn is_cjk(c: char) -> bool {
    matches!(c,
        '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}'
        | '\u{AC00}'..='\u{D7AF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{2FFFF}')
}

/// The runs of consecutive CJK characters in a term.
fn cjk_runs(t: &str) -> Vec<Vec<char>> {
    let mut runs: Vec<Vec<char>> = Vec::new();
    let mut prev = false;
    for c in t.chars() {
        let cjk = is_cjk(c);
        if cjk {
            match runs.last_mut() {
                Some(run) if prev => run.push(c),
                _ => runs.push(vec![c]),
            }
        }
        prev = cjk;
    }
    runs
}

/// A term's non-CJK parts as substrings, its CJK characters each anywhere.
fn loosely_contains(p: &WikiPage, t: &str) -> bool {
    t.split(is_cjk).all(|s| s.is_empty() || contains(p, s))
        && t.chars()
            .filter(|c| is_cjk(*c))
            .all(|c| contains(p, &c.to_string()))
}
