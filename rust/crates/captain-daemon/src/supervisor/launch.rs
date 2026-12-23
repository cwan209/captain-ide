//! Starting a run's process: its files, its pty or pipes.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use captain_adapters::{LaunchKind, LaunchPlan};
use captain_protocol::CaptainError;
use nix::sys::signal::Signal;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;

use super::{
    DEFAULT_SCROLLBACK, Exit, Io, Keyframes, Managed, PtySpec, StartResult, Supervisor, View,
    internal, io_err, keyframes, last_look, list_processes, lock, output, signal_group,
    typed_lines,
};
use crate::domains::proc::{cannot_start, spawnable};
use crate::run_control::stopping;

pub(super) fn prepare_files(dir: &Path, plan: &LaunchPlan) -> Result<(), CaptainError> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
    let mkdir = |d: &Path| {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(d)
            .map_err(|e| io_err("mkdir", d, &e))
    };
    mkdir(dir)?;
    // Made by someone else with looser rights, Claude would refuse its inbox there and exit.
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| io_err("chmod", dir, &e))?;
    for f in &plan.setup_files {
        let p = Path::new(&f.path);
        if let Some(parent) = p.parent() {
            mkdir(parent)?;
        }
        std::fs::write(p, &f.content).map_err(|e| io_err("write", p, &e))?;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(f.mode.unwrap_or(0o600)))
            .map_err(|e| io_err("chmod", p, &e))?;
    }
    if let Some(inbox) = &plan.inbox_path {
        let _ = std::fs::remove_file(inbox);
    }
    Ok(())
}

impl Supervisor {
    pub async fn start(
        self: &Arc<Self>,
        run_id: &str,
        plan: &LaunchPlan,
    ) -> Result<StartResult, CaptainError> {
        {
            let st = lock(&self.state);
            if st.closed {
                return Err(stopping());
            }
            if st.runs.contains_key(run_id) {
                return Err(internal(format!("run {run_id} already has a process")));
            }
            if let Some(holder) = st.sessions.get(&plan.session_ref) {
                return Err(internal(format!(
                    "session {} is held by live run {holder}; one process per session",
                    plan.session_ref
                )));
            }
        }
        for pre in &plan.preconditions {
            let captain_adapters::Precondition::WorkspaceTrust { path } = pre;
            // Only a definite "untrusted" blocks; "unknown" spawns and the screen probe catches it.
            if self.opts.trust.blocked(path).await {
                return Ok(StartResult::WorkspaceTrust { path: path.clone() });
            }
        }

        let dir = self.run_dir(run_id);
        prepare_files(&dir, plan)?;
        let log_path = dir.join("output.log");
        let (cols, rows) = self.opts.initial_size;
        let screen = self.opts.backend.screen(cols, rows, DEFAULT_SCROLLBACK);
        let (out_tx, out_rx) = output::queue();
        let (exited, _) = watch::channel(None);
        let (finished, _) = watch::channel(None);

        let (io, pid) = match plan.kind {
            LaunchKind::Pty => self.spawn_pty(plan, cols, rows, &out_tx)?,
            LaunchKind::Headless => self.spawn_headless(run_id, plan, &out_tx, &exited).await?,
        };
        drop(out_tx);

        let m = Arc::new(Managed {
            run_id: run_id.to_owned(),
            session_ref: plan.session_ref.clone(),
            pid,
            io,
            view: Mutex::new(View::new(screen)),
            stopping: AtomicBool::new(false),
            last_look: last_look::LastLook::default(),
            taken_over: AtomicBool::new(false),
            direct: AtomicBool::new(false),
            half_line: Mutex::new(None),
            typed: Mutex::new(typed_lines::LineBuffer::default()),
            exited,
            finished,
            last_record: Mutex::new(None),
            record_write: tokio::sync::Mutex::new(()),
        });
        let closed = {
            let mut st = lock(&self.state);
            if !st.closed {
                st.runs.insert(run_id.to_owned(), Arc::clone(&m));
                st.sessions
                    .insert(plan.session_ref.clone(), run_id.to_owned());
            }
            st.closed
        };
        if closed {
            // Spawned while the stop began, after it had listed what to end. Left alive, the
            // daemon would wait for it for good (exploratory test D15, 12/22).
            signal_group(pid, Signal::SIGKILL);
            return Err(stopping());
        }
        if let Io::Pty(_) = &m.io {
            let waiter = Arc::clone(&m);
            tokio::task::spawn_blocking(move || {
                if let Io::Pty(p) = &waiter.io {
                    let exit = p.wait();
                    waiter.exited.send_replace(Some(exit));
                }
            });
        }
        // Keyframe offsets count what an earlier process of this run left in the log.
        let base = tokio::fs::metadata(&log_path).await.map_or(0, |m| m.len());
        let log = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&log_path)
            .await
            .map_err(|e| io_err("open", &log_path, &e))?;
        let kf = Keyframes {
            dir: keyframes::keyframe_dir_of(&log_path),
            offset: base,
            last: base,
            stopped: false,
        };
        tokio::spawn(Arc::clone(self).pump(Arc::clone(&m), out_rx, log, kf));
        tokio::spawn(Arc::clone(self).refresh_loop(Arc::clone(&m)));

        // The start time is what tells this process apart from a later one with the same pid.
        let pid_start = tokio::task::spawn_blocking(list_processes)
            .await
            .ok()
            .and_then(Result::ok)
            .and_then(|rows| rows.into_iter().find(|r| r.pid == pid))
            .map_or_else(|| "unknown".to_owned(), |r| r.start);
        Ok(StartResult::Started { pid, pid_start })
    }

    pub(super) fn spawn_pty(
        &self,
        plan: &LaunchPlan,
        cols: u16,
        rows: u16,
        out: &output::OutTx,
    ) -> Result<(Io, i32), CaptainError> {
        let mut argv = vec![plan.file.clone()];
        argv.extend(spawnable(&plan.args));
        let pty = self
            .opts
            .backend
            .spawn_pty(&PtySpec {
                argv,
                cwd: PathBuf::from(&plan.cwd),
                env: plan.env.clone(),
                cols,
                rows,
            })
            .map_err(|e| cannot_start(&plan.file, Path::new(&plan.cwd), &e))?;
        let pid = pty.pid();
        if let Some(mut reader) = pty.take_reader() {
            let tx = out.clone();
            tokio::task::spawn_blocking(move || {
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    match std::io::Read::read(&mut reader, &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            // Blocks while the pump is behind: the pty then holds the program.
                            let chunk = buf.get(..n).unwrap_or_default().to_vec();
                            if tx.blocking_send(chunk).is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
        Ok((Io::Pty(pty), pid))
    }

    pub(super) async fn spawn_headless(
        &self,
        run_id: &str,
        plan: &LaunchPlan,
        out: &output::OutTx,
        exited: &watch::Sender<Option<Exit>>,
    ) -> Result<(Io, i32), CaptainError> {
        let mut child = tokio::process::Command::new(&plan.file)
            .args(spawnable(&plan.args))
            .current_dir(&plan.cwd)
            .env_clear()
            .envs(&plan.env)
            // Its own group, so stopping it reaches everything it started.
            .process_group(0)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(false)
            .spawn()
            .map_err(|e| cannot_start(&plan.file, Path::new(&plan.cwd), &e))?;
        let pid = child
            .id()
            .and_then(|p| i32::try_from(p).ok())
            .ok_or_else(|| internal("spawned child has no pid"))?;
        let mut stdin = child.stdin.take();
        if let (Some(lines), Some(w)) = (&plan.stdin_lines, stdin.as_mut()) {
            for line in lines {
                let mut b = serde_json::to_vec(line).map_err(|e| internal(e.to_string()))?;
                b.push(b'\n');
                let _ = w.write_all(&b).await;
            }
        }
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let hooks = Arc::clone(&self.opts.hooks);
        let id = run_id.to_owned();
        let tx = out.clone();
        let stdout_done = tokio::spawn(async move {
            let Some(stdout) = stdout else { return };
            let mut lines = tokio::io::BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = tx.send(format!("{line}\r\n").into_bytes()).await;
                if line.trim().is_empty() {
                    continue;
                }
                // Not JSON: it is already in the log.
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    hooks.stream_line(&id, v);
                }
            }
        });
        let tx = out.clone();
        let stderr_done = tokio::spawn(async move {
            let Some(mut stderr) = stderr else { return };
            let mut buf = vec![0u8; 16 * 1024];
            while let Ok(n) = stderr.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let text =
                    String::from_utf8_lossy(buf.get(..n).unwrap_or_default()).replace('\n', "\r\n");
                let _ = tx.send(text.into_bytes()).await;
            }
        });
        let exited = exited.clone();
        tokio::spawn(async move {
            let status = child.wait().await;
            // Output first: the run's last words must be in the log before it counts as ended.
            let _ = stdout_done.await;
            let _ = stderr_done.await;
            let exit = match status {
                Ok(s) => {
                    use std::os::unix::process::ExitStatusExt as _;
                    Exit {
                        code: s.code(),
                        signal: s.signal(),
                    }
                }
                Err(_) => Exit {
                    code: None,
                    signal: None,
                },
            };
            exited.send_replace(Some(exit));
        });
        Ok((Io::Pipes(tokio::sync::Mutex::new(stdin)), pid))
    }
}
