//! Turn execution: prewarm/attach/add-user-message, NDJSON pumping, native
//! dynamic-tool-call parking and resumption, plus usage accounting.

use crate::auth::Cred;
use crate::rpc::{self, AttachStream, RpcError};
use crate::session::{self, SharedSessions};
use crate::translate::{Parsed, ToolKind, ToolMeta};
use crate::util;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_stream::wrappers::UnboundedReceiverStream;

#[derive(Clone, Debug, Default)]
pub struct Usage {
    pub input_tokens: i64,
    pub cached_input_tokens: i64,
    pub cache_write_input_tokens: i64,
    pub output_tokens: i64,
    pub reasoning_output_tokens: i64,
    pub total_tokens: i64,
}

impl Usage {
    pub fn to_json(&self) -> Value {
        json!({
            "inputTokens": self.input_tokens,
            "cachedInputTokens": self.cached_input_tokens,
            "cacheWriteInputTokens": self.cache_write_input_tokens,
            "outputTokens": self.output_tokens,
            "reasoningOutputTokens": self.reasoning_output_tokens,
            "totalTokens": if self.total_tokens > 0 { self.total_tokens } else { self.input_tokens + self.output_tokens },
        })
    }

    fn from_last(last: &Value) -> Usage {
        let g = |k: &str| util::num_i64_field(last, k);
        let input = g("inputTokens");
        let output = g("outputTokens");
        let total = {
            let t = g("totalTokens");
            if t > 0 {
                t
            } else {
                input + output
            }
        };
        Usage {
            input_tokens: input,
            cached_input_tokens: g("cachedInputTokens"),
            cache_write_input_tokens: g("cacheWriteInputTokens"),
            output_tokens: output,
            reasoning_output_tokens: g("reasoningOutputTokens"),
            total_tokens: total,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ToolCallEvent {
    pub index: usize,
    pub call_id: String,
    pub request_id: String,
    pub name: String,
    pub namespace: String,
    pub arguments_obj: Value,
    pub arguments_json: String,
    pub tool_meta: HashMap<String, ToolMeta>,
    pub thread_id: String,
    pub turn_id: String,
    pub kind: ToolKind,
    pub custom_input: String,
}

#[derive(Clone, Debug)]
pub enum Event {
    ThreadReady {
        thread_id: String,
        reused: bool,
        resumed_tool_turn: bool,
        prewarm_ms: u128,
        requested: Option<String>,
        applied: Option<Option<String>>,
    },
    Attached {
        thread_id: String,
    },
    Admitted {
        thread_id: String,
        turn_id: String,
        admission_outcome: String,
        owner_cluster: String,
        client_user_message_id: String,
    },
    TextDelta(String),
    ReasoningDelta(String),
    ReasoningSummaryPartAdded {
        item_id: String,
        summary_index: i64,
    },
    ToolCall(ToolCallEvent),
    AgentMessageCompleted {
        item_id: String,
        text: String,
        phase: Value,
    },
    ImageGeneration {
        item_id: String,
        result: String,
        revised_prompt: String,
    },
    TokenUsage(Usage),
    TurnStarted {
        thread_id: String,
        turn_id: String,
        turn: Value,
    },
    ModelRerouted {
        from: String,
        to: String,
        reason: String,
    },
    TurnCompleted {
        thread_id: String,
        turn_id: String,
        status: String,
        stop_reason: String,
        tool_calls: usize,
        duration_ms: u128,
        error: Option<String>,
        usage: Option<Usage>,
        effective_model: String,
        applied: Option<String>,
    },
    Error {
        message: String,
        raw: Value,
    },
    RawFrame(Value),
}

impl Event {
    pub fn to_json(&self) -> Value {
        match self {
            Event::ThreadReady {
                thread_id,
                reused,
                resumed_tool_turn,
                prewarm_ms,
                requested,
                applied,
            } => {
                let mut v = json!({
                    "type": "thread_ready",
                    "threadId": thread_id,
                    "reused": reused,
                    "resumedToolTurn": resumed_tool_turn,
                    "prewarmMs": *prewarm_ms as u64,
                    "requestedServiceTier": requested.clone().unwrap_or_default(),
                });
                if let Some(applied) = applied {
                    v["appliedServiceTier"] = match applied {
                        Some(s) => json!(s),
                        None => Value::Null,
                    };
                }
                v
            }
            Event::Attached { thread_id } => json!({ "type": "attached", "threadId": thread_id }),
            Event::Admitted {
                thread_id,
                turn_id,
                admission_outcome,
                owner_cluster,
                client_user_message_id,
            } => json!({
                "type": "admitted",
                "threadId": thread_id,
                "turnId": turn_id,
                "admissionOutcome": admission_outcome,
                "ownerCluster": owner_cluster,
                "clientUserMessageId": client_user_message_id,
            }),
            Event::TextDelta(d) => json!({ "type": "text_delta", "delta": d }),
            Event::ReasoningDelta(d) => json!({ "type": "reasoning_delta", "delta": d }),
            Event::ReasoningSummaryPartAdded {
                item_id,
                summary_index,
            } => json!({
                "type": "reasoning_summary_part_added",
                "itemId": item_id,
                "summaryIndex": summary_index,
            }),
            Event::ToolCall(tc) => json!({
                "type": "tool_call",
                "index": tc.index,
                "callId": tc.call_id,
                "requestId": tc.request_id,
                "name": tc.name,
                "namespace": tc.namespace,
                "argumentsObj": tc.arguments_obj,
                "argumentsJson": tc.arguments_json,
                "threadId": tc.thread_id,
                "turnId": tc.turn_id,
            }),
            Event::AgentMessageCompleted { item_id, text, phase } => json!({
                "type": "agent_message_completed",
                "itemId": item_id,
                "text": text,
                "phase": phase,
            }),
            Event::TokenUsage(u) => json!({ "type": "token_usage", "usage": u.to_json() }),
            Event::TurnStarted {
                thread_id,
                turn_id,
                turn,
            } => json!({
                "type": "turn_started",
                "threadId": thread_id,
                "turnId": turn_id,
                "turn": turn,
            }),
            Event::ModelRerouted { from, to, reason } => json!({
                "type": "model_rerouted",
                "fromModel": from,
                "toModel": to,
                "reason": reason,
            }),
            Event::TurnCompleted {
                thread_id,
                turn_id,
                status,
                stop_reason,
                tool_calls,
                duration_ms,
                error,
                usage,
                effective_model,
                applied,
            } => json!({
                "type": "turn_completed",
                "threadId": thread_id,
                "turnId": turn_id,
                "status": status,
                "stopReason": stop_reason,
                "toolCallCount": tool_calls,
                "durationMs": *duration_ms as u64,
                "error": error,
                "usage": usage.as_ref().map(|u| u.to_json()),
                "effectiveModel": effective_model,
                "serviceTier": applied,
            }),
            Event::Error { message, raw } => {
                json!({ "type": "error", "message": message, "raw": raw })
            }
            Event::ImageGeneration {
                item_id,
                result,
                revised_prompt,
            } => json!({
                "type": "image_generation_completed",
                "itemId": item_id,
                "result": result,
                "revisedPrompt": revised_prompt,
            }),
            Event::RawFrame(v) => v.clone(),
        }
    }
}

pub struct EngineCtx {
    pub client: reqwest::Client,
    pub sessions: SharedSessions,
    pub cred: Arc<Cred>,
    pub warm_pool: bool,
}

struct PumpCtx<'a> {
    client: &'a reqwest::Client,
    cred: &'a Cred,
    sessions: &'a SharedSessions,
    thread_id: String,
    model: String,
    applied: Option<Option<String>>,
    answered_request_ids: HashSet<String>,
    tool_meta: HashMap<String, ToolMeta>,
    settle_ms: u64,
    started_at: u128,
}

struct PumpOutcome {
    parked: bool,
    completed: bool,
    usage: Option<Usage>,
    effective_model: String,
    turn_id: String,
}

/// Walk an attached NDJSON stream, forwarding normalized events and parking the
/// turn as soon as the model asks for client tools.
async fn pump_attach(
    ctx: &mut PumpCtx<'_>,
    attach: AttachStream,
    sink: &mpsc::UnboundedSender<Event>,
    mut turn_id: String,
) -> Result<PumpOutcome, RpcError> {
    let mut envelopes = Box::pin(rpc::ndjson_envelopes(attach));
    let mut usage: Option<Usage> = None;
    let mut rerouted: Option<String> = None;
    let mut completed = false;
    let mut parked = false;
    let mut collected: Vec<ToolCallEvent> = vec![];
    let mut seen_new_req: HashSet<String> = HashSet::new();
    let mut settle_deadline: Option<tokio::time::Instant> = None;
    // After the turn completes we linger briefly so the trailing
    // `threadTokenUsageUpdated` frame isn't lost.
    let mut grace_deadline: Option<tokio::time::Instant> = None;
    let mut sink_open = true;

    macro_rules! emit {
        ($ev:expr) => {{
            if sink_open && sink.send($ev).is_err() {
                sink_open = false;
            }
            sink_open
        }};
    }

    loop {
        if completed {
            if usage.is_some() {
                break;
            }
            if grace_deadline
                .map(|d| tokio::time::Instant::now() >= d)
                .unwrap_or(true)
            {
                break;
            }
        }
        let wait_until = if completed { grace_deadline } else { settle_deadline };
        let next = match wait_until {
            Some(deadline) => match tokio::time::timeout_at(deadline, envelopes.next()).await {
                Ok(v) => v,
                Err(_) => {
                    if !completed {
                        parked = true;
                    }
                    break;
                }
            },
            None => envelopes.next().await,
        };
        let Some(item) = next else { break };
        let env = match item {
            Ok(v) => v,
            Err(e) => {
                if parked && !collected.is_empty() {
                    break;
                }
                return Err(e);
            }
        };

        if !sink_open {
            return Err(disconnected());
        }

        if is_raw_debug() {
            emit!(Event::RawFrame(
                json!({ "type": "raw_frame", "envelope": env })
            ));
        }

        if let Some(err) = env.get("error").filter(|v| v.is_object()) {
            let msg = err
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("ASB stream error")
                .to_string();
            return Err(RpcError {
                message: msg,
                http: 0,
                code: err.get("code").and_then(|v| v.as_i64()),
                sign_in: false,
                body: err.clone(),
            });
        }

        let result = env.get("result").cloned().unwrap_or(Value::Null);

        // --- Native server requests (dynamic tools) ---
        if let Some(sr) = result.get("serverRequest").filter(|v| v.is_object()) {
            if let Some(tc) = sr.get("itemToolCall") {
                let req_id = rpc::extract_server_request_id(tc.get("id"));
                if !req_id.is_empty()
                    && (ctx.answered_request_ids.contains(&req_id)
                        || seen_new_req.contains(&req_id))
                {
                    continue;
                }
                if !req_id.is_empty() {
                    seen_new_req.insert(req_id.clone());
                }
                let p = tc.get("params").cloned().unwrap_or(Value::Null);
                if let Some(t) = p.get("turnId").and_then(|v| v.as_str()) {
                    if turn_id.is_empty() {
                        turn_id = t.to_string();
                    }
                }
                let call_id = rpc::sanitize_tool_call_id(&util::get_string(&p, "callId"));
                let name = util::get_string(&p, "tool");
                let raw_args = p.get("arguments").cloned().unwrap_or(Value::Null);
                let (arguments_obj, arguments_json) = match &raw_args {
                    Value::String(s) => {
                        let parsed = serde_json::from_str::<Value>(s)
                            .ok()
                            .filter(|v| v.is_object())
                            .unwrap_or_else(|| json!({}));
                        (parsed, s.clone())
                    }
                    Value::Object(_) => (raw_args.clone(), raw_args.to_string()),
                    _ => (json!({}), "{}".into()),
                };
                let meta = ctx.tool_meta.clone();
                let mut ev = ToolCallEvent {
                    index: collected.len(),
                    call_id,
                    request_id: req_id,
                    name,
                    namespace: util::get_string(&p, "namespace"),
                    arguments_obj,
                    arguments_json,
                    tool_meta: meta,
                    thread_id: ctx.thread_id.clone(),
                    turn_id: {
                        let t = util::get_string(&p, "turnId");
                        if t.is_empty() {
                            turn_id.clone()
                        } else {
                            t
                        }
                    },
                    kind: ToolKind::Function,
                    custom_input: String::new(),
                };
                let (name, ns, kind, custom) =
                    crate::translate::resolve_client_tool_call(&ev, &ctx.tool_meta);
                ev.name = name;
                ev.namespace = ns;
                ev.kind = kind;
                ev.custom_input = custom;

                collected.push(ev.clone());
                if !emit!(Event::ToolCall(ev)) {
                    return Err(disconnected());
                }
                settle_deadline =
                    Some(tokio::time::Instant::now() + Duration::from_millis(ctx.settle_ms));
                continue;
            }

            // Anything else (approval prompts) must be refused or the cloud turn hangs.
            let other_key = sr
                .as_object()
                .and_then(|o| o.keys().next())
                .cloned()
                .unwrap_or_default();
            let other_req =
                rpc::extract_server_request_id(sr.get(&other_key).and_then(|v| v.get("id")));
            if !other_req.is_empty() && !ctx.answered_request_ids.contains(&other_req) {
                ctx.answered_request_ids.insert(other_req.clone());
                rpc::reject_server_request(
                    ctx.client,
                    ctx.cred,
                    &ctx.thread_id,
                    &other_req,
                    "Use the provided client dynamic tools instead of built-in cloud sandbox tools.",
                )
                .await;
            }
            continue;
        }

        let Some(notif) = result.get("notification").filter(|v| v.is_object()) else {
            continue;
        };

        if let Some(ep) = notif.get("error").and_then(|e| e.get("params")) {
            let msg = ep
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(|v| v.as_str())
                .or_else(|| ep.get("message").and_then(|v| v.as_str()))
                .unwrap_or("Cloud turn error")
                .to_string();
            let will_retry = ep
                .get("willRetry")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            emit!(Event::Error {
                message: msg.clone(),
                raw: ep.clone(),
            });
            if !will_retry {
                return Err(RpcError {
                    message: msg,
                    http: 0,
                    code: None,
                    sign_in: false,
                    body: ep.clone(),
                });
            }
            continue;
        }

        if let Some(p) = notif.get("turnStarted").and_then(|n| n.get("params")) {
            let tid = p
                .get("turn")
                .and_then(|t| t.get("id"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if turn_id.is_empty() && !tid.is_empty() {
                turn_id = tid.clone();
            }
            if !turn_id.is_empty() && !tid.is_empty() && tid != turn_id {
                continue;
            }
            emit!(Event::TurnStarted {
                thread_id: ctx.thread_id.clone(),
                turn_id: turn_id.clone(),
                turn: p.get("turn").cloned().unwrap_or(Value::Null),
            });
            continue;
        }

        if let Some(p) = notif.get("modelRerouted").and_then(|n| n.get("params")) {
            let ptid = util::get_string(p, "turnId");
            if !turn_id.is_empty() && !ptid.is_empty() && ptid != turn_id {
                continue;
            }
            let to = util::get_string(p, "toModel");
            if !to.is_empty() {
                rerouted = Some(to.clone());
            }
            emit!(Event::ModelRerouted {
                from: {
                    let f = util::get_string(p, "fromModel");
                    if f.is_empty() {
                        ctx.model.clone()
                    } else {
                        f
                    }
                },
                to,
                reason: util::get_string(p, "reason"),
            });
            continue;
        }

        if let Some(p) = notif
            .get("itemReasoningSummaryPartAdded")
            .and_then(|n| n.get("params"))
        {
            let ptid = util::get_string(p, "turnId");
            if !turn_id.is_empty() && !ptid.is_empty() && ptid != turn_id {
                continue;
            }
            emit!(Event::ReasoningSummaryPartAdded {
                item_id: util::get_string(p, "itemId"),
                summary_index: util::num_i64_field(p, "summaryIndex"),
            });
            continue;
        }

        if let Some(p) = notif
            .get("itemReasoningSummaryTextDelta")
            .and_then(|n| n.get("params"))
            .or_else(|| notif.get("itemReasoningTextDelta").and_then(|n| n.get("params")))
        {
            let ptid = util::get_string(p, "turnId");
            if !turn_id.is_empty() && !ptid.is_empty() && ptid != turn_id {
                continue;
            }
            if let Some(delta) = p.get("delta").and_then(|v| v.as_str()) {
                if !delta.is_empty() {
                    emit!(Event::ReasoningDelta(delta.to_string()));
                }
            }
            continue;
        }

        if let Some(p) = notif
            .get("itemAgentMessageDelta")
            .and_then(|n| n.get("params"))
        {
            let ptid = util::get_string(p, "turnId");
            if !turn_id.is_empty() && !ptid.is_empty() && ptid != turn_id {
                continue;
            }
            if let Some(delta) = p.get("delta").and_then(|v| v.as_str()) {
                if !delta.is_empty() {
                    emit!(Event::TextDelta(delta.to_string()));
                }
            }
            continue;
        }

        if let Some(p) = notif.get("itemCompleted").and_then(|n| n.get("params")) {
            let ptid = util::get_string(p, "turnId");
            if !turn_id.is_empty() && !ptid.is_empty() && ptid != turn_id {
                continue;
            }
            if let Some(msg) = p.get("item").and_then(|i| i.get("agentMessage")) {
                emit!(Event::AgentMessageCompleted {
                    item_id: util::get_string(msg, "id"),
                    text: util::get_string(msg, "text"),
                    phase: msg.get("phase").cloned().unwrap_or(Value::Null),
                });
            } else if let Some(ig) = p.get("item").and_then(|i| i.get("imageGeneration")) {
                // Native built-in image_gen results arrive as itemCompleted with
                // an imageGeneration payload; ignoring them made image turns
                // look empty/broken compared to the Node edition.
                let result = util::get_string(ig, "result");
                if !result.is_empty() {
                    emit!(Event::ImageGeneration {
                        item_id: util::get_string(ig, "id"),
                        result,
                        revised_prompt: util::get_string(ig, "revisedPrompt"),
                    });
                }
            }
            continue;
        }

        if let Some(p) = notif
            .get("threadTokenUsageUpdated")
            .and_then(|n| n.get("params"))
        {
            if let Some(last) = p
                .get("tokenUsage")
                .and_then(|t| t.get("last"))
                .filter(|v| v.is_object())
            {
                let u = Usage::from_last(last);
                usage = Some(u.clone());
                emit!(Event::TokenUsage(u));
            }
            continue;
        }

        if let Some(p) = notif.get("turnCompleted").and_then(|n| n.get("params")) {
            let tid = p
                .get("turn")
                .and_then(|t| t.get("id"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if !turn_id.is_empty() && !tid.is_empty() && tid != turn_id {
                continue;
            }
            completed = true;
            let turn_error = p
                .get("turn")
                .and_then(|t| t.get("error"))
                .and_then(|e| e.get("message"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let status = {
                let s = p
                    .get("turn")
                    .and_then(|t| t.get("status"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if s.is_empty() {
                    "TURN_STATUS_COMPLETED".to_string()
                } else {
                    s.to_string()
                }
            };
            let stop_reason = if collected.is_empty() { "stop" } else { "tool_calls" };
            let duration = p
                .get("turn")
                .and_then(|t| t.get("durationMs"))
                .map(|v| util::num_i64(Some(v)) as u64)
                .filter(|v| *v > 0)
                .unwrap_or_else(|| (util::now_ms() - ctx.started_at) as u64);
            emit!(Event::TurnCompleted {
                thread_id: ctx.thread_id.clone(),
                turn_id: if tid.is_empty() { turn_id.clone() } else { tid },
                status,
                stop_reason: stop_reason.into(),
                tool_calls: collected.len(),
                duration_ms: duration as u128,
                error: turn_error,
                usage: usage.clone(),
                effective_model: rerouted.clone().unwrap_or_else(|| ctx.model.clone()),
                applied: ctx.applied.clone().flatten(),
            });
            grace_deadline =
                Some(tokio::time::Instant::now() + Duration::from_millis(1200));
            if usage.is_some() {
                break;
            }
            continue;
        }
    }

    if parked && !collected.is_empty() && !completed {
        let calls: Vec<(String, String, String)> = collected
            .iter()
            .map(|c| (c.call_id.clone(), c.request_id.clone(), c.name.clone()))
            .collect();
        {
            let mut mgr = ctx.sessions.lock().await;
            mgr.register_pending(
                &ctx.cred.account_id,
                &ctx.thread_id,
                &turn_id,
                rerouted.as_deref().unwrap_or(&ctx.model),
                ctx.applied.clone(),
                &calls,
                &ctx.answered_request_ids,
                Some(ctx.tool_meta.clone()),
            );
        }
        emit!(Event::TurnCompleted {
            thread_id: ctx.thread_id.clone(),
            turn_id: turn_id.clone(),
            status: "TURN_STATUS_IN_PROGRESS".into(),
            stop_reason: "tool_calls".into(),
            tool_calls: collected.len(),
            duration_ms: util::now_ms() - ctx.started_at,
            error: None,
            usage: usage.clone(),
            effective_model: rerouted.clone().unwrap_or_else(|| ctx.model.clone()),
            applied: ctx.applied.clone().flatten(),
        });
        return Ok(PumpOutcome {
            parked: true,
            completed: false,
            usage,
            effective_model: rerouted.unwrap_or_else(|| ctx.model.clone()),
            turn_id,
        });
    }

    if !completed {
        emit!(Event::TurnCompleted {
            thread_id: ctx.thread_id.clone(),
            turn_id: turn_id.clone(),
            status: "TURN_STATUS_COMPLETED".into(),
            stop_reason: "stop".into(),
            tool_calls: collected.len(),
            duration_ms: util::now_ms() - ctx.started_at,
            error: None,
            usage: usage.clone(),
            effective_model: rerouted.clone().unwrap_or_else(|| ctx.model.clone()),
            applied: ctx.applied.clone().flatten(),
        });
    }

    Ok(PumpOutcome {
        parked: false,
        completed: true,
        usage,
        effective_model: rerouted.unwrap_or_else(|| ctx.model.clone()),
        turn_id,
    })
}

fn disconnected() -> RpcError {
    RpcError {
        message: "client disconnected".into(),
        http: 0,
        code: None,
        sign_in: false,
        body: Value::Null,
    }
}

/// `CODEX_ATOMIC_DEBUG=1` mirrors every raw upstream envelope into the event
/// stream (visible through the console's live test console).
pub fn is_raw_debug() -> bool {
    use std::sync::OnceLock;
    static FLAG: OnceLock<bool> = OnceLock::new();
    *FLAG.get_or_init(|| {
        std::env::var("CODEX_ATOMIC_DEBUG")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    })
}

struct TurnOutcome {
    parked: bool,
    admitted: bool,
    turn_id: String,
}

#[allow(clippy::too_many_arguments)]
async fn run_turn(
    ctx: &EngineCtx,
    parsed: &Parsed,
    thread_id: &str,
    reused: bool,
    applied: Option<Option<String>>,
    items: Vec<Value>,
    sink: &mpsc::UnboundedSender<Event>,
    is_conv_reuse: bool,
) -> Result<TurnOutcome, RpcError> {
    let started_at = util::now_ms();
    let attach = rpc::open_attach(&ctx.client, &ctx.cred, thread_id).await?;
    let client_user_message_id = util::new_uuid();

    let add = rpc::add_user_message(
        &ctx.client,
        &ctx.cred,
        rpc::AddUserMessage {
            thread_id,
            client_user_message_id: client_user_message_id.clone(),
            model: &parsed.model,
            effort: &parsed.effort,
            input: items,
            service_tier: parsed.service_tier.clone(),
            reasoning_summary: parsed.reasoning_summary,
            developer_instructions: parsed.developer_instructions.clone(),
            output_schema: parsed.output_schema.clone(),
        },
    )
    .await;

    let add = match add {
        Ok(v) => v,
        Err(e) => {
            if is_conv_reuse {
                return Ok(TurnOutcome {
                    parked: false,
                    admitted: false,
                    turn_id: String::new(),
                });
            }
            return Err(e);
        }
    };

    let turn_id = add
        .get("turn")
        .and_then(|t| t.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let _ = sink.send(Event::ThreadReady {
        thread_id: thread_id.to_string(),
        reused,
        resumed_tool_turn: false,
        prewarm_ms: util::now_ms() - started_at,
        requested: parsed.service_tier.clone(),
        applied: Some(applied.clone().flatten()),
    });
    let _ = sink.send(Event::Attached {
        thread_id: thread_id.to_string(),
    });
    let _ = sink.send(Event::Admitted {
        thread_id: thread_id.to_string(),
        turn_id: turn_id.clone(),
        admission_outcome: util::get_string(&add, "admissionOutcome"),
        owner_cluster: util::get_string(&add, "ownerCluster"),
        client_user_message_id,
    });

    let mut pump = PumpCtx {
        client: &ctx.client,
        cred: &ctx.cred,
        sessions: &ctx.sessions,
        thread_id: thread_id.to_string(),
        model: parsed.model.clone(),
        applied,
        answered_request_ids: HashSet::new(),
        tool_meta: parsed.tool_meta.clone(),
        settle_ms: 250,
        started_at,
    };

    let outcome = pump_attach(&mut pump, attach, sink, turn_id.clone()).await;
    match outcome {
        Ok(o) => Ok(TurnOutcome {
            parked: o.parked,
            admitted: true,
            turn_id: o.turn_id,
        }),
        Err(e) => {
            if !turn_id.is_empty() {
                rpc::interrupt_turn(&ctx.client, &ctx.cred, thread_id, &turn_id).await;
            }
            Err(e)
        }
    }
}

/// Public entry point: a stream of normalized events for one API call, plus the
/// response id that the caller must echo back as `previous_response_id`.
pub fn execute_stream(
    ctx: EngineCtx,
    parsed: Parsed,
) -> (UnboundedReceiverStream<Event>, String) {
    let (tx, rx) = mpsc::unbounded_channel::<Event>();
    let response_id = format!("resp_{}", util::random_hex(12));
    let rid = response_id.clone();
    let parsed = Arc::new(parsed);
    tokio::spawn(async move {
        if let Err(e) = drive(&ctx, &parsed, &tx, &rid).await {
            let _ = tx.send(Event::Error {
                message: e.message,
                raw: e.body,
            });
        }
    });
    (UnboundedReceiverStream::new(rx), response_id)
}

async fn drive(
    ctx: &EngineCtx,
    parsed: &Parsed,
    sink: &mpsc::UnboundedSender<Event>,
    response_id: &str,
) -> Result<(), RpcError> {
    let started_at = util::now_ms();

    // ---------- Path 1: resume a parked cloud turn with client tool results ----------
    if !parsed.tool_results.is_empty() {
        let call_ids: Vec<String> = parsed
            .tool_results
            .iter()
            .map(|r| r.call_id.clone())
            .collect();
        let matched = {
            let mgr = ctx.sessions.lock().await;
            mgr.match_pending(&ctx.cred.account_id, &call_ids)
        };
        if let Some(thread_id) = matched {
            let pending = {
                let mut mgr = ctx.sessions.lock().await;
                let p = mgr.pending_turns.get(&thread_id).cloned();
                if p.is_some() {
                    if let Some(entry) = mgr.pending_turns.get_mut(&thread_id) {
                        entry.in_flight = true;
                    }
                }
                p
            };
            if let Some(pending) = pending {
                match resume_with_tool_results(ctx, parsed, &pending, sink, started_at).await {
                    Ok(completed) => {
                        if completed {
                            let mut mgr = ctx.sessions.lock().await;
                            mgr.save_chain(response_id, &pending.thread_id, &parsed.model);
                        }
                        return Ok(());
                    }
                    Err(e) => {
                        let mut mgr = ctx.sessions.lock().await;
                        mgr.clear_pending_turn(&thread_id);
                        drop(mgr);
                        if parsed.input_items.is_empty() {
                            return Err(e);
                        }
                        // fall through to a stateless replay
                    }
                }
            }
        }
    }

    // ---------- Path 2: a normal turn ----------
    // `previous_response_id` is resolved inside acquire_thread (chain lookup),
    // so we always start from "no thread chosen yet".
    let mut thread_id: Option<String> = None;
    let mut reused = false;
    let mut applied: Option<Option<String>> = Some(parsed.service_tier.clone());
    let mut items = parsed.input_items.clone();
    let mut checked_out: Option<String> = None;

    if thread_id.is_none()
        && parsed.previous_response_id.is_empty()
        && parsed.conversation_prefix_hash.is_some()
        && parsed.latest_input_items.is_some()
    {
        let hash = parsed.conversation_prefix_hash.clone().unwrap();
        let conv = {
            let mut mgr = ctx.sessions.lock().await;
            mgr.checkout_conversation_thread(&ctx.cred.account_id, &hash)
        };
        if let Some(conv) = conv {
            checked_out = Some(hash);
            thread_id = Some(conv.thread_id.clone());
            reused = true;
            applied = conv.applied_service_tier.or(Some(parsed.service_tier.clone()));
            items = parsed.latest_input_items.clone().unwrap();
            let _ = rpc::resume_thread(&ctx.client, &ctx.cred, &conv.thread_id).await;
        }
    }

    if let (Some(hash), Some(tid)) = (checked_out.clone(), thread_id.clone()) {
        let result = run_turn(
            ctx,
            parsed,
            &tid,
            true,
            applied.clone(),
            items.clone(),
            sink,
            true,
        )
        .await;
        match result {
            Ok(outcome) if outcome.admitted => {
                let mut mgr = ctx.sessions.lock().await;
                mgr.release_conversation_thread(&hash, outcome.parked);
                if !outcome.parked {
                    mgr.save_chain(response_id, &tid, &parsed.model);
                }
                return Ok(());
            }
            Ok(_) => {
                let mut mgr = ctx.sessions.lock().await;
                mgr.release_conversation_thread(&hash, true);
                thread_id = None;
                reused = false;
                items = parsed.input_items.clone();
            }
            Err(e) => {
                let mut mgr = ctx.sessions.lock().await;
                mgr.release_conversation_thread(&hash, true);
                return Err(e);
            }
        }
    }

    let effective_thread = match thread_id {
        Some(tid) => {
            let _ = rpc::resume_thread(&ctx.client, &ctx.cred, &tid).await;
            reused = true;
            tid
        }
        None => {
            let acquired = session::acquire_thread(
                &ctx.sessions,
                &ctx.client,
                &ctx.cred,
                session::AcquireArgs {
                    model: parsed.model.clone(),
                    service_tier: parsed.service_tier.clone(),
                    developer_instructions: parsed.developer_instructions.clone(),
                    base_instructions: parsed.base_instructions.clone(),
                    dynamic_tools: parsed.dynamic_tools.clone(),
                    warm_pool: ctx.warm_pool,
                    previous_response_id: parsed.previous_response_id.clone(),
                },
            )
            .await?;
            reused = acquired.reused;
            if let Some(tier) = acquired.applied_service_tier {
                applied = Some(tier);
            }
            acquired.thread_id
        }
    };

    let outcome = run_turn(
        ctx,
        parsed,
        &effective_thread,
        reused,
        applied.clone(),
        items,
        sink,
        false,
    )
    .await?;

    if !outcome.parked {
        let mut mgr = ctx.sessions.lock().await;
        mgr.save_chain(response_id, &effective_thread, &parsed.model);
        if let Some(hash) = parsed.conversation_prefix_hash.as_deref() {
            mgr.save_conversation_thread(
                hash,
                &effective_thread,
                &ctx.cred.account_id,
                &parsed.model,
                applied,
            );
        }
    }
    Ok(())
}

async fn resume_with_tool_results(
    ctx: &EngineCtx,
    parsed: &Parsed,
    pending: &session::PendingTurn,
    sink: &mpsc::UnboundedSender<Event>,
    started_at: u128,
) -> Result<bool, RpcError> {
    let thread_id = pending.thread_id.clone();
    let attach = rpc::open_attach(&ctx.client, &ctx.cred, &thread_id).await?;

    let by_call: HashMap<String, &crate::translate::ToolResult> = parsed
        .tool_results
        .iter()
        .map(|r| (r.call_id.clone(), r))
        .collect();

    let mut answered = pending.answered_request_ids.clone();
    let to_answer: Vec<&session::CallEntry> =
        pending.calls.values().filter(|c| !c.answered).collect();

    for entry in to_answer {
        let res = by_call.get(&entry.call_id);
        answered.insert(entry.request_id.clone());
        let (content, success) = match res {
            Some(r) => (r.content.clone(), !r.is_error),
            None => (
                Value::String("Tool call was not executed by the client.".into()),
                false,
            ),
        };
        rpc::respond_dynamic_tool_call(
            &ctx.client,
            &ctx.cred,
            &thread_id,
            &entry.request_id,
            &content,
            success,
        )
        .await?;
    }

    // Remember which calls we already answered so a retried request doesn't
    // double-respond to the same server request id.
    {
        let mut mgr = ctx.sessions.lock().await;
        if let Some(p) = mgr.pending_turns.get_mut(&thread_id) {
            p.answered_request_ids = answered.clone();
            for entry in p.calls.values_mut() {
                if by_call.contains_key(&entry.call_id) {
                    entry.answered = true;
                }
            }
        }
    }

    let _ = sink.send(Event::ThreadReady {
        thread_id: thread_id.clone(),
        reused: true,
        resumed_tool_turn: true,
        prewarm_ms: util::now_ms() - started_at,
        requested: parsed.service_tier.clone(),
        applied: pending.applied_service_tier.clone(),
    });
    let _ = sink.send(Event::Attached {
        thread_id: thread_id.clone(),
    });

    let meta = if parsed.tool_meta.is_empty() {
        pending.tool_meta.clone()
    } else {
        parsed.tool_meta.clone()
    };

    let mut pump = PumpCtx {
        client: &ctx.client,
        cred: &ctx.cred,
        sessions: &ctx.sessions,
        thread_id: thread_id.clone(),
        model: pending.model.clone(),
        applied: pending.applied_service_tier.clone(),
        answered_request_ids: answered,
        tool_meta: meta,
        settle_ms: 250,
        started_at,
    };

    let outcome = pump_attach(&mut pump, attach, sink, pending.turn_id.clone()).await?;
    if !outcome.parked {
        let mut mgr = ctx.sessions.lock().await;
        mgr.clear_pending_turn(&thread_id);
        Ok(true)
    } else {
        Ok(false)
    }
}

pub fn kind_str(kind: &ToolKind) -> &'static str {
    match kind {
        ToolKind::Function => "function",
        ToolKind::Custom => "custom",
    }
}
