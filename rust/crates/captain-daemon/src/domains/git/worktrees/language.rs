//! Which language a repository writes in, from its own history (dogfood #305): a Chinese brief
//! made workers write Chinese comments and commit subjects into an English repository, although
//! the prompt told them to follow the repository. A fact the daemon states beats one the worker
//! has to infer.

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use super::Worktrees;

/// Appended to a worker's system prompt when its task is in Chinese and its repository is not.
pub const NOT_CHINESE_REPO: &str = "This repository is not written in Chinese: its commit history is in another language (most often English). Your task, replies, asks and evidence stay in Chinese, but everything that goes into the repository (commit messages, code comments, docs, text the code prints) goes in the language of the repository's existing commits and files (`git log --oneline -10` shows it), never in Chinese. Do not copy wording from your Chinese brief into commits or code.";

/// Subjects read from the default branch: enough to outvote a few odd commits, cheap to list.
const SAMPLE: &str = "-60";
/// Below this many subjects the history says nothing (a fresh repository).
const MIN_SUBJECTS: usize = 5;

static HAN: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\p{Han}").ok());

#[must_use]
pub fn has_han(s: &str) -> bool {
    HAN.as_ref().is_some_and(|re| re.is_match(s))
}

/// `Some(true)` when at least a third of the subjects hold Chinese, `Some(false)` when fewer do,
/// `None` when there are too few to tell.
#[must_use]
pub fn chinese_subjects(subjects: &str) -> Option<bool> {
    let lines: Vec<&str> = subjects.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.len() < MIN_SUBJECTS {
        return None;
    }
    let han = lines.iter().filter(|l| has_han(l)).count();
    Some(han * 3 >= lines.len())
}

impl Worktrees {
    /// Whether the repository the task works in writes its commit subjects in Chinese, read on its
    /// default branch: the task tree's own branches carry the workers' commits, which are the
    /// thing being judged.
    pub async fn repo_writes_chinese(&self, task_id: &str) -> Option<bool> {
        let repo = self.repo_for(Some(task_id)).await.ok()?;
        let repo_p = Path::new(&repo);
        let sha = self.default_sha(repo_p).await.ok()?;
        let out = self
            .raw(repo_p, &["log", SAMPLE, "--no-merges", "--format=%s", &sha])
            .await;
        if out.code != 0 {
            return None;
        }
        chinese_subjects(&out.stdout)
    }

    /// Commit subjects and added lines on `base..HEAD` in `cwd` that hold Chinese, at most `max`.
    pub async fn chinese_added(&self, cwd: &Path, base: &str, max: usize) -> Vec<String> {
        let range = format!("{base}..HEAD");
        let mut out: Vec<String> = Vec::new();
        let subjects = self
            .raw(cwd, &["log", "--no-merges", "--format=%h %s", &range])
            .await;
        for l in subjects.stdout.lines().filter(|l| has_han(l)) {
            out.push(format!("commit {}", l.trim()));
        }
        let diff = self
            .raw(cwd, &["diff", "--no-color", "--unified=0", base, "--"])
            .await;
        let mut file = String::new();
        for l in diff.stdout.lines() {
            if let Some(f) = l.strip_prefix("+++ b/") {
                f.clone_into(&mut file);
            } else if let Some(added) = l.strip_prefix('+')
                && !l.starts_with("+++")
                && has_han(added)
            {
                out.push(format!("{file}: {}", added.trim()));
            }
        }
        out.truncate(max);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_third_of_the_subjects_decides() {
        let en = "fix: a\nfeat: b\ndocs: c\nchore: d\ntest: e\n";
        assert_eq!(chinese_subjects(en), Some(false));
        let one = "fix: a\nfeat: b\ndocs: c\nchore: d\n修复：e\n";
        assert_eq!(chinese_subjects(one), Some(false));
        let zh = "修复 a\n新增 b\nfeat: c\n文档 d\ntest: e\n";
        assert_eq!(chinese_subjects(zh), Some(true));
        assert_eq!(chinese_subjects("fix: a\n\n"), None);
    }
}
