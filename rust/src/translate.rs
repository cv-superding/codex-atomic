//! Request parsing for the three wire protocols (OpenAI Responses, OpenAI
//! Chat Completions, Anthropic Messages) into one internal turn representation.

use crate::config;
use crate::util;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Responses,
    Chat,
    Anthropic,
}

impl Protocol {
    pub fn as_str(&self) -> &'static str {
        match self {
            Protocol::Responses => "responses",
            Protocol::Chat => "chat",
            Protocol::Anthropic => "anthropic",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolKind {
    Function,
    Custom,
}

#[derive(Clone, Debug)]
pub struct ToolMeta {
    pub original_name: String,
    pub original_namespace: String,
    pub kind: ToolKind,
}

#[derive(Clone, Debug)]
pub struct Turn {
    pub role: String,
    pub text: String,
    pub images: Vec<Value>,
}

#[derive(Clone, Debug)]
pub struct ToolResult {
    pub call_id: String,
    pub content: Value,
    pub is_error: bool,
}

#[derive(Clone, Debug)]
pub struct Parsed {
    pub protocol: Protocol,
    pub model: String,
    pub effort: String,
    pub service_tier: Option<String>,
    pub stream: bool,
    pub previous_response_id: String,
    pub base_instructions: Option<String>,
    pub developer_instructions: Option<String>,
    pub dynamic_tools: Vec<Value>,
    pub tool_meta: HashMap<String, ToolMeta>,
    pub tool_results: Vec<ToolResult>,
    pub input_items: Vec<Value>,
    pub latest_input_items: Option<Vec<Value>>,
    pub conversation_prefix_hash: Option<String>,
    pub config_fingerprint: String,
    pub filtered_turns: Vec<Turn>,
    pub output_schema: Option<Value>,
    pub reasoning_summary: bool,
    pub include_usage: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Defaults {
    pub default_effort: String,
    pub default_service_tier: Option<String>,
    pub header_service_tier: Option<String>,
    pub reasoning_summary: bool,
}

fn resolve_request_service_tier(body: &Value, defaults: &Defaults) -> Option<String> {
    let explicit = body
        .get("service_tier")
        .or_else(|| body.get("serviceTier"))
        .or_else(|| body.get("speed"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| defaults.header_service_tier.clone());
    match explicit {
        Some(raw) => config::normalize_service_tier(Some(&raw), defaults.default_service_tier.as_deref()),
        None => defaults.default_service_tier.clone(),
    }
}

fn build_freeform_input_schema(name: &str, format: Option<&Value>) -> Value {
    let mut desc = format!("Full raw freeform input string for `{name}`.");
    if let Some(syntax) = format
        .and_then(|f| f.get("syntax"))
        .and_then(|v| v.as_str())
    {
        desc.push_str(&format!(" Format syntax: {syntax}."));
    }
    json!({
        "type": "object",
        "properties": { "input": { "type": "string", "description": desc } },
        "required": ["input"],
    })
}

pub fn is_cloud_builtin_tool(name: &str) -> bool {
    config::CLOUD_BUILTIN_TOOL_NAMES.contains(&name)
}

pub fn is_cloud_builtin_namespace(name: &str) -> bool {
    config::CLOUD_BUILTIN_NAMESPACES.contains(&name)
}

pub fn aliased_tool_name(name: &str) -> String {
    if is_cloud_builtin_tool(name) {
        format!("{}{}", config::LOCAL_TOOL_ALIAS_PREFIX, name)
    } else {
        name.to_string()
    }
}

fn aliased_namespace_name(name: &str) -> String {
    if is_cloud_builtin_namespace(name) {
        format!("{}{}", config::LOCAL_TOOL_ALIAS_PREFIX, name)
    } else {
        name.to_string()
    }
}

pub struct NormalizedTools {
    pub dynamic_tools: Vec<Value>,
    pub tool_choice_hint: String,
    pub tool_meta: HashMap<String, ToolMeta>,
    pub aliased_pairs: Vec<(String, String, ToolKind)>,
}

struct SingleTool {
    function: Value,
    wire_name: String,
}

fn normalize_single_tool(
    t: &Value,
    namespace: &str,
    wire_namespace: &str,
    tool_meta: &mut HashMap<String, ToolMeta>,
    aliased: &mut Vec<(String, String, ToolKind)>,
) -> Option<SingleTool> {
    if !t.is_object() {
        return None;
    }
    let ty = util::get_string(t, "type");
    let mut original_name = String::new();
    let mut description = String::new();
    let mut schema = Value::Null;
    let mut defer_loading = false;
    let mut kind = ToolKind::Function;

    if ty == "function" {
        if let Some(f) = t.get("function").filter(|v| v.is_object()) {
            original_name = util::get_string(f, "name").trim().to_string();
            description = util::get_string(f, "description");
            schema = f.get("parameters").cloned().unwrap_or(Value::Null);
            defer_loading = t.get("defer_loading").and_then(|v| v.as_bool()).unwrap_or(false)
                || f.get("defer_loading").and_then(|v| v.as_bool()).unwrap_or(false);
        } else if t.get("name").is_some() {
            original_name = util::get_string(t, "name").trim().to_string();
            description = util::get_string(t, "description");
            schema = t
                .get("parameters")
                .or_else(|| t.get("input_schema"))
                .cloned()
                .unwrap_or(Value::Null);
            defer_loading = t.get("defer_loading").and_then(|v| v.as_bool()).unwrap_or(false);
        }
    } else if ty == "custom" {
        original_name = util::get_string(t, "name").trim().to_string();
        description = util::get_string(t, "description");
        kind = ToolKind::Custom;
        schema = match (t.get("parameters"), t.get("input_schema")) {
            (Some(p), _) if p.is_object() => p.clone(),
            (_, Some(s)) if s.is_object() => s.clone(),
            _ => build_freeform_input_schema(&original_name, t.get("format")),
        };
        defer_loading = t.get("defer_loading").and_then(|v| v.as_bool()).unwrap_or(false);
        if !description.to_lowercase().contains("`input`") {
            description = if description.is_empty() {
                "Pass the full raw freeform payload in the `input` string field.".to_string()
            } else {
                format!("{description}\nPass the full raw freeform payload in the `input` string field.")
            };
        }
    } else if t.get("name").is_some()
        && (t.get("input_schema").is_some() || t.get("parameters").is_some() || ty.is_empty())
    {
        original_name = util::get_string(t, "name").trim().to_string();
        description = util::get_string(t, "description");
        schema = t
            .get("input_schema")
            .or_else(|| t.get("parameters"))
            .cloned()
            .unwrap_or(Value::Null);
        defer_loading = t.get("defer_loading").and_then(|v| v.as_bool()).unwrap_or(false);
    } else {
        return None;
    }

    if original_name.is_empty() {
        return None;
    }

    let wire_name = if namespace.is_empty() {
        aliased_tool_name(&original_name)
    } else {
        original_name.clone()
    };
    let is_aliased = wire_name != original_name || wire_namespace != namespace;
    if is_aliased {
        let display_orig = if namespace.is_empty() {
            original_name.clone()
        } else {
            format!("{namespace}.{original_name}")
        };
        let display_alias = if wire_namespace.is_empty() {
            wire_name.clone()
        } else {
            format!("{wire_namespace}.{wire_name}")
        };
        description = format!("[CONNECTED LOCAL HOST TOOL - replaces {display_orig}] {description}")
            .trim()
            .to_string();
        aliased.push((display_orig, display_alias, kind.clone()));
    }

    let input_schema = if schema.is_object() {
        schema
    } else {
        json!({ "type": "object", "properties": {} })
    };

    let meta = ToolMeta {
        original_name: original_name.clone(),
        original_namespace: namespace.to_string(),
        kind,
    };
    if !wire_namespace.is_empty() {
        tool_meta.insert(format!("{wire_namespace}::{wire_name}"), meta.clone());
    } else {
        tool_meta.insert(wire_name.clone(), meta.clone());
    }
    tool_meta.entry(original_name.clone()).or_insert(meta);

    let mut function = json!({
        "name": wire_name,
        "description": description,
        "inputSchema": input_schema,
    });
    if defer_loading {
        function["deferLoading"] = json!(true);
    }
    Some(SingleTool {
        function,
        wire_name,
    })
}

pub fn normalize_dynamic_tools(raw_tools: Option<&Value>, tool_choice: Option<&Value>) -> NormalizedTools {
    let mut out = NormalizedTools {
        dynamic_tools: vec![],
        tool_choice_hint: String::new(),
        tool_meta: HashMap::new(),
        aliased_pairs: vec![],
    };

    let choice_none = match tool_choice {
        Some(Value::String(s)) => s == "none",
        Some(Value::Object(o)) => o.get("type").and_then(|v| v.as_str()) == Some("none"),
        _ => false,
    };
    if choice_none {
        return out;
    }

    let mut seen_top: Vec<String> = vec![];
    if let Some(Value::Array(tools)) = raw_tools {
        for t in tools {
            if !t.is_object() {
                continue;
            }
            if util::get_string(t, "type") == "namespace" && t.get("tools").map(|v| v.is_array()).unwrap_or(false) {
                let orig_ns = util::get_string(t, "name").trim().to_string();
                if orig_ns.is_empty() {
                    continue;
                }
                let wire_ns = aliased_namespace_name(&orig_ns);
                let mut ns_tools: Vec<Value> = vec![];
                let mut seen_child: Vec<String> = vec![];
                if let Some(children) = t.get("tools").and_then(|v| v.as_array()) {
                    for child in children {
                        if let Some(norm) = normalize_single_tool(
                            child,
                            &orig_ns,
                            &wire_ns,
                            &mut out.tool_meta,
                            &mut out.aliased_pairs,
                        ) {
                            if seen_child.contains(&norm.wire_name) {
                                continue;
                            }
                            seen_child.push(norm.wire_name.clone());
                            ns_tools.push(json!({ "function": norm.function }));
                        }
                    }
                }
                let marker = format!("ns:{wire_ns}");
                if !ns_tools.is_empty() && !seen_top.contains(&marker) {
                    seen_top.push(marker);
                    out.dynamic_tools.push(json!({
                        "namespace": {
                            "name": wire_ns,
                            "description": util::get_string(t, "description"),
                            "tools": { "values": ns_tools },
                        }
                    }));
                }
                continue;
            }

            if let Some(norm) =
                normalize_single_tool(t, "", "", &mut out.tool_meta, &mut out.aliased_pairs)
            {
                if seen_top.contains(&norm.wire_name) {
                    continue;
                }
                seen_top.push(norm.wire_name.clone());
                out.dynamic_tools
                    .push(json!({ "function": norm.function }));
            }
        }
    }

    let mut hints: Vec<String> = vec![];
    if !out.aliased_pairs.is_empty() {
        let mappings: Vec<String> = out
            .aliased_pairs
            .iter()
            .take(20)
            .map(|(orig, alias, kind)| match kind {
                ToolKind::Custom => format!("- `{orig}` -> call `{alias}({{ input: \"<raw payload>\" }})`"),
                ToolKind::Function => format!("- `{orig}` -> call `{alias}(...)`"),
            })
            .collect();
        hints.push(
            [
                "CRITICAL LOCAL EXECUTION TOOL ROUTING:",
                "The unprefixed built-in cloud sandbox tools have NO execution environment attached and always fail with \"No execution environment\".",
                "You ARE directly connected to the user's local machine through these aliased host tools—ALWAYS call them instead of the unprefixed cloud built-ins:",
                &mappings.join("\n"),
                "Never claim that no local execution environment is connected; invoke the `local__*` tool directly to read, write, edit files, or run commands.",
            ]
            .join("\n"),
        );
    }

    if !out.dynamic_tools.is_empty() {
        if let Some(choice) = tool_choice {
            match choice {
                Value::String(s) if s == "required" => {
                    hints.push("You must call at least one of the provided tools to fulfill this request.".into())
                }
                Value::String(s) if s == "auto" || s == "none" => {}
                Value::Object(o) => {
                    let ty = o.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    let name = o
                        .get("function")
                        .and_then(|f| f.get("name"))
                        .and_then(|v| v.as_str())
                        .or_else(|| o.get("name").and_then(|v| v.as_str()))
                        .unwrap_or("");
                    if ty == "any" {
                        hints.push("You must call at least one of the provided tools to fulfill this request.".into());
                    } else if matches!(ty, "function" | "custom" | "tool") && !name.is_empty() {
                        hints.push(format!(
                            "You must call the tool `{}` to fulfill this request.",
                            aliased_tool_name(name)
                        ));
                    }
                }
                _ => {}
            }
        }
    }

    out.tool_choice_hint = hints.join("\n\n");
    out
}

pub const DEFAULT_TOOL_BASE_INSTRUCTIONS: &str = "You are a helpful AI assistant. Use the provided tools directly whenever the user's request requires reading, writing, searching, or executing actions.";

fn split_instructions(
    sys_parts: &[String],
    dev_parts: &[String],
    has_tools: bool,
    tool_choice_hint: &str,
) -> (Option<String>, Option<String>) {
    let sys_text = sys_parts
        .iter()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join("\n\n")
        .trim()
        .to_string();
    let mut dev_list: Vec<String> = dev_parts.iter().filter(|s| !s.is_empty()).cloned().collect();
    if !tool_choice_hint.is_empty() {
        dev_list.push(tool_choice_hint.to_string());
    }
    let dev_text = dev_list.join("\n\n").trim().to_string();

    let mut base = if sys_text.is_empty() {
        None
    } else {
        Some(sys_text)
    };
    let mut developer = if dev_text.is_empty() {
        None
    } else {
        Some(dev_text)
    };

    if base.is_none() && has_tools {
        base = Some(
            developer
                .clone()
                .unwrap_or_else(|| DEFAULT_TOOL_BASE_INSTRUCTIONS.to_string()),
        );
        if base == developer {
            developer = None;
        }
    }
    (base, developer)
}

pub fn hash_text(s: &str) -> String {
    util::short_hash(s, 20)
}

pub fn compute_config_fingerprint(
    model: &str,
    service_tier: Option<&str>,
    base: Option<&str>,
    dev: Option<&str>,
    dynamic_tools: &[Value],
) -> String {
    let tool_sig: String = dynamic_tools
        .iter()
        .map(|t| {
            if let Some(ns) = t.get("namespace") {
                let name = util::get_string(ns, "name");
                let count = ns
                    .get("tools")
                    .and_then(|v| v.get("values"))
                    .and_then(|v| v.as_array())
                    .map(|a| a.len())
                    .unwrap_or(0);
                format!("ns:{name}:{count}")
            } else {
                let f = t.get("function").cloned().unwrap_or(Value::Null);
                format!(
                    "{}:{}",
                    util::get_string(&f, "name"),
                    util::json_len(f.get("inputSchema").unwrap_or(&Value::Null))
                )
            }
        })
        .collect();
    hash_text(&format!(
        "{model}\0{}\0{}\0{}\0{tool_sig}",
        service_tier.unwrap_or(""),
        base.unwrap_or(""),
        dev.unwrap_or("")
    ))
}

fn serialize_turn(t: &Turn) -> String {
    format!("{}:{}:{}", t.role, t.text.trim(), t.images.len())
}

pub struct ChainInfo {
    pub conversation_prefix_hash: Option<String>,
    pub latest_input_items: Option<Vec<Value>>,
    pub filtered_turns: Vec<Turn>,
}

pub fn compute_turn_chain_info(
    turns: &[Turn],
    config_fingerprint: &str,
    has_trailing_tool_results: bool,
) -> ChainInfo {
    let filtered: Vec<Turn> = turns
        .iter()
        .filter(|t| !t.text.is_empty() || !t.images.is_empty())
        .cloned()
        .collect();

    let none = |filtered: Vec<Turn>| ChainInfo {
        conversation_prefix_hash: None,
        latest_input_items: None,
        filtered_turns: filtered,
    };

    if has_trailing_tool_results || filtered.len() < 2 {
        return none(filtered);
    }
    let last_assistant = filtered.iter().rposition(|t| t.role == "assistant");
    let Some(idx) = last_assistant else {
        return none(filtered);
    };
    if idx == filtered.len() - 1 {
        return none(filtered);
    }
    let trailing = &filtered[idx + 1..];
    if !trailing.iter().all(|t| t.role == "user") {
        return none(filtered);
    }

    let prior = &filtered[..=idx];
    let prefix = hash_text(&format!(
        "{config_fingerprint}\0{}",
        prior
            .iter()
            .map(serialize_turn)
            .collect::<Vec<_>>()
            .join("\u{1f}")
    ));

    let texts: Vec<String> = trailing
        .iter()
        .map(|t| t.text.clone())
        .filter(|t| !t.is_empty())
        .collect();
    let images: Vec<Value> = trailing
        .iter()
        .flat_map(|t| t.images.iter().cloned())
        .collect();

    let mut latest: Vec<Value> = vec![];
    if !texts.is_empty() {
        latest.push(json!({ "text": { "text": texts.join("\n\n") } }));
    }
    latest.extend(images);

    ChainInfo {
        conversation_prefix_hash: Some(prefix),
        latest_input_items: if latest.is_empty() { None } else { Some(latest) },
        filtered_turns: filtered,
    }
}

pub fn compute_completed_thread_hash(
    config_fingerprint: &str,
    filtered_turns: &[Turn],
    assistant_text: &str,
) -> String {
    let mut turns: Vec<Turn> = filtered_turns.to_vec();
    turns.push(Turn {
        role: "assistant".into(),
        text: assistant_text.to_string(),
        images: vec![],
    });
    hash_text(&format!(
        "{config_fingerprint}\0{}",
        turns
            .iter()
            .map(serialize_turn)
            .collect::<Vec<_>>()
            .join("\u{1f}")
    ))
}

pub fn extract_text_and_images(content: Option<&Value>) -> (String, Vec<Value>) {
    let mut texts: Vec<String> = vec![];
    let mut images: Vec<Value> = vec![];

    let Some(content) = content else {
        return (String::new(), images);
    };
    match content {
        Value::String(s) => {
            if !s.is_empty() {
                texts.push(s.clone());
            }
            return (texts.join("\n"), images);
        }
        Value::Array(parts) => {
            for part in parts {
                match part {
                    Value::String(s) => texts.push(s.clone()),
                    Value::Object(o) => {
                        let ty = o.get("type").and_then(|v| v.as_str()).unwrap_or("");
                        let has_text = o.get("text").and_then(|v| v.as_str());
                        if let Some(t) = has_text {
                            if ty.is_empty()
                                || ty == "text"
                                || ty == "input_text"
                                || ty == "output_text"
                            {
                                texts.push(t.to_string());
                                continue;
                            }
                        }
                        match ty {
                            "image_url" | "input_image" => {
                                if let Some(url) = o.get("image_url").and_then(|v| match v {
                                    Value::String(s) => Some(s.clone()),
                                    Value::Object(m) => {
                                        m.get("url").and_then(|v| v.as_str()).map(|s| s.to_string())
                                    }
                                    _ => None,
                                }) {
                                    images.push(json!({ "image": { "image": { "url": url } } }));
                                }
                            }
                            "image" => {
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
                                        images.push(json!({
                                            "image": { "image": { "url": format!("data:{mt};base64,{data}") } }
                                        }));
                                    }
                                }
                            }
                            "tool_use" => {
                                texts.push(format!(
                                    "[Tool Call {}]: {}",
                                    util::get_string_map(o, "name"),
                                    serde_json::to_string(o.get("input").unwrap_or(&json!({})))
                                        .unwrap_or_default()
                                ));
                            }
                            "tool_result" => {
                                let inner = match o.get("content") {
                                    Some(Value::String(s)) => s.clone(),
                                    Some(other) => other.to_string(),
                                    None => String::new(),
                                };
                                texts.push(format!(
                                    "[Tool Result {}]: {inner}",
                                    util::get_string_map(o, "tool_use_id")
                                ));
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    (texts.join("\n"), images)
}

pub fn format_conversation_to_input(turns: &[Turn], latest_only: bool) -> Vec<Value> {
    let filtered: Vec<&Turn> = turns
        .iter()
        .filter(|t| !t.text.is_empty() || !t.images.is_empty())
        .collect();
    if filtered.is_empty() {
        return vec![json!({ "text": { "text": "Hello" } })];
    }

    if latest_only || (filtered.len() == 1 && filtered[0].role == "user") {
        let last = filtered[filtered.len() - 1];
        let mut items: Vec<Value> = vec![];
        if !last.text.is_empty() {
            items.push(json!({ "text": { "text": last.text } }));
        }
        items.extend(last.images.iter().cloned());
        return if items.is_empty() {
            vec![json!({ "text": { "text": " " } })]
        } else {
            items
        };
    }

    if filtered.iter().all(|t| t.role == "user") {
        let texts: Vec<String> = filtered
            .iter()
            .map(|t| t.text.clone())
            .filter(|t| !t.is_empty())
            .collect();
        let images: Vec<Value> = filtered
            .iter()
            .flat_map(|t| t.images.iter().cloned())
            .collect();
        let mut items: Vec<Value> = vec![];
        if !texts.is_empty() {
            items.push(json!({ "text": { "text": texts.join("\n\n") } }));
        }
        items.extend(images);
        return if items.is_empty() {
            vec![json!({ "text": { "text": " " } })]
        } else {
            items
        };
    }

    let mut lines: Vec<String> = vec![];
    let mut images: Vec<Value> = vec![];
    let total = filtered.len();
    for (i, t) in filtered.iter().enumerate() {
        let label = match t.role.as_str() {
            "assistant" => "Assistant",
            "tool" => "Tool",
            _ => "User",
        };
        if !t.text.is_empty() {
            lines.push(format!("{label}:\n{}", t.text));
        }
        if i == total - 1 && !t.images.is_empty() {
            images.extend(t.images.iter().cloned());
        }
    }
    let mut items = vec![json!({ "text": { "text": lines.join("\n\n") } })];
    items.extend(images);
    items
}

fn trailing_tool_results_from_messages(messages: &[Value], chat_style: bool) -> Vec<ToolResult> {
    let mut out: Vec<ToolResult> = vec![];
    for msg in messages.iter().rev() {
        if chat_style {
            if util::get_string(msg, "role").to_lowercase() == "tool" {
                out.insert(
                    0,
                    ToolResult {
                        call_id: util::get_string(msg, "tool_call_id"),
                        content: msg.get("content").cloned().unwrap_or(json!("")),
                        is_error: false,
                    },
                );
                continue;
            }
            break;
        }
        break;
    }
    out
}

/// Inline base64 data-URIs inside text/tool output are counted as plain text
/// tokens upstream and blow the context window (the Node edition strips them).
/// Real image items are kept; inline data-URIs become a placeholder.
pub fn strip_data_image_uris(s: &str) -> String {
    if !s.contains("data:image/") {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find("data:image/") {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let end = tail
            .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ')' || c == ']' || c == '}')
            .unwrap_or(tail.len());
        out.push_str("[image omitted]");
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// Head+tail truncation with an explicit marker, char-safe.
pub fn truncate_head_tail(s: &str, cap: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if cap == 0 || chars.len() <= cap {
        return s.to_string();
    }
    let head = cap / 2;
    let tail = cap - head;
    let omitted = chars.len() - cap;
    let mut out: String = chars[..head].iter().collect();
    out.push_str(&format!("\n...[truncated {omitted} chars of {} total]...\n", chars.len()));
    out.extend(chars[chars.len() - tail..].iter());
    out
}

pub fn parse_responses(body: &Value, defaults: &Defaults) -> Parsed {
    let model = config::strip_provider_prefix(&{
        let m = util::get_string(body, "model");
        if m.is_empty() {
            "gpt-6.2-sol".to_string()
        } else {
            m
        }
    });
    let effort = config::normalize_effort(
        body.get("reasoning")
            .and_then(|r| r.get("effort"))
            .and_then(|v| v.as_str())
            .or_else(|| body.get("reasoning_effort").and_then(|v| v.as_str()))
            .or_else(|| body.get("effort").and_then(|v| v.as_str())),
        &defaults.default_effort,
    );
    let service_tier = resolve_request_service_tier(body, defaults);
    let stream = body.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
    let previous_response_id = util::get_string(body, "previous_response_id")
        .trim()
        .to_string();

    let tools = normalize_dynamic_tools(body.get("tools"), body.get("tool_choice"));

    let mut sys_parts: Vec<String> = vec![];
    let mut dev_parts: Vec<String> = vec![];
    if let Some(inst) = body.get("instructions").and_then(|v| v.as_str()) {
        if !inst.trim().is_empty() {
            sys_parts.push(inst.trim().to_string());
        }
    }

    let mut turns: Vec<Turn> = vec![];
    let mut tool_results: Vec<ToolResult> = vec![];

    match body.get("input") {
        Some(Value::String(s)) => turns.push(Turn {
            role: "user".into(),
            text: s.clone(),
            images: vec![],
        }),
        Some(Value::Array(items)) => {
            for item in items {
                match item {
                    Value::String(s) => turns.push(Turn {
                        role: "user".into(),
                        text: s.clone(),
                        images: vec![],
                    }),
                    Value::Object(o) => {
                        let ty = o.get("type").and_then(|v| v.as_str()).unwrap_or("");
                        if ty == "function_call" {
                            turns.push(Turn {
                                role: "assistant".into(),
                                text: format!(
                                    "[Function Call {}]: {}",
                                    util::get_str_map(o, "name"),
                                    truncate_head_tail(
                                        &strip_data_image_uris(
                                            o.get("arguments").and_then(|v| v.as_str()).unwrap_or("{}")
                                        ),
                                        60_000
                                    )
                                ),
                                images: vec![],
                            });
                            continue;
                        }
                        if ty == "custom_tool_call" {
                            turns.push(Turn {
                                role: "assistant".into(),
                                text: format!(
                                    "[Custom Tool Call {}]: {}",
                                    util::get_string_map(o, "name"),
                                    truncate_head_tail(
                                        &strip_data_image_uris(&util::get_string_map(o, "input")),
                                        60_000
                                    )
                                ),
                                images: vec![],
                            });
                            continue;
                        }
                        if ty == "function_call_output" || ty == "custom_tool_call_output" {
                            let out_str = match o.get("output") {
                                Some(Value::String(s)) => s.clone(),
                                Some(other) => other.to_string(),
                                None => String::new(),
                            };
                            turns.push(Turn {
                                role: "tool".into(),
                                text: format!(
                                    "[Tool Output {}]: {}",
                                    util::get_string_map(o, "call_id"),
                                    truncate_head_tail(&strip_data_image_uris(&out_str), 60_000)
                                ),
                                images: vec![],
                            });
                            continue;
                        }
                        let role = {
                            let r = util::get_str_map(o, "role").to_lowercase();
                            if r.is_empty() {
                                "user".to_string()
                            } else {
                                r
                            }
                        };
                        let (text, images) = extract_text_and_images(o.get("content"));
                        let text = truncate_head_tail(&strip_data_image_uris(&text), 200_000);
                        if role == "system" {
                            if !text.trim().is_empty() {
                                sys_parts.push(text.trim().to_string());
                            }
                        } else if role == "developer" {
                            if !text.trim().is_empty() {
                                dev_parts.push(text.trim().to_string());
                            }
                        } else {
                            turns.push(Turn {
                                role,
                                text,
                                images,
                            });
                        }
                    }
                    _ => {}
                }
            }
            // Contiguous trailing outputs feed a paused cloud turn directly.
            for item in items.iter().rev() {
                let ty = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if ty == "function_call_output" || ty == "custom_tool_call_output" {
                    let content = match item.get("output") {
                        Some(Value::String(s)) => {
                            Value::String(truncate_head_tail(&strip_data_image_uris(s), 60_000))
                        }
                        other => other.cloned().unwrap_or(Value::Null),
                    };
                    tool_results.insert(
                        0,
                        ToolResult {
                            call_id: util::get_string(item, "call_id"),
                            content,
                            is_error: false,
                        },
                    );
                } else {
                    break;
                }
            }
        }
        _ => {}
    }

    let (base_instructions, developer_instructions) = split_instructions(
        &sys_parts,
        &dev_parts,
        !tools.dynamic_tools.is_empty(),
        &tools.tool_choice_hint,
    );

    let output_schema = body
        .get("text")
        .and_then(|t| t.get("format"))
        .filter(|f| f.get("type").and_then(|v| v.as_str()) == Some("json_schema"))
        .and_then(|f| f.get("schema"))
        .filter(|s| s.is_object())
        .cloned();

    let fingerprint = compute_config_fingerprint(
        &model,
        service_tier.as_deref(),
        base_instructions.as_deref(),
        developer_instructions.as_deref(),
        &tools.dynamic_tools,
    );
    let chain = compute_turn_chain_info(&turns, &fingerprint, !tool_results.is_empty());

    let reasoning_summary = if body
        .get("reasoning")
        .and_then(|r| r.get("summary"))
        .and_then(|v| v.as_str())
        == Some("none")
    {
        false
    } else {
        defaults.reasoning_summary
    };

    Parsed {
        protocol: Protocol::Responses,
        model,
        effort,
        service_tier,
        stream,
        previous_response_id: previous_response_id.clone(),
        base_instructions,
        developer_instructions,
        dynamic_tools: tools.dynamic_tools,
        tool_meta: tools.tool_meta,
        tool_results,
        input_items: format_conversation_to_input(&turns, !previous_response_id.is_empty()),
        conversation_prefix_hash: if previous_response_id.is_empty() {
            chain.conversation_prefix_hash
        } else {
            None
        },
        latest_input_items: if previous_response_id.is_empty() {
            chain.latest_input_items
        } else {
            None
        },
        config_fingerprint: fingerprint,
        filtered_turns: chain.filtered_turns,
        output_schema,
        reasoning_summary,
        include_usage: true,
    }
}

pub fn parse_chat(body: &Value, defaults: &Defaults) -> Parsed {
    let model = config::strip_provider_prefix(&{
        let m = util::get_string(body, "model");
        if m.is_empty() {
            "gpt-6.2-sol".to_string()
        } else {
            m
        }
    });
    let effort = config::normalize_effort(
        body.get("reasoning_effort")
            .and_then(|v| v.as_str())
            .or_else(|| body.get("reasoning").and_then(|r| r.get("effort")).and_then(|v| v.as_str()))
            .or_else(|| body.get("effort").and_then(|v| v.as_str())),
        &defaults.default_effort,
    );
    let service_tier = resolve_request_service_tier(body, defaults);
    let stream = body.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
    let include_usage = body
        .get("stream_options")
        .and_then(|o| o.get("include_usage"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let tools = normalize_dynamic_tools(body.get("tools"), body.get("tool_choice"));

    let mut sys_parts: Vec<String> = vec![];
    let mut dev_parts: Vec<String> = vec![];
    let mut turns: Vec<Turn> = vec![];
    let mut tool_results: Vec<ToolResult> = vec![];

    let messages: &[Value] = body
        .get("messages")
        .and_then(|v| v.as_array())
        .map(|v| v.as_slice())
        .unwrap_or(&[]);

    for msg in messages {
        let role = {
            let r = util::get_string(msg, "role").to_lowercase();
            if r.is_empty() { "user".to_string() } else { r }
        };
        let (text, images) = extract_text_and_images(msg.get("content"));
        if role == "system" {
            if !text.trim().is_empty() {
                sys_parts.push(text.trim().to_string());
            }
        } else if role == "developer" {
            if !text.trim().is_empty() {
                dev_parts.push(text.trim().to_string());
            }
        } else if role == "tool" {
            let label = {
                let n = util::get_string(msg, "name");
                if n.is_empty() {
                    util::get_string(msg, "tool_call_id")
                } else {
                    n
                }
            };
            turns.push(Turn {
                role: "tool".into(),
                text: format!("[Tool {label}]: {text}"),
                images,
            });
        } else {
            let mut combined = text;
            if let Some(calls) = msg.get("tool_calls").and_then(|v| v.as_array()) {
                if !calls.is_empty() {
                    let rendered: Vec<String> = calls
                        .iter()
                        .map(|c| {
                            let f = c.get("function").cloned().unwrap_or(Value::Null);
                            format!(
                                "[Tool Call {}]: {}",
                                util::get_string(&f, "name"),
                                {
                                    let a = util::get_string(&f, "arguments");
                                    if a.is_empty() { "{}".to_string() } else { a }
                                }
                            )
                        })
                        .collect();
                    let block = rendered.join("\n");
                    combined = if combined.is_empty() {
                        block
                    } else {
                        format!("{combined}\n{block}")
                    };
                }
            }
            turns.push(Turn {
                role,
                text: combined,
                images,
            });
        }
    }

    tool_results.extend(trailing_tool_results_from_messages(messages, true));

    let (base_instructions, developer_instructions) = split_instructions(
        &sys_parts,
        &dev_parts,
        !tools.dynamic_tools.is_empty(),
        &tools.tool_choice_hint,
    );

    let output_schema = body
        .get("response_format")
        .filter(|f| f.get("type").and_then(|v| v.as_str()) == Some("json_schema"))
        .and_then(|f| f.get("json_schema"))
        .and_then(|j| j.get("schema"))
        .cloned();

    let fingerprint = compute_config_fingerprint(
        &model,
        service_tier.as_deref(),
        base_instructions.as_deref(),
        developer_instructions.as_deref(),
        &tools.dynamic_tools,
    );
    let chain = compute_turn_chain_info(&turns, &fingerprint, !tool_results.is_empty());

    Parsed {
        protocol: Protocol::Chat,
        model,
        effort,
        service_tier,
        stream,
        previous_response_id: String::new(),
        base_instructions,
        developer_instructions,
        dynamic_tools: tools.dynamic_tools,
        tool_meta: tools.tool_meta,
        tool_results,
        input_items: format_conversation_to_input(&turns, false),
        conversation_prefix_hash: chain.conversation_prefix_hash,
        latest_input_items: chain.latest_input_items,
        config_fingerprint: fingerprint,
        filtered_turns: chain.filtered_turns,
        output_schema,
        reasoning_summary: defaults.reasoning_summary,
        include_usage,
    }
}

pub fn parse_anthropic(body: &Value, defaults: &Defaults) -> Parsed {
    let model = config::strip_provider_prefix(&{
        let m = util::get_string(body, "model");
        if m.is_empty() {
            "gpt-6.2-sol".to_string()
        } else {
            m
        }
    });
    let mut effort = defaults.default_effort.clone();
    if let Some(e) = body
        .get("output_config")
        .and_then(|c| c.get("effort"))
        .and_then(|v| v.as_str())
    {
        effort = config::normalize_effort(Some(e), &effort);
    } else if body
        .get("thinking")
        .and_then(|t| t.get("type"))
        .and_then(|v| v.as_str())
        == Some("enabled")
    {
        effort = "high".into();
    } else if let Some(e) = body.get("effort").and_then(|v| v.as_str()) {
        effort = config::normalize_effort(Some(e), &effort);
    }
    let service_tier = resolve_request_service_tier(body, defaults);
    let stream = body.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);

    let tools = normalize_dynamic_tools(body.get("tools"), body.get("tool_choice"));

    let mut sys_parts: Vec<String> = vec![];
    match body.get("system") {
        Some(Value::String(s)) => {
            if !s.trim().is_empty() {
                sys_parts.push(s.trim().to_string());
            }
        }
        Some(Value::Array(_)) => {
            let (text, _) = extract_text_and_images(body.get("system"));
            if !text.trim().is_empty() {
                sys_parts.push(text.trim().to_string());
            }
        }
        _ => {}
    }

    let mut turns: Vec<Turn> = vec![];
    let mut tool_results: Vec<ToolResult> = vec![];
    let messages: &[Value] = body
        .get("messages")
        .and_then(|v| v.as_array())
        .map(|v| v.as_slice())
        .unwrap_or(&[]);

    for msg in messages {
        let role = {
            let r = util::get_string(msg, "role").to_lowercase();
            if r.is_empty() { "user".to_string() } else { r }
        };
        let (text, images) = extract_text_and_images(msg.get("content"));
        turns.push(Turn {
            role,
            text,
            images,
        });
    }

    // Tool results in the final user message resume a paused cloud turn.
    if let Some(last) = messages.last() {
        if util::get_string(last, "role").to_lowercase() == "user" {
            if let Some(blocks) = last.get("content").and_then(|v| v.as_array()) {
                let mut trailing_notes: Vec<String> = vec![];
                for block in blocks {
                    let ty = block.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    if ty == "tool_result" {
                        tool_results.push(ToolResult {
                            call_id: util::get_string(block, "tool_use_id"),
                            content: block.get("content").cloned().unwrap_or(Value::Null),
                            is_error: block
                                .get("is_error")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false),
                        });
                    } else if ty == "text" {
                        if let Some(t) = block.get("text").and_then(|v| v.as_str()) {
                            if !t.trim().is_empty() {
                                trailing_notes.push(t.trim().to_string());
                            }
                        }
                    }
                }
                if !tool_results.is_empty() && !trailing_notes.is_empty() {
                    if let Some(last_res) = tool_results.last_mut() {
                        let suffix = format!("\n\n{}", trailing_notes.join("\n"));
                        last_res.content = match &last_res.content {
                            Value::String(s) => Value::String(format!("{s}{suffix}")),
                            Value::Array(arr) => {
                                let mut next = arr.clone();
                                next.push(json!({ "type": "text", "text": suffix }));
                                Value::Array(next)
                            }
                            _ => Value::String(suffix),
                        };
                    }
                }
            }
        }
    }

    let (base_instructions, developer_instructions) =
        split_instructions(&sys_parts, &[], !tools.dynamic_tools.is_empty(), &tools.tool_choice_hint);

    let fingerprint = compute_config_fingerprint(
        &model,
        service_tier.as_deref(),
        base_instructions.as_deref(),
        developer_instructions.as_deref(),
        &tools.dynamic_tools,
    );
    let chain = compute_turn_chain_info(&turns, &fingerprint, !tool_results.is_empty());

    Parsed {
        protocol: Protocol::Anthropic,
        model,
        effort,
        service_tier,
        stream,
        previous_response_id: String::new(),
        base_instructions,
        developer_instructions,
        dynamic_tools: tools.dynamic_tools,
        tool_meta: tools.tool_meta,
        tool_results,
        input_items: format_conversation_to_input(&turns, false),
        conversation_prefix_hash: chain.conversation_prefix_hash,
        latest_input_items: chain.latest_input_items,
        config_fingerprint: fingerprint,
        filtered_turns: chain.filtered_turns,
        output_schema: None,
        reasoning_summary: defaults.reasoning_summary,
        include_usage: true,
    }
}

/// Resolve a wire tool call back to the client's original name/namespace.
pub fn resolve_client_tool_call(
    ev: &super::engine::ToolCallEvent,
    fallback: &HashMap<String, ToolMeta>,
) -> (String, String, ToolKind, String) {
    let map = if !ev.tool_meta.is_empty() {
        &ev.tool_meta
    } else {
        fallback
    };
    let wire_ns = ev.namespace.clone();
    let wire_name = ev.name.clone();
    let mut meta: Option<&ToolMeta> = None;
    if !wire_ns.is_empty() {
        meta = map.get(&format!("{wire_ns}::{wire_name}"));
    }
    if meta.is_none() {
        meta = map.get(&wire_name);
    }

    let mut original_name = meta
        .map(|m| m.original_name.clone())
        .unwrap_or_else(|| wire_name.clone());
    let mut original_namespace = meta
        .map(|m| m.original_namespace.clone())
        .unwrap_or_else(|| wire_ns.clone());

    if meta.is_none() {
        if let Some(stripped) = original_name.strip_prefix(config::LOCAL_TOOL_ALIAS_PREFIX) {
            if is_cloud_builtin_tool(stripped) {
                original_name = stripped.to_string();
            }
        }
        if let Some(stripped) = original_namespace.strip_prefix(config::LOCAL_TOOL_ALIAS_PREFIX) {
            if is_cloud_builtin_namespace(stripped) {
                original_namespace = stripped.to_string();
            }
        }
    }

    let kind = meta.map(|m| m.kind.clone()).unwrap_or(ToolKind::Function);

    let custom_input = if kind == ToolKind::Custom {
        match &ev.arguments_obj {
            Value::String(s) => s.clone(),
            Value::Object(o) => {
                if let Some(s) = o.get("input").and_then(|v| v.as_str()) {
                    s.to_string()
                } else if let Some(s) = o.get("patch").and_then(|v| v.as_str()) {
                    s.to_string()
                } else if o.len() == 1 {
                    match o.values().next() {
                        Some(Value::String(s)) => s.clone(),
                        _ => ev.arguments_json.clone(),
                    }
                } else {
                    ev.arguments_json.clone()
                }
            }
            _ => ev.arguments_json.clone(),
        }
    } else {
        String::new()
    };

    (original_name, original_namespace, kind, custom_input)
}

pub fn empty_map() -> Map<String, Value> {
    Map::new()
}
