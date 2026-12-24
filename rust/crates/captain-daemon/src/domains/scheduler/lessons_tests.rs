use std::os::unix::fs::PermissionsExt as _;

use captain_core::domains::lessons::{NewLesson, ProposeParams};
use serde_json::json;

use super::scheduler;
use crate::domains::lessons::giving;
use crate::testkit::{Harness, create};

/// Three tasks that could start waited 6 s for the first one's lessons, then 6 s for the second's,
/// 30 s each when the model did not answer (seen in the code, 12/24).
#[tokio::test]
async fn the_lessons_of_tasks_that_start_together_are_picked_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let claude = dir.path().join("claude");
    let printed = json!({ "is_error": false, "result": r#"{"every": [], "fits": []}"#, "total_cost_usd": 0.001 });
    // Answers only once it was asked about all three.
    let script = format!(
        "#!/bin/sh\ncat >/dev/null\nmkdir -p {0}/in\ntouch {0}/in/$$\nfor i in $(seq 100); do\n[ $(ls {0}/in | wc -l) -ge 3 ] && echo '{printed}' && exit\nsleep 0.05\ndone\n",
        dir.path().display()
    );
    std::fs::write(&claude, script).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var("PATH").unwrap();
    let h = Harness::with_vars(&[
        ("CAPTAIN_LESSONS", "1"),
        ("CAPTAIN_CLAUDE_PATH", claude.to_str().unwrap()),
        ("PATH", &path),
    ])
    .await;
    std::fs::create_dir_all(&h.rt.config.home).unwrap();
    let from = create(&h.store, json!({ "title": "Earlier" }));
    let taught = ProposeParams {
        task_id: from.id,
        repo: h.ws.canonicalize().unwrap().display().to_string(),
        read_at: h.rt.clock.now_iso(),
        lessons: vec![NewLesson {
            kind: "fact".into(),
            title: "Prices".into(),
            body: "Body.".into(),
            evidence: String::new(),
        }],
    };
    h.store
        .command_as("system", |c, ctx| c.lesson_propose(ctx, &taught))
        .unwrap();
    let tasks: Vec<_> = ["a", "b", "c"]
        .iter()
        .map(|t| create(&h.store, json!({ "title": t, "brief": "Prices" })))
        .map(|t| h.store.query(|c| c.task_get(&t.id)).unwrap().task)
        .collect();

    scheduler(&h, 5).pick_lessons(&tasks).await;

    // Without an answer in time the words would have given each the one lesson there is.
    for t in tasks {
        let given = giving::given(&h.rt, &h.store, &t.task.id).unwrap();
        assert!(given.is_empty(), "{}", t.task.title);
    }
}
