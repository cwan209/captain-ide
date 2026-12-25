//! The `browser.*` calls: what agents and the person do in a tab.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::cdp::unanswered;
use super::params::{ClickParams, DialogAnswer, UploadParams};
use super::session::{Accept, Control, Session, TabInfo};
use super::{
    Acted, AllowParams, Browser, ConsoleParams, FrameParams, GotoParams, InputParams, OpenParams,
    PressParams, ResizeParams, ShotParams, TabParams, TaskOpt, TaskReq, TypeParams, err, guards,
    host_ask, is_agent, tab_out, taken_over, uploads,
};
use crate::domain::Call;

impl Browser {
    /// Check before Chrome starts: a refused address should not cost a browser.
    fn may_open(&self, call: &Call, root: &str, url: &str) -> Result<(), CaptainError> {
        let ports = self.ports();
        let pre = if is_agent(call) {
            guards::check_agent_url(url, &self.load_allow(root), &ports)
        } else {
            guards::check_user_url(url, &ports)
        };
        pre.map(|_| ()).map_err(|e| {
            let host_refusal = e.0.contains("allowed hosts");
            let ce = err(ErrorCode::Forbidden, e.0);
            if is_agent(call) && host_refusal {
                return ce.with_hint(self.ask_to_allow(call, root, host_ask::refused_host(url)));
            }
            ce
        })
    }

    /// A new tab of the caller's in the tree's browser, for `url` if it may go there.
    pub(super) async fn new_tab(
        &self,
        call: &Call,
        root: &str,
        url: &str,
        front: bool,
    ) -> Result<(Arc<Session>, TabInfo), CaptainError> {
        self.may_open(call, root, url)?;
        let mut s = self.session(root).await?;
        if is_agent(call) && s.control() == Control::User {
            return Err(taken_over());
        }
        // The web panel's Open drives from then on, and the panel has the button that hands back. A
        // real window has none: opening one to look or sign in shut the tree's agents out until
        // Chrome closed.
        if !is_agent(call) && !s.headed && s.set_control(Control::User) {
            self.record(
                call,
                "browser.control_changed",
                root,
                json!({ "control": "user" }),
            );
        }
        let run_id = call.caller.run.as_ref().map(|r| r.id.clone());
        let tab = match s.new_tab(run_id.clone(), front).await {
            // For minutes no new page ran, whoever opened it (guitar site, 12/25).
            Err(e) if unanswered(&e) => {
                if s.is_sick().await {
                    s.give_up();
                    s = self.session(root).await?;
                }
                s.new_tab(run_id, front).await?
            }
            r => r?,
        };
        if is_agent(call) {
            s.mark_agent_action();
        }
        Ok((s, tab))
    }

    pub(super) async fn open(&self, mut p: OpenParams, call: &Call) -> Result<Value, CaptainError> {
        p.url = guards::address(&p.url);
        let root = self.tree_of_call(call, p.task_id.as_deref())?;
        let (s, tab) = self.new_tab(call, &root, &p.url, !is_agent(call)).await?;
        let tab = if p.url == "about:blank" {
            tab
        } else {
            match s.navigate(&tab.id, &p.url).await {
                Ok((url, title)) => TabInfo { url, title, ..tab },
                Err(e) => {
                    let _ = s.close_tab(&tab.id).await;
                    return Err(e);
                }
            }
        };
        self.record(
            call,
            "browser.opened",
            &root,
            json!({ "tabId": tab.id, "url": tab.url }),
        );
        Ok(json!({ "tab": tab_out(&root, tab) }))
    }

    pub(super) async fn list(&self, p: TaskOpt, call: &Call) -> Result<Value, CaptainError> {
        let root = self.tree_of_call(call, p.task_id.as_deref())?;
        let cfg = self.opts.config();
        let running = self.running(&root).await;
        if let Some(s) = &running {
            s.refresh_tabs().await;
        }
        let (state, headed, control, allow, tabs) = match running {
            Some(s) => (
                "running",
                s.headed,
                s.control(),
                s.allow_hosts(),
                s.tabs()
                    .into_iter()
                    .map(|t| tab_out(&root, t))
                    .collect::<Vec<_>>(),
            ),
            None => (
                "stopped",
                self.opts.headed_env.unwrap_or(cfg.headed),
                Control::Agent,
                self.load_allow(&root),
                Vec::new(),
            ),
        };
        Ok(json!({ "session": {
            "rootTaskId": root, "state": state, "headed": headed, "control": control.as_str(),
            "allowHosts": allow, "tabs": tabs,
        }}))
    }

    pub(super) async fn snapshot(&self, p: TabParams, call: &Call) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        let (url, title) = s.where_is(&p.tab).await?;
        let (text, refs) = s.snapshot(&p.tab).await?;
        let fenced =
            crate::domains::subscriptions::service::fence(&format!("page {url}"), &text, 120_000);
        Ok(json!({ "url": url, "title": title, "text": fenced, "refs": refs }))
    }

    pub(super) async fn screenshot(
        &self,
        p: ShotParams,
        call: &Call,
    ) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        let path = self.shot_path(call, &p.tab, p.out.as_deref())?;
        let bytes = s.screenshot(&p.tab, p.full_page.unwrap_or(false)).await?;
        Self::write_png(&path, &bytes)?;
        let (url, _) = s.where_is(&p.tab).await?;
        Ok(json!({ "path": path.display().to_string(), "url": url, "bytes": bytes.len() }))
    }

    pub(super) fn acted(
        &self,
        call: &Call,
        s: &Session,
        tab: &str,
        action: &str,
        at: (String, String),
    ) -> Value {
        self.acted_with(call, s, tab, action, at, json!({}))
    }

    /// With `more` in the event.
    pub(super) fn acted_with(
        &self,
        call: &Call,
        s: &Session,
        tab: &str,
        action: &str,
        (url, title): (String, String),
        mut more: Value,
    ) -> Value {
        more["tabId"] = json!(tab);
        more["action"] = json!(action);
        more["url"] = json!(url);
        self.record(call, "browser.acted", &s.root, more);
        serde_json::to_value(Acted { url, title }).unwrap_or(Value::Null)
    }

    pub(super) async fn click(&self, p: ClickParams, call: &Call) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        self.agent_may_act(call, &s, &p.tab).await?;
        let accept = if p.dialog == Some(DialogAnswer::Accept) {
            Self::on_this_machine(call, &s, &p.tab, "answer OK").await?;
            Some(if is_agent(call) {
                Accept::Local
            } else {
                Accept::Any
            })
        } else {
            None
        };
        let asked = s.click(&p.tab, &p.r, accept, is_agent(call)).await?;
        let at = s.where_is(&p.tab).await?;
        let mut out = self.acted(call, &s, &p.tab, "click", at);
        if let Some(d) = asked {
            let answer = if d.ok { "accept" } else { "cancel" };
            out["dialog"] = json!({ "kind": d.kind, "answer": answer });
        }
        Ok(out)
    }

    /// OK to a question and files are for the app the agent works on: on a site it may merely use,
    /// OK could delete something real, and a file would leave this machine.
    async fn on_this_machine(
        call: &Call,
        s: &Session,
        tab: &str,
        what: &str,
    ) -> Result<(), CaptainError> {
        if !is_agent(call) || guards::is_local(&s.where_is(tab).await?.0) {
            return Ok(());
        }
        Err(err(
            ErrorCode::Forbidden,
            format!("agents {what} only on localhost pages"),
        )
        .with_hint("ask the person to do this step in the browser window"))
    }

    pub(super) async fn upload(&self, p: UploadParams, call: &Call) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        self.agent_may_act(call, &s, &p.tab).await?;
        Self::on_this_machine(call, &s, &p.tab, "choose files").await?;
        let root = match &call.caller.run {
            Some(run) if is_agent(call) && run.task_id.is_some() => {
                let cwd = self.store.query(|c| c.run_get(&run.id))?.run.cwd;
                Some(PathBuf::from(cwd))
            }
            _ if is_agent(call) => {
                return Err(err(
                    ErrorCode::Forbidden,
                    "only an agent of a task may choose files",
                ));
            }
            _ => None,
        };
        let to = s.uploads_dir();
        let files = tokio::task::spawn_blocking(move || {
            uploads::copy(root.as_deref(), &p.files, &to).map(|files| (files, p.tab, p.r))
        })
        .await
        .map_err(|e| err(ErrorCode::Internal, e.to_string()))?;
        let (files, tab, r) = files?;
        s.upload(&tab, &r, &files, is_agent(call)).await?;
        let at = s.where_is(&tab).await?;
        Ok(self.acted(call, &s, &tab, "upload", at))
    }

    pub(super) async fn type_text(
        &self,
        p: TypeParams,
        call: &Call,
    ) -> Result<Value, CaptainError> {
        if p.text.contains("{{secret:") {
            return Err(err(
                ErrorCode::Forbidden,
                "the shared browser never fills in secrets",
            )
            .with_hint("ask the person to sign in themselves (capi browser takeover)"));
        }
        let s = self.tab_session(call, &p.tab).await?;
        self.agent_may_act(call, &s, &p.tab).await?;
        s.type_text(&p.tab, &p.r, &p.text, p.submit.unwrap_or(false))
            .await?;
        let at = s.where_is(&p.tab).await?;
        Ok(self.acted(call, &s, &p.tab, "type", at))
    }

    pub(super) async fn press(&self, p: PressParams, call: &Call) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        self.agent_may_act(call, &s, &p.tab).await?;
        s.press(&p.tab, &p.key, p.shift.unwrap_or(false)).await?;
        let at = s.where_is(&p.tab).await?;
        Ok(self.acted(call, &s, &p.tab, "press", at))
    }

    pub(super) async fn resize(&self, p: ResizeParams, call: &Call) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        self.agent_may_act(call, &s, &p.tab).await?;
        s.resize(&p.tab, p.width, p.height).await?;
        let at = s.where_is(&p.tab).await?;
        Ok(self.acted(call, &s, &p.tab, "resize", at))
    }

    pub(super) async fn goto(&self, mut p: GotoParams, call: &Call) -> Result<Value, CaptainError> {
        p.url = guards::address(&p.url);
        let s = self.tab_session(call, &p.tab).await?;
        self.check_url(call, &s, &p.url)?;
        self.agent_may_act_control(call, &s)?;
        let at = s.navigate(&p.tab, &p.url).await?;
        Ok(self.acted(call, &s, &p.tab, "goto", at))
    }

    /// goto and back check their target, not the page they leave.
    pub(super) fn agent_may_act_control(
        &self,
        call: &Call,
        s: &Session,
    ) -> Result<(), CaptainError> {
        if is_agent(call) {
            if s.control() == Control::User {
                return Err(taken_over());
            }
            s.mark_agent_action();
        } else if s.set_control(Control::User) {
            self.record(
                call,
                "browser.control_changed",
                &s.root,
                json!({ "control": "user" }),
            );
        }
        Ok(())
    }

    pub(super) async fn back(&self, p: TabParams, call: &Call) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        self.agent_may_act_control(call, &s)?;
        let agent = is_agent(call);
        let allow = s.allow_hosts();
        let ports = s.ports().to_vec();
        let at = s
            .back(&p.tab, |url| {
                let r = if agent {
                    guards::check_agent_url(url, &allow, &ports)
                } else {
                    guards::check_user_url(url, &ports)
                };
                r.map(|_| ()).map_err(|e| err(ErrorCode::Forbidden, e.0))
            })
            .await?;
        Ok(self.acted(call, &s, &p.tab, "back", at))
    }

    pub(super) async fn reload(&self, p: TabParams, call: &Call) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        self.agent_may_act(call, &s, &p.tab).await?;
        let at = s.reload(&p.tab).await?;
        Ok(self.acted(call, &s, &p.tab, "reload", at))
    }

    pub(super) async fn close(&self, p: TabParams, call: &Call) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        if is_agent(call) && s.control() == Control::User {
            return Err(taken_over());
        }
        let closed = s.close_tab(&p.tab).await?;
        self.record(call, "browser.closed", &s.root, json!({ "tabId": p.tab }));
        Ok(json!({ "closed": closed }))
    }

    pub(super) async fn console(
        &self,
        p: ConsoleParams,
        call: &Call,
    ) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        let (url, _) = s.where_is(&p.tab).await?;
        let (items, next) = s
            .console(&p.tab, p.since)
            .ok_or_else(|| err(ErrorCode::NotFound, format!("no browser tab {}", p.tab)))?;
        let source = format!("console of {url}");
        let entries: Vec<Value> = items
            .into_iter()
            .map(|e| {
                json!({ "seq": e.seq, "level": e.level, "at": e.at,
                    "text": crate::domains::subscriptions::service::fence(&source, &e.text, 4000) })
            })
            .collect();
        Ok(json!({ "entries": entries, "next": next }))
    }

    pub(super) async fn allow(&self, p: AllowParams, call: &Call) -> Result<Value, CaptainError> {
        let root = self.root_of(&p.task_id)?;
        let host = guards::normalize_host(&p.host);
        let mut hosts = match self.running(&root).await {
            Some(s) => s.allow_hosts(),
            None => self.load_allow(&root),
        };
        if p.remove.unwrap_or(false) {
            hosts.retain(|h| *h != host);
        } else if !hosts.contains(&host) {
            hosts.push(host);
        }
        self.save_allow(&root, &hosts)?;
        if let Some(s) = self.running(&root).await {
            s.set_allow_hosts(hosts.clone());
        }
        self.record(
            call,
            "browser.hosts_changed",
            &root,
            json!({ "allowHosts": hosts }),
        );
        Ok(json!({ "allowHosts": hosts }))
    }

    pub(super) async fn set_control(
        &self,
        p: TaskReq,
        call: &Call,
        c: Control,
    ) -> Result<Value, CaptainError> {
        let root = self.root_of(&p.task_id)?;
        let s = self
            .running(&root)
            .await
            .ok_or_else(|| err(ErrorCode::Conflict, "this tree's browser is not running"))?;
        if s.set_control(c) {
            self.record(
                call,
                "browser.control_changed",
                &root,
                json!({ "control": c.as_str() }),
            );
        }
        Ok(json!({ "control": c.as_str() }))
    }

    pub(super) async fn stop_tree(&self, p: TaskReq, _call: &Call) -> Result<Value, CaptainError> {
        let root = self.root_of(&p.task_id)?;
        let s = self.sessions.lock().await.remove(&root);
        let stopped = s.is_some();
        if let Some(s) = s {
            s.stop().await;
        }
        Ok(json!({ "stopped": stopped }))
    }

    pub(super) async fn frame(&self, p: FrameParams, call: &Call) -> Result<Value, CaptainError> {
        let sess = self.tab_session(call, &p.tab).await?;
        let got = sess
            .frame(&p.tab, p.after.unwrap_or(0), Duration::ZERO)
            .await?;
        let tab = sess.tab(&p.tab)?;
        let (seq, data, width, height) = match got {
            Some(frame) => (
                frame.seq,
                frame.data.as_str().to_owned(),
                frame.width,
                frame.height,
            ),
            None => (p.after.unwrap_or(0), String::new(), 0.0, 0.0),
        };
        Ok(json!({
            "seq": seq, "data": data, "width": width, "height": height, "url": tab.url, "title": tab.title,
            "control": sess.control().as_str(), "agentActing": sess.agent_acting(),
        }))
    }

    pub(super) async fn input(&self, p: InputParams, call: &Call) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        if s.set_control(Control::User) {
            self.record(
                call,
                "browser.control_changed",
                &s.root,
                json!({ "control": "user" }),
            );
        }
        s.input(&p.tab, &p.event).await?;
        Ok(json!({ "control": "user" }))
    }
}
