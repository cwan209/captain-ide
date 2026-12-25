//! What the pages of a plan will look like (protocol 1.73). Words did not tell the person whether they
//! would like a website (Luke 12/25), so its plan has a mockup to click through, and the approval
//! holds for the one they saw: it counts in the plan's version. Only the file's hash is kept here.

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::decided::approved_at;
use super::{Change, PlanResult, find_plan, write_plan};
use crate::error::{OrInternal, validation};
use crate::sql::query_one;
use crate::tx::Ctx;
use crate::{CommandOutput, Core, Result};

/// The heading of a brief's section about the mockup; a verifier's rules go by it.
pub const MOCKUP_HEADING: &str = "## How it will look";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MockupPage {
    pub title: String,
    /// The hash of its address in the file: `#home`.
    pub at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanMockup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<MockupPage>,
    /// Why a plan that touches pages has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub without: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetMockupParams {
    pub id: String,
    pub mockup: PlanMockup,
    pub expect_version: i64,
}

impl PlanMockup {
    fn check(&self) -> Result<()> {
        if self.hash.is_some() == self.without.is_some() {
            return Err(validation(
                "a mockup is either a file (`html` with its `pages`) or the reason there is none (`without`)",
            ));
        }
        if self.hash.is_some() == self.pages.is_empty() {
            return Err(validation(
                "`pages` names the pages in the file, and goes with one: at least one page, none with `without`",
            ));
        }
        Ok(())
    }
}

/// The mockup that the plan of `id` was approved with, and whether it has another one now.
fn approved_with(conn: &Connection, id: &str) -> Result<Option<(PlanMockup, bool)>> {
    let at = approved_at(conn, id, i64::MAX)?;
    let then = query_one(
        conn,
        "SELECT json_extract(payload, '$.mockup') FROM events
         WHERE entity = 'task' AND entity_id = ?1 AND type = 'plan.prose_set' AND seq < ?2
         ORDER BY seq DESC LIMIT 1",
        &[&id, &at],
        |r| r.get::<_, Option<String>>(0).or_internal(),
    )?
    .flatten();
    let Some(then) = then else { return Ok(None) };
    let then: PlanMockup = serde_json::from_str(&then).or_internal()?;
    let now = find_plan(conn, id)?.and_then(|p| p.mockup);
    let changed = now.as_ref() != Some(&then);
    Ok(Some((then, changed)))
}

/// The section of a brief about the mockup nearest above a task, or nothing. `path`: the task, then
/// those above it.
pub(crate) fn section(conn: &Connection, path: &[&str]) -> Result<Option<String>> {
    for id in path {
        let Some((m, changed)) = approved_with(conn, id)? else {
            continue;
        };
        let Some(hash) = m.hash else { return Ok(None) };
        let pages: Vec<String> = (m.pages.iter())
            .map(|p| format!("{} (`{}`)", p.title, p.at))
            .collect();
        let changed = if changed {
            " The plan has a newer one, made after the approval: it counts only where the person agreed to it, in an answer or a comment."
        } else {
            ""
        };
        return Ok(Some(format!(
            "{MOCKUP_HEADING}\n\nThe person clicked through a mockup of the pages and approved it with the plan. `capi plan mockup-file {id} --hash {hash}` says where the HTML file is; its pages: {}.{changed}\n\nWhere this task makes or changes one of them, that page looks and works as in the mockup: same layout, colours, type, words and order, at phone width too. Read the mockup's HTML and CSS for it instead of guessing from its name; take over the look, not its made-up data or shortcuts. What the mockup does not show follows its style. The pictures are part of the look: use those of the mockup or better ones of the same subject, and leave no empty frame. A fact about the person or their business that nobody gave (a name, a price, a review, a recording said to be theirs) is never made up: it stays in square brackets as in the mockup, all of them in one file for the person to fill in. Before you say it is done, open the finished page and the mockup's page beside it, at 1280 and at 390 pixels wide, look at both, and mend where yours is plainer: `capi browser check home --mockup {id} --hash {hash}` saves pictures of the mockup's page `#home` at both widths, `capi browser check <address>` those of yours. Leave the screenshots of both at both widths as evidence, by path: the check judges the look from them. When something in it cannot be built that way, ask before you build it another way (`capi ask create`).",
            pages.join(", ")
        )));
    }
    Ok(None)
}

impl Core {
    /// Give a plan its mockup, or say why it has none. The words of the plan stay as they are.
    pub fn plan_set_mockup(
        &mut self,
        ctx: &Ctx,
        p: &SetMockupParams,
    ) -> Result<CommandOutput<PlanResult>> {
        self.command("plan.setMockup", ctx, p, |tx| {
            p.mockup.check()?;
            write_plan(tx, &p.id, p.expect_version, &Change::Mockup(&p.mockup))
        })
    }
}
