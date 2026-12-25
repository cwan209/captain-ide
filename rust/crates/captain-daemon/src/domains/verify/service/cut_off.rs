//! What a look at a page found cut off inside its own box. A check passed a list that had lost its
//! last column on a wide screen: the number was in the answer of its own `capi browser check`, and it
//! took it for the phone's and never opened the picture (real Claude, 12/25). Whether a box that
//! scrolls is a fault only a look can tell, so a pass has to say it of each, by its number.

use captain_core::{Event, Run, RunRole, VerdictResult};
use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;

use super::{RecordParams, Verify, lessons};
use crate::domains::subscriptions::service::fence;

/// Of one check: with more, the page has another trouble than these.
const MOST: usize = 12;
/// The list has the pages' own words in it.
const PAGES: &str = "the pages of this work";
const LONGEST: usize = 8000;
const NAME: &str = "cut off";
/// From here on it is a computer's window, not a phone or a tablet.
const DESKTOP: u32 = 1024;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct Cut {
    element: String,
    px: u32,
    width: u32,
    /// Of a table, those out of sight.
    #[serde(default)]
    columns: u32,
    /// Its page from the top.
    #[serde(default)]
    picture: Option<String>,
}

/// One `browser.check`, as `browser/check.rs` keeps it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Look {
    url: String,
    widths: Vec<u32>,
    cut_off: Vec<Cut>,
}

/// What the last look at each page and width still found, in the order it was first seen.
fn found(events: &[Event]) -> Vec<(String, Cut)> {
    let mut all: Vec<(String, Cut)> = Vec::new();
    for e in events.iter().filter(|e| e.kind == "browser.acted") {
        let look = serde_json::to_value(&e.payload).and_then(serde_json::from_value::<Look>);
        // A click, or a look at the mockup, which has no address.
        let Some(look) = look.ok().filter(|l| l.url.starts_with("http")) else {
            continue;
        };
        let Look {
            url,
            widths,
            cut_off,
        } = look;
        all.retain(|(at, c)| {
            *at != url
                || !widths.contains(&c.width)
                || cut_off
                    .iter()
                    .any(|n| (n.width, &n.element) == (c.width, &c.element))
        });
        for c in cut_off {
            let same = |o: &&mut (String, Cut)| (o.1.width, &o.1.element) == (c.width, &c.element);
            match all.iter_mut().find(same) {
                // The menu that every page has is one.
                Some((at, old)) if *at == url => *old = c,
                Some(_) => {}
                None => all.push((url.clone(), c)),
            }
        }
    }
    all.truncate(MOST);
    all
}

fn told((n, (url, c)): (usize, &(String, Cut))) -> String {
    let element = c.element.split_whitespace().collect::<Vec<_>>().join(" ");
    let picture = c
        .picture
        .as_deref()
        .unwrap_or("take one with `capi browser check`");
    let columns = match c.columns {
        0 => String::new(),
        1 => ", 1 column with them".to_owned(),
        n => format!(", {n} columns with them"),
    };
    format!(
        "Cut off {}: `{element}` on {url}, {} wide: {} px out of sight{columns}. Picture: {picture}",
        n + 1,
        c.width,
        c.px
    )
}

/// Refuses a pass that leaves one of them out, or calls one a fault.
fn check(found: &[(String, Cut)], p: &RecordParams) -> Result<(), CaptainError> {
    if p.result != VerdictResult::Pass || found.is_empty() {
        return Ok(());
    }
    let refused = |why: String, hint: &str| {
        Err(CaptainError::new(ErrorCode::Validation, why)
            .with_hint(format!("nothing was recorded: {hint}")))
    };
    // Asked whether that was meant so, a verifier with the picture before it said yes, 3 times of 3
    // (real Claude, 12/25): the box can scroll, and no criterion names the column.
    let lost: Vec<String> = found
        .iter()
        .enumerate()
        .filter(|(_, (_, c))| c.width >= DESKTOP && c.columns > 0)
        .map(told)
        .collect();
    if !lost.is_empty() {
        return refused(
            format!(
                "on a computer's screen a table of this work hides whole columns, so the person reads it without them. Quoll measured it, and it counts as a fault whatever the criteria name:\n{}",
                fence(PAGES, &lost.join("\n"), LONGEST)
            ),
            "look at the picture with Read. Then record partial, one criterion less than the ones that hold, with a line `- [fail] <page>: at <width> wide the column <name> is out of sight` so that the worker makes the table fit",
        );
    }
    let summary = p.summary.to_lowercase();
    let missing = lessons::unnamed(&summary, NAME, found.len());
    if !missing.is_empty() {
        let all: Vec<String> = found.iter().enumerate().map(told).collect();
        return refused(
            format!(
                "on pages of this work something is cut off or scrolls inside its own box, and the summary does not say whether that is right:\n{}",
                fence(PAGES, &all.join("\n"), LONGEST)
            ),
            "open the picture of each with Read, at the width named here. A carousel or a block of code may scroll; a column, a button or words the person needs may not be out of sight, also when one can scroll to them and nothing shows it. Then add a line `Cut off <number>: <meant so | fault>, <what the picture shows>` for each under Details (these words stay English) and record the verdict again: with a fault, partial and a `- [fail] …` line",
        );
    }
    let fault = summary.match_indices(NAME).any(|(at, _)| {
        let rest = summary.get(at + NAME.len()..).unwrap_or_default();
        let rest = rest.trim_start_matches(|c: char| c == ' ' || c.is_ascii_digit());
        rest.trim_start_matches(|c: char| !c.is_alphanumeric())
            .starts_with("fault")
    });
    if fault {
        return refused(
            "something the person needs is cut off, so the task does not pass".into(),
            "record partial, with a `- [fail] …` line that says which page, at which width, and what is out of sight",
        );
    }
    Ok(())
}

impl Verify {
    pub(super) fn accounts_for_what_is_cut_off(
        &self,
        run: &Run,
        p: &RecordParams,
    ) -> Result<(), CaptainError> {
        if run.role != RunRole::Verifier {
            return Ok(());
        }
        check(&found(&self.did(&run.id)?), p)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn look(url: &str, widths: &[u32], cut: &[(&str, u32)]) -> Event {
        let cut: Vec<Value> = cut
            .iter()
            .map(|(e, w)| json!({"element": e, "px": 491, "width": w, "picture": "/p.png"}))
            .collect();
        event(
            &json!({"tabId": "b_1", "action": "check", "url": url, "widths": widths, "cutOff": cut}),
        )
    }

    fn event(payload: &Value) -> Event {
        serde_json::from_value(json!({"seq": 1, "ts": "2026-12-25T12:00:00.000Z",
            "actor": "run:r_1", "type": "browser.acted", "entity": "task", "entityId": "t_1",
            "payload": payload}))
        .unwrap()
    }

    fn pass(summary: &str) -> RecordParams {
        serde_json::from_value(json!({"result": "pass", "summary": summary})).unwrap()
    }

    #[test]
    fn the_last_look_at_a_page_counts() {
        let (list, home) = ("http://localhost:3000/list", "http://localhost:3000/");
        let click = event(&json!({"tabId": "b_1", "action": "click", "url": list}));
        let names = |events: &[Event]| -> Vec<(String, u32)> {
            found(events)
                .into_iter()
                .map(|(_, c)| (c.element, c.width))
                .collect()
        };
        let both = look(
            list,
            &[390, 1280],
            &[("nav", 390), ("table", 390), ("table", 1280)],
        );
        let seen = [both, click, look(home, &[390], &[("nav", 390)])];
        let want = [("nav", 390), ("table", 390), ("table", 1280)].map(|(e, w)| (e.to_owned(), w));
        assert_eq!(names(&seen), want);
        // Looked at again after a filter was closed, at one width.
        let [both, ..] = seen;
        assert_eq!(names(&[both, look(list, &[1280], &[])]), want[..2]);
        assert!(names(&[look("about:blank", &[390], &[("table", 390)])]).is_empty());
    }

    #[test]
    fn a_table_without_its_last_column_on_a_computer_never_passes() {
        let at = |width: u32, columns: u32| {
            let cut = json!([{"element": "div.table-wrap", "px": 491, "columns": columns, "width": width}]);
            found(&[event(&json!({"tabId": "b_1", "action": "check",
                "url": "http://localhost:3000/list", "widths": [width], "cutOff": cut}))])
        };
        let p = pass("all 5 criteria hold\nCut off 1: meant so, the box scrolls");
        let e = check(&at(1280, 1), &p).unwrap_err();
        assert!(e.body.message.contains("1 column with them"), "{e}");
        check(&at(390, 1), &p).unwrap();
        check(&at(1280, 0), &p).unwrap();
        let mut partial = p;
        partial.result = VerdictResult::Partial;
        check(&at(1280, 1), &partial).unwrap();
    }

    #[test]
    fn a_pass_says_of_each_whether_it_is_right() {
        let url = "http://localhost:3000/list";
        let cut = found(&[look(
            url,
            &[390, 1280],
            &[("nav", 390), ("table 'Name'", 1280)],
        )]);
        let e = check(
            &cut,
            &pass("all 5 criteria hold\nCut off 1: meant so, a menu to swipe"),
        )
        .unwrap_err();
        assert!(
            e.body
                .message
                .contains("Cut off 2: `table 'Name'` on http://localhost:3000/list, 1280 wide"),
            "{e}"
        );
        let ok = "all 5 criteria hold\nCut off 1: meant so, a menu\n- Cut off 2: meant so, no fault: a wide example";
        check(&cut, &pass(ok)).unwrap();
        let bad = "all 5 criteria hold\nCut off 1: meant so, a menu\n**Cut off 2**: fault, the last column";
        assert!(check(&cut, &pass(bad)).is_err());
        let mut partial = pass(bad);
        partial.result = VerdictResult::Partial;
        check(&cut, &partial).unwrap();
        check(&[], &pass("all 5 criteria hold")).unwrap();
    }
}
