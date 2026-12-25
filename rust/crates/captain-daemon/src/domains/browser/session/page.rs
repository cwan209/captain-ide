//! What a session does in one tab: go somewhere, read it, click, type, show it.

use std::time::{Duration, Instant};

use base64::Engine;
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::element::gone_or;
use super::{Accept, Answered, ConsoleEntry, Frame, LOAD_WAIT, Session, blocked_or, err, snapshot};

/// A picture is there well within this, also of a long page; one that is not may never come.
const DRAWS_WITHIN: Duration = Duration::from_secs(5);

/// How long a click that expects a question waits for it.
const ASKS_WITHIN: Duration = Duration::from_secs(3);

/// Shift in a CDP key event's `modifiers`.
const SHIFT: u8 = 8;
/// The key of the system's shortcuts there: ⌘ or Ctrl.
const COMMAND: u8 = if cfg!(target_os = "macos") { 4 } else { 2 };

/// `(code, windowsVirtualKeyCode, text)` for keys that are not plain text.
fn special_key(key: &str) -> Option<(&'static str, i32, &'static str)> {
    Some(match key {
        "Enter" => ("Enter", 13, "\r"),
        "Space" => ("Space", 32, " "),
        "Backspace" => ("Backspace", 8, ""),
        "Tab" => ("Tab", 9, ""),
        "Escape" => ("Escape", 27, ""),
        "Delete" => ("Delete", 46, ""),
        "ArrowLeft" => ("ArrowLeft", 37, ""),
        "ArrowUp" => ("ArrowUp", 38, ""),
        "ArrowRight" => ("ArrowRight", 39, ""),
        "ArrowDown" => ("ArrowDown", 40, ""),
        "Home" => ("Home", 36, ""),
        "End" => ("End", 35, ""),
        "PageUp" => ("PageUp", 33, ""),
        "PageDown" => ("PageDown", 34, ""),
        _ => return None,
    })
}

impl Session {
    async fn eval(&self, session: &str, expr: &str) -> Result<Value, CaptainError> {
        let r = self
            .until_dialog(
                "Runtime.evaluate",
                json!({ "expression": expr, "returnByValue": true }),
                Some(session),
            )
            .await?;
        Ok(r.get("result")
            .and_then(|r| r.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    /// Wait until the document is loaded (or the wait runs out: a slow page still answers).
    pub(super) async fn settle(&self, session: &str, first: Duration) {
        tokio::time::sleep(first).await;
        let deadline = Instant::now() + LOAD_WAIT;
        while Instant::now() < deadline && !self.in_dialog(session) {
            match self.eval(session, "document.readyState").await {
                Ok(Value::String(s)) if s == "complete" => return,
                Err(_) => return,
                _ => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    }

    /// Current URL and title, straight from Chrome.
    pub async fn where_is(&self, id: &str) -> Result<(String, String), CaptainError> {
        let (session, target) = self.tab_session(id)?;
        self.not_crashed(&session)?;
        let r = self
            .cdp
            .call("Target.getTargetInfo", json!({ "targetId": target }), None)
            .await?;
        let ti = r.get("targetInfo").cloned().unwrap_or(Value::Null);
        let url = ti
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let title = ti
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if let Some(t) = self.lock().tabs.get_mut(id) {
            t.url.clone_from(&url);
            t.title.clone_from(&title);
        }
        Ok((url, title))
    }

    pub async fn navigate(&self, id: &str, url: &str) -> Result<(String, String), CaptainError> {
        self.revive(id);
        let (session, _) = self.ready(id)?;
        self.unstick(id, &session).await;
        let r = self
            .until_dialog("Page.navigate", json!({ "url": url }), Some(&session))
            .await?;
        // The page may ask whether to leave it.
        self.ready(id)?;
        if let Some(e) = r.get("errorText").and_then(Value::as_str) {
            return Err(blocked_or(e, url));
        }
        self.settle(&session, Duration::from_millis(50)).await;
        self.where_is(id).await
    }

    pub async fn back(
        &self,
        id: &str,
        check: impl Fn(&str) -> Result<(), CaptainError>,
    ) -> Result<(String, String), CaptainError> {
        let (session, _) = self.ready(id)?;
        let h = self
            .cdp
            .call("Page.getNavigationHistory", json!({}), Some(&session))
            .await?;
        let idx = h.get("currentIndex").and_then(Value::as_i64).unwrap_or(0);
        let entries = h
            .get("entries")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let Some(prev) = usize::try_from(idx - 1).ok().and_then(|i| entries.get(i)) else {
            return Err(err(ErrorCode::Conflict, "nothing to go back to"));
        };
        check(prev.get("url").and_then(Value::as_str).unwrap_or(""))?;
        let entry = prev.get("id").cloned().unwrap_or(Value::Null);
        self.until_dialog(
            "Page.navigateToHistoryEntry",
            json!({ "entryId": entry }),
            Some(&session),
        )
        .await?;
        self.ready(id)?;
        self.settle(&session, Duration::from_millis(100)).await;
        self.loaded(&session).await?;
        self.where_is(id).await
    }

    /// An error when Chrome shows its own page because the real one did not come: only
    /// `Page.navigate` says so by itself.
    async fn loaded(&self, session: &str) -> Result<(), CaptainError> {
        let tree = self
            .cdp
            .call("Page.getFrameTree", json!({}), Some(session))
            .await?;
        match tree
            .pointer("/frameTree/frame/unreachableUrl")
            .and_then(Value::as_str)
        {
            Some(url) if !url.is_empty() => Err(err(
                ErrorCode::Conflict,
                format!("{url} did not load: the snapshot shows why"),
            )),
            _ => Ok(()),
        }
    }

    pub async fn reload(&self, id: &str) -> Result<(String, String), CaptainError> {
        self.revive(id);
        let (session, _) = self.ready(id)?;
        self.unstick(id, &session).await;
        self.until_dialog("Page.reload", json!({}), Some(&session))
            .await?;
        self.ready(id)?;
        self.settle(&session, Duration::from_millis(100)).await;
        self.loaded(&session).await?;
        self.where_is(id).await
    }

    pub async fn snapshot(&self, id: &str) -> Result<(String, usize), CaptainError> {
        let (session, _) = self.ready(id)?;
        let nodes = self.ax_nodes(&session).await?;
        let snap = snapshot::render(&nodes, &self.hands_on(&session).await);
        let n = snap.refs.len();
        if let Some(t) = self.lock().tabs.get_mut(id) {
            t.refs = snap.refs;
            t.named = snap.named;
        }
        Ok((snap.text, n))
    }

    /// What has a ref now, by the name a person reads.
    pub async fn named(&self, id: &str) -> Result<Vec<snapshot::Named>, CaptainError> {
        self.snapshot(id).await?;
        let s = self.lock();
        Ok(s.tabs.get(id).map(|t| t.named.clone()).unwrap_or_default())
    }

    pub(super) fn backend_of(&self, id: &str, r: &str) -> Result<(String, i64), CaptainError> {
        self.ready(id)?;
        let s = self.lock();
        let t = s
            .tabs
            .get(id)
            .ok_or_else(|| err(ErrorCode::NotFound, format!("no browser tab {id}")))?;
        let n: u32 = r.trim_start_matches('e').parse().unwrap_or(0);
        let node = t.refs.get(&n).copied().ok_or_else(|| {
            err(
                ErrorCode::NotFound,
                format!("no ref {r} in {id}'s latest snapshot"),
            )
            .with_hint("refs change when the page does: run capi browser snapshot again")
        })?;
        Ok((t.session.clone(), node))
    }

    /// The middle of the element, in the page's window.
    async fn center(&self, session: &str, node: i64, r: &str) -> Result<(f64, f64), CaptainError> {
        let q = self
            .cdp
            .call(
                "DOM.getContentQuads",
                json!({ "backendNodeId": node }),
                Some(session),
            )
            .await
            .map_err(|e| gone_or(e, r))?;
        let quad: Vec<f64> = q
            .pointer("/quads/0")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_f64).collect())
            .unwrap_or_default();
        if quad.len() < 8 {
            return Err(err(
                ErrorCode::Conflict,
                format!("{r} is not visible on the page"),
            ));
        }
        Ok((
            (quad[0] + quad[2] + quad[4] + quad[6]) / 4.0,
            (quad[1] + quad[3] + quad[5] + quad[7]) / 4.0,
        ))
    }

    async fn mouse(
        &self,
        session: &str,
        what: &str,
        (x, y): (f64, f64),
    ) -> Result<(), CaptainError> {
        let moved = what == "mouseMoved";
        let button = if moved { "none" } else { "left" };
        self.until_dialog(
            "Input.dispatchMouseEvent",
            json!({ "type": what, "x": x, "y": y, "button": button, "clickCount": i32::from(!moved) }),
            Some(session),
        )
        .await?;
        Ok(())
    }

    /// Clicks as an agent or the person asked. With `accept`, the page's next question gets OK. What
    /// it asked, if it did, and how that was answered.
    pub async fn click(
        &self,
        id: &str,
        r: &str,
        accept: Option<Accept>,
        agent: bool,
    ) -> Result<Option<Answered>, CaptainError> {
        let (session, node) = self.backend_of(id, r)?;
        self.expect(id, accept);
        self.forget_outside(id);
        if agent {
            self.catch_choosers(id, &session, true);
        }
        let clicked = self.click_at(&session, node, r).await;
        if clicked.is_ok() && accept.is_some() {
            self.wait_for_question(id).await;
        }
        let wants_files = self.chooser(id).is_some();
        if agent {
            self.catch_choosers(id, &session, false);
        }
        let answered = self.answered(id);
        self.expect(id, None);
        clicked?;
        self.went_outside(id, r)?;
        if wants_files {
            return Err(err(ErrorCode::Conflict, format!("{r} asks for files"))
                .with_hint("capi browser upload <tab> <ref> --files <path> chooses them"));
        }
        Ok(answered)
    }

    /// A page may ask only once its server answered.
    async fn wait_for_question(&self, id: &str) {
        let deadline = Instant::now() + ASKS_WITHIN;
        while self.answered(id).is_none() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub(super) async fn click_at(
        &self,
        session: &str,
        node: i64,
        r: &str,
    ) -> Result<(), CaptainError> {
        let _ = self
            .cdp
            .call(
                "DOM.scrollIntoViewIfNeeded",
                json!({ "backendNodeId": node }),
                Some(session),
            )
            .await;
        if self.before_click(session, node, r).await? {
            return Ok(());
        }
        let mut at = self.center(session, node, r).await?;
        self.mouse(session, "mouseMoved", at).await?;
        // Moving there can move it: a menu that was open under the mouse closes, and the press
        // landed beside the button (exploratory test 12/23).
        for _ in 0..5 {
            let now = self.center(session, node, r).await?;
            if (now.0 - at.0).abs() < 1.0 && (now.1 - at.1).abs() < 1.0 {
                break;
            }
            at = now;
            self.mouse(session, "mouseMoved", at).await?;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.mouse(session, "mousePressed", at).await?;
        self.mouse(session, "mouseReleased", at).await?;
        self.settle(session, Duration::from_millis(300)).await;
        Ok(())
    }

    pub async fn type_text(
        &self,
        id: &str,
        r: &str,
        text: &str,
        submit: bool,
    ) -> Result<(), CaptainError> {
        let (session, node) = self.backend_of(id, r)?;
        if !self.before_typing(&session, node, r, text).await? {
            if self.keeps_own_text(&session, node, r).await? {
                self.select_all(&session).await?;
            }
            if text.is_empty() {
                self.key(&session, "Backspace").await?;
            } else if self.by_keys(&session, node, r, text).await? {
                for c in text.chars() {
                    self.character(&session, c).await?;
                }
            } else {
                self.until_dialog("Input.insertText", json!({ "text": text }), Some(&session))
                    .await?;
            }
        }
        if submit {
            self.key(&session, "Enter").await?;
            self.settle(&session, Duration::from_millis(300)).await;
        }
        Ok(())
    }

    pub async fn press(&self, id: &str, key: &str, shift: bool) -> Result<(), CaptainError> {
        if special_key(key).is_none() {
            return Err(err(ErrorCode::Validation, format!("no key named {key}")));
        }
        let (session, _) = self.ready(id)?;
        // OK is for what a click opens, not for what this key does meanwhile.
        self.expect(id, None);
        self.key_with(&session, key, if shift { SHIFT } else { 0 })
            .await?;
        self.settle(&session, Duration::from_millis(300)).await;
        Ok(())
    }

    pub async fn resize(&self, id: &str, width: u32, height: u32) -> Result<(), CaptainError> {
        let (session, _) = self.ready(id)?;
        self.until_dialog(
            "Emulation.setDeviceMetricsOverride",
            json!({ "width": width, "height": height, "deviceScaleFactor": 0, "mobile": false }),
            Some(&session),
        )
        .await?;
        self.settle(&session, Duration::from_millis(300)).await;
        Ok(())
    }

    async fn select_all(&self, session: &str) -> Result<(), CaptainError> {
        for kind in ["rawKeyDown", "keyUp"] {
            let key = json!({ "type": kind, "key": "a", "code": "KeyA", "windowsVirtualKeyCode": 65, "modifiers": COMMAND });
            self.until_dialog("Input.dispatchKeyEvent", key, Some(session))
                .await?;
        }
        Ok(())
    }

    async fn character(&self, session: &str, c: char) -> Result<(), CaptainError> {
        let mut key = json!({ "type": "keyDown", "key": c, "text": c });
        if c.is_ascii_alphanumeric() {
            let up = c.to_ascii_uppercase();
            let of = if c.is_ascii_digit() { "Digit" } else { "Key" };
            key["code"] = json!(format!("{of}{up}"));
            key["windowsVirtualKeyCode"] = json!(u32::from(up));
        }
        self.until_dialog("Input.dispatchKeyEvent", key.clone(), Some(session))
            .await?;
        key["type"] = json!("keyUp");
        self.until_dialog("Input.dispatchKeyEvent", key, Some(session))
            .await?;
        Ok(())
    }

    async fn key(&self, session: &str, key: &str) -> Result<(), CaptainError> {
        self.key_with(session, key, 0).await
    }

    async fn key_with(&self, session: &str, key: &str, mods: u8) -> Result<(), CaptainError> {
        let (code, vk, text) = special_key(key).unwrap_or((key, 0, ""));
        let key = if key == "Space" { " " } else { key };
        let mut down = json!({ "type": if text.is_empty() { "rawKeyDown" } else { "keyDown" }, "key": key, "code": code, "windowsVirtualKeyCode": vk, "modifiers": mods });
        if !text.is_empty() {
            down["text"] = json!(text);
        }
        self.until_dialog("Input.dispatchKeyEvent", down, Some(session))
            .await?;
        self.until_dialog(
            "Input.dispatchKeyEvent",
            json!({ "type": "keyUp", "key": key, "code": code, "windowsVirtualKeyCode": vk, "modifiers": mods }),
            Some(session),
        )
        .await?;
        Ok(())
    }

    async fn capture(&self, session: &str, p: Value) -> Result<Vec<u8>, CaptainError> {
        let r = self.captured(session, &p).await?;
        let data = r.get("data").and_then(Value::as_str).unwrap_or("");
        base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|e| err(ErrorCode::Internal, format!("screenshot: {e}")))
    }

    /// Without a window, Chrome draws the front tab only: a picture of another one never came. The
    /// front is one for all tabs, so pictures wait for each other, and one whose tab went behind
    /// meanwhile (a link opened a tab) is taken again.
    async fn captured(&self, session: &str, p: &Value) -> Result<Value, CaptainError> {
        let take = || {
            self.cdp
                .call("Page.captureScreenshot", p.clone(), Some(session))
        };
        if self.headed {
            self.drawing(session)?;
        }
        // A window's picture sometimes never came, and the next one at once.
        let front = || {
            if !self.headed {
                self.cdp.send("Page.bringToFront", json!({}), Some(session));
            }
        };
        let _one = if self.headed {
            None
        } else {
            Some(self.front.lock().await)
        };
        for _ in 0..2 {
            front();
            if let Ok(r) = tokio::time::timeout(DRAWS_WITHIN, take()).await {
                return r;
            }
        }
        front();
        take().await
    }

    pub async fn screenshot(&self, id: &str, full_page: bool) -> Result<Vec<u8>, CaptainError> {
        let (session, _) = self.ready(id)?;
        let p = json!({ "format": "png", "captureBeyondViewport": full_page });
        self.capture(&session, p).await
    }

    /// A part of the page, `clip` in its own coordinates.
    pub(super) async fn picture_of(
        &self,
        session: &str,
        clip: Value,
    ) -> Result<Vec<u8>, CaptainError> {
        let p = json!({ "format": "png", "captureBeyondViewport": true, "clip": clip });
        self.capture(session, p).await
    }

    /// Without `since`, what the page there now said: after a fix and a reload the error of before
    /// still stood there (real Claude, 12/25).
    #[must_use]
    pub fn console(&self, id: &str, since: Option<u64>) -> Option<(Vec<ConsoleEntry>, u64)> {
        let s = self.lock();
        let t = s.tabs.get(id)?;
        let items: Vec<ConsoleEntry> = t
            .console
            .iter()
            .filter(|e| e.seq > since.unwrap_or(t.console_before))
            .cloned()
            .collect();
        Some((items, t.console_seq))
    }

    /// Has Chrome draw a tab for a while, also behind another one, until `stop_unwatched`. In a
    /// window it stops drawing such a tab: a picture took 6 s, or never came.
    fn drawing(&self, session: &str) -> Result<(), CaptainError> {
        let mut s = self.lock();
        let t = s
            .tabs
            .values_mut()
            .find(|t| t.session == session)
            .ok_or_else(|| err(ErrorCode::NotFound, "the browser tab is closed"))?;
        t.viewed_at = Instant::now();
        if !t.screencast {
            t.screencast = true;
            // Sent under the lock: a stop that comes later is sent later too.
            let p = json!({ "format": "jpeg", "quality": 70, "maxWidth": 1600, "maxHeight": 1200, "everyNthFrame": 1 });
            self.cdp.send("Page.startScreencast", p, Some(session));
        }
        Ok(())
    }

    /// The newest frame after `after`, waiting up to `wait` for one; starts the screencast.
    pub async fn frame(
        &self,
        id: &str,
        after: u64,
        wait: Duration,
    ) -> Result<Option<Frame>, CaptainError> {
        let (session, _) = self.tab_session(id)?;
        self.drawing(&session)?;
        let deadline = Instant::now() + wait;
        loop {
            let notified = self.changed.notified();
            {
                let s = self.lock();
                let Some(t) = s.tabs.get(id) else {
                    return Err(err(ErrorCode::NotFound, format!("no browser tab {id}")));
                };
                if let Some(f) = &t.frame
                    && f.seq > after
                {
                    return Ok(Some(f.clone()));
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || tokio::time::timeout(left, notified).await.is_err() {
                return Ok(None);
            }
        }
    }

    /// Stop screencasts nobody has looked at for `after`.
    pub fn stop_unwatched(&self, after: Duration) {
        let mut s = self.lock();
        for t in s.tabs.values_mut() {
            if t.screencast && t.viewed_at.elapsed() > after {
                t.screencast = false;
                // The next viewer waits for a fresh frame rather than one from before.
                if let Some(f) = t.frame.take() {
                    t.frame_seq = f.seq;
                }
                self.cdp
                    .send("Page.stopScreencast", json!({}), Some(&t.session));
            }
        }
    }

    /// One input event from the person's panel.
    pub async fn input(&self, id: &str, ev: &Value) -> Result<(), CaptainError> {
        let (session, _) = self.tab_session(id)?;
        let kind = ev.get("kind").and_then(Value::as_str).unwrap_or("");
        let f = |k: &str| ev.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        match kind {
            "mouse" => {
                let mut p = json!({
                    "type": ev.get("type").and_then(Value::as_str).unwrap_or("mouseMoved"),
                    "x": f("x"), "y": f("y"),
                    "button": ev.get("button").and_then(Value::as_str).unwrap_or("none"),
                });
                if let Some(c) = ev.get("clickCount") {
                    p["clickCount"] = c.clone();
                }
                self.until_dialog("Input.dispatchMouseEvent", p, Some(&session))
                    .await?;
            }
            "wheel" => {
                self.until_dialog(
                        "Input.dispatchMouseEvent",
                        json!({ "type": "mouseWheel", "x": f("x"), "y": f("y"), "deltaX": f("deltaX"), "deltaY": f("deltaY") }),
                        Some(&session),
                    )
                    .await?;
            }
            "key" => {
                let key = ev.get("key").and_then(Value::as_str).unwrap_or("");
                let ty = ev.get("type").and_then(Value::as_str).unwrap_or("keyDown");
                let (code, vk, text) = special_key(key).unwrap_or((key, 0, ""));
                let code = ev.get("code").and_then(Value::as_str).unwrap_or(code);
                let mut p = json!({ "key": key, "code": code, "windowsVirtualKeyCode": vk,
                    "modifiers": ev.get("modifiers").cloned().unwrap_or(json!(0)) });
                p["type"] = json!(match (ty, text.is_empty()) {
                    ("keyDown", true) => "rawKeyDown",
                    (t, _) => t,
                });
                if ty == "keyDown" && !text.is_empty() {
                    p["text"] = json!(text);
                }
                self.until_dialog("Input.dispatchKeyEvent", p, Some(&session))
                    .await?;
            }
            "text" => {
                let text = ev.get("text").and_then(Value::as_str).unwrap_or("");
                self.cdp
                    .call("Input.insertText", json!({ "text": text }), Some(&session))
                    .await?;
            }
            _ => return Err(err(ErrorCode::Validation, "unknown input event")),
        }
        Ok(())
    }
}
