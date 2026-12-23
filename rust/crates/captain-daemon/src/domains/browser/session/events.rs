//! What Chrome reports: tabs that open and close, requests to decide on, console lines.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::broadcast;

use super::{CONSOLE_KEEP, ConsoleEntry, Control, Frame, Session, Tab, guards, new_tab_id};
use crate::domains::browser::cdp::{Cdp, CdpEvent};

pub(super) fn console_line(method: &str, p: &Value) -> Option<(String, String)> {
    match method {
        "Runtime.consoleAPICalled" => {
            let level = p
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("log")
                .to_owned();
            let text = p
                .get("args")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|a| {
                    a.get("value")
                        .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
                        .or_else(|| {
                            a.get("description")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                        })
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>()
                .join(" ");
            Some((level, text))
        }
        "Runtime.exceptionThrown" => {
            let d = p.get("exceptionDetails")?;
            let text = d
                .get("exception")
                .and_then(|e| e.get("description"))
                .and_then(Value::as_str)
                .or_else(|| d.get("text").and_then(Value::as_str))
                .unwrap_or("exception")
                .to_owned();
            Some(("error".into(), text))
        }
        "Log.entryAdded" => {
            let e = p.get("entry")?;
            // Console messages arrive twice otherwise (Runtime and Log).
            if e.get("source").and_then(Value::as_str) == Some("console-api") {
                return None;
            }
            let level = e
                .get("level")
                .and_then(Value::as_str)
                .unwrap_or("info")
                .to_owned();
            let mut text = e
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if let Some(u) = e.get("url").and_then(Value::as_str) {
                text = format!("{text} ({u})");
            }
            Some((level, text))
        }
        _ => None,
    }
}

/// What a paused page or iframe gets before it runs.
async fn prepare_page(cdp: &Cdp, kind: &str, headed: bool, s: Option<&str>) {
    if !matches!(kind, "page" | "iframe") {
        return;
    }
    let attach = json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true });
    let _ = cdp.call("Target.setAutoAttach", attach, s).await;
    for domain in ["Page.enable", "Runtime.enable", "Log.enable"] {
        let _ = cdp.call(domain, json!({}), s).await;
    }
    if kind == "page" && headed {
        // A tab behind another one, or a window without focus, still draws and takes input at full
        // speed: a click in a background tab took 5 s (Mac mini 12/22).
        let on = json!({ "enabled": true });
        let _ = cdp.call("Emulation.setFocusEmulationEnabled", on, s).await;
    }
}

pub(super) async fn event_loop(
    me: std::sync::Weak<Session>,
    mut rx: broadcast::Receiver<CdpEvent>,
) {
    loop {
        let ev = match rx.recv().await {
            Ok(ev) => ev,
            Err(broadcast::error::RecvError::Lagged(n)) => {
                tracing::warn!(skipped = n, "browser events lagged");
                continue;
            }
            Err(broadcast::error::RecvError::Closed) => break,
        };
        let Some(s) = me.upgrade() else { break };
        if ev.method != "Fetch.requestPaused" {
            tracing::debug!(method = %ev.method, session = ?ev.session, "browser event");
        }
        if ev.method == "Captain.closed" {
            s.changed.notify_waiters();
            break;
        }
        s.on_event(&ev);
    }
}

impl Session {
    /// Decide one paused request: Captain's ports never; a top-level page load while agents drive
    /// only to hosts they may act on.
    fn decide(&self, ev: &CdpEvent) {
        let Some(session) = ev.session.as_deref() else {
            return;
        };
        let p = &ev.params;
        let Some(request_id) = p.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let url = p
            .get("request")
            .and_then(|r| r.get("url"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let mut refusal = guards::check_request(url, &self.ports).err();
        if refusal.is_none() && p.get("resourceType").and_then(Value::as_str) == Some("Document") {
            let s = self.lock();
            let frame = p.get("frameId").and_then(Value::as_str).unwrap_or("");
            let top = s
                .tabs
                .values()
                .any(|t| t.session == session && t.target_id == frame);
            if top && s.control == Control::Agent {
                refusal = guards::check_agent_url(url, &s.allow, &self.ports).err();
            }
        }
        match refusal {
            Some(r) => {
                tracing::info!(root = %self.root, reason = %r.0, "browser request blocked");
                self.cdp.send(
                    "Fetch.failRequest",
                    json!({ "requestId": request_id, "errorReason": "BlockedByClient" }),
                    Some(session),
                );
            }
            None => self.cdp.send(
                "Fetch.continueRequest",
                json!({ "requestId": request_id }),
                Some(session),
            ),
        }
    }

    /// Whether an attaching page is Chrome's startup blank arriving after the first `new_tab`
    /// (targets finish attaching in any order). Claims it: the caller closes it instead of adding
    /// a stray "about:blank" tab that the web panel would switch to.
    fn take_late_startup_blank(&self, ti: &Value, target: &str) -> bool {
        let mut st = self.lock();
        let blank = ti.get("url").and_then(Value::as_str).unwrap_or("") == "about:blank";
        let late = !st.fresh && st.startup_blank && blank && !st.claims.contains_key(target);
        if late {
            st.startup_blank = false;
        }
        late
    }

    fn on_attached(self: &Arc<Self>, ev: &CdpEvent) {
        let p = &ev.params;
        let Some(session) = p
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return;
        };
        let ti = p.get("targetInfo").cloned().unwrap_or(Value::Null);
        let kind = ti
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let target = ti
            .get("targetId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let me = Arc::clone(self);
        tokio::spawn(async move {
            let cdp = &me.cdp;
            let s = Some(session.as_str());
            if matches!(
                kind.as_str(),
                "page" | "iframe" | "worker" | "shared_worker" | "service_worker"
            ) && let Err(e) = cdp
                .call(
                    "Fetch.enable",
                    json!({ "patterns": [{ "urlPattern": "*", "requestStage": "Request" }] }),
                    s,
                )
                .await
            {
                // A target that cannot be guarded does not run.
                tracing::warn!(kind, error = %e, "browser target without interception: closing it");
                let _ = cdp
                    .call("Target.closeTarget", json!({ "targetId": target }), None)
                    .await;
                return;
            }
            prepare_page(cdp, &kind, me.headed, s).await;
            if kind == "page" {
                let late_startup_blank = me.take_late_startup_blank(&ti, &target);
                if late_startup_blank {
                    let _ = cdp
                        .call("Target.closeTarget", json!({ "targetId": target }), None)
                        .await;
                    return;
                }
                let mut st = me.lock();
                let run_id = st.claims.get(&target).cloned().flatten();
                let id = new_tab_id();
                st.tabs.insert(
                    id.clone(),
                    Tab {
                        id,
                        target_id: target.clone(),
                        session: session.clone(),
                        run_id,
                        url: ti
                            .get("url")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                        title: ti
                            .get("title")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                        opened_at: (me.now_iso)(),
                        refs: HashMap::new(),
                        console: VecDeque::new(),
                        console_seq: 0,
                        frame: None,
                        frame_seq: 0,
                        screencast: false,
                        viewed_at: Instant::now()
                            .checked_sub(Duration::from_secs(3600))
                            .unwrap_or_else(Instant::now),
                    },
                );
                drop(st);
                me.changed.notify_waiters();
            }
            let _ = cdp
                .call("Runtime.runIfWaitingForDebugger", json!({}), s)
                .await;
        });
    }

    fn on_event(self: &Arc<Self>, ev: &CdpEvent) {
        match ev.method.as_str() {
            "Fetch.requestPaused" => self.decide(ev),
            "Target.attachedToTarget" => self.on_attached(ev),
            "Target.detachedFromTarget" => {
                if let Some(sid) = ev.params.get("sessionId").and_then(Value::as_str) {
                    self.lock().tabs.retain(|_, t| t.session != sid);
                    self.changed.notify_waiters();
                }
            }
            "Target.targetDestroyed" => {
                if let Some(tid) = ev.params.get("targetId").and_then(Value::as_str) {
                    self.lock().tabs.retain(|_, t| t.target_id != tid);
                    self.changed.notify_waiters();
                }
            }
            "Target.targetInfoChanged" => {
                let ti = ev.params.get("targetInfo").cloned().unwrap_or(Value::Null);
                let tid = ti.get("targetId").and_then(Value::as_str).unwrap_or("");
                let mut s = self.lock();
                if let Some(t) = s.tabs.values_mut().find(|t| t.target_id == tid) {
                    ti.get("url")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .clone_into(&mut t.url);
                    ti.get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .clone_into(&mut t.title);
                }
            }
            "Runtime.consoleAPICalled" | "Runtime.exceptionThrown" | "Log.entryAdded" => {
                if let (Some(sid), Some((level, text))) =
                    (ev.session.as_deref(), console_line(&ev.method, &ev.params))
                {
                    let now = (self.now_iso)();
                    let mut s = self.lock();
                    if let Some(t) = s.tabs.values_mut().find(|t| t.session == sid) {
                        t.console_seq += 1;
                        t.console.push_back(ConsoleEntry {
                            seq: t.console_seq,
                            level,
                            text,
                            at: now,
                        });
                        while t.console.len() > CONSOLE_KEEP {
                            t.console.pop_front();
                        }
                    }
                }
            }
            "Page.screencastFrame" => {
                let Some(sid) = ev.session.as_deref() else {
                    return;
                };
                if let Some(n) = ev.params.get("sessionId") {
                    self.cdp.send(
                        "Page.screencastFrameAck",
                        json!({ "sessionId": n }),
                        Some(sid),
                    );
                }
                let data = ev
                    .params
                    .get("data")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let meta = ev.params.get("metadata").cloned().unwrap_or(Value::Null);
                let mut s = self.lock();
                if let Some(t) = s.tabs.values_mut().find(|t| t.session == sid) {
                    t.frame_seq += 1;
                    let seq = t.frame_seq;
                    t.frame = Some(Frame {
                        seq,
                        data: Arc::new(data),
                        width: meta
                            .get("deviceWidth")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0),
                        height: meta
                            .get("deviceHeight")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0),
                    });
                }
                drop(s);
                self.changed.notify_waiters();
            }
            _ => {}
        }
    }
}
