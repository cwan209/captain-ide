//! Assembly and lifecycle: register every domain, take the socket (the single-instance lock),
//! serve, start the domains, and on shutdown drain in reverse order (TECH_DESIGN §7.2).

use std::sync::Arc;
use std::time::Duration;

use captain_protocol::{CaptainError, ErrorCode};

use crate::clock::Clock;
use crate::config::DaemonConfig;
use crate::dispatch::Dispatcher;
use crate::domain::{Domain, Registry};
use crate::domains::system::System;
use crate::runtime::{Phase, Runtime};
use crate::server::socket::{Acquired, acquire_socket, still_owner};
use crate::server::{ConnectionOptions, serve_connection};
use crate::web::{Web, WebDeps, start_web};

/// How often the daemon checks that its socket file was not replaced by another daemon.
const OWNER_CHECK: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Served until shut down.
    Stopped,
    /// Another daemon owns the socket; nothing was started.
    AnotherDaemon,
}

pub struct Daemon {
    rt: Arc<Runtime>,
    domains: Vec<Arc<dyn Domain>>,
    web: Arc<Web>,
}

impl std::fmt::Debug for Daemon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Daemon")
            .field(
                "domains",
                &self.domains.iter().map(|d| d.name()).collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl Daemon {
    /// A daemon with the runtime's own `system` domain.
    #[must_use]
    pub fn new(rt: Arc<Runtime>) -> Self {
        let web = Arc::new(Web::new(&rt));
        let mut d = Self {
            rt,
            domains: Vec::new(),
            web: Arc::clone(&web),
        };
        d.add(Arc::new(System {
            limits: crate::domains::system::AgentLimits::default(),
        }));
        d.add(web);
        d
    }

    #[must_use]
    pub fn runtime(&self) -> &Arc<Runtime> {
        &self.rt
    }

    /// Domains start in the order added and stop in reverse.
    pub fn add(&mut self, domain: Arc<dyn Domain>) -> &mut Self {
        self.domains.push(domain);
        self
    }

    /// Every domain's handlers in one table; a duplicate or unknown method is an error.
    pub fn registry(&self) -> Result<Registry, CaptainError> {
        let mut reg = Registry::default();
        for d in &self.domains {
            reg.begin(d.name());
            Arc::clone(d).register(&mut reg)?;
        }
        Ok(reg)
    }

    /// Serve until `rt.shutdown` is cancelled.
    pub async fn serve(self) -> Result<Outcome, CaptainError> {
        let mut registry = self.registry()?;
        let http = registry.take_http();
        let registry = Arc::new(registry);
        let rt = Arc::clone(&self.rt);
        let path = rt.config.socket_path.clone();
        let (listener, inode) = match acquire_socket(&path).await? {
            Acquired::Bound { listener, inode } => (listener, inode),
            Acquired::AnotherDaemon => return Ok(Outcome::AnotherDaemon),
        };
        tracing::info!(socket = %path.display(), missing = registry.missing().len(), "serving");
        let dispatcher = Dispatcher::new(Arc::clone(&rt), registry);
        let web_dispatcher = dispatcher.clone();

        let accept_rt = Arc::clone(&rt);
        let accept = tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = accept_rt.shutdown.cancelled() => break,
                    conn = listener.accept() => match conn {
                        Ok((stream, _)) => {
                            let (r, w) = stream.into_split();
                            tokio::spawn(serve_connection(
                                r,
                                w,
                                Arc::clone(&accept_rt),
                                dispatcher.clone(),
                                ConnectionOptions::default(),
                            ));
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "accept failed");
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                    },
                }
            }
        });

        let owner_rt = Arc::clone(&rt);
        let owner_path = path.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(OWNER_CHECK);
            loop {
                tokio::select! {
                    () = owner_rt.shutdown.cancelled() => break,
                    _ = tick.tick() => {
                        if !still_owner(&owner_path, inode) {
                            tracing::warn!("socket file replaced or removed; another daemon took over");
                            owner_rt.shutdown.cancel();
                            break;
                        }
                    }
                }
            }
        });

        let mut started = Vec::new();
        for d in &self.domains {
            if rt.shutdown.is_cancelled() {
                break;
            }
            if let Err(e) = Arc::clone(d).start().await {
                tracing::error!(domain = d.name(), error = %e, "domain failed to start");
                rt.shutdown.cancel();
                break;
            }
            started.push(Arc::clone(d));
        }
        if let Some(port) = rt.config.web_port
            && !rt.shutdown.is_cancelled()
        {
            self.start_web(port, web_dispatcher, http).await;
        }
        if !rt.shutdown.is_cancelled() && rt.phase() == Phase::Starting {
            rt.set_phase(Phase::Ready);
        }

        rt.shutdown.cancelled().await;
        rt.set_phase(Phase::Draining);
        for d in started.into_iter().rev() {
            d.stop().await;
        }
        let _ = accept.await;
        if still_owner(&path, inode) {
            let _ = std::fs::remove_file(&path);
        }
        Ok(Outcome::Stopped)
    }
}

impl Daemon {
    /// A taken port costs the browser version, not the daemon (§9.4).
    async fn start_web(&self, port: u16, dispatcher: Dispatcher, extra: axum::Router) {
        let deps = WebDeps {
            rt: Arc::clone(&self.rt),
            dispatcher,
            auth: Arc::clone(&self.web.auth),
            confirm: Arc::clone(&self.web.confirm),
            ui_dir: self.rt.config.ui_dir.clone(),
            extra,
        };
        match start_web(deps, port).await {
            Ok(ports) => {
                self.rt.set_web_ports(ports);
                tracing::info!(port = ports.port, confirm_port = ?ports.confirm_port, "browser version listening");
            }
            Err(e) => tracing::warn!(error = %e, port, "browser version not started"),
        }
    }
}

/// `capi daemon run`: the daemon in the foreground until SIGTERM, SIGINT or SIGHUP. Exit 0 also
/// when another daemon already serves (launchd must not restart us).
pub fn run_foreground(config: DaemonConfig) -> Result<i32, CaptainError> {
    let level = if config.var("CAPTAIN_LOG_LEVEL") == Some("debug") {
        "debug"
    } else {
        "info"
    };
    let _ = tracing_subscriber::fmt()
        .json()
        .with_writer(std::io::stderr)
        .with_env_filter(tracing_subscriber::EnvFilter::new(level))
        .try_init();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("captaind")
        .build()
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("tokio runtime: {e}")))?;
    runtime.block_on(async move {
        let rt = Runtime::new(config, Clock::system())?;
        let shutdown = rt.shutdown.clone();
        tokio::spawn(async move {
            wait_for_signal().await;
            shutdown.cancel();
        });
        let daemon = Daemon::new(rt);
        match daemon.serve().await? {
            Outcome::Stopped => tracing::info!("stopped"),
            Outcome::AnotherDaemon => tracing::info!("another daemon is running; exiting"),
        }
        Ok(0)
    })
}

async fn wait_for_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let (Ok(mut term), Ok(mut int), Ok(mut hup)) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
        signal(SignalKind::hangup()),
    ) else {
        tracing::error!("could not install signal handlers");
        return std::future::pending().await;
    };
    tokio::select! {
        _ = term.recv() => tracing::info!(signal = "SIGTERM", "shutting down"),
        _ = int.recv() => tracing::info!(signal = "SIGINT", "shutting down"),
        _ = hup.recv() => tracing::info!(signal = "SIGHUP", "shutting down"),
    }
}
