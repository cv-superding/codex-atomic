//! HTTP surface: the OpenAI/Anthropic compatible gateway, the embedded console
//! UI and its control API, plus the `~/.codex` one-click wiring.

use crate::auth;
use crate::config;
use crate::engine::{self, EngineCtx, Event};
use crate::rpc;
use crate::session::{SessionManager, SharedSessions};
use crate::sse;
use crate::state::StateStore;
use crate::translate::{self, Defaults, Parsed};
use crate::util;
use axum::body::{to_bytes, Body};
use axum::http::{header, HeaderValue, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const UI_HTML: &str = include_str!("../ui/index.html");
/// Request bodies carry the whole thread history, including base64 images and
/// tool outputs. A small cap here makes Codex report a bogus "context window"
/// error (it maps rejected payloads to context overflow), so keep it generous
/// and overridable for diagnostics.
const MAX_BODY_MB_DEFAULT: usize = 512;

fn max_body_bytes() -> usize {
    std::env::var("CODEX_ATOMIC_MAX_BODY_MB")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|mb| *mb >= 1)
        .unwrap_or(MAX_BODY_MB_DEFAULT)
        * 1024
        * 1024
}

pub struct AppState {
    pub store: Mutex<StateStore>,
    pub sessions: SharedSessions,
    pub ui_token: String,
    pub client: reqwest::Client,
    pub port: u16,
    pub host: String,
    pub started_at: std::time::Instant,
}

pub type Shared = Arc<AppState>;

static GLOBAL: std::sync::OnceLock<Shared> = std::sync::OnceLock::new();

pub fn set_global(state: Shared) {
    let _ = GLOBAL.set(state);
}

/// Record an upstream/stream failure so the console can show the *real* reason
/// instead of the desktop's generic "request timed out".
pub fn record_stream_error(model: &str, message: &str) {
    if let Some(state) = GLOBAL.get() {
        let mut store = state.store.lock().unwrap();
        store.record_error(model, message);
    }
}

/// How the last logged request's stream actually ended; shown in the console
/// request log so a 200 header is never mistaken for a finished turn.
pub fn finish_request(outcome: &str) {
    if let Some(state) = GLOBAL.get() {
        let mut store = state.store.lock().unwrap();
        store.finish_request(outcome);
    }
    eprintln!("[codex-atomic] stream outcome: {outcome}");
}

/// Console-adjustable (context, maxOutput) limits, read by the session layer so
/// the values actually reach the upstream session config and the catalog.
pub fn current_limits() -> (i64, i64) {
    if let Some(state) = GLOBAL.get() {
        let store = state.store.lock().unwrap();
        let s = store.get();
        let ctx = s
            .get("limits")
            .and_then(|l| l.get("context"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let out = s
            .get("limits")
            .and_then(|l| l.get("maxOutput"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        (ctx, out)
    } else {
        (0, 0)
    }
}

/// Port the desktop config currently points at for our provider table.
pub fn desktop_config_port() -> Option<u16> {
    let path = config::codex_home().join("config.toml");
    let cfg = std::fs::read_to_string(path).ok()?;
    let section = cfg.split("[model_providers.codex-atomic]").nth(1)?;
    let end = section.find("\n[").unwrap_or(section.len());
    for line in section[..end].lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("base_url") {
            if let Some(url) = rest.split('=').nth(1) {
                let u = url.trim().trim_matches('"');
                if let Some(tail) = u.rsplit(':').next() {
                    let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
                    if let Ok(p) = digits.parse::<u16>() {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

/// Heal only our own provider table's port to the live listener, so a desktop
/// restart always lands on the running instance. Never touches other tables.
pub fn sync_desktop_port(port: u16) -> bool {
    let Some(old) = desktop_config_port() else { return false };
    if old == port {
        return false;
    }
    let path = config::codex_home().join("config.toml");
    let Ok(cfg) = std::fs::read_to_string(&path) else { return false };
    let Some(idx) = cfg.find("[model_providers.codex-atomic]") else { return false };
    let rest = &cfg[idx..];
    let end = rest.find("\n[").map(|i| idx + i).unwrap_or(cfg.len());
    let needle = format!(":{old}/");
    let repl = format!(":{port}/");
    let section = &cfg[idx..end];
    if !section.contains(&needle) {
        return false;
    }
    let healed = section.replace(&needle, &repl);
    let mut out = String::with_capacity(cfg.len());
    out.push_str(&cfg[..idx]);
    out.push_str(&healed);
    out.push_str(&cfg[end..]);
    std::fs::write(&path, out).is_ok()
}

pub fn build_client() -> reqwest::Client {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .pool_idle_timeout(Duration::from_secs(90))
        .user_agent(config::CODEX_USER_AGENT);

    // Prefer an explicit proxy; otherwise fall back to a live local one when
    // the inherited environment points at a dead port.
    let mut proxy_url = util::non_empty(std::env::var("CODEX_ATOMIC_PROXY").ok().as_deref());
    if proxy_url.is_none() {
        let current = std::env::var("HTTPS_PROXY")
            .or_else(|_| std::env::var("https_proxy"))
            .unwrap_or_default();
        let dead = ["63422", "60095", "60430"]
            .iter()
            .any(|p| current.contains(p));
        if current.trim().is_empty() || dead {
            proxy_url = Some("http://127.0.0.1:7897".to_string());
        }
    }
    if let Some(url) = proxy_url {
        if let Ok(proxy) = reqwest::Proxy::all(&url) {
            builder = builder.proxy(proxy);
        }
    }
    builder.build().unwrap_or_default()
}

fn cors_origin(req: &Request<Body>) -> String {
    let origin = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if origin == "null" {
        return "null".into();
    }
    let lower = origin.to_lowercase();
    for prefix in ["http://", "https://"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let host = rest.split('/').next().unwrap_or("");
            let host_no_port = host.split(':').next().unwrap_or("");
            if matches!(host_no_port, "127.0.0.1" | "localhost" | "[::1]") {
                return origin.to_string();
            }
        }
    }
    "*".into()
}

fn with_cors(mut resp: Response, origin: &str) -> Response {
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(origin) {
        h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
    }
    h.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(
            "Authorization, Content-Type, X-Api-Key, X-UI-Token, X-Codex-Service-Tier, Anthropic-Version",
        ),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, PUT, DELETE, OPTIONS"),
    );
    h.insert(header::VARY, HeaderValue::from_static("Origin"));
    resp
}

pub fn json_response(status: StatusCode, value: Value, origin: &str) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let resp = (
        status,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        body,
    )
        .into_response();
    with_cors(resp, origin)
}

fn error_body(message: impl Into<String>, ty: &str) -> Value {
    json!({ "error": { "message": message.into(), "type": ty } })
}

fn extract_caller_token(req: &Request<Body>) -> String {
    let auth = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if auth.len() > 7 && auth[..7].eq_ignore_ascii_case("bearer ") {
        return auth[7..].trim().to_string();
    }
    req.headers()
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim()
        .to_string()
}

async fn read_json_body(req: Request<Body>) -> Result<Value, Response> {
    let limit = max_body_bytes();
    let bytes = to_bytes(req.into_body(), limit)
        .await
        .map_err(|e| {
            let msg = format!(
                "Request body error: {e}. Gateway limit is {} MB; the thread history on the wire is larger (base64 images/tool outputs count fully even though their token estimate is small).",
                limit / 1024 / 1024
            );
            crate::server::record_stream_error("-", &msg);
            json_response(
                StatusCode::BAD_REQUEST,
                error_body(msg, "invalid_request_error"),
                "*",
            )
        })?;
    if bytes.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice::<Value>(&bytes).map_err(|_| {
        json_response(
            StatusCode::BAD_REQUEST,
            error_body("Invalid JSON body", "invalid_request_error"),
            "*",
        )
    })
}

/// Local credentials carry their origin as a file path; the console only needs
/// to know "manual" vs "local login".
fn source_label(raw: &str, fallback: &str) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return fallback.to_string();
    }
    let lower = t.to_lowercase();
    if lower == "manual" || lower == "openai" || lower == "paste" {
        "manual".into()
    } else if lower == "codex-cli" || lower == "magpie-codex" || t.contains('\\') || t.contains('/') {
        "codex-cli".into()
    } else {
        t.to_string()
    }
}

impl AppState {
    pub fn state_snapshot(&self) -> Value {
        let store = self.store.lock().unwrap();
        store.public_view()
    }

    pub fn state_raw(&self) -> Value {
        let store = self.store.lock().unwrap();
        store.get().clone()
    }

    pub async fn upstream_cred(&self) -> Option<auth::Cred> {
        self.upstream_cred_with_source().await.map(|(cred, _)| cred)
    }

    /// Resolve the upstream credential and say where it came from. A stale
    /// manual token stored in the state file must not black-hole the whole
    /// gateway: fall back to local discovery (`~/.codex/auth.json`, then
    /// magpie's logins.json) and report that source instead.
    pub async fn upstream_cred_with_source(&self) -> Option<(auth::Cred, String)> {
        let stored = {
            let raw = self.state_raw();
            raw.get("upstreamAuth").cloned().filter(|v| !v.is_null())
        };
        if let Some(stored) = stored.as_ref() {
            let stored = auth::normalize_stored(stored);
            if let Ok(Some(cred)) = auth::resolve_upstream_credential(&self.client, Some(&stored), false).await {
                let src = source_label(&cred.source, "manual");
                return Some((cred, src));
            }
        }
        match auth::resolve_upstream_credential(&self.client, None, true).await {
            Ok(Some(cred)) => {
                let src = source_label(&cred.source, "codex-cli");
                Some((cred, src))
            }
            _ => None,
        }
    }

    pub async fn upstream_summary(&self) -> Value {
        let auth_path = config::codex_auth_path();
        let exists = auth_path.exists();
        match self.upstream_cred_with_source().await {
            None => json!({
                "connected": false,
                "source": "none",
                "codexAuthPath": auth_path.display().to_string(),
                "codexAuthExists": exists,
            }),
            Some((cred, source)) => {
                json!({
                    "connected": true,
                    "source": source,
                    "email": cred.email,
                    "accountId": cred.account_id,
                    "plan": cred.plan,
                    "expires": cred.expires,
                    "maskedToken": util::mask_secret(&cred.access_token),
                    "codexAuthPath": auth_path.display().to_string(),
                    "codexAuthExists": exists,
                })
            }
        }
    }

    fn defaults(&self) -> Defaults {
        let raw = self.state_raw();
        let effort = util::get_string(&raw, "defaultEffort");
        let tier = util::get_string(&raw, "defaultServiceTier");
        Defaults {
            default_effort: config::normalize_effort(Some(&effort), "medium"),
            default_service_tier: config::normalize_service_tier(Some(&tier), None),
            header_service_tier: None,
            reasoning_summary: raw
                .get("reasoningSummary")
                .and_then(|v| v.as_bool())
                .unwrap_or(true),
        }
    }
}

pub async fn handle(req: Request<Body>) -> Response {
    let Some(state) = GLOBAL.get().cloned() else {
        return (StatusCode::SERVICE_UNAVAILABLE, "gateway not initialised").into_response();
    };
    handle_inner(state, req).await
}

/// Same as [`handle`] with an explicit state handle, for `tower::service_fn`.
pub async fn handle_with(state: Shared, req: Request<Body>) -> Response {
    handle_inner(state, req).await
}

async fn handle_inner(state: Shared, req: Request<Body>) -> Response {
    let origin = cors_origin(&req);
    let method = req.method().as_str().to_uppercase();
    let path = req
        .uri()
        .path()
        .trim_end_matches('/')
        .to_string()
        .to_string();
    let path = if path.is_empty() { "/".to_string() } else { path };
    let query: std::collections::HashMap<String, String> = req
        .uri()
        .query()
        .map(|q| {
            q.split('&')
                .filter_map(|pair| {
                    let mut it = pair.splitn(2, '=');
                    let k = it.next().unwrap_or("").to_string();
                    let v = it.next().unwrap_or("").to_string();
                    if k.is_empty() {
                        None
                    } else {
                        Some((k, urldecode(&v)))
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    if method == "OPTIONS" {
        return with_cors(StatusCode::NO_CONTENT.into_response(), &origin);
    }

    // --- health ---
    if method == "GET" && path == "/health" {
        let upstream = state.upstream_summary().await;
        let raw = state.state_raw();
        let default_tier = {
            let t = util::get_string(&raw, "defaultServiceTier");
            if t.is_empty() {
                "default".to_string()
            } else {
                t
            }
        };
        return json_response(
            StatusCode::OK,
            json!({
                "ok": true,
                "provider": config::PROVIDER_ID,
                "version": env!("CARGO_PKG_VERSION"),
                "enabled": raw.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true),
                "defaultServiceTier": default_tier,
                "port": state.port,
                "uptimeSec": state.started_at.elapsed().as_secs(),
                "upstream": upstream,
            }),
            &origin,
        );
    }

    // --- console UI ---
    if method == "GET" && path == "/v1" {
        return with_cors(
            (
                StatusCode::FOUND,
                [(header::LOCATION, HeaderValue::from_static("/"))],
                "",
            )
                .into_response(),
            &origin,
        );
    }
    if method == "GET" && matches!(path.as_str(), "/" | "/index.html" | "/ui") {
        let html = UI_HTML.replace("__UI_TOKEN_PLACEHOLDER__", &state.ui_token);
        return with_cors(
            (
                StatusCode::OK,
                [
                    (
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("text/html; charset=utf-8"),
                    ),
                    (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
                    (
                        header::HeaderName::from_static("x-content-type-options"),
                        HeaderValue::from_static("nosniff"),
                    ),
                ],
                html,
            )
                .into_response(),
            &origin,
        );
    }

    // --- control API ---
    if path.starts_with("/api/ui/") {
        let header_token = req
            .headers()
            .get("x-ui-token")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let token = if header_token.is_empty() {
            query.get("token").cloned().unwrap_or_default()
        } else {
            header_token
        };
        if token != state.ui_token {
            return json_response(
                StatusCode::FORBIDDEN,
                json!({ "error": "Invalid UI token" }),
                &origin,
            );
        }
        return handle_ui(&state, &method, &path, req, &origin).await;
    }

    // --- OpenAI / Anthropic compatible surface ---
    let raw_state = state.state_raw();
    if !raw_state
        .get("enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
    {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            error_body(
                "Codex Atomic provider is currently disabled",
                "service_unavailable",
            ),
            &origin,
        );
    }

    let token = extract_caller_token(&req);
    let allowed = {
        let store = state.store.lock().unwrap();
        store.is_valid_caller_key(&token)
    };
    if !allowed {
        return json_response(
            StatusCode::UNAUTHORIZED,
            error_body("Invalid Codex Atomic caller API key", "authentication_error"),
            &origin,
        );
    }

    let Some(cred) = state.upstream_cred().await else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            error_body(
                format!(
                    "Codex upstream credentials unavailable. Sign in to Codex Desktop/CLI ({}) or configure a token in the Codex Atomic UI.",
                    config::codex_auth_path().display()
                ),
                "authentication_error",
            ),
            &origin,
        );
    };

    if method == "GET" && matches!(path.as_str(), "/v1/models" | "/models") {
        let live = rpc::list_live_models(&state.client, &cred)
            .await
            .unwrap_or_default();
        if !live.is_empty() {
            let mut store = state.store.lock().unwrap();
            store.sync_models(&live);
        }
        let (models, limits) = {
            let store = state.store.lock().unwrap();
            let raw = store.get();
            let all = raw
                .get("models")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let selected: Vec<Value> = all
                .iter()
                .filter(|m| m.get("selected").and_then(|v| v.as_bool()).unwrap_or(false))
                .cloned()
                .collect();
            let models = if !selected.is_empty() {
                selected
            } else if !all.is_empty() {
                all
            } else {
                config::default_models().iter().map(|m| m.to_json(true)).collect()
            };
            let limits = (
                config::effective_limit(
                    "CODEX_ATOMIC_CONTEXT",
                    raw.get("limits").and_then(|l| l.get("context")).and_then(|v| v.as_i64()).unwrap_or(0),
                    0,
                    0,
                ),
                config::effective_limit(
                    "CODEX_ATOMIC_MAX_OUTPUT",
                    raw.get("limits").and_then(|l| l.get("maxOutput")).and_then(|v| v.as_i64()).unwrap_or(0),
                    0,
                    0,
                ),
            );
            (models, limits)
        };
        return json_response(
            StatusCode::OK,
            sse::build_models_list_response(&models, limits),
            &origin,
        );
    }

    let is_completion = method == "POST"
        && matches!(
            path.as_str(),
            "/v1/responses"
                | "/responses"
                | "/v1/chat/completions"
                | "/chat/completions"
                | "/v1/messages"
                | "/messages"
        );

    if is_completion {
        let header_tier = req
            .headers()
            .get("x-codex-service-tier")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let body = match read_json_body(req).await {
            Ok(v) => v,
            Err(resp) => return resp,
        };

        let mut defaults = state.defaults();
        defaults.header_service_tier = header_tier;

        let parsed = if path.ends_with("/responses") {
            translate::parse_responses(&body, &defaults)
        } else if path.ends_with("/messages") {
            translate::parse_anthropic(&body, &defaults)
        } else {
            translate::parse_chat(&body, &defaults)
        };

        let warm_pool = {
            let raw = state.state_raw();
            raw.get("warmThreadPool").and_then(|v| v.as_bool()).unwrap_or(true)
        };

        let ctx = EngineCtx {
            client: state.client.clone(),
            sessions: state.sessions.clone(),
            cred: Arc::new(cred),
            warm_pool,
        };

        let (stream, response_id) = engine::execute_stream(ctx, parsed.clone());

        if parsed.stream {
            let body = sse::sse_body(stream, parsed, response_id);
            let resp = Response::builder()
                .status(StatusCode::OK)
                .header(
                    header::CONTENT_TYPE,
                    "text/event-stream; charset=utf-8",
                )
                .header(header::CACHE_CONTROL, "no-cache, no-transform")
                .header(header::CONNECTION, "keep-alive")
                .body(body)
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
            return with_cors(resp, &origin);
        }

        let mut collected = sse::collect(stream, &parsed.model).await;
        if let Some(err) = collected.error.clone() {
            if collected.turn_error.is_none() {
                collected.turn_error = Some(err);
            }
        }
        if collected.turn_error.is_some() {
            let msg = collected.turn_error.clone().unwrap_or_default();
            return json_response(StatusCode::BAD_GATEWAY, error_body(msg, "server_error"), &origin);
        }
        if let Some(usage) = collected.usage.clone() {
            let mut store = state.store.lock().unwrap();
            store.record_usage(&collected.effective_model, Some(&usage.to_json()));
        }
        let body = sse::render_json(&parsed, &collected, &response_id);
        return json_response(StatusCode::OK, body, &origin);
    }

    json_response(
        StatusCode::NOT_FOUND,
        error_body(format!("Not found: {method} {path}"), "not_found"),
        &origin,
    )
}

async fn handle_ui(
    state: &Shared,
    method: &str,
    path: &str,
    req: Request<Body>,
    origin: &str,
) -> Response {
    // GET /api/ui/state
    if method == "GET" && path == "/api/ui/state" {
        let upstream = state.upstream_summary().await;
        let mut rate_limits = Value::Null;
        let mut up = upstream;
        if up.get("connected").and_then(|v| v.as_bool()).unwrap_or(false) {
            if let Some(cred) = state.upstream_cred().await {
                match rpc::read_rate_limits(&state.client, &cred).await {
                    Ok(rl) => {
                        rate_limits = rl.unwrap_or(Value::Null);
                        up["verified"] = json!(true);
                    }
                    Err(e) => {
                        up["verified"] = json!(false);
                        up["error"] = json!(e.message);
                    }
                }
            }
        }
        return json_response(
            StatusCode::OK,
            json!({ "state": state.state_snapshot(), "upstream": up, "rateLimits": rate_limits }),
            origin,
        );
    }

    if method == "POST" && path == "/api/ui/state" {
        let patch = match read_json_body(req).await {
            Ok(v) => v,
            Err(resp) => return resp,
        };
        {
            let mut store = state.store.lock().unwrap();
            store.update(&patch);
        }
        return json_response(
            StatusCode::OK,
            json!({ "ok": true, "state": state.state_snapshot() }),
            origin,
        );
    }

    if method == "POST" && path == "/api/ui/auth/sync-local" {
        let Some(local) = auth::read_local_codex_auth(None) else {
            return json_response(
                StatusCode::NOT_FOUND,
                json!({ "error": format!("未找到本地 Codex 登录文件: {}", config::codex_auth_path().display()) }),
                origin,
            );
        };
        let models = rpc::list_live_models(&state.client, &local)
            .await
            .unwrap_or_default();
        {
            let mut store = state.store.lock().unwrap();
            store.update(&json!({ "upstreamAuth": Value::Null }));
            if !models.is_empty() {
                store.sync_models(&models);
            }
        }
        let rate_limits = rpc::read_rate_limits(&state.client, &local)
            .await
            .ok()
            .flatten()
            .unwrap_or(Value::Null);
        return json_response(
            StatusCode::OK,
            json!({
                "ok": true,
                "upstream": state.upstream_summary().await,
                "modelsCount": models.len(),
                "rateLimits": rate_limits,
                "state": state.state_snapshot(),
            }),
            origin,
        );
    }

    if method == "POST" && path == "/api/ui/auth/manual" {
        let body = match read_json_body(req).await {
            Ok(v) => v,
            Err(resp) => return resp,
        };
        // Accept a bare string body too (curl users), and any of the usual
        // field spellings the console or a script might send.
        let raw_text = if let Some(s) = body.as_str() {
            s.to_string()
        } else {
            ["accessToken", "access_token", "token", "text", "raw", "value", "auth"]
                .iter()
                .map(|k| util::get_string(&body, k))
                .find(|s| !s.trim().is_empty())
                .unwrap_or_default()
        };
        let raw_text = raw_text.trim().to_string();

        if raw_text.is_empty() {
            {
                let mut store = state.store.lock().unwrap();
                store.update(&json!({ "upstreamAuth": Value::Null }));
            }
            let upstream = state.upstream_summary().await;
            return json_response(
                StatusCode::OK,
                json!({ "ok": true, "upstream": upstream }),
                origin,
            );
        }

        let parsed = match auth::parse_credential_text(&raw_text) {
            Ok(c) => c,
            Err(msg) => {
                return json_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": format!("凭据解析失败：{msg}") }),
                    origin,
                )
            }
        };
        let meta = auth::extract_token_meta(&parsed.access_token, "", &parsed.account_id);
        let cred = json!({
            "accessToken": parsed.access_token,
            "refreshToken": parsed.refresh_token,
            "idToken": parsed.id_token,
            "accountId": if meta.account_id.is_empty() { parsed.account_id } else { meta.account_id },
            "email": if meta.email.is_empty() { parsed.email } else { meta.email },
            "plan": if meta.plan.is_empty() { parsed.plan } else { meta.plan },
            "expires": if parsed.expires > 0 { parsed.expires } else { meta.expires },
            "source": "manual",
        });
        let probe = auth::Cred {
            access_token: util::get_string(&cred, "accessToken"),
            refresh_token: util::get_string(&cred, "refreshToken"),
            id_token: util::get_string(&cred, "idToken"),
            account_id: util::get_string(&cred, "accountId"),
            email: util::get_string(&cred, "email"),
            plan: util::get_string(&cred, "plan"),
            expires: cred.get("expires").and_then(|v| v.as_i64()).unwrap_or(0),
            ..Default::default()
        };
        let mut warning: Option<String> = None;
        if let Err(e) = rpc::list_live_models(&state.client, &probe).await {
            let msg = e.message.clone();
            let lower = msg.to_lowercase();
            let auth_like = lower.contains("401")
                || lower.contains("403")
                || lower.contains("unauthorized")
                || lower.contains("invalid")
                || lower.contains("expired")
                || lower.contains("token");
            if auth_like {
                return json_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": format!("这个 Token 拿不到模型目录（已过期或被撤销）：{msg}") }),
                    origin,
                );
            }
            // A flaky network should not throw away a token that parses fine.
            warning = Some(format!("已保存，但这次没能连上游验证：{msg}"));
        }
        {
            let mut store = state.store.lock().unwrap();
            store.update(&json!({ "upstreamAuth": cred }));
        }
        let mut payload = json!({ "ok": true, "upstream": state.upstream_summary().await });
        if let Some(w) = warning {
            payload["warning"] = json!(w);
        }
        return json_response(StatusCode::OK, payload, origin);
    }

    if method == "POST" && path == "/api/ui/codex/doctor" {
        return json_response(StatusCode::OK, codex_doctor(state), origin);
    }

    if method == "POST" && path == "/api/ui/codex/setup" {
        let body = match read_json_body(req).await {
            Ok(v) => v,
            Err(resp) => return resp,
        };
        return json_response(StatusCode::OK, setup_codex(state, &body), origin);
    }

    if method == "POST" && path == "/api/ui/codex/restore" {
        let home = config::codex_home();
        let mut restored: Vec<String> = vec![];
        for name in ["config.toml", "magpie-models.json", "codex-atomic-models.json"] {
            let target = home.join(name);
            let bak = home.join(format!("{name}.bak-codex-atomic"));
            if bak.exists() {
                if std::fs::copy(&bak, &target).is_ok() {
                    restored.push(name.to_string());
                }
            }
        }
        return json_response(StatusCode::OK, json!({ "ok": true, "restored": restored }), origin);
    }

    if method == "POST" && path == "/api/ui/accounts" {
        let body = match read_json_body(req).await {
            Ok(v) => v,
            Err(resp) => return resp,
        };
        let key = util::non_empty(body.get("key").and_then(|v| v.as_str()));
        let label = util::get_string(&body, "label");
        let account = {
            let mut store = state.store.lock().unwrap();
            store.add_account(key.as_deref(), &label)
        };
        return json_response(
            StatusCode::OK,
            json!({ "ok": true, "account": account, "state": state.state_snapshot() }),
            origin,
        );
    }

    if path.starts_with("/api/ui/accounts/") {
        let id = urldecode(path.trim_start_matches("/api/ui/accounts/"));
        if method == "PUT" {
            let body = match read_json_body(req).await {
                Ok(v) => v,
                Err(resp) => return resp,
            };
            let result = {
                let mut store = state.store.lock().unwrap();
                store.update_account(&id, &body)
            };
            return match result {
                Ok(account) => json_response(
                    StatusCode::OK,
                    json!({ "ok": true, "account": account, "state": state.state_snapshot() }),
                    origin,
                ),
                Err(e) => json_response(StatusCode::NOT_FOUND, json!({ "error": e }), origin),
            };
        }
        if method == "DELETE" {
            let result = {
                let mut store = state.store.lock().unwrap();
                store.remove_account(&id)
            };
            return match result {
                Ok(()) => json_response(
                    StatusCode::OK,
                    json!({ "ok": true, "state": state.state_snapshot() }),
                    origin,
                ),
                Err(e) => json_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": e }),
                    origin,
                ),
            };
        }
    }

    if method == "POST" && path == "/api/ui/models/refresh" {
        let Some(cred) = state.upstream_cred().await else {
            return json_response(
                StatusCode::UNAUTHORIZED,
                json!({ "error": "尚未连接 Codex 上游凭据（请先同步 ~/.codex/auth.json 或粘贴 Token）" }),
                origin,
            );
        };
        let live = rpc::list_live_models(&state.client, &cred)
            .await
            .unwrap_or_default();
        if !live.is_empty() {
            let mut store = state.store.lock().unwrap();
            store.sync_models(&live);
        }
        return json_response(
            StatusCode::OK,
            json!({ "ok": true, "count": live.len(), "state": state.state_snapshot() }),
            origin,
        );
    }

    if method == "POST" && path == "/api/ui/models/add" {
        let body = match read_json_body(req).await {
            Ok(v) => v,
            Err(resp) => return resp,
        };
        let id = util::get_string(&body, "id");
        let display = util::get_string(&body, "displayName");
        let result = {
            let mut store = state.store.lock().unwrap();
            store.add_custom_model(&id, &display)
        };
        return match result {
            Ok(model) => json_response(
                StatusCode::OK,
                json!({ "ok": true, "model": model, "state": state.state_snapshot() }),
                origin,
            ),
            Err(e) => json_response(StatusCode::BAD_REQUEST, json!({ "error": e }), origin),
        };
    }

    if method == "POST" && path == "/api/ui/detect-protocol" {
        let body = match read_json_body(req).await {
            Ok(v) => v,
            Err(resp) => return resp,
        };
        let Some(cred) = state.upstream_cred().await else {
            return json_response(
                StatusCode::UNAUTHORIZED,
                json!({ "error": "未检测到 Codex 上游登录凭据" }),
                origin,
            );
        };
        let raw = state.state_raw();
        let model = config::strip_provider_prefix(&{
            let m = util::get_string(&body, "model");
            if !m.is_empty() {
                m
            } else {
                raw.get("models")
                    .and_then(|v| v.as_array())
                    .and_then(|a| {
                        a.iter()
                            .find(|m| m.get("selected").and_then(|v| v.as_bool()).unwrap_or(false))
                    })
                    .map(|m| util::get_string(m, "id"))
                    .unwrap_or_else(|| "gpt-6.2-sol".into())
            }
        });
        let effort = config::normalize_effort(
            body.get("effort").and_then(|v| v.as_str()),
            "low",
        );
        let default_tier = config::normalize_service_tier(
            Some(&util::get_string(&raw, "defaultServiceTier")),
            None,
        );
        let raw_tier = body
            .get("serviceTier")
            .or_else(|| body.get("service_tier"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .or(default_tier.clone());
        let requested_tier = config::normalize_service_tier(raw_tier.as_deref(), default_tier.as_deref());
        let warm_pool = raw
            .get("warmThreadPool")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);

        let parsed = Parsed {
            protocol: translate::Protocol::Responses,
            model: model.clone(),
            effort: effort.clone(),
            service_tier: requested_tier.clone(),
            stream: false,
            previous_response_id: String::new(),
            base_instructions: None,
            developer_instructions: None,
            dynamic_tools: vec![],
            tool_meta: std::collections::HashMap::new(),
            tool_results: vec![],
            input_items: vec![json!({ "text": { "text": "Reply with exactly: OK" } })],
            latest_input_items: None,
            conversation_prefix_hash: None,
            config_fingerprint: String::new(),
            filtered_turns: vec![],
            output_schema: None,
            reasoning_summary: false,
            include_usage: true,
        };
        let started = util::now_ms();
        let ctx = EngineCtx {
            client: state.client.clone(),
            sessions: state.sessions.clone(),
            cred: Arc::new(cred),
            warm_pool,
        };
        let (stream, _response_id) = engine::execute_stream(ctx, parsed.clone());
        let collected = sse::collect(stream, &model).await;
        let total_ms = util::now_ms() - started;

        if let Some(err) = collected.error.clone() {
            let mut store = state.store.lock().unwrap();
            store.record_error(&model, &err);
            store.record_model_test(
                &model,
                json!({ "ok": false, "error": err, "latencyMs": total_ms }),
            );
            drop(store);
            return json_response(
                StatusCode::BAD_GATEWAY,
                json!({ "ok": false, "error": err, "state": state.state_snapshot() }),
                origin,
            );
        }

        {
            let mut store = state.store.lock().unwrap();
            store.record_model_test(
                &model,
                json!({
                    "ok": true,
                    "latencyMs": total_ms,
                    "ttftMs": total_ms,
                    "effort": effort,
                    "serviceTier": collected.applied.clone().unwrap_or_else(|| "default".into()),
                    "text": collected.text.chars().take(80).collect::<String>(),
                }),
            );
        }
        return json_response(
            StatusCode::OK,
            json!({
                "ok": true,
                "recommendedProtocol": "responses",
                "supportedProtocols": ["responses", "chat", "anthropic"],
                "model": collected.effective_model,
                "effort": effort,
                "requestedServiceTier": requested_tier.unwrap_or_else(|| "default".into()),
                "appliedServiceTier": collected.applied.unwrap_or_else(|| "default".into()),
                "threadId": collected.thread_id,
                "ttftMs": total_ms,
                "latencyMs": total_ms,
                "reply": collected.text,
                "state": state.state_snapshot(),
            }),
            origin,
        );
    }

    // NDJSON live test console with raw frame visibility.
    if method == "POST" && path == "/api/ui/test-stream" {
        let body = match read_json_body(req).await {
            Ok(v) => v,
            Err(resp) => return resp,
        };
        let Some(cred) = state.upstream_cred().await else {
            return json_response(
                StatusCode::UNAUTHORIZED,
                json!({ "error": "未检测到 Codex 上游登录凭据" }),
                origin,
            );
        };
        let raw = state.state_raw();
        let model = config::strip_provider_prefix(&{
            let m = util::get_string(&body, "model");
            if m.is_empty() { "gpt-6.2-astra".into() } else { m }
        });
        let effort = config::normalize_effort(
            body.get("effort").and_then(|v| v.as_str()),
            &util::get_string(&raw, "defaultEffort"),
        );
        let prompt = {
            let p = util::get_string(&body, "prompt").trim().to_string();
            if p.is_empty() { "Reply with exactly: PONG".to_string() } else { p }
        };
        let parsed = Parsed {
            protocol: translate::Protocol::Responses,
            model: model.clone(),
            effort: effort.clone(),
            service_tier: config::normalize_service_tier(
                body.get("serviceTier").and_then(|v| v.as_str()),
                config::normalize_service_tier(Some(&util::get_string(&raw, "defaultServiceTier")), None).as_deref(),
            ),
            stream: true,
            previous_response_id: String::new(),
            base_instructions: None,
            developer_instructions: util::non_empty(body.get("systemPrompt").and_then(|v| v.as_str())),
            dynamic_tools: vec![],
            tool_meta: std::collections::HashMap::new(),
            tool_results: vec![],
            input_items: vec![json!({ "text": { "text": prompt } })],
            latest_input_items: None,
            conversation_prefix_hash: None,
            config_fingerprint: String::new(),
            filtered_turns: vec![],
            output_schema: None,
            reasoning_summary: body
                .get("reasoningSummary")
                .and_then(|v| v.as_bool())
                .unwrap_or(true),
            include_usage: true,
        };
        let ctx = EngineCtx {
            client: state.client.clone(),
            sessions: state.sessions.clone(),
            cred: Arc::new(cred),
            warm_pool: body.get("warmPool").and_then(|v| v.as_bool()).unwrap_or(true),
        };
        let (mut stream, _rid) = engine::execute_stream(ctx, parsed);
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Result<bytes::Bytes, std::convert::Infallible>>();
        let started = util::now_ms();
        tokio::spawn(async move {
            use futures_util::StreamExt;
            let mut text = String::new();
            let mut reasoning = String::new();
            while let Some(ev) = stream.next().await {
                let mut v = ev.to_json();
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("elapsedMs".into(), json!(util::now_ms() - started));
                }
                if let Event::TextDelta(d) = &ev {
                    text.push_str(d);
                }
                if let Event::ReasoningDelta(d) = &ev {
                    reasoning.push_str(d);
                }
                let line = format!("{v}\n");
                if tx.send(Ok(bytes::Bytes::from(line))).is_err() {
                    break;
                }
            }
            let summary = json!({
                "type": "summary",
                "ok": true,
                "text": text,
                "reasoning": reasoning,
                "elapsedMs": util::now_ms() - started,
            });
            let _ = tx.send(Ok(bytes::Bytes::from(format!("{summary}\n"))));
        });
        let resp = Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/x-ndjson; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-cache, no-transform")
            .body(Body::from_stream(
                tokio_stream::wrappers::UnboundedReceiverStream::new(rx),
            ))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
        return with_cors(resp, origin);
    }

    json_response(
        StatusCode::NOT_FOUND,
        json!({ "error": format!("Unknown UI route: {method} {path}") }),
        origin,
    )
}

fn urldecode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

// ---------------------------------------------------------------- codex wiring

/// Replace (or append) one marker-delimited block in a TOML file so repeated
/// setup runs stay idempotent and never duplicate tables.
fn upsert_block(text: &str, start_marker: &str, end_marker: &str, block: &str) -> String {
    if let Some(start) = text.find(start_marker) {
        if let Some(rel) = text[start..].find(end_marker) {
            let end = start + rel + end_marker.len();
            return format!("{}{}{}", &text[..start], block, &text[end..]);
        }
        return format!("{}{}", &text[..start], block);
    }
    format!("{}\n\n{block}\n", text.trim_end())
}

fn set_top_key(text: &str, key: &str, value: &str) -> String {
    let quoted = serde_json::to_string(value).unwrap_or_else(|_| format!("\"{value}\""));
    let mut out: Vec<String> = Vec::new();
    let mut replaced = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if !replaced && trimmed.starts_with(&format!("{key}")) {
            let after = &trimmed[key.len()..];
            if after.trim_start().starts_with('=') {
                out.push(format!("{key} = {quoted}"));
                replaced = true;
                continue;
            }
        }
        out.push(line.to_string());
    }
    if !replaced {
        out.insert(0, format!("{key} = {quoted}"));
    }
    let mut joined = out.join("\n");
    if !joined.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

/// Insert (or replace) `key = value` inside `[table]`, creating the table when
/// missing. Unlike `set_top_key` this keeps the key where TOML expects it, and
/// never clobbers other keys already living in that table.
fn set_table_key(text: &str, table: &str, key: &str, raw_value: &str) -> String {
    let header = format!("[{table}]");
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<String> = Vec::new();
    let mut in_table = false;
    let mut table_at: Option<usize> = None;
    let mut replaced = false;

    for line in &lines {
        let trimmed = line.trim_start();
        let is_header = trimmed.starts_with('[');
        if is_header {
            if in_table {
                in_table = false;
            }
            if trimmed == header {
                in_table = true;
                if table_at.is_none() {
                    table_at = Some(out.len());
                }
            }
        }
        if in_table && !is_header {
            let t = trimmed.trim();
            if t.starts_with(key) {
                let after = &t[key.len()..];
                if after.trim_start().starts_with('=') {
                    out.push(format!("{key} = {raw_value}"));
                    replaced = true;
                    continue;
                }
            }
        }
        out.push((*line).to_string());
    }

    if !replaced {
        match table_at {
            Some(idx) => out.insert(idx + 1, format!("{key} = {raw_value}")),
            None => {
                let mut tail = String::new();
                if !out.is_empty() && !out.last().map(|l| l.trim().is_empty()).unwrap_or(true) {
                    tail.push('\n');
                }
                tail.push_str(&format!("{header}\n{key} = {raw_value}\n"));
                let mut joined = out.join("\n");
                joined.push_str(&tail);
                return joined;
            }
        }
    }
    let mut joined = out.join("\n");
    if !joined.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

fn find_catalog_path(cfg: &str) -> String {
    for line in cfg.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("model_catalog_json") {
            let after = &trimmed["model_catalog_json".len()..];
            if let Some(eq) = after.find('=') {
                let rest = after[eq + 1..].trim();
                if let Some(start) = rest.find('"') {
                    if let Some(end) = rest[start + 1..].find('"') {
                        return rest[start + 1..start + 1 + end].to_string();
                    }
                }
            }
        }
    }
    String::new()
}

fn entry_builder(template: Option<&Value>, label: &str, slug_id: &str, idx: usize) -> Value {    let mut base = match template {
        Some(t) if t.is_object() => t.clone(),
        _ => json!({
            "default_reasoning_level": "high",
            "supported_reasoning_levels": [
                { "effort": "low", "description": "" },
                { "effort": "medium", "description": "" },
                { "effort": "high", "description": "" },
                { "effort": "xhigh", "description": "" },
            ],
            "shell_type": "unified_exec",
            "visibility": "list",
            "supported_in_api": true,
            "support_verbosity": false,
            "default_verbosity": Value::Null,
            "apply_patch_tool_type": "freeform",
            "truncation_policy": { "mode": "tokens", "limit": 10000 },
            "experimental_supported_tools": [],
            "input_modalities": ["text", "image"],
            "context_window": 1050000,
            "effective_context_window_percent": 95,
            "auto_compact_token_limit": 800000,
            "service_tiers": [],
            "supports_search_tool": true,
            "supports_parallel_tool_calls": true,
            "supports_reasoning_summaries": true,
            "multi_agent_version": "v2",
            "base_instructions": "You are a coding agent running in the Codex CLI, a terminal-based coding assistant. Be precise, safe, and helpful.",
        }),
    };
    base["slug"] = json!(format!("codex-atomic/{slug_id}"));
    base["display_name"] = json!(format!("{label} (Atomic)"));
    base["description"] = json!(format!("{label} via Codex Atomic local gateway"));
    base["priority"] = json!(900 + idx);
    base["auto_review_model_override"] = json!(format!("codex-atomic/{slug_id}"));
    // A template copied from another provider may be missing fields the desktop
    // requires to consider a catalog model usable; fill them unconditionally.
    let defaults = json!({
        "shell_type": "unified_exec",
        "visibility": "list",
        "supported_in_api": true,
        "support_verbosity": false,
        "default_verbosity": Value::Null,
        "apply_patch_tool_type": "freeform",
        "truncation_policy": { "mode": "tokens", "limit": 10000 },
        "experimental_supported_tools": [],
        "input_modalities": ["text", "image"],
        "context_window": 1050000,
        "effective_context_window_percent": 95,
        "auto_compact_token_limit": 800000,
        "service_tiers": [],
        "supports_search_tool": true,
        "supports_parallel_tool_calls": true,
        "supports_reasoning_summaries": true,
        "multi_agent_version": "v2",
    });
    if let (Some(obj), Some(def)) = (base.as_object_mut(), defaults.as_object()) {
        for (k, v) in def {
            match obj.get(k) {
                Some(existing) if !existing.is_null() => {}
                _ => {
                    obj.insert(k.clone(), v.clone());
                }
            }
        }
    }
    base
}

fn top_value(text: &str, key: &str) -> String {
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            break;
        }
        if let Some(rest) = t.strip_prefix(key) {
            if let Some(v) = rest.trim_start().strip_prefix('=') {
                return v.trim().trim_matches('"').trim().to_string();
            }
        }
    }
    String::new()
}

/// Why "此模型不可用" happens: the catalog can list `codex-atomic/<model>` while
/// `model_provider` still points somewhere else, or the provider table is
/// missing/mis-pointed. This reports each piece instead of guessing.
fn codex_doctor(state: &Shared) -> Value {
    let home = config::codex_home();
    let cfg_path = home.join("config.toml");
    let cfg = std::fs::read_to_string(&cfg_path).unwrap_or_default();
    let mut checks: Vec<Value> = vec![];
    let mut push = |id: &str, ok: bool, label: &str, detail: String| {
        checks.push(json!({ "id": id, "ok": ok, "label": label, "detail": detail }));
    };

    if cfg.is_empty() {
        push("config", false, "config.toml", format!("没读到 {}", cfg_path.display()));
        return json!({ "ok": false, "checks": checks, "report": report_of(&checks) });
    }
    push("config", true, "config.toml", cfg_path.display().to_string());

    let provider = top_value(&cfg, "model_provider");
    let model = top_value(&cfg, "model");
    let catalog = top_value(&cfg, "model_catalog_json");

    let provider_ours = provider == "codex-atomic";
    push(
        "provider",
        provider_ours,
        "默认 provider",
        if provider_ours {
            format!("model_provider = codex-atomic，桌面端直接走本地网关")
        } else if provider.is_empty() {
            "model_provider 未设置：桌面端不知道该把请求发给谁".into()
        } else {
            format!(
                "model_provider = {provider}：目录里的 codex-atomic/* 会被转发给 {provider}，需要 magpie 插件在其中注册 codex-atomic，否则就是「此模型不可用」"
            )
        },
    );

    let table_ok = cfg.contains("[model_providers.codex-atomic]");
    let base_ok = cfg
        .contains(&format!("127.0.0.1:{}", state.port))
        && cfg.contains("[model_providers.codex-atomic]");
    push(
        "table",
        table_ok && base_ok,
        "[model_providers.codex-atomic]",
        if table_ok {
            if base_ok {
                format!("已声明，端口与当前网关一致（{}）", state.port)
            } else {
                format!("已声明，但 base_url 不是 127.0.0.1:{}（端口变了要重跑一次接入）", state.port)
            }
        } else {
            "缺少这个表：桌面端无法把 codex-atomic/* 解析成 provider".into()
        },
    );

    let catalog_path = if catalog.is_empty() {
        PathBuf::new()
    } else {
        let p = PathBuf::from(&catalog);
        if p.is_absolute() { p } else { home.join(p) }
    };
    let mut entries = 0usize;
    let mut with_ctx = 0usize;
    if !catalog_path.as_os_str().is_empty() && catalog_path.exists() {
        if let Ok(txt) = std::fs::read_to_string(&catalog_path) {
            if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                if let Some(arr) = v.get("models").and_then(|x| x.as_array()) {
                    for m in arr {
                        if util::get_string(m, "slug").starts_with("codex-atomic/") {
                            entries += 1;
                            if m.get("context_window").and_then(|x| x.as_i64()).unwrap_or(0) > 0 {
                                with_ctx += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    push(
        "catalog",
        entries > 0 && with_ctx == entries,
        "模型目录",
        if entries == 0 {
            format!("{} 里没有 codex-atomic/* 条目（点「追加模型到 Codex」）", catalog_path.display())
        } else if with_ctx < entries {
            format!("{entries} 个条目里有 {} 个缺 context_window（旧版本写的，重跑一次接入即可修复）", entries - with_ctx)
        } else {
            format!("{entries} 个条目，都带 context_window")
        },
    );

    let using_ours = model.starts_with("codex-atomic/");
    push(
        "model",
        using_ours || provider_ours,
        "默认模型",
        if using_ours {
            format!("{model}")
        } else if model.is_empty() {
            "未设置（桌面端会自己选）".into()
        } else {
            format!("{model}（不是 codex-atomic/*，想默认用它就点「接管桌面端」）")
        },
    );

    // The three switches the Codex core needs before it will *use* a model id
    // that is not one of its builtins. Missing any of them is the actual
    // 「此模型不可用」/ request timed out path.
    let no_auth = cfg
        .lines()
        .any(|l| l.trim() == "requires_openai_auth = false");
    push(
        "noauth",
        no_auth,
        "不借用 ChatGPT 登录",
        if no_auth {
            "requires_openai_auth = false：只用本地网关的密钥".into()
        } else {
            "requires_openai_auth 不是 false：没登录 ChatGPT 的机器会卡在这，请求发不出去".into()
        },
    );

    let discovery = cfg
        .lines()
        .any(|l| l.trim() == "api_key_model_discovery = true");
    push(
        "discovery",
        discovery,
        "模型发现",
        if discovery {
            "features.api_key_model_discovery = true：桌面向 /v1/models 取模型清单".into()
        } else {
            "缺 features.api_key_model_discovery = true：桌面端不认识自定义模型 ID，会替换成内置默认模型".into()
        },
    );

    let models_at = cfg.find("[model_providers.codex-atomic.models]");
    let (model_count, model_has_default) = if let Some(at) = models_at {
        let tail = &cfg[at..];
        let end = tail[1..]
            .find("\n[")
            .map(|p| p + 1)
            .unwrap_or(tail.len());
        let body = &tail[..end];
        let n = body
            .lines()
            .filter(|l| l.trim_start().starts_with('"'))
            .count();
        let bare = model.rsplit('/').next().unwrap_or(&model).to_string();
        let has = !bare.is_empty()
            && body
                .lines()
                .any(|l| l.trim_start().starts_with(&format!("\"{bare}\"")));
        (n, has)
    } else {
        (0usize, false)
    };
    push(
        "models",
        model_count > 0 && model_has_default,
        "静态模型表",
        if models_at.is_none() {
            "[model_providers.codex-atomic.models] 不存在：桌面端无从得知这些模型 ID".into()
        } else if model_count == 0 {
            "models 表是空的".into()
        } else if !model_has_default {
            format!("models 表有 {model_count} 条，但不含当前默认模型 {model}")
        } else {
            format!("{model_count} 条，含默认模型")
        },
    );

    let ok = checks
        .iter()
        .all(|c| c.get("ok").and_then(|v| v.as_bool()).unwrap_or(false));
    json!({ "ok": ok, "checks": checks, "report": report_of(&checks), "provider": provider, "model": model })
}

fn report_of(checks: &[Value]) -> String {
    let mut out = String::new();
    for c in checks {
        let mark = if c.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) { "✓" } else { "✗" };
        out.push_str(&format!(
            "{mark} {}\n    {}\n",
            util::get_string(c, "label"),
            util::get_string(c, "detail")
        ));
    }
    out
}

fn setup_codex(state: &Shared, body: &Value) -> Value {
    let profile_name = "atomic";
    let (key, selected_models) = {
        let snapshot = state.state_snapshot();
        let key = snapshot
            .get("accounts")
            .and_then(|v| v.as_array())
            .and_then(|a| {
                a.iter()
                    .find(|x| x.get("active").and_then(|v| v.as_bool()).unwrap_or(false))
                    .or_else(|| a.first())
            })
            .map(|a| util::get_string(a, "key"))
            .unwrap_or_default();
        let models: Vec<(String, String)> = snapshot
            .get("models")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter(|m| m.get("selected").and_then(|v| v.as_bool()).unwrap_or(false))
                    .map(|m| {
                        let name = util::get_string(m, "name");
                        let rest = name.trim_start_matches("Codex Atomic").trim_start();
                        let label = rest.trim_start_matches('·').trim().to_string();
                        (util::get_string(m, "id"), label)
                    })
                    .collect()
            })
            .unwrap_or_default();
        (key, models)
    };

    let model_ids: Vec<String> = selected_models.iter().map(|(id, _)| id.clone()).collect();
    let model = {
        let m = util::get_string(body, "model");
        if !m.is_empty() {
            m
        } else if let Some(first) = model_ids.first() {
            first.clone()
        } else {
            "gpt-6-luna".into()
        }
    };
    let takeover = body.get("takeover").and_then(|v| v.as_bool()).unwrap_or(false);
    let port = state.port;
    let base_url = format!("http://127.0.0.1:{port}/v1");
    let models_url = format!("http://127.0.0.1:{port}/v1/models");

    // Every model id the client may ask for has to be *recognised* by the Codex
    // core, otherwise it logs "replaced unavailable requested model with
    // provider default" and fires the request at a model that does not exist —
    // which is exactly the 「此模型不可用」 + request timed out the desktop shows.
    // Two independent declarations, so neither a missing network discovery nor
    // an older client can break it:
    //   1. `[model_providers.codex-atomic.models]` — a static list, no I/O.
    //   2. `model_catalog_url` + `features.api_key_model_discovery` — live list.
    let listing: Vec<(String, String)> = if selected_models.is_empty() {
        vec![(model.clone(), model.clone())]
    } else {
        selected_models.clone()
    };
    let mut models_table = String::new();
    for (id, label) in &listing {
        let name = if label.is_empty() { id.clone() } else { label.clone() };
        models_table.push_str(&format!(
            "\"{id}\" = {{ name = \"{name}\" }}\n"
        ));
    }

    let codex_home = config::codex_home();
    let _ = std::fs::create_dir_all(&codex_home);

    // 1) CLI profile, isolated from everything else.
    let profile_path = codex_home.join(format!("{profile_name}.config.toml"));
    let profile_backup = PathBuf::from(format!("{}.bak", profile_path.display()));
    if let Ok(orig) = std::fs::read_to_string(&profile_path) {
        if !orig.is_empty() && !profile_backup.exists() {
            let _ = std::fs::write(&profile_backup, orig);
        }
    }
    let profile_block = format!(
        "# Codex Atomic — generated by the standalone gateway\nmodel = \"{model}\"\nmodel_provider = \"codex-atomic\"\n\n[model_providers.codex-atomic]\nname = \"Codex Atomic\"\nbase_url = \"{base_url}\"\nwire_api = \"responses\"\nrequires_openai_auth = false\nexperimental_bearer_token = \"{key}\"\nmodel_catalog_url = \"{models_url}\"\n\n[model_providers.codex-atomic.models]\n{models_table}\n[features]\napi_key_model_discovery = true\n"
    );
    let _ = std::fs::write(&profile_path, profile_block);

    // 2) Model catalog — append, never replace.
    let config_path = codex_home.join("config.toml");
    let mut cfg = std::fs::read_to_string(&config_path).unwrap_or_default();
    let host_catalog = find_catalog_path(&cfg);
    let host_catalog_path = if host_catalog.is_empty() {
        None
    } else {
        let p = PathBuf::from(&host_catalog);
        Some(if p.is_absolute() {
            p
        } else {
            codex_home.join(p)
        })
    };
    let own_catalog_path = codex_home.join("codex-atomic-models.json");

    let mut target_catalog: Option<PathBuf> = host_catalog_path
        .clone()
        .filter(|p| p.exists())
        .or_else(|| own_catalog_path.exists().then(|| own_catalog_path.clone()));

    let mut merged_count = 0usize;
    let mut added: Vec<String> = vec![];

    if let Some(target) = target_catalog.clone() {
        if let Ok(text) = std::fs::read_to_string(&target) {
            if let Ok(raw_catalog) = serde_json::from_str::<Value>(&text) {
                let list = raw_catalog
                    .get("models")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let template = list
                    .iter()
                    .find(|m| !util::get_string(m, "slug").starts_with("codex-atomic/"))
                    .cloned();
                let kept: Vec<Value> = list
                    .iter()
                    .filter(|m| !util::get_string(m, "slug").starts_with("codex-atomic/"))
                    .cloned()
                    .collect();
                let ids: Vec<(String, String)> = if selected_models.is_empty() {
                    vec![(model.clone(), model.clone())]
                } else {
                    selected_models.clone()
                };
                let new_entries: Vec<Value> = ids
                    .iter()
                    .enumerate()
                    .map(|(i, (id, label))| entry_builder(template.as_ref(), label, id, i))
                    .collect();
                let mut next = kept.clone();
                next.extend(new_entries.iter().cloned());
                let mut catalog = raw_catalog.clone();
                catalog["models"] = Value::Array(next);
                let backup = PathBuf::from(format!("{}.bak-codex-atomic", target.display()));
                if !backup.exists() {
                    let _ = std::fs::write(
                        &backup,
                        serde_json::to_string_pretty(&json!({ "models": list }))
                            .unwrap_or_default(),
                    );
                }
                let _ = std::fs::write(
                    &target,
                    serde_json::to_string_pretty(&catalog).unwrap_or_default(),
                );
                merged_count = catalog
                    .get("models")
                    .and_then(|v| v.as_array())
                    .map(|a| a.len())
                    .unwrap_or(0);
                added = new_entries
                    .iter()
                    .map(|e| util::get_string(e, "slug"))
                    .collect();
            }
        }
    }

    if merged_count == 0 {
        let ids: Vec<(String, String)> = if selected_models.is_empty() {
            vec![(model.clone(), model.clone())]
        } else {
            selected_models.clone()
        };
        let entries: Vec<Value> = ids
            .iter()
            .enumerate()
            .map(|(i, (id, label))| entry_builder(None, label, id, i))
            .collect();
        let _ = std::fs::write(
            &own_catalog_path,
            serde_json::to_string_pretty(&json!({ "models": entries })).unwrap_or_default(),
        );
        target_catalog = Some(own_catalog_path.clone());
        merged_count = entries.len();
        added = entries
            .iter()
            .map(|e| util::get_string(e, "slug"))
            .collect();
        if host_catalog.is_empty() {
            cfg = set_top_key(&cfg, "model_catalog_json", "codex-atomic-models.json");
            let _ = std::fs::write(&config_path, cfg.clone());
        }
    }

    // 3) Provider table. This is NOT optional: catalog entries are addressed as
    // `codex-atomic/<model>`, and the desktop resolves that prefix against
    // `[model_providers.codex-atomic]`. Without the table every Atomic model
    // renders as "此模型不可用" and the request never leaves the app.
    let marker_start = "# >>> codex-atomic managed start >>>";
    let marker_end = "# <<< codex-atomic managed end <<<";
    let provider_block = format!(
        "{marker_start}\n[model_providers.codex-atomic]\nname = \"Codex Atomic\"\n# local gateway; without this table every Atomic model renders as 「此模型不可用」\nbase_url = \"{base_url}\"\nwire_api = \"responses\"\n# false: never borrow the ChatGPT login (a machine that is not signed in would\n# otherwise stall before the request is even sent)\nrequires_openai_auth = false\nexperimental_bearer_token = \"{key}\"\nmodel_catalog_url = \"{models_url}\"\n\n[model_providers.codex-atomic.models]\n{models_table}{marker_end}"
    );
    let config_backup = PathBuf::from(format!("{}.bak-codex-atomic", config_path.display()));
    if !config_backup.exists() {
        let _ = std::fs::write(&config_backup, cfg.clone());
    }
    let before = cfg.clone();
    cfg = upsert_block(&cfg, marker_start, marker_end, &provider_block);
    // Let the core discover our model ids instead of falling back to a builtin
    // default that the gateway does not serve.
    cfg = set_table_key(&cfg, "features", "api_key_model_discovery", "true");

    // 4) Optional takeover of the default provider.
    let mut took_over = false;
    if takeover {
        let catalog_name = target_catalog
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "codex-atomic-models.json".into());
        cfg = set_top_key(&cfg, "model", &format!("codex-atomic/{model}"));
        cfg = set_top_key(&cfg, "model_provider", "codex-atomic");
        cfg = set_top_key(&cfg, "model_catalog_json", &catalog_name);
        took_over = true;
    }
    if cfg != before || took_over {
        let _ = std::fs::write(&config_path, cfg.clone());
    }

    {
        let mut store = state.store.lock().unwrap();
        store.update(&json!({ "port": port, "baseUrl": base_url }));
    }

    json!({
        "ok": true,
        "mode": if took_over { "takeover" } else { "append" },
        "configPath": config_path.display().to_string(),
        "profilePath": profile_path.display().to_string(),
        "catalogPath": target_catalog.clone().map(|p| p.display().to_string()).unwrap_or_default(),
        "catalogCount": merged_count,
        "added": added,
        "tookOver": took_over,
        "backupCreated": target_catalog
            .as_ref()
            .map(|p| PathBuf::from(format!("{}.bak-codex-atomic", p.display())).exists())
            .unwrap_or(false),
        "providerId": "codex-atomic",
        "profileName": profile_name,
        "model": model,
        "baseUrl": base_url,
        "models": model_ids,
        "hint": if took_over {
            "已接管默认 provider，重启桌面端生效".to_string()
        } else {
            format!("已把 {} 个模型追加进现有列表（原有模型未动）；CLI 可用 codex -p {profile_name}", added.len())
        },
    })
}

pub fn new_state(port: u16, host: String, state_path: Option<PathBuf>) -> Shared {
    let store = StateStore::load(state_path, port);
    Arc::new(AppState {
        store: Mutex::new(store),
        sessions: Arc::new(tokio::sync::Mutex::new(SessionManager::new())),
        ui_token: util::random_hex(16),
        client: build_client(),
        port,
        host,
        started_at: std::time::Instant::now(),
    })
}
