#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `task_get` and `task_tree` read only the trees linked to the task they are asked for. What they
//! say must be what working out every task at once says.

use captain_core::domains::tasks::{
    AddDepParams, IdParams, TaskCreateParams, TaskPatch, TaskTreeParams, UpdateParams,
};
use captain_core::{Core, Ctx, TaskIntent, TaskPhase};

fn ctx() -> Ctx {
    Ctx::new("user", "2026-12-23T13:00:00.000Z")
}

/// The same numbers on every run (xorshift).
struct Seeded(u64);

impl Seeded {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap()
    }

    fn one<'a>(&mut self, of: &'a [String]) -> &'a String {
        &of[self.below(of.len())]
    }
}

/// Several trees with dependencies in and between them, some tasks done, dropped or archived.
/// What the rules refuse (a circle, a move under itself) is simply left out.
fn forest(seed: u64) -> (Core, Vec<String>) {
    let mut core = Core::open_in_memory().unwrap();
    let mut rng = Seeded(seed);
    let mut ids: Vec<String> = Vec::new();
    for n in 0..60 {
        let parent_id = (n > 0 && rng.below(4) > 0).then(|| rng.one(&ids).clone());
        let phase = if rng.below(5) == 0 {
            TaskPhase::Draft
        } else {
            TaskPhase::Approved
        };
        let p = TaskCreateParams {
            title: format!("t{n}"),
            parent_id,
            phase: Some(phase),
            ..TaskCreateParams::default()
        };
        if let Ok(made) = core.task_create(&ctx(), &p) {
            ids.push(made.result.task.id);
        }
    }
    for _ in 0..10 {
        let p = AddDepParams {
            blocker_id: rng.one(&ids).clone(),
            blocked_id: rng.one(&ids).clone(),
        };
        let _ = core.task_add_dep(&ctx(), &p);
    }
    for _ in 0..20 {
        let id = rng.one(&ids).clone();
        let intent = [TaskIntent::Done, TaskIntent::Cancelled][rng.below(2)];
        let p = UpdateParams {
            expect_version: core.task_row(&id).unwrap().version,
            id,
            patch: TaskPatch {
                intent: Some(intent),
                ..TaskPatch::default()
            },
        };
        let _ = core.task_update(&ctx(), &p);
    }
    for _ in 0..8 {
        let _ = core.task_archive(&ctx(), &IdParams::new(rng.one(&ids)));
    }
    (core, ids)
}

#[test]
fn a_part_of_the_forest_says_what_all_of_it_says() {
    for seed in 1..=6 {
        let (mut core, ids) = forest(seed);
        let all = core.task_nodes().unwrap();
        // A write: from here on what was derived for `all` is not used again.
        let note = serde_json::json!({"id": ids[0], "kind": "note", "text": "x"});
        core.task_log(&ctx(), &serde_json::from_value(note).unwrap())
            .unwrap();
        assert!(all.values().any(|n| n.task.archived_at.is_some()));
        for id in &ids {
            assert_eq!(core.task_get(id).unwrap().task, all[id], "seed {seed}");
        }
        for (root_id, include_archived) in [(None, None)]
            .into_iter()
            .chain(ids.iter().map(|id| (Some(id.clone()), None)))
            // Last: this one derives them all, and the ones after it would be served from that.
            .chain([(None, Some(true))])
        {
            let p = TaskTreeParams {
                root_id,
                depth: Some(99),
                include_archived,
            };
            let tree = core.task_tree(&p).unwrap();
            for n in &tree.nodes {
                assert_eq!(*n, all[&n.task.id], "seed {seed}, {p:?}");
            }
            if p.root_id.is_none() {
                let shown = |archived: bool| {
                    all.values()
                        .filter(|n| archived || n.task.archived_at.is_none())
                        .count()
                };
                assert_eq!(
                    tree.nodes.len(),
                    shown(include_archived.is_some()),
                    "seed {seed}"
                );
            }
        }
    }
}
