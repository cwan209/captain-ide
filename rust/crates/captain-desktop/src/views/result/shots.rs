//! How a page a task built looks: the pictures its agents took of it with `capi browser`. A site is
//! stopped when its agent hands over, so an address alone showed nobody what was made (real run,
//! 12/25). They lie in Quoll's home by run, on the machine the app runs on. Platform-free.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::store::model::Data;
use crate::views::task::menu::calls::Call;

/// Of a tree, the tasks looked at.
const MOST_TASKS: usize = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shot {
    pub file: PathBuf,
    pub width: usize,
    pub height: usize,
    pub at: SystemTime,
    /// Of `capi browser check`: the page as it loads, not in the middle of something.
    whole: bool,
}

/// The last picture at a desktop's width and at a phone's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shots {
    pub desktop: Option<Shot>,
    pub phone: Option<Shot>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Runs {
    items: Vec<Run>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Run {
    id: String,
    role: String,
    purpose: Option<String>,
}

/// `task` and those below it: the page is often a subtask's.
#[must_use]
pub fn tasks(data: &Data, task: &str) -> Vec<String> {
    let mut all = vec![task.to_owned()];
    let mut next = 0;
    while next < all.len() && all.len() < MOST_TASKS {
        let below: Vec<String> = data.children(&all[next]).map(|n| n.id.clone()).collect();
        all.extend(below);
        next += 1;
    }
    all.truncate(MOST_TASKS);
    all
}

#[must_use]
pub fn runs_call(task: &str) -> Call {
    Call::new("run.list", json!({ "taskId": task }), "")
}

/// The runs that saw the finished thing: a leader and a plan check look at drawings of it.
#[must_use]
pub fn runs(list: &Value) -> Vec<String> {
    let list: Runs = serde_json::from_value(list.clone()).unwrap_or_default();
    let saw = |r: &Run| {
        matches!(r.role.as_str(), "worker" | "verifier")
            && r.purpose.as_deref() != Some("plan_check")
    };
    let ids = list.items.into_iter().filter(saw).map(|r| r.id);
    // An id becomes a folder's name.
    ids.filter(|id| id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .collect()
}

/// Reads the pictures `runs` took. Blocks.
#[must_use]
pub fn read(home: &Path, runs: &[String]) -> Shots {
    let dir = home.join("artifacts").join("browser").join("shots");
    let mut out = Shots::default();
    for run in runs {
        for file in std::fs::read_dir(dir.join(run)).into_iter().flatten() {
            let Some(shot) = file.ok().and_then(|f| shot(f.path())) else {
                continue;
            };
            let phone = shot.width * 4 < shot.height * 3;
            let place = if phone {
                &mut out.phone
            } else {
                &mut out.desktop
            };
            let newer = |old: &Shot| (shot.whole, shot.at) > (old.whole, old.at);
            if place.as_ref().is_none_or(newer) {
                *place = Some(shot);
            }
        }
    }
    out
}

fn shot(file: PathBuf) -> Option<Shot> {
    let name = file.file_name()?.to_str()?;
    if file.extension()? != "png" {
        return None;
    }
    let part = part(name);
    // A long page is in several; its top is what a visitor sees first.
    if part.is_some_and(|n| n != 1) {
        return None;
    }
    let at = std::fs::metadata(&file).and_then(|m| m.modified()).ok()?;
    let size = imagesize::size(&file).ok()?;
    Some(Shot {
        whole: part.is_some(),
        width: size.width,
        height: size.height,
        at,
        file,
    })
}

/// Which part of the page, in the name `check` gives: `<tab>-1280x900-2-<time>.png`.
fn part(name: &str) -> Option<usize> {
    let words: Vec<&str> = name.split('-').collect();
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let sized = |w: &&str| {
        w.split_once('x')
            .is_some_and(|(a, b)| number(a) && number(b))
    };
    let at = words.iter().position(sized)?;
    words.get(at + 1)?.parse().ok()
}

#[cfg(test)]
#[path = "shots_tests.rs"]
mod tests;
