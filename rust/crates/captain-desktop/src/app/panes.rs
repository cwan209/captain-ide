//! The G0 window, kept as a debugging entry (`captain-desktop --panes`): up to six terminal panes in
//! a grid, each with an input box under it that sends a whole message with `run.send` (where
//! Chinese input always works).
//!
//! `captain-desktop [RUN_ID…]` attaches those runs; with none, the live runs (up to six).
//! `captain-desktop --local CMD [--local CMD…]` runs programs on our own ptys instead (render and
//! flood tests without a daemon). `CAPTAIN_DESKTOP_PERF=<file>` appends per-pane numbers every 5 s.

use std::io::Write as _;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use captain_client::{CallOptions, ClientOptions, Connection, Env};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Entity, SharedString, Subscription, Task, TitlebarOptions, Window, WindowBounds,
    WindowOptions, div, px, size,
};
use serde_json::{Value, json};

use crate::term::pane::{Connect, TermPane};
use crate::term::source::Source;
use crate::ui::tone::Tone;
use crate::{t, tf};

const MAX_PANES: usize = 6;

enum Spec {
    Run(String),
    Local(Vec<String>),
}

struct Slot {
    pane: Entity<TermPane>,
    input: Entity<InputState>,
    run_id: Option<String>,
    note: Option<SharedString>,
}

struct Workspace {
    slots: Vec<Slot>,
    control: Option<Arc<Connection>>,
    error: Option<String>,
    _subs: Vec<Subscription>,
    _perf: Task<()>,
}

fn parse_args(args: &[String]) -> Vec<Spec> {
    let mut out = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--local" {
            if let Some(cmd) = it.next() {
                out.push(Spec::Local(
                    cmd.split_whitespace().map(str::to_owned).collect(),
                ));
            }
        } else {
            out.push(Spec::Run(a.clone()));
        }
    }
    out
}

fn live_runs(conn: &Connection) -> Result<Vec<String>, String> {
    let res = conn
        .call(
            "run.list",
            &json!({"live": true, "limit": MAX_PANES}),
            &CallOptions::default(),
        )
        .map_err(|e| e.body.message)?;
    Ok(res
        .get("items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|r| r.get("id").and_then(Value::as_str).map(str::to_owned))
                .collect()
        })
        .unwrap_or_default())
}

impl Workspace {
    fn new(specs: Vec<Spec>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let opts = ClientOptions::from_env(&Env::from_process());
        let needs_daemon = specs.is_empty() || specs.iter().any(|s| matches!(s, Spec::Run(_)));
        let mut error = None;
        let control = match (&opts, needs_daemon) {
            (Ok(o), true) => match Connection::connect(o) {
                Ok(c) => Some(Arc::new(c)),
                Err(e) => {
                    error = Some(format!("captaind: {}", e.body.message));
                    None
                }
            },
            (Err(e), true) => {
                error = Some(e.body.message.clone());
                None
            }
            _ => None,
        };
        let mut specs = specs;
        if specs.is_empty()
            && let Some(c) = &control
        {
            match live_runs(c) {
                Ok(ids) if ids.is_empty() => error = Some("no live runs to attach".into()),
                Ok(ids) => specs = ids.into_iter().map(Spec::Run).collect(),
                Err(e) => error = Some(e),
            }
        }
        let mut slots = Vec::new();
        let mut subs = Vec::new();
        for spec in specs.into_iter().take(MAX_PANES) {
            let (label, connect, run_id): (String, Connect, Option<String>) = match spec {
                Spec::Run(id) => {
                    let opts = opts.clone().map_err(|e| e.body.message);
                    let run = id.clone();
                    let connect: Connect = Box::new(move |cols, rows| {
                        opts.and_then(|o| Source::attach(&o, &run, cols, rows))
                    });
                    (id.clone(), connect, Some(id))
                }
                Spec::Local(argv) => {
                    let label = format!("local: {}", argv.join(" "));
                    let connect: Connect =
                        Box::new(move |cols, rows| Source::local(&argv, cols, rows));
                    (label, connect, None)
                }
            };
            let pane = cx.new(|cx| TermPane::new(label, connect, cx));
            let input = cx.new(|cx| {
                InputState::new(window, cx).placeholder(t!(
                    "在这里输入，发给这个 Claude（中文也行）：回车发送",
                    "Type here to send to this Claude; Enter sends"
                ))
            });
            let index = slots.len();
            subs.push(cx.subscribe_in(
                &input,
                window,
                move |this, _, ev: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter { .. } = ev {
                        this.send(index, window, cx);
                    }
                },
            ));
            slots.push(Slot {
                pane,
                input,
                run_id,
                note: None,
            });
        }
        if let Some(first) = slots.first() {
            let handle = first.pane.read(cx).focus_handle().clone();
            window.focus(&handle, cx);
        }
        let perf = Self::perf_writer(cx);
        Self {
            slots,
            control,
            error,
            _subs: subs,
            _perf: perf,
        }
    }

    /// Input box → `run.send`: the whole message at once, as the daemon's Captain path sends it.
    fn send(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(slot) = self.slots.get_mut(index) else {
            return;
        };
        let text = slot.input.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        // After a daemon restart the pane may sit on the run that resumed this one.
        let live = slot
            .pane
            .read(cx)
            .shared
            .borrow()
            .source
            .as_ref()
            .and_then(|s| s.run_id().map(str::to_owned));
        let (Some(conn), Some(id)) = (self.control.clone(), live.or_else(|| slot.run_id.clone()))
        else {
            // A local pane: type it into the program.
            slot.pane
                .read(cx)
                .shared
                .borrow_mut()
                .send(format!("{text}\r").as_bytes());
            slot.input.update(cx, |s, cx| s.set_value("", window, cx));
            return;
        };
        slot.input.update(cx, |s, cx| s.set_value("", window, cx));
        slot.note = Some(t!("发送中…", "Sending…").into());
        cx.notify();
        let task = cx.background_spawn(async move {
            conn.call(
                "run.send",
                &json!({"id": id, "text": text}),
                &CallOptions::default(),
            )
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |ws, cx| {
                if let Some(slot) = ws.slots.get_mut(index) {
                    slot.note = Some(match res {
                        Ok(v) => tf!(
                            "已发送：{}",
                            "Sent: {}",
                            v.get("outcome").and_then(Value::as_str).unwrap_or("ok")
                        )
                        .into(),
                        Err(e) => tf!(
                            "发送失败：{}",
                            "Send failed: {}",
                            crate::views::problem::reason(&e)
                        )
                        .into(),
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn perf_writer(cx: &mut Context<Self>) -> Task<()> {
        let Some(path) = std::env::var_os("CAPTAIN_DESKTOP_PERF") else {
            return Task::ready(());
        };
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                let Ok(lines) = this.update(cx, |ws, cx| ws.perf_lines(cx)) else {
                    return;
                };
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                {
                    let _ = writeln!(f, "{}", lines.join("\n"));
                }
            }
        })
    }

    fn perf_lines(&self, cx: &App) -> Vec<String> {
        self.slots
            .iter()
            .map(|s| {
                let pane = s.pane.read(cx);
                let sh = pane.shared.borrow();
                json!({
                    "pane": pane.label,
                    "paintMs": {"p50": sh.perf.paint.percentile(50.0), "p95": sh.perf.paint.percentile(95.0), "max": sh.perf.paint.percentile(100.0), "n": sh.perf.paint.len()},
                    "echoMs": {"p50": sh.perf.echo.percentile(50.0), "p95": sh.perf.echo.percentile(95.0), "max": sh.perf.echo.percentile(100.0), "n": sh.perf.echo.len()},
                    "bytes": sh.perf.bytes,
                })
                .to_string()
            })
            .collect()
    }
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let n = self.slots.len().max(1);
        let cols = if n <= 1 {
            1
        } else if n <= 4 {
            2
        } else {
            3
        };
        let rows = n.div_ceil(cols);
        let mut grid = v_flex()
            .size_full()
            .gap_1()
            .p_1()
            .bg(Tone::Background.hsla(cx));
        if let Some(e) = &self.error {
            grid = grid.child(div().text_color(Tone::NeedsYou.hsla(cx)).child(e.clone()));
        }
        for r in 0..rows {
            let mut row = div().flex().flex_row().flex_1().gap_1().min_h_0();
            for c in 0..cols {
                let Some(slot) = self.slots.get(r * cols + c) else {
                    continue;
                };
                let pane = slot.pane.read(cx);
                let (status, hud) = {
                    let sh = pane.shared.borrow();
                    (
                        sh.status.clone(),
                        format!(
                            "paint {} · echo {}",
                            sh.perf.paint.summary(),
                            sh.perf.echo.summary()
                        ),
                    )
                };
                // Narrow panes (three columns) clip the header instead of spilling into the next.
                let header = h_flex()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .gap_2()
                    .px_1()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(div().flex_shrink_0().child(pane.label.clone()))
                    .children(status.map(|s| div().text_color(Tone::NeedsYou.hsla(cx)).child(s)))
                    .child(div().flex_1())
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(hud),
                    );
                let mut footer = h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&slot.input)));
                if let Some(note) = &slot.note {
                    footer = footer.child(
                        div()
                            .text_xs()
                            .text_color(Tone::Muted.hsla(cx))
                            .child(note.clone()),
                    );
                }
                row = row.child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(header)
                        .child(div().flex_1().min_h_0().child(slot.pane.clone()))
                        .child(footer),
                );
            }
            grid = grid.child(row);
        }
        grid
    }
}

pub fn main(args: &[String]) -> ExitCode {
    let specs = parse_args(args);
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            crate::ui::launch::install(cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size(px(1200.), px(800.)), cx)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Captain".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Workspace::new(specs, window, cx))
            })
            .detach_and_log_err(cx);
        });
    ExitCode::SUCCESS
}
