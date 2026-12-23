//! The loopback web port when another program holds it. Agents' connectors, Captain's MCP server
//! and the browser version all live on it, so the daemon keeps trying, and tells the person.

use std::sync::Arc;
use std::time::Duration;

use captain_core::domains::asks::{AskListParams, DismissParams};
use captain_core::{Ask, AskKind, AskState, CreateAskParams};
use captain_protocol::{AskReason, CaptainError};

use super::{WebDeps, start_web};
use crate::store::Store;

/// How long the daemon's start waits for the port: enough for a daemon it replaces to let go.
/// Agents resumed before the port is open would have no connectors.
const START_TRIES: u32 = 8;
const START_PAUSE: Duration = Duration::from_millis(250);
/// Then in the background, for as long as it takes.
const RETRY_EVERY: Duration = Duration::from_secs(3);

/// How the card starts: how it is found again.
const LEAD: &str = "Captain could not open its local web port";

/// Open the port, or keep trying in the background. `store`: where the person is told.
pub async fn listen(deps: WebDeps, port: u16, store: Option<Arc<Store>>) {
    let mut error = None;
    for n in 0..START_TRIES {
        if n > 0 {
            tokio::time::sleep(START_PAUSE).await;
        }
        match open(&deps, port, store.as_deref()).await {
            Ok(()) => return,
            Err(e) => error = Some(e),
        }
        if deps.rt.shutdown.is_cancelled() {
            return;
        }
    }
    let error = error.map_or_else(String::new, |e| e.to_string());
    tracing::warn!(
        error,
        port,
        "browser version not started; trying again until the port is free"
    );
    tokio::spawn(async move {
        let mut told = false;
        loop {
            tokio::select! {
                () = deps.rt.shutdown.cancelled() => return,
                () = tokio::time::sleep(RETRY_EVERY) => {}
            }
            if open(&deps, port, store.as_deref()).await.is_ok() {
                return;
            }
            // Not before the first retry: by then the domains that announce a card are up.
            if !told {
                told = true;
                if let Some(Err(e)) = store.as_deref().map(|s| tell(s, port, &error)) {
                    tracing::warn!(error = %e, "could not tell the person about the web port");
                }
            }
        }
    });
}

async fn open(deps: &WebDeps, port: u16, store: Option<&Store>) -> std::io::Result<()> {
    let ports = start_web(deps.clone(), port).await?;
    deps.rt.set_web_ports(ports);
    tracing::info!(port = ports.port, confirm_port = ?ports.confirm_port, "browser version listening");
    // Also one from an earlier run of the daemon.
    if let Some(Err(e)) = store.map(close_cards) {
        tracing::warn!(error = %e, "web port card not closed");
    }
    Ok(())
}

fn open_cards(store: &Store) -> Result<Vec<Ask>, CaptainError> {
    let mut items = store
        .query(|c| {
            c.ask_list(&AskListParams {
                state: Some(AskState::Open),
                route_to: Some("user".into()),
                limit: Some(200),
                ..AskListParams::default()
            })
        })?
        .items;
    items.retain(|a| a.is_card(AskReason::PortTaken, LEAD));
    Ok(items)
}

fn tell(store: &Store, port: u16, error: &str) -> Result<(), CaptainError> {
    if !open_cards(store)?.is_empty() {
        return Ok(());
    }
    let p = CreateAskParams {
        body: format!(
            "{LEAD} {port} ({error}). Until it can, agents start without connectors, and the browser version and outside MCP clients cannot connect. Usually another program holds the port: `lsof -nP -iTCP:{port} -sTCP:LISTEN` names it. Quit it and Captain takes the port within seconds; this card closes by itself. Agents started before that need a restart to get their connectors."
        ),
        kind: Some(AskKind::Stuck),
        reason: Some(AskReason::PortTaken),
        route_to: Some("user".into()),
        ..CreateAskParams::default()
    };
    store.command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
    Ok(())
}

fn close_cards(store: &Store) -> Result<(), CaptainError> {
    for a in open_cards(store)? {
        let p = DismissParams {
            id: a.id,
            reason: Some("the port is open".into()),
        };
        store.command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
    }
    Ok(())
}
