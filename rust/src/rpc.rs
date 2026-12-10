//! Codex Cloud "aeon_child" RPC client: unary calls over the JSON gRPC bridge,
//! plus the NDJSON `ThreadService/Attach` stream.

use crate::auth::Cred;
use crate::config;
use crate::util;
use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct RpcError {
    pub message: String,
    pub http: u16,
    pub code: Option<i64>,
    pub sign_in: bool,
    pub body: Value,
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for RpcError {}

impl RpcError {
    fn plain(message: impl Into<String>) -> Self {
        RpcError {
            message: message.into(),
            http: 0,
            code: None,
            sign_in: false,
            body: Value::Null,
        }
    }
}

pub type RpcResult<T> = Result<T, RpcError>;

pub fn build_headers(cred: &Cred, accept: &str) -> RpcResult<reqwest::header::HeaderMap> {
    use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
    if cred.access_token.is_empty() {
        return Err(RpcError {
            message: "Codex Atomic is not signed in (missing ChatGPT access_token)".into(),
            http: 401,
            code: None,
            sign_in: true,
            body: Value::Null,
        });
    }
    let mut h = HeaderMap::new();
    let mut put = |k: &str, v: &str| {
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            h.insert(name, val);
        }
    };
    put("Content-Type", "application/json");
    put("Accept", accept);
    put("Authorization", &format!("Bearer {}", cred.access_token));
    put("X-OpenAI-Product-Sku", config::CODEX_PRODUCT_SKU);
    put("originator", config::CODEX_ORIGINATOR);
    put("User-Agent", config::CODEX_USER_AGENT);
    if !cred.account_id.is_empty() {
        put("ChatGPT-Account-Id", &cred.account_id);
    }
    Ok(h)
}

/// `POST /grpc` with `{ "method": ..., "request": ... }`.
pub async fn call_unary(
    client: &reqwest::Client,
    method: &str,
    request: Value,
    cred: &Cred,
) -> RpcResult<Value> {
    let headers = build_headers(cred, "application/json")?;
    let body = json!({ "method": method, "request": request });
    // Transport-level failures (connection reset / TLS EOF, common on flaky or
    // proxied links) are retried a couple of times before surfacing; HTTP error
    // statuses are NOT retried here.
    let mut sent = None;
    let mut last_err: Option<reqwest::Error> = None;
    for attempt in 0..3u32 {
        match client
            .post(config::ASB_GRPC_URL)
            .headers(headers.clone())
            .json(&body)
            .timeout(Duration::from_secs(120))
            .send()
            .await
        {
            Ok(r) => {
                sent = Some(r);
                break;
            }
            Err(e) => {
                last_err = Some(e);
                if attempt < 2 {
                    tokio::time::sleep(Duration::from_millis(400 * (attempt as u64 + 1))).await;
                }
            }
        }
    }
    let res = sent.ok_or_else(|| {
        let e = last_err.unwrap();
        RpcError {
            message: format!("ASB {method} request failed: {}", if crate::engine::is_raw_debug() { format!("{e:?}") } else { e.to_string() }),
            http: 0,
            code: None,
            sign_in: false,
            body: Value::Null,
        }
    })?;

    let status = res.status().as_u16();
    let text = res.text().await.unwrap_or_default();
    let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);

    if !(200..300).contains(&status) {
        let msg = parsed
            .get("message")
            .and_then(|v| v.as_str())
            .or_else(|| parsed.get("detail").and_then(|v| v.as_str()))
            .or_else(|| {
                parsed
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(|v| v.as_str())
            })
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                if text.is_empty() {
                    format!("HTTP {status}")
                } else {
                    text.chars().take(300).collect()
                }
            });
        return Err(RpcError {
            message: format!("ASB {method} failed (HTTP {status}): {msg}"),
            http: status,
            code: parsed.get("code").and_then(|v| v.as_i64()),
            sign_in: status == 401,
            body: if parsed.is_null() {
                Value::String(text)
            } else {
                parsed
            },
        });
    }

    if parsed.get("code").is_some()
        && parsed.get("message").is_some()
        && parsed.get("thread").is_none()
        && parsed.get("data").is_none()
    {
        return Err(RpcError {
            message: format!(
                "ASB {method} RPC error ({}): {}",
                parsed.get("code").and_then(|v| v.as_i64()).unwrap_or(0),
                parsed.get("message").and_then(|v| v.as_str()).unwrap_or("")
            ),
            http: status,
            code: parsed.get("code").and_then(|v| v.as_i64()),
            sign_in: false,
            body: parsed,
        });
    }

    Ok(if parsed.is_null() { json!({}) } else { parsed })
}

pub async fn list_live_models(client: &reqwest::Client, cred: &Cred) -> RpcResult<Vec<Value>> {
    let res = call_unary(client, config::rpc::LIST_MODELS, json!({ "limit": 100 }), cred).await?;
    let values = res
        .get("data")
        .and_then(|d| d.get("values"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if values.is_empty() {
        return Ok(vec![]);
    }
    let defaults = config::default_models();
    let mut out = Vec::new();
    for m in values {
        let hidden = m.get("hidden").and_then(|v| v.as_bool()).unwrap_or(false);
        if hidden {
            continue;
        }
        let id = {
            let a = util::get_string(&m, "id");
            if a.is_empty() {
                util::get_string(&m, "model")
            } else {
                a
            }
        };
        if id.is_empty() {
            continue;
        }
        let fallback = defaults.iter().find(|d| d.id == id).cloned();
        let display_name = {
            let a = util::get_string(&m, "displayName");
            if a.is_empty() {
                fallback
                    .as_ref()
                    .map(|f| f.display_name.clone())
                    .unwrap_or_else(|| id.clone())
            } else {
                a
            }
        };
        let efforts: Vec<String> = m
            .get("supportedReasoningEfforts")
            .and_then(|v| v.get("values"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|e| e.get("reasoningEffort").and_then(|v| v.as_str()))
                    .map(|s| s.to_string())
                    .collect()
            })
            .filter(|v: &Vec<String>| !v.is_empty())
            .or_else(|| fallback.as_ref().map(|f| f.efforts.clone()))
            .unwrap_or_else(|| {
                vec!["low".into(), "medium".into(), "high".into(), "xhigh".into(), "max".into()]
            });
        let modalities = m
            .get("inputModalities")
            .and_then(|v| v.get("values"))
            .and_then(|v| v.as_array());
        let image = match modalities {
            Some(list) => list.iter().any(|x| {
                x.as_str()
                    .map(|s| s.to_uppercase().contains("IMAGE"))
                    .unwrap_or(false)
            }),
            None => fallback.as_ref().map(|f| f.image).unwrap_or(true),
        };
        let mut tiers: Vec<String> = Vec::new();
        for key in ["additionalSpeedTiers", "serviceTiers"] {
            if let Some(arr) = m.get(key).and_then(|v| v.get("values")).and_then(|v| v.as_array()) {
                for t in arr {
                    let raw = t
                        .get("id")
                        .and_then(|v| v.as_str())
                        .or_else(|| t.as_str())
                        .unwrap_or("");
                    if let Some(norm) = config::normalize_service_tier(Some(raw), None) {
                        if !tiers.contains(&norm) {
                            tiers.push(norm);
                        }
                    }
                }
            }
        }
        if tiers.is_empty() {
            tiers.push("fast".into());
        }
        let family = id
            .strip_prefix("gpt-")
            .map(|rest| {
                rest.chars()
                    .take_while(|c| c.is_ascii_digit() || *c == '.')
                    .collect::<String>()
            })
            .filter(|s| !s.is_empty())
            .or_else(|| fallback.as_ref().map(|f| f.family.clone()))
            .unwrap_or_else(|| "other".into());

        out.push(json!({
            "id": id,
            "displayName": display_name,
            "name": format!("{}{}", config::DISPLAY_PREFIX, display_name),
            "description": util::get_string(&m, "description"),
            "context": fallback.as_ref().map(|f| f.context).unwrap_or(272_000),
            "output": fallback.as_ref().map(|f| f.output).unwrap_or(128_000),
            "efforts": efforts,
            "defaultEffort": config::normalize_effort(
                Some(&util::get_string(&m, "defaultReasoningEffort")),
                fallback.as_ref().map(|f| f.default_effort.as_str()).unwrap_or("medium"),
            ),
            "serviceTiers": tiers,
            "family": family,
            "latest": fallback.as_ref().map(|f| f.latest).unwrap_or(false),
            "image": image,
        }));
    }
    Ok(out)
}

pub async fn read_rate_limits(client: &reqwest::Client, cred: &Cred) -> RpcResult<Option<Value>> {
    let res = call_unary(client, config::rpc::READ_RATE_LIMITS, json!({}), cred).await?;
    let rl = res.get("rateLimits").cloned().or_else(|| {
        res.get("rateLimitsByLimitId")
            .and_then(|v| v.get("values"))
            .and_then(|v| v.get("codex"))
            .cloned()
    });
    Ok(rl.filter(|v| !v.is_null()))
}

pub async fn read_wham_usage(client: &reqwest::Client, cred: &Cred) -> Option<Value> {
    let mut req = client
        .get(config::CHATGPT_WHAM_USAGE_URL)
        .header("Accept", "application/json")
        .header("Authorization", format!("Bearer {}", cred.access_token))
        .header("originator", config::CODEX_ORIGINATOR)
        .header("User-Agent", config::CODEX_USER_AGENT)
        .timeout(Duration::from_secs(30));
    if !cred.account_id.is_empty() {
        req = req.header("ChatGPT-Account-Id", &cred.account_id);
    }
    let res = req.send().await.ok()?;
    if !res.status().is_success() {
        return None;
    }
    res.json::<Value>().await.ok()
}

pub struct PrewarmOptions {
    pub model: String,
    pub service_tier: Option<String>,
    pub developer_instructions: Option<String>,
    pub base_instructions: Option<String>,
    pub dynamic_tools: Vec<Value>,
    pub sandbox: Option<String>,
    pub approval_policy: Option<String>,
    pub disable_apps: bool,
    pub ephemeral: bool,
    pub thread_source: String,
    /// Console-adjustable context window; forwarded as config.model_context_window
    /// so the limit actually reaches the upstream session (not just the catalog).
    pub context_window: Option<i64>,
}

impl Default for PrewarmOptions {
    fn default() -> Self {
        PrewarmOptions {
            model: "gpt-6.2-sol".into(),
            service_tier: None,
            developer_instructions: None,
            base_instructions: None,
            dynamic_tools: vec![],
            sandbox: Some("SANDBOX_MODE_DANGER_FULL_ACCESS".into()),
            approval_policy: Some("ASK_FOR_APPROVAL_STRING_NEVER".into()),
            disable_apps: true,
            ephemeral: true,
            thread_source: "aeon_child".into(),
            context_window: None,
        }
    }
}

pub struct PrewarmResult {
    pub thread_id: String,
    pub thread: Value,
    /// `Some(None)` means the server explicitly answered "no tier".
    pub applied_service_tier: Option<Option<String>>,
    pub raw: Value,
}

pub async fn prewarm(
    client: &reqwest::Client,
    cred: &Cred,
    opts: PrewarmOptions,
) -> RpcResult<PrewarmResult> {
    let mut req = json!({
        "ephemeral": opts.ephemeral,
        "threadSource": opts.thread_source,
        "model": opts.model,
        "deferredEnvironment": true,
        "enableTokenUsageProjection": true,
    });
    if let Some(tier) = opts.service_tier.clone() {
        req["serviceTier"] = json!({ "string": tier });
    }
    if let Some(sandbox) = opts.sandbox.clone() {
        req["sandbox"] = json!(sandbox);
    }
    if let Some(policy) = opts.approval_policy.clone() {
        req["approvalPolicy"] = json!({ "string": policy });
    }
    let mut cfg = json!({});
    if opts.disable_apps {
        cfg["features"] = json!({ "flags": { "apps": false } });
    }
    if let Some(w) = opts.context_window.filter(|w| *w > 0) {
        // Upstream caps per model; 1.05M is the observed ceiling for sol family.
        cfg["model_context_window"] = json!(w.min(1_050_000));
    }
    if !cfg.as_object().map(|o| o.is_empty()).unwrap_or(true) {
        req["config"] = cfg;
    }
    if !opts.dynamic_tools.is_empty() {
        req["dynamicTools"] = json!({ "values": opts.dynamic_tools });
    }
    if let Some(dev) = opts.developer_instructions.clone() {
        req["developerInstructions"] = json!(dev);
    }
    if let Some(base) = opts.base_instructions.clone() {
        req["baseInstructions"] = json!(base);
    }

    let res = call_unary(client, config::rpc::PREWARM, req, cred).await?;
    let thread_id = res
        .get("thread")
        .and_then(|t| t.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if thread_id.is_empty() {
        return Err(RpcError {
            message: "ASB ThreadService/Prewarm returned no thread.id".into(),
            http: 0,
            code: None,
            sign_in: false,
            body: res,
        });
    }
    let mut applied = Some(opts.service_tier.clone());
    if let Some(tier_obj) = res.get("serviceTier").filter(|v| v.is_object()) {
        if let Some(s) = tier_obj.get("string").and_then(|v| v.as_str()) {
            if !s.trim().is_empty() {
                applied = Some(config::normalize_service_tier(Some(s), None));
            }
        } else if tier_obj.get("null").is_some() {
            applied = Some(None);
        }
    }
    Ok(PrewarmResult {
        thread_id,
        thread: res.get("thread").cloned().unwrap_or(Value::Null),
        applied_service_tier: applied,
        raw: res,
    })
}

pub async fn resume_thread(
    client: &reqwest::Client,
    cred: &Cred,
    thread_id: &str,
) -> RpcResult<Value> {
    call_unary(
        client,
        config::rpc::RESUME,
        json!({ "threadId": thread_id, "wait": true, "sharedAccess": false }),
        cred,
    )
    .await
}

pub async fn interrupt_turn(client: &reqwest::Client, cred: &Cred, thread_id: &str, turn_id: &str) {
    if thread_id.is_empty() || turn_id.is_empty() {
        return;
    }
    let _ = call_unary(
        client,
        config::rpc::INTERRUPT_TURN,
        json!({ "threadId": thread_id, "turnId": turn_id }),
        cred,
    )
    .await;
}

pub struct AddUserMessage<'a> {
    pub thread_id: &'a str,
    pub client_user_message_id: String,
    pub model: &'a str,
    pub effort: &'a str,
    pub input: Vec<Value>,
    pub service_tier: Option<String>,
    pub reasoning_summary: bool,
    pub developer_instructions: Option<String>,
    pub output_schema: Option<Value>,
}

pub async fn add_user_message(
    client: &reqwest::Client,
    cred: &Cred,
    req: AddUserMessage<'_>,
) -> RpcResult<Value> {
    let mut body = json!({
        "threadId": req.thread_id,
        "clientUserMessageId": req.client_user_message_id,
        "model": req.model,
        "effort": req.effort,
        "input": { "values": req.input },
    });
    if let Some(tier) = req.service_tier.clone() {
        body["serviceTier"] = json!({ "string": tier });
    }
    if req.reasoning_summary {
        body["summary"] = json!({ "string": "REASONING_SUMMARY_STRING_AUTO" });
    }
    if let Some(dev) = req.developer_instructions.clone() {
        body["developerInstructions"] = json!(dev);
    }
    if let Some(schema) = req.output_schema.clone() {
        body["outputSchema"] = schema;
    }
    call_unary(client, config::rpc::ADD_USER_MESSAGE, body, cred).await
}

pub fn extract_server_request_id(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Object(o)) => {
            if let Some(s) = o.get("string").and_then(|v| v.as_str()) {
                return s.to_string();
            }
            if let Some(i) = o.get("integer") {
                return util::as_string_loose(Some(i));
            }
            String::new()
        }
        _ => String::new(),
    }
}

pub fn sanitize_tool_call_id(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return format!("call_{}", util::random_hex(12));
    }
    let cleaned: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(128)
        .collect();
    if cleaned.is_empty() {
        format!("call_{}", util::random_hex(12))
    } else {
        cleaned
    }
}

/// Turn arbitrary client tool output into the cloud's `contentItems` shape.
pub fn normalize_tool_output_items(content: &Value) -> Vec<Value> {
    let mut items: Vec<Value> = Vec::new();
    match content {
        Value::String(s) => items.push(json!({ "inputText": { "text": s } })),
        Value::Array(parts) => {
            let mut texts: Vec<String> = Vec::new();
            for part in parts {
                match part {
                    Value::String(s) => texts.push(s.clone()),
                    Value::Object(o) => {
                        let ty = o.get("type").and_then(|v| v.as_str()).unwrap_or("");
                        if let Some(t) = o.get("text").and_then(|v| v.as_str()) {
                            if ty.is_empty()
                                || ty == "text"
                                || ty == "input_text"
                                || ty == "output_text"
                            {
                                texts.push(t.to_string());
                                continue;
                            }
                        }
                        if ty == "image_url" {
                            if let Some(url) = image_url_of(o.get("image_url")) {
                                items.push(json!({ "inputImage": { "imageUrl": url } }));
                                continue;
                            }
                        }
                        if ty == "input_image" {
                            if let Some(url) = image_url_of(o.get("image_url")) {
                                items.push(json!({ "inputImage": { "imageUrl": url } }));
                                continue;
                            }
                        }
                        if ty == "image" {
                            let src = o.get("source");
                            let st = src
                                .and_then(|s| s.get("type"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            if st == "base64" {
                                let mt = src
                                    .and_then(|s| s.get("media_type"))
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("image/png");
                                let data = src
                                    .and_then(|s| s.get("data"))
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                if !data.is_empty() {
                                    items.push(json!({ "inputImage": { "imageUrl": format!("data:{mt};base64,{data}") } }));
                                    continue;
                                }
                            }
                        }
                        texts.push(part.to_string());
                    }
                    _ => texts.push(part.to_string()),
                }
            }
            if !texts.is_empty() {
                items.insert(0, json!({ "inputText": { "text": texts.join("\n") } }));
            }
        }
        Value::Null => {}
        other => items.push(json!({ "inputText": { "text": other.to_string() } })),
    }
    if items.is_empty() {
        items.push(json!({ "inputText": { "text": "" } }));
    }
    items
}

fn image_url_of(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Object(o)) => o.get("url").and_then(|v| v.as_str()).map(|s| s.to_string()),
        _ => None,
    }
}

pub async fn respond_dynamic_tool_call(
    client: &reqwest::Client,
    cred: &Cred,
    thread_id: &str,
    request_id: &str,
    content: &Value,
    success: bool,
) -> RpcResult<Value> {
    call_unary(
        client,
        config::rpc::RESPOND_SERVER_REQUEST,
        json!({
            "threadId": thread_id,
            "requestId": request_id,
            "result": {
                "dynamicToolCallResponse": {
                    "contentItems": { "values": normalize_tool_output_items(content) },
                    "success": success,
                }
            }
        }),
        cred,
    )
    .await
}

pub async fn reject_server_request(
    client: &reqwest::Client,
    cred: &Cred,
    thread_id: &str,
    request_id: &str,
    message: &str,
) {
    if thread_id.is_empty() || request_id.is_empty() {
        return;
    }
    let _ = call_unary(
        client,
        config::rpc::RESPOND_SERVER_REQUEST,
        json!({
            "threadId": thread_id,
            "requestId": request_id,
            "error": { "code": -32601, "message": message }
        }),
        cred,
    )
    .await;
}

pub struct AttachStream {
    pub status: u16,
    pub content_type: String,
    pub stream: std::pin::Pin<Box<dyn Stream<Item = Result<Bytes, reqwest::Error>> + Send>>,
}

pub async fn open_attach(
    client: &reqwest::Client,
    cred: &Cred,
    thread_id: &str,
) -> RpcResult<AttachStream> {
    let headers = build_headers(cred, "application/x-ndjson")?;
    let payload = json!({ "method": config::rpc::ATTACH, "request": { "threadId": thread_id } }).to_string();
    let mut sent = None;
    let mut last_err: Option<reqwest::Error> = None;
    for attempt in 0..3u32 {
        match client
            .post(config::ASB_GRPC_URL)
            .headers(headers.clone())
            .body(payload.clone())
            .send()
            .await
        {
            Ok(r) => {
                sent = Some(r);
                break;
            }
            Err(e) => {
                last_err = Some(e);
                if attempt < 2 {
                    tokio::time::sleep(Duration::from_millis(400 * (attempt as u64 + 1))).await;
                }
            }
        }
    }
    let res = sent.ok_or_else(|| RpcError::plain(format!("ASB ThreadService/Attach request failed: {}", last_err.unwrap())))?;

    let status = res.status().as_u16();
    let content_type = res
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_lowercase();

    if !(200..300).contains(&status) {
        let text = res.text().await.unwrap_or_default();
        return Err(RpcError {
            message: format!(
                "ASB ThreadService/Attach failed (HTTP {status}): {}",
                text.chars().take(300).collect::<String>()
            ),
            http: status,
            code: None,
            sign_in: status == 401,
            body: Value::String(text),
        });
    }
    if content_type != "application/x-ndjson" {
        return Err(RpcError {
            message: format!(
                "ASB ThreadService/Attach expected application/x-ndjson, got {}",
                if content_type.is_empty() {
                    "empty"
                } else {
                    &content_type
                }
            ),
            http: status,
            code: None,
            sign_in: false,
            body: Value::Null,
        });
    }

    Ok(AttachStream {
        status,
        content_type,
        stream: Box::pin(res.bytes_stream()),
    })
}

/// Decode an `application/x-ndjson` byte stream into JSON envelopes.
pub fn ndjson_envelopes(
    stream: AttachStream,
) -> impl Stream<Item = RpcResult<Value>> + Send {
    async_stream::stream! {
        // A generated image arrives as ONE NDJSON line carrying its base64
        // payload (routinely >4MB). The old 4MB cap killed every image turn
        // mid-stream. Keep it generous and overridable, like the body cap.
        let max_line: usize = std::env::var("CODEX_ATOMIC_MAX_LINE_MB")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|v| *v > 0)
            .unwrap_or(512)
            * 1024
            * 1024;
        let mut buf: Vec<u8> = Vec::new();
        let mut inner = stream.stream;
        while let Some(chunk) = inner.next().await {
            match chunk {
                Ok(bytes) => {
                    buf.extend_from_slice(&bytes);
                    if buf.len() > max_line {
                        yield Err(RpcError::plain(format!(
                            "ASB NDJSON line exceeded {max_line} bytes"
                        )));
                        return;
                    }
                    loop {
                        let Some(pos) = buf.iter().position(|b| *b == b'\n') else { break };
                        let line: Vec<u8> = buf.drain(..=pos).collect();
                        let text = String::from_utf8_lossy(&line).trim().to_string();
                        if text.is_empty() {
                            continue;
                        }
                        match serde_json::from_str::<Value>(&text) {
                            Ok(v) => yield Ok(v),
                            Err(e) => {
                                yield Err(RpcError::plain(format!("ASB NDJSON parse error: {e}")));
                                return;
                            }
                        }
                    }
                }
                Err(e) => {
                    yield Err(RpcError::plain(format!("ASB stream read error: {e}")));
                    return;
                }
            }
        }
        let tail = String::from_utf8_lossy(&buf).trim().to_string();
        if !tail.is_empty() {
            match serde_json::from_str::<Value>(&tail) {
                Ok(v) => yield Ok(v),
                Err(e) => yield Err(RpcError::plain(format!("ASB NDJSON parse error: {e}"))),
            }
        }
    }
}
