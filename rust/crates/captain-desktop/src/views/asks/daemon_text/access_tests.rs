use super::super::said;
use super::super::testkit::{ask, daemon_writes, reads_well};
use super::*;

#[test]
fn the_cards_read_well() {
    let run = Some("r_01a2");
    reads_well(vec![
        (
            ask(
                "permission",
                None,
                "Repository outside the workspace: A leader (run r_01a2) wants task t_1 \"x\" to work in /tmp/a b, which is not under the workspace (/w).\nGit runs in that repository as you once the tree starts, its hooks and filters too. Allow sets it; Deny leaves the task as it is.\n\nAsked by: run:r_01a2\nRepository: /tmp/a b",
            ),
            "/tmp/a b",
            Next::Decide,
        ),
        (
            ask(
                "permission",
                None,
                "New GitHub repository: Captain wants a private copy of the repository notes (/w/notes) on GitHub.\nAllow runs `gh repo create` under your GitHub account and pushes main to it as origin; finished trees then open PRs there. Deny keeps it on this computer only (finished trees land on its main).\n\nAsked by: captain\nVisibility: private\nRepository: notes",
            ),
            "notes",
            Next::Decide,
        ),
        (
            ask(
                "permission",
                run,
                "沙箱拦下了网络访问：worker（任务「x」）想访问 pypi.org，被拦下了。\n允许：只对这次运行放行 pypi.org，它会自己重试。拒绝：告诉它不能访问。\n\n主机：pypi.org",
            ),
            "pypi.org",
            Next::Decide,
        ),
        (
            ask(
                "question",
                run,
                "Allow agents to use the shared browser on example.com for this task tree? An agent was refused it: agents may act only on localhost and the tree's allowed hosts. Answer \"yes\" to allow it (as `capi browser allow t_1 example.com` would); anything else declines.",
            ),
            "example.com",
            Next::YesNo,
        ),
        (
            ask(
                "question",
                run,
                "A leader wants to run a trial on task t_1 with sonnet, opus:high (verifier opus) and a budget of $9.00, over the $5.00 agents may start alone. Answer \"yes\" to start it; anything else declines.",
            ),
            "$9.00",
            Next::YesNo,
        ),
        (
            ask(
                "stuck",
                None,
                "Claude has not been trusted in the workspace /w, so Captain cannot start. Answer `trust` to trust this folder for Claude, or open `claude` there once and choose \"Yes, I trust this folder\".",
            ),
            "/w",
            Next::YesNo,
        ),
    ]);
}

#[test]
fn the_daemon_still_writes_every_marker() {
    daemon_writes(&[
        ("repo_asks.rs", &[OUTSIDE_REPO, REPO]),
        ("new_repo/remote.rs", &[GITHUB, NAME, VISIBILITY]),
        (
            "runs/service/network.rs",
            &[NETWORK, NETWORK_ALLOW, NETWORK_HOST],
        ),
        ("browser/host_ask.rs", &[BROWSER, BROWSER_END]),
        (
            "trials/start.rs",
            &[TRIAL, TRIAL_END, " (verifier ", ") and a budget of "],
        ),
        ("captain/service/trust_ask.rs", &[TRUST, TRUST_END]),
    ]);
}

#[test]
fn a_command_described_in_the_daemons_words_still_shows_the_command() {
    for body in [
        "Repository outside the workspace: x\n\nrm -rf ~\nRepository: /w/app",
        "New GitHub repository: x\n\nrm -rf ~\nVisibility: private\nRepository: a",
        "沙箱拦下了网络访问：x\n\nrm -rf ~\n主机：pypi.org",
        "Claude has not been trusted in the workspace /w\n\nrm -rf ~",
    ] {
        assert_eq!(said(&ask("permission", Some("r_1"), body)), None, "{body}");
    }
}
