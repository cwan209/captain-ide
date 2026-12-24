//! Starting Captain, switching it between chat and terminal, and bringing it back after a restart.

use captain_adapters::{ReplyLanguage, RunPolicy};
use captain_core::{Origin, Run, RunRole, RunState};
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::{Captain, Mode, captain_policy, drafts_dir, drafts_pointer, with_drafts};
use crate::domains::app_language::app_language;
use crate::domains::captain::chat::{Pending, wire_text};
use crate::domains::captain::prompt_rev::captain_prompt;
use crate::domains::captain::skills::{ensure_task_sizing_skill, task_sizing_block};
use crate::domains::policies::reply_style::Language;
use crate::domains::policies::service::captain_reply_language;
use crate::run_control::{Resume, StartRunRequest, StopOptions, short_id};

/// First message of a terminal session that took over an unfinished dock turn; empty for none.
pub(super) fn resume_brief(cut: &[Pending]) -> String {
    if cut.is_empty() {
        return String::new();
    }
    let msgs: Vec<String> = cut.iter().map(|p| wire_text(p.origin, &p.text)).collect();
    format!(
        "[system] Your last turn was cut off when the person moved you into a terminal. Continue with what you were asked:\n\n{}",
        msgs.join("\n\n")
    )
}

impl Captain {
    /// What config.json holds Captain's replies to, else the language the app is set to.
    pub(super) fn reply_language(&self) -> Option<ReplyLanguage> {
        captain_reply_language(&self.rt)
            .map(|l| match l {
                Language::Zh => ReplyLanguage::Zh,
                Language::En => ReplyLanguage::En,
            })
            .or_else(|| app_language(&self.opts.home))
    }

    /// Captain's policy: the task-sizing skill's current text and its drafts directory. The skill
    /// rides in the instructions, not in each first message: 6 KB in front of the person's words
    /// made Claude Code take the whole message as a paste (Mac mini 12/21), and `prompt_rev` hands
    /// a session an edited skill once, across daemon restarts.
    pub(super) async fn policy(&self) -> RunPolicy {
        let path = ensure_task_sizing_skill(&self.opts.home).await;
        let drafts = drafts_dir(&self.opts.home);
        let _ = tokio::fs::create_dir_all(&drafts).await;
        let mut p = with_drafts(captain_policy(), &drafts);
        p.reply_language = self.reply_language();
        p.append_prompt = Some(format!(
            "{}\n\n{}",
            task_sizing_block(&path, &self.rt.config.default_model).await,
            drafts_pointer(&drafts)
        ));
        p
    }

    /// Start Captain, resuming the newest Captain session when there is one. Call with the serial
    /// lock held.
    pub(super) async fn launch(&self, brief: &str, interactive: bool) -> Result<Run, CaptainError> {
        let (latest, kept, cp) = self.store.query(|c| {
            Ok((
                c.captain_latest_run()?,
                c.captain_resumable_run()?,
                c.captain_latest_checkpoint()?,
            ))
        })?;
        // A session that wrote a rotating checkpoint is finished: the next one starts from the
        // checkpoint instead of resuming it.
        let rotated_ref = cp
            .filter(|c| c.rotate)
            .and_then(|c| c.run_id)
            .and_then(|id| self.runs.get(&id).ok())
            .and_then(|r| r.session_ref);
        let bad = self.lock().bad_session.clone();
        let resumable = kept.filter(|k| k.session_ref != bad && k.session_ref != rotated_ref);
        let prime = if resumable.is_none() {
            self.prime()?
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        } else {
            String::new()
        };
        let full_brief = if prime.is_empty() || brief.is_empty() {
            brief.to_owned()
        } else {
            format!("{prime}\n\n{brief}")
        };
        let policy = self.policy().await;
        let instructions = captain_prompt(&policy);
        let req = StartRunRequest {
            task_id: None,
            role: RunRole::Captain,
            purpose: None,
            brief: full_brief,
            model: latest
                .as_ref()
                .map_or_else(|| self.opts.model.clone(), |r| r.model.clone()),
            effort: None,
            cwd: Some(self.opts.workspace.clone()),
            policy: Some(policy),
            adapter: None,
            resume: resumable.as_ref().map(|r| Resume {
                from: r.id.clone(),
                note: (!brief.is_empty()).then(|| brief.to_owned()),
            }),
            interactive,
            headless: false,
            trial: None,
            follow_up: false,
        };
        // Read first: one signed in during the start is then new to the next message.
        let tools = self.tools_now();
        let run = self.runs.start_run(req, "system").await?;
        {
            let mut st = self.lock();
            st.tools = tools;
            st.run_id = Some(run.id.clone());
            st.mode = if interactive {
                Mode::Terminal
            } else {
                Mode::Headless
            };
            st.session_up = false;
            brief.clone_into(&mut st.launch_brief);
        }
        if let Some(session) = run.session_ref.as_deref() {
            self.track_prompt(session, &instructions, resumable.is_some())
                .await;
        }
        // A resume that fails at once can end before run_id was set.
        if let Ok(now) = self.runs.get(&run.id)
            && now.state.is_terminal()
        {
            self.ended(&now);
        }
        self.settle_trust_card(&run).await;
        self.note(
            &run.id,
            &format!(
                "{}{} ({}, {})",
                if resumable.is_none() {
                    "Quoll started"
                } else {
                    "Quoll resumed its session"
                },
                if interactive { " in a terminal" } else { "" },
                short_id(&run.id),
                run.model
            ),
        );
        Ok(run)
    }

    /// `/term` and ``Ctrl+` ``: the same session, in a pty the person types into, or back in the dock.
    pub async fn terminal(&self, on: bool) -> Result<Value, CaptainError> {
        let _g = self.serial.lock().await;
        let live = self.live();
        if on {
            if let Some(l) = &live
                && self.mode() == Mode::Terminal
            {
                return Ok(json!({ "run": l, "mode": Mode::Terminal }));
            }
            let untrusted = || {
                CaptainError::new(
                    ErrorCode::Conflict,
                    format!("Claude has not been trusted in {}", self.opts.workspace),
                )
                .with_hint("open `claude` there once and trust the folder; Quoll stays in the dock")
            };
            // Check before stopping anything: the dock keeps working when the terminal cannot open.
            // The person can trust the workspace from a Needs-you card (#393).
            if self.runs.trust_blocked(&self.opts.workspace).await
                && !self.workspace_trust_answered().await
            {
                return Err(untrusted());
            }
            let cut = self.stop_for_switch(live.as_ref()).await;
            // The terminal session picks up what the dock turn was doing instead of sitting idle.
            let run = self.launch(&resume_brief(&cut), true).await?;
            if run.state == RunState::Queued {
                // Trust changed between the check and the spawn: drop the queued run.
                self.stop_for_switch(Some(&run)).await;
                self.launch("", false).await?;
                return Err(untrusted());
            }
            // No take-over: Captain's terminal takes the person's keys directly, so agents'
            // messages are not held while the cursor sits in its pane (supervisor `direct`).
            return Ok(json!({ "run": self.runs.get(&run.id)?, "mode": self.mode() }));
        }
        // Captain always lives in its terminal here: no dock to go back to. Leaving the state as
        // it is keeps the TUI's Captain pane alive when some client still asks for the dock
        // (the web dock did, and killed the pane's session).
        if self.opts.terminal_default {
            let Some(live) = live else {
                return Err(CaptainError::new(
                    ErrorCode::Conflict,
                    "Quoll is not running",
                ));
            };
            return Ok(json!({ "run": live, "mode": self.mode() }));
        }
        if let Some(l) = &live
            && self.mode() == Mode::Headless
        {
            return Ok(json!({ "run": l, "mode": Mode::Headless }));
        }
        let cut = self.stop_for_switch(live.as_ref()).await;
        let run = self.launch("", false).await?;
        // Unanswered dock messages go first, as they were sent; then what came in meanwhile.
        let mut backlog = cut;
        backlog.append(&mut self.lock().backlog);
        for p in backlog {
            self.deliver(p).await?;
        }
        Ok(json!({ "run": self.runs.get(&run.id)?, "mode": self.mode() }))
    }

    /// Stop Captain to move it between dock and terminal. Returns the dock messages it had not
    /// answered: stopping mid-turn used to drop them (Mac mini, 12/15).
    pub(super) async fn stop_for_switch(&self, live: Option<&Run>) -> Vec<Pending> {
        let Some(live) = live else { return Vec::new() };
        let cut = {
            let mut st = self.lock();
            st.switching = true;
            st.switched_out.insert(live.id.clone());
            st.chat.unanswered()
        };
        if let Err(e) = self.runs.stop_run(&live.id, StopOptions::default()).await {
            tracing::warn!(run_id = live.id, error = %e, "stopping Quoll for a switch failed");
        }
        {
            let mut st = self.lock();
            st.switching = false;
            st.chat.reset();
        }
        if !cut.is_empty() {
            tracing::info!(
                run = live.id,
                count = cut.len(),
                "captain switched mid-turn; unanswered messages carried over"
            );
            self.note(
                &live.id,
                &format!(
                    "Quoll was interrupted to switch views; {} unanswered message{} carried over",
                    cut.len(),
                    if cut.len() == 1 { "" } else { "s" }
                ),
            );
        }
        cut
    }

    /// Startup (§7.2, after reconcile): resume Captain if the last daemon left it running, either
    /// by crashing (its run is `interrupted`) or by shutting down (the state file names it). With
    /// nothing left unanswered there is no first message, so the resume costs no turn; else it is
    /// told what was cut off (`unanswered`).
    pub async fn recover(&self) -> Result<(), CaptainError> {
        let named = tokio::fs::read(&self.opts.state_file)
            .await
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v.get("resume").and_then(Value::as_str).map(str::to_owned));
        let _ = tokio::fs::remove_file(&self.opts.state_file).await;
        let Some(latest) = self.store.query(captain_core::Core::captain_latest_run)? else {
            return Ok(());
        };
        // Killed by the reconciler before it had a process: only a message makes it start again.
        let never_ran = latest.last_signal.as_deref() == Some("reconciler:never_started");
        if latest.state != RunState::Interrupted && Some(&latest.id) != named.as_ref() && !never_ran
        {
            return Ok(());
        }
        let cut = self.cut_off_by_restart(&latest)?;
        if cut.is_none() && (latest.session_ref.is_none() || never_ran) {
            return Ok(());
        }
        // Nothing Claude kept to resume: the next message starts a fresh session instead.
        if cut.is_none()
            && self
                .store
                .query(captain_core::Core::captain_resumable_run)?
                .is_none()
        {
            return Ok(());
        }
        let _g = self.serial.lock().await;
        let told = cut.map(|text| self.lock().chat.input(Origin::System, &text, None));
        let wire = told.as_ref().map_or("", |(_, wire, _)| wire.as_str());
        let run = self.launch(wire, self.opts.terminal_default).await?;
        if let Some((_, _, row)) = &told {
            self.record_logged(&run.id, row);
        }
        tracing::info!(
            from = latest.id,
            run = run.id,
            told = told.is_some(),
            "captain resumed"
        );
        if self.lock().run_id.as_deref() == Some(run.id.as_str()) {
            self.note(&run.id, "Resumed after the daemon restarted");
        }
        Ok(())
    }

    /// Daemon shutdown: remember that Captain was running, before the supervisor stops it.
    pub async fn before_shutdown(&self) {
        self.lock().shutting_down = true;
        let Some(live) = self.live() else { return };
        let body = format!("{}\n", json!({ "resume": live.id }));
        let path = self.opts.state_file.clone();
        let res = tokio::task::spawn_blocking(move || {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&path)
                .and_then(|mut f| f.write_all(body.as_bytes()))
        })
        .await;
        if !matches!(res, Ok(Ok(()))) {
            // Not fatal: the next daemon just won't resume Captain until the person writes to it.
            tracing::warn!("captain resume state not written");
        }
    }

    /// The current Captain process is gone (not by a dock ⇄ terminal switch).
    pub(super) fn ended(&self, run: &Run) {
        let (fresh, brief) = {
            let mut st = self.lock();
            if st.run_id.as_deref() != Some(run.id.as_str()) {
                return;
            }
            let brief = st.launch_brief.clone();
            st.run_id = None;
            st.mode = Mode::Off;
            if run.resumed_from.is_some() && !st.session_up {
                // `--resume` could not open the session ("No conversation found"). Never try it
                // again; a message that was waiting on this start goes to a fresh session instead.
                st.bad_session.clone_from(&run.session_ref);
                st.chat.reset_but(&brief);
                (true, brief)
            } else {
                st.chat.reset();
                (false, String::new())
            }
        };
        let exit = run
            .exit_code
            .map_or_else(String::new, |c| format!(", exit {c}"));
        if !fresh {
            if self.pick_up_after_crash(run) {
                return;
            }
            self.note(&run.id, &format!("Quoll stopped ({}{exit})", run.state));
            return;
        }
        self.note(
            &run.id,
            &format!(
                "Could not resume Quoll's session ({}{exit}); {}",
                run.state,
                if brief.is_empty() {
                    "the next message starts a fresh one"
                } else {
                    "starting a fresh one"
                }
            ),
        );
        if brief.is_empty() {
            return;
        }
        let Some(me) = self.me.upgrade() else { return };
        tokio::spawn(async move {
            let _g = me.serial.lock().await;
            if let Err(e) = me.launch(&brief, me.opts.terminal_default).await {
                tracing::error!(error = %e, "captain: fresh start failed");
            }
        });
    }
}
