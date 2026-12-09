/**
 * magpie provider plugin — Codex Atomic
 *
 * magpie sees one extra provider (`codex-atomic`) whose upstream is the local
 * codex-atomic gateway. All protocol work (Codex Cloud aeon_child RPC, thread
 * prewarming, tool-call parking) stays inside the Rust binary; this file only
 * publishes the provider, its models and its caller key.
 *
 * Env:
 *   CODEX_ATOMIC_BIN         absolute path to codex-atomic.exe (auto-started if the port is closed)
 *   CODEX_ATOMIC_STATE_PATH  override the state file location
 *   CODEX_ATOMIC_PORT        override the gateway port (default 14336)
 *   CODEX_ATOMIC_BASE_URL    override the base URL entirely
 */

import { spawn } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import path from "node:path";

const PROVIDER_ID = "codex-atomic";
const PROVIDER_NAME = "Codex Atomic";
const DEFAULT_PORT = 14336;

const FALLBACK_MODELS = [
  { id: "gpt-6.2-sol", name: "GPT-6.2-Sol", context: 500000, output: 128000 },
  { id: "gpt-6.2-astra", name: "GPT-6.2-Astra", context: 272000, output: 128000 },
  { id: "gpt-6.1-terra", name: "GPT-6.1 Terra", context: 272000, output: 128000 },
];

function statePath() {
  if (process.env.CODEX_ATOMIC_STATE_PATH) return process.env.CODEX_ATOMIC_STATE_PATH;
  const base = process.env.MAGPIE_CONFIG_DIR || path.join(homedir(), ".config", "magpie");
  return path.join(base, "codex-atomic-state.json");
}

function readState() {
  try {
    const file = statePath();
    if (!existsSync(file)) return null;
    return JSON.parse(readFileSync(file, "utf8"));
  } catch {
    return null;
  }
}

function resolvePort(state) {
  const fromEnv = Number(process.env.CODEX_ATOMIC_PORT || 0);
  if (Number.isFinite(fromEnv) && fromEnv > 0) return fromEnv;
  const fromState = Number(state?.port || 0);
  if (Number.isFinite(fromState) && fromState > 0) return fromState;
  return DEFAULT_PORT;
}

function resolveBaseUrl(state) {
  const raw =
    process.env.CODEX_ATOMIC_BASE_URL || (typeof state?.baseUrl === "string" ? state.baseUrl.trim() : "");
  if (raw) {
    const trimmed = raw.replace(/\/+$/, "");
    return /\/v1$/.test(trimmed) ? trimmed : `${trimmed}/v1`;
  }
  return `http://127.0.0.1:${resolvePort(state)}/v1`;
}

function resolveCallerKey(state) {
  const accounts = Array.isArray(state?.accounts) ? state.accounts : [];
  const active = accounts.find((a) => a && a.active) || accounts[0];
  return (active && typeof active.key === "string" && active.key) || "codex-atomic-local";
}

function resolveModels(state, baseUrl) {
  const models = Array.isArray(state?.models) ? state.models : [];
  const selected = models.filter((m) => m && m.selected !== false && typeof m.id === "string");
  const usable = (selected.length ? selected : models).filter((m) => m && typeof m.id === "string");
  const source = usable.length ? usable : FALLBACK_MODELS;
  // Limits can be overridden globally (state.limits / env) instead of per model;
  // the gateway applies the same precedence to what it publishes on /v1/models.
  const envNum = (name) => {
    const n = Number(process.env[name] || 0);
    return Number.isFinite(n) && n > 0 ? n : 0;
  };
  const ctxOverride = envNum("CODEX_ATOMIC_CONTEXT") || (Number(state?.limits?.context) > 0 ? Number(state.limits.context) : 0);
  const outOverride = envNum("CODEX_ATOMIC_MAX_OUTPUT") || (Number(state?.limits?.maxOutput) > 0 ? Number(state.limits.maxOutput) : 0);
  return source.map((m) => ({
    id: m.id,
    name: m.displayName || m.name || m.id,
    reasoning: Array.isArray(m.efforts) ? m.efforts.length > 0 : true,
    input: m.image === false ? ["text"] : ["text", "image"],
    contextWindow: ctxOverride || (Number(m.context) > 0 ? Number(m.context) : 272000),
    maxTokens: outOverride || (Number(m.output) > 0 ? Number(m.output) : 128000),
    cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
    baseUrl,
    // magpie renders a model's npm/url/apiId from this: the model itself must
    // point at the local gateway, not at the SDK's default host.
    api: { id: m.id, url: baseUrl, npm: "@ai-sdk/anthropic" },
  }));
}

async function healthy(baseUrl) {
  const root = baseUrl.replace(/\/v1$/, "");
  try {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), 1200);
    const res = await fetch(`${root}/health`, { signal: controller.signal });
    clearTimeout(timer);
    return res.ok;
  } catch {
    return false;
  }
}

async function ensureGateway(baseUrl) {
  if (await healthy(baseUrl)) return true;
  const bin = process.env.CODEX_ATOMIC_BIN;
  if (!bin || !existsSync(bin)) return false;
  try {
    const child = spawn(bin, ["--no-open"], {
      detached: true,
      stdio: "ignore",
      windowsHide: true,
    });
    child.unref();
  } catch {
    return false;
  }
  for (let i = 0; i < 20; i += 1) {
    await new Promise((r) => setTimeout(r, 250));
    if (await healthy(baseUrl)) return true;
  }
  return false;
}

export default function codexAtomic(pi) {
  const state = readState();
  const baseUrl = resolveBaseUrl(state);
  const apiKey = resolveCallerKey(state);
  const models = resolveModels(state, baseUrl);

  // Fire-and-forget: bring the gateway up so the first chat isn't a cold miss.
  void ensureGateway(baseUrl);

  pi.registerProvider(PROVIDER_ID, {
    name: PROVIDER_NAME,
    baseUrl,
    // magpie hands a pi provider its requests as Anthropic Messages, so the
    // provider must be declared with pi-ai's anthropic-messages api.
    api: "anthropic-messages",
    apiKey,
    models,
    // Headers the gateway understands for per-request overrides.
    headers: {
      "X-Codex-Service-Tier": process.env.CODEX_ATOMIC_SERVICE_TIER || "",
    },
  });

  if (typeof pi.registerCommand === "function") {
    pi.registerCommand("codex-atomic-status", {
      description: "Show the Codex Atomic gateway URL, caller key and model count",
      async handler() {
        const ok = await healthy(baseUrl);
        return [
          `gateway: ${baseUrl}`,
          `status: ${ok ? "online" : "offline"}`,
          `models: ${models.length}`,
          `caller key: ${apiKey.slice(0, 8)}…`,
          `state: ${statePath()}`,
        ].join("\n");
      },
    });
  }
}

export { resolveBaseUrl, resolveModels, ensureGateway, statePath };
