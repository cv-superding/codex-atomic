//! Constants and filesystem layout. Defaults mirror the JS implementation so an
//! existing `~/.config/magpie/codex-atomic-state.json` keeps working.

use std::path::PathBuf;

pub const PROVIDER_ID: &str = "codex-atomic";
pub const PROVIDER_NAME: &str = "Codex Atomic";
pub const DISPLAY_PREFIX: &str = "Codex Atomic · ";

pub const ASB_BASE_URL: &str = "https://codex-cloud-backend.chatgpt.com";
pub const ASB_GRPC_URL: &str = "https://codex-cloud-backend.chatgpt.com/grpc";
pub const CHATGPT_WHAM_USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";

pub const OAUTH_TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
pub const OAUTH_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";

pub const DEFAULT_LOCAL_HOST: &str = "127.0.0.1";
pub const DEFAULT_LOCAL_PORT: u16 = 14336;

pub const CODEX_ORIGINATOR: &str = "Codex Desktop";
pub const CODEX_PRODUCT_SKU: &str = "codex";
pub const CODEX_USER_AGENT: &str = "Codex Desktop/26.1201.41126 (Windows; x86_64)";

pub mod rpc {
    pub const LIST_MODELS: &str = "/oaiproto.codex_app_server_backend.DiscoveryService/ListModels";
    pub const READ_RATE_LIMITS: &str =
        "/oaiproto.codex_app_server_backend.DiscoveryService/ReadAccountRateLimits";
    pub const PREWARM: &str = "/oaiproto.codex_app_server_backend.ThreadService/Prewarm";
    pub const RESUME: &str = "/oaiproto.codex_app_server_backend.ThreadService/Resume";
    pub const ATTACH: &str = "/oaiproto.codex_app_server_backend.ThreadService/Attach";
    pub const ADD_USER_MESSAGE: &str =
        "/oaiproto.codex_app_server_backend.ThreadService/AddUserMessage";
    pub const RESPOND_SERVER_REQUEST: &str =
        "/oaiproto.codex_app_server_backend.ThreadService/RespondServerRequest";
    pub const INTERRUPT_TURN: &str =
        "/oaiproto.codex_app_server_backend.ThreadService/InterruptTurn";
    pub const LIST_THREADS: &str = "/oaiproto.codex_app_server_backend.ThreadService/ListThreads";
}

pub const VALID_EFFORTS: [&str; 6] = ["low", "medium", "high", "xhigh", "max", "ultra"];

/// Tools the cloud sandbox owns. A client tool with one of these names is
/// shadowed (and fails with "No execution environment"), so they get aliased.
pub const LOCAL_TOOL_ALIAS_PREFIX: &str = "local__";
pub const CLOUD_BUILTIN_TOOL_NAMES: [&str; 29] = [
    "exec_command",
    "write_stdin",
    "apply_patch",
    "view_image",
    "list_mcp_resources",
    "list_mcp_resource_templates",
    "read_mcp_resource",
    "wait_for_environment",
    "clock__curr_time",
    "image_gen__imagegen",
    "message_user__request_user_input",
    "exec",
    "wait",
    "request_user_input_async",
    "send_message_to_user_async",
    "spawn_agent",
    "send_message",
    "wait_agent",
    "list_agents",
    "interrupt_agent",
    "followup_task",
    "shell",
    "shell_command",
    "local_shell",
    "update_plan",
    "request_user_input",
    "send_input",
    "close_agent",
    "resume_agent",
];
pub const CLOUD_BUILTIN_NAMESPACES: [&str; 2] = ["functions", "collaboration"];

pub fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn config_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("MAGPIE_CONFIG_DIR") {
        let p = PathBuf::from(p);
        if !p.as_os_str().is_empty() {
            return p;
        }
    }
    home_dir().join(".config").join("magpie")
}

pub fn state_path() -> PathBuf {
    if let Some(p) = std::env::var_os("CODEX_ATOMIC_STATE_PATH") {
        let p = PathBuf::from(p);
        if !p.as_os_str().is_empty() {
            return p;
        }
    }
    config_dir().join("codex-atomic-state.json")
}

pub fn codex_home() -> PathBuf {
    if let Some(p) = std::env::var_os("CODEX_HOME") {
        let p = PathBuf::from(p);
        if !p.as_os_str().is_empty() {
            return p;
        }
    }
    home_dir().join(".codex")
}

pub fn codex_auth_path() -> PathBuf {
    if let Some(p) = std::env::var_os("CODEX_AUTH_PATH") {
        let p = PathBuf::from(p);
        if !p.as_os_str().is_empty() {
            return p;
        }
    }
    codex_home().join("auth.json")
}

pub fn magpie_logins_path() -> PathBuf {
    if let Some(p) = std::env::var_os("MAGPIE_LOGINS_PATH") {
        let p = PathBuf::from(p);
        if !p.as_os_str().is_empty() {
            return p;
        }
    }
    config_dir().join("logins.json")
}

pub fn default_port() -> u16 {
    std::env::var("CODEX_ATOMIC_PORT")
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
        .unwrap_or(DEFAULT_LOCAL_PORT)
}

pub fn default_host() -> String {
    std::env::var("CODEX_ATOMIC_HOST")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_LOCAL_HOST.to_string())
}

pub fn normalize_effort(raw: Option<&str>, fallback: &str) -> String {
    let Some(raw) = raw else {
        return fallback.to_string();
    };
    let v = raw.trim().to_lowercase();
    if v.is_empty() {
        return fallback.to_string();
    }
    if VALID_EFFORTS.contains(&v.as_str()) {
        return v;
    }
    match v.as_str() {
        "minimal" | "none" => "low".into(),
        "extra_high" | "extra-high" | "very_high" => "xhigh".into(),
        _ => fallback.to_string(),
    }
}

pub fn normalize_service_tier(raw: Option<&str>, fallback: Option<&str>) -> Option<String> {
    let Some(raw) = raw else {
        return fallback.map(|s| s.to_string());
    };
    let v = raw.trim().to_lowercase();
    if v.is_empty() {
        return fallback.map(|s| s.to_string());
    }
    match v.as_str() {
        "default" | "standard" | "auto" | "none" | "off" => None,
        "priority" | "fast" => Some("fast".into()),
        "flex" => Some("flex".into()),
        "ultrafast" => Some("ultrafast".into()),
        _ => fallback.map(|s| s.to_string()),
    }
}

/// What the gateway advertises as context window / max output. Precedence:
/// env var (`CODEX_ATOMIC_CONTEXT` / `CODEX_ATOMIC_MAX_OUTPUT`) > state
/// `limits.{context,maxOutput}` > the per-model catalog value > fallback.
///
/// This only changes the number handed to clients (and what the console and
/// the magpie plugin publish) — the hard ceiling still belongs to the upstream
/// account, so raising it past the real window just moves the failure there.
pub fn effective_limit(env_key: &str, state_value: i64, declared: i64, fallback: i64) -> i64 {
    if let Ok(raw) = std::env::var(env_key) {
        if let Ok(n) = raw.trim().parse::<i64>() {
            if n > 0 {
                return n;
            }
        }
    }
    if state_value > 0 {
        return state_value;
    }
    if declared > 0 {
        return declared;
    }
    fallback
}

pub fn strip_provider_prefix(model_id: &str) -> String {    let mut m = model_id.trim();
    let lower = m.to_lowercase();
    if lower.starts_with(&format!("{PROVIDER_ID}/")) {
        m = &m[PROVIDER_ID.len() + 1..];
    }
    if let Some(rest) = m.strip_prefix(DISPLAY_PREFIX) {
        let label = rest.trim().to_lowercase();
        if let Some(hit) = default_models()
            .into_iter()
            .find(|x| x.display_name.to_lowercase() == label)
        {
            return hit.id;
        }
    }
    if m.is_empty() {
        "gpt-6.2-sol".into()
    } else {
        m.to_string()
    }
}

#[derive(Clone, Debug)]
pub struct ModelInfo {
    pub id: String,
    pub display_name: String,
    pub context: i64,
    pub output: i64,
    pub efforts: Vec<String>,
    pub default_effort: String,
    pub family: String,
    pub latest: bool,
    pub image: bool,
}

impl ModelInfo {
    pub fn to_json(&self, selected: bool) -> serde_json::Value {
        serde_json::json!({
            "id": self.id,
            "displayName": self.display_name,
            "name": format!("{DISPLAY_PREFIX}{}", self.display_name),
            "context": self.context,
            "output": self.output,
            "efforts": self.efforts,
            "defaultEffort": self.default_effort,
            "family": self.family,
            "latest": self.latest,
            "image": self.image,
            "selected": selected,
            "usageCount": 0,
            "lastTest": serde_json::Value::Null,
        })
    }
}

pub fn default_models() -> Vec<ModelInfo> {
    let all = || {
        VALID_EFFORTS
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
    };
    let five = || {
        VALID_EFFORTS
            .iter()
            .take(5)
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
    };
    vec![
        ModelInfo {
            id: "gpt-6.2-sol".into(),
            display_name: "GPT-6.2-Sol".into(),
            context: 500_000,
            output: 128_000,
            efforts: all(),
            default_effort: "medium".into(),
            family: "6.2".into(),
            latest: true,
            image: true,
        },
        ModelInfo {
            id: "gpt-6.2-astra".into(),
            display_name: "GPT-6.2-Astra".into(),
            context: 272_000,
            output: 128_000,
            efforts: all(),
            default_effort: "high".into(),
            family: "6.2".into(),
            latest: true,
            image: true,
        },
        ModelInfo {
            id: "gpt-6.1-terra".into(),
            display_name: "GPT-6.1 Terra".into(),
            context: 272_000,
            output: 128_000,
            efforts: all(),
            default_effort: "medium".into(),
            family: "6.1".into(),
            latest: true,
            image: true,
        },
        ModelInfo {
            id: "gpt-6.1-sol".into(),
            display_name: "GPT-6.1-Sol".into(),
            context: 272_000,
            output: 128_000,
            efforts: all(),
            default_effort: "medium".into(),
            family: "6.1".into(),
            latest: false,
            image: true,
        },
        ModelInfo {
            id: "gpt-6-sol".into(),
            display_name: "GPT-6-Sol".into(),
            context: 272_000,
            output: 128_000,
            efforts: all(),
            default_effort: "medium".into(),
            family: "6.0".into(),
            latest: false,
            image: true,
        },
        ModelInfo {
            id: "gpt-6-luna".into(),
            display_name: "GPT-6-Luna".into(),
            context: 272_000,
            output: 128_000,
            efforts: five(),
            default_effort: "low".into(),
            family: "6.0".into(),
            latest: true,
            image: true,
        },
        ModelInfo {
            id: "gpt-6-astra".into(),
            display_name: "GPT-6-Astra".into(),
            context: 272_000,
            output: 128_000,
            efforts: all(),
            default_effort: "high".into(),
            family: "6.0".into(),
            latest: false,
            image: true,
        },
        ModelInfo {
            id: "gpt-5.6-luna".into(),
            display_name: "GPT-5.6-Luna".into(),
            context: 272_000,
            output: 128_000,
            efforts: five(),
            default_effort: "low".into(),
            family: "5.6".into(),
            latest: true,
            image: true,
        },
    ]
}
