//! Protocol-specific rendering: SSE streams and non-streaming JSON bodies for
//! Responses, Chat Completions and Anthropic Messages.

use crate::engine::{Event, ToolCallEvent, Usage};
use crate::translate::{Parsed, Protocol, ToolKind};
use crate::util;
use axum::body::Body;
use bytes::Bytes;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::convert::Infallible;
use std::time::Duration;
use tokio::sync::mpsc;

pub fn sse_frame(event: Option<&str>, payload: &Value) -> String {
    match event {
        Some(name) => format!("event: {name}\ndata: {payload}\n\n"),
        None => format!("data: {payload}\n\n"),
    }
}

pub fn to_responses_usage(u: Option<&Usage>) -> Value {
    match u {
        None => json!({
            "input_tokens": 0,
            "input_tokens_details": { "cached_tokens": 0 },
            "output_tokens": 0,
            "output_tokens_details": { "reasoning_tokens": 0 },
            "total_tokens": 0,
        }),
        Some(u) => json!({
            "input_tokens": u.input_tokens,
            "input_tokens_details": { "cached_tokens": u.cached_input_tokens },
            "output_tokens": u.output_tokens,
            "output_tokens_details": { "reasoning_tokens": u.reasoning_output_tokens },
            "total_tokens": if u.total_tokens > 0 { u.total_tokens } else { u.input_tokens + u.output_tokens },
        }),
    }
}

pub fn to_chat_usage(u: Option<&Usage>) -> Value {
    match u {
        None => json!({ "prompt_tokens": 0, "completion_tokens": 0, "total_tokens": 0 }),
        Some(u) => json!({
            "prompt_tokens": u.input_tokens,
            "prompt_tokens_details": { "cached_tokens": u.cached_input_tokens },
            "completion_tokens": u.output_tokens,
            "completion_tokens_details": { "reasoning_tokens": u.reasoning_output_tokens },
            "total_tokens": if u.total_tokens > 0 { u.total_tokens } else { u.input_tokens + u.output_tokens },
        }),
    }
}

pub fn build_responses_object(args: ResponsesObjectArgs<'_>) -> Value {
    let mut output: Vec<Value> = vec![];
    if !args.reasoning_text.is_empty() {
        output.push(json!({
            "id": args.reasoning_item_id,
            "type": "reasoning",
            "status": if args.status == "completed" { "completed" } else { "in_progress" },
            "summary": [{ "type": "summary_text", "text": args.reasoning_text }],
        }));
    }
    if !args.text.is_empty() || (args.status == "completed" && args.tool_calls.is_empty()) {
        output.push(json!({
            "id": args.msg_item_id,
            "type": "message",
            "status": if args.status == "completed" { "completed" } else { "in_progress" },
            "role": "assistant",
            "content": [{ "type": "output_text", "text": args.text, "annotations": [] }],
        }));
    }
    for tc in args.tool_calls {
        if tc.kind == ToolKind::Custom {
            output.push(json!({
                "id": if tc.item_id.is_empty() { format!("ctc_{}", util::random_hex(8)) } else { tc.item_id.clone() },
                "type": "custom_tool_call",
                "status": "completed",
                "call_id": tc.call_id,
                "name": tc.name,
                "input": tc.custom_input,
            }));
        } else {
            let mut item = json!({
                "id": if tc.item_id.is_empty() { format!("fc_{}", util::random_hex(8)) } else { tc.item_id.clone() },
                "type": "function_call",
                "status": "completed",
                "call_id": tc.call_id,
                "name": tc.name,
                "arguments": tc.arguments_json,
            });
            if !tc.namespace.is_empty() {
                item["namespace"] = json!(tc.namespace);
            }
            output.push(item);
        }
    }
    for img in args.images {
        output.push(json!({
            "id": if img.item_id.is_empty() { format!("ig_{}", util::random_hex(8)) } else { img.item_id.clone() },
            "type": "image_generation_call",
            "status": "completed",
            "result": image_data_url(&img.result),
        }));
    }

    let mut metadata = json!({
        "upstream": "codex-cloud-backend",
        "thread_source": "aeon_child",
    });
    if let Some(tier) = args.applied.as_ref().filter(|t| !t.is_empty()) {
        metadata["applied_service_tier"] = json!(tier);
    }

    json!({
        "id": args.id,
        "object": "response",
        "created_at": args.created_at,
        "status": args.status,
        "error": args.error.map(|e| json!({ "code": "server_error", "message": e })),
        "incomplete_details": Value::Null,
        "instructions": Value::Null,
        "model": args.model,
        "output": output,
        "output_text": args.text,
        "parallel_tool_calls": true,
        "reasoning": {
            "effort": args.effort,
            "summary": if args.reasoning_text.is_empty() { Value::Null } else { json!("auto") },
        },
        "service_tier": if args.applied.clone().unwrap_or_default().is_empty() { "default".to_string() } else { args.applied.clone().unwrap_or_default() },
        "usage": if args.status == "completed" { to_responses_usage(args.usage) } else { Value::Null },
        "metadata": metadata,
    })
}

pub struct ResponsesObjectArgs<'a> {
    pub id: &'a str,
    pub created_at: i64,
    pub model: &'a str,
    pub effort: &'a str,
    pub applied: Option<String>,
    pub status: &'a str,
    pub text: &'a str,
    pub reasoning_text: &'a str,
    pub tool_calls: &'a [RenderableToolCall],
    pub images: &'a [RenderableImage],
    pub msg_item_id: &'a str,
    pub reasoning_item_id: &'a str,
    pub usage: Option<&'a Usage>,
    pub error: Option<&'a str>,
}

#[derive(Clone, Debug)]
pub struct RenderableToolCall {
    pub index: usize,
    pub call_id: String,
    pub name: String,
    pub namespace: String,
    pub arguments_json: String,
    pub kind: ToolKind,
    pub custom_input: String,
    pub item_id: String,
}

/// Native image_gen result rendered as a Responses `image_generation_call` item.
#[derive(Clone, Debug)]
pub struct RenderableImage {
    pub item_id: String,
    pub result: String,
}

pub fn image_data_url(result: &str) -> String {
    if result.starts_with("data:") || result.starts_with("http://") || result.starts_with("https://") {
        result.to_string()
    } else {
        format!("data:image/png;base64,{result}")
    }
}

impl From<&ToolCallEvent> for RenderableToolCall {
    fn from(ev: &ToolCallEvent) -> Self {
        RenderableToolCall {
            index: ev.index,
            call_id: ev.call_id.clone(),
            name: ev.name.clone(),
            namespace: ev.namespace.clone(),
            arguments_json: ev.arguments_json.clone(),
            kind: ev.kind.clone(),
            custom_input: ev.custom_input.clone(),
            item_id: String::new(),
        }
    }
}

#[derive(Default)]
pub struct Collected {
    pub text: String,
    pub reasoning: String,
    pub fallback_text: String,
    pub usage: Option<Usage>,
    pub effective_model: String,
    pub applied: Option<String>,
    pub thread_id: String,
    pub tool_calls: Vec<RenderableToolCall>,
    pub images: Vec<RenderableImage>,
    pub turn_error: Option<String>,
    pub error: Option<String>,
}

/// Drain an event stream into a single result (non-streaming requests).
pub async fn collect(mut stream: impl futures_util::Stream<Item = Event> + Unpin, model: &str) -> Collected {
    let mut out = Collected {
        effective_model: model.to_string(),
        ..Default::default()
    };
    while let Some(ev) = stream.next().await {
        match ev {
            Event::ThreadReady {
                thread_id, applied, ..
            } => {
                out.thread_id = thread_id;
                if let Some(applied) = applied {
                    out.applied = applied;
                }
            }
            Event::TextDelta(d) => out.text.push_str(&d),
            Event::ReasoningDelta(d) => out.reasoning.push_str(&d),
            Event::AgentMessageCompleted { text, .. } => {
                if !text.is_empty() {
                    out.fallback_text = text;
                }
            }
            Event::ToolCall(tc) => out.tool_calls.push(RenderableToolCall::from(&tc)),
            Event::ImageGeneration { item_id, result, .. } => out.images.push(RenderableImage { item_id, result }),
            Event::TokenUsage(u) => out.usage = Some(u),
            Event::TurnCompleted {
                usage,
                effective_model,
                applied,
                error,
                ..
            } => {
                if usage.is_some() {
                    out.usage = usage;
                }
                if !effective_model.is_empty() {
                    out.effective_model = effective_model;
                }
                if applied.is_some() {
                    out.applied = applied;
                }
                out.turn_error = error;
            }
            Event::Error { message, .. } => out.error = Some(message),
            _ => {}
        }
    }
    if out.text.is_empty() && !out.fallback_text.is_empty() && out.tool_calls.is_empty() {
        out.text = out.fallback_text.clone();
    }
    out
}

/// Build the JSON body for a non-streaming request.
pub fn render_json(parsed: &Parsed, c: &Collected, response_id: &str) -> Value {
    let created_at = util::now_unix();
    let resp_id = response_id.to_string();
    let chat_id = format!("chatcmpl-{}", util::random_hex(12));
    let msg_id = format!("msg_{}", util::random_hex(12));

    if let Some(err) = &c.turn_error {
        return json!({ "error": { "message": err, "type": "server_error" } });
    }

    match parsed.protocol {
        Protocol::Responses => build_responses_object(ResponsesObjectArgs {
            id: &resp_id,
            created_at,
            model: &c.effective_model,
            effort: &parsed.effort,
            applied: c.applied.clone(),
            status: "completed",
            text: &c.text,
            reasoning_text: &c.reasoning,
            tool_calls: &c.tool_calls,
            images: &c.images,
            msg_item_id: &format!("msg_{}", util::random_hex(8)),
            reasoning_item_id: &format!("rs_{}", util::random_hex(8)),
            usage: c.usage.as_ref(),
            error: None,
        }),
        Protocol::Anthropic => {
            let mut content: Vec<Value> = vec![];
            if !c.reasoning.is_empty() {
                content.push(json!({ "type": "thinking", "thinking": c.reasoning }));
            }
            if !c.text.is_empty() || c.tool_calls.is_empty() {
                content.push(json!({ "type": "text", "text": c.text }));
            }
            for tc in &c.tool_calls {
                content.push(json!({
                    "type": "tool_use",
                    "id": tc.call_id,
                    "name": tc.name,
                    "input": serde_json::from_str::<Value>(&tc.arguments_json).unwrap_or_else(|_| json!({})),
                }));
            }
            json!({
                "id": msg_id,
                "type": "message",
                "role": "assistant",
                "model": c.effective_model,
                "content": content,
                "stop_reason": if c.tool_calls.is_empty() { "end_turn" } else { "tool_use" },
                "stop_sequence": Value::Null,
                "usage": {
                    "input_tokens": c.usage.as_ref().map(|u| u.input_tokens).unwrap_or(0),
                    "cache_read_input_tokens": c.usage.as_ref().map(|u| u.cached_input_tokens).unwrap_or(0),
                    "output_tokens": c.usage.as_ref().map(|u| u.output_tokens).unwrap_or(0),
                },
            })
        }
        Protocol::Chat => {
            let mut message = json!({
                "role": "assistant",
                "content": if c.tool_calls.is_empty() || !c.text.is_empty() { json!(c.text) } else { Value::Null },
            });
            if !c.reasoning.is_empty() {
                message["reasoning_content"] = json!(c.reasoning);
            }
            if !c.tool_calls.is_empty() {
                let calls: Vec<Value> = c
                    .tool_calls
                    .iter()
                    .map(|tc| {
                        json!({
                            "id": tc.call_id,
                            "type": "function",
                            "function": { "name": tc.name, "arguments": tc.arguments_json },
                        })
                    })
                    .collect();
                message["tool_calls"] = json!(calls);
            }
            json!({
                "id": chat_id,
                "object": "chat.completion",
                "created": created_at,
                "model": c.effective_model,
                "service_tier": if c.applied.clone().unwrap_or_default().is_empty() { "default".to_string() } else { c.applied.clone().unwrap_or_default() },
                "choices": [{
                    "index": 0,
                    "message": message,
                    "finish_reason": if c.tool_calls.is_empty() { "stop" } else { "tool_calls" },
                }],
                "usage": to_chat_usage(c.usage.as_ref()),
            })
        }
    }
}

struct Emitter {
    tx: mpsc::UnboundedSender<Result<Bytes, Infallible>>,
    protocol: Protocol,
    seq: u64,
    closed: bool,
}

impl Emitter {
    fn send(&mut self, chunk: String) {
        if self.closed {
            return;
        }
        if self.tx.send(Ok(Bytes::from(chunk))).is_err() {
            self.closed = true;
        }
    }

    fn sse(&mut self, event: Option<&str>, payload: Value) {
        let frame = sse_frame(event, &payload);
        self.send(frame);
    }

    fn next_seq(&mut self) -> u64 {
        let s = self.seq;
        self.seq += 1;
        s
    }
}

/// Turn the event stream into an SSE body for the parsed protocol.
pub fn sse_body(
    mut stream: impl futures_util::Stream<Item = Event> + Unpin + Send + 'static,
    parsed: Parsed,
    response_id: String,
) -> Body {
    let (tx, rx) = mpsc::unbounded_channel::<Result<Bytes, Infallible>>();

    tokio::spawn(async move {
        let mut em = Emitter {
            tx,
            protocol: parsed.protocol,
            seq: 0,
            closed: false,
        };
        let created_at = util::now_unix();
        let resp_id = response_id.clone();
        let chat_id = format!("chatcmpl-{}", util::random_hex(12));
        let msg_id = format!("msg_{}", util::random_hex(12));
        let msg_item_id = format!("msg_{}", util::random_hex(8));
        let reasoning_item_id = format!("rs_{}", util::random_hex(8));

        let mut text = String::new();
        let mut reasoning = String::new();
        let mut fallback_text = String::new();
        let mut usage: Option<Usage> = None;
        let mut effective_model = parsed.model.clone();
        let mut applied = parsed.service_tier.clone();
        let mut tool_calls: Vec<RenderableToolCall> = vec![];
        let mut images: Vec<RenderableImage> = vec![];

        let mut reasoning_opened = false;
        let mut reasoning_closed = false;
        let mut text_opened = false;
        let mut text_closed = false;
        let mut next_output_index = 0usize;
        let mut reasoning_output_index = 0usize;
        let mut text_output_index = 0usize;
        let mut anthropic_block_index = 0i64;
        let mut anthropic_thinking_idx: i64 = -1;
        let mut anthropic_text_idx: i64 = -1;
        let mut keepalive = tokio::time::interval(Duration::from_secs(5));
        keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        keepalive.tick().await; // first tick completes immediately

        // ---- opening envelopes ----
        match parsed.protocol {
            Protocol::Responses => {
                let initial = build_responses_object(ResponsesObjectArgs {
                    id: &resp_id,
                    created_at,
                    model: &parsed.model,
                    effort: &parsed.effort,
                    applied: applied.clone(),
                    status: "in_progress",
                    text: "",
                    reasoning_text: "",
                    tool_calls: &[],
                    images: &[],
                    msg_item_id: &msg_item_id,
                    reasoning_item_id: &reasoning_item_id,
                    usage: None,
                    error: None,
                });
                let seq = em.next_seq();
                em.sse(
                    Some("response.created"),
                    json!({ "type": "response.created", "sequence_number": seq, "response": initial }),
                );
                let seq = em.next_seq();
                em.sse(
                    Some("response.in_progress"),
                    json!({ "type": "response.in_progress", "sequence_number": seq, "response": initial }),
                );
            }
            Protocol::Chat => {
                em.sse(
                    None,
                    json!({
                        "id": chat_id,
                        "object": "chat.completion.chunk",
                        "created": created_at,
                        "model": parsed.model,
                        "service_tier": applied.clone().unwrap_or_else(|| "default".into()),
                        "choices": [{ "index": 0, "delta": { "role": "assistant" }, "finish_reason": Value::Null }],
                    }),
                );
            }
            Protocol::Anthropic => {
                em.sse(
                    Some("message_start"),
                    json!({
                        "type": "message_start",
                        "message": {
                            "id": msg_id,
                            "type": "message",
                            "role": "assistant",
                            "model": parsed.model,
                            "content": [],
                            "stop_reason": Value::Null,
                            "stop_sequence": Value::Null,
                            "usage": { "input_tokens": 0, "output_tokens": 0 },
                        },
                    }),
                );
            }
        }

        macro_rules! close_reasoning {
            () => {
                if reasoning_opened && !reasoning_closed {
                    reasoning_closed = true;
                    match em.protocol {
                        Protocol::Responses => {
                            let seq = em.next_seq();
                            em.sse(
                                Some("response.reasoning_summary_text.done"),
                                json!({
                                    "type": "response.reasoning_summary_text.done",
                                    "sequence_number": seq,
                                    "item_id": reasoning_item_id,
                                    "output_index": reasoning_output_index,
                                    "summary_index": 0,
                                    "text": reasoning,
                                }),
                            );
                            let seq = em.next_seq();
                            em.sse(
                                Some("response.reasoning_summary_part.done"),
                                json!({
                                    "type": "response.reasoning_summary_part.done",
                                    "sequence_number": seq,
                                    "item_id": reasoning_item_id,
                                    "output_index": reasoning_output_index,
                                    "summary_index": 0,
                                    "part": { "type": "summary_text", "text": reasoning },
                                }),
                            );
                            let seq = em.next_seq();
                            em.sse(
                                Some("response.output_item.done"),
                                json!({
                                    "type": "response.output_item.done",
                                    "sequence_number": seq,
                                    "output_index": reasoning_output_index,
                                    "item": {
                                        "id": reasoning_item_id,
                                        "type": "reasoning",
                                        "status": "completed",
                                        "summary": [{ "type": "summary_text", "text": reasoning }],
                                    },
                                }),
                            );
                        }
                        Protocol::Anthropic => {
                            if anthropic_thinking_idx >= 0 {
                                em.sse(
                                    Some("content_block_stop"),
                                    json!({ "type": "content_block_stop", "index": anthropic_thinking_idx }),
                                );
                            }
                        }
                        _ => {}
                    }
                }
            };
        }

        macro_rules! close_text {
            () => {
                if text_opened && !text_closed {
                    text_closed = true;
                    match em.protocol {
                        Protocol::Responses => {
                            let seq = em.next_seq();
                            em.sse(
                                Some("response.output_text.done"),
                                json!({
                                    "type": "response.output_text.done",
                                    "sequence_number": seq,
                                    "item_id": msg_item_id,
                                    "output_index": text_output_index,
                                    "content_index": 0,
                                    "text": text,
                                }),
                            );
                            let seq = em.next_seq();
                            em.sse(
                                Some("response.content_part.done"),
                                json!({
                                    "type": "response.content_part.done",
                                    "sequence_number": seq,
                                    "item_id": msg_item_id,
                                    "output_index": text_output_index,
                                    "content_index": 0,
                                    "part": { "type": "output_text", "text": text, "annotations": [] },
                                }),
                            );
                            let seq = em.next_seq();
                            em.sse(
                                Some("response.output_item.done"),
                                json!({
                                    "type": "response.output_item.done",
                                    "sequence_number": seq,
                                    "output_index": text_output_index,
                                    "item": {
                                        "id": msg_item_id,
                                        "type": "message",
                                        "status": "completed",
                                        "role": "assistant",
                                        "content": [{ "type": "output_text", "text": text, "annotations": [] }],
                                    },
                                }),
                            );
                        }
                        Protocol::Anthropic => {
                            if anthropic_text_idx >= 0 {
                                em.sse(
                                    Some("content_block_stop"),
                                    json!({ "type": "content_block_stop", "index": anthropic_text_idx }),
                                );
                            }
                        }
                        _ => {}
                    }
                }
            };
        }

        macro_rules! open_reasoning {
            () => {
                if !reasoning_opened {
                    reasoning_opened = true;
                    match em.protocol {
                        Protocol::Responses => {
                            reasoning_output_index = next_output_index;
                            next_output_index += 1;
                            let seq = em.next_seq();
                            em.sse(
                                Some("response.output_item.added"),
                                json!({
                                    "type": "response.output_item.added",
                                    "sequence_number": seq,
                                    "output_index": reasoning_output_index,
                                    "item": { "id": reasoning_item_id, "type": "reasoning", "status": "in_progress", "summary": [] },
                                }),
                            );
                            let seq = em.next_seq();
                            em.sse(
                                Some("response.reasoning_summary_part.added"),
                                json!({
                                    "type": "response.reasoning_summary_part.added",
                                    "sequence_number": seq,
                                    "item_id": reasoning_item_id,
                                    "output_index": reasoning_output_index,
                                    "summary_index": 0,
                                    "part": { "type": "summary_text", "text": "" },
                                }),
                            );
                        }
                        Protocol::Anthropic => {
                            anthropic_thinking_idx = anthropic_block_index;
                            anthropic_block_index += 1;
                            em.sse(
                                Some("content_block_start"),
                                json!({
                                    "type": "content_block_start",
                                    "index": anthropic_thinking_idx,
                                    "content_block": { "type": "thinking", "thinking": "" },
                                }),
                            );
                        }
                        _ => {}
                    }
                }
            };
        }

        macro_rules! open_text {
            () => {
                if !text_opened {
                    close_reasoning!();
                    text_opened = true;
                    match em.protocol {
                        Protocol::Responses => {
                            text_output_index = next_output_index;
                            next_output_index += 1;
                            let seq = em.next_seq();
                            em.sse(
                                Some("response.output_item.added"),
                                json!({
                                    "type": "response.output_item.added",
                                    "sequence_number": seq,
                                    "output_index": text_output_index,
                                    "item": { "id": msg_item_id, "type": "message", "status": "in_progress", "role": "assistant", "content": [] },
                                }),
                            );
                            let seq = em.next_seq();
                            em.sse(
                                Some("response.content_part.added"),
                                json!({
                                    "type": "response.content_part.added",
                                    "sequence_number": seq,
                                    "item_id": msg_item_id,
                                    "output_index": text_output_index,
                                    "content_index": 0,
                                    "part": { "type": "output_text", "text": "", "annotations": [] },
                                }),
                            );
                        }
                        Protocol::Anthropic => {
                            anthropic_text_idx = anthropic_block_index;
                            anthropic_block_index += 1;
                            em.sse(
                                Some("content_block_start"),
                                json!({
                                    "type": "content_block_start",
                                    "index": anthropic_text_idx,
                                    "content_block": { "type": "text", "text": "" },
                                }),
                            );
                        }
                        _ => {}
                    }
                }
            };
        }

        let mut failed: Option<String> = None;
        let mut saw_terminal = false;

        while !em.closed {
            let next = tokio::select! {
                biased;
                item = stream.next() => item,
                _ = keepalive.tick() => {
                    em.send(": keepalive\n\n".to_string());
                    // A real event as well: some clients reset their stream-idle timer only on
                    // events, so a slow first token on a big history must not look like a dead
                    // stream (that produced endless "stream disconnected" retries).
                    if parsed.protocol == Protocol::Responses {
                        let obj = json!({
                            "id": resp_id,
                            "object": "response",
                            "created_at": created_at,
                            "status": "in_progress",
                            "model": effective_model,
                            "output": [],
                        });
                        let seq = em.next_seq();
                        em.send(format!("event: response.in_progress\ndata: {}\n\n", serde_json::json!({ "type": "response.in_progress", "response": obj, "sequence_number": seq })));
                    }
                    continue;
                }
            };
            let Some(ev) = next else { break };

            match ev {
                Event::ThreadReady { applied: ap, .. } => {
                    if let Some(ap) = ap {
                        applied = ap;
                    }
                }
                Event::ReasoningDelta(delta) => {
                    open_reasoning!();
                    reasoning.push_str(&delta);
                    match em.protocol {
                        Protocol::Responses => {
                            let seq = em.next_seq();
                            em.sse(
                                Some("response.reasoning_summary_text.delta"),
                                json!({
                                    "type": "response.reasoning_summary_text.delta",
                                    "sequence_number": seq,
                                    "item_id": reasoning_item_id,
                                    "output_index": reasoning_output_index,
                                    "summary_index": 0,
                                    "delta": delta,
                                }),
                            );
                        }
                        Protocol::Chat => {
                            em.sse(
                                None,
                                json!({
                                    "id": chat_id,
                                    "object": "chat.completion.chunk",
                                    "created": created_at,
                                    "model": effective_model,
                                    "choices": [{ "index": 0, "delta": { "reasoning_content": delta }, "finish_reason": Value::Null }],
                                }),
                            );
                        }
                        Protocol::Anthropic => {
                            em.sse(
                                Some("content_block_delta"),
                                json!({
                                    "type": "content_block_delta",
                                    "index": anthropic_thinking_idx,
                                    "delta": { "type": "thinking_delta", "thinking": delta },
                                }),
                            );
                        }
                    }
                }
                Event::TextDelta(delta) => {
                    open_text!();
                    text.push_str(&delta);
                    match em.protocol {
                        Protocol::Responses => {
                            let seq = em.next_seq();
                            em.sse(
                                Some("response.output_text.delta"),
                                json!({
                                    "type": "response.output_text.delta",
                                    "sequence_number": seq,
                                    "item_id": msg_item_id,
                                    "output_index": text_output_index,
                                    "content_index": 0,
                                    "delta": delta,
                                }),
                            );
                        }
                        Protocol::Chat => {
                            em.sse(
                                None,
                                json!({
                                    "id": chat_id,
                                    "object": "chat.completion.chunk",
                                    "created": created_at,
                                    "model": effective_model,
                                    "choices": [{ "index": 0, "delta": { "content": delta }, "finish_reason": Value::Null }],
                                }),
                            );
                        }
                        Protocol::Anthropic => {
                            em.sse(
                                Some("content_block_delta"),
                                json!({
                                    "type": "content_block_delta",
                                    "index": anthropic_text_idx,
                                    "delta": { "type": "text_delta", "text": delta },
                                }),
                            );
                        }
                    }
                }
                Event::ToolCall(tc) => {
                    close_reasoning!();
                    close_text!();
                    let item_id = format!(
                        "{}_{}",
                        if tc.kind == ToolKind::Custom { "ctc" } else { "fc" },
                        util::random_hex(8)
                    );
                    let mut renderable = RenderableToolCall::from(&tc);
                    renderable.item_id = item_id.clone();
                    tool_calls.push(renderable.clone());

                    match em.protocol {
                        Protocol::Responses => {
                            let out_idx = next_output_index;
                            next_output_index += 1;
                            if tc.kind == ToolKind::Custom {
                                let seq = em.next_seq();
                                em.sse(
                                    Some("response.output_item.added"),
                                    json!({
                                        "type": "response.output_item.added",
                                        "sequence_number": seq,
                                        "output_index": out_idx,
                                        "item": {
                                            "id": item_id,
                                            "type": "custom_tool_call",
                                            "status": "in_progress",
                                            "call_id": tc.call_id,
                                            "name": tc.name,
                                            "input": "",
                                        },
                                    }),
                                );
                                let seq = em.next_seq();
                                em.sse(
                                    Some("response.custom_tool_call_input.delta"),
                                    json!({
                                        "type": "response.custom_tool_call_input.delta",
                                        "sequence_number": seq,
                                        "item_id": item_id,
                                        "output_index": out_idx,
                                        "delta": tc.custom_input,
                                    }),
                                );
                                let seq = em.next_seq();
                                em.sse(
                                    Some("response.custom_tool_call_input.done"),
                                    json!({
                                        "type": "response.custom_tool_call_input.done",
                                        "sequence_number": seq,
                                        "item_id": item_id,
                                        "output_index": out_idx,
                                        "input": tc.custom_input,
                                    }),
                                );
                                let seq = em.next_seq();
                                em.sse(
                                    Some("response.output_item.done"),
                                    json!({
                                        "type": "response.output_item.done",
                                        "sequence_number": seq,
                                        "output_index": out_idx,
                                        "item": {
                                            "id": item_id,
                                            "type": "custom_tool_call",
                                            "status": "completed",
                                            "call_id": tc.call_id,
                                            "name": tc.name,
                                            "input": tc.custom_input,
                                        },
                                    }),
                                );
                            } else {
                                let mut added = json!({
                                    "id": item_id,
                                    "type": "function_call",
                                    "status": "in_progress",
                                    "call_id": tc.call_id,
                                    "name": tc.name,
                                    "arguments": "",
                                });
                                if !tc.namespace.is_empty() {
                                    added["namespace"] = json!(tc.namespace);
                                }
                                let seq = em.next_seq();
                                em.sse(
                                    Some("response.output_item.added"),
                                    json!({
                                        "type": "response.output_item.added",
                                        "sequence_number": seq,
                                        "output_index": out_idx,
                                        "item": added,
                                    }),
                                );
                                let seq = em.next_seq();
                                em.sse(
                                    Some("response.function_call_arguments.delta"),
                                    json!({
                                        "type": "response.function_call_arguments.delta",
                                        "sequence_number": seq,
                                        "item_id": item_id,
                                        "output_index": out_idx,
                                        "delta": tc.arguments_json,
                                    }),
                                );
                                let seq = em.next_seq();
                                em.sse(
                                    Some("response.function_call_arguments.done"),
                                    json!({
                                        "type": "response.function_call_arguments.done",
                                        "sequence_number": seq,
                                        "item_id": item_id,
                                        "output_index": out_idx,
                                        "arguments": tc.arguments_json,
                                    }),
                                );
                                let mut done = json!({
                                    "id": item_id,
                                    "type": "function_call",
                                    "status": "completed",
                                    "call_id": tc.call_id,
                                    "name": tc.name,
                                    "arguments": tc.arguments_json,
                                });
                                if !tc.namespace.is_empty() {
                                    done["namespace"] = json!(tc.namespace);
                                }
                                let seq = em.next_seq();
                                em.sse(
                                    Some("response.output_item.done"),
                                    json!({
                                        "type": "response.output_item.done",
                                        "sequence_number": seq,
                                        "output_index": out_idx,
                                        "item": done,
                                    }),
                                );
                            }
                        }
                        Protocol::Chat => {
                            em.sse(
                                None,
                                json!({
                                    "id": chat_id,
                                    "object": "chat.completion.chunk",
                                    "created": created_at,
                                    "model": effective_model,
                                    "service_tier": applied.clone().unwrap_or_else(|| "default".into()),
                                    "choices": [{
                                        "index": 0,
                                        "delta": {
                                            "tool_calls": [{
                                                "index": tc.index,
                                                "id": tc.call_id,
                                                "type": "function",
                                                "function": { "name": tc.name, "arguments": tc.arguments_json },
                                            }],
                                        },
                                        "finish_reason": Value::Null,
                                    }],
                                }),
                            );
                        }
                        Protocol::Anthropic => {
                            let block = anthropic_block_index;
                            anthropic_block_index += 1;
                            em.sse(
                                Some("content_block_start"),
                                json!({
                                    "type": "content_block_start",
                                    "index": block,
                                    "content_block": { "type": "tool_use", "id": tc.call_id, "name": tc.name, "input": {} },
                                }),
                            );
                            em.sse(
                                Some("content_block_delta"),
                                json!({
                                    "type": "content_block_delta",
                                    "index": block,
                                    "delta": { "type": "input_json_delta", "partial_json": tc.arguments_json },
                                }),
                            );
                            em.sse(
                                Some("content_block_stop"),
                                json!({ "type": "content_block_stop", "index": block }),
                            );
                        }
                    }
                }
                Event::ImageGeneration { item_id, result, .. } => {
                    close_reasoning!();
                    close_text!();
                    images.push(RenderableImage { item_id: item_id.clone(), result: result.clone() });
                    let url = image_data_url(&result);
                    match em.protocol {
                        Protocol::Responses => {
                            let out_idx = next_output_index;
                            next_output_index += 1;
                            let iid = if item_id.is_empty() { format!("ig_{}", util::random_hex(8)) } else { item_id.clone() };
                            let seq = em.next_seq();
                            em.sse(
                                Some("response.output_item.added"),
                                json!({ "type": "response.output_item.added", "sequence_number": seq, "output_index": out_idx, "item": { "id": iid, "type": "image_generation_call", "status": "in_progress" } }),
                            );
                            let seq = em.next_seq();
                            em.sse(
                                Some("response.output_item.done"),
                                json!({ "type": "response.output_item.done", "sequence_number": seq, "output_index": out_idx, "item": { "id": iid, "type": "image_generation_call", "status": "completed", "result": url } }),
                            );
                        }
                        Protocol::Chat => {
                            em.sse(
                                None,
                                json!({ "id": chat_id, "object": "chat.completion.chunk", "created": created_at, "model": effective_model, "choices": [{ "index": 0, "delta": { "content": format!("\n\n![image]({url})") }, "finish_reason": Value::Null }] }),
                            );
                        }
                        Protocol::Anthropic => {
                            let block = anthropic_block_index;
                            anthropic_block_index += 1;
                            em.sse(Some("content_block_start"), json!({ "type": "content_block_start", "index": block, "content_block": { "type": "text", "text": "" } }));
                            em.sse(Some("content_block_delta"), json!({ "type": "content_block_delta", "index": block, "delta": { "type": "text_delta", "text": format!("\n\n![image]({url})") } }));
                            em.sse(Some("content_block_stop"), json!({ "type": "content_block_stop", "index": block }));
                        }
                    }
                }
                Event::AgentMessageCompleted { text: t, .. } => {
                    if !t.is_empty() {
                        fallback_text = t;
                    }
                }
                Event::TokenUsage(u) => usage = Some(u),
                Event::TurnCompleted {
                    usage: u,
                    effective_model: em_model,
                    applied: ap,
                    error,
                    ..
                } => {
                    if u.is_some() {
                        usage = u;
                    }
                    if !em_model.is_empty() {
                        effective_model = em_model;
                    }
                    if ap.is_some() {
                        applied = ap;
                    }
                    if let Some(e) = error {
                        failed = Some(e);
                    }
                    saw_terminal = true;
                }
                Event::Error { message, .. } => {
                    failed = Some(message);
                    saw_terminal = true;
                }
                _ => {}
            }
        }

        // A stream that ends without any terminal upstream event used to close
        // silently; the desktop then reports "stream closed before
        // response.completed" or guesses a context overflow, with nothing in
        // the error log. Make that case explicit and recorded instead.
        if failed.is_none() && !saw_terminal && !em.closed {
            let msg = "上游流提前结束：未收到完成事件（网关已记录；多为上游中断、凭据失效或网络问题，请重试或查看最近错误）".to_string();
            crate::server::record_stream_error(&effective_model, &msg);
            failed = Some(msg);
        }
        let failed_snapshot = failed.clone();

        if failed.is_none() {
            // Upstream may coalesce text into itemCompleted without deltas.
            if text.is_empty() && !fallback_text.is_empty() && tool_calls.is_empty() {
                open_text!();
                text = fallback_text.clone();
                match em.protocol {
                    Protocol::Responses => {
                        let seq = em.next_seq();
                        em.sse(
                            Some("response.output_text.delta"),
                            json!({
                                "type": "response.output_text.delta",
                                "sequence_number": seq,
                                "item_id": msg_item_id,
                                "output_index": text_output_index,
                                "content_index": 0,
                                "delta": text,
                            }),
                        );
                    }
                    Protocol::Chat => {
                        em.sse(
                            None,
                            json!({
                                "id": chat_id,
                                "object": "chat.completion.chunk",
                                "created": created_at,
                                "model": effective_model,
                                "choices": [{ "index": 0, "delta": { "content": text }, "finish_reason": Value::Null }],
                            }),
                        );
                    }
                    Protocol::Anthropic => {
                        em.sse(
                            Some("content_block_delta"),
                            json!({
                                "type": "content_block_delta",
                                "index": anthropic_text_idx,
                                "delta": { "type": "text_delta", "text": text },
                            }),
                        );
                    }
                }
            }

            close_reasoning!();
            if !text_opened && tool_calls.is_empty() {
                open_text!();
            }
            close_text!();

            match em.protocol {
                Protocol::Responses => {
                    let done = build_responses_object(ResponsesObjectArgs {
                        id: &resp_id,
                        created_at,
                        model: &effective_model,
                        effort: &parsed.effort,
                        applied: applied.clone(),
                        status: "completed",
                        text: &text,
                        reasoning_text: &reasoning,
                        tool_calls: &tool_calls,
                        images: &images,
                        msg_item_id: &msg_item_id,
                        reasoning_item_id: &reasoning_item_id,
                        usage: usage.as_ref(),
                        error: None,
                    });
                    let seq = em.next_seq();
                    em.sse(
                        Some("response.completed"),
                        json!({ "type": "response.completed", "sequence_number": seq, "response": done }),
                    );
                }
                Protocol::Chat => {
                    em.sse(
                        None,
                        json!({
                            "id": chat_id,
                            "object": "chat.completion.chunk",
                            "created": created_at,
                            "model": effective_model,
                            "service_tier": applied.clone().unwrap_or_else(|| "default".into()),
                            "choices": [{
                                "index": 0,
                                "delta": {},
                                "finish_reason": if tool_calls.is_empty() { "stop" } else { "tool_calls" },
                            }],
                        }),
                    );
                    if parsed.include_usage && usage.is_some() {
                        em.sse(
                            None,
                            json!({
                                "id": chat_id,
                                "object": "chat.completion.chunk",
                                "created": created_at,
                                "model": effective_model,
                                "choices": [],
                                "usage": to_chat_usage(usage.as_ref()),
                            }),
                        );
                    }
                    em.send("data: [DONE]\n\n".to_string());
                }
                Protocol::Anthropic => {
                    em.sse(
                        Some("message_delta"),
                        json!({
                            "type": "message_delta",
                            "delta": {
                                "stop_reason": if tool_calls.is_empty() { "end_turn" } else { "tool_use" },
                                "stop_sequence": Value::Null,
                            },
                            "usage": {
                                "input_tokens": usage.as_ref().map(|u| u.input_tokens).unwrap_or(0),
                                "output_tokens": usage.as_ref().map(|u| u.output_tokens).unwrap_or(0),
                            },
                        }),
                    );
                    em.sse(Some("message_stop"), json!({ "type": "message_stop" }));
                }
            }
        } else {
            let raw_msg = failed.unwrap_or_default();
            // The desktop renders a bare `error` event as a dropped stream and
            // retries into "request timed out", hiding the reason. Give it a
            // proper terminal envelope carrying the upstream message instead.
            let msg = if raw_msg.contains("not supported when using Codex with a ChatGPT account") {
                format!(
                    "{raw_msg}（当前上游账号的套餐不支持该模型：在控制台换成支持它的账号/手动 Token，或改用 GPT-6-Luna 等基础模型）"
                )
            } else {
                raw_msg
            };
            crate::server::record_stream_error(&effective_model, &msg);
            match em.protocol {
                Protocol::Responses => {
                    let done = build_responses_object(ResponsesObjectArgs {
                        id: &resp_id,
                        created_at,
                        model: &effective_model,
                        effort: &parsed.effort,
                        applied: applied.clone(),
                        status: "failed",
                        text: &text,
                        reasoning_text: &reasoning,
                        tool_calls: &tool_calls,
                        images: &images,
                        msg_item_id: &msg_item_id,
                        reasoning_item_id: &reasoning_item_id,
                        usage: usage.as_ref(),
                        error: Some(&msg),
                    });
                    let seq = em.next_seq();
                    em.sse(
                        Some("response.failed"),
                        json!({ "type": "response.failed", "sequence_number": seq, "response": done }),
                    );
                    em.sse(
                        Some("error"),
                        json!({ "type": "error", "message": msg, "code": "server_error" }),
                    );
                }
                Protocol::Anthropic => {
                    em.sse(
                        Some("error"),
                        json!({ "type": "error", "error": { "type": "api_error", "message": msg } }),
                    );
                }
                Protocol::Chat => {
                    em.sse(
                        None,
                        json!({ "error": { "message": msg, "type": "server_error" } }),
                    );
                    em.send("data: [DONE]\n\n".to_string());
                }
            }
        }

        let outcome = if em.closed {
            "client-disconnected（桌面端先断开，多为它的流空闲超时）".to_string()
        } else if let Some(f) = &failed_snapshot {
            format!("failed: {f}")
        } else {
            "completed".to_string()
        };
        crate::server::finish_request(&outcome);
    });

    Body::from_stream(tokio_stream::wrappers::UnboundedReceiverStream::new(rx))
}

pub fn build_models_list_response(models: &[Value], limits: (i64, i64)) -> Value {
    let (ctx_limit, out_limit) = limits;
    let now = util::now_unix();
    let data: Vec<Value> = models
        .iter()
        .map(|m| {
            let id = util::get_string(m, "id");
            let display = {
                let n = util::get_string(m, "name");
                if n.is_empty() {
                    format!(
                        "{}{}",
                        crate::config::DISPLAY_PREFIX,
                        {
                            let d = util::get_string(m, "displayName");
                            if d.is_empty() { id.clone() } else { d }
                        }
                    )
                } else {
                    n
                }
            };
            let declared_ctx = m.get("context").and_then(|v| v.as_i64()).unwrap_or(0);
            let declared_out = m.get("output").and_then(|v| v.as_i64()).unwrap_or(0);
            let effective_ctx = if ctx_limit > 0 { ctx_limit } else if declared_ctx > 0 { declared_ctx } else { 272_000 };
            let effective_out = if out_limit > 0 { out_limit } else if declared_out > 0 { declared_out } else { 128_000 };
            json!({
                "id": id,
                "object": "model",
                "created": now,
                "owned_by": crate::config::PROVIDER_ID,
                "display_name": display,
                "name": display,
                "context_length": effective_ctx,
                "max_output_tokens": effective_out,
                "supported_reasoning_efforts": m.get("efforts").cloned().unwrap_or(json!(crate::config::VALID_EFFORTS)),
                "supported_service_tiers": m.get("serviceTiers").cloned().unwrap_or(json!(["fast"])),
            })
        })
        .collect();
    json!({ "object": "list", "data": data })
}
