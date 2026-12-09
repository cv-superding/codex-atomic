// Verified against local OpenAI.Codex build 26.1201.5006.0 (Release 26.1201.41126)
// and live probes against https://codex-cloud-backend.chatgpt.com/grpc on 2026-12-09.

export const PROVIDER_ID = "codex-atomic"
export const PROVIDER_NAME = "Codex Atomic"
export const DISPLAY_PREFIX = "Codex Atomic · "

export const ASB_BASE_URL = "https://codex-cloud-backend.chatgpt.com"
export const ASB_GRPC_URL = `${ASB_BASE_URL}/grpc`
export const CHATGPT_WHAM_USAGE_URL = "https://chatgpt.com/backend-api/wham/usage"

// Verified in codex.exe binary (app-server-client / login auth):
export const OAUTH_TOKEN_URL = "https://auth.openai.com/oauth/token"
export const OAUTH_CLIENT_ID = "app_EMoamEEZ73f0CkXaXp7hrann"

export const DEFAULT_LOCAL_HOST = "127.0.0.1"
export const DEFAULT_LOCAL_PORT = 14336

export const CODEX_ORIGINATOR = "Codex Desktop"
export const CODEX_PRODUCT_SKU = "codex"
export const CODEX_USER_AGENT = "Codex Desktop/26.1201.41126 (Windows; x86_64)"

export const NPM_RESPONSES = "@ai-sdk/openai"
export const NPM_CHAT = "@ai-sdk/openai-compatible"
export const NPM_ANTHROPIC = "@ai-sdk/anthropic"

export const RPC_METHODS = Object.freeze({
  LIST_MODELS: "/oaiproto.codex_app_server_backend.DiscoveryService/ListModels",
  READ_RATE_LIMITS: "/oaiproto.codex_app_server_backend.DiscoveryService/ReadAccountRateLimits",
  PREWARM: "/oaiproto.codex_app_server_backend.ThreadService/Prewarm",
  RESUME: "/oaiproto.codex_app_server_backend.ThreadService/Resume",
  ATTACH: "/oaiproto.codex_app_server_backend.ThreadService/Attach",
  ADD_USER_MESSAGE: "/oaiproto.codex_app_server_backend.ThreadService/AddUserMessage",
  RESPOND_SERVER_REQUEST: "/oaiproto.codex_app_server_backend.ThreadService/RespondServerRequest",
  INTERRUPT_TURN: "/oaiproto.codex_app_server_backend.ThreadService/InterruptTurn",
  READ_THREAD: "/oaiproto.codex_app_server_backend.ThreadService/ReadThread",
  READ_ADMISSION_POLICY: "/oaiproto.codex_app_server_backend.ThreadService/ReadThreadAdmissionPolicy",
  LIST_THREADS: "/oaiproto.codex_app_server_backend.ThreadService/ListThreads",
  ARCHIVE_THREAD: "/oaiproto.codex_app_server_backend.ThreadService/ArchiveThread",
})

export const VALID_EFFORTS = ["low", "medium", "high", "xhigh", "max", "ultra"]

// Verified from OpenAI.Codex 26.1201.5006.0 (app-server-host.js & ASB protobuf schemas)
// and live probes on codex-cloud-backend.chatgpt.com/grpc on 2026-12-09.
export const VALID_SERVICE_TIERS = ["fast", "flex", "ultrafast"]

// Built-in Codex Cloud aeon_child tool and namespace names verified live on 2026-12-09.
// Client tools sharing these names are shadowed by the cloud sandbox (which fails with
// "No execution environment" under deferredEnvironment=true) unless aliased before Prewarm.
export const LOCAL_TOOL_ALIAS_PREFIX = "local__"
export const CLOUD_BUILTIN_TOOL_NAMES = new Set([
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
])
export const CLOUD_BUILTIN_NAMESPACES = new Set(["functions", "collaboration"])

// Verified live from DiscoveryService/ListModels on 2026-12-09 (exact 8 models).
export const DEFAULT_MODELS = Object.freeze([
  {
    id: "gpt-6.2-sol",
    displayName: "GPT-6.2-Sol",
    name: `${DISPLAY_PREFIX}GPT-6.2-Sol`,
    context: 500000,
    output: 128000,
    efforts: ["low", "medium", "high", "xhigh", "max", "ultra"],
    defaultEffort: "medium",
    family: "6.2",
    latest: true,
    image: true,
  },
  {
    id: "gpt-6.2-astra",
    displayName: "GPT-6.2-Astra",
    name: `${DISPLAY_PREFIX}GPT-6.2-Astra`,
    context: 272000,
    output: 128000,
    efforts: ["low", "medium", "high", "xhigh", "max", "ultra"],
    defaultEffort: "high",
    family: "6.2",
    latest: true,
    image: true,
  },
  {
    id: "gpt-6.1-terra",
    displayName: "GPT-6.1 Terra",
    name: `${DISPLAY_PREFIX}GPT-6.1 Terra`,
    context: 272000,
    output: 128000,
    efforts: ["low", "medium", "high", "xhigh", "max", "ultra"],
    defaultEffort: "medium",
    family: "6.1",
    latest: true,
    image: true,
  },
  {
    id: "gpt-6.1-sol",
    displayName: "GPT-6.1-Sol",
    name: `${DISPLAY_PREFIX}GPT-6.1-Sol`,
    context: 272000,
    output: 128000,
    efforts: ["low", "medium", "high", "xhigh", "max", "ultra"],
    defaultEffort: "medium",
    family: "6.1",
    latest: false,
    image: true,
  },
  {
    id: "gpt-6-sol",
    displayName: "GPT-6-Sol",
    name: `${DISPLAY_PREFIX}GPT-6-Sol`,
    context: 272000,
    output: 128000,
    efforts: ["low", "medium", "high", "xhigh", "max", "ultra"],
    defaultEffort: "medium",
    family: "6.0",
    latest: false,
    image: true,
  },
  {
    id: "gpt-6-luna",
    displayName: "GPT-6-Luna",
    name: `${DISPLAY_PREFIX}GPT-6-Luna`,
    context: 272000,
    output: 128000,
    efforts: ["low", "medium", "high", "xhigh", "max"],
    defaultEffort: "low",
    family: "6.0",
    latest: true,
    image: true,
  },
  {
    id: "gpt-6-astra",
    displayName: "GPT-6-Astra",
    name: `${DISPLAY_PREFIX}GPT-6-Astra`,
    context: 272000,
    output: 128000,
    efforts: ["low", "medium", "high", "xhigh", "max", "ultra"],
    defaultEffort: "high",
    family: "6.0",
    latest: false,
    image: true,
  },
  {
    id: "gpt-5.6-luna",
    displayName: "GPT-5.6-Luna",
    name: `${DISPLAY_PREFIX}GPT-5.6-Luna`,
    context: 272000,
    output: 128000,
    efforts: ["low", "medium", "high", "xhigh", "max"],
    defaultEffort: "low",
    family: "5.6",
    latest: true,
    image: true,
  },
])

export const ICON_DATA_URI =
  "data:image/png;base64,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";
export function normalizeEffort(raw, fallback = "medium") {
  if (!raw || typeof raw !== "string") return fallback
  const v = raw.trim().toLowerCase()
  if (VALID_EFFORTS.includes(v)) return v
  if (v === "minimal" || v === "none") return "low"
  if (v === "extra_high" || v === "extra-high" || v === "very_high") return "xhigh"
  return fallback
}

export function normalizeServiceTier(raw, fallback = null) {
  if (raw === undefined) return fallback
  if (raw === null) return null
  if (typeof raw !== "string") return fallback
  const v = raw.trim().toLowerCase()
  if (!v) return fallback
  if (v === "default" || v === "standard" || v === "auto" || v === "none" || v === "off") return null
  if (v === "priority" || v === "fast") return "fast"
  if (v === "flex" || v === "ultrafast") return v
  return fallback
}

export function stripProviderPrefix(modelId) {
  if (!modelId || typeof modelId !== "string") return "gpt-6.2-sol"
  let m = modelId.trim()
  if (m.toLowerCase().startsWith(`${PROVIDER_ID}/`)) {
    m = m.slice(PROVIDER_ID.length + 1)
  }
  if (m.startsWith(DISPLAY_PREFIX)) {
    const label = m.slice(DISPLAY_PREFIX.length).trim()
    const hit = DEFAULT_MODELS.find((x) => x.displayName.toLowerCase() === label.toLowerCase())
    if (hit) return hit.id
  }
  return m || "gpt-6.2-sol"
}
