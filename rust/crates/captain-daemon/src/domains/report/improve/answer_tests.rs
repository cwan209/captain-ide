use std::os::unix::fs::PermissionsExt as _;

use captain_core::RunRole;
use serde_json::{Value, json};

use super::gather_tests::{ran, task, turn};
use crate::testkit::Harness;

#[tokio::test]
async fn the_answer_is_kept_for_its_repository() {
    let dir = tempfile::tempdir().unwrap();
    let claude = dir.path().join("claude");
    let point = json!({"points": [{"facts": ["R1"], "share": 0.5, "title": "One script",
        "problem": "Three made it anew.", "change": "Write it once.", "before": ["a"], "after": ["b"]}]});
    let printed =
        json!({"is_error": false, "result": point.to_string(), "total_cost_usd": 0.02}).to_string();
    std::fs::write(dir.path().join("answer"), printed).unwrap();
    let script = format!(
        "#!/bin/sh\ncat >>{0}/asked\ncat {0}/answer\n",
        dir.path().display()
    );
    std::fs::write(&claude, script).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var("PATH").unwrap();
    let h = Harness::with_vars(&[
        ("CAPTAIN_CLAUDE_PATH", claude.to_str().unwrap()),
        ("PATH", &path),
    ])
    .await;
    std::fs::create_dir_all(&h.rt.config.home).unwrap();
    let mut ids = Vec::new();
    for i in 0..3 {
        let id = task(&h, &format!("Page {i}")).await;
        ran(
            &h,
            &id,
            RunRole::Worker,
            &[turn(0, 50, None), turn(10, 50, Some("npm run seed"))],
        );
        ids.push(id);
    }
    let improve = |id: String, more: Value| {
        let mut p = json!({"id": id, "lang": "en"});
        if let (Some(p), Some(more)) = (p.as_object_mut(), more.as_object()) {
            p.extend(more.clone());
        }
        let h = &h;
        async move { h.ok("task.improve", p).await["improvements"].clone() }
    };
    let saved = json!({"saved": true});
    assert_eq!(improve(ids[0].clone(), saved.clone()).await, Value::Null);

    let got = improve(ids[0].clone(), json!({})).await;
    assert_eq!(got["points"][0]["title"], "One script", "{got}");
    assert_eq!(got["points"][0]["saves"], "time");
    assert_eq!(got["points"][0]["now"]["ms"], 9000);
    assert_eq!(got["tasks"].as_array().unwrap().len(), 3);
    assert_eq!(got["costUsd"], 0.02);
    let asked = std::fs::read_to_string(dir.path().join("asked")).unwrap();
    assert!(asked.contains("R1. `npm run seed` in 3 runs"), "{asked}");
    assert!(asked.contains("Write in English"));

    // Another task of the repository reads the same answer, and nobody is asked again.
    assert_eq!(improve(ids[2].clone(), saved).await, got);
    let again = std::fs::read_to_string(dir.path().join("asked")).unwrap();
    assert_eq!(again.len(), asked.len());
}
