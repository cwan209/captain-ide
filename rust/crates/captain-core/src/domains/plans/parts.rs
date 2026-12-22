//! A plan written in parts (protocol 1.44): what is decided, why, and what could go wrong, each on
//! its own, so the plan page can put what matters first instead of showing one block of text.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanSnippet {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanDecision {
    pub choice: String,
    pub why: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alternative: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<PlanSnippet>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alternative_snippet: Option<PlanSnippet>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanRisk {
    pub what: String,
    pub consequence: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanParts {
    pub goal: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decisions: Vec<PlanDecision>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub risks: Vec<PlanRisk>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetPartsParams {
    pub id: String,
    pub parts: PlanParts,
    pub expect_version: i64,
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn opt_line(s: Option<&String>) -> Option<String> {
    s.map(|s| one_line(s)).filter(|s| !s.is_empty())
}

impl PlanSnippet {
    fn tidied(&self) -> Self {
        Self {
            lang: opt_line(self.lang.as_ref()),
            path: opt_line(self.path.as_ref()),
            code: self.code.trim_matches('\n').trim_end().to_owned(),
        }
    }

    /// The path on a line of its own, then a fence longer than any run of backticks inside.
    fn write(&self, out: &mut String) {
        if let Some(path) = &self.path {
            let _ = write!(out, "\n`{path}`\n");
        }
        let longest = self
            .code
            .split(|c| c != '`')
            .map(str::len)
            .max()
            .unwrap_or(0);
        let fence = "`".repeat((longest + 1).max(3));
        let lang = self.lang.as_deref().unwrap_or("");
        let _ = write!(out, "\n{fence}{lang}\n{}\n{fence}\n", self.code);
    }
}

impl PlanParts {
    /// One-line fields without line breaks: `prose` holds them word for word, and a comment finds
    /// its words again in either.
    #[must_use]
    pub fn tidied(&self) -> Self {
        Self {
            goal: one_line(&self.goal),
            facts: self.facts.iter().map(|f| one_line(f)).collect(),
            decisions: self
                .decisions
                .iter()
                .map(|d| PlanDecision {
                    choice: one_line(&d.choice),
                    why: one_line(&d.why),
                    alternative: opt_line(d.alternative.as_ref()),
                    snippet: d.snippet.as_ref().map(PlanSnippet::tidied),
                    alternative_snippet: d.alternative_snippet.as_ref().map(PlanSnippet::tidied),
                })
                .collect(),
            risks: self
                .risks
                .iter()
                .map(|r| PlanRisk {
                    what: one_line(&r.what),
                    consequence: one_line(&r.consequence),
                    guard: opt_line(r.guard.as_ref()),
                })
                .collect(),
            notes: self
                .notes
                .as_ref()
                .map(|n| n.trim().to_owned())
                .filter(|n| !n.is_empty()),
        }
    }

    /// The same plan as Markdown, for PLAN.md. Headings start at h3: it sits under `## Plan`.
    #[must_use]
    pub fn prose(&self) -> String {
        let mut o = format!("{}\n", self.goal);
        if !self.facts.is_empty() {
            let _ = write!(o, "\n{}\n", self.facts.join(" · "));
        }
        if !self.decisions.is_empty() {
            o.push_str("\n### Decisions\n");
        }
        for d in &self.decisions {
            let _ = write!(o, "\n**{}**\n\n{}\n", d.choice, d.why);
            if let Some(s) = &d.snippet {
                s.write(&mut o);
            }
            if let Some(a) = &d.alternative {
                let _ = write!(o, "\nAlternative: {a}\n");
            }
            if let Some(s) = &d.alternative_snippet {
                s.write(&mut o);
            }
        }
        if !self.risks.is_empty() {
            o.push_str("\n### Risks\n");
        }
        for r in &self.risks {
            let _ = write!(o, "\n**{}**\n\n{}\n", r.what, r.consequence);
            if let Some(g) = &r.guard {
                let _ = write!(o, "\n{g}\n");
            }
        }
        if let Some(n) = &self.notes {
            let _ = write!(o, "\n### Notes\n\n{n}\n");
        }
        o
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prose_holds_every_part_word_for_word() {
        let code = "retry(|| {\n    call()\n})\n";
        let p = PlanParts {
            goal: "Retry calls\nthat are safe to repeat.".into(),
            facts: vec!["no PR".into()],
            decisions: vec![PlanDecision {
                choice: "Prototype in Python".into(),
                why: "Quick to write.".into(),
                alternative: Some("Prototype in Rust".into()),
                snippet: Some(PlanSnippet {
                    lang: Some("rust".into()),
                    path: Some("src/retry.rs".into()),
                    code: code.into(),
                }),
                alternative_snippet: None,
            }],
            risks: vec![PlanRisk {
                what: "Done twice".into(),
                consequence: "Two tasks appear.".into(),
                guard: Some("  ".into()),
            }],
            notes: Some("```mermaid\nflowchart TD\n```".into()),
        }
        .tidied();
        assert_eq!(p.goal, "Retry calls that are safe to repeat.");
        assert_eq!(p.risks[0].guard, None);
        assert_eq!(
            p.prose(),
            "Retry calls that are safe to repeat.\n\nno PR\n\n### Decisions\n\n**Prototype in Python**\n\n\
             Quick to write.\n\n`src/retry.rs`\n\n```rust\nretry(|| {\n    call()\n})\n```\n\n\
             Alternative: Prototype in Rust\n\n### Risks\n\n**Done twice**\n\nTwo tasks appear.\n\n\
             ### Notes\n\n```mermaid\nflowchart TD\n```\n"
        );
    }

    #[test]
    fn code_with_a_fence_in_it_stays_one_block() {
        let s = PlanSnippet {
            lang: None,
            path: None,
            code: "a\n````\nb".into(),
        };
        let mut o = String::new();
        s.write(&mut o);
        assert_eq!(o, "\n`````\na\n````\nb\n`````\n");
    }
}
