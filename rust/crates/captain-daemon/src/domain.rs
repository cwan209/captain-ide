//! The domain framework (TECH_DESIGN §4.6): a domain registers its method handlers by name and may
//! run background work between `start` and `stop`. Parsing, permissions, phase gates and result
//! checks are the dispatcher's, so a handler only does the work.
//!
//! A domain is built with the shared [`Runtime`] and whatever other domains or stores it uses:
//!
//! ```ignore
//! pub struct Asks { rt: Arc<Runtime>, core: CoreHandle }
//! impl Domain for Asks {
//!     fn name(&self) -> &'static str { "asks" }
//!     fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
//!         let me = Arc::clone(&self);
//!         reg.sync("ask.list", move |p: ListParams, call| me.list(p, call))?;
//!         let me = Arc::clone(&self);
//!         reg.method("ask.wait", move |p: WaitParams, call| {
//!             let me = Arc::clone(&me);
//!             async move { me.wait(p, call).await }
//!         })
//!     }
//! }
//! ```

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use captain_protocol::{Api, CaptainError, ErrorCode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::caller::Caller;
use crate::runtime::Runtime;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The request options (`opts` of a `req` frame).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallOptions {
    #[serde(default)]
    pub dry_run: bool,
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub confirmed: bool,
}

/// One call as a handler sees it.
#[derive(Debug, Clone)]
pub struct Call {
    pub caller: Caller,
    pub opts: CallOptions,
    /// Cancelled when the caller's connection closes (a hook Claude has killed) or the daemon
    /// shuts down. Handlers that wait select on it.
    pub cancel: CancellationToken,
    pub rt: Arc<Runtime>,
}

pub trait Domain: Send + Sync + 'static {
    fn name(&self) -> &'static str;

    /// Add this domain's handlers. Called once, before the socket serves.
    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError>;

    /// Background work once the socket serves (phase `starting`): reconcile, spawn timers. The
    /// daemon turns `ready` when every domain has started. Spawned tasks should stop when
    /// `rt.shutdown` is cancelled.
    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        Box::pin(async { Ok(()) })
    }

    /// The daemon is shutting down: finish or hand off in-flight work. Domains stop in reverse
    /// order of registration.
    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        Box::pin(async {})
    }
}

pub(crate) type Handler =
    Arc<dyn Fn(Value, Call) -> BoxFuture<'static, Result<Value, CaptainError>> + Send + Sync>;

pub(crate) struct Entry {
    pub domain: &'static str,
    pub handler: Handler,
    /// Not in the protocol snapshot: answers only in test builds, for the user only, and checks
    /// its own params.
    pub test_only: bool,
}

/// Method name → handler. Every name must be a method of the protocol snapshot (or registered
/// with [`Registry::test_only`]) and may be registered once.
#[derive(Default)]
pub struct Registry {
    entries: BTreeMap<String, Entry>,
    current: &'static str,
    http: Vec<axum::Router>,
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map()
            .entries(self.entries.iter().map(|(k, e)| (k, e.domain)))
            .finish()
    }
}

impl Registry {
    pub(crate) fn begin(&mut self, domain: &'static str) {
        self.current = domain;
    }

    /// An async handler.
    pub fn method<P, R, F, Fut>(&mut self, method: &str, f: F) -> Result<(), CaptainError>
    where
        P: DeserializeOwned + Send + 'static,
        R: Serialize + Send + 'static,
        F: Fn(P, Call) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<R, CaptainError>> + Send + 'static,
    {
        Api::get()?.method(method).map_err(|_| {
            CaptainError::new(
                ErrorCode::Internal,
                format!("{}: {method} is not a protocol method", self.current),
            )
        })?;
        self.insert(method, false, wrap(method, f))
    }

    /// A handler that answers without waiting (core commands and queries).
    pub fn sync<P, R, F>(&mut self, method: &str, f: F) -> Result<(), CaptainError>
    where
        P: DeserializeOwned + Send + 'static,
        R: Serialize + Send + 'static,
        F: Fn(P, &Call) -> Result<R, CaptainError> + Send + Sync + 'static,
    {
        self.method(method, move |p: P, call: Call| {
            let out = f(p, &call);
            async move { out }
        })
    }

    /// A test-build-only method outside the protocol (`system.clockAdvance`, §17.2).
    pub fn test_only<P, R, F, Fut>(&mut self, method: &str, f: F) -> Result<(), CaptainError>
    where
        P: DeserializeOwned + Send + 'static,
        R: Serialize + Send + 'static,
        F: Fn(P, Call) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<R, CaptainError>> + Send + 'static,
    {
        if Api::get()?.method(method).is_ok() {
            return Err(CaptainError::new(
                ErrorCode::Internal,
                format!("{method} is a protocol method, not a test-only one"),
            ));
        }
        self.insert(method, true, wrap(method, f))
    }

    fn insert(
        &mut self,
        method: &str,
        test_only: bool,
        handler: Handler,
    ) -> Result<(), CaptainError> {
        if let Some(prev) = self.entries.get(method) {
            return Err(CaptainError::new(
                ErrorCode::Internal,
                format!(
                    "{method} registered by both {} and {}",
                    prev.domain, self.current
                ),
            ));
        }
        self.entries.insert(
            method.to_owned(),
            Entry {
                domain: self.current,
                handler,
                test_only,
            },
        );
        Ok(())
    }

    /// HTTP routes on the browser shell's port (the OAuth redirect, the agents' MCP proxy).
    /// They sit behind its Host check, and `/mcp/*` refuses any request with an Origin; every
    /// other check (auth, methods) is the route's own. Unused when the browser shell is off.
    pub fn http(&mut self, router: axum::Router) {
        self.http.push(router);
    }

    /// Every domain's routes in one router.
    pub(crate) fn take_http(&mut self) -> axum::Router {
        std::mem::take(&mut self.http)
            .into_iter()
            .fold(axum::Router::new(), axum::Router::merge)
    }

    pub(crate) fn get(&self, method: &str) -> Option<&Entry> {
        self.entries.get(method)
    }

    /// Protocol methods nobody handles yet (the port's to-do list).
    #[must_use]
    pub fn missing(&self) -> Vec<String> {
        Api::get().map_or_else(
            |_| Vec::new(),
            |api| {
                api.methods()
                    .map(|(m, _)| m)
                    .filter(|m| !self.entries.contains_key(*m))
                    .map(str::to_owned)
                    .collect()
            },
        )
    }

    #[must_use]
    pub fn domain_of(&self, method: &str) -> Option<&'static str> {
        self.entries.get(method).map(|e| e.domain)
    }
}

fn wrap<P, R, F, Fut>(method: &str, f: F) -> Handler
where
    P: DeserializeOwned + Send + 'static,
    R: Serialize + Send + 'static,
    F: Fn(P, Call) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<R, CaptainError>> + Send + 'static,
{
    let method = method.to_owned();
    let f = Arc::new(f);
    Arc::new(move |params: Value, call: Call| {
        // The schema check already passed, so a failure here means the handler's param struct
        // disagrees with the snapshot: report which field.
        let parsed = serde_json::from_value::<P>(params).map_err(|e| {
            CaptainError::new(
                ErrorCode::Validation,
                format!("invalid params for {method}: {e}"),
            )
        });
        let f = Arc::clone(&f);
        let method = method.clone();
        Box::pin(async move {
            let result = f(parsed?, call).await?;
            serde_json::to_value(result).map_err(|e| {
                CaptainError::new(ErrorCode::Internal, format!("{method} result: {e}"))
            })
        })
    })
}
