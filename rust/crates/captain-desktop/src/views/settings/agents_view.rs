//! Claude, Codex or Gemini for each role, at the top of the settings page: the one setting there that is
//! changed with a click (Luke 12/25). The daemon writes it into the file.

use captain_client::CallOptions;
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, TestSupportExt as _, Window, div, rems};
use serde_json::{Value, json};

use super::agents::{Agents, PROGRAMS, RoleAgent, model_label, parse};
use crate::app::nav;
use crate::t;
use crate::ui::parts;
use crate::ui::tone::Tone;

#[derive(Debug, Default)]
pub struct AgentsBox {
    agents: Option<Agents>,
    error: Option<String>,
    busy: bool,
}

impl AgentsBox {
    #[must_use]
    pub fn of(agents: Agents) -> Self {
        Self {
            agents: Some(agents),
            ..Self::default()
        }
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        self.ask("agents.list", &json!({}), cx);
    }

    fn choose(&mut self, role: &str, model: &str, cx: &mut Context<Self>) {
        self.ask(
            "agents.choose",
            &json!({ "role": role, "model": model }),
            cx,
        );
    }

    fn ask(&mut self, method: &'static str, params: &Value, cx: &mut Context<Self>) {
        let opts = CallOptions::default();
        let reply = nav::store(cx).read(cx).call(method, params, &opts, cx);
        self.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let reply = reply.await.and_then(parse);
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match reply {
                    Ok(agents) => {
                        this.agents = Some(agents);
                        this.error = None;
                    }
                    Err(e) => this.error = Some(crate::views::problem::reason(&e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn role(&self, r: &RoleAgent, cx: &Context<Self>) -> AnyElement {
        let role = r.role.clone();
        let pick = |id: String, label: String, model: String, on: bool| {
            let role = role.clone();
            parts::choice(SharedString::from(id), label, on, cx)
                .disabled(self.busy)
                .on_click(cx.listener(move |p, _, _, cx| p.choose(&role, &model, cx)))
        };
        let auto = pick(
            format!("agent-{role}-auto"),
            t!("自动", "Automatic").to_owned(),
            "auto".to_owned(),
            r.chosen.is_none(),
        );
        let programs = PROGRAMS.iter().map(|(id, name, _)| {
            let able = r.can_use(id);
            let label = if able {
                (*name).to_owned()
            } else {
                format!("{name}{}", t!("（还不行）", " (not yet)"))
            };
            let on = r.chosen.is_some() && r.program == *id;
            pick(format!("agent-{role}-{id}"), label, (*id).to_owned(), on)
                .disabled(self.busy || !able)
        });
        let models = r.models().into_iter().map(|m| {
            let on = r.chosen.as_ref() == Some(&m);
            pick(format!("agent-{role}-model-{m}"), model_label(&m), m, on)
        });
        let models: Vec<_> = models.collect();
        let now = r.now();
        v_flex()
            .px_3()
            .py_2()
            .gap_2()
            .child(
                // With large letters in a small window the choices go below the role's name, which
                // was left with room for one letter a line.
                h_flex()
                    .flex_wrap()
                    .gap_x_3()
                    .gap_y_2()
                    .child(
                        v_flex().flex_1().min_w(rems(11.)).child(r.label()).child(
                            div()
                                .id(SharedString::from(format!("agent-{role}-now")))
                                .test_support()
                                .aria_label(SharedString::from(now.clone()))
                                .text_sm()
                                .text_color(Tone::Muted.hsla(cx))
                                .child(now),
                        ),
                    )
                    .child(
                        h_flex()
                            .id(SharedString::from(format!("agent-{role}-programs")))
                            .test_support()
                            .max_w_full()
                            .flex_wrap()
                            .gap_1()
                            .child(auto)
                            .children(programs),
                    ),
            )
            .when(!models.is_empty(), |d| {
                d.child(h_flex().flex_wrap().justify_end().gap_1().children(models))
            })
            .into_any_element()
    }
}

impl Render for AgentsBox {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bad = Tone::Failed.hsla(cx);
        let muted = Tone::Muted.hsla(cx);
        let mut out = v_flex()
            .id("settings-agents")
            .child(super::view::heading(t!("用哪个 AI", "Which AI"), cx));
        if let Some(a) = &self.agents {
            let programs = a.programs().into_iter().map(|(said, ready)| {
                div()
                    .text_color(if ready { muted } else { bad })
                    .child(said)
            });
            out = out
                .child(h_flex().flex_wrap().px_3().gap_x_4().text_sm().children(programs))
                .children(a.roles.iter().map(|r| self.role(r, cx)))
                .children(a.missing().into_iter().map(|line| {
                    div()
                        .id("agents-missing")
                        .test_support()
                        .aria_label(SharedString::from(line.clone()))
                        .px_3()
                        .text_sm()
                        .text_color(bad)
                        .child(line)
                }))
                .child(div().px_3().text_sm().text_color(muted).child(t!(
                    "只管新任务。任务上写了模型的，按任务的来：你选的，或者 Quoll 按大小挑的 Claude 模型（选了 Codex 或 Gemini 就不挑）。",
                    "For new tasks. A model that stands on a task comes first: yours, or the Claude model Quoll gave it by its size (not with Codex or Gemini)."
                )));
        }
        out.children(
            self.error
                .clone()
                .map(|e| div().px_3().text_sm().text_color(bad).child(e)),
        )
    }
}
