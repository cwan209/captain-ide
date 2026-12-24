//! The Claude Code adapter against recorded data: plans (arguments,
//! environment, settings and MCP files byte for byte), message delivery, approval replies,
//! translation of every signal in sequence, and prompt detection. The data was
//! generated from the TS adapter this one replaced (removed 12/23); change it by hand with the code.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use captain_adapters::{
    Adapter, ApprovalDecision, ClaudeCode, Cursor, LaunchPlan, MessageSource, RawSignal,
    RunContext, RunState, ScreenProbe, SpawnSpec,
};
use serde_json::{Value, json};

fn golden() -> Value {
    serde_json::from_str(include_str!("golden/claude-code.json")).unwrap()
}

fn plans(g: &Value) -> Vec<(String, LaunchPlan)> {
    let cc = ClaudeCode::new();
    g["specs"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, spec)| {
            let spec: SpawnSpec =
                serde_json::from_value(spec.clone()).unwrap_or_else(|e| panic!("spec {name}: {e}"));
            (name.clone(), cc.plan(&spec).unwrap())
        })
        .collect()
}

fn plan_named(g: &Value, name: &str) -> LaunchPlan {
    plans(g).into_iter().find(|(n, _)| n == name).unwrap().1
}

/// Rust-only since the TS adapter froze: the shared browser's profiles (`<home>/browser`, §20.4)
/// are closed to agents, `/auto-mode-setup` is off (auto mode, 12/20), so are prompt suggestions,
/// and a run that may not leave its sandbox has a `PreToolUse` hook that refuses extra network hosts. The file tools have one that
/// keeps them out of Captain's folder, and two more files there are closed. The prompts' paragraphs
/// on the browser and on a worker's closing words are tested in `role_prompt.rs`. Taken out of the
/// Rust plan so the rest still matches TS byte for byte.
fn without_rust_only(mut plan: Value) -> Value {
    let is_new = |v: &Value| {
        v.as_str().is_some_and(|s| {
            s.ends_with("/.captain/browser")
                || s.contains("/.captain/browser/**")
                || s.contains("/.captain/tokens.json")
                || s.contains("/.captain/desktop-problem-endpoint.json")
        })
    };
    for a in plan["args"].as_array_mut().into_iter().flatten() {
        let Some(text) = a.as_str().filter(|t| t.contains("`capi browser`")) else {
            continue;
        };
        let kept: Vec<&str> = text
            .split("\n\n")
            .filter(|p| {
                !p.starts_with("You have a browser: ")
                    && !p.starts_with("Workers have a browser ")
                    && !p.starts_with("The message that ends your turn ")
            })
            .collect();
        *a = json!(kept.join("\n\n"));
    }
    for f in plan["setupFiles"].as_array_mut().into_iter().flatten() {
        let Some(text) = f["content"].as_str() else {
            continue;
        };
        let Ok(mut settings) = serde_json::from_str::<Value>(text) else {
            continue;
        };
        if let Some(obj) = settings.as_object_mut() {
            obj.shift_remove("skillOverrides");
            obj.shift_remove("disableAllHooks");
            obj.shift_remove("promptSuggestionEnabled");
        }
        if let Some(Value::String(c)) =
            settings.pointer_mut("/hooks/SessionStart/0/hooks/0/command")
            && let Some(at) = c.find(" --path ")
        {
            c.truncate(at);
        }
        let locked = settings
            .pointer("/hooks/PreToolUse/0/hooks/0/command")
            .and_then(Value::as_str)
            .is_some_and(|c| c.ends_with("--sandbox-locked"));
        if locked && let Some(h) = settings.get_mut("hooks").and_then(Value::as_object_mut) {
            h.shift_remove("PreToolUse");
        }
        if let Some(hooks) = settings
            .pointer_mut("/hooks/PreToolUse")
            .and_then(Value::as_array_mut)
        {
            hooks.retain(|h| {
                h.pointer("/hooks/0/command")
                    .and_then(Value::as_str)
                    .is_none_or(|c| !c.contains(" --keep-out ") && !c.ends_with(" --starts"))
            });
            if hooks.is_empty()
                && let Some(h) = settings.get_mut("hooks").and_then(Value::as_object_mut)
            {
                h.shift_remove("PreToolUse");
            }
        }
        for path in [
            "/sandbox/filesystem/denyRead",
            "/sandbox/filesystem/denyWrite",
            "/permissions/deny",
        ] {
            if let Some(a) = settings.pointer_mut(path).and_then(Value::as_array_mut) {
                a.retain(|v| !is_new(v));
            }
        }
        f["content"] = json!(format!(
            "{}\n",
            serde_json::to_string_pretty(&settings).unwrap()
        ));
    }
    plan
}

#[test]
fn plans_match() {
    let g = golden();
    for (name, plan) in plans(&g) {
        let want = &g["plans"][&name];
        let got = without_rust_only(serde_json::to_value(&plan).unwrap());
        for key in want.as_object().unwrap().keys() {
            assert_eq!(got[key], want[key], "plan {name}: {key}");
        }
        assert_eq!(got, *want, "plan {name}");
    }
}

#[test]
fn too_long_inbox_path_is_refused() {
    let g = golden();
    let mut spec: SpawnSpec = serde_json::from_value(g["specs"]["plainWorker"].clone()).unwrap();
    spec.run_dir = format!("/{}", "d".repeat(100));
    let err = ClaudeCode::new().plan(&spec).unwrap_err();
    assert_eq!(json!(err.0), g["tooLong"]);
}

#[test]
fn sends_match() {
    let g = golden();
    let cc = ClaudeCode::new();
    for name in ["worker", "captain"] {
        let plan = plan_named(&g, name);
        let ctx = RunContext {
            run_id: "r_0123456789abcdef0123456789abcdef",
            state: RunState::Idle,
            plan: &plan,
        };
        let want = &g["sends"][name];
        // Rust only types the person's words; TS fell back to the inbox, which speaks as another
        // session.
        let mut typed = json!([want["user"][0]]);
        // Only Rust takes the whole terminal sequence out, not just its ESC.
        if let Some(Value::String(b)) = typed.pointer_mut("/0/bytes") {
            *b = b.replacen(" [201~ done", "  done", 1);
        }
        let user = cc.send(
            &ctx,
            "hello\nworld \u{1b}[201~ done",
            "m_1",
            MessageSource::User,
        );
        assert_eq!(
            serde_json::to_value(user.unwrap()).unwrap(),
            typed,
            "{name} user"
        );
        let relay = cc.send(&ctx, "[agent] run ended", "m_2", MessageSource::Relay);
        // Only Rust numbers what it relays, so that no two messages are the same.
        let mut relay = serde_json::to_value(relay.unwrap()).unwrap();
        if let Some(Value::String(c)) = relay.pointer_mut("/0/frame/message/content") {
            *c = c.strip_suffix(" #m_2").unwrap().to_owned();
        }
        assert_eq!(relay, want["relay"], "{name} relay");
        assert_eq!(
            serde_json::to_value(cc.interrupt(&ctx)).unwrap(),
            want["interrupt"],
            "{name}"
        );
        assert_eq!(
            serde_json::to_value(cc.exit(&ctx)).unwrap(),
            want["exit"],
            "{name} exit"
        );
    }
    let a = &g["approvals"];
    let reply = |allow, message: Option<&str>| {
        json!(cc.approval_reply(&ApprovalDecision {
            allow,
            message: message.map(str::to_owned)
        }))
    };
    assert_eq!(reply(true, None), a["allow"]);
    assert_eq!(reply(false, None), a["deny"]);
    assert_eq!(reply(false, Some("not now")), a["denyWhy"]);
}

fn raw(v: &Value) -> RawSignal {
    match v["source"].as_str().unwrap() {
        "hook" => RawSignal::Hook {
            name: v["name"].as_str().unwrap().to_owned(),
            data: v["data"].clone(),
        },
        "stream" => RawSignal::Stream {
            data: v["data"].clone(),
        },
        _ => RawSignal::Screen(serde_json::from_value(v["data"].clone()).unwrap()),
    }
}

#[test]
fn translation_matches_in_sequence() {
    let g = golden();
    let cc = ClaudeCode::new();
    let worker = plan_named(&g, "worker");
    let captain = plan_named(&g, "captain");
    for (i, case) in g["translate"].as_array().unwrap().iter().enumerate() {
        let plan = if case["plan"] == "worker" {
            &worker
        } else {
            &captain
        };
        let state: RunState = serde_json::from_value(case["state"].clone()).unwrap();
        let ctx = RunContext {
            run_id: "r_0123456789abcdef0123456789abcdef",
            state,
            plan,
        };
        let got = serde_json::to_value(cc.translate(&raw(&case["raw"]), &ctx)).unwrap();
        let mut want = case["events"].clone();
        // Rust-only: the card for a notebook edit names the file and the cell.
        if case["raw"]["data"]["tool_name"] == "NotebookEdit" {
            want[0]["detail"] =
                json!("NotebookEdit: /n.ipynb\n\nReplaces cell (not named).\n\nprint(1)");
        }
        assert_eq!(got, want, "signal #{i}: {}", case["raw"]);
    }
}

#[test]
fn prompt_detection_matches() {
    let g = golden();
    let cc = ClaudeCode::new();
    for p in g["prompts"].as_array().unwrap() {
        let screen: ScreenProbe = serde_json::from_value(p["screen"].clone()).unwrap();
        assert_eq!(
            json!(cc.is_at_input_prompt(&screen)),
            p["atPrompt"],
            "{}",
            p["screen"]
        );
    }
    // Typing at a prompt the cursor is not on is never "at prompt".
    let off = ScreenProbe {
        lines: vec!["> ".into()],
        cursor: Cursor { row: 5, col: 2 },
        cols: 80,
        rows: 24,
    };
    assert!(!cc.is_at_input_prompt(&off));
}

/// Every run's mcp.json and the database hold run tokens: with Captain's, a worker could act as
/// Captain on the socket. Closed to Bash (denyRead) and to the Read tool.
#[test]
fn other_runs_and_the_database_are_unreadable() {
    let g = golden();
    let mut checked = 0;
    for (name, plan) in plans(&g) {
        let Some(file) = plan
            .setup_files
            .iter()
            .find(|f| f.path.ends_with("/claude-settings.json"))
        else {
            continue;
        };
        let s: Value = serde_json::from_str(&file.content).unwrap();
        let Some(deny_read) = s["sandbox"]["filesystem"]["denyRead"].as_array() else {
            continue;
        };
        let deny = s["permissions"]["deny"].as_array().unwrap();
        let h = "/Users/l/.captain";
        for p in [
            format!("{h}/runs"),
            format!("{h}/captain.db"),
            format!("{h}/captain.db-wal"),
            format!("{h}/spool"),
            format!("{h}/logs"),
            format!("{h}/backups"),
        ] {
            assert!(deny_read.contains(&json!(p)), "{name}: denyRead lacks {p}");
        }
        for rule in [
            format!("Read(/{h}/runs/**)"),
            format!("Read(/{h}/captain.db)"),
            format!("Edit(/{h}/connectors.json)"),
        ] {
            assert!(deny.contains(&json!(rule)), "{name}: deny lacks {rule}");
        }
        checked += 1;
    }
    assert!(checked >= 3, "only {checked} sandboxed plans");
}
