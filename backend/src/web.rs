//! HTTP server: sessions, Pocket ID sign-in, the guard middleware and the router.

use crate::{api, app::App, db, oidc, ws};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Query, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use rand::{TryRng, rngs::SysRng};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, sync::Arc};
use tower_http::services::{ServeDir, ServeFile};

pub const SESSION_COOKIE: &str = "glimmer_session";
/// Sessions last a year and renew themselves while in use.
const SESSION_SECONDS: i64 = 365 * 86400;

#[derive(Clone)]
pub struct Server {
    pub app: Arc<App>,
    pub origin: Arc<String>,
    pub oidc: Option<Arc<oidc::Oidc>>,
    /// Local development: `/auth/dev` signs in without a provider.
    pub dev_login: bool,
    tailscale_login: Option<Arc<TailscaleLogin>>,
    csp: Arc<String>,
    /// Phones waiting to be linked: the challenge each sent, who approved
    /// it (once someone has) and when it was first seen.
    links: Arc<std::sync::Mutex<std::collections::HashMap<String, PendingLink>>>,
}

/// Optional single-user mode, only for a private Tailscale Serve proxy.
pub struct TailscaleLogin {
    login: String,
    name: String,
    principal: String,
    // Store only a digest; never put the shared proof in logs or responses.
    proxy_token_hash: [u8; 32],
}

impl TailscaleLogin {
    pub fn new(
        login: String,
        name: Option<String>,
        proxy_token: &str,
    ) -> std::result::Result<Self, String> {
        if login.is_empty()
            || !login
                .bytes()
                .all(|b| b.is_ascii_graphic() && !matches!(b, b',' | b'|'))
        {
            return Err("GLIMMER_TAILSCALE_LOGIN must be one exact login name.".into());
        }
        if proxy_token.len() != 64 || !proxy_token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("GLIMMER_TAILSCALE_PROXY_TOKEN must be 64 hex characters.".into());
        }
        Ok(Self {
            proxy_token_hash: Sha256::digest(proxy_token.as_bytes()).into(),
            principal: format!("tailscale|{login}"),
            name: name
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| login.clone()),
            login,
        })
    }

    fn permits(&self, headers: &HeaderMap) -> bool {
        // Serve removes remotely supplied identities. Its trusted local
        // bridge injects the proof, so direct-to-backend headers don't work.
        fn single<'a>(headers: &'a HeaderMap, name: &'static str) -> Option<&'a [u8]> {
            let all = headers.get_all(name);
            let mut values = all.iter();
            let value = values.next()?;
            values.next().is_none().then_some(value.as_bytes())
        }
        if single(headers, "tailscale-user-login") != Some(self.login.as_bytes()) {
            return false;
        }
        let Some(proof) =
            single(headers, "x-glimmer-proxy-token").filter(|value| value.len() == 64)
        else {
            return false;
        };
        // Hash and compare all bytes, without an early exit on the first mismatch.
        Sha256::digest(proof)
            .iter()
            .zip(self.proxy_token_hash.iter())
            .fold(0, |difference, (a, b)| difference | (a ^ b))
            == 0
    }
}

struct PendingLink {
    /// The `sub` of the user who approved the link.
    approved_by: Option<String>,
    since: std::time::Instant,
}

/// How long a phone has to finish linking once it has asked.
const LINK_LASTS: std::time::Duration = std::time::Duration::from_secs(600);
/// Remembers, across signing in, that a phone asked to be linked.
const LINK_COOKIE: &str = "glimmer_link";

#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub String);
pub type Result<T> = std::result::Result<T, ApiError>;

impl ApiError {
    pub fn bad(message: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, message.into())
    }
    pub fn unauthorized() -> Self {
        Self(
            StatusCode::UNAUTHORIZED,
            "Please sign in to continue.".into(),
        )
    }
    pub fn not_found(what: &str) -> Self {
        Self(StatusCode::NOT_FOUND, format!("{what} was not found."))
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        if self.0.is_server_error() {
            tracing::error!("{}", self.1);
        }
        (self.0, Json(json!({ "message": self.1 }))).into_response()
    }
}

impl From<String> for ApiError {
    fn from(value: String) -> Self {
        Self::bad(value)
    }
}

pub fn token() -> String {
    let mut bytes = [0u8; 32];
    SysRng
        .try_fill_bytes(&mut bytes)
        .expect("operating system random number generator failed");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn digest(value: &str) -> String {
    Sha256::digest(value.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.split(';')
                .map(str::trim)
                .find_map(|c| c.strip_prefix(name)?.strip_prefix('='))
        })
}

impl Server {
    fn proxy_identity(&self, headers: &HeaderMap) -> Result<()> {
        if self
            .tailscale_login
            .as_ref()
            .is_some_and(|identity| !identity.permits(headers))
        {
            return Err(ApiError(
                StatusCode::FORBIDDEN,
                "This Glimmer server is private to its configured Tailscale account.".into(),
            ));
        }
        Ok(())
    }

    fn permits_principal(&self, principal: &str) -> bool {
        match &self.tailscale_login {
            Some(identity) => principal == identity.principal,
            None => !principal.starts_with("tailscale|"),
        }
    }

    fn has_login_route(&self) -> bool {
        self.oidc.is_some() || self.tailscale_login.is_some()
    }

    fn secure(&self) -> &'static str {
        if self.origin.starts_with("https://") {
            "; Secure"
        } else {
            ""
        }
    }

    fn session_cookie(&self, raw: &str, max_age: i64) -> HeaderValue {
        format!(
            "{SESSION_COOKIE}={raw}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{}",
            self.secure()
        )
        .parse()
        .expect("valid cookie")
    }

    /// The signed-in user's display name, and a renewed cookie when the session was extended.
    pub fn session(&self, headers: &HeaderMap) -> Result<(String, Option<HeaderValue>)> {
        self.proxy_identity(headers)?;
        // The phone app sends its session as a bearer token; it has no
        // cookie to renew.
        let bearer = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "));
        let raw = bearer
            .or_else(|| cookie(headers, SESSION_COOKIE))
            .filter(|s| s.len() == 64)
            .ok_or_else(ApiError::unauthorized)?;
        let now = db::now();
        let db = self.app.db()?;
        let (name, expires, _): (String, i64, String) = db
            .query_row(
                "SELECT u.name, s.expires, s.sub FROM sessions s JOIN users u ON u.sub=s.sub
                 WHERE s.hash=?1 AND s.expires>?2",
                params![digest(raw), now],
                |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .filter(|(_, _, sub)| self.permits_principal(sub))
            .ok_or_else(ApiError::unauthorized)?;
        // Renew at most daily.
        if expires < now + SESSION_SECONDS - 86400 {
            db.execute(
                "UPDATE sessions SET expires=?1 WHERE hash=?2",
                params![now + SESSION_SECONDS, digest(raw)],
            )
            .map_err(|e| e.to_string())?;
            let renewed = bearer
                .is_none()
                .then(|| self.session_cookie(raw, SESSION_SECONDS));
            return Ok((name, renewed));
        }
        Ok((name, None))
    }

    pub fn user(&self, headers: &HeaderMap) -> Result<String> {
        self.session(headers).map(|(name, _)| name)
    }

    fn create_session(&self, sub: &str, username: &str, name: &str) -> Result<HeaderValue> {
        {
            let db = self.app.db()?;
            db.execute(
                "INSERT INTO users(sub,username,name,created) VALUES(?1,?2,?3,?4)
                 ON CONFLICT(sub) DO UPDATE SET username=excluded.username, name=excluded.name",
                params![sub, username, name, db::now()],
            )
            .map_err(|e| e.to_string())?;
        }
        let raw = self.new_session(sub)?;
        Ok(self.session_cookie(&raw, SESSION_SECONDS))
    }

    /// A new session for a user who exists; returns its secret.
    fn new_session(&self, sub: &str) -> Result<String> {
        if !self.permits_principal(sub) {
            return Err(ApiError::unauthorized());
        }
        let raw = token();
        let now = db::now();
        let db = self.app.db()?;
        db.execute("DELETE FROM sessions WHERE expires<=?1", [now])
            .map_err(|e| e.to_string())?;
        db.execute(
            "INSERT INTO sessions(hash,sub,expires) VALUES(?1,?2,?3)",
            params![digest(&raw), sub, now + SESSION_SECONDS],
        )
        .map_err(|e| e.to_string())?;
        Ok(raw)
    }

    /// The signed-in user's `sub`.
    fn sub(&self, headers: &HeaderMap) -> Result<String> {
        self.proxy_identity(headers)?;
        let raw = cookie(headers, SESSION_COOKIE)
            .filter(|s| s.len() == 64)
            .ok_or_else(ApiError::unauthorized)?;
        let db = self.app.db()?;
        db.query_row(
            "SELECT sub FROM sessions WHERE hash=?1 AND expires>?2",
            params![digest(raw), db::now()],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .filter(|sub| self.permits_principal(sub))
        .ok_or_else(ApiError::unauthorized)
    }
}

/// The page's CSP; `feedback_hub` is the origin of an injected feedback widget, if any.
fn content_security_policy(feedback_hub: Option<&str>) -> String {
    // Hash of the inline WebGL patch the homelab gateway injects with the feedback
    // widget (`EARLY_PATCH` in homelab's `apps/feedback-hub/widget-injection.lua`).
    const EARLY_PATCH: &str = "'sha256-7Arh+CajVFiRR3s4fb+pZF1SzlEm2jLxki4eJ/fC7Ig='";
    let (script, connect) = match feedback_hub {
        Some(hub) => (
            format!("'self' {hub} {EARLY_PATCH}"),
            format!("'self' {hub}"),
        ),
        None => ("'self'".into(), "'self'".into()),
    };
    format!(
        "default-src 'self'; script-src {script}; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src {connect}; manifest-src 'self'; worker-src 'self' blob:; object-src 'none'; base-uri 'self'; frame-ancestors 'none'; form-action 'self'"
    )
}

async fn guard(State(server): State<Server>, request: Request, next: Next) -> Response {
    let is_health = matches!(request.method().as_str(), "GET" | "HEAD")
        && matches!(request.uri().path(), "/api/health" | "/api/ready");
    if !is_health && let Err(e) = server.proxy_identity(request.headers()) {
        return e.into_response();
    }
    let origin = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok());
    let is_ws = request
        .headers()
        .get(header::UPGRADE)
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"));
    let unsafe_method = !["GET", "HEAD", "OPTIONS"].contains(&request.method().as_str());
    if (unsafe_method || is_ws) && origin != Some(server.origin.as_str()) {
        return ApiError(
            StatusCode::FORBIDDEN,
            "Open the app at its configured address before making changes.".into(),
        )
        .into_response();
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("referrer-policy", HeaderValue::from_static("same-origin"));
    headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
    if !headers.contains_key(header::CACHE_CONTROL) {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    if let Ok(csp) = HeaderValue::from_str(&server.csp) {
        headers.insert("content-security-policy", csp);
    }
    response
}

fn redirect(location: &str, cookies: Vec<HeaderValue>) -> Response {
    let mut response = (StatusCode::SEE_OTHER, [(header::LOCATION, location)]).into_response();
    for c in cookies {
        response.headers_mut().append(header::SET_COOKIE, c);
    }
    response
}

fn clear_state_cookie(server: &Server) -> HeaderValue {
    format!(
        "{}=; Path=/auth; HttpOnly; SameSite=Lax; Max-Age=0{}",
        oidc::STATE_COOKIE,
        server.secure()
    )
    .parse()
    .expect("valid cookie")
}

async fn status(State(server): State<Server>, headers: HeaderMap) -> Response {
    let (user, renewed) = match server.session(&headers) {
        Ok((name, renewed)) => (Some(name), renewed),
        Err(_) => (None, None),
    };
    let mut response = Json(json!({
        "user": user,
        // Older web clients only have a flag for the standard login URL.
        "oidc": server.has_login_route(),
        "devLogin": server.dev_login,
        "tailscaleLogin": server.tailscale_login.is_some(),
    }))
    .into_response();
    if let Some(c) = renewed {
        response.headers_mut().insert(header::SET_COOKIE, c);
    }
    response
}

async fn login(State(server): State<Server>, headers: HeaderMap) -> Response {
    if let Some(identity) = &server.tailscale_login {
        if let Err(e) = server.proxy_identity(&headers) {
            return e.into_response();
        }
        return match server.create_session(&identity.principal, &identity.login, &identity.name) {
            Ok(session) => redirect(&after_sign_in(&headers), vec![session]),
            Err(e) => e.into_response(),
        };
    }
    let Some(provider) = server.oidc.clone() else {
        return redirect("/?signin=unavailable", vec![]);
    };
    match tokio::task::spawn_blocking(move || provider.start()).await {
        Ok(Ok((url, state))) => {
            let cookie = format!(
                "{}={state}; Path=/auth; HttpOnly; SameSite=Lax; Max-Age={}{}",
                oidc::STATE_COOKIE,
                oidc::STATE_SECONDS,
                server.secure()
            );
            redirect(&url, cookie.parse().into_iter().collect())
        }
        Ok(Err(e)) => {
            tracing::warn!("sign-in could not start: {e}");
            redirect("/?signin=failed", vec![])
        }
        Err(e) => {
            tracing::warn!("sign-in could not start: {e}");
            redirect("/?signin=failed", vec![])
        }
    }
}

#[derive(Deserialize)]
struct Callback {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

async fn callback(
    State(server): State<Server>,
    headers: HeaderMap,
    Query(q): Query<Callback>,
) -> Response {
    let Some(provider) = server.oidc.clone() else {
        return redirect("/?signin=unavailable", vec![]);
    };
    let refused = |code: &str, detail: &dyn std::fmt::Display| {
        tracing::warn!("sign-in refused: {detail}");
        redirect(
            &format!("/?signin={code}"),
            vec![clear_state_cookie(&server)],
        )
    };
    if let Some(e) = q.error {
        return refused("failed", &e);
    }
    let (Some(code), Some(state)) = (q.code, q.state) else {
        return refused("failed", &"missing code or state");
    };
    let login = match provider.take_login(&state, cookie(&headers, oidc::STATE_COOKIE)) {
        Ok(l) => l,
        Err(e) => return refused(e.code(), &e),
    };
    let identity = {
        let provider = provider.clone();
        tokio::task::spawn_blocking(move || provider.finish(&login, &code)).await
    };
    match identity {
        Ok(Ok(identity)) => {
            let username = identity
                .username
                .clone()
                .unwrap_or_else(|| identity.sub.clone());
            let name = identity.name.clone().unwrap_or_else(|| username.clone());
            match server.create_session(
                &format!("{}|{}", identity.issuer, identity.sub),
                &username,
                &name,
            ) {
                Ok(session) => redirect(
                    &after_sign_in(&headers),
                    vec![clear_state_cookie(&server), session],
                ),
                Err(e) => refused("failed", &e.1),
            }
        }
        Ok(Err(e)) => refused(e.code(), &e),
        Err(e) => refused("failed", &e),
    }
}

async fn dev_login(State(server): State<Server>, headers: HeaderMap) -> Response {
    if !server.dev_login {
        return ApiError::not_found("This page").into_response();
    }
    match server.create_session("dev|sam", "sam", "Sam") {
        Ok(c) => redirect(&after_sign_in(&headers), vec![c]),
        Err(e) => e.into_response(),
    }
}

// ---- Linking the phone app ------------------------------------------------
//
// The app makes up a secret, opens `/auth/app?challenge=<its SHA-256>` in a
// sign-in sheet, and the signed-in user approves the link there. The app
// then trades the secret itself for a session of its own. The session's
// token never appears in an address, so nothing that watches addresses (or
// claims the app's address scheme) can pick it up, and approving takes a
// click on a page of ours, so another site can't approve a link unseen.

fn is_challenge(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Where to go once signed in: back to linking a phone, if that is what
/// brought the user to sign in.
fn after_sign_in(headers: &HeaderMap) -> String {
    match cookie(headers, LINK_COOKIE).filter(|c| is_challenge(c)) {
        Some(challenge) => format!("/auth/app?challenge={challenge}"),
        None => "/".into(),
    }
}

fn link_page(title: &str, body: &str) -> Response {
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{title}</title><style>body{{font:16px system-ui,sans-serif;background:#0b0c12;\
         color:#e8e8f0;margin:0;display:grid;place-items:center;min-height:100vh}}\
         main{{max-width:22rem;padding:2rem;text-align:center}}p{{color:#a0a3b5}}\
         button,a.b{{display:block;width:100%;box-sizing:border-box;margin-top:1.5rem;padding:.8rem;\
         border:0;border-radius:.8rem;background:#ffb547;color:#14151c;font:inherit;font-weight:600;\
         text-decoration:none}}</style></head><body><main><h1>{title}</h1>{body}</main></body></html>"
    );
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response()
}

#[derive(Deserialize)]
struct LinkQuery {
    challenge: String,
}

/// The page a phone opens to be linked: asks whoever is signed in (after
/// signing them in, if need be) whether to link it.
async fn link_start(
    State(server): State<Server>,
    headers: HeaderMap,
    Query(q): Query<LinkQuery>,
) -> Response {
    if !is_challenge(&q.challenge) {
        return ApiError::bad("That isn't a link request from the app.").into_response();
    }
    let Ok(name) = server.user(&headers) else {
        // Sign in first, and come back here afterwards.
        let cookie = format!(
            "{LINK_COOKIE}={}; Path=/auth; HttpOnly; SameSite=Lax; Max-Age=600{}",
            q.challenge,
            server.secure()
        );
        let to = if server.has_login_route() {
            "/auth/login"
        } else if server.dev_login {
            "/auth/dev"
        } else {
            return link_page("Can't sign in", "<p>No sign-in method is configured.</p>");
        };
        return redirect(to, cookie.parse().into_iter().collect());
    };
    if let Ok(mut links) = server.links.lock() {
        links.retain(|_, l| l.since.elapsed() < LINK_LASTS);
        links.entry(q.challenge.clone()).or_insert(PendingLink {
            approved_by: None,
            since: std::time::Instant::now(),
        });
    }
    let name = name.replace('&', "&amp;").replace('<', "&lt;");
    let mut page = link_page(
        "Link this iPhone?",
        &format!(
            "<p>The Glimmer app on this phone will be signed in as {name}.</p>\
             <form method=\"post\" action=\"/auth/app\">\
             <input type=\"hidden\" name=\"challenge\" value=\"{}\">\
             <button>Link</button></form>",
            q.challenge
        ),
    );
    let clear = format!(
        "{LINK_COOKIE}=; Path=/auth; HttpOnly; SameSite=Lax; Max-Age=0{}",
        server.secure()
    );
    if let Ok(c) = clear.parse() {
        page.headers_mut().append(header::SET_COOKIE, c);
    }
    page
}

/// The user said yes: the phone may now collect its session.
async fn link_approve(
    State(server): State<Server>,
    headers: HeaderMap,
    axum::extract::Form(q): axum::extract::Form<LinkQuery>,
) -> Response {
    let sub = match server.sub(&headers) {
        Ok(s) => s,
        Err(e) => return e.into_response(),
    };
    let known = server
        .links
        .lock()
        .is_ok_and(|mut links| match links.get_mut(&q.challenge) {
            Some(l) if l.since.elapsed() < LINK_LASTS => {
                l.approved_by = Some(sub);
                true
            }
            _ => false,
        });
    if !known {
        return link_page("That took too long", "<p>Start again from the app.</p>");
    }
    // The app's sign-in sheet closes when it sees this address.
    link_page(
        "Linked",
        "<p>You can go back to the app.</p>\
         <meta http-equiv=\"refresh\" content=\"0;url=glimmer://linked\">\
         <a class=\"b\" href=\"glimmer://linked\">Back to the app</a>",
    )
}

#[derive(Deserialize)]
struct LinkClaim {
    /// The secret whose SHA-256 was the challenge.
    secret: String,
}

/// The phone collects the session for a link that was approved. Once only.
async fn link_claim(
    State(server): State<Server>,
    Json(body): Json<LinkClaim>,
) -> Result<Json<Value>> {
    let challenge = digest(&body.secret);
    let sub = {
        let mut links = server.links.lock().map_err(|e| e.to_string())?;
        match links.get(&challenge) {
            Some(l) if l.since.elapsed() < LINK_LASTS && l.approved_by.is_some() => {
                links.remove(&challenge).and_then(|l| l.approved_by)
            }
            _ => None,
        }
    }
    .ok_or_else(|| ApiError::bad("That link wasn't approved. Start again from the app."))?;
    let token = server.new_session(&sub)?;
    let name: String = server
        .app
        .db()?
        .query_row("SELECT name FROM users WHERE sub=?1", [&sub], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    Ok(Json(json!({ "token": token, "user": name })))
}

async fn logout(State(server): State<Server>, headers: HeaderMap) -> Result<Response> {
    // The browser's session, or the phone app's when it unlinks itself.
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    if let Some(raw) = bearer.or_else(|| cookie(&headers, SESSION_COOKIE)) {
        if server.tailscale_login.is_some() {
            server.session(&headers)?;
        }
        server
            .app
            .db()?
            .execute("DELETE FROM sessions WHERE hash=?1", [digest(raw)])
            .map_err(|e| e.to_string())?;
    }
    let mut response = Json(json!({})).into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, server.session_cookie("", 0));
    Ok(response)
}

async fn ready(State(server): State<Server>) -> Result<Json<Value>> {
    let result = server.app.db().and_then(|db| {
        db.query_row("SELECT 1", [], |r| r.get::<_, i64>(0))
            .map_err(|e| e.to_string())
    });
    result.map_err(|e| {
        let message = if server.tailscale_login.is_some() {
            tracing::warn!("Database readiness check failed: {e}");
            "Not ready.".into()
        } else {
            e
        };
        ApiError(StatusCode::SERVICE_UNAVAILABLE, message)
    })?;
    Ok(Json(json!({ "status": "ok" })))
}

pub fn router(server: Server, static_dir: PathBuf) -> Router {
    let index = static_dir.join("index.html");
    Router::new()
        .route(
            "/api/health",
            get(|| async { Json(json!({ "status": "ok" })) }),
        )
        .route("/api/ready", get(ready))
        .route("/api/auth/status", get(status))
        .route("/api/auth/logout", post(logout))
        .route("/auth/login", get(login))
        .route("/auth/callback", get(callback))
        .route("/auth/dev", get(dev_login))
        .route("/auth/app", get(link_start).post(link_approve))
        .route("/api/auth/app-token", post(link_claim))
        .route("/api/live", get(ws::live))
        .route("/api/preview", get(ws::preview))
        .route("/api/gallery", get(ws::gallery))
        .merge(api::routes())
        .fallback_service(ServeDir::new(&static_dir).fallback(ServeFile::new(index)))
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(server.clone(), guard))
        .with_state(server)
}

pub fn server(
    app: Arc<App>,
    origin: String,
    oidc: Option<Arc<oidc::Oidc>>,
    dev_login: bool,
    tailscale_login: Option<TailscaleLogin>,
    feedback_hub: Option<&str>,
) -> Server {
    Server {
        app,
        origin: Arc::new(origin),
        oidc,
        dev_login,
        tailscale_login: tailscale_login.map(Arc::new),
        csp: Arc::new(content_security_policy(feedback_hub)),
        links: Arc::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{Body, to_bytes},
        http,
    };
    use tower::ServiceExt;

    const LOGIN: &str = "owner@example.com";
    const NAME: &str = "Example Owner";
    const PROOF: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const ORIGIN: &str = "https://glimmer.example.com";

    fn app(root: &std::path::Path) -> Arc<App> {
        let path = root.join("test.db");
        App::new(db::open(&path).unwrap(), db::open(&path).unwrap(), None)
    }

    fn owner_router(root: &std::path::Path) -> (Server, Router) {
        let app = app(root);
        let server = server(
            app,
            ORIGIN.into(),
            None,
            false,
            Some(TailscaleLogin::new(LOGIN.into(), Some(NAME.into()), PROOF).unwrap()),
            None,
        );
        let router = router(server.clone(), root.to_owned());
        (server, router)
    }

    fn req(method: &str, path: &str) -> http::request::Builder {
        http::Request::builder()
            .method(method)
            .uri(path)
            .header(header::ORIGIN, ORIGIN)
    }

    fn owner(req: http::request::Builder) -> http::request::Builder {
        req.header("tailscale-user-login", LOGIN)
            .header("x-glimmer-proxy-token", PROOF)
    }

    async fn send(router: &Router, req: http::request::Builder, body: impl Into<Body>) -> Response {
        router
            .clone()
            .oneshot(req.body(body.into()).unwrap())
            .await
            .unwrap()
    }

    fn response_cookie(response: &Response) -> String {
        response.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned()
    }

    async fn json_body(response: Response) -> Value {
        let bytes = to_bytes(response.into_body(), 1_000_000).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[test]
    fn tail_identity_requires_an_unambiguous_exact_login_and_proof() {
        assert!(TailscaleLogin::new(LOGIN.into(), None, PROOF).is_ok());
        assert!(TailscaleLogin::new(LOGIN.into(), None, "short").is_err());
        assert!(
            TailscaleLogin::new("first@example.com,second@example.com".into(), None, PROOF)
                .is_err()
        );
        let identity = TailscaleLogin::new(LOGIN.into(), None, PROOF).unwrap();
        let good = owner(req("GET", "/")).body(Body::empty()).unwrap();
        assert!(identity.permits(good.headers()));
        let mut duplicate = good.headers().clone();
        duplicate.append("tailscale-user-login", HeaderValue::from_static(LOGIN));
        assert!(!identity.permits(&duplicate));
        let mut duplicate = good.headers().clone();
        duplicate.append("x-glimmer-proxy-token", HeaderValue::from_static(PROOF));
        assert!(!identity.permits(&duplicate));
    }

    #[tokio::test]
    async fn protected_routes_fail_closed_and_health_remains_minimal() {
        let root = tempfile::tempdir().unwrap();
        let (_, router) = owner_router(root.path());
        for path in [
            "/",
            "/unknown",
            "/api/state",
            "/api/devices/test/playback",
            "/api/auth/status",
            "/api/live",
            "/auth/dev",
            "/auth/login",
            "/auth/app?challenge=example",
        ] {
            assert_eq!(
                send(&router, req("GET", path), "").await.status(),
                StatusCode::FORBIDDEN,
                "{path}"
            );
            assert_eq!(
                send(
                    &router,
                    req("GET", path).header("tailscale-user-login", LOGIN),
                    ""
                )
                .await
                .status(),
                StatusCode::FORBIDDEN,
                "{path}"
            );
            assert_eq!(
                send(
                    &router,
                    req("GET", path)
                        .header("tailscale-user-login", LOGIN)
                        .header("x-glimmer-proxy-token", "bad"),
                    ""
                )
                .await
                .status(),
                StatusCode::FORBIDDEN,
                "{path}"
            );
            assert_eq!(
                send(
                    &router,
                    req("GET", path)
                        .header("tailscale-user-login", "other@example.com")
                        .header("x-glimmer-proxy-token", PROOF),
                    ""
                )
                .await
                .status(),
                StatusCode::FORBIDDEN,
                "{path}"
            );
        }
        for path in ["/api/health", "/api/ready"] {
            let response = send(&router, req("GET", path), "").await;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(json_body(response).await, json!({"status": "ok"}));
            assert_eq!(
                send(&router, req("POST", path), "").await.status(),
                StatusCode::FORBIDDEN
            );
        }
        assert_eq!(
            send(&router, owner(req("GET", "/auth/dev")), "")
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn tail_owner_can_link_a_phone_but_old_demo_sessions_cannot_read_or_approve() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        let dev_server = server(app.clone(), ORIGIN.into(), None, true, None, None);
        let old_cookie = dev_server.create_session("dev|sam", "sam", "Sam").unwrap();
        let old_cookie = old_cookie.to_str().unwrap().split(';').next().unwrap();
        let old_token = old_cookie.split_once('=').unwrap().1;
        let old_status = send(
            &router(dev_server, root.path().to_owned()),
            req("GET", "/api/auth/status").header(header::COOKIE, old_cookie),
            "",
        )
        .await;
        assert_eq!(json_body(old_status).await["user"], "Sam");

        let identity = TailscaleLogin::new(LOGIN.into(), Some(NAME.into()), PROOF).unwrap();
        let router = router(
            server(app, ORIGIN.into(), None, false, Some(identity), None),
            root.path().to_owned(),
        );
        let old_response = send(
            &router,
            owner(req("GET", "/api/state"))
                .header(header::AUTHORIZATION, format!("Bearer {old_token}")),
            "",
        )
        .await;
        assert_eq!(old_response.status(), StatusCode::UNAUTHORIZED);

        let secret = "new-phone-secret";
        let challenge = digest(secret);
        let path = format!("/auth/app?challenge={challenge}");
        let begin = send(
            &router,
            owner(req("GET", &path)).header(header::COOKIE, old_cookie),
            "",
        )
        .await;
        assert_eq!(begin.status(), StatusCode::SEE_OTHER);
        assert_eq!(begin.headers()[header::LOCATION], "/auth/login");
        let link_cookie = response_cookie(&begin);
        let login = send(
            &router,
            owner(req("GET", "/auth/login")).header(header::COOKIE, link_cookie),
            "",
        )
        .await;
        assert_eq!(login.status(), StatusCode::SEE_OTHER);
        assert_eq!(login.headers()[header::LOCATION].to_str().unwrap(), path);
        assert!(
            login.headers()[header::SET_COOKIE]
                .to_str()
                .unwrap()
                .contains("; Secure")
        );
        let cookie = response_cookie(&login);
        let form = send(
            &router,
            owner(req("GET", &path)).header(header::COOKIE, &cookie),
            "",
        )
        .await;
        assert_eq!(form.status(), StatusCode::OK);

        let approval_body = format!("challenge={challenge}");
        let rejected = send(
            &router,
            owner(req("POST", "/auth/app"))
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .header(header::COOKIE, old_cookie),
            approval_body.clone(),
        )
        .await;
        assert_eq!(rejected.status(), StatusCode::UNAUTHORIZED);
        let approved = send(
            &router,
            owner(req("POST", "/auth/app"))
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .header(header::COOKIE, cookie),
            approval_body,
        )
        .await;
        assert_eq!(approved.status(), StatusCode::OK);
        let claimed = send(
            &router,
            owner(req("POST", "/api/auth/app-token"))
                .header(header::CONTENT_TYPE, "application/json"),
            json!({"secret": secret}).to_string(),
        )
        .await;
        assert_eq!(claimed.status(), StatusCode::OK);
        let payload = json_body(claimed).await;
        assert_eq!(payload["user"], NAME);
        let token = payload["token"].as_str().unwrap();
        let verified = send(
            &router,
            owner(req("GET", "/api/auth/status"))
                .header(header::AUTHORIZATION, format!("Bearer {token}")),
            "",
        )
        .await;
        assert_eq!(json_body(verified).await["user"], NAME);
        let no_proxy = send(
            &router,
            req("GET", "/api/auth/status").header(header::AUTHORIZATION, format!("Bearer {token}")),
            "",
        )
        .await;
        assert_eq!(no_proxy.status(), StatusCode::FORBIDDEN);
    }
}
