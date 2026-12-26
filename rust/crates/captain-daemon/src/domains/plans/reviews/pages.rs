//! Whether a plan that makes pages shows them. The guide asks for a mockup, and a rule that stands
//! only there is forgotten, so the submit asks once more. The words are a guess: a leader for whom it
//! is wrong says so in one command (`--without`).

use captain_core::Core;
use captain_core::domains::plans::PlanMockup;
use captain_core::domains::tasks::TaskTreeParams;
use captain_protocol::{CaptainError, for_the_person};

use super::is_live_node;
use crate::run_control::short_id;

/// A single task is small, or a page whose mockup would be the work itself.
const NEEDS_MOCKUP: usize = 2;

/// Words for something a person looks at, wherever they stand.
const ANYWHERE: &[&str] = &[
    "website",
    "websites",
    "web site",
    "webpage",
    "web page",
    "web pages",
    "web app",
    "homepage",
    "home page",
    "landing page",
    "dashboard",
    "user interface",
    "ui",
];

/// Words with other meanings too ("a memory page", "in the form of"): only a title that has one
/// is about a page.
const IN_A_TITLE: &[&str] = &[
    "page",
    "pages",
    "screen",
    "screens",
    "form",
    "forms",
    "frontend",
    "front end",
    "site",
];

const CHINESE: &[&str] = &[
    "网站",
    "网页",
    "页面",
    "首页",
    "主页",
    "官网",
    "落地页",
    "界面",
    "表单",
    "管理后台",
    "小程序",
];

/// Whether the plan of `root_id` shows its pages in a mockup.
pub(super) fn has_mockup(c: &Core, root_id: &str) -> Result<bool, CaptainError> {
    let mockup = c.plan_get(root_id)?.plan.and_then(|p| p.mockup);
    Ok(mockup.is_some_and(|m| m.hash.is_some()))
}

/// What the leader of a plan with pages hears while it has neither a mockup nor a reason.
pub(super) fn not_shown(c: &Core, root_id: &str) -> Result<Vec<String>, CaptainError> {
    let view = c.plan_get(root_id)?;
    if view.plan.is_some_and(|p| p.mockup.is_some()) {
        return Ok(Vec::new());
    }
    let tree = c.task_tree(&TaskTreeParams {
        root_id: Some(root_id.to_owned()),
        ..TaskTreeParams::default()
    })?;
    let live: Vec<_> = tree.nodes.iter().filter(|n| is_live_node(n)).collect();
    if live.iter().filter(|n| n.task.id != root_id).count() < NEEDS_MOCKUP {
        return Ok(Vec::new());
    }
    let word = live.iter().find_map(|n| {
        about_pages(&n.task.title, for_the_person(&n.task.brief).0)
            .map(|word| (word, n.task.title.as_str()))
    });
    Ok(word
        .map(|(word, title)| {
            let id = short_id(root_id);
            format!(
                "\"{title}\" speaks of \"{word}\", and the plan shows no page: where the look is open, draw a mockup to click through and set it (`capi plan mockup {id} --html-file …`, step 3 of your brief); where it is not, or no page changes, say so in one sentence (`capi plan mockup {id} --without \"<why>\" --expect-version <v>`)"
            )
        })
        .into_iter()
        .collect())
}

/// Every criterion of Luke's first website was about what it does. It passed them all and was plain
/// (12/25), and a verifier judges nothing that no criterion asks for.
const NO_LOOK: &str = "no acceptance criterion holds the built pages to the mockup, so nobody would check how they look: add one or two to each task that builds a page and two or three to the main task, each with a page of the mockup and what a screenshot of the built page shows (\"At 1280 the first screen has the photo across the full width, as mockup page `#home`\")";

/// What a leader hears whose plan has a mockup that nothing is held to.
pub(super) fn unheld(c: &Core, root_id: &str) -> Result<Vec<String>, CaptainError> {
    let mockup = c.plan_get(root_id)?.plan.and_then(|p| p.mockup);
    let Some(m) = mockup.filter(|m| m.hash.is_some()) else {
        return Ok(Vec::new());
    };
    let tree = c.task_tree(&TaskTreeParams {
        root_id: Some(root_id.to_owned()),
        ..TaskTreeParams::default()
    })?;
    let mut live = tree.nodes.iter().filter(|n| is_live_node(n));
    let held = live.any(|n| asks_for_the_look(&n.task.acceptance, &m));
    Ok(if held {
        Vec::new()
    } else {
        vec![NO_LOOK.into()]
    })
}

fn asks_for_the_look(acceptance: &str, m: &PlanMockup) -> bool {
    let text = acceptance.to_lowercase();
    text.contains("mockup")
        || (m.pages.iter()).any(|p| text.contains(&format!("`{}`", p.at.to_lowercase())))
}

/// The word that says a task makes something to look at.
fn about_pages(title: &str, brief: &str) -> Option<&'static str> {
    let (title, brief) = (words(title), words(brief));
    let has = |text: &str, word: &str| text.contains(&format!(" {word} "));
    ANYWHERE
        .iter()
        .find(|w| has(&title, w) || has(&brief, w))
        .or_else(|| IN_A_TITLE.iter().find(|w| has(&title, w)))
        .or_else(|| {
            CHINESE
                .iter()
                .find(|w| title.contains(*w) || brief.contains(*w))
        })
        .copied()
}

/// Lower case, each Latin word between single spaces, so that "build" has no "ui" in it. A word
/// beside Chinese letters stands on its own ("新UI").
fn words(text: &str) -> String {
    let mut out = String::from(" ");
    let mut latin = false;
    for ch in text.chars() {
        let is_word = ch.is_alphanumeric() || ch == '_';
        let now = is_word && ch < '\u{2e80}';
        if (now != latin || !is_word) && !out.ends_with(' ') && (now || latin) {
            out.push(' ');
        }
        if is_word {
            out.extend(ch.to_lowercase());
        }
        latin = now;
    }
    out.push(' ');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_that_makes_something_to_look_at_is_noticed() {
        for (title, brief) in [
            ("Guitar teacher's website", ""),
            ("Booking page", ""),
            ("Trial lesson form", ""),
            ("Members", "They book on a new web page."),
            ("Reports", "A dashboard, for the owner."),
            ("New look", "The UI is redone."),
            ("预约页面", ""),
            ("给老师做个网站", ""),
            ("会员", "重做UI，学生能自己约课。"),
        ] {
            assert!(about_pages(title, brief).is_some(), "{title}: {brief}");
        }
    }

    #[test]
    fn other_work_is_not() {
        for (title, brief) in [
            ("KV cache", "Builds a page cache, in the form of a crate."),
            ("Build system", "Quicker builds; the suite requires less."),
            ("Fix the retry", "A command waits and calls again."),
            ("Uniform errors", "No platform differs."),
            ("加重试", "网络断了会自动再试三次。"),
            ("后台任务", "后台进程崩了会重启。"),
        ] {
            assert_eq!(about_pages(title, brief), None, "{title}: {brief}");
        }
    }
}
