//! The `capi` command table, generated from the method table (TECH_DESIGN §10.1). Nothing here is
//! per command: a method added to the protocol shows up in `capi` without touching this crate.

use std::collections::HashMap;

use captain_protocol::{Api, CaptainError, MethodSpec};

use crate::meta::method_meta;

#[derive(Debug, Clone)]
pub struct Command {
    pub path: Vec<String>,
    pub method: String,
    pub spec: &'static MethodSpec,
}

#[derive(Debug)]
pub struct CommandTable {
    pub commands: Vec<Command>,
    by_path: HashMap<String, usize>,
    longest: usize,
}

#[derive(Debug)]
pub struct Hit<'a> {
    pub command: &'a Command,
    pub rest: Vec<String>,
}

/// Verbs agents reach for, by the method verb they mean (Captain on the Mac mini, 12/17).
const SYNONYMS: &[(&str, &str)] = &[
    ("edit", "update"),
    ("modify", "update"),
    ("change", "update"),
    ("patch", "update"),
    ("add", "create"),
    ("depend", "adddep"),
    ("dep", "adddep"),
    ("adddependency", "adddep"),
    ("dependon", "adddep"),
    ("blockedby", "adddep"),
    ("removedependency", "removedep"),
    ("rmdep", "removedep"),
    // `task` has no list: its tree is the list (desktop dogfood #593, Captain's first command).
    ("list", "tree"),
    ("ls", "list"),
    ("ls", "tree"),
    // Captain tried `capi task show` before `task get` (#670).
    ("show", "get"),
    ("view", "get"),
];

fn verb_key(word: &str) -> String {
    word.to_lowercase().replace(['-', '_'], "")
}

impl CommandTable {
    pub fn build(api: &'static Api) -> Result<Self, CaptainError> {
        let mut commands = Vec::new();
        for (name, spec) in api.methods() {
            // Internal plumbing such as hook delivery (run.signal) is not a command.
            if method_meta(name).hidden {
                continue;
            }
            commands.push(Command {
                path: api.cli_path(name)?,
                method: name.to_owned(),
                spec,
            });
        }
        commands.sort_by_key(|c| c.path.join(" "));
        let by_path = commands
            .iter()
            .enumerate()
            .map(|(i, c)| (c.path.join(" "), i))
            .collect();
        let longest = commands.iter().map(|c| c.path.len()).max().unwrap_or(0);
        Ok(Self {
            commands,
            by_path,
            longest,
        })
    }

    /// Longest command path that prefixes `words`, and the words after it.
    #[must_use]
    pub fn matches(&self, words: &[String]) -> Option<Hit<'_>> {
        (1..=self.longest.min(words.len())).rev().find_map(|n| {
            let i = self.by_path.get(&words[..n].join(" "))?;
            Some(Hit {
                command: &self.commands[*i],
                rest: words[n..].to_vec(),
            })
        })
    }

    /// Commands whose path starts with these words (`capi task` → the task verbs).
    #[must_use]
    pub fn under(&self, words: &[String]) -> Vec<&Command> {
        self.commands
            .iter()
            .filter(|c| {
                words
                    .iter()
                    .enumerate()
                    .all(|(i, w)| c.path.get(i) == Some(w))
            })
            .collect()
    }

    /// A command spelled the way an agent guesses it: by the method's own name (`capi task addDep`,
    /// `task update`, `add-dep`) or a common synonym (`task edit`). Only after `matches` fails.
    #[must_use]
    pub fn guess(&self, words: &[String]) -> Option<Hit<'_>> {
        let (noun, verb) = (words.first()?, words.get(1)?);
        if verb.starts_with('-') {
            return None;
        }
        let vk = verb_key(verb);
        // The verb as written first, then what it may stand for, in table order.
        let keys = std::iter::once(vk.as_str())
            .chain(SYNONYMS.iter().filter(|(s, _)| *s == vk).map(|(_, m)| *m));
        let hit = keys.into_iter().find_map(|key| {
            self.commands.iter().find(|c| {
                let mut parts = c.method.split('.');
                let (m_noun, m_verb) = (parts.next(), parts.next());
                c.path.first() == Some(noun)
                    && m_noun == Some(noun.as_str())
                    && m_verb.is_some_and(|v| verb_key(v) == key)
            })
        })?;
        Some(Hit {
            command: hit,
            rest: words[2..].to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn matches_longest_path_and_guesses_agent_spellings() {
        let t = CommandTable::build(Api::get().unwrap()).unwrap();
        let hit = t.matches(&w("task set t_1 --intent done")).unwrap();
        assert_eq!(hit.command.method, "task.update");
        assert_eq!(hit.rest, w("t_1 --intent done"));
        assert_eq!(
            t.matches(&w("wait --any x")).unwrap().command.method,
            "events.wait"
        );
        assert!(t.matches(&w("task update t_1")).is_none());
        assert_eq!(
            t.guess(&w("task update t_1")).unwrap().command.method,
            "task.update"
        );
        assert_eq!(
            t.guess(&w("task add-dep a b")).unwrap().command.method,
            "task.addDep"
        );
        assert_eq!(
            t.guess(&w("task edit a")).unwrap().command.method,
            "task.update"
        );
        assert_eq!(
            t.guess(&w("task list")).unwrap().command.method,
            "task.tree"
        );
        assert_eq!(t.guess(&w("task ls")).unwrap().command.method, "task.tree");
        assert_eq!(t.guess(&w("ask ls")).unwrap().command.method, "ask.list");
        assert_eq!(
            t.guess(&w("task show t_1")).unwrap().command.method,
            "task.get"
        );
        assert!(t.matches(&w("run signal")).is_none(), "plumbing is hidden");
        assert!(!t.under(&w("task")).is_empty());
    }

    #[test]
    fn paths_are_unique() {
        let t = CommandTable::build(Api::get().unwrap()).unwrap();
        assert_eq!(t.by_path.len(), t.commands.len());
    }
}
