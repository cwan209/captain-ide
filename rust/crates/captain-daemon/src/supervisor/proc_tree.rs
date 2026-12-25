//! Agent process trees (TECH_DESIGN §6.2, §7.3), ported from runs/procTree.ts: list processes with
//! their start times, collect a run's tree, record it in `<runDir>/proc.json` so a daemon that
//! crashed can still clean up, and kill recorded processes only while pid and start time match.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use serde::{Deserialize, Serialize};

/// A process and its start time; the start time guards against pid reuse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcRef {
    pub pid: i32,
    pub start: String,
}

impl ProcRef {
    /// Whether `now`, as just listed, is the recorded process. Linux works the start out from the boot
    /// time, and the same process can read a second apart: a check command then ran on beside the
    /// next one, and a recorded tree was taken for gone (CI, 12/25).
    #[must_use]
    pub fn is_still(&self, now: &Self) -> bool {
        self.pid == now.pid
            && (self.start == now.start
                || cfg!(target_os = "linux") && a_second_apart(&self.start, &now.start))
    }
}

/// `Fri Dec 25 15:24:08 2026` and `Fri Dec 25 15:24:09 2026`. Not across midnight, where it says no.
fn a_second_apart(a: &str, b: &str) -> bool {
    let read = |s: &str| -> Option<(String, i64)> {
        let mut words: Vec<&str> = s.split_whitespace().collect();
        let at = words.iter().position(|w| w.contains(':'))?;
        let mut seconds = 0;
        for part in words.remove(at).split(':') {
            seconds = seconds * 60 + part.parse::<i64>().ok()?;
        }
        Some((words.join(" "), seconds))
    };
    let (Some((day, at)), Some((other, then))) = (read(a), read(b)) else {
        return false;
    };
    day == other && (at - then).abs() <= 1
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcRow {
    pub pid: i32,
    pub ppid: i32,
    pub pgid: i32,
    pub start: String,
}

impl ProcRow {
    #[must_use]
    pub fn as_ref(&self) -> ProcRef {
        ProcRef {
            pid: self.pid,
            start: self.start.clone(),
        }
    }
}

/// What `<runDir>/proc.json` records: enough to clean up after a daemon crash. Same JSON as TS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcRecord {
    pub run_id: String,
    pub root: ProcRef,
    pub pgid: i32,
    pub tree: Vec<ProcRef>,
    pub updated_at: String,
}

/// Parse `ps -A -o pid=,ppid=,pgid=,lstart=`; lstart has a fixed format on macOS and Linux procps.
// pid/ppid/pgid are ps's own names.
#[allow(clippy::similar_names)]
#[must_use]
pub fn parse_ps(stdout: &str) -> Vec<ProcRow> {
    stdout
        .lines()
        .filter_map(|line| {
            let mut it = line.split_whitespace();
            let pid = it.next()?.parse().ok()?;
            let ppid = it.next()?.parse().ok()?;
            let pgid = it.next()?.parse().ok()?;
            let start = it.collect::<Vec<_>>().join(" ");
            (!start.is_empty()).then_some(ProcRow {
                pid,
                ppid,
                pgid,
                start,
            })
        })
        .collect()
}

/// Every process with its start time. Blocking: call it from `spawn_blocking`.
pub fn list_processes() -> std::io::Result<Vec<ProcRow>> {
    let out = std::process::Command::new("ps")
        .args(["-A", "-o", "pid=,ppid=,pgid=,lstart="])
        .env("LC_ALL", "C")
        .output()?;
    if !out.status.success() {
        return Err(std::io::Error::other(format!("ps exited {}", out.status)));
    }
    Ok(parse_ps(&String::from_utf8_lossy(&out.stdout)))
}

/// What [`command_line`] reports for a process that has exited and waits to be reaped.
pub const DEFUNCT: &str = "<defunct>";

/// A process's full command line ([`DEFUNCT`] for a zombie), or `None` when it is gone or
/// unreadable. Blocking.
#[must_use]
pub fn command_line(pid: i32) -> Option<String> {
    if pid <= 1 {
        return None;
    }
    let out = std::process::Command::new("ps")
        .args(["-ww", "-o", "stat=,args=", "-p", &pid.to_string()])
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let (stat, args) = line.split_once(char::is_whitespace)?;
    if stat.starts_with('Z') {
        return Some(DEFUNCT.to_owned());
    }
    Some(args.trim().to_owned()).filter(|a| !a.is_empty())
}

/// Whether a recorded run process is one this daemon's home started: its command line names the
/// run's own directory (every agent gets `--settings <runDir>/…`, from the TS daemon too). A copy
/// of the database or of `runs/` records the pids of the install it was copied from; those
/// processes match pid and start time but name the other home's run directory, and must never be
/// signalled from here. The start time is not required to match: Linux derives it from boot time
/// and it can read a second apart, and a reused pid will not name this run's directory anyway.
#[must_use]
pub fn owned_by_run_dir(
    proc: &ProcRef,
    run_dir: &Path,
    rows: &[ProcRow],
    command: impl Fn(i32) -> Option<String>,
) -> Ownership {
    if !rows.iter().any(|r| r.pid == proc.pid) {
        return Ownership::Gone;
    }
    let marker = run_dir.display().to_string();
    match command(proc.pid) {
        // Exited already: nothing to signal, and its argv is gone. Its recorded tree is still
        // checked by pid and start time as before.
        Some(cmd) if cmd == DEFUNCT => Ownership::Gone,
        Some(cmd) if names_settings_in(&cmd, &marker) => Ownership::Ours,
        _ => Ownership::Foreign,
    }
}

/// [`owned_by_run_dir`] on a fresh process listing. A listing that failed or came back empty says
/// nothing about the process: it is `Foreign`, never `Gone`. `Gone` lets the caller go on to kill
/// the recorded tree by pid and start time, and a copied home's records match the original's live
/// agents exactly (12/19: under load `ps` came back empty once and a copy killed the original's
/// agent).
#[must_use]
pub fn ownership_now(
    proc: &ProcRef,
    run_dir: &Path,
    listed: std::io::Result<Vec<ProcRow>>,
    command: impl Fn(i32) -> Option<String>,
) -> Ownership {
    match listed {
        Ok(rows) if !rows.is_empty() => owned_by_run_dir(proc, run_dir, &rows, command),
        Ok(_) => {
            tracing::warn!(
                pid = proc.pid,
                "process list came back empty; leaving it alone"
            );
            Ownership::Foreign
        }
        Err(e) => {
            tracing::warn!(pid = proc.pid, error = %e, "could not list processes; leaving it alone");
            Ownership::Foreign
        }
    }
}

/// Whether `cmd` has the token `--settings <run_dir>/…` or `--settings=<run_dir>/…`, as the
/// adapters launch every agent. A bare mention of the path is not enough: the same path under
/// another root (`/Volumes/Backup/<home>/runs/r_1/`) or a `tail -f <run_dir>/output.log` would
/// otherwise pass for the agent.
fn names_settings_in(cmd: &str, run_dir: &str) -> bool {
    [" ", "="].iter().any(|sep| {
        let token = format!("--settings{sep}{run_dir}/");
        cmd.match_indices(&token)
            .any(|(i, _)| cmd[..i].chars().next_back().is_none_or(char::is_whitespace))
    })
}

/// See [`owned_by_run_dir`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ownership {
    /// Started for this run by a daemon on this home: safe to signal.
    Ours,
    /// No live process with that pid and start time.
    Gone,
    /// Alive, but not this run's (another home's copy, or something reading the same pid).
    Foreign,
}

/// The root, its descendants, and anything still in its process group. Descendants that left the
/// group (nohup, a dev server that setsid'd) are found through ppid while their parent lives,
/// which is why the record is refreshed every 30 s.
#[must_use]
pub fn collect_tree(rows: &[ProcRow], root_pid: i32, pgid: i32) -> Vec<ProcRow> {
    let mut by_parent: HashMap<i32, Vec<&ProcRow>> = HashMap::new();
    for r in rows {
        by_parent.entry(r.ppid).or_default().push(r);
    }
    let mut stack: Vec<&ProcRow> = rows.iter().filter(|r| r.pid == root_pid).take(1).collect();
    if pgid > 1 {
        stack.extend(rows.iter().filter(|r| r.pgid == pgid));
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    while let Some(r) = stack.pop() {
        if !seen.insert(r.pid) {
            continue;
        }
        out.push(r.clone());
        if let Some(children) = by_parent.get(&r.pid) {
            stack.extend(children.iter().copied());
        }
    }
    out
}

/// Write then rename: a crash mid-write must not leave a half record the reconciler can't read.
pub fn write_proc_record(path: &Path, rec: &ProcRecord) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let body = serde_json::to_vec(rec).map_err(std::io::Error::other)?;
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(&body)?;
    }
    std::fs::rename(&tmp, path)
}

/// `None` for a missing or unreadable record.
#[must_use]
pub fn read_proc_record(path: &Path) -> Option<ProcRecord> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn signal(pid: i32, sig: Signal) {
    // Already gone, or not ours: nothing to do either way.
    let _ = kill(Pid::from_raw(pid), sig);
}

/// Signal a whole process group (pty children are session and group leaders).
pub fn signal_group(pgid: i32, sig: Signal) {
    if pgid > 1 {
        signal(-pgid, sig);
    }
}

/// Kill recorded processes that are still the same processes (pid and start time match):
/// SIGTERM, wait up to `grace` for them to go, then SIGKILL whatever is left. Returns the pids that
/// were still alive.
pub async fn kill_recorded<F>(refs: &[ProcRef], grace: Duration, list: F) -> Vec<i32>
where
    F: Fn() -> std::io::Result<Vec<ProcRow>> + Send + Sync + Clone + 'static,
{
    let alive = |list: F| {
        let refs = refs.to_vec();
        async move {
            let rows = tokio::task::spawn_blocking(list)
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();
            let by_pid: HashMap<i32, ProcRef> = rows.iter().map(|r| (r.pid, r.as_ref())).collect();
            refs.iter()
                .filter(|r| by_pid.get(&r.pid).is_some_and(|now| r.is_still(now)))
                .map(|r| r.pid)
                .collect::<Vec<_>>()
        }
    };
    let first = alive(list.clone()).await;
    if first.is_empty() {
        return first;
    }
    for pid in &first {
        signal(*pid, Signal::SIGTERM);
    }
    // Startup waits on this (reconcile after a crash), so stop waiting once they are gone: a fixed
    // sleep held every restart with live agents for the whole grace.
    let deadline = tokio::time::Instant::now() + grace;
    let mut left = first.clone();
    while !left.is_empty() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(KILL_POLL.min(grace)).await;
        left = alive(list.clone()).await;
    }
    for pid in left {
        signal(pid, Signal::SIGKILL);
    }
    first
}

/// How often `kill_recorded` looks whether the processes it sent SIGTERM have gone.
const KILL_POLL: Duration = Duration::from_millis(100);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_a_second_apart_is_the_same_process_on_linux_only() {
        let at = |pid, start: &str| ProcRef {
            pid,
            start: start.into(),
        };
        let was = at(42, "Fri Dec 25 15:24:59 2026");
        assert!(was.is_still(&was));
        let next = at(42, "Fri Dec 25 15:25:00 2026");
        assert_eq!(was.is_still(&next), cfg!(target_os = "linux"));
        assert_eq!(next.is_still(&was), cfg!(target_os = "linux"));
        for other in [
            at(43, "Fri Dec 25 15:24:59 2026"),
            at(42, "Fri Dec 25 15:25:01 2026"),
            at(42, "Sat Dec 26 15:24:59 2026"),
            at(42, "Fri Dec 25 15:24:59 20260"),
            at(42, "?"),
        ] {
            assert!(!was.is_still(&other), "{other:?}");
        }
    }

    #[test]
    fn ownership_needs_a_live_pid_naming_this_run_dir() {
        let rows = vec![ProcRow {
            pid: 42,
            ppid: 1,
            pgid: 42,
            start: "Mon Dec 18 10:00:00 2026".into(),
        }];
        let r = ProcRef {
            pid: 42,
            start: "Mon Dec 18 10:00:00 2026".into(),
        };
        let dir = Path::new("/h/runs/r_1");
        let ours = |_| Some("claude --settings /h/runs/r_1/claude-settings.json".to_owned());
        let other_home =
            |_| Some("claude --settings /real/.captain/runs/r_1/claude-settings.json".to_owned());
        let sibling = |_| Some("claude --settings /h/runs/r_10/claude-settings.json".to_owned());
        assert_eq!(owned_by_run_dir(&r, dir, &rows, ours), Ownership::Ours);
        assert_eq!(
            owned_by_run_dir(&r, dir, &rows, other_home),
            Ownership::Foreign
        );
        assert_eq!(
            owned_by_run_dir(&r, dir, &rows, sibling),
            Ownership::Foreign
        );
        for foreign in [
            // The same path under another root (a mounted backup of this home).
            "claude --settings /Volumes/Backup/h/runs/r_1/claude-settings.json",
            // Something else that names the run directory.
            "tail -f /h/runs/r_1/output.log",
            "claude --settings /tmp/x --add-dir /h/runs/r_1/",
            "claude x--settings /h/runs/r_1/claude-settings.json",
        ] {
            assert_eq!(
                owned_by_run_dir(&r, dir, &rows, |_| Some(foreign.to_owned())),
                Ownership::Foreign,
                "{foreign}"
            );
        }
        assert_eq!(
            owned_by_run_dir(&r, dir, &rows, |_| Some(
                "node claude --settings=/h/runs/r_1/claude-settings.json".to_owned()
            )),
            Ownership::Ours
        );
        assert_eq!(
            owned_by_run_dir(&r, dir, &rows, |_| None),
            Ownership::Foreign
        );
        assert_eq!(
            owned_by_run_dir(&r, dir, &rows, |_| Some(DEFUNCT.to_owned())),
            Ownership::Gone
        );
        let gone = ProcRef {
            pid: 43,
            start: "Mon Dec 18 10:00:00 2026".into(),
        };
        assert_eq!(owned_by_run_dir(&gone, dir, &rows, ours), Ownership::Gone);
    }

    #[test]
    fn command_line_reads_this_process() {
        let me = i32::try_from(std::process::id()).unwrap();
        assert!(command_line(me).is_some());
        assert_eq!(command_line(1_i32 - 2), None);
    }

    #[allow(clippy::similar_names)]
    fn row(pid: i32, ppid: i32, pgid: i32) -> ProcRow {
        ProcRow {
            pid,
            ppid,
            pgid,
            start: format!("s{pid}"),
        }
    }

    #[test]
    fn parses_ps_output() {
        let out = "    1     0     1 Fri Dec 18 07:00:01 2026\n  420   1  420 Fri Dec 18 08:01:02 2026\ngarbage\n";
        let rows = parse_ps(out);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].pid, 420);
        assert_eq!(rows[1].start, "Fri Dec 18 08:01:02 2026");
    }

    #[test]
    fn tree_follows_children_and_group() {
        let rows = vec![
            row(10, 1, 10),
            row(11, 10, 10),
            row(12, 11, 12), // left the group, found via ppid
            row(13, 1, 10),  // reparented but still in the group
            row(20, 1, 20),  // unrelated
        ];
        let mut pids: Vec<i32> = collect_tree(&rows, 10, 10).iter().map(|r| r.pid).collect();
        pids.sort_unstable();
        assert_eq!(pids, vec![10, 11, 12, 13]);
        assert!(collect_tree(&rows, 99, 0).is_empty());
    }

    #[test]
    fn record_roundtrips_with_ts_field_names() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("proc.json");
        let rec = ProcRecord {
            run_id: "r_1".into(),
            root: ProcRef {
                pid: 5,
                start: "x".into(),
            },
            pgid: 5,
            tree: vec![],
            updated_at: "2026-12-18T00:00:00.000Z".into(),
        };
        write_proc_record(&p, &rec).unwrap();
        let raw = std::fs::read_to_string(&p).unwrap();
        assert!(raw.contains("\"runId\"") && raw.contains("\"updatedAt\""));
        assert_eq!(read_proc_record(&p), Some(rec));
        assert_eq!(read_proc_record(&dir.path().join("none")), None);
    }

    #[test]
    fn a_failed_or_empty_listing_is_never_gone() {
        let r = ProcRef {
            pid: 42,
            start: "x".into(),
        };
        let dir = Path::new("/h/runs/r_1");
        let ours = |_: i32| Some("claude --settings /h/runs/r_1/settings.json".to_owned());
        assert_eq!(
            ownership_now(&r, dir, Err(std::io::Error::other("ps")), ours),
            Ownership::Foreign
        );
        assert_eq!(ownership_now(&r, dir, Ok(vec![]), ours), Ownership::Foreign);
        let others = vec![ProcRow {
            pid: 7,
            ppid: 1,
            pgid: 7,
            start: "y".into(),
        }];
        assert_eq!(ownership_now(&r, dir, Ok(others), ours), Ownership::Gone);
    }

    #[tokio::test]
    async fn kills_only_matching_start_times() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = i32::try_from(child.id()).unwrap();
        let rows = list_processes().unwrap();
        let me = rows.iter().find(|r| r.pid == pid).unwrap().as_ref();
        let stale = ProcRef {
            pid,
            start: "Thu Jan  1 00:00:00 1970".into(),
        };
        assert!(
            kill_recorded(&[stale], Duration::from_millis(10), list_processes)
                .await
                .is_empty()
        );
        let killed = kill_recorded(&[me], Duration::from_millis(10), list_processes).await;
        assert_eq!(killed, vec![pid]);
        assert!(!child.wait().unwrap().success());
    }

    #[tokio::test]
    async fn returns_once_the_processes_are_gone_not_after_the_whole_grace() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = i32::try_from(child.id()).unwrap();
        let rows = list_processes().unwrap();
        let me = rows.iter().find(|r| r.pid == pid).unwrap().as_ref();
        // Reaped as soon as it exits, as the orphans of a crashed daemon are.
        let reaper = std::thread::spawn(move || child.wait().unwrap());
        let started = std::time::Instant::now();
        let killed = kill_recorded(&[me], Duration::from_secs(20), list_processes).await;
        assert_eq!(killed, vec![pid]);
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{:?}",
            started.elapsed()
        );
        assert!(!reaper.join().unwrap().success());
    }
}
