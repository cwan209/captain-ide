//! What a finished run leaves running. A process that detaches at once (`( server & )`) has left
//! both the agent's tree and its group before the next look at them (real Claude 12/23: a web server
//! outlived its task, its run and the daemon). It still has the environment it was started with,
//! and with it `CAPTAIN_RUN_ID` and `CAPTAIN_HOME`, which only this home gives and only to that run.
//! That is the one proof: no name is matched, and a process whose environment cannot be read is
//! left alone.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use super::proc_tree::{ProcRef, ProcRow, command_line, kill_recorded, list_processes};

/// A process that starts others while it is ended needs another look, one that never stops
/// starting them must not hold the daemon.
const LOOKS: usize = 3;

/// The run and the home a process was started in.
type Mark = (String, PathBuf);

/// What [`end`] found still alive.
#[derive(Debug, Default)]
pub struct Ended {
    pub pids: Vec<i32>,
    /// Those of `pids` that ran a hook or the status line of Captain's own settings.
    pub hooks: HashSet<i32>,
}

impl Ended {
    async fn add(&mut self, refs: &[ProcRef], grace: Duration) -> Vec<i32> {
        let asked: Vec<i32> = refs.iter().map(|r| r.pid).collect();
        // Before they are gone: afterwards nothing says what they were.
        let hooks = tokio::task::spawn_blocking(move || {
            list_processes().map(|rows| hooks_among(&rows, &asked, command_line))
        })
        .await;
        self.hooks
            .extend(hooks.ok().and_then(Result::ok).unwrap_or_default());
        let pids = kill_recorded(refs, grace, list_processes).await;
        self.pids.extend(&pids);
        pids
    }
}

/// Those of `pids` that are a hook of ours, its shell, or something it started (the status line
/// runs the person's own).
fn hooks_among(
    rows: &[ProcRow],
    pids: &[i32],
    command: impl Fn(i32) -> Option<String>,
) -> HashSet<i32> {
    let live = rows.iter().filter(|r| pids.contains(&r.pid));
    let mut hooks: HashSet<i32> = live
        .filter(|r| command(r.pid).is_some_and(|c| runs_hook(&c)))
        .map(|r| r.pid)
        .collect();
    loop {
        let below = |r: &&ProcRow| hooks.contains(&r.ppid) && !hooks.contains(&r.pid);
        let more: Vec<i32> = rows.iter().filter(below).map(|r| r.pid).collect();
        if more.is_empty() {
            return hooks;
        }
        hooks.extend(more);
    }
}

/// As the adapter's settings write it: the path to `capi`, quoted in the shell's command line.
fn runs_hook(command: &str) -> bool {
    command.contains("capi hook ") || command.contains("capi' hook ")
}

/// Ends what run `run_id` of `home` left: `known` (its recorded tree), then what carries its mark.
pub async fn end(run_id: &str, home: &Path, known: &[ProcRef], grace: Duration) -> Ended {
    let mut ended = Ended::default();
    if !known.is_empty() {
        ended.add(known, grace).await;
    }
    for _ in 0..LOOKS {
        let mark = (run_id.to_owned(), home.to_owned());
        let left = tokio::task::spawn_blocking(move || {
            let me = i32::try_from(std::process::id()).unwrap_or(0);
            // Listed before the environments are read: a pid used again in between has another
            // start time than the one `kill_recorded` checks right before each signal.
            list_processes().map(|rows| marked(&rows, me, &mark, marks_of))
        })
        .await;
        let left = match left {
            Ok(Ok(left)) => left,
            Ok(Err(e)) => {
                tracing::warn!(run_id, error = %e, "could not look for what the run left running");
                break;
            }
            Err(_) => break,
        };
        if left.is_empty() {
            break;
        }
        let pids = ended.add(&left, grace).await;
        tracing::info!(run_id, ?pids, "ended what the run left running");
    }
    ended
}

/// Whether `pids` were all started by run `run_id` of `home`, by the same proof; none are not.
pub async fn all_of_run(run_id: &str, home: &Path, pids: Vec<i32>) -> bool {
    if pids.is_empty() {
        return false;
    }
    let mark = (run_id.to_owned(), home.to_owned());
    tokio::task::spawn_blocking(move || {
        let me = i32::try_from(std::process::id()).unwrap_or(0);
        list_processes().is_ok_and(|rows| all_marked(&rows, me, &mark, &pids, marks_of))
    })
    .await
    .unwrap_or(false)
}

/// The run is still going, so what it holds in the background is below this daemon, which counts
/// here: such a server was asked about all the same (real Claude, 12/23). Not the agent itself,
/// this daemon's own child.
fn all_marked(
    rows: &[ProcRow],
    me: i32,
    mark: &Mark,
    pids: &[i32],
    marks: impl Fn(&[i32]) -> HashMap<i32, Mark>,
) -> bool {
    let mut not = above(rows, me);
    not.extend(rows.iter().filter(|r| r.ppid == me).map(|r| r.pid));
    let marks = marks(pids);
    pids.iter()
        .all(|p| !not.contains(p) && marks.get(p) == Some(mark))
}

/// The processes that carry `mark`, without this daemon, what it was started from and what it
/// started: an agent can start the daemon, which then has that run's mark and hands it on.
fn marked(
    rows: &[ProcRow],
    me: i32,
    mark: &Mark,
    marks: impl Fn(&[i32]) -> HashMap<i32, Mark>,
) -> Vec<ProcRef> {
    let ours = family(rows, me);
    let others: Vec<i32> = rows
        .iter()
        .map(|r| r.pid)
        .filter(|p| *p > 1 && !ours.contains(p))
        .collect();
    let marks = marks(&others);
    rows.iter()
        .filter(|r| marks.get(&r.pid) == Some(mark))
        .map(ProcRow::as_ref)
        .collect()
}

/// `me` and its ancestors.
fn above(rows: &[ProcRow], me: i32) -> HashSet<i32> {
    let parent: HashMap<i32, i32> = rows.iter().map(|r| (r.pid, r.ppid)).collect();
    let mut out = HashSet::from([me]);
    let mut up = me;
    while let Some(p) = parent.get(&up).filter(|p| **p > 1) {
        if !out.insert(*p) {
            break;
        }
        up = *p;
    }
    out
}

/// `me`, its ancestors and its descendants.
fn family(rows: &[ProcRow], me: i32) -> HashSet<i32> {
    let mut out = above(rows, me);
    let mut below = HashSet::from([me]);
    loop {
        let more: Vec<i32> = rows
            .iter()
            .filter(|r| below.contains(&r.ppid) && !below.contains(&r.pid))
            .map(|r| r.pid)
            .collect();
        if more.is_empty() {
            break;
        }
        below.extend(more);
    }
    out.extend(below);
    out
}

/// Read from the kernel, where environment and arguments are apart: a process that only names a run
/// in its arguments has no mark. Another user's processes, and on macOS Apple's own programs,
/// do not show theirs.
fn marks_of(pids: &[i32]) -> HashMap<i32, Mark> {
    let pids: Vec<Pid> = pids
        .iter()
        .filter_map(|p| u32::try_from(*p).ok())
        .map(Pid::from_u32)
        .collect();
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&pids),
        ProcessRefreshKind::new().with_environ(UpdateKind::Always),
    );
    sys.processes()
        .iter()
        // On Linux threads are listed too.
        .filter(|(_, p)| p.thread_kind().is_none())
        .filter_map(|(pid, p)| {
            let var = |name: &str| {
                p.environ()
                    .iter()
                    .find_map(|v| v.to_str()?.strip_prefix(name)?.strip_prefix('='))
            };
            let mark = (
                var("CAPTAIN_RUN_ID")?.to_owned(),
                PathBuf::from(var("CAPTAIN_HOME")?),
            );
            Some((i32::try_from(pid.as_u32()).ok()?, mark))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};

    use super::*;

    const GRACE: Duration = Duration::from_secs(2);

    #[allow(clippy::similar_names)]
    fn row(pid: i32, ppid: i32) -> ProcRow {
        ProcRow {
            pid,
            ppid,
            pgid: pid,
            start: format!("s{pid}"),
        }
    }

    #[test]
    fn the_daemon_and_its_family_are_never_marked() {
        // 5 started the daemon (10), which started 11, which started 12; 20 detached.
        let rows = [row(5, 1), row(10, 5), row(11, 10), row(12, 11), row(20, 1)];
        let mark: Mark = ("r_1".into(), "/h".into());
        let all = |pids: &[i32]| pids.iter().map(|p| (*p, mark.clone())).collect();
        let got = marked(&rows, 10, &mark, all);
        assert_eq!(got, vec![rows[4].as_ref()]);
    }

    #[test]
    fn what_a_live_run_holds_is_its_own_and_the_daemon_is_not() {
        // The daemon (10), started by 5, runs an agent (11) with a server (12); 20 detached, 21 is
        // another run's.
        let rows = [
            row(5, 1),
            row(10, 5),
            row(11, 10),
            row(12, 11),
            row(20, 1),
            row(21, 11),
        ];
        let mark: Mark = ("r_1".into(), "/h".into());
        let own = |pids: &[i32]| {
            all_marked(&rows, 10, &mark, pids, |asked| {
                let of = |p: &i32| if *p == 21 { "r_2" } else { "r_1" };
                asked
                    .iter()
                    .map(|p| (*p, (of(p).to_owned(), mark.1.clone())))
                    .collect()
            })
        };
        assert!(own(&[12]) && own(&[20]) && own(&[12, 20]));
        for pid in [5, 10, 11, 21] {
            assert!(!own(&[12, pid]), "{pid}");
        }
    }

    #[test]
    fn a_hook_its_shell_and_what_it_runs_are_no_work() {
        // The agent (10); a hook's shell (11) and `capi` (12), which runs the person's status line
        // (13); a server (14) and its child (15).
        let rows = [
            row(10, 1),
            row(11, 10),
            row(12, 11),
            row(13, 12),
            row(14, 10),
            row(15, 14),
        ];
        let command = |pid: i32| {
            let of = match pid {
                10 => "claude --settings /h/runs/r_1/settings.json",
                11 => "/bin/sh -c '/my apps/capi' hook statusline",
                12 => "/my apps/capi hook statusline",
                13 => "bash line.sh",
                _ => "node server.js",
            };
            Some(of.to_owned())
        };
        let got = hooks_among(&rows, &[10, 11, 12, 13, 14, 15], command);
        assert_eq!(got, HashSet::from([11, 12, 13]));
    }

    #[test]
    fn another_run_or_home_is_another_mark() {
        let rows = [row(20, 1), row(21, 1), row(22, 1)];
        let marks = |_: &[i32]| {
            HashMap::from([
                (20, ("r_2".to_owned(), PathBuf::from("/h"))),
                (21, ("r_1".to_owned(), PathBuf::from("/copy"))),
            ])
        };
        assert!(marked(&rows, 10, &("r_1".into(), "/h".into()), marks).is_empty());
    }

    /// Starts `program` as an agent's shell does with `( … & )`; its pid.
    fn detached(program: &str, run: &str, home: &str) -> i32 {
        // The arguments after `sh -c` name the run too, in every case.
        let out = Command::new("/bin/sh")
            .args(["-c", &format!("( {program} >/dev/null 2>&1 & echo $! )")])
            .env("CAPTAIN_RUN_ID", run)
            .env("CAPTAIN_HOME", home)
            .stderr(Stdio::null())
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
    }

    /// The same outside any run, as the person's own terminal starts one.
    fn unmarked() -> std::process::Child {
        let exe = std::env::current_exe().unwrap();
        Command::new(exe)
            .arg("left_behind::tests::waits")
            .env("LEFT_BEHIND_WAITS", "1")
            .env_remove("CAPTAIN_RUN_ID")
            .env_remove("CAPTAIN_HOME")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    fn alive(pid: i32) -> bool {
        list_processes().unwrap().iter().any(|r| r.pid == pid)
    }

    /// A program of ours that waits: this test binary, running only [`waits`].
    fn waiter() -> String {
        let exe = std::env::current_exe().unwrap();
        format!(
            "LEFT_BEHIND_WAITS=1 '{}' left_behind::tests::waits",
            exe.display()
        )
    }

    #[test]
    fn waits() {
        if std::env::var_os("LEFT_BEHIND_WAITS").is_some() {
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    #[tokio::test]
    async fn a_detached_process_ends_with_its_run_and_no_other_does() {
        let (run, home) = (format!("r_{}", uuid_like()), "/nowhere/home");
        // Its own name too: the same test at work in another checkout ended this one.
        let other = format!("r_{}", uuid_like());
        let mine = detached(&waiter(), &run, home);
        let other_run = detached(&waiter(), &other, home);
        let other_home = detached(&waiter(), &run, "/nowhere/copy");
        let named_only = detached(&format!("{} CAPTAIN_RUN_ID={run}", waiter()), &other, home);
        let mut persons = unmarked();
        // The shell has to become the program first.
        tokio::time::sleep(Duration::from_millis(500)).await;

        let person = i32::try_from(persons.id()).unwrap();
        assert!(all_of_run(&run, Path::new(home), vec![mine]).await);
        assert!(!all_of_run(&run, Path::new(home), Vec::new()).await);
        for pid in [other_run, other_home, named_only, person] {
            assert!(!all_of_run(&run, Path::new(home), vec![mine, pid]).await);
        }
        let ended = end(&run, Path::new(home), &[], GRACE).await;

        assert_eq!(ended.pids, vec![mine]);
        assert!(!alive(mine));
        assert!(persons.try_wait().unwrap().is_none());
        persons.kill().unwrap();
        persons.wait().unwrap();
        let others = [(other.as_str(), home), (run.as_str(), "/nowhere/copy")];
        for pid in [other_run, other_home, named_only] {
            assert!(alive(pid));
        }
        for (r, h) in others {
            end(r, Path::new(h), &[], GRACE).await;
        }
        for pid in [other_run, other_home, named_only] {
            assert!(!alive(pid));
        }
    }

    /// macOS does not show the environment of Apple's own programs, not even to the same user: this
    /// one has the mark and nobody can tell, so it stays.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn what_macos_does_not_let_us_read_is_left_alone() {
        let (run, home) = (format!("r_{}", uuid_like()), "/nowhere/home");
        let hidden = detached("/bin/sleep 60", &run, home);
        tokio::time::sleep(Duration::from_millis(500)).await;
        let read = marks_of(&[hidden]);

        let ended = end(&run, Path::new(home), &[], GRACE).await;

        let stayed = alive(hidden);
        if stayed {
            kill_recorded(&[start_of(hidden)], GRACE, list_processes).await;
        }
        assert_eq!((read, ended.pids, stayed), (HashMap::new(), vec![], true));
    }

    #[cfg(target_os = "macos")]
    fn start_of(pid: i32) -> ProcRef {
        let rows = list_processes().unwrap();
        rows.iter().find(|r| r.pid == pid).unwrap().as_ref()
    }

    #[test]
    fn nothing_readable_is_nothing_ended() {
        let rows = [row(20, 1), row(21, 1)];
        let none = |_: &[i32]| HashMap::new();
        assert!(marked(&rows, 10, &("r_1".into(), "/h".into()), none).is_empty());
    }

    fn uuid_like() -> String {
        format!("{}-{:?}", std::process::id(), std::time::Instant::now())
            .replace([' ', '{', '}', ':', ','], "")
    }
}
