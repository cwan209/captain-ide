//! What a page does cannot pass a check that opened none. Twice a verifier passed "walk through the
//! site in a browser", once with `curl` and once from the workers' own screenshots, each of its own
//! part (real Claude, 12/25). Telling it was not enough, so its verdict is held to it.

use captain_core::{ReadEventsParams, RunRole, Task, VerdictResult};
use captain_protocol::{CaptainError, ErrorCode};

use super::{RecordParams, Verify, only_merged};

/// Words of a criterion that only an open page shows. "page" alone is also one of a manual or a list.
const PAGE: [&str; 10] = [
    "browser",
    "web page",
    "webpage",
    "website",
    "home page",
    "homepage",
    "浏览器",
    "网页",
    "网站",
    "页面",
];

fn about_a_page(text: &str) -> bool {
    let text = text.to_lowercase();
    PAGE.iter().any(|w| text.contains(w))
}

/// Whether this verdict says of a page that it is right.
fn passes_a_page(acceptance: &str, p: &RecordParams) -> bool {
    let line = |l: &str| l.trim_start().starts_with("- [pass]") && about_a_page(l);
    p.result == VerdictResult::Pass && about_a_page(acceptance) || p.summary.lines().any(line)
}

impl Verify {
    /// A look at a mockup is none at the work: it opens no address.
    fn opened_a_page(&self, run_id: &str) -> Result<bool, CaptainError> {
        let events = self.store.query(|c| {
            c.read_events(&ReadEventsParams {
                since: 0,
                limit: Some(10_000),
                actor: Some(format!("run:{run_id}")),
                entity: Some("task".into()),
                ..ReadEventsParams::default()
            })
        })?;
        Ok(events.iter().any(|e| {
            let url = e.payload.get("url").and_then(|u| u.as_str());
            matches!(e.kind.as_str(), "browser.opened" | "browser.acted")
                && url.is_some_and(|u| u.starts_with("http"))
        }))
    }

    pub(super) fn accounts_for_pages(
        &self,
        task: &Task,
        (run_id, role): (&str, RunRole),
        p: &RecordParams,
    ) -> Result<(), CaptainError> {
        if role != RunRole::Verifier
            || !passes_a_page(&task.acceptance, p)
            || self.opened_a_page(run_id)?
            // It only took in other work, and is told to open none.
            || self.store.query(|c| only_merged::still_holds(c, &task.id))?.is_some()
        {
            return Ok(());
        }
        Err(CaptainError::new(
            ErrorCode::Validation,
            "a criterion is about a page, and this check opened none",
        )
        .with_hint(
            "nothing was recorded: start the work's server and look with `capi browser check http://localhost:<port>/<path>`, then record the verdict again. Where no page can be opened here, that criterion is [unchecked], with why, and the result partial",
        ))
    }
}

#[cfg(test)]
mod tests {
    use captain_core::BrowserRecordParams;
    use serde_json::json;

    use super::*;
    use crate::testkit::Harness;

    fn verdict(result: &str, summary: &str) -> RecordParams {
        serde_json::from_value(json!({ "result": result, "summary": summary })).unwrap()
    }

    #[test]
    fn only_a_page_that_passes_needs_one() {
        let shop = "1. the shop works in a browser\n2. tests pass";
        assert!(passes_a_page(shop, &verdict("pass", "all 2 criteria hold")));
        assert!(!passes_a_page(
            "the man page names --json",
            &verdict("pass", "all 1 criteria hold")
        ));
        let no = "- [unchecked] 在浏览器里走一遍: 没有 Chrome\n- [pass] 测试通过";
        assert!(!passes_a_page(shop, &verdict("partial", no)));
        let yes = "- [pass] 在浏览器里走一遍\n- [fail] 测试通过: 2 个失败";
        assert!(passes_a_page(shop, &verdict("partial", yes)));
    }

    #[tokio::test]
    async fn a_page_passes_once_the_check_opened_it() {
        let h = Harness::new(true).await;
        let new = json!({"title": "Shop", "brief": "b", "phase": "approved",
            "acceptance": "1. the shop works in a browser"});
        let id = h.ok("task.create", new).await["task"]["id"].clone();
        let id = id.as_str().unwrap().to_owned();
        h.domains.worktrees.ensure(&id).await.unwrap();
        let out = h.ok("task.verify", json!({"id": id})).await;
        let run = out["verifierRunId"].as_str().unwrap().to_owned();
        let all =
            json!({"result": "pass", "passed": 1, "total": 1, "summary": "all 1 criteria hold"});
        let p: RecordParams = serde_json::from_value(all).unwrap();
        let opens = |url: &str| {
            let p = BrowserRecordParams {
                kind: "browser.opened".into(),
                root_task_id: id.clone(),
                payload: serde_json::from_value(json!({"tabId": "b_1", "url": url})).unwrap(),
            };
            h.store
                .command_as(&format!("run:{run}"), |c, ctx| c.browser_record(ctx, &p))
                .unwrap();
        };
        opens("about:blank");
        let e = h.domains.verify.record_from_verifier(&run, &p).unwrap_err();
        assert!(e.body.message.contains("opened none"), "{e}");
        opens("http://localhost:3000/");
        h.domains.verify.record_from_verifier(&run, &p).unwrap();
    }
}
