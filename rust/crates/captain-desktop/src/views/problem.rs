//! Why the daemon said no, in words for the person. Its messages are English with ids, because
//! agents read them too; a page shows these words instead. A message nobody reworded stays as the
//! daemon wrote it: raw English says more than "something went wrong".

use captain_protocol::{CaptainError, ErrorCode};

use crate::{t, tf};

/// The reason alone, for a page that says itself what failed.
#[must_use]
pub fn reason(e: &CaptainError) -> String {
    known(e).unwrap_or_else(|| e.body.message.clone())
}

/// A notice that only says the daemon was away: it stops being true once connected. In either
/// language, because the language may change while one is shown.
#[must_use]
pub fn was_offline(notice: &str) -> bool {
    notice.contains("没连上 Quoll 后台，连上后再试") // lang: as-is
        || notice.contains("onnected to the Quoll daemon; try again once connected")
}

/// The reason, when it is one this app has words for.
#[must_use]
pub fn known(e: &CaptainError) -> Option<String> {
    // The daemon can be an older one than the app.
    let message = captain_protocol::renamed(&e.body.message);
    let m = &*message;
    // Refused at once by a daemon that answers, so "not connected" would be wrong.
    if m.contains("safe mode") {
        return Some(own(t!(
            "Quoll 后台连续崩溃，进了安全模式，不启动新的运行；点窗口顶部的“重启”",
            "the Quoll daemon crashed repeatedly and is in safe mode, so it starts nothing new; click “restart” at the top of the window"
        )));
    }
    if m.contains("need the daemon web port") {
        return Some(own(t!(
            "Quoll 后台的网页端口没开（可能被别的程序占用），登录后回不来；空出端口后重启后台",
            "the Quoll daemon's web port is not open (another program may use it), so a sign-in cannot come back; free the port, then restart the daemon"
        )));
    }
    if let Some((program, _)) = m.split_once(" is not installed, or not on the daemon's PATH") {
        let what = if program == "claude" {
            "Claude Code"
        } else {
            program
        };
        return Some(tf!(
            "没找到 {program}：先装 {what}；装过的话，在能用 {program} 的终端里跑 capi daemon install",
            "{program} was not found: install {what}; if it is installed, run `capi daemon install` in a terminal where {program} works"
        ));
    }
    let first = e.body.data.as_ref().and_then(|d| d["mergeFirst"].as_str());
    if let Some((_, n)) = first.and_then(|url| url.rsplit_once('/')) {
        return Some(tf!(
            "它叠在 #{n} 上，现在合并只会进 #{n}，不会进主分支；先合并 #{n}",
            "it is stacked on #{n}, so it would go into #{n} and not into the default branch; merge #{n} first"
        ));
    }
    if let Some(why) = no_room(m).map(own).or_else(|| settings(m)) {
        return Some(why);
    }
    match e.code() {
        ErrorCode::DaemonUnavailable => {
            return Some(own(t!(
                "没连上 Quoll 后台，连上后再试",
                "not connected to the Quoll daemon; try again once connected"
            )));
        }
        ErrorCode::Internal => {
            // SQLite's own words, from `captain-core`.
            if m.contains("database or disk is full") {
                return Some(own(t!(
                    "磁盘满了，存不下；清出一些空间再试",
                    "the disk is full, so it could not be saved; free some space and try again"
                )));
            }
            if m.contains("database is locked") {
                return Some(own(t!(
                    "别的程序正占着 Quoll 的数据库；关掉它再试",
                    "another program is holding Quoll's database; close it and try again"
                )));
            }
            if let Some(why) = with_place(m) {
                return Some(why);
            }
            if let Some(why) = git_says(m) {
                return Some(tf!("git 出错：{why}", "git failed: {why}"));
            }
            return Some(tf!(
                "Quoll 内部出错：{m}",
                "Quoll hit an internal error: {m}"
            ));
        }
        _ => {}
    }
    with_place(m).or_else(|| input(m)).or_else(|| {
        runs(m)
            .or_else(|| captain(m))
            .or_else(|| tasks(m))
            .or_else(|| trials(m))
            .or_else(|| pages(m))
            .or_else(|| sign_ins(m))
            .or_else(|| anywhere(e.code(), m))
            .map(own)
    })
}

fn own(s: &str) -> String {
    s.to_owned()
}

/// The system's own words when it starts no further program or opens no further file.
fn no_room(m: &str) -> Option<&'static str> {
    let programs = m.contains("spawn") && m.contains("Resource temporarily unavailable");
    (programs || m.contains("Too many open files")).then(|| {
        t!(
            "这台电脑上开着的程序太多，起不了新的；关掉一些再试",
            "too many programs are open on this computer to start another; close some and try again"
        )
    })
}

/// The words the system and SQLite use for a full disk.
#[must_use]
pub fn disk_is_full(m: &str) -> bool {
    m.contains("No space left on device") || m.contains("database or disk is full")
}

/// The disk itself failed, in the system's words or `SQLite`'s.
#[must_use]
pub fn disk_fails(m: &str) -> bool {
    m.contains("disk I/O error") || m.contains("Input/output error")
}

/// config.json has a mistake in it, and Quoll does not guess past it. Which one stays in the
/// JSON reader's words, with its line: that is what the person looks for in the file.
fn settings(m: &str) -> Option<String> {
    let (_, what) = m.split_once("your settings can't be used: ")?;
    let what = what
        .split_once(" (correct the file")
        .map_or(what, |(w, _)| w);
    let what = what
        .strip_prefix("config.json")
        .map_or(what, |w| w.trim_start_matches([':', ' ']));
    Some(tf!(
        "Quoll 文件夹里的 config.json 写错了，改好再试（{what}）",
        "config.json in Quoll's folder has a mistake; correct it, then try again ({what})"
    ))
}

/// What git itself said, out of "git worktree add --quiet /long/path … failed (128): fatal: …"
/// (`domains/git/cmd.rs`): the command and its paths hid the reason on a one-line notice.
fn git_says(m: &str) -> Option<&str> {
    let (_, said) = m.strip_prefix("git ")?.split_once(" failed (")?;
    let (_, said) = said.split_once("): ")?;
    let why = said
        .lines()
        .find_map(|l| {
            l.strip_prefix("fatal: ")
                .or_else(|| l.strip_prefix("error: "))
        })
        .unwrap_or(said)
        .trim();
    (!why.is_empty()).then_some(why)
}

/// [`known`] for a reason inside a longer text, a card's: there is no error code then.
#[must_use]
pub fn in_text(m: &str) -> Option<String> {
    if disk_is_full(m) {
        return Some(own(t!("磁盘满了", "the disk is full")));
    }
    if disk_fails(m) {
        return Some(own(t!(
            "磁盘读写出错",
            "the disk could not be read or written"
        )));
    }
    let stopped = || {
        if m.contains(" was stopped before it started") {
            return Some(own(t!(
                "它还没启动就被停掉了",
                "it was stopped before it started"
            )));
        }
        if run_is_over(m) {
            return Some(own(t!(
                "它的程序已经退出了",
                "its program has already ended"
            )));
        }
        m.contains("the daemon is stopping")
            .then(|| own(t!("Quoll 当时正在关闭", "Quoll was closing then")))
    };
    no_room(m)
        .map(own)
        .or_else(|| settings(m))
        .or_else(stopped)
        .or_else(|| with_place(m))
        .or_else(|| git_says(m).map(own))
}

const NO_REPO: &str = " has no repository to run in: ";

fn folder_gone(p: &str) -> String {
    // A task's own folder: Captain makes it again from the task's branch.
    if p.contains("/worktrees/t_") {
        return tf!(
            "任务的工作目录 {p} 被删掉了，重试时 Quoll 会重新建一个",
            "the task's folder {p} was deleted; Quoll makes it again when you retry"
        );
    }
    tf!(
        "找不到文件夹 {p}，可能被移走或删掉了，放回原处就能继续",
        "the folder {p} is missing; it may have been moved or deleted, and it works again once it is back"
    )
}

/// Refusals about a folder keep its path: which folder is the whole point.
fn with_place(m: &str) -> Option<String> {
    // The task it is about, with its id, comes before the folder.
    let m = m.split_once(NO_REPO).map_or(m, |(_, why)| why);
    let before = |end: &str| m.split_once(end).map(|(p, _)| p);
    if let Some((_, p)) = before(" is not there").and_then(|m| m.split_once("the folder ")) {
        return Some(folder_gone(p));
    }
    if let Some(p) = before(" does not exist") {
        let p = p.strip_prefix("the workspace ").unwrap_or(p);
        if p.starts_with('/') {
            return Some(folder_gone(p));
        }
    }
    if let Some((_, p)) = m.split_once("Quoll may not read ") {
        return Some(tf!(
            "系统不让 Quoll 读 {p}，请在系统设置 > 隐私与安全性 > 文件与文件夹里允许，然后重启后台",
            "Quoll may not read {p}: allow it in System Settings > Privacy & Security > Files and Folders, then restart the daemon"
        ));
    }
    if let Some(p) = before(" is not a git repository") {
        let p = p.strip_prefix("workspace ").unwrap_or(p);
        return Some(tf!("{p} 不是 git 仓库", "{p} is not a git repository"));
    }
    if let Some(p) = before(" is in Quoll's home, not a repository") {
        return Some(tf!(
            "{p} 是 Quoll 自己的文件夹，不能当仓库用",
            "{p} is Quoll's own folder, not a repository to work in"
        ));
    }
    if let Some(p) = before(" has no commit on its default branch") {
        return Some(tf!(
            "{p} 的默认分支还没有提交，先提交一次再开始",
            "{p} has no commit on its default branch yet; commit something first"
        ));
    }
    // The reason first: the path is long, and a notice may show only its first line.
    before(" exists but is not a worktree of this repository").map(|p| {
        tf!(
            "放代码的文件夹里有 Quoll 不认识的文件，它不会覆盖；把这个文件夹挪走再试：{p}",
            "its code folder holds files Quoll does not know and will not overwrite; move this folder away and try again: {p}"
        )
    })
}

/// What a task was given and can't take (`domains/tasks/input.rs`).
fn input(m: &str) -> Option<String> {
    let quoted = |start: &str| m.strip_prefix(start)?.split_once('"');
    if let Some((name, rest)) = quoted("there is no model \"") {
        let meant = rest.strip_prefix("; did you mean ")?.trim_end_matches('?');
        return Some(tf!(
            "没有叫「{name}」的模型，是不是 {meant}？",
            "there is no model “{name}”; did you mean {meant}?"
        ));
    }
    if let Some((name, _)) = quoted("there is no effort \"") {
        return Some(tf!(
            "没有「{name}」这一档，可以填 low、medium、high、xhigh、max",
            "there is no effort “{name}”; use low, medium, high, xhigh or max"
        ));
    }
    Some(own(if m.contains("a model is one word") {
        t!(
            "模型只填名字，比如 sonnet",
            "give the model's name alone, like sonnet"
        )
    } else if m.contains("a task needs a title") {
        t!("标题不能是空的", "a task needs a title")
    } else if m.contains("too long to start an agent with") {
        t!(
            "说明和验收标准太长，agent 启动不了；把长的部分放进文件，在说明里写上文件名",
            "the brief and acceptance criteria are too long to start an agent with; put the long part in a file and name it in the brief"
        )
    } else {
        return None;
    }))
}

/// "run r_… is exited", and nothing else.
fn run_is_over(m: &str) -> bool {
    let ended = ["exited", "killed", "interrupted", "failed"];
    m.strip_prefix("run r_")
        .and_then(|m| m.split_once(" is "))
        .is_some_and(|(_, state)| ended.contains(&state))
}

fn runs(m: &str) -> Option<&'static str> {
    let has = |s: &str| m.contains(s);
    Some(if run_is_over(m) {
        t!(
            "这个 agent 已经结束了，所以没有做成",
            "this agent has already ended, so nothing was done"
        )
    } else if has(" was stopped before it started") {
        t!(
            "还没启动就被停掉了，要做就再开始一次",
            "it was stopped before it started; start it again if you want it"
        )
    } else if has(" already has a worker running") {
        t!(
            "这个任务已经有 agent 在做",
            "an agent is already working on this task"
        )
    } else if has(" already has a leader running") && !has(" has ended and ") {
        t!(
            "这个任务已经有负责人",
            "this task already has a leader at work"
        )
    } else if has(" has ended and ") && has(" already has a ") {
        t!(
            "这个 agent 已经结束，任务由另一个 agent 接着做",
            "this agent has ended and another one is on the task now"
        )
    } else if has(" has ended; nothing to take over") {
        t!(
            "这个 agent 已经结束，没有可接管的",
            "this agent has ended, so there is nothing to take over"
        )
    } else if has(" has no live terminal") {
        t!(
            "这个 agent 的终端已经关了",
            "this agent's terminal is closed"
        )
    } else if has(" has no session to resume") {
        t!(
            "找不到之前的会话，接不上；重新开始一次",
            "its earlier session is gone, so it can't be resumed; start it again"
        )
    } else if has(" is already being verified") {
        t!("这个任务正在验收", "this task is already being verified")
    } else if m.starts_with("ask ") && has(" is already ") {
        t!(
            "这张卡片已经处理过了",
            "this card has already been answered"
        )
    } else if has("no longer waiting for a decision on") {
        t!(
            "agent 已经不等这个决定了",
            "the agent is no longer waiting for this decision"
        )
    } else {
        return None;
    })
}

fn captain(m: &str) -> Option<&'static str> {
    let has = |s: &str| m.contains(s);
    Some(if has("Quoll is open in a terminal") {
        t!(
            "Quoll 正在终端里开着，请在那里跟它说",
            "Quoll is open in a terminal; talk to it there"
        )
    } else if has("Claude has not been trusted in") || has("waits for you to trust its folder") {
        t!(
            "Quoll 还没启动：要先信任它的文件夹",
            "Quoll has not started: trust its folder first"
        )
    } else if has("there is a newer message") {
        t!(
            "后面还有更新的消息，先撤回那一条",
            "there is a newer message; take that one back first"
        )
    } else if has("has not reached Quoll yet") {
        t!(
            "消息还没送到 Quoll，过一会儿再试",
            "the message has not reached Quoll yet; try again in a moment"
        )
    } else if has("already answered this message") || has("turn ended before it could be stopped") {
        t!(
            "Quoll 已经回复完了，撤不回来",
            "Quoll has already answered it"
        )
    } else if has("there is no message to take back")
        || has("is not working on this message now")
        || has("there is nothing to take back")
    {
        t!(
            "现在没有可以撤回的消息",
            "there is no message to take back right now"
        )
    } else if has("terminal has a question open or text typed in it") {
        t!(
            "Quoll 的终端里有没答的问题或没发的字，先处理掉",
            "Quoll's terminal has an open question or unsent text; deal with that first"
        )
    } else {
        return None;
    })
}

fn tasks(m: &str) -> Option<&'static str> {
    let has = |s: &str| m.contains(s);
    Some(if has("this dependency would create a cycle") {
        t!(
            "这样会变成互相等，谁也开始不了",
            "the tasks would wait for each other and none could start"
        )
    } else if has(" is not a sibling at the target position") {
        t!(
            "那里的任务刚刚变过，请再拖一次",
            "the tasks there have just changed; drag it again"
        )
    } else if has("run(s) in this subtree are still active") {
        t!(
            "它或它的子任务还有 agent 在跑，先停掉",
            "an agent is still running on it or a subtask; stop that first"
        )
    } else if has("would deadlock with the task tree") {
        t!(
            "会卡死：上级要等子任务都做完，子任务就不能再等上级",
            "it would deadlock: a parent waits for all its subtasks, so a subtask can't wait for its parent"
        )
    } else if has("a task cannot block itself") {
        t!("任务不能等自己", "a task can't wait for itself")
    } else if has("cannot move under itself or its descendant") {
        t!(
            "不能移到自己或自己的子任务下面",
            "a task can't move under itself or its own subtasks"
        )
    } else if has("tree already has worktrees in its repository") {
        t!(
            "已经在这个仓库里开工了，不能再换仓库",
            "work has already started in its repository, so the repository can't change"
        )
    } else if has("tree works in no repository") {
        t!(
            "这个任务不在仓库里工作",
            "this task does not work in a repository"
        )
    } else if has("a plan check of ") && has("running") {
        t!(
            "计划还在检查，等检查完再来",
            "the plan is still being checked; wait for that to finish"
        )
    } else if has(" has no subtasks to check") {
        t!(
            "还没有子任务，没什么可检查的",
            "there are no subtasks to check yet"
        )
    } else if has("no draft plan to review under") {
        t!(
            "没有等审阅的计划：可能已经批准了",
            "there is no plan waiting for review; it may already be approved"
        )
    } else if has(" is paused: no agent would read the comments") {
        t!(
            "任务暂停着，没有 agent 会看到。先点「继续」，再发",
            "the task is paused, so no agent would see it: click Resume, then send"
        )
    } else if has("a comment needs a body") {
        t!("评论不能是空的", "a comment can't be empty")
    } else if has("\" appears more than once in the ") {
        t!(
            "选中的文字出现了不止一次，多选几个字",
            "the selected text appears more than once; select a few more words"
        )
    } else if has("\" is not in the task's ") {
        t!(
            "选中的文字已经被改掉了，重新选一次",
            "the selected text has changed; select it again"
        )
    } else {
        return None;
    })
}

fn trials(m: &str) -> Option<&'static str> {
    let has = |s: &str| m.contains(s);
    Some(if has("the daily trial budget is ") {
        t!(
            "今天评测的钱不够这一次用：把这次的预算调小，或在 config.json 里调高 trials.dailyBudgetUsd",
            "today's budget for evals does not cover this one: lower its budget, or raise trials.dailyBudgetUsd in config.json"
        )
    } else if has("past trials on tasks of this size cost ") {
        t!(
            "按以前的花费，这次的预算不够：调高预算，或少比几个",
            "going by past costs, the budget is too small: raise it, or compare fewer"
        )
    } else if has(" has subtasks") {
        t!(
            "这个任务有子任务，评测只能用在没有子任务的任务上",
            "this task has subtasks; an eval runs only on a task without any"
        )
    } else if has(" has a live run (") {
        t!(
            "还有 agent 在做这个任务，先停下它",
            "an agent is still working on this task; stop it first"
        )
    } else if has(" already has trial ") {
        t!(
            "这个任务已经有一个评测，等它跑完或先停掉",
            "this task already has an eval; wait for it or stop it first"
        )
    } else if m.starts_with("trial ") && (has("wait for it to finish") || has("is still running")) {
        t!(
            "评测还没跑完，等它跑完或先停掉",
            "the eval is still running; wait for it or stop it first"
        )
    } else if m.starts_with("trial ") && has(", not running") {
        t!("评测已经不在跑了", "the eval is no longer running")
    } else if m.starts_with("variant ") && has(" never ran") {
        t!("这个变体没有跑过", "this variant never ran")
    } else if has("cleaned up") && has("branch") {
        t!(
            "这个变体的代码已经清理掉了",
            "this variant's code has been cleaned up"
        )
    } else if has("a pick would replace") || has("before picking again") {
        t!(
            "任务自己还有改动，选变体会盖掉它们；先提交或丢弃",
            "the task has changes of its own that a pick would replace; commit or discard them first"
        )
    } else {
        return None;
    })
}

/// Files, wiki pages and artifacts.
fn pages(m: &str) -> Option<&'static str> {
    let has = |s: &str| m.contains(s);
    Some(
        if has(" has no files yet") || has(" has no worktree or branch yet") {
            t!(
                "这个任务还没有文件，开始之后才有",
                "this task has no files yet; they appear once it starts"
            )
        } else if has("no such file: ") {
            t!("文件已经不在了", "the file is gone")
        } else if m.starts_with("path leaves the worktree: ") {
            // The daemon does not say which: whether a file outside exists is not for an agent.
            t!(
                "这是个链接，指到了仓库外面，或者指的文件已经没了，所以不显示",
                "this is a link that leads out of the repository, or to a file that is gone, so it is not shown"
            )
        } else if m.ends_with(" is not a file") {
            t!("这是一个文件夹，不是文件", "this is a folder, not a file")
        } else if has(" browsers are running already") {
            t!(
                "同时开着的浏览器到上限了，先关掉别的任务的一个",
                "no more browsers may be open at once; close another task's first"
            )
        } else if has("search failed: timed out") {
            t!(
                "仓库太大，15 秒没搜完：多打几个字再搜",
                "the repository is too big to search in 15 seconds: type more and search again"
            )
        } else if m.ends_with(" is not in this diff") {
            t!("这个文件现在没有改动", "this file has no changes any more")
        } else if m.starts_with("slug \"") && m.ends_with("\" is taken") {
            t!(
                "已经有同名的页面，换个名字",
                "a page with this name already exists; pick another name"
            )
        } else {
            return None;
        },
    )
}

/// The address a browser on another device landed on after signing in to a connector.
fn sign_ins(m: &str) -> Option<&'static str> {
    Some(
        if m.contains("paste the whole address") || m.contains("No code in the reply") {
            t!(
                "要粘贴登录后浏览器地址栏里的整个地址，里面有 /oauth/callback?",
                "paste the whole address the browser landed on; it has /oauth/callback? in it"
            )
        } else if m.contains("This sign-in link") {
            t!(
                "这次登录已经作废，重新点“登录”再来一次",
                "that sign-in is no longer valid; click “Sign in” and start again"
            )
        } else {
            return None;
        },
    )
}

/// What any call can answer; last, so a more exact reason wins.
fn anywhere(code: ErrorCode, m: &str) -> Option<&'static str> {
    // core `cas_load`: "task t_… is at version 5, not 4".
    if m.contains(" is at version ") {
        return Some(t!(
            "刚被别处改过，看一眼最新内容再试",
            "it was just changed elsewhere; look at the latest version and try again"
        ));
    }
    if m.contains(" is too large to send") {
        return Some(t!(
            "内容太多，一次读不出来",
            "there is too much here to load at once"
        ));
    }
    if m.contains(" is archived") {
        return Some(t!(
            "已经归档了，先恢复再改",
            "it is archived; restore it first"
        ));
    }
    (code == ErrorCode::NotFound && m.starts_with("no ")).then(|| {
        t!(
            "找不到了，可能已经被删除",
            "it is no longer there; it may have been deleted"
        )
    })
}

#[cfg(test)]
#[path = "problem_tests.rs"]
mod tests;
