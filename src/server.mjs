import http from "node:http"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import crypto from "node:crypto"
import { fileURLToPath } from "node:url"

// Ensure outbound requests use a working proxy even when launched by double-click.
// WorkBuddy injects a dead 63422 proxy into shells; prefer the live 7897 local proxy.
const PROXY_FALLBACK = process.env.CODEX_ATOMIC_PROXY?.trim() || "http://127.0.0.1:7897"
{
  const dead = /63422|60095|60430/
  const cur = process.env.HTTPS_PROXY || process.env.https_proxy || ""
  if (!cur || dead.test(cur)) {
    for (const k of ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]) {
      process.env[k] = PROXY_FALLBACK
    }
  }
}
import {
  DEFAULT_LOCAL_HOST,
  DEFAULT_LOCAL_PORT,
  DEFAULT_MODELS,
  PROVIDER_ID,
  normalizeEffort,
  normalizeServiceTier,
  stripProviderPrefix,
} from "./lib/constants.mjs"
import { StateStore, maskSecret } from "./lib/store.mjs"
import {
  defaultCodexAuthPath,
  extractTokenMeta,
  readLocalCodexAuth,
  resolveUpstreamCredential,
} from "./lib/auth.mjs"
import {
  AeonChildSessionManager,
  executeAeonChildStream,
  listLiveModels,
  readAccountRateLimits,
} from "./lib/aeon-client.mjs"
import {
  buildModelsListResponse,
  executeProtocolRequest,
  parseAnthropicRequest,
  parseChatRequest,
  parseResponsesRequest,
} from "./lib/translator.mjs"

const HERE = path.dirname(fileURLToPath(import.meta.url))
const UI_HTML_PATH = path.join(HERE, "ui", "index.html")

function readReqBody(req, maxBytes = 10 * 1024 * 1024) {
  return new Promise((resolve, reject) => {
    const chunks = []
    let total = 0
    req.on("data", (chunk) => {
      total += chunk.length
      if (total > maxBytes) {
        reject(new Error(`Request body exceeded ${maxBytes} bytes`))
        req.destroy()
        return
      }
      chunks.push(chunk)
    })
    req.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")))
    req.on("error", reject)
  })
}

function corsOriginHeader(req) {
  const origin = req?.headers?.origin
  if (origin === "null") return "null"
  if (origin && /^https?:\/\/(127\.0\.0\.1|localhost|\[::1\])(:\d+)?$/i.test(origin)) return origin
  return "*"
}

function sendJSON(res, status, data, req) {
  const body = JSON.stringify(data)
  res.writeHead(status, {
    "Content-Type": "application/json; charset=utf-8",
    "Cache-Control": "no-store",
    "Access-Control-Allow-Origin": corsOriginHeader(req),
    "Access-Control-Allow-Headers": "Authorization, Content-Type, X-Api-Key, X-UI-Token, X-Codex-Service-Tier, Anthropic-Version",
    "Access-Control-Allow-Methods": "GET, POST, PUT, DELETE, OPTIONS",
    Vary: "Origin",
  })
  res.end(body)
}

async function pipeWebResponse(webRes, nodeRes) {
  const headers = {}
  webRes.headers.forEach((v, k) => {
    headers[k] = v
  })
  headers["Access-Control-Allow-Origin"] = "*"
  nodeRes.writeHead(webRes.status, headers)

  if (!webRes.body) {
    nodeRes.end()
    return
  }

  const reader = webRes.body.getReader()
  try {
    while (true) {
      const { value, done } = await reader.read()
      if (done) break
      if (!nodeRes.writableEnded) {
        const ok = nodeRes.write(Buffer.from(value))
        if (!ok) {
          await new Promise((r) => nodeRes.once("drain", r))
        }
      }
    }
  } finally {
    try {
      reader.releaseLock()
    } catch {}
    if (!nodeRes.writableEnded) nodeRes.end()
  }
}

function extractCallerToken(req) {
  const auth = String(req.headers.authorization || "")
  if (auth.toLowerCase().startsWith("bearer ")) return auth.slice(7).trim()
  if (req.headers["x-api-key"]) return String(req.headers["x-api-key"]).trim()
  return ""
}

export function createDotGateway({
  port = DEFAULT_LOCAL_PORT,
  host = DEFAULT_LOCAL_HOST,
  statePath,
  fetchImpl = fetch,
  sessionManager = new AeonChildSessionManager(),
} = {}) {
  const store = new StateStore(statePath, port)
  const uiToken = crypto.randomBytes(16).toString("hex")

  async function getUpstreamCred(signal) {
    const manual = store.get().upstreamAuth
    if (manual && manual.accessToken) {
      return resolveUpstreamCredential(
        {
          type: manual.refreshToken ? "oauth" : "api",
          access: manual.accessToken,
          key: manual.accessToken,
          refresh: manual.refreshToken || "",
          expires: manual.expires || 0,
          accountId: manual.accountId || "",
          metadata: {
            accountId: manual.accountId || "",
            email: manual.email || "",
            plan: manual.plan || "",
            source: manual.source || "manual",
          },
        },
        { allowLocalFallback: false, fetchImpl, signal },
      )
    }
    return resolveUpstreamCredential(null, { allowLocalFallback: true, fetchImpl, signal })
  }

  async function upstreamSummary(signal) {
    const cred = await getUpstreamCred(signal).catch(() => null)
    if (!cred) {
      return {
        connected: false,
        source: "none",
        codexAuthPath: defaultCodexAuthPath(),
        codexAuthExists: fs.existsSync(defaultCodexAuthPath()),
      }
    }
    return {
      connected: true,
      source: store.get().upstreamAuth ? store.get().upstreamAuth.source || "manual" : "codex-cli",
      email: cred.email || "",
      accountId: cred.accountId || "",
      plan: cred.plan || "",
      expires: cred.expires || 0,
      maskedToken: maskSecret(cred.accessToken),
      codexAuthPath: defaultCodexAuthPath(),
      codexAuthExists: fs.existsSync(defaultCodexAuthPath()),
    }
  }

  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url || "/", `http://${host}:${port}`)
    const pathname = url.pathname.replace(/\/+$/, "") || "/"
    const method = (req.method || "GET").toUpperCase()

    if (method === "OPTIONS") {
      res.writeHead(204, {
        "Access-Control-Allow-Origin": corsOriginHeader(req),
        "Access-Control-Allow-Headers": "Authorization, Content-Type, X-Api-Key, X-UI-Token, X-Codex-Service-Tier, Anthropic-Version",
        "Access-Control-Allow-Methods": "GET, POST, PUT, DELETE, OPTIONS",
        Vary: "Origin",
      })
      res.end()
      return
    }

    const reqCtl = new AbortController()
    // Note: in Node HTTP servers, `req.on("close")` fires once the request body finishes reading,
    // so abort only when the underlying response socket closes before the response completes.
    res.on("close", () => {
      if (!res.writableEnded) reqCtl.abort()
    })

    try {
      // --- Health ---
      if (method === "GET" && pathname === "/health") {
        const up = await upstreamSummary(reqCtl.signal)
        return sendJSON(res, 200, {
          ok: true,
          provider: PROVIDER_ID,
          enabled: store.get().enabled,
          defaultServiceTier: store.get().defaultServiceTier || "default",
          port,
          upstream: up,
        })
      }

      // --- UI HTML ---
      // magpie's provider panel opens the service base URL ("/v1"); redirect it to the console UI.
      if (method === "GET" && pathname === "/v1") {
        res.writeHead(302, { Location: "/" })
        res.end()
        return
      }
      if (method === "GET" && (pathname === "/" || pathname === "/index.html" || pathname === "/ui")) {
        let html = fs.readFileSync(UI_HTML_PATH, "utf8")
        html = html.replace("__UI_TOKEN_PLACEHOLDER__", uiToken)
        res.writeHead(200, {
          "Content-Type": "text/html; charset=utf-8",
          "Cache-Control": "no-store",
          "X-Content-Type-Options": "nosniff",
          "Access-Control-Allow-Origin": corsOriginHeader(req),
          Vary: "Origin",
        })
        res.end(html)
        return
      }

      // --- UI Control API (CSRF-guarded by per-process uiToken) ---
      if (pathname.startsWith("/api/ui/")) {
        const hdrToken = String(req.headers["x-ui-token"] || url.searchParams.get("token") || "")
        if (hdrToken !== uiToken) {
          return sendJSON(res, 403, { error: "Invalid UI token" })
        }

        if (method === "GET" && pathname === "/api/ui/state") {
          const up = await upstreamSummary(reqCtl.signal)
          let rateLimits = null
          if (up.connected) {
            const cred = await getUpstreamCred(reqCtl.signal).catch(() => null)
            if (cred) {
              try {
                rateLimits = await readAccountRateLimits(cred, { fetchImpl, signal: reqCtl.signal })
                up.verified = true
              } catch (err) {
                up.verified = false
                up.error = err?.message || String(err)
              }
            }
          }
          return sendJSON(res, 200, {
            state: store.publicView(),
            upstream: up,
            rateLimits,
          })
        }

        if (method === "POST" && pathname === "/api/ui/state") {
          const raw = await readReqBody(req)
          const patch = raw ? JSON.parse(raw) : {}
          store.update(patch)
          return sendJSON(res, 200, { ok: true, state: store.publicView() })
        }

        if (method === "POST" && pathname === "/api/ui/auth/sync-local") {
          const local = readLocalCodexAuth()
          if (!local) {
            return sendJSON(res, 404, { error: `未找到本地 Codex 登录文件: ${defaultCodexAuthPath()}` })
          }
          const models = await listLiveModels(local, { fetchImpl, signal: reqCtl.signal })
          store.update({ upstreamAuth: null })
          if (models.length) store.syncModels(models)
          const rateLimits = await readAccountRateLimits(local, { fetchImpl, signal: reqCtl.signal }).catch(() => null)
          return sendJSON(res, 200, {
            ok: true,
            upstream: await upstreamSummary(reqCtl.signal),
            modelsCount: models.length,
            rateLimits,
            state: store.publicView(),
          })
        }

        if (method === "POST" && pathname === "/api/ui/auth/manual") {
          const raw = await readReqBody(req)
          const body = raw ? JSON.parse(raw) : {}
          let accessToken = String(body.accessToken || "").trim()
          let pastedRefresh = String(body.refreshToken || "").trim()
          let pastedAccountId = String(body.accountId || "").trim()
          // Accept a whole ~/.codex/auth.json blob and pull the fields out.
          if (accessToken.startsWith("{")) {
            try {
              const blob = JSON.parse(accessToken)
              const t = blob.tokens || blob
              accessToken = String(t.access_token || t.accessToken || "").trim()
              pastedRefresh = pastedRefresh || String(t.refresh_token || t.refreshToken || "").trim()
              pastedAccountId = pastedAccountId || String(t.account_id || t.accountId || "").trim()
            } catch { /* not JSON, treat as raw token */ }
          }
          if (!accessToken) {
            store.update({ upstreamAuth: null })
            return sendJSON(res, 200, { ok: true, upstream: await upstreamSummary(reqCtl.signal) })
          }
          const meta = extractTokenMeta(accessToken, "", pastedAccountId)
          const cred = {
            accessToken,
            refreshToken: pastedRefresh,
            accountId: meta.accountId,
            email: meta.email,
            plan: meta.plan,
            expires: meta.expires,
            source: "manual",
          }
          await listLiveModels(cred, { fetchImpl, signal: reqCtl.signal })
          store.update({ upstreamAuth: cred })
          return sendJSON(res, 200, {
            ok: true,
            upstream: await upstreamSummary(reqCtl.signal),
          })
        }

        if (method === "POST" && pathname === "/api/ui/codex/setup") {
          const raw = await readReqBody(req)
          const body = raw ? JSON.parse(raw) : {}
          const profileName = "atomic"
          const view = store.publicView()
          const active = view.accounts?.find((a) => a.active) || view.accounts?.[0]
          const key = active?.key || ""
          const selected = (view.models || []).filter((m) => m.selected)
          const modelIds = selected.map((m) => m.id)
          const model = String(body.model || modelIds[0] || "gpt-6-luna")
          const takeover = body.takeover === true
          const port = Number(process.env.CODEX_ATOMIC_PORT || DEFAULT_LOCAL_PORT)
          const baseUrl = `http://127.0.0.1:${port}/v1`

          const codexHome = process.env.CODEX_HOME?.trim() || path.join(os.homedir(), ".codex")
          fs.mkdirSync(codexHome, { recursive: true })

          // ---------- 1) CLI profile — never interferes with anything else ----------
          const profilePath = path.join(codexHome, `${profileName}.config.toml`)
          const profileBackup = `${profilePath}.bak`
          let profileOrig = ""
          try { profileOrig = fs.readFileSync(profilePath, "utf8") } catch { profileOrig = "" }
          if (profileOrig && !fs.existsSync(profileBackup)) fs.writeFileSync(profileBackup, profileOrig, "utf8")

          const profileBlock = [
            `# Codex Atomic — generated by the standalone gateway`,
            `model = "${model}"`,
            `model_provider = "codex-atomic"`,
            ``,
            `[model_providers.codex-atomic]`,
            `name = "Codex Atomic"`,
            `base_url = "${baseUrl}"`,
            `wire_api = "responses"`,
            `requires_openai_auth = true`,
            `experimental_bearer_token = "${key}"`,
            ``,
          ].join("\n")
          fs.writeFileSync(profilePath, profileBlock, "utf8")

          // ---------- 2) Model catalog — APPEND, never replace ----------
          const configPath = path.join(codexHome, "config.toml")
          let cfg = ""
          try { cfg = fs.readFileSync(configPath, "utf8") } catch { cfg = "" }

          const catalogMatch = cfg.match(/^model_catalog_json\s*=\s*"([^"]+)"/m)
          const hostCatalog = catalogMatch ? catalogMatch[1] : ""
          const hostCatalogPath = hostCatalog
            ? (path.isAbsolute(hostCatalog) ? hostCatalog : path.join(codexHome, hostCatalog))
            : ""
          const ownCatalogPath = path.join(codexHome, "codex-atomic-models.json")

          // Prefer merging into the host (e.g. magpie) catalog so its models stay intact.
          let targetCatalog = ""
          if (hostCatalogPath && fs.existsSync(hostCatalogPath)) targetCatalog = hostCatalogPath
          else if (fs.existsSync(ownCatalogPath)) targetCatalog = ownCatalogPath

          let merged = 0
          let added = []
          const entryBuilder = (tpl, id, idx) => {
            const label = (selected.find((m) => m.id === id)?.name || id)
              .replace(/^Codex Atomic\s*·\s*/i, "")
            const base = tpl ? { ...tpl } : {
              default_reasoning_level: "high",
              supported_reasoning_levels: [
                { effort: "low", description: "" },
                { effort: "medium", description: "" },
                { effort: "high", description: "" },
                { effort: "xhigh", description: "" },
              ],
              shell_type: "unified_exec",
              visibility: "list",
              supported_in_api: true,
              support_verbosity: false,
              default_verbosity: null,
              apply_patch_tool_type: "freeform",
              truncation_policy: { mode: "tokens", limit: 10000 },
              experimental_supported_tools: [],
              input_modalities: ["text", "image"],
              context_window: 1050000,
              effective_context_window_percent: 95,
              auto_compact_token_limit: 800000,
              service_tiers: [],
              supports_search_tool: true,
              supports_parallel_tool_calls: true,
              supports_reasoning_summaries: true,
              multi_agent_version: "v2",
              base_instructions:
                "You are a coding agent running in the Codex CLI, a terminal-based coding assistant. Be precise, safe, and helpful.",
            }
            base.slug = `codex-atomic/${id}`
            base.display_name = `${label} (Atomic)`
            base.description = `${label} via Codex Atomic local gateway`
            base.priority = 900 + idx
            base.auto_review_model_override = base.slug
            return base
          }

          if (targetCatalog) {
            try {
              const rawCatalog = JSON.parse(fs.readFileSync(targetCatalog, "utf8"))
              const list = Array.isArray(rawCatalog.models) ? rawCatalog.models : []
              const tpl = list.find((m) => !String(m.slug || "").startsWith("codex-atomic/")) || list[0] || null
              const kept = list.filter((m) => !String(m.slug || "").startsWith("codex-atomic/"))
              const newEntries = (modelIds.length ? modelIds : [model]).map((id, i) => entryBuilder(tpl, id, i))
              rawCatalog.models = kept.concat(newEntries)
              const catBackup = `${targetCatalog}.bak-codex-atomic`
              if (!fs.existsSync(catBackup)) fs.writeFileSync(catBackup, JSON.stringify({ models: list }, null, 2), "utf8")
              fs.writeFileSync(targetCatalog, JSON.stringify(rawCatalog, null, 1), "utf8")
              merged = rawCatalog.models.length
              added = newEntries.map((e) => e.slug)
            } catch { /* fall through to takeover path */ }
          }

          // No host catalog to merge into: create our own and point the config at it.
          if (!merged) {
            const entries = (modelIds.length ? modelIds : [model]).map((id, i) => entryBuilder(null, id, i))
            fs.writeFileSync(ownCatalogPath, JSON.stringify({ models: entries }, null, 2), "utf8")
            targetCatalog = ownCatalogPath
            merged = entries.length
            added = entries.map((e) => e.slug)
            if (!hostCatalog) {
              cfg = cfg ? cfg.replace(/^/, `model_catalog_json = "codex-atomic-models.json"\n`) : ""
              fs.writeFileSync(configPath, cfg, "utf8")
            }
          }

          // ---------- 3) Optional takeover: point the default provider at us ----------
          let tookOver = false
          if (takeover && cfg) {
            const configBackup = `${configPath}.bak-codex-atomic`
            if (!fs.existsSync(configBackup)) fs.writeFileSync(configBackup, cfg, "utf8")
            const setTopKey = (text, keyName, value) => {
              const re = new RegExp(`^${keyName}\\s*=\\s*.*$`, "m")
              const line = `${keyName} = ${JSON.stringify(value)}`
              if (re.test(text)) return text.replace(re, line)
              return line + "\n" + text
            }
            cfg = setTopKey(cfg, "model", `codex-atomic/${model}`)
            cfg = setTopKey(cfg, "model_provider", "codex-atomic")
            cfg = setTopKey(cfg, "model_catalog_json", path.basename(targetCatalog))

            const markerStart = "# >>> codex-atomic managed start >>>"
            const markerEnd = "# <<< codex-atomic managed end <<<"
            const providerBlock = [
              markerStart,
              `[model_providers.codex-atomic]`,
              `name = "Codex Atomic"`,
              `base_url = "${baseUrl}"`,
              `wire_api = "responses"`,
              `requires_openai_auth = true`,
              `experimental_bearer_token = "${key}"`,
              markerEnd,
            ].join("\n")
            const i0 = cfg.indexOf(markerStart)
            if (i0 >= 0) {
              const i1 = cfg.indexOf(markerEnd, i0)
              cfg = i1 >= 0
                ? cfg.slice(0, i0) + providerBlock + cfg.slice(i1 + markerEnd.length)
                : cfg.slice(0, i0) + providerBlock
            } else {
              cfg = cfg.replace(/\s*$/, "") + "\n\n" + providerBlock + "\n"
            }
            fs.writeFileSync(configPath, cfg, "utf8")
            tookOver = true
          }

          store.update({ port, baseUrl })

          return sendJSON(res, 200, {
            ok: true,
            mode: tookOver ? "takeover" : "append",
            configPath,
            profilePath,
            catalogPath: targetCatalog,
            catalogCount: merged,
            added,
            tookOver,
            backupCreated: fs.existsSync(`${targetCatalog}.bak-codex-atomic`),
            providerId: "codex-atomic",
            profileName,
            model,
            baseUrl,
            models: modelIds,
            hint: tookOver
              ? "已接管默认 provider，重启桌面端生效"
              : `已把 ${added.length} 个模型追加进现有列表（原有模型未动）；CLI 可用 codex -p ${profileName}`,
          })
        }

        if (method === "POST" && pathname === "/api/ui/codex/restore") {
          const codexHome = process.env.CODEX_HOME?.trim() || path.join(os.homedir(), ".codex")
          const restored = []
          for (const [bak, target] of [
            [path.join(codexHome, "config.toml.bak-codex-atomic"), path.join(codexHome, "config.toml")],
            [path.join(codexHome, "magpie-models.json.bak-codex-atomic"), path.join(codexHome, "magpie-models.json")],
            [path.join(codexHome, "codex-atomic-models.json.bak-codex-atomic"), path.join(codexHome, "codex-atomic-models.json")],
          ]) {
            if (fs.existsSync(bak)) {
              fs.copyFileSync(bak, target)
              restored.push(path.basename(target))
            }
          }
          return sendJSON(res, 200, { ok: true, restored })
        }

        if (method === "POST" && pathname === "/api/ui/accounts") {
          const raw = await readReqBody(req)
          const body = raw ? JSON.parse(raw) : {}
          const acct = store.addAccount(body.key, body.label)
          return sendJSON(res, 200, { ok: true, account: acct, state: store.publicView() })
        }

        if (method === "PUT" && pathname.startsWith("/api/ui/accounts/")) {
          const id = decodeURIComponent(pathname.slice("/api/ui/accounts/".length))
          const raw = await readReqBody(req)
          const body = raw ? JSON.parse(raw) : {}
          const acct = store.updateAccount(id, body)
          return sendJSON(res, 200, { ok: true, account: acct, state: store.publicView() })
        }

        if (method === "DELETE" && pathname.startsWith("/api/ui/accounts/")) {
          const id = decodeURIComponent(pathname.slice("/api/ui/accounts/".length))
          store.removeAccount(id)
          return sendJSON(res, 200, { ok: true, state: store.publicView() })
        }

        if (method === "POST" && pathname === "/api/ui/models/refresh") {
          const cred = await getUpstreamCred(reqCtl.signal)
          if (!cred) return sendJSON(res, 401, { error: "尚未连接 Codex 上游凭据（请先同步 ~/.codex/auth.json 或粘贴 Token）" })
          const live = await listLiveModels(cred, { fetchImpl, signal: reqCtl.signal })
          if (live.length > 0) store.syncModels(live)
          return sendJSON(res, 200, {
            ok: true,
            count: live.length,
            state: store.publicView(),
          })
        }

        if (method === "POST" && pathname === "/api/ui/models/add") {
          const raw = await readReqBody(req)
          const body = raw ? JSON.parse(raw) : {}
          const entry = store.addCustomModel(body.id, body.displayName)
          return sendJSON(res, 200, { ok: true, model: entry, state: store.publicView() })
        }

        if (method === "POST" && pathname === "/api/ui/detect-protocol") {
          const raw = await readReqBody(req)
          const body = raw ? JSON.parse(raw) : {}
          const cred = await getUpstreamCred(reqCtl.signal)
          if (!cred) return sendJSON(res, 401, { error: "未检测到 Codex 上游登录凭据" })
          const s = store.get()
          const model = stripProviderPrefix(
            body.model || s.models.find((m) => m.selected)?.id || "gpt-6.2-sol",
          )
          const effort = normalizeEffort(body.effort, "low")
          const defaultTier = normalizeServiceTier(s.defaultServiceTier, null)
          const rawTier = body.serviceTier !== undefined ? body.serviceTier : body.service_tier
          const requestedServiceTier = normalizeServiceTier(rawTier, defaultTier)
          let appliedServiceTier = requestedServiceTier
          const t0 = Date.now()
          let ttft = null
          let text = ""
          let effectiveModel = model
          let threadId = ""
          let usage = null
          try {
            for await (const ev of executeAeonChildStream(cred, {
              model,
              effort,
              serviceTier: requestedServiceTier,
              inputItems: [{ text: { text: "Reply with exactly: OK" } }],
              reasoningSummary: false,
              warmPool: s.warmThreadPool,
              sessionManager,
              fetchImpl,
              signal: reqCtl.signal,
            })) {
              if (ev.type === "thread_ready") {
                threadId = ev.threadId
                if ("appliedServiceTier" in ev) appliedServiceTier = ev.appliedServiceTier
              }
              if (ev.type === "text_delta") {
                if (ttft === null) ttft = Date.now() - t0
                text += ev.delta
              }
              if (ev.type === "agent_message_completed" && !text && ev.text) text = ev.text
              if (ev.type === "token_usage") usage = ev.usage
              if (ev.type === "turn_completed") {
                effectiveModel = ev.effectiveModel || effectiveModel
                if ("serviceTier" in ev) appliedServiceTier = ev.serviceTier
                if (ev.error) throw new Error(ev.error)
              }
            }
            const totalMs = Date.now() - t0
            store.recordModelTest(model, {
              ok: true,
              latencyMs: totalMs,
              ttftMs: ttft ?? totalMs,
              effort,
              serviceTier: appliedServiceTier || "default",
              text: text.slice(0, 80),
            })
            return sendJSON(res, 200, {
              ok: true,
              recommendedProtocol: "responses",
              supportedProtocols: ["responses", "chat", "anthropic"],
              model: effectiveModel,
              effort,
              requestedServiceTier: requestedServiceTier || "default",
              appliedServiceTier: appliedServiceTier || "default",
              threadId,
              ttftMs: ttft ?? totalMs,
              latencyMs: totalMs,
              reply: text,
              usage,
              state: store.publicView(),
            })
          } catch (err) {
            store.recordModelTest(model, { ok: false, error: err?.message || String(err), latencyMs: Date.now() - t0 })
            return sendJSON(res, 502, {
              ok: false,
              error: err?.message || String(err),
              state: store.publicView(),
            })
          }
        }

        // Streaming live test console endpoint (NDJSON events with raw Attach frame visibility)
        if (method === "POST" && pathname === "/api/ui/test-stream") {
          const raw = await readReqBody(req)
          const body = raw ? JSON.parse(raw) : {}
          const cred = await getUpstreamCred(reqCtl.signal)
          if (!cred) return sendJSON(res, 401, { error: "未检测到 Codex 上游登录凭据" })

          const s = store.get()
          const model = stripProviderPrefix(body.model || "gpt-6.2-astra")
          const effort = normalizeEffort(body.effort, s.defaultEffort || "ultra")
          const defaultTier = normalizeServiceTier(s.defaultServiceTier, null)
          const rawTier = body.serviceTier !== undefined ? body.serviceTier : body.service_tier
          const requestedServiceTier = normalizeServiceTier(rawTier, defaultTier)
          let appliedServiceTier = requestedServiceTier
          const prompt = String(body.prompt || "Reply with exactly: PONG").trim() || "Reply with exactly: PONG"
          const reasoningSummary = body.reasoningSummary !== false
          const warmPool = body.warmPool !== false

          res.writeHead(200, {
            "Content-Type": "application/x-ndjson; charset=utf-8",
            "Cache-Control": "no-cache, no-transform",
            Connection: "keep-alive",
            "Access-Control-Allow-Origin": corsOriginHeader(req),
            "Access-Control-Allow-Headers": "Authorization, Content-Type, X-Api-Key, X-UI-Token",
            Vary: "Origin",
          })

          const writeLine = (obj) => {
            if (!res.writableEnded) res.write(`${JSON.stringify(obj)}\n`)
          }

          const t0 = Date.now()
          let ttft = null
          let text = ""
          let reasoning = ""
          let usage = null
          let effectiveModel = model

          try {
            for await (const ev of executeAeonChildStream(cred, {
              model,
              effort,
              serviceTier: requestedServiceTier,
              inputItems: [{ text: { text: prompt } }],
              developerInstructions: body.systemPrompt ? String(body.systemPrompt) : undefined,
              reasoningSummary,
              warmPool,
              sessionManager,
              fetchImpl,
              signal: reqCtl.signal,
              onDebugEvent(env) {
                const notif = env?.result?.notification
                const kind = notif ? Object.keys(notif)[0] : Object.keys(env || {})[0] || "envelope"
                writeLine({
                  type: "raw_frame",
                  elapsedMs: Date.now() - t0,
                  kind,
                  preview: JSON.stringify(env).slice(0, 420),
                })
              },
            })) {
              if (ev.type === "thread_ready" && "appliedServiceTier" in ev) {
                appliedServiceTier = ev.appliedServiceTier
              } else if (ev.type === "text_delta") {
                if (ttft === null) ttft = Date.now() - t0
                text += ev.delta
              } else if (ev.type === "reasoning_summary_delta" || ev.type === "reasoning_delta") {
                if (ttft === null) ttft = Date.now() - t0
                reasoning += ev.delta
              } else if (ev.type === "agent_message_completed" && !text && ev.text) {
                text = ev.text
              } else if (ev.type === "token_usage") {
                usage = ev.usage
              } else if (ev.type === "turn_completed") {
                usage = ev.usage || usage
                effectiveModel = ev.effectiveModel || effectiveModel
                if ("serviceTier" in ev) appliedServiceTier = ev.serviceTier
              }
              writeLine({ ...ev, elapsedMs: Date.now() - t0 })
            }
            const totalMs = Date.now() - t0
            store.recordModelTest(model, {
              ok: true,
              latencyMs: totalMs,
              ttftMs: ttft ?? totalMs,
              effort,
              text: text.slice(0, 80),
            })
            if (usage) store.recordUsage(effectiveModel, usage)
            writeLine({
              type: "summary",
              ok: true,
              model: effectiveModel,
              effort,
              serviceTier: appliedServiceTier || "default",
              ttftMs: ttft ?? totalMs,
              latencyMs: totalMs,
              text,
              reasoning,
              usage,
            })
          } catch (err) {
            const totalMs = Date.now() - t0
            store.recordModelTest(model, { ok: false, error: err?.message || String(err), latencyMs: totalMs })
            writeLine({ type: "error", message: err?.message || String(err), elapsedMs: totalMs })
          } finally {
            if (!res.writableEnded) res.end()
          }
          return
        }

        return sendJSON(res, 404, { error: `Unknown UI route: ${method} ${pathname}` })
      }

      // --- Standard OpenAI / Anthropic Compatible API Routes ---
      if (!store.get().enabled) {
        return sendJSON(res, 503, { error: { message: "Codex Atomic provider is currently disabled", type: "service_unavailable" } })
      }

      const callerToken = extractCallerToken(req)
      if (!store.isValidCallerKey(callerToken)) {
        return sendJSON(res, 401, { error: { message: "Invalid Codex Atomic caller API key", type: "authentication_error" } })
      }

      const cred = await getUpstreamCred(reqCtl.signal)
      if (!cred) {
        return sendJSON(res, 401, {
          error: {
            message: `Codex upstream credentials unavailable. Sign in to Codex Desktop/CLI (${defaultCodexAuthPath()}) or configure a token in the Codex Atomic UI.`,
            type: "authentication_error",
          },
        })
      }

      if (method === "GET" && (pathname === "/v1/models" || pathname === "/models")) {
        const live = await listLiveModels(cred, { fetchImpl, signal: reqCtl.signal }).catch(() => [])
        if (live.length) store.syncModels(live)
        const s = store.get()
        const selected = s.models.filter((m) => m.selected)
        const list = selected.length ? selected : s.models.length ? s.models : DEFAULT_MODELS
        return sendJSON(res, 200, buildModelsListResponse(list))
      }

      if (
        method === "POST" &&
        (pathname === "/v1/responses" ||
          pathname === "/responses" ||
          pathname === "/v1/chat/completions" ||
          pathname === "/chat/completions" ||
          pathname === "/v1/messages" ||
          pathname === "/messages")
      ) {
        const raw = await readReqBody(req)
        let body
        try {
          body = raw ? JSON.parse(raw) : {}
        } catch {
          return sendJSON(res, 400, { error: { message: "Invalid JSON body", type: "invalid_request_error" } })
        }

        const s = store.get()
        const defaults = {
          defaultEffort: s.defaultEffort || "medium",
          defaultServiceTier: normalizeServiceTier(s.defaultServiceTier, null),
          headerServiceTier: req.headers["x-codex-service-tier"],
          reasoningSummary: s.reasoningSummary !== false,
        }

        let parsed
        if (pathname.endsWith("/responses")) parsed = parseResponsesRequest(body, defaults)
        else if (pathname.endsWith("/messages")) parsed = parseAnthropicRequest(body, defaults)
        else parsed = parseChatRequest(body, defaults)

        const webRes = await executeProtocolRequest(parsed, cred, {
          warmPool: s.warmThreadPool !== false,
          sessionManager,
          fetchImpl,
          signal: reqCtl.signal,
          onComplete({ model, usage }) {
            if (usage) store.recordUsage(model, usage)
          },
        })
        await pipeWebResponse(webRes, res)
        return
      }

      return sendJSON(res, 404, { error: { message: `Not found: ${method} ${pathname}`, type: "not_found" } })
    } catch (err) {
      if (!res.headersSent) {
        const status = err?.httpStatus && err.httpStatus >= 400 && err.httpStatus < 600 ? err.httpStatus : 500
        sendJSON(res, status, { error: { message: err?.message || String(err), type: "server_error" } })
      } else if (!res.writableEnded) {
        res.end()
      }
    }
  })

  return { server, store, uiToken, port, host }
}

export async function startServer({
  port = Number(process.env.CODEX_ATOMIC_PORT || DEFAULT_LOCAL_PORT),
  host = process.env.CODEX_ATOMIC_HOST || DEFAULT_LOCAL_HOST,
  statePath,
  silentOnBusy = false,
} = {}) {
  const actualPort = Number.isInteger(port) && port >= 0 && port < 65536 ? port : DEFAULT_LOCAL_PORT
  const gw = createDotGateway({ port: actualPort, host, statePath })

  await new Promise((resolve, reject) => {
    const onError = (err) => {
      if (err?.code === "EADDRINUSE" && silentOnBusy) {
        resolve({ reused: true, port: actualPort })
        return
      }
      reject(err)
    }
    gw.server.once("error", onError)
    gw.server.listen(actualPort, host, () => {
      gw.server.off("error", onError)
      resolve({ reused: false, port: gw.server.address().port })
    })
  })

  const boundPort = gw.server.address()?.port ?? actualPort
  return { ...gw, port: boundPort }
}

// Standalone launch: `node server.mjs` or `bun server.mjs`
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  startServer()
    .then(({ host, port, store }) => {
      console.log(`[codex-atomic] Gateway & Test UI listening on http://${host}:${port}/`)
      console.log(`[codex-atomic] OpenAI Responses / Chat Base URL: http://${host}:${port}/v1`)
      console.log(`[codex-atomic] Active caller key: ${store.activeCallerKey()}`)
    })
    .catch((err) => {
      console.error("[codex-atomic] Failed to start server:", err?.message || err)
      process.exit(1)
    })
}
