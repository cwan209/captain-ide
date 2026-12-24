//! The person's own shells beside a task's agent (⌘D). They belong to the task, not to the agent's
//! run or to the page: what ran in one was killed without a word when the agent finished, when a
//! message resumed it, when eight other pages had been opened since, and on a change of language
//! (exploratory test 12/23).

use std::collections::BTreeMap;

use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Global};

use super::talk_view::shell_in;
use crate::app::nav;
use crate::term::pane::{Connect, TermPane};
use crate::term::source::Source;
use crate::term::splits::{Factory, TermSplits};

/// The terminal areas that hold a shell, by task. One without is its page's alone and goes with it.
#[derive(Default)]
struct Kept(BTreeMap<String, Entity<TermSplits>>);

impl Global for Kept {}

/// `task`'s terminal area with its shells, if it has any.
pub fn kept(task: &str, cx: &mut App) -> Option<Entity<TermSplits>> {
    prune(cx);
    cx.default_global::<Kept>().0.get(task).cloned()
}

/// Puts the agent's `pane` into the task's terminal area; shells there stay as they are. New ones
/// open in `dir`.
pub fn show(
    area: Option<Entity<TermSplits>>,
    pane: Entity<TermPane>,
    task: &str,
    dir: String,
    cx: &mut App,
) -> Entity<TermSplits> {
    let factory = factory(task.to_owned(), dir);
    match area {
        Some(area) => {
            area.update(cx, |s, cx| s.set_first(pane, factory, cx));
            area
        }
        None => cx.new(|_| TermSplits::new(pane).with_factory(factory)),
    }
}

/// How many of the shells are running a program now.
pub fn running(cx: &mut App) -> usize {
    prune(cx);
    let areas: Vec<_> = cx.default_global::<Kept>().0.values().cloned().collect();
    areas
        .iter()
        .flat_map(|a| a.read(cx).panes())
        .filter(|p| p.read(cx).runs_something())
        .count()
}

fn factory(task: String, dir: String) -> Factory {
    Box::new(move |_, cx| {
        // A fake store (tests) starts no program: its scheduler refuses a pty's threads.
        let connect: Connect = if nav::store(cx).read(cx).is_live() {
            let argv = shell_in(&dir);
            Box::new(move |cols, rows| Source::local(&argv, cols, rows))
        } else {
            Box::new(|_, _| Ok(Source::fed()))
        };
        let area = cx.entity();
        cx.default_global::<Kept>().0.insert(task.clone(), area);
        Some(cx.new(|cx| {
            TermPane::new("shell".into(), connect, cx)
                .in_dir(&dir)
                .taking_files()
        }))
    })
}

/// Lets go of areas whose shells are all closed or over, and of tasks that are archived or deleted:
/// nobody could get to those any more.
fn prune(cx: &mut App) {
    let store = nav::store(cx);
    let areas = std::mem::take(&mut cx.default_global::<Kept>().0);
    let left = areas
        .into_iter()
        .filter(|(task, area)| {
            store.read(cx).data().node(task).is_some()
                && area.read(cx).others().any(|p| !p.read(cx).ended())
        })
        .collect();
    cx.default_global::<Kept>().0 = left;
}
