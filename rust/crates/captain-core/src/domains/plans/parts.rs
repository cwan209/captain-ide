//! A plan written in parts (protocol 1.44): what is decided, why, and what could go wrong, each on
//! its own, so the plan page can put what matters first instead of showing one block of text.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::Result;
use crate::error::validation;

use super::opening::PlanOpening;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanSnippet {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub code: String,
}

/// The same questions for every option of a decision, so that the page can put the answers side by
/// side (protocol 1.54).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanDetails {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub does: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pros: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cons: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanAlternative {
    pub choice: String,
    #[serde(flatten)]
    pub details: PlanDetails,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<PlanSnippet>,
    /// How it looks: a page of the plan's mockup (protocol 1.73).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanDecision {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    /// The part or subtask that it is about (protocol 1.61).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    pub choice: String,
    pub why: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alternative: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<PlanSnippet>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alternative_snippet: Option<PlanSnippet>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<PlanDetails>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alternatives: Vec<PlanAlternative>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanRisk {
    pub what: String,
    pub consequence: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanParts {
    pub goal: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opening: Option<PlanOpening>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facts: Vec<String>,
    /// Sites agents act on in the shared browser; the person allows them with the plan (1.90).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub browser_hosts: Vec<String>,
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

pub(super) fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn opt_line(s: Option<&String>) -> Option<String> {
    s.map(|s| one_line(s)).filter(|s| !s.is_empty())
}

/// A code block whose fence is longer than any run of backticks inside.
pub(super) fn write_fenced(out: &mut String, lang: &str, code: &str) {
    let longest = code.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat((longest + 1).max(3));
    let _ = write!(out, "\n{fence}{lang}\n{code}\n{fence}\n");
}

impl PlanSnippet {
    fn tidied(&self) -> Self {
        Self {
            lang: opt_line(self.lang.as_ref()),
            path: opt_line(self.path.as_ref()),
            code: self.code.trim_matches('\n').trim_end().to_owned(),
        }
    }

    /// `None` for one that holds only blank lines.
    fn shown(snippet: Option<&Self>) -> Option<Self> {
        snippet.map(Self::tidied).filter(|s| !s.code.is_empty())
    }

    /// The path on a line of its own, then the code.
    fn write(&self, out: &mut String) {
        if let Some(path) = &self.path {
            let _ = write!(out, "\n`{path}`\n");
        }
        write_fenced(out, self.lang.as_deref().unwrap_or(""), &self.code);
    }
}

impl PlanDetails {
    fn tidied(&self) -> Self {
        Self {
            does: opt_line(self.does.as_ref()),
            pros: opt_line(self.pros.as_ref()),
            cons: opt_line(self.cons.as_ref()),
            effort: opt_line(self.effort.as_ref()),
            changes: opt_line(self.changes.as_ref()),
        }
    }

    /// A paragraph for each answer. The desktop app finds them again by these words
    /// (`captain-desktop` `views/plan/parts.rs`).
    fn write(&self, out: &mut String) {
        for (label, text) in [
            ("What it does", &self.does),
            ("For", &self.pros),
            ("Against", &self.cons),
            ("Effort", &self.effort),
            ("Subtasks", &self.changes),
        ] {
            if let Some(text) = text {
                let _ = write!(out, "\n{label}: {text}\n");
            }
        }
    }
}

impl PlanDecision {
    fn tidied(&self) -> Self {
        Self {
            question: opt_line(self.question.as_ref()),
            task: self.task.clone(),
            background: opt_line(self.background.as_ref()),
            choice: one_line(&self.choice),
            why: one_line(&self.why),
            alternative: opt_line(self.alternative.as_ref()),
            snippet: PlanSnippet::shown(self.snippet.as_ref()),
            alternative_snippet: PlanSnippet::shown(self.alternative_snippet.as_ref()),
            details: self
                .details
                .as_ref()
                .map(PlanDetails::tidied)
                .filter(|d| *d != PlanDetails::default()),
            page: self.page.clone(),
            alternatives: self
                .alternatives
                .iter()
                .map(|a| PlanAlternative {
                    choice: one_line(&a.choice),
                    details: a.details.tidied(),
                    snippet: PlanSnippet::shown(a.snippet.as_ref()),
                    page: a.page.clone(),
                })
                .collect(),
        }
    }

    /// The options are told apart by their names, and there is one way to write them.
    fn check(&self) -> Result<()> {
        if self.alternatives.is_empty() {
            return Ok(());
        }
        if self.alternative.is_some() || self.alternative_snippet.is_some() {
            return Err(validation(
                "a decision has either `alternatives` or `alternative` with `alternativeSnippet`, not both",
            ));
        }
        let mut names = vec![self.choice.as_str()];
        for a in &self.alternatives {
            if a.choice.is_empty() {
                return Err(validation("an alternative's choice is blank"));
            }
            if names.contains(&a.choice.as_str()) {
                return Err(validation(format!(
                    "two options of a decision are both \"{}\"",
                    a.choice
                )));
            }
            names.push(&a.choice);
        }
        Ok(())
    }

    fn write(&self, o: &mut String) {
        if let Some(q) = &self.question {
            let _ = write!(o, "\nTo decide: {q}\n");
        }
        if let Some(b) = &self.background {
            let _ = write!(o, "\nBackground: {b}\n");
        }
        let _ = write!(o, "\n**{}**\n\n{}\n", self.choice, self.why);
        if let Some(d) = &self.details {
            d.write(o);
        }
        if let Some(s) = &self.snippet {
            s.write(o);
        }
        if let Some(a) = &self.alternative {
            let _ = write!(o, "\nAlternative: {a}\n");
        }
        if let Some(s) = &self.alternative_snippet {
            s.write(o);
        }
        for a in &self.alternatives {
            let _ = write!(o, "\nAlternative: {}\n", a.choice);
            a.details.write(o);
            if let Some(s) = &a.snippet {
                s.write(o);
            }
        }
    }
}

impl PlanParts {
    /// One-line fields without line breaks: `prose` holds them word for word, and a comment finds
    /// its words again in either.
    #[must_use]
    pub fn tidied(&self) -> Self {
        Self {
            goal: one_line(&self.goal),
            background: opt_line(self.background.as_ref()),
            opening: self.opening.as_ref().map(PlanOpening::tidied),
            facts: self
                .facts
                .iter()
                .map(|f| one_line(f))
                .filter(|f| !f.is_empty())
                .collect(),
            browser_hosts: self.browser_hosts.clone(),
            decisions: self.decisions.iter().map(PlanDecision::tidied).collect(),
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

    /// Refuses parts whose words were only spaces: such a plan could be written, but never read
    /// back.
    pub(crate) fn check(&self) -> Result<()> {
        let blank = if self.goal.is_empty() {
            Some("goal")
        } else if self.opening.as_ref().is_some_and(PlanOpening::has_blank) {
            Some("the opening's problem or a text in it")
        } else if self
            .decisions
            .iter()
            .any(|d| d.choice.is_empty() || d.why.is_empty())
        {
            Some("a decision's choice or why")
        } else if self
            .risks
            .iter()
            .any(|r| r.what.is_empty() || r.consequence.is_empty())
        {
            Some("a risk's what or consequence")
        } else {
            None
        };
        if let Some(what) = blank {
            return Err(validation(format!("{what} is blank")));
        }
        self.decisions.iter().try_for_each(PlanDecision::check)
    }

    /// The same plan as Markdown, for PLAN.md. Headings start at h3: it sits under `## Plan`.
    #[must_use]
    pub fn prose(&self) -> String {
        let mut o = format!("{}\n", self.goal);
        if let Some(b) = &self.background {
            let _ = write!(o, "\nBackground: {b}\n");
        }
        if !self.facts.is_empty() {
            let _ = write!(o, "\n{}\n", self.facts.join(" · "));
        }
        if !self.browser_hosts.is_empty() {
            let hosts = self.browser_hosts.join(", ");
            let _ = write!(o, "\nSites for the browser: {hosts}\n");
        }
        if let Some(opening) = &self.opening {
            opening.write(&mut o);
        }
        if !self.decisions.is_empty() {
            o.push_str("\n### Decisions\n");
        }
        for d in &self.decisions {
            d.write(&mut o);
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
            background: Some("The net drops\noften.".into()),
            opening: None,
            facts: vec!["no PR".into()],
            browser_hosts: vec!["www.example.com".into(), "a.test".into()],
            decisions: vec![PlanDecision {
                question: None,
                task: None,
                background: None,
                choice: "Prototype in Python".into(),
                why: "Quick to write.".into(),
                alternative: Some("Prototype in Rust".into()),
                snippet: Some(PlanSnippet {
                    lang: Some("rust".into()),
                    path: Some("src/retry.rs".into()),
                    code: code.into(),
                }),
                alternative_snippet: None,
                details: None,
                page: None,
                alternatives: Vec::new(),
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
            "Retry calls that are safe to repeat.\n\nBackground: The net drops often.\n\nno PR\n\nSites for the browser: www.example.com, a.test\n\n### Decisions\n\n**Prototype in Python**\n\n\
             Quick to write.\n\n`src/retry.rs`\n\n```rust\nretry(|| {\n    call()\n})\n```\n\n\
             Alternative: Prototype in Rust\n\n### Risks\n\n**Done twice**\n\nTwo tasks appear.\n\n\
             ### Notes\n\n```mermaid\nflowchart TD\n```\n"
        );
    }

    #[test]
    fn blank_parts_are_left_out_or_refused() {
        let blank = PlanSnippet {
            lang: None,
            path: None,
            code: "\n \n".into(),
        };
        let mut p = PlanParts {
            goal: "Retry".into(),
            background: None,
            opening: None,
            facts: vec!["  ".into(), "no PR".into()],
            browser_hosts: Vec::new(),
            decisions: vec![PlanDecision {
                question: None,
                task: None,
                background: None,
                choice: "Python".into(),
                why: "Quick".into(),
                alternative: None,
                snippet: Some(blank),
                alternative_snippet: None,
                details: None,
                page: None,
                alternatives: Vec::new(),
            }],
            risks: Vec::new(),
            notes: None,
        }
        .tidied();
        assert_eq!(p.facts, ["no PR"]);
        assert_eq!(p.decisions[0].snippet, None);
        assert!(p.check().is_ok());
        p.decisions[0].why = String::new();
        assert!(p.check().is_err());
        p.decisions.clear();
        p.goal = String::new();
        assert!(p.check().is_err());
    }

    fn compared() -> PlanParts {
        serde_json::from_value(serde_json::json!({
            "goal": "Retry",
            "decisions": [{
                "question": "Where do retries go?",
                "task": "t_1a2b",
                "background": "Calls fail when the net drops.",
                "choice": "In the client",
                "why": "One place.",
                "details": {"does": "Wraps\neach call", "pros": "Small", "cons": " "},
                "snippet": {"code": "a()"},
                "alternatives": [
                    {"choice": "In each command", "effort": "A day", "changes": "+2 subtasks",
                     "snippet": {"lang": "rust", "code": "b()"}},
                    {"choice": "Nowhere", "cons": "Still fails"},
                ],
            }],
        }))
        .unwrap()
    }

    #[test]
    fn every_option_is_written_with_the_same_words() {
        let p = compared().tidied();
        assert!(p.check().is_ok());
        assert_eq!(
            p.prose(),
            "Retry\n\n### Decisions\n\nTo decide: Where do retries go?\n\n\
             Background: Calls fail when the net drops.\n\n**In the client**\n\nOne place.\n\n\
             What it does: Wraps each call\n\nFor: Small\n\n```\na()\n```\n\n\
             Alternative: In each command\n\nEffort: A day\n\nSubtasks: +2 subtasks\n\n```rust\nb()\n```\n\n\
             Alternative: Nowhere\n\nAgainst: Still fails\n"
        );
        let back = serde_json::to_value(&p).unwrap();
        assert_eq!(
            back["decisions"][0]["alternatives"][1]["cons"],
            "Still fails"
        );
        assert_eq!(back["decisions"][0]["task"], "t_1a2b");
        assert_eq!(serde_json::from_value::<PlanParts>(back).unwrap(), p);
    }

    #[test]
    fn options_need_names_of_their_own_and_one_way_to_write_them() {
        let mut p = compared();
        p.decisions[0].alternatives[1].choice = "In the client".into();
        assert!(p.check().is_err());
        p.decisions[0].alternatives[1].choice = String::new();
        assert!(p.check().is_err());
        let mut p = compared();
        p.decisions[0].alternative = Some("Nowhere".into());
        assert!(p.check().is_err());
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
