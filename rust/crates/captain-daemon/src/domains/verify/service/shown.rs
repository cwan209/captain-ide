//! What runs cannot pass a check in which nobody ran it. Twice a verifier passed "walk through the
//! site in a browser", once with `curl` and once from the workers' own screenshots, each of its own
//! part; a third passed a new script from reading it (real Claude, 12/25). Telling them was not
//! enough, so the verdict is held to what the check did.

use captain_core::{Event, ReadEventsParams, Run, RunRole, Task, VerdictResult, VerdictStage};
use captain_protocol::{CaptainError, ErrorCode};

use super::{Flight, RecordParams, Verify, only_merged, proven, whole};
use crate::domains::report::commands_so_far;
use crate::domains::text::clip;

/// Words of a criterion that only an open page shows. "page" alone is also one of a manual or a list.
const PAGE: [&str; 11] = [
    "mockup",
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

/// Of those, words of one that asks to use the page. With `curl` and a look at the first screen a
/// verifier passed "walk through it", and a column was cut off behind the sign-in (real Claude, 12/25).
const USE: [&str; 9] = [
    "walk",
    "click",
    "走一遍",
    "走完",
    "走通",
    "点击",
    "点开",
    "点一",
    "操作一遍",
];

/// Programs that start something of the repository's.
const RUNNERS: [&str; 20] = [
    "npm", "pnpm", "yarn", "npx", "bun", "make", "just", "cargo", "go", "python", "python3",
    "node", "uv", "poetry", "pytest", "bash", "sh", "deno", "ruby", "docker",
];
const SCRIPTS: [&str; 8] = ["sh", "py", "ts", "mjs", "js", "rb", "bash", "zsh"];
/// They show what is in a file, not that it works.
const READERS: [&str; 20] = [
    "cat", "head", "tail", "sed", "grep", "rg", "ls", "less", "wc", "git", "test", "[", "file",
    "stat", "awk", "diff", "capi", "echo", "find", "cd",
];

/// How a line says that nobody looked, as the brief asks for it, or in the task's language.
const UNSEEN: [&str; 11] = [
    "not looked at",
    "没看",
    "没有看",
    "没打开",
    "没有打开",
    "没有查看",
    "没有实际",
    "未看",
    "未查看",
    "未打开",
    "未实际",
];

fn about_a_page(text: &str) -> bool {
    let text = text.to_lowercase();
    PAGE.iter().any(|w| text.contains(w))
}

fn about_using_it(text: &str) -> bool {
    let words = text.to_lowercase();
    about_a_page(text) && USE.iter().any(|w| words.contains(w))
}

/// The words that a run of what a criterion names must have; without any, any run will do.
type Wanted = Vec<String>;

/// The command a quoted piece of a criterion is.
fn command(quoted: &str) -> Option<Wanted> {
    let words: Vec<&str> = quoted.split_whitespace().collect();
    let kind = |w: &str| w.rsplit_once('.').map(|(_, e)| e.to_owned());
    let script = |w: &&str| w.starts_with("./") || kind(w).is_some_and(|k| SCRIPTS.contains(&&*k));
    let base = |w: &str| w.rsplit('/').next().unwrap_or(w).to_owned();
    match words.as_slice() {
        // The name of a file is no command: `src/app.ts`. One that says how to start it is.
        [one] => {
            (one.starts_with("./") || kind(one).as_deref() == Some("sh")).then(|| vec![base(one)])
        }
        [first, rest @ ..] if RUNNERS.contains(first) => {
            if let Some(s) = rest.iter().copied().find(|w| script(w)) {
                return Some(vec![base(s)]);
            }
            let named = rest.iter().find(|w| !w.starts_with('-') && **w != "run")?;
            Some(if rest.contains(&"run") {
                vec![(*named).to_owned()]
            } else {
                vec![(*first).to_owned(), (*named).to_owned()]
            })
        }
        [first, ..] => script(first).then(|| vec![base(first)]),
        [] => None,
    }
}

/// The commands a criterion names in backticks, or one it does not name: "the script signs in".
fn wanted(line: &str) -> Vec<Wanted> {
    let named: Vec<Wanted> = line
        .split('`')
        .skip(1)
        .step_by(2)
        .filter_map(command)
        .collect();
    let words = line.to_lowercase();
    let script = words.contains("脚本")
        || words
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w == "script");
    if named.is_empty() && script {
        return vec![Wanted::new()];
    }
    named
}

/// Whether `line` of a shell starts `wanted`, not only reads it.
fn runs(line: &str, wanted: &Wanted) -> bool {
    line.split(['\n', ';', '|', '&']).any(|part| {
        let mut words = part
            .split_whitespace()
            .skip_while(|w| w.contains('=') || *w == "(");
        words.next().is_some_and(|w| !READERS.contains(&w))
            && wanted.iter().all(|w| part.contains(w))
    })
}

/// Whether the verdict itself says that a page could not be looked at. Its other lines may name the
/// page all the same ("the news is still on the website", read in the code): each refusal of those
/// cost another try, until the check ended without a verdict (real Claude, 12/26).
fn admits_no_page(p: &RecordParams) -> bool {
    p.result != VerdictResult::Pass
        && p.summary
            .lines()
            .map(str::trim_start)
            .any(|l| l.starts_with("- [unchecked]") && about_a_page(l))
}

/// Whether a line quotes the person's answer to go without a look at a page: "take it as it is" was
/// followed by a card about the same criterion, 2 times of 2 (real Claude, 12/26). `told`: what they
/// told the agents, as the brief has it. A question is the agent's, so only the answer is quoted. And
/// the line says that nobody looked: "the page shows \"Opening hours\"" quotes their wish for it too.
fn person_goes_without(p: &RecordParams, told: &[String]) -> bool {
    let plain = |t: &str| {
        let words: Vec<&str> = t.split_whitespace().collect();
        words.join(" ").replace('’', "'")
    };
    let answers: Vec<String> = (told.iter())
        .filter(|t| about_a_page(t))
        .map(|t| {
            let answer = t.split_once("The person answered: ");
            plain(answer.map_or(t.as_str(), |(_, a)| a))
        })
        .collect();
    let lines = p.summary.lines().map(str::trim_start);
    let unseen = |l: &str| {
        let l = l.to_lowercase();
        l.starts_with("- [pass]") && UNSEEN.iter().any(|w| l.contains(w))
    };
    lines.filter(|l| unseen(l)).any(|l| {
        let quotes = l
            .split(['"', '“', '”', '「', '」', '『', '』'])
            .skip(1)
            .step_by(2);
        quotes
            .map(plain)
            .any(|q| q.chars().count() >= 4 && answers.iter().any(|a| a.contains(&q)))
    })
}

/// The lines this verdict says are right.
fn passed<'a>(acceptance: &'a str, p: &'a RecordParams) -> impl Iterator<Item = &'a str> {
    let all = if p.result == VerdictResult::Pass {
        acceptance
    } else {
        ""
    };
    let own = p.summary.lines().map(str::trim_start);
    all.lines().chain(own.filter(|l| l.starts_with("- [pass]")))
}

fn refused(what: String, hint: &str) -> CaptainError {
    CaptainError::new(ErrorCode::Validation, what).with_hint(format!(
        "nothing was recorded: {hint}, then record the verdict again. Where that cannot be done here, make its line `- [unchecked] <the criterion>: <why>` and the result partial"
    ))
}

/// What a check did with the work's pages.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Looked {
    Not,
    Opened,
    /// Clicked, typed or pressed a key.
    Used,
}

impl Verify {
    /// Oldest first, with what it did before it was asked for its verdict (unsaid.rs).
    pub(super) fn did(&self, run_id: &str) -> Result<Vec<Event>, CaptainError> {
        self.store.query(|c| {
            let mut all = Vec::new();
            for id in c.run_and_before(run_id)?.iter().rev() {
                all.extend(c.read_events(&ReadEventsParams {
                    since: 0,
                    limit: Some(10_000),
                    actor: Some(format!("run:{id}")),
                    entity: Some("task".into()),
                    ..ReadEventsParams::default()
                })?);
            }
            Ok(all)
        })
    }

    /// A look at a mockup is none at the work: it opens no address.
    fn looked(&self, run_id: &str) -> Result<Looked, CaptainError> {
        let events = self.did(run_id)?;
        let looks = events.iter().map(|e| {
            let text = |key: &str| e.payload.get(key).and_then(|v| v.as_str());
            if !text("url").is_some_and(|u| u.starts_with("http")) {
                return Looked::Not;
            }
            match (e.kind.as_str(), text("action")) {
                ("browser.acted", Some("click" | "type" | "press")) => Looked::Used,
                ("browser.opened" | "browser.acted", _) => Looked::Opened,
                _ => Looked::Not,
            }
        });
        Ok(looks.max().unwrap_or(Looked::Not))
    }

    /// What this check ran, and what the daemon ran or saw run on the same files.
    /// `None`: nobody can tell.
    fn ran(&self, task: &Task, run: &Run) -> Result<Option<Vec<String>>, CaptainError> {
        let Some(own) = commands_so_far(&self.rt, run) else {
            return Ok(None);
        };
        let mut all: Vec<String> = own.into_iter().map(|c| c.command).collect();
        if let Some(Flight::Panel(f)) = self.lock().in_flight.get(&task.id) {
            all.extend(proven::told_in(&f.brief));
        }
        // The person's own commands, which passed just before.
        let verdicts = self.store.query(|c| c.verdict_list(&task.id))?;
        let latest = verdicts
            .into_iter()
            .find(|v| v.stage == VerdictStage::Commands);
        if let Some(v) = latest.filter(|v| v.result == VerdictResult::Pass) {
            let list = v.summary.split_once(": ").map_or("", |(_, l)| l);
            all.extend(list.split(", ").map(str::to_owned));
        }
        Ok(Some(all))
    }

    pub(super) fn accounts_for_what_runs(
        &self,
        task: &Task,
        run: &Run,
        p: &RecordParams,
        told: &[String],
    ) -> Result<(), CaptainError> {
        // A subtask that its tests finished: this is the first look at its pages.
        let below = if p.result == VerdictResult::Pass {
            self.store.query(|c| whole::unseen(c, task))?
        } else {
            Vec::new()
        };
        let excused = admits_no_page(p) || person_goes_without(p, told);
        let named = passed(&task.acceptance, p).find(|l| about_a_page(l));
        let page = named.is_some() && !excused || below.iter().any(|t| about_a_page(&t.acceptance));
        let all: Vec<Wanted> = passed(&task.acceptance, p).flat_map(wanted).collect();
        if run.role != RunRole::Verifier
            || !page && all.is_empty()
            // It only took in other work, and is told to run and open nothing.
            || self.store.query(|c| only_merged::still_holds(c, &task.id))?.is_some()
        {
            return Ok(());
        }
        let looked = if page {
            self.looked(&run.id)?
        } else {
            Looked::Used
        };
        if looked == Looked::Not {
            let line = named.map_or_else(String::new, |l| format!(": \"{}\"", clip(l.trim(), 160)));
            return Err(refused(
                format!(
                    "a criterion of this task or a subtask is about a page, and this check opened none{line}"
                ),
                "start the work's server and look with `capi browser check http://localhost:<port>/<path>`",
            ));
        }
        if looked == Looked::Opened && !excused && passed(&task.acceptance, p).any(about_using_it) {
            return Err(refused(
                "a criterion is about using the pages, and this check only looked at them".into(),
                "go through them with `capi browser open <address> --json` and `capi browser do <tab> \"click <name>\" \"see <text>\"`",
            ));
        }
        let Some(ran) = self.ran(task, run)? else {
            return Ok(());
        };
        let not = |w: &&Wanted| !ran.iter().any(|line| runs(line, w));
        match all.iter().find(not) {
            Some(w) => Err(refused(
                if w.is_empty() {
                    "a criterion is about a script, and nobody ran one in this check".into()
                } else {
                    let w = w.join(" ");
                    format!("a criterion is about `{w}`, and nobody ran it in this check")
                },
                "run it",
            )),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
#[path = "shown_tests.rs"]
mod tests;
