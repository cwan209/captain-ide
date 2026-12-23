//! OAuth for remote MCP servers, as the MCP authorization spec lays it out: find the authorization
//! server from the resource (RFC 9728, then RFC 8414), register a public client (RFC 7591), sign
//! in with PKCE (S256), refresh with the refresh token. Everything the servers send is parsed;
//! nothing here touches disk.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use url::Url;

use super::shown::shown;

/// A failure talking to a remote server; its text ends up in `lastError` or a sign-in page.
pub type OAuthError = String;

/// Metadata, registration and token answers are small; a server sending more is not one to trust.
const MAX_RESPONSE: usize = 1024 * 1024;
/// A sign-in or refresh that has not answered by now will not; the proxy call waiting on it fails.
const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// An endpoint the daemon may send codes, refresh tokens or client secrets to: https, or http on
/// this machine (a local test server). Anything else would put them on the wire in clear.
pub fn endpoint(u: &str, what: &str) -> Result<Url, OAuthError> {
    let url = Url::parse(u).map_err(|e| format!("{what}: {}: {e}", shown(u)))?;
    match url.scheme() {
        "https" => Ok(url),
        "http" if is_loopback(&url) => Ok(url),
        _ => Err(format!("{what}: {}: must be an https address", shown(u))),
    }
}

/// `localhost` or a loopback IP literal.
#[must_use]
pub fn is_loopback(u: &Url) -> bool {
    match u.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// RFC 8414 metadata. Unknown fields are kept so the secret file round-trips what the server sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuthServerMetadata {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registration_endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_challenge_methods_supported: Option<Vec<String>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl AuthServerMetadata {
    fn check(self) -> Result<Self, OAuthError> {
        for (what, u) in [
            ("authorization_endpoint", Some(&self.authorization_endpoint)),
            ("token_endpoint", Some(&self.token_endpoint)),
            ("registration_endpoint", self.registration_endpoint.as_ref()),
        ] {
            if let Some(u) = u {
                endpoint(u, &format!("authorization server metadata: {what}"))?;
            }
        }
        Ok(self)
    }
}

/// What is kept per connector, in a 0600 file under `secrets/connectors/`. Same file as TS.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectorSecret {
    pub auth_server: AuthServerMetadata,
    pub client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    pub redirect_uri: String,
    /// The MCP server URL the tokens were issued for (RFC 8707 `resource`). The proxy sends them
    /// only there, whatever connectors.json says now. Absent in files from before it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// ms since epoch; absent: the server did not say. A float in files TS wrote.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "ms_from_number"
    )]
    pub expires_at_ms: Option<i64>,
}

fn ms_from_number<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    let v = Option::<f64>::deserialize(d)?;
    // Whole milliseconds are all that matter here; the cast cannot overflow for real dates.
    #[allow(clippy::cast_possible_truncation)]
    Ok(v.map(|f| f.round() as i64))
}

/// Tokens from one token response.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at_ms: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct ResourceMetadata {
    authorization_servers: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Registration {
    client_id: String,
    client_secret: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: Option<f64>,
    refresh_token: Option<String>,
}

/// Why the token endpoint gave no token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenError {
    /// The server refused what it was given: for a refresh, only a new sign-in helps.
    Refused(OAuthError),
    /// Anything else (network, a server fault): a later try may work.
    Failed(OAuthError),
}

/// Refusals that pass by themselves, though they come as a client error or Slack's `ok: false`.
const PASSING: [&str; 7] = [
    "temporarily_unavailable",
    "slow_down",
    "ratelimited",
    "service_unavailable",
    "request_timeout",
    "internal_error",
    "fatal_error",
];

impl TokenError {
    fn refused(what: OAuthError, code: Option<&str>) -> Self {
        match code {
            Some(c) if PASSING.contains(&c) => Self::Failed(what),
            _ => Self::Refused(what),
        }
    }

    #[must_use]
    pub fn text(self) -> OAuthError {
        match self {
            Self::Refused(e) | Self::Failed(e) => e,
        }
    }
}

impl From<OAuthError> for TokenError {
    fn from(e: OAuthError) -> Self {
        Self::Failed(e)
    }
}

/// The HTTP client for OAuth (discovery, registration, tokens). Only [`Remote::new`] makes one,
/// so it never follows a redirect (a 30x could carry a code or refresh token to another host) and
/// never waits forever.
#[derive(Debug, Clone)]
pub struct Remote {
    http: reqwest::Client,
}

impl Remote {
    /// `builder` carries what differs per caller (a proxy setting in tests); the rules are added.
    pub fn new(builder: reqwest::ClientBuilder) -> Result<Self, OAuthError> {
        let http = builder
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(TIMEOUT)
            .timeout(TIMEOUT)
            .build()
            .map_err(|e| format!("http client: {e}"))?;
        Ok(Self { http })
    }

    async fn json(&self, req: reqwest::RequestBuilder, what: &str) -> Result<Value, OAuthError> {
        let res = req.send().await.map_err(|e| format!("{what}: {e}"))?;
        if !res.status().is_success() {
            return Err(format!("{what}: HTTP {}", res.status().as_u16()));
        }
        let bytes = capped(res, what).await?;
        serde_json::from_slice(&bytes).map_err(|e| format!("{what}: {e}"))
    }

    /// Where to sign in for this MCP server.
    pub async fn discover(&self, mcp_url: &str) -> Result<AuthServerMetadata, OAuthError> {
        let mcp = endpoint(mcp_url, "MCP server")?;
        // An unauthenticated request should answer 401 with a pointer to the resource metadata.
        let probe = self
            .http
            .post(mcp.clone())
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .body(r#"{"jsonrpc":"2.0","id":0,"method":"ping"}"#)
            .send()
            .await;
        // The addresses asked next are on the same host: each would wait as long, and "no metadata"
        // would hide that nothing answers there.
        if let Err(e) = &probe
            && (e.is_connect() || e.is_timeout())
        {
            return Err(unreachable(&mcp, e));
        }
        let meta_url = probe.ok().and_then(|r| {
            r.headers()
                .get("www-authenticate")
                .and_then(|v| v.to_str().ok())
                .and_then(resource_metadata_url)
        });
        // The 401 names the address, so it is checked like any other.
        let meta_url = match meta_url.filter(|u| endpoint(u, "resource metadata").is_ok()) {
            Some(u) => u,
            None => well_known(&mcp, "oauth-protected-resource"),
        };
        let origin = mcp.origin().ascii_serialization();
        let issuer = match self
            .json(self.http.get(&meta_url), "resource metadata")
            .await
        {
            Ok(v) => serde_json::from_value::<ResourceMetadata>(v)
                .ok()
                .and_then(|m| m.authorization_servers.into_iter().next())
                .filter(|s| endpoint(s, "authorization server").is_ok())
                .unwrap_or_else(|| origin.clone()),
            // Older servers: the MCP server's own origin is the authorization server.
            Err(_) => origin,
        };
        let issuer_url = endpoint(&issuer, "authorization server")?;
        for name in ["oauth-authorization-server", "openid-configuration"] {
            let Ok(res) = self.http.get(well_known(&issuer_url, name)).send().await else {
                continue;
            };
            if !res.status().is_success() {
                continue;
            }
            let bytes = capped(res, "authorization server metadata").await?;
            let meta: AuthServerMetadata = serde_json::from_slice(&bytes)
                .map_err(|e| format!("authorization server metadata: {e}"))?;
            return meta.check();
        }
        Err(format!(
            "no OAuth authorization server metadata for {issuer}"
        ))
    }

    pub async fn register(
        &self,
        auth: &AuthServerMetadata,
        redirect_uri: &str,
    ) -> Result<(String, Option<String>), OAuthError> {
        let Some(reg) = &auth.registration_endpoint else {
            return Err("the server does not allow dynamic client registration".into());
        };
        let body = serde_json::json!({
            "client_name": "Captain",
            "redirect_uris": [redirect_uri],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        });
        let url = endpoint(reg, "registration_endpoint")?;
        let req = self
            .http
            .post(url)
            .header("content-type", "application/json")
            .body(body.to_string());
        let v = self.json(req, "client registration").await?;
        let r: Registration =
            serde_json::from_value(v).map_err(|e| format!("client registration: {e}"))?;
        if r.client_id.is_empty() {
            return Err("client registration: empty client_id".into());
        }
        Ok((r.client_id, r.client_secret))
    }

    async fn token_request(
        &self,
        secret: &ConnectorSecret,
        mut form: Vec<(&str, String)>,
        now_ms: i64,
    ) -> Result<Tokens, TokenError> {
        form.push(("client_id", secret.client_id.clone()));
        if let Some(s) = &secret.client_secret {
            form.push(("client_secret", s.clone()));
        }
        let body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form.iter().map(|(k, v)| (*k, v.as_str())))
            .finish();
        // Checked again here: the secret file may predate the check, or be edited by hand.
        let url = endpoint(&secret.auth_server.token_endpoint, "token_endpoint")?;
        let res = self
            .http
            .post(url)
            .header("content-type", "application/x-www-form-urlencoded")
            .header("accept", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|e| format!("token request: {e}"))?;
        let status = res.status().as_u16();
        if !res.status().is_success() && !matches!(status, 400 | 401) {
            return Err(format!("token request: HTTP {status}").into());
        }
        let raw = capped(res, "token request").await?;
        let raw = serde_json::from_slice::<Value>(&raw);
        let code = raw.as_ref().ok().and_then(error_code);
        if status >= 400 {
            let why = code.map_or_else(String::new, |c| format!(" ({c})"));
            let what = format!("token request: HTTP {status}{why}");
            return Err(TokenError::refused(what, code));
        }
        if let Some(c) = code {
            return Err(TokenError::refused(format!("token request: {c}"), code));
        }
        let raw = raw.map_err(|e| format!("token request: {e}"))?;
        Ok(token_from(&raw, now_ms)?)
    }

    pub async fn exchange_code(
        &self,
        secret: &ConnectorSecret,
        code: &str,
        verifier: &str,
        resource: &str,
        now_ms: i64,
    ) -> Result<Tokens, OAuthError> {
        self.token_request(
            secret,
            vec![
                ("grant_type", "authorization_code".into()),
                ("code", code.into()),
                ("code_verifier", verifier.into()),
                ("redirect_uri", secret.redirect_uri.clone()),
                ("resource", resource.into()),
            ],
            now_ms,
        )
        .await
        .map_err(TokenError::text)
    }

    pub async fn refresh(
        &self,
        secret: &ConnectorSecret,
        resource: &str,
        now_ms: i64,
    ) -> Result<Tokens, TokenError> {
        let Some(rt) = &secret.refresh_token else {
            return Err(TokenError::Refused("no refresh token".into()));
        };
        self.token_request(
            secret,
            vec![
                ("grant_type", "refresh_token".into()),
                ("refresh_token", rt.clone()),
                ("resource", resource.into()),
            ],
            now_ms,
        )
        .await
    }
}

/// Nothing answers at `url`: its innermost reason, for `e` itself only says "error sending request".
fn unreachable(url: &Url, e: &reqwest::Error) -> OAuthError {
    let host = url.host_str().unwrap_or("the server");
    if e.is_timeout() {
        return format!("{host} does not answer");
    }
    let mut why: &dyn std::error::Error = e;
    while let Some(inner) = why.source() {
        why = inner;
    }
    format!("cannot reach {host}: {why}")
}

/// The body, refused past [`MAX_RESPONSE`] (without reading the rest).
async fn capped(mut res: reqwest::Response, what: &str) -> Result<Vec<u8>, OAuthError> {
    let too_big = || format!("{what}: answer larger than {MAX_RESPONSE} bytes");
    if res
        .content_length()
        .is_some_and(|n| n > MAX_RESPONSE as u64)
    {
        return Err(too_big());
    }
    let mut out = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|e| format!("{what}: {e}"))? {
        if out.len() + chunk.len() > MAX_RESPONSE {
            return Err(too_big());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// The OAuth error code of an answer without a token. Slack and GitHub send theirs with a 200.
/// Only a code (it ends up on the connectors page), never free text from the server.
fn error_code(raw: &Value) -> Option<&str> {
    if raw.get("access_token").is_some() {
        return None;
    }
    let code = raw.get("error").and_then(Value::as_str);
    let is_code = |c: &&str| {
        (1..=64).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
    };
    match code.filter(is_code) {
        None if raw.get("ok") == Some(&Value::Bool(false)) => Some("refused"),
        c => c,
    }
}

/// The tokens of a good answer. Slack may nest a user token under `authed_user`.
fn token_from(raw: &Value, now_ms: i64) -> Result<Tokens, OAuthError> {
    let obj = raw.as_object();
    let nested = obj.and_then(|o| {
        if o.get("access_token").is_none() {
            o.get("authed_user").filter(|v| v.is_object())
        } else {
            None
        }
    });
    let t: TokenResponse = serde_json::from_value(nested.unwrap_or(raw).clone())
        .map_err(|e| format!("token request: {e}"))?;
    if t.access_token.is_empty() {
        return Err("token request: empty access_token".into());
    }
    let expires_at_ms = match t.expires_in {
        Some(s) if s > 0.0 => {
            // Seconds to ms; a server would have to send ~292 million years to overflow.
            #[allow(clippy::cast_possible_truncation)]
            let ms = (s * 1000.0).round() as i64;
            Some(now_ms.saturating_add(ms))
        }
        Some(_) => return Err("token request: expires_in must be positive".into()),
        None => None,
    };
    Ok(Tokens {
        access_token: t.access_token,
        refresh_token: t.refresh_token,
        expires_at_ms,
    })
}

/// `resource_metadata="…"` from a 401's WWW-Authenticate, if the server sent one.
#[must_use]
pub fn resource_metadata_url(header: &str) -> Option<String> {
    let start = header.find("resource_metadata=\"")? + "resource_metadata=\"".len();
    let rest = &header[start..];
    let end = rest.find('"')?;
    (end > 0).then(|| rest[..end].to_owned())
}

fn well_known(base: &Url, name: &str) -> String {
    let path = base.path().trim_end_matches('/');
    format!(
        "{}/.well-known/{name}{path}",
        base.origin().ascii_serialization()
    )
}

#[must_use]
pub fn random_b64url(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut b);
    URL_SAFE_NO_PAD.encode(b)
}

/// A PKCE pair: (verifier, S256 challenge).
#[must_use]
pub fn pkce() -> (String, String) {
    let verifier = random_b64url(32);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

#[derive(Debug)]
pub struct AuthorizeRequest<'a> {
    pub auth: &'a AuthServerMetadata,
    pub client_id: &'a str,
    pub redirect_uri: &'a str,
    pub challenge: &'a str,
    pub state: &'a str,
    pub resource: &'a str,
    pub scopes: &'a [String],
}

pub fn authorize_url(p: &AuthorizeRequest<'_>) -> Result<String, OAuthError> {
    let mut u = Url::parse(&p.auth.authorization_endpoint)
        .map_err(|e| format!("authorization_endpoint: {e}"))?;
    {
        let mut q = u.query_pairs_mut();
        q.append_pair("response_type", "code")
            .append_pair("client_id", p.client_id)
            .append_pair("redirect_uri", p.redirect_uri)
            .append_pair("code_challenge", p.challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("state", p.state)
            // RFC 8707: the token is for this MCP server and no other.
            .append_pair("resource", p.resource);
        if !p.scopes.is_empty() {
            q.append_pair("scope", &p.scopes.join(" "));
        }
    }
    Ok(u.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resource_metadata_from_www_authenticate() {
        assert_eq!(
            resource_metadata_url(r#"Bearer resource_metadata="https://x/.well-known/a""#),
            Some("https://x/.well-known/a".into())
        );
        assert_eq!(resource_metadata_url("Bearer"), None);
    }

    #[test]
    fn well_known_keeps_the_path() {
        let u = Url::parse("https://mcp.example.com/v2/mcp").unwrap();
        assert_eq!(
            well_known(&u, "oauth-protected-resource"),
            "https://mcp.example.com/.well-known/oauth-protected-resource/v2/mcp"
        );
        let root = Url::parse("https://auth.example.com").unwrap();
        assert_eq!(
            well_known(&root, "oauth-authorization-server"),
            "https://auth.example.com/.well-known/oauth-authorization-server"
        );
    }

    #[test]
    fn endpoints_must_be_https_or_this_machine() {
        assert!(endpoint("https://auth.example.com/token", "t").is_ok());
        for local in [
            "http://127.0.0.1:9/token",
            "http://127.8.0.1/t",
            "http://[::1]:9/t",
            "http://localhost:9/t",
        ] {
            assert!(endpoint(local, "t").is_ok(), "{local}");
        }
        for bad in [
            "http://auth.example.com/token",
            "http://10.0.0.1/token",
            "http://127.0.0.1.evil.example/token",
            "ftp://auth.example.com/token",
            "file:///etc/passwd",
            "not a url",
        ] {
            assert!(endpoint(bad, "t").is_err(), "{bad}");
        }
    }

    #[test]
    fn pkce_challenge_is_s256_of_the_verifier() {
        let (v, c) = pkce();
        assert!(v.len() >= 43);
        assert_eq!(c, URL_SAFE_NO_PAD.encode(Sha256::digest(v.as_bytes())));
    }

    #[test]
    fn slack_token_errors_and_nested_user_tokens() {
        let code = |v: Value| error_code(&v).map(str::to_owned);
        assert_eq!(
            code(json!({"ok": false, "error": "invalid_code"})).as_deref(),
            Some("invalid_code")
        );
        assert_eq!(
            code(json!({"error": "bad_refresh_token"})).as_deref(),
            Some("bad_refresh_token")
        );
        // Free text from the server is not a code.
        assert_eq!(
            code(json!({"ok": false, "error": "Go to https://x"})).as_deref(),
            Some("refused")
        );
        assert_eq!(code(json!({"ok": true, "access_token": "a"})), None);
        let t = token_from(
            &json!({"ok": true, "authed_user": {"access_token": "xoxp", "expires_in": 10}}),
            1000,
        )
        .unwrap();
        assert_eq!(t.access_token, "xoxp");
        assert_eq!(t.expires_at_ms, Some(11_000));
        assert!(token_from(&json!({"access_token": ""}), 0).is_err());
    }

    #[test]
    fn secret_file_written_by_ts_parses() {
        let ts = r#"{"authServer":{"issuer":"https://a","authorization_endpoint":"https://a/authorize","token_endpoint":"https://a/token","scopes_supported":["x"]},"clientId":"cid","redirectUri":"http://127.0.0.1:1/oauth/callback","accessToken":"at","refreshToken":"rt","expiresAtMs":1797000000000.5}"#;
        let s: ConnectorSecret = serde_json::from_str(ts).unwrap();
        assert_eq!(s.expires_at_ms, Some(1_797_000_000_001));
        assert!(s.auth_server.extra.contains_key("scopes_supported"));
        let back = serde_json::to_value(&s).unwrap();
        assert_eq!(back["authServer"]["scopes_supported"], json!(["x"]));
    }

    #[test]
    fn authorize_url_carries_pkce_state_resource_and_scopes() {
        let auth = AuthServerMetadata {
            issuer: "https://a".into(),
            authorization_endpoint: "https://a/authorize?x=1".into(),
            token_endpoint: "https://a/token".into(),
            registration_endpoint: None,
            code_challenge_methods_supported: None,
            extra: Map::new(),
        };
        let u = authorize_url(&AuthorizeRequest {
            auth: &auth,
            client_id: "cid",
            redirect_uri: "http://127.0.0.1:1/oauth/callback",
            challenge: "ch",
            state: "st",
            resource: "https://mcp/x",
            scopes: &["a:read".into(), "b".into()],
        })
        .unwrap();
        let u = Url::parse(&u).unwrap();
        let q: std::collections::HashMap<_, _> = u.query_pairs().into_owned().collect();
        assert_eq!(q["x"], "1");
        assert_eq!(q["code_challenge_method"], "S256");
        assert_eq!(q["resource"], "https://mcp/x");
        assert_eq!(q["scope"], "a:read b");
    }
}
