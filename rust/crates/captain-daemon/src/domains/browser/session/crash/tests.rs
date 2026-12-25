use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use captain_protocol::ErrorCode;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::pipe;
use tokio::sync::mpsc;

use super::super::{Control, Session, State, event_loop};
use crate::domains::browser::cdp::{Cdp, Limits, unanswered};

const CRASH: &str = "http://localhost/crash";
/// Its script never ends: the page answers nothing, Chrome itself does.
const HANG: &str = "http://localhost/hang";
/// Chrome stands still with it.
const FREEZE: &str = "http://localhost/freeze";

/// A Chrome with one tab, as the real one was recorded on 12/24: its blank page needs a moment to
/// run, and the page crashes when it is sent somewhere before that. It also does at `CRASH`. A
/// crashed page answers nothing.
#[derive(Default)]
struct FakeChrome {
    /// When the blank page runs: Chrome takes other messages meanwhile, and answers this one then.
    runs_at: Option<Instant>,
    crashed: bool,
    hangs: bool,
    frozen: bool,
    url: String,
}

impl FakeChrome {
    /// What Chrome says to one message.
    fn answer(&mut self, m: &Value) -> Vec<Value> {
        let ok = |result: Value| json!({ "id": m["id"], "result": result });
        let event = |method: &str, params: Value| json!({ "method": method, "params": params, "sessionId": "S" });
        if self.frozen {
            return Vec::new();
        }
        match m["method"].as_str().unwrap() {
            "Browser.getVersion" => vec![ok(json!({}))],
            // Sent to a page that hangs, a new address waits as well.
            "Page.navigate" if self.hangs => Vec::new(),
            "Page.crash" => {
                (self.crashed, self.hangs) = (true, false);
                vec![event("Inspector.targetCrashed", json!({}))]
            }
            "Target.createTarget" => {
                let info = json!({ "type": "page", "targetId": "T", "url": "about:blank" });
                let attached = json!({ "sessionId": "S", "targetInfo": info });
                vec![
                    json!({ "method": "Target.attachedToTarget", "params": attached }),
                    ok(json!({ "targetId": "T" })),
                ]
            }
            "Page.navigate" => {
                let url = m["params"]["url"].as_str().unwrap();
                let runs = self.runs_at.is_some_and(|t| t <= Instant::now());
                self.crashed = !runs || url == CRASH;
                if self.crashed {
                    return vec![
                        ok(json!({ "loaderId": "L" })),
                        event("Inspector.targetCrashed", json!({})),
                    ];
                }
                self.hangs = url == HANG;
                self.frozen = url == FREEZE;
                url.clone_into(&mut self.url);
                vec![ok(json!({ "loaderId": "L" }))]
            }
            "Target.getTargetInfo" => {
                vec![ok(
                    json!({ "targetInfo": { "url": self.url, "title": "Page" } }),
                )]
            }
            _ if self.crashed || self.hangs => Vec::new(),
            "Runtime.runIfWaitingForDebugger" => {
                let soon = Instant::now() + Duration::from_millis(100);
                self.runs_at.get_or_insert(soon);
                vec![ok(json!({}))]
            }
            "Runtime.evaluate" => vec![ok(json!({ "result": { "value": "complete" } }))],
            _ => vec![ok(json!({}))],
        }
    }

    async fn run(mut self, from_us: pipe::Receiver, mut to_us: pipe::Sender) {
        let (say, mut said) = mpsc::unbounded_channel::<Value>();
        tokio::spawn(async move {
            while let Some(v) = said.recv().await {
                let mut bytes = v.to_string().into_bytes();
                bytes.push(0);
                if to_us.write_all(&bytes).await.is_err() {
                    return;
                }
            }
        });
        let mut from_us = BufReader::new(from_us);
        loop {
            let mut msg = Vec::new();
            if !matches!(from_us.read_until(0, &mut msg).await, Ok(n) if n > 0) {
                return;
            }
            msg.pop();
            let m: Value = serde_json::from_slice(&msg).unwrap();
            let answers = self.answer(&m);
            let run = m["method"] == "Runtime.runIfWaitingForDebugger";
            let (say, at) = (say.clone(), self.runs_at.filter(|_| run));
            tokio::spawn(async move {
                if let Some(at) = at {
                    tokio::time::sleep_until(at.into()).await;
                }
                for a in answers {
                    let _ = say.send(a);
                }
            });
        }
    }
}

fn session() -> Arc<Session> {
    let (to_chrome, from_us) = pipe::pipe().unwrap();
    let (to_us, from_chrome) = pipe::pipe().unwrap();
    tokio::spawn(FakeChrome::default().run(from_us, to_us));
    let ms = Duration::from_millis;
    let limits = Limits {
        page: ms(1500),
        silent: ms(100),
        load: ms(3000),
        pulse: ms(1000),
    };
    let cdp = Cdp::start(to_chrome, from_chrome, limits);
    let me = Arc::new(Session {
        root: "t_1".into(),
        headed: false,
        profile_dir: "/nowhere".into(),
        cdp: Arc::clone(&cdp),
        chrome: tokio::sync::Mutex::new(None),
        state: Mutex::new(State {
            tabs: std::collections::BTreeMap::new(),
            control: Control::Agent,
            allow: Vec::new(),
            last_used: Instant::now(),
            agent_acted: None,
            claims: std::collections::HashMap::new(),
            fresh: false,
            startup_blank: false,
        }),
        ports: Vec::new(),
        front: tokio::sync::Mutex::new(()),
        changed: tokio::sync::Notify::new(),
        now_iso: Arc::new(String::new),
    });
    tokio::spawn(event_loop(Arc::downgrade(&me), cdp.subscribe()));
    me
}

#[tokio::test]
async fn a_new_tab_is_sent_somewhere_only_once_its_blank_page_runs() {
    let s = session();
    let tab = s.new_tab(None, false).await.unwrap();
    let at = s.navigate(&tab.id, "http://localhost/").await.unwrap();
    assert_eq!(at.0, "http://localhost/");
}

#[tokio::test]
async fn a_crashed_page_says_so_at_once_and_another_address_brings_the_tab_back() {
    let s = session();
    let tab = s.new_tab(None, false).await.unwrap();
    let began = Instant::now();
    let crash = s.navigate(&tab.id, CRASH).await.unwrap_err();
    assert_eq!(crash.code(), ErrorCode::Conflict);
    assert!(
        crash.body.message.contains("crashed"),
        "{}",
        crash.body.message
    );
    let later = s.snapshot(&tab.id).await.unwrap_err();
    assert!(
        later.body.message.contains("crashed"),
        "{}",
        later.body.message
    );
    assert!(began.elapsed() < Duration::from_secs(5));
    let at = s.navigate(&tab.id, "http://localhost/").await.unwrap();
    assert_eq!(at.0, "http://localhost/");
}

#[tokio::test]
async fn a_page_that_hangs_costs_one_long_wait_and_another_address_brings_the_tab_back() {
    let s = session();
    let tab = s.new_tab(None, false).await.unwrap();
    s.navigate(&tab.id, HANG).await.unwrap();
    let began = Instant::now();
    let e = s.snapshot(&tab.id).await.unwrap_err();
    assert!(unanswered(&e), "{e:?}");
    assert!(began.elapsed() < Duration::from_secs(1));
    assert!(s.is_sick().await);
    s.check_pulse().await;
    assert!(s.is_alive());
    let at = s.navigate(&tab.id, "http://localhost/").await.unwrap();
    assert_eq!(at.0, "http://localhost/");
    assert!(began.elapsed() < Duration::from_secs(3));
    assert!(!s.is_sick().await);
}

#[tokio::test]
async fn a_browser_that_says_nothing_is_given_up_and_whoever_waits_hears_it() {
    let s = session();
    let tab = s.new_tab(None, false).await.unwrap();
    let _ = s.navigate(&tab.id, FREEZE).await;
    assert!(s.is_alive());
    let (waits, ()) = tokio::join!(s.where_is(&tab.id), s.check_pulse());
    let e = waits.unwrap_err();
    assert!(e.body.message.contains("exited"), "{e:?}");
    assert!(!s.is_alive());
}
