//! `browser.check`: one call for what agents did in a dozen (open, resize, sleep, picture, console,
//! a script for the width, once per size), and each wrote its own helpers for it.

use std::sync::Arc;

use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::params::CheckParams;
use super::session::{ConsoleEntry, Session, View};
use super::{Browser, err, guards, is_agent};
use crate::domain::Call;
use crate::domains::plans::mockup;

/// A phone and a desktop window.
const SIZES: [&str; 2] = ["390x844", "1280x900"];
const MAX_ERRORS: usize = 30;

enum Source {
    Url(String),
    Mockup {
        html: String,
        at: String,
    },
    /// The tab as it is: signed in, a dialog open.
    Tab,
}

fn size(s: &str) -> Result<(u32, u32), CaptainError> {
    let side = |n: &str| {
        n.parse::<u32>()
            .ok()
            .filter(|n| (200..=4000).contains(n))
            .ok_or_else(|| {
                let m = format!("{s}: a size is <width>x<height>, each from 200 to 4000");
                err(ErrorCode::Validation, m)
            })
    };
    let (w, h) = s.split_once('x').unwrap_or((s, ""));
    Ok((side(w)?, side(h)?))
}

/// Each error once, in order. No one put a favicon there yet: not the page's fault.
fn errors(entries: &[ConsoleEntry]) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for e in entries {
        let is = matches!(e.level.as_str(), "error" | "assert");
        if is && !e.text.contains("/favicon.ico") && !out.contains(&e.text.as_str()) {
            out.push(&e.text);
        }
    }
    out.truncate(MAX_ERRORS);
    out
}

impl Browser {
    async fn source(
        &self,
        p: &CheckParams,
        call: &Call,
    ) -> Result<(Source, Arc<Session>, String), CaptainError> {
        if let Some(task) = &p.mockup {
            let root = self.tree_of_call(call, Some(task))?;
            let file = mockup::kept(&self.store, &self.opts.home, task, p.hash.clone())?;
            let html = std::fs::read_to_string(&file)
                .map_err(|e| err(ErrorCode::Internal, format!("reading the mockup: {e}")))?;
            let at = p.page.trim_start_matches('#').to_owned();
            let (s, tab) = self.new_tab(call, &root, "about:blank", false).await?;
            return Ok((Source::Mockup { html, at }, s, tab.id));
        }
        if p.page.starts_with("b_") && !p.page.contains(['.', '/', ':']) {
            let s = self.tab_session(call, &p.page).await?;
            self.agent_may_act(call, &s, &p.page).await?;
            return Ok((Source::Tab, s, p.page.clone()));
        }
        let url = guards::address(&p.page);
        let root = self.tree_of_call(call, p.task_id.as_deref())?;
        let (s, tab) = self.new_tab(call, &root, &url, false).await?;
        Ok((Source::Url(url), s, tab.id))
    }

    pub(super) async fn check(&self, p: CheckParams, call: &Call) -> Result<Value, CaptainError> {
        let sizes: Vec<(u32, u32)> = match &p.sizes {
            Some(s) => s.iter().map(|s| size(s)).collect::<Result<_, _>>()?,
            None => SIZES.iter().map(|s| size(s)).collect::<Result<_, _>>()?,
        };
        let (from, s, tab) = self.source(&p, call).await?;
        let looked = self.look(call, &s, &tab, &from, &sizes).await;
        if matches!(from, Source::Tab) {
            let _ = s.follow_requests(&tab, false).await;
            let _ = s.unsize(&tab).await;
        } else {
            let _ = s.close_tab(&tab).await;
        }
        looked
    }

    async fn look(
        &self,
        call: &Call,
        s: &Session,
        tab: &str,
        from: &Source,
        sizes: &[(u32, u32)],
    ) -> Result<Value, CaptainError> {
        s.follow_requests(tab, true).await?;
        let mut views = Vec::new();
        let mut cut = Vec::new();
        for (width, height) in sizes {
            s.resize(tab, *width, *height).await?;
            // Loaded again at each size: many pages choose what they show while they load.
            match from {
                Source::Url(url) if views.is_empty() => {
                    s.navigate(tab, url).await?;
                }
                Source::Url(_) => {
                    s.forget_requests(tab);
                    s.reload(tab).await?;
                }
                Source::Mockup { html, at } => s.show_html(tab, html, at).await?,
                Source::Tab => {}
            }
            let View {
                measured: m,
                settled,
                pictures,
            } = s.view(tab, (*width, *height)).await?;
            let mut paths = Vec::new();
            for (i, png) in pictures.iter().enumerate() {
                let name = format!("{tab}-{width}x{height}-{}", i + 1);
                let path = self.shot_path(call, &name, None)?;
                Self::write_png(&path, png)?;
                paths.push(path.display().to_string());
            }
            let top = paths.first().cloned();
            views.push(json!({
                "width": width, "height": height, "pictures": paths,
                "pageHeight": m.page_height, "sideways": m.sideways,
                "brokenImages": m.broken_images, "settled": settled,
            }));
            if let (false, Some(v)) = (m.sideways_inside.is_empty(), views.last_mut()) {
                v["sidewaysInside"] = json!(m.sideways_inside);
                // Kept with the event: a verdict has to account for it (`verify/service/cut_off.rs`).
                cut.extend(m.sideways_inside.iter().map(
                    |i| json!({ "element": i.element, "px": i.px, "columns": i.columns, "width": width, "picture": top }),
                ));
            }
        }
        let (console, _) = s
            .console(tab, (!matches!(from, Source::Tab)).then_some(0))
            .unwrap_or_default();
        let at = s.where_is(tab).await?;
        let source = format!("console of {}", at.0);
        let widths: Vec<u32> = sizes.iter().map(|(w, _)| *w).collect();
        let kept = json!({ "widths": widths, "cutOff": cut });
        let mut out = self.acted_with(call, s, tab, "check", at, kept);
        out["views"] = json!(views);
        let wrong = errors(&console);
        if !wrong.is_empty() {
            let text = wrong.join("\n");
            let fenced = crate::domains::subscriptions::service::fence(&source, &text, 8000);
            out["errors"] = json!(fenced);
        }
        if is_agent(call) {
            s.mark_agent_action();
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_width_and_height() {
        assert_eq!(size("390x844").unwrap(), (390, 844));
        assert!(size("100x844").is_err());
        assert!(size("390").is_err());
    }

    #[test]
    fn each_error_is_told_once() {
        let e = |level: &str, text: &str| ConsoleEntry {
            seq: 1,
            level: level.into(),
            text: text.into(),
            at: String::new(),
        };
        let all = [
            e("error", "boom"),
            e("log", "hi"),
            e("error", "404 (http://localhost/favicon.ico)"),
            e("error", "boom"),
        ];
        assert_eq!(errors(&all), ["boom"]);
    }
}
