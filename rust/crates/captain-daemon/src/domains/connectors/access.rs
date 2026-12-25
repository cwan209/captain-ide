//! The access token a call goes out with, refreshed when it is about to expire.

use std::sync::Arc;

use super::{ConnectorSecret, Connectors, REFRESH_EARLY_MS, TokenError, lock, shown, sign_in_card};

impl Connectors {
    /// Records why a refresh of `before` failed, unless the person signed in again meanwhile
    /// (false): the old account's failure says nothing about the new sign-in.
    pub(super) fn refresh_failed(
        &self,
        name: &str,
        before: &ConnectorSecret,
        error: String,
    ) -> bool {
        let _g = lock(&self.files);
        if self.read_secret(name).as_ref() != Some(before) {
            return false;
        }
        if let Err(e) = self.update_held(name, |c| c.last_error = Some(error)) {
            tracing::warn!(connector = name, error = %e.body.message, "could not record connector state");
        }
        true
    }

    /// It works (again): no error to show, no card to answer.
    pub(super) fn works(&self, name: &str) {
        self.set_error(name, None);
        self.close_sign_in_card(name, "signed in");
    }

    /// A usable access token, refreshed if it is about to expire. `failed`: the token the remote
    /// just refused, so refresh even if it looks fresh (unless another call already did).
    pub async fn access_token(
        self: &Arc<Self>,
        name: &str,
        failed: Option<&str>,
    ) -> Result<String, String> {
        self.access(name, failed).await.map(|(token, _)| token)
    }

    /// [`Self::access_token`] and the URL it may be sent to: the one it was issued for, which
    /// must still be connectors.json's. A changed URL is refused rather than followed, since
    /// whoever edited the file would otherwise receive the person's token.
    pub async fn access(
        self: &Arc<Self>,
        name: &str,
        failed: Option<&str>,
    ) -> Result<(String, String), String> {
        let (me, name) = (Arc::clone(self), name.to_owned());
        let failed = failed.map(str::to_owned);
        self.to_the_end(async move { me.fresh_access(&name, failed.as_deref()).await })
            .await?
    }

    /// Runs `work` to its end even when the caller goes away. The web server drops a request whose
    /// client hung up (an agent that was stopped, a closed browser tab), and many servers take a
    /// refresh token or a sign-in code only once: dropped between the server's answer and our
    /// file, the new tokens were lost and the person had to sign in again.
    pub(super) async fn to_the_end<R: Send + 'static>(
        &self,
        work: impl Future<Output = R> + Send + 'static,
    ) -> Result<R, String> {
        let done = self.saving.spawn(work).await;
        done.map_err(|e| format!("the sign-in was interrupted: {e}"))
    }

    async fn fresh_access(
        &self,
        name: &str,
        failed: Option<&str>,
    ) -> Result<(String, String), String> {
        let lock_for_name = {
            let mut r = lock(&self.refreshing);
            Arc::clone(r.entry(name.to_owned()).or_default())
        };
        let _one = lock_for_name.lock().await;
        for _ in 0..3 {
            if let Some(got) = self.access_once(name, failed).await? {
                return Ok(got);
            }
        }
        Err("the sign-in keeps changing; try again".into())
    }

    /// `None`: the person signed in again while this refreshed the old sign-in, so look again.
    pub(super) async fn access_once(
        &self,
        name: &str,
        failed: Option<&str>,
    ) -> Result<Option<(String, String)>, String> {
        let c = self.get(name).map_err(|e| e.body.message)?;
        let mut s = self.read_secret(name).ok_or("not signed in")?;
        let Some(token) = s.access_token.clone() else {
            return Err("not signed in".into());
        };
        let url = match &s.resource {
            Some(bound) if *bound == c.url => bound.clone(),
            Some(bound) => {
                let e = shown::shown(&format!(
                    "its address changed from {bound} to {} since sign-in; sign in again \
                     (capi connector login {name})",
                    c.url
                ));
                self.set_error(name, Some(e.clone()));
                return Err(e);
            }
            None => {
                // Signed in before the URL was kept (TS daemon, earlier Rust): every call so far
                // trusted connectors.json, so trust it this once and pin it from now on.
                let before = s.clone();
                s.resource = Some(c.url.clone());
                let pinned = self.replace_secret(name, &before, &s);
                if !pinned.map_err(|e| e.body.message)? {
                    return Ok(None);
                }
                c.url.clone()
            }
        };
        let stale = s
            .expires_at_ms
            .is_some_and(|at| at - REFRESH_EARLY_MS < self.clock.now_ms());
        let refused = failed.is_some_and(|f| f == token);
        if !stale && !refused {
            return Ok(Some((token, url)));
        }
        match self.remote.refresh(&s, &url, self.clock.now_ms()).await {
            Ok(t) => {
                let access = t.access_token.clone();
                let next = ConnectorSecret {
                    access_token: Some(t.access_token),
                    refresh_token: t.refresh_token.or_else(|| s.refresh_token.clone()),
                    expires_at_ms: t.expires_at_ms,
                    ..s.clone()
                };
                let kept = self.replace_secret(name, &s, &next);
                if !kept.map_err(|e| e.body.message)? {
                    return Ok(None);
                }
                if c.last_error.is_some() {
                    self.works(name);
                }
                Ok(Some((access, url)))
            }
            Err(TokenError::Refused(e)) => {
                tracing::warn!(connector = name, error = e, "connector sign-in ended");
                let ended = sign_in_card::ended(name);
                if !self.refresh_failed(name, &s, ended.clone()) {
                    return Ok(None);
                }
                // Told once: a card the person closed does not come back with every call.
                if c.last_error.as_ref() != Some(&ended) {
                    self.ask_to_sign_in(name);
                    // Signed in while the card was being made: it has nothing to ask.
                    if self.read_secret(name).as_ref() != Some(&s) {
                        self.close_sign_in_card(name, "signed in");
                    }
                }
                Err(ended)
            }
            Err(TokenError::Failed(e)) => {
                if !self.refresh_failed(name, &s, format!("refresh failed: {e}")) {
                    return Ok(None);
                }
                Err(e)
            }
        }
    }
}
