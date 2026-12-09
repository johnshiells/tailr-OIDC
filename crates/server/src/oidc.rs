//! OpenID Connect authorization code + PKCE.
//!
//! Public routes: `/auth/login`, `/auth/callback`, `/auth/logout`, `/api/auth/status`.
//! Browser sessions are HMAC-signed HttpOnly cookies (identity claims only — no
//! `id_token` stored). ID tokens are validated against the issuer JWKS before a
//! session is created. Optional Bearer `token` still works alongside OIDC for
//! MCP/machine clients.

use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::{Json, Router};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use dashmap::DashMap;
use hmac::{Hmac, Mac};
use jsonwebtoken::{decode, decode_header, Algorithm, DecodingKey, Validation};
use jsonwebtoken::jwk::JwkSet;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tailr_core::config::OidcConfig;
use tokio::sync::RwLock;

type HmacSha256 = Hmac<Sha256>;

pub const SESSION_COOKIE: &str = "tailr_oidc_session";

const JWKS_CACHE_TTL: Duration = Duration::from_secs(3600);

#[derive(Clone)]
pub struct OidcState {
    pub config: OidcConfig,
    /// From top-level config `collector_mode` (exposed on /api/auth/status).
    pub collector_mode: bool,
    /// state → pending PKCE (code_verifier) with creation time.
    pending: Arc<DashMap<String, PendingAuth>>,
    http: reqwest::Client,
    jwks_cache: Arc<RwLock<Option<CachedJwks>>>,
}

struct CachedJwks {
    set: JwkSet,
    fetched: Instant,
}

struct PendingAuth {
    code_verifier: String,
    created: Instant,
}

/// Cookie payload: identity only. Do not embed the OIDC `id_token` JWT.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionUser {
    pub sub: String,
    pub username: String,
    pub name: String,
    pub email: String,
    pub groups: Vec<String>,
    pub exp: u64,
}

#[derive(Debug, Deserialize)]
struct IdTokenClaims {
    sub: String,
    #[serde(default)]
    preferred_username: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    groups: IdTokenGroups,
}

#[derive(Debug, Default, Deserialize)]
#[serde(untagged)]
enum IdTokenGroups {
    #[default]
    None,
    List(Vec<String>),
    One(String),
}

impl IdTokenGroups {
    fn into_vec(self) -> Vec<String> {
        match self {
            IdTokenGroups::None => Vec::new(),
            IdTokenGroups::List(v) => v,
            IdTokenGroups::One(s) => vec![s],
        }
    }
}

#[derive(Deserialize)]
struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Serialize)]
struct AuthStatus {
    oidc: bool,
    authenticated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    user: Option<StatusUser>,
    login_url: String,
    logout_url: String,
    /// Multi-host syslog collector UI (Host/IP jump).
    collector_mode: bool,
}

#[derive(Serialize)]
struct StatusUser {
    username: String,
    name: String,
    email: String,
    groups: Vec<String>,
}

impl OidcState {
    pub fn new(config: OidcConfig, collector_mode: bool) -> Self {
        Self {
            config,
            collector_mode,
            pending: Arc::new(DashMap::new()),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(20))
                .build()
                .expect("reqwest client"),
            jwks_cache: Arc::new(RwLock::new(None)),
        }
    }

    fn authorize_url(&self) -> String {
        format!(
            "{}/authorize.php",
            self.config.issuer.trim_end_matches('/')
        )
    }

    fn token_url(&self) -> String {
        format!("{}/token.php", self.config.issuer.trim_end_matches('/'))
    }

    fn userinfo_url(&self) -> String {
        format!(
            "{}/userinfo.php",
            self.config.issuer.trim_end_matches('/')
        )
    }

    fn jwks_url(&self) -> String {
        format!("{}/jwks.php", self.config.issuer.trim_end_matches('/'))
    }

    fn end_session_url(&self) -> String {
        format!(
            "{}/end_session.php",
            self.config.issuer.trim_end_matches('/')
        )
    }

    fn purge_stale_pending(&self) {
        let cutoff = Instant::now() - Duration::from_secs(600);
        self.pending.retain(|_, v| v.created > cutoff);
    }

    async fn jwks(&self, force_refresh: bool) -> Result<JwkSet, String> {
        if !force_refresh {
            let guard = self.jwks_cache.read().await;
            if let Some(cached) = guard.as_ref() {
                if cached.fetched.elapsed() < JWKS_CACHE_TTL {
                    return Ok(cached.set.clone());
                }
            }
        }

        let resp = self
            .http
            .get(self.jwks_url())
            .send()
            .await
            .map_err(|e| format!("JWKS fetch failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("JWKS HTTP {}", resp.status()));
        }
        let set: JwkSet = resp
            .json()
            .await
            .map_err(|e| format!("JWKS JSON parse failed: {e}"))?;

        let mut guard = self.jwks_cache.write().await;
        *guard = Some(CachedJwks {
            set: set.clone(),
            fetched: Instant::now(),
        });
        Ok(set)
    }

    /// Validate ID token signature (JWKS) and standard claims (iss/aud/exp).
    async fn validate_id_token(&self, id_token: &str) -> Result<IdTokenClaims, String> {
        let header = decode_header(id_token).map_err(|e| format!("ID token header: {e}"))?;
        let alg = header.alg;
        if alg != Algorithm::RS256 {
            return Err(format!("unsupported ID token alg: {alg:?}"));
        }

        let mut try_refresh = false;
        for _ in 0..2 {
            let jwks = self.jwks(try_refresh).await?;
            let key = match header.kid.as_deref() {
                Some(kid) => jwks
                    .find(kid)
                    .ok_or_else(|| format!("JWKS missing kid={kid}")),
                None => jwks
                    .keys
                    .first()
                    .ok_or_else(|| "JWKS empty".to_string()),
            };

            let jwk = match key {
                Ok(j) => j,
                Err(e) if !try_refresh => {
                    tracing::warn!(error = %e, "JWKS miss — refreshing");
                    try_refresh = true;
                    continue;
                }
                Err(e) => return Err(e),
            };

            let decoding_key =
                DecodingKey::from_jwk(jwk).map_err(|e| format!("JWKS key: {e}"))?;

            let mut validation = Validation::new(Algorithm::RS256);
            validation.set_audience(&[self.config.client_id.clone()]);
            validation.set_issuer(&[self.config.issuer.trim_end_matches('/').to_string()]);
            validation.validate_exp = true;

            return decode::<IdTokenClaims>(id_token, &decoding_key, &validation)
                .map(|data| data.claims)
                .map_err(|e| format!("ID token invalid: {e}"));
        }
        Err("ID token validation failed".into())
    }
}

pub fn routes(oidc: Arc<OidcState>) -> Router {
    Router::new()
        .route("/auth/login", get(login))
        .route("/auth/callback", get(callback))
        .route("/auth/logout", get(logout))
        .route("/api/auth/status", get(status))
        .with_state(oidc)
}

/// Routes used when OIDC is disabled — status still answers so the UI can probe.
pub fn status_only_routes(collector_mode: bool) -> Router {
    Router::new().route(
        "/api/auth/status",
        get(move || async move {
            Json(AuthStatus {
                oidc: false,
                authenticated: true,
                user: None,
                login_url: "/auth/login".into(),
                logout_url: "/auth/logout".into(),
                collector_mode,
            })
        }),
    )
}

async fn status(
    State(oidc): State<Arc<OidcState>>,
    headers: HeaderMap,
) -> Json<AuthStatus> {
    let user = session_from_headers(&headers, &oidc.config);
    Json(AuthStatus {
        oidc: true,
        authenticated: user.is_some(),
        user: user.map(|u| StatusUser {
            username: u.username,
            name: u.name,
            email: u.email,
            groups: u.groups,
        }),
        login_url: "/auth/login".into(),
        logout_url: "/auth/logout".into(),
        collector_mode: oidc.collector_mode,
    })
}

async fn login(State(oidc): State<Arc<OidcState>>) -> Response {
    oidc.purge_stale_pending();

    let state = random_urlsafe(32);
    let code_verifier = random_urlsafe(64);
    let challenge = pkce_challenge(&code_verifier);

    oidc.pending.insert(
        state.clone(),
        PendingAuth {
            code_verifier,
            created: Instant::now(),
        },
    );

    let mut q = HashMap::new();
    q.insert("response_type", "code");
    q.insert("client_id", oidc.config.client_id.as_str());
    q.insert("redirect_uri", oidc.config.redirect_uri.as_str());
    q.insert("scope", oidc.config.scopes.as_str());
    q.insert("state", state.as_str());
    q.insert("code_challenge", challenge.as_str());
    q.insert("code_challenge_method", "S256");

    let url = match reqwest::Url::parse_with_params(&oidc.authorize_url(), &q) {
        Ok(u) => u,
        Err(e) => {
            tracing::error!(error = %e, "failed to build authorize URL");
            return (StatusCode::INTERNAL_SERVER_ERROR, "OIDC misconfigured").into_response();
        }
    };

    Redirect::temporary(url.as_str()).into_response()
}

async fn callback(
    State(oidc): State<Arc<OidcState>>,
    Query(q): Query<CallbackQuery>,
) -> Response {
    if let Some(err) = q.error {
        let desc = q.error_description.unwrap_or_default();
        tracing::warn!(error = %err, desc = %desc, "OIDC authorize error");
        return (
            StatusCode::BAD_REQUEST,
            format!("Sign-in failed: {err} {desc}"),
        )
            .into_response();
    }

    let (code, state) = match (q.code, q.state) {
        (Some(c), Some(s)) => (c, s),
        _ => {
            return (StatusCode::BAD_REQUEST, "Missing code or state").into_response();
        }
    };

    let pending = match oidc.pending.remove(&state) {
        Some((_, p)) => p,
        None => {
            return (
                StatusCode::BAD_REQUEST,
                "Invalid or expired login state — try again",
            )
                .into_response();
        }
    };

    let mut form = vec![
        ("grant_type", "authorization_code".to_string()),
        ("code", code),
        ("redirect_uri", oidc.config.redirect_uri.clone()),
        ("client_id", oidc.config.client_id.clone()),
        ("code_verifier", pending.code_verifier),
    ];
    if !oidc.config.client_secret.is_empty() {
        form.push(("client_secret", oidc.config.client_secret.clone()));
    }

    let token_resp = match oidc
        .http
        .post(oidc.token_url())
        .form(&form)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(error = %e, "OIDC token request failed");
            return (StatusCode::BAD_GATEWAY, "Token exchange failed").into_response();
        }
    };

    if !token_resp.status().is_success() {
        let status = token_resp.status();
        let body = token_resp.text().await.unwrap_or_default();
        tracing::error!(%status, body = %body, "OIDC token endpoint error");
        return (
            StatusCode::BAD_GATEWAY,
            format!("Token exchange rejected ({status})"),
        )
            .into_response();
    }

    let token_json: serde_json::Value = match token_resp.json().await {
        Ok(v) => v,
        Err(e) => {
            tracing::error!(error = %e, "OIDC token JSON parse failed");
            return (StatusCode::BAD_GATEWAY, "Bad token response").into_response();
        }
    };

    let access_token = token_json
        .get("access_token")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let id_token = token_json
        .get("id_token")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    if access_token.is_empty() {
        return (StatusCode::BAD_GATEWAY, "No access_token in response").into_response();
    }
    if id_token.is_empty() {
        return (StatusCode::BAD_GATEWAY, "No id_token in response").into_response();
    }

    let id_claims = match oidc.validate_id_token(&id_token).await {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(error = %e, "OIDC ID token JWKS validation failed");
            return (StatusCode::BAD_GATEWAY, "ID token validation failed").into_response();
        }
    };
    // Drop id_token — never place it in the session cookie.

    let info_resp = match oidc
        .http
        .get(oidc.userinfo_url())
        .bearer_auth(&access_token)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(error = %e, "OIDC userinfo request failed");
            return (StatusCode::BAD_GATEWAY, "Userinfo failed").into_response();
        }
    };

    if !info_resp.status().is_success() {
        let status = info_resp.status();
        tracing::error!(%status, "OIDC userinfo rejected");
        return (StatusCode::BAD_GATEWAY, "Userinfo rejected").into_response();
    }

    let info: serde_json::Value = match info_resp.json().await {
        Ok(v) => v,
        Err(e) => {
            tracing::error!(error = %e, "OIDC userinfo JSON parse failed");
            return (StatusCode::BAD_GATEWAY, "Bad userinfo").into_response();
        }
    };

    // Prefer JWKS-validated ID token for core identity; enrich groups/profile from userinfo.
    let sub = if !id_claims.sub.is_empty() {
        id_claims.sub.clone()
    } else {
        info.get("sub")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let username = if !id_claims.preferred_username.is_empty() {
        id_claims.preferred_username.clone()
    } else {
        info.get("preferred_username")
            .and_then(|v| v.as_str())
            .or_else(|| info.get("name").and_then(|v| v.as_str()))
            .unwrap_or(sub.as_str())
            .to_string()
    };
    let name = if !id_claims.name.is_empty() {
        id_claims.name.clone()
    } else {
        info.get("name")
            .and_then(|v| v.as_str())
            .unwrap_or(username.as_str())
            .to_string()
    };
    let email = if !id_claims.email.is_empty() {
        id_claims.email.clone()
    } else {
        info.get("email")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let mut groups = id_claims.groups.into_vec();
    if groups.is_empty() {
        groups = match info.get("groups") {
            Some(serde_json::Value::Array(arr)) => arr
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect(),
            Some(serde_json::Value::String(s)) => vec![s.clone()],
            _ => Vec::new(),
        };
    }

    if sub.is_empty() && username.is_empty() {
        return (StatusCode::BAD_GATEWAY, "Userinfo missing identity").into_response();
    }

    let now = now_epoch();
    let session = SessionUser {
        sub: if sub.is_empty() {
            username.clone()
        } else {
            sub
        },
        username: username.clone(),
        name,
        email,
        groups,
        exp: now + 8 * 3600,
    };

    let cookie_val = match sign_session(&session, &oidc.config.session_secret) {
        Ok(v) => v,
        Err(e) => {
            tracing::error!(error = %e, "failed to sign session");
            return (StatusCode::INTERNAL_SERVER_ERROR, "Session error").into_response();
        }
    };

    let set_cookie = build_set_cookie(
        SESSION_COOKIE,
        &cookie_val,
        oidc.config.cookie_secure,
        session.exp.saturating_sub(now),
    );

    tracing::info!(user = %username, "OIDC sign-in ok");

    (
        [(header::SET_COOKIE, set_cookie)],
        Redirect::temporary("/"),
    )
        .into_response()
}

async fn logout(
    State(oidc): State<Arc<OidcState>>,
    _headers: HeaderMap,
) -> Response {
    let clear = clear_cookie(SESSION_COOKIE, oidc.config.cookie_secure);

    let post = if oidc.config.post_logout_redirect_uri.is_empty() {
        // Derive app origin from redirect_uri (strip /auth/callback).
        oidc.config
            .redirect_uri
            .trim_end_matches('/')
            .trim_end_matches("/auth/callback")
            .to_string()
            + "/"
    } else {
        oidc.config.post_logout_redirect_uri.clone()
    };

    // Fibernetics Auth end_session only clears the tool SSO session on POST
    // (or GET with id_token_hint). We do not store id_token in the cookie, so
    // auto-POST client_id + post_logout_redirect_uri instead of a bare GET.
    let action = html_escape_attr(&oidc.end_session_url());
    let client_id = html_escape_attr(&oidc.config.client_id);
    let back = html_escape_attr(&post);
    let body = format!(
        r#"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><title>Signing out</title></head>
<body>
<p>Signing out&hellip;</p>
<form id="oidc-logout" method="post" action="{action}">
<input type="hidden" name="client_id" value="{client_id}">
<input type="hidden" name="post_logout_redirect_uri" value="{back}">
<noscript><button type="submit">Sign out</button></noscript>
</form>
<script>document.getElementById("oidc-logout").submit();</script>
</body></html>"#
    );

    ([(header::SET_COOKIE, clear)], Html(body)).into_response()
}

fn html_escape_attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn session_from_headers(headers: &HeaderMap, cfg: &OidcConfig) -> Option<SessionUser> {
    let cookie_header = headers.get(header::COOKIE)?.to_str().ok()?;
    let raw = cookie_header
        .split(';')
        .map(|p| p.trim())
        .find_map(|p| p.strip_prefix(&format!("{SESSION_COOKIE}=")))?;
    let user = verify_session(raw, &cfg.session_secret).ok()?;
    if user.exp < now_epoch() {
        return None;
    }
    Some(user)
}

fn sign_session(user: &SessionUser, secret: &str) -> Result<String, String> {
    let payload = serde_json::to_vec(user).map_err(|e| e.to_string())?;
    let payload_b64 = URL_SAFE_NO_PAD.encode(&payload);
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).map_err(|e| e.to_string())?;
    mac.update(payload_b64.as_bytes());
    let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    Ok(format!("{payload_b64}.{sig}"))
}

fn verify_session(token: &str, secret: &str) -> Result<SessionUser, String> {
    let (payload_b64, sig_b64) = token
        .split_once('.')
        .ok_or_else(|| "bad session format".to_string())?;
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).map_err(|e| e.to_string())?;
    mac.update(payload_b64.as_bytes());
    let got = URL_SAFE_NO_PAD
        .decode(sig_b64)
        .map_err(|e| e.to_string())?;
    // Constant-time compare (hmac::Mac::verify_slice uses subtle::ConstantTimeEq).
    mac.verify_slice(&got)
        .map_err(|_| "bad session signature".to_string())?;
    let payload = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .map_err(|e| e.to_string())?;
    serde_json::from_slice(&payload).map_err(|e| e.to_string())
}

fn pkce_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

fn random_urlsafe(nbytes: usize) -> String {
    let mut buf = vec![0u8; nbytes];
    rand::thread_rng().fill_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn build_set_cookie(name: &str, value: &str, secure: bool, max_age: u64) -> String {
    let mut c = format!(
        "{name}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}"
    );
    if secure {
        c.push_str("; Secure");
    }
    c
}

fn clear_cookie(name: &str, secure: bool) -> String {
    let mut c = format!("{name}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0");
    if secure {
        c.push_str("; Secure");
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_roundtrip_constant_time_verify() {
        let user = SessionUser {
            sub: "abc".into(),
            username: "jdoe".into(),
            name: "Jane".into(),
            email: "j@example.com".into(),
            groups: vec!["ops".into()],
            exp: now_epoch() + 3600,
        };
        let tok = sign_session(&user, "test-secret-at-least-16").unwrap();
        let got = verify_session(&tok, "test-secret-at-least-16").unwrap();
        assert_eq!(got.username, "jdoe");
        assert!(verify_session(&tok, "wrong-secret-xxxxxx").is_err());
    }

    #[test]
    fn session_cookie_json_has_no_id_token_field() {
        let user = SessionUser {
            sub: "s".into(),
            username: "u".into(),
            name: "n".into(),
            email: "".into(),
            groups: vec![],
            exp: 1,
        };
        let json = serde_json::to_string(&user).unwrap();
        assert!(!json.contains("id_token"));
    }
}
