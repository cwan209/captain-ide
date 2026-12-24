use std::os::unix::fs::PermissionsExt as _;

use super::*;

fn store(dir: &tempfile::TempDir, clock: Clock) -> ExternalTokens {
    ExternalTokens::new(dir.path().join("tokens.json"), clock)
}

fn new(writes: bool, scope: Option<&str>, hours: i64) -> NewToken {
    NewToken {
        label: "outside claude".into(),
        scope: scope.map(str::to_owned),
        writes,
        ttl_ms: hours * 3_600_000,
    }
}

#[test]
fn a_bearer_verifies_until_it_expires_and_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Clock::fixed(1_000_000);
    let s = store(&dir, clock.clone());
    let scope = format!("t_{}", "a".repeat(32));
    let (tok, bearer) = s.create(new(true, Some(&scope), 2));
    assert!(tok.id.starts_with("tk_"));
    assert!(bearer.starts_with(&format!("{}.", tok.id)));
    let grant = s.verify_bearer(&bearer).unwrap();
    assert_eq!(grant.scope.as_deref(), Some(scope.as_str()));
    assert!(grant.writes);

    let mode = std::fs::metadata(dir.path().join("tokens.json"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    let text = std::fs::read_to_string(dir.path().join("tokens.json")).unwrap();
    let secret = bearer.split_once('.').unwrap().1;
    assert!(
        !text.contains(secret),
        "the secret itself must not be stored"
    );

    let again = store(&dir, clock.clone());
    assert_eq!(again.verify_bearer(&bearer).unwrap().id, tok.id);

    clock.advance(2 * 3_600_000);
    assert!(again.verify_bearer(&bearer).is_none());
    assert!(again.list().is_empty());
}

#[test]
fn a_wrong_secret_or_malformed_bearer_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let s = store(&dir, Clock::fixed(0));
    let (tok, bearer) = s.create(new(false, None, 1));
    assert!(s.verify(&tok.id, "wrong-secret-0000000000").is_none());
    assert!(s.verify_bearer("no-dot-here").is_none());
    assert!(
        s.verify_bearer(&format!("tk_{}.x", "0".repeat(32)))
            .is_none()
    );
    assert!(!s.verify_bearer(&bearer).unwrap().writes);
}

#[test]
fn revoke_by_fragment_takes_effect_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let s = store(&dir, Clock::fixed(0));
    let (tok, bearer) = s.create(new(false, None, 1));
    let (_, other) = s.create(new(false, None, 1));
    let tail = &tok.id[tok.id.len() - 8..];
    let id = s.resolve(tail).unwrap();
    assert_eq!(id, tok.id);
    assert!(
        s.resolve("tk_").is_none(),
        "an ambiguous fragment resolves to nothing"
    );
    assert!(s.revoke(&id));
    assert!(s.verify_bearer(&bearer).is_none());
    assert!(s.verify_bearer(&other).is_some());
    assert!(!s.revoke(&id));
}

#[test]
fn last_use_is_recorded_without_rewriting_on_every_call() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Clock::fixed(0);
    let s = store(&dir, clock.clone());
    let (_, bearer) = s.create(new(false, None, 24));
    assert_eq!(s.list()[0].last_used_at, None);
    s.verify_bearer(&bearer).unwrap();
    let first = s.list()[0].last_used_at.clone();
    assert!(first.is_some());
    clock.advance(60_000);
    s.verify_bearer(&bearer).unwrap();
    assert_eq!(s.list()[0].last_used_at, first);
    clock.advance(TOUCH_EVERY_MS);
    s.verify_bearer(&bearer).unwrap();
    assert_ne!(s.list()[0].last_used_at, first);
}

mod methods {
    use std::sync::Arc;

    use captain_protocol::ErrorCode;
    use serde_json::{Value, json};

    use crate::caller::Caller;
    use crate::dispatch::Dispatcher;
    use crate::domain::{CallOptions, Domain as _, Registry};
    use crate::testkit::{Harness, create};
    use crate::tokens::Tokens;

    async fn call(
        h: &Harness,
        caller: &Caller,
        method: &str,
        params: Value,
    ) -> Result<Value, captain_protocol::ErrorBody> {
        let mut reg = Registry::default();
        reg.begin("tokens");
        Arc::new(Tokens).register(&mut reg).unwrap();
        Dispatcher::new(Arc::clone(&h.rt), Arc::new(reg))
            .dispatch(
                caller,
                method,
                params,
                CallOptions::default(),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
    }

    #[tokio::test]
    async fn the_person_issues_lists_and_revokes() {
        let h = Harness::new(false).await;
        let task = create(&h.store, json!({"title": "outside work"}));
        let short = &task.id[task.id.len() - 6..];
        let made = call(
            &h,
            &Caller::user(),
            "token.create",
            json!({"label": "claude desktop", "writes": true, "scope": format!("t_{short}"), "ttlHours": 8}),
        )
        .await
        .unwrap();
        assert_eq!(made["token"]["scope"], json!(task.id));
        assert_eq!(made["token"]["writes"], true);
        let bearer = made["bearer"].as_str().unwrap();
        assert!(h.rt.tokens.verify_bearer(bearer).is_some());

        let listed = call(&h, &Caller::user(), "token.list", json!({}))
            .await
            .unwrap();
        assert_eq!(listed["items"].as_array().unwrap().len(), 1);
        assert!(
            !listed
                .to_string()
                .contains(bearer.split_once('.').unwrap().1)
        );

        let id = made["token"]["id"].as_str().unwrap();
        let r = call(&h, &Caller::user(), "token.revoke", json!({"id": &id[..9]})).await;
        assert_eq!(r.unwrap()["revoked"], true);
        assert!(h.rt.tokens.verify_bearer(bearer).is_none());
    }

    #[tokio::test]
    async fn writes_need_a_scope_or_all_tasks_and_only_the_person_issues() {
        let h = Harness::new(false).await;
        let no_scope = call(
            &h,
            &Caller::user(),
            "token.create",
            json!({"label": "x", "writes": true}),
        )
        .await
        .unwrap_err();
        assert_eq!(no_scope.code, ErrorCode::Validation);
        let scope_no_writes = call(
            &h,
            &Caller::user(),
            "token.create",
            json!({"label": "x", "scope": "t_abcd"}),
        )
        .await
        .unwrap_err();
        assert_eq!(scope_no_writes.code, ErrorCode::Validation);
        let all = call(
            &h,
            &Caller::user(),
            "token.create",
            json!({"label": "x", "writes": true, "allTasks": true}),
        )
        .await
        .unwrap();
        assert_eq!(all["token"]["scope"], Value::Null);

        for caller in [
            Caller::external(),
            h.agent(captain_core::RunRole::Captain, None),
        ] {
            let e = call(&h, &caller, "token.create", json!({"label": "x"}))
                .await
                .unwrap_err();
            assert_eq!(e.code, ErrorCode::Forbidden);
        }
    }

    #[tokio::test]
    async fn a_scoped_token_changes_tasks_under_its_scope_and_is_recorded_as_itself() {
        let h = Harness::new(true).await;
        let root = create(&h.store, json!({"title": "outside work"}));
        let other = create(&h.store, json!({"title": "not yours"}));
        let t = Caller::of_token(crate::tokens::Grant {
            id: "tk_0123456789abcdef0123456789abcdef".into(),
            scope: Some(root.id.clone()),
            writes: true,
        });
        let child = h
            .call_as(
                &t,
                "task.create",
                json!({"title": "child from MCP", "parentId": root.id}),
                CallOptions::default(),
            )
            .await
            .unwrap();
        let child_id = child["task"]["id"].as_str().unwrap().to_owned();
        let log = h
            .call_as(
                &t,
                "task.log",
                json!({"id": child_id, "kind": "note", "text": "progress from outside"}),
                CallOptions::default(),
            )
            .await;
        assert!(log.is_ok(), "{log:?}");
        let refused = h
            .call_as(
                &t,
                "task.log",
                json!({"id": other.id, "kind": "note", "text": "x"}),
                CallOptions::default(),
            )
            .await
            .unwrap_err();
        assert_eq!(refused.code, ErrorCode::Forbidden);
        let history = h.ok("task.history", json!({"id": child_id})).await;
        assert!(
            history
                .to_string()
                .contains("token:tk_0123456789abcdef0123456789abcdef"),
            "{history}"
        );
    }
}

#[test]
fn a_disk_that_was_full_brings_no_revoked_token_back() {
    let dir = tempfile::tempdir().unwrap();
    let (file, before) = (dir.path().join("tokens.json"), dir.path().join("before"));
    let s = store(&dir, Clock::fixed(0));
    let (old, old_bearer) = s.create(new(true, None, 1));
    // A directory in its place refuses the write, as a full disk would.
    std::fs::rename(&file, &before).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert!(s.revoke(&old.id));
    let (_, bearer) = s.create(new(false, None, 1));
    std::fs::remove_dir(&file).unwrap();
    std::fs::rename(&before, &file).unwrap();
    crate::files::settle(dir.path());
    let next = store(&dir, Clock::fixed(0));
    assert!(next.verify_bearer(&old_bearer).is_none());
    assert!(next.verify_bearer(&bearer).is_some());
}
