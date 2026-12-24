//! The introduction of a plan (protocol 1.61), read before the tasks by someone who knows nothing
//! of the work yet: the problem, how it works today and after, the way there. The page went from
//! the goal straight to the tasks (Luke 12/24).

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use super::parts::{one_line, opt_line, write_fenced};

/// How something works, in words and as a Mermaid drawing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanPicture {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawing: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanOpening {
    pub problem: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub today: Option<PlanPicture>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<PlanPicture>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approach: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
}

/// The drawing without the code fence that agents put around Mermaid out of habit.
fn unfenced(drawing: &str) -> Option<String> {
    let body = drawing.trim();
    let body = match body.strip_prefix("```") {
        Some(rest) => {
            let rest = rest.split_once('\n').map_or("", |(_, rest)| rest);
            rest.trim_end().trim_end_matches('`')
        }
        None => body,
    };
    let body = body.trim();
    (!body.is_empty()).then(|| body.to_owned())
}

impl PlanPicture {
    fn tidied(&self) -> Self {
        Self {
            text: one_line(&self.text),
            drawing: self.drawing.as_deref().and_then(unfenced),
        }
    }

    fn write(&self, label: &str, out: &mut String) {
        let _ = write!(out, "\n{label}: {}\n", self.text);
        if let Some(d) = &self.drawing {
            write_fenced(out, "mermaid", d);
        }
    }
}

impl PlanOpening {
    pub(super) fn tidied(&self) -> Self {
        Self {
            problem: one_line(&self.problem),
            today: self.today.as_ref().map(PlanPicture::tidied),
            after: self.after.as_ref().map(PlanPicture::tidied),
            approach: opt_line(self.approach.as_ref()),
            left_out: self
                .left_out
                .iter()
                .map(|l| one_line(l))
                .filter(|l| !l.is_empty())
                .collect(),
        }
    }

    pub(super) fn has_blank(&self) -> bool {
        let mut pictures = self.today.iter().chain(&self.after);
        self.problem.is_empty() || pictures.any(|p| p.text.is_empty())
    }

    /// The desktop app finds each paragraph again by its first word (`captain-desktop`
    /// `views/plan/parts.rs`).
    pub(super) fn write(&self, out: &mut String) {
        let _ = write!(out, "\nProblem: {}\n", self.problem);
        if let Some(p) = &self.today {
            p.write("Today", out);
        }
        if let Some(p) = &self.after {
            p.write("After", out);
        }
        if let Some(a) = &self.approach {
            let _ = write!(out, "\nApproach: {a}\n");
        }
        if !self.left_out.is_empty() {
            let _ = write!(out, "\nLeft out: {}\n", self.left_out.join(" · "));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::parts::PlanParts;

    fn plan(opening: &serde_json::Value) -> PlanParts {
        serde_json::from_value::<PlanParts>(
            serde_json::json!({"goal": "Retry", "facts": ["no PR"], "opening": opening}),
        )
        .unwrap()
        .tidied()
    }

    #[test]
    fn the_opening_stands_before_everything_to_decide() {
        let p = plan(&serde_json::json!({
            "problem": "One call in 20\nfails.",
            "today": {"text": "It gives up.", "drawing": "```mermaid\nflowchart LR\n  a --> b\n```\n"},
            "after": {"text": "It tries again.", "drawing": "flowchart LR\n  a --> b --> a"},
            "approach": "First the client.",
            "leftOut": ["Uploads", " ", "The web page"],
        }));
        assert!(p.check().is_ok());
        assert_eq!(
            p.prose(),
            "Retry\n\nno PR\n\nProblem: One call in 20 fails.\n\nToday: It gives up.\n\n\
             ```mermaid\nflowchart LR\n  a --> b\n```\n\nAfter: It tries again.\n\n\
             ```mermaid\nflowchart LR\n  a --> b --> a\n```\n\nApproach: First the client.\n\n\
             Left out: Uploads · The web page\n"
        );
        let back = serde_json::to_value(&p).unwrap();
        assert_eq!(serde_json::from_value::<PlanParts>(back).unwrap(), p);
    }

    #[test]
    fn blank_words_in_it_are_refused_and_a_blank_drawing_is_left_out() {
        let blank = plan(&serde_json::json!({"problem": " "}));
        assert!(blank.check().is_err());
        let blank = plan(&serde_json::json!({"problem": "x", "after": {"text": " "}}));
        assert!(blank.check().is_err());
        let p = plan(&serde_json::json!({
            "problem": "x", "today": {"text": "y", "drawing": "```mermaid\n```"},
        }));
        assert!(p.check().is_ok());
        assert_eq!(p.opening.unwrap().today.unwrap().drawing, None);
    }
}
