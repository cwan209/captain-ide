//! Following a running process: its output to log, screen and clients, and its end.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use nix::sys::signal::Signal;
use tokio::io::AsyncWriteExt as _;

use super::{
    Exit, ExitInfo, Io, Keyframes, Managed, ProcRecord, START_MARK, STOP_MARK, Supervisor,
    collect_tree, keyframes, left_behind, list_processes, lock, output, proc_tree, signal_group,
};

impl Supervisor {
    /// Output → log, screen, attached clients, keyframes; then, once the process is gone and its
    /// output drained, cleanup and the `exited` hook.
    pub(super) async fn pump(
        self: Arc<Self>,
        m: Arc<Managed>,
        mut out: output::OutRx,
        mut log: tokio::fs::File,
        mut kf: Keyframes,
    ) {
        let mut exited = m.exited.subscribe();
        let mut out_open = true;
        if kf.offset > 0 && matches!(m.io, Io::Pty(_)) {
            let _ = log.write_all(START_MARK).await;
            kf.offset += START_MARK.len() as u64;
        }
        let every = self.opts.keyframe_every;
        let mut tick = tokio::time::interval(if every.is_zero() {
            Duration::from_secs(3600)
        } else {
            every
        });
        tick.reset();
        loop {
            tokio::select! {
                chunk = out.recv(), if out_open => match chunk {
                    Some(first) => {
                        let bytes = output::batch(first, &mut out);
                        if m.last_look.over()
                            && !kf.stopped
                            && matches!(m.io, Io::Pty(_))
                        {
                            // The screen as the person last saw it, then the mark.
                            self.keyframe(&m, &mut kf).await;
                            kf.stopped = true;
                            let _ = log.write_all(STOP_MARK).await;
                            kf.offset += STOP_MARK.len() as u64;
                        }
                        let _ = log.write_all(&bytes).await;
                        kf.offset += bytes.len() as u64;
                        m.last_look.wrote(bytes.len());
                        let (replies, status) = {
                            let mut v = lock(&m.view);
                            let replies = v.screen.write(&bytes);
                            // A run being stopped is let go in front of the person: its own exit
                            // dialog and "Resume this session with…" only flashed by (12/22).
                            if !m.stopping.load(Ordering::SeqCst) {
                                for (sink, _) in v.sinks.values() {
                                    sink.output(&bytes);
                                }
                            }
                            (replies, v.screen.take_status())
                        };
                        if !replies.is_empty()
                            && let Io::Pty(p) = &m.io
                        {
                            let _ = p.write(&replies);
                        }
                        self.opts.hooks.screen_changed(&m.run_id);
                        for s in status {
                            self.opts.hooks.program_status(&m.run_id, s);
                        }
                    }
                    None => out_open = false,
                },
                _ = tick.tick(), if !every.is_zero() => {
                    self.keyframe(&m, &mut kf).await;
                }
                () = async { let _ = exited.wait_for(Option::is_some).await; }, if !out_open => break,
            }
        }
        if !every.is_zero() {
            // One last keyframe so the end of a finished run seeks at once.
            self.keyframe(&m, &mut kf).await;
        }
        let exit = m.exited.borrow().unwrap_or(Exit {
            code: None,
            signal: None,
        });
        self.finish(&m, exit, &mut log).await;
    }

    /// Only when output arrived since the last one and the screen is not mid escape sequence; a
    /// failure is logged and skipped, keyframes only speed replay up.
    pub(super) async fn keyframe(&self, m: &Managed, kf: &mut Keyframes) {
        let look = m.last_look.rows().filter(|_| !kf.stopped);
        if kf.offset <= kf.last && look.is_none() {
            return;
        }
        let shot = {
            let v = lock(&m.view);
            if !v.screen.at_ground() {
                return;
            }
            let (cols, rows) = v.screen.size();
            let whole = look.and_then(|rows| Some((v.screen.conversation_ansi()?, rows)));
            let (data, rows) = whole.unwrap_or_else(|| (v.screen.snapshot_ansi(true), rows));
            keyframes::ScreenAtOffset {
                data,
                offset: kf.offset,
                cols,
                rows,
            }
        };
        kf.last = kf.offset;
        let dir = kf.dir.clone();
        let taken_at = self.opts.clock.now_iso();
        let written =
            tokio::task::spawn_blocking(move || keyframes::write_keyframe(&dir, &shot, &taken_at))
                .await;
        if !matches!(written, Ok(Ok(_))) {
            tracing::warn!(run_id = m.run_id, "keyframe write failed");
        }
    }

    pub(super) async fn finish(&self, m: &Arc<Managed>, exit: Exit, log: &mut tokio::fs::File) {
        let info = ExitInfo {
            exit_code: exit.code,
            signal: exit.signal,
            stopped_by_us: m.stopping.load(Ordering::SeqCst),
        };
        // Leftover children of a finished agent (dev servers, watchers) are leaks (§7.3).
        signal_group(m.pid, Signal::SIGTERM);
        let leftovers: Vec<_> = lock(&m.last_record)
            .as_ref()
            .map(|r| r.tree.iter().filter(|p| p.pid != m.pid).cloned().collect())
            .unwrap_or_default();
        let (id, runs, grace) = (
            m.run_id.clone(),
            self.opts.runs_dir.clone(),
            self.opts.grace,
        );
        let record = self.run_dir(&m.run_id).join("proc.json");
        self.cleanups.spawn(async move {
            let home = runs.parent().unwrap_or(&runs);
            left_behind::end(&id, home, &leftovers, grace).await;
            // Kept until then: a daemon killed meanwhile leaves the rest to the next one.
            let _ = tokio::fs::remove_file(record).await;
        });
        let _ = log.flush().await;
        {
            let mut st = lock(&self.state);
            st.runs.remove(&m.run_id);
            st.sessions.remove(&m.session_ref);
        }
        let sinks: Vec<_> = lock(&m.view).sinks.drain().map(|(_, (s, _))| s).collect();
        for s in sinks {
            s.ended(info.exit_code, info.stopped_by_us);
        }
        self.opts.hooks.exited(&m.run_id, info);
        m.finished.send_replace(Some(info));
    }

    pub(super) async fn refresh_loop(self: Arc<Self>, m: Arc<Managed>) {
        let mut finished = m.finished.subscribe();
        loop {
            self.refresh_record(&m).await;
            tokio::select! {
                () = tokio::time::sleep(self.opts.proc_refresh) => {}
                _ = finished.wait_for(Option::is_some) => return,
            }
        }
    }

    pub(super) async fn refresh_record(&self, m: &Arc<Managed>) {
        let _w = m.record_write.lock().await;
        if m.finished.borrow().is_some() {
            return;
        }
        let Ok(Ok(rows)) = tokio::task::spawn_blocking(list_processes).await else {
            tracing::warn!(run_id = m.run_id, "proc record refresh failed");
            return;
        };
        let tree = collect_tree(&rows, m.pid, m.pid);
        let Some(root) = tree.iter().find(|p| p.pid == m.pid) else {
            return;
        };
        let rec = ProcRecord {
            run_id: m.run_id.clone(),
            root: root.as_ref(),
            pgid: m.pid,
            tree: tree.iter().map(proc_tree::ProcRow::as_ref).collect(),
            updated_at: self.opts.clock.now_iso(),
        };
        let path = self.run_dir(&m.run_id).join("proc.json");
        if let Err(e) = proc_tree::write_proc_record(&path, &rec) {
            tracing::warn!(run_id = m.run_id, error = %e, "proc record write failed");
        }
        *lock(&m.last_record) = Some(rec);
    }
}
