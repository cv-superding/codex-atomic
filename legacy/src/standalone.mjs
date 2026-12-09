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
const UI_HTML = `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Codex Atomic</title>
<style>
  :root {
    color-scheme: light;
    --bg: #f5f5f7;
    --surface: #ffffff;
    --surface-subtle: rgba(118, 118, 128, 0.08);
    --surface-hover: rgba(118, 118, 128, 0.12);
    --track: rgba(118, 118, 128, 0.12);
    --seg-active: #ffffff;
    --border: rgba(0, 0, 0, 0.08);
    --divider: rgba(0, 0, 0, 0.06);
    --input-bg: #ffffff;
    --input-border: rgba(0, 0, 0, 0.13);
    --input-border-hover: rgba(0, 0, 0, 0.24);
    --text: #1d1d1f;
    --text-secondary: #6e6e73;
    --text-tertiary: #86868b;
    --accent: #0071e3;
    --accent-hover: #0077ed;
    --accent-active: #0066cc;
    --accent-soft: rgba(0, 113, 227, 0.09);
    --accent-border: rgba(0, 113, 227, 0.32);
    --focus-ring: rgba(0, 122, 255, 0.24);
    --ok: #34c759;
    --ok-text: #1d7a36;
    --ok-soft: rgba(52, 199, 89, 0.12);
    --warn: #ff9500;
    --warn-text: #a15500;
    --warn-soft: rgba(255, 149, 0, 0.13);
    --err: #ff3b30;
    --err-text: #c9251d;
    --err-soft: rgba(255, 59, 48, 0.11);
    --bar-bg: rgba(245, 245, 247, 0.82);
    --toast-bg: rgba(29, 29, 31, 0.88);
    --toast-text: #f5f5f7;
    --scrim: rgba(0, 0, 0, 0.28);
    --btn-bg: rgba(118, 118, 128, 0.10);
    --btn-hover: rgba(118, 118, 128, 0.16);
    --btn-active: rgba(118, 118, 128, 0.22);
    --chip-off-bg: rgba(118, 118, 128, 0.07);
    --chip-off-hover: rgba(118, 118, 128, 0.12);
    --chip-on-bg: #ffffff;
    --chip-on-border: rgba(0, 0, 0, 0.13);
    --chip-on-shadow: 0 1px 2px rgba(0, 0, 0, 0.05), 0 0.5px 1px rgba(0, 0, 0, 0.03);
    --card-shadow: 0 0.5px 1px rgba(0, 0, 0, 0.04), 0 1px 2px rgba(0, 0, 0, 0.02);
    --seg-shadow: 0 1px 2px rgba(0, 0, 0, 0.08), 0 0.5px 1px rgba(0, 0, 0, 0.05);
    --modal-shadow: 0 20px 48px rgba(0, 0, 0, 0.16), 0 2px 8px rgba(0, 0, 0, 0.06);
    --font-sans: -apple-system, BlinkMacSystemFont, "SF Pro Text", "SF Pro Display", "PingFang SC", "Hiragino Sans GB", "Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif;
    --font-mono: "SF Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
    --ease: cubic-bezier(0.25, 0.1, 0.25, 1);
  }

  html[data-theme="dark"] {
    color-scheme: dark;
    --bg: #161618;
    --surface: #232326;
    --surface-subtle: rgba(255, 255, 255, 0.06);
    --surface-hover: rgba(255, 255, 255, 0.1);
    --track: rgba(118, 118, 128, 0.24);
    --seg-active: #3a3a3e;
    --border: rgba(255, 255, 255, 0.09);
    --divider: rgba(255, 255, 255, 0.07);
    --input-bg: #1a1a1d;
    --input-border: rgba(255, 255, 255, 0.12);
    --input-border-hover: rgba(255, 255, 255, 0.22);
    --text: #f5f5f7;
    --text-secondary: rgba(235, 235, 245, 0.62);
    --text-tertiary: rgba(235, 235, 245, 0.36);
    --accent: #0a84ff;
    --accent-hover: #2997ff;
    --accent-active: #0071e3;
    --accent-soft: rgba(10, 132, 255, 0.16);
    --accent-border: rgba(10, 132, 255, 0.44);
    --focus-ring: rgba(10, 132, 255, 0.32);
    --ok: #30d158;
    --ok-text: #4cd964;
    --ok-soft: rgba(48, 209, 88, 0.16);
    --warn: #ff9f0a;
    --warn-text: #ffb340;
    --warn-soft: rgba(255, 159, 10, 0.16);
    --err: #ff453a;
    --err-text: #ff6961;
    --err-soft: rgba(255, 69, 58, 0.16);
    --bar-bg: rgba(22, 22, 24, 0.82);
    --toast-bg: rgba(44, 44, 48, 0.94);
    --toast-text: #f5f5f7;
    --scrim: rgba(0, 0, 0, 0.56);
    --btn-bg: rgba(255, 255, 255, 0.09);
    --btn-hover: rgba(255, 255, 255, 0.14);
    --btn-active: rgba(255, 255, 255, 0.18);
    --chip-off-bg: rgba(255, 255, 255, 0.04);
    --chip-off-hover: rgba(255, 255, 255, 0.08);
    --chip-on-bg: #323236;
    --chip-on-border: rgba(255, 255, 255, 0.14);
    --chip-on-shadow: inset 0 0.5px 0 rgba(255, 255, 255, 0.07);
    --card-shadow: none;
    --seg-shadow: 0 1px 2px rgba(0, 0, 0, 0.35), inset 0 0.5px 0 rgba(255, 255, 255, 0.08);
    --modal-shadow: 0 24px 56px rgba(0, 0, 0, 0.55);
  }

  *, *::before, *::after { box-sizing: border-box; }

  html, body {
    margin: 0;
    padding: 0;
    min-height: 100%;
    background: var(--bg);
    color: var(--text);
    font: 13px/1.48 var(--font-sans);
    -webkit-font-smoothing: antialiased;
    -moz-osx-font-smoothing: grayscale;
    text-rendering: optimizeLegibility;
  }

  .page {
    max-width: 720px;
    margin: 0 auto;
    padding: 22px 20px 80px;
    display: flex;
    flex-direction: column;
    gap: 18px;
  }

  /* Header */
  .header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    padding: 2px 4px;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 12px;
    min-width: 0;
  }
  .brand-icon {
    width: 34px;
    height: 34px;
    border-radius: 9px;
    object-fit: cover;
    flex-shrink: 0;
    box-shadow: inset 0 0 0 0.5px rgba(255, 255, 255, 0.14), 0 1px 2px rgba(0, 0, 0, 0.12);
  }
  .brand-meta {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }
  .brand-title {
    font-size: 16px;
    font-weight: 600;
    letter-spacing: -0.018em;
    line-height: 1.25;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .addr-btn {
    border: none;
    background: transparent;
    padding: 0;
    margin: 0;
    color: var(--text-secondary);
    font: 12px/1.35 var(--font-mono);
    font-variant-numeric: tabular-nums;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    cursor: pointer;
    align-self: flex-start;
    transition: color .15s var(--ease);
  }
  .addr-btn:hover { color: var(--accent); }
  .addr-btn svg { opacity: 0.65; }
  .addr-btn:hover svg { opacity: 1; }

  .header-right {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-shrink: 0;
  }
  .state-label {
    font-size: 12px;
    color: var(--text-secondary);
    user-select: none;
  }

  /* Apple Switch */
  .switch {
    position: relative;
    display: inline-block;
    width: 40px;
    height: 24px;
    cursor: pointer;
    flex-shrink: 0;
  }
  .switch input {
    position: absolute;
    opacity: 0;
    width: 0;
    height: 0;
  }
  .slider {
    position: absolute;
    inset: 0;
    background: var(--track);
    border-radius: 999px;
    transition: background-color .22s var(--ease);
    box-shadow: inset 0 0 0 0.5px var(--border);
  }
  .slider::before {
    content: "";
    position: absolute;
    width: 20px;
    height: 20px;
    left: 2px;
    top: 2px;
    background: #ffffff;
    border-radius: 50%;
    transition: transform .22s cubic-bezier(0.32, 0.72, 0, 1);
    box-shadow: 0 1px 3px rgba(0, 0, 0, 0.22), 0 0.5px 1px rgba(0, 0, 0, 0.12);
  }
  .switch input:checked + .slider {
    background: var(--ok);
    box-shadow: none;
  }
  .switch input:checked + .slider::before {
    transform: translateX(16px);
  }
  .switch input:focus-visible + .slider {
    box-shadow: 0 0 0 3px var(--focus-ring);
  }

  /* Sections */
  .section {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .section-head {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 12px;
    padding: 0 12px;
  }
  .section-title {
    font-size: 12px;
    font-weight: 500;
    color: var(--text-secondary);
    letter-spacing: 0.01em;
    user-select: none;
  }
  .section-aux {
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: 12px;
    color: var(--text-tertiary);
    font-variant-numeric: tabular-nums;
  }

  /* Grouped Card */
  .card {
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 13px;
    box-shadow: var(--card-shadow);
    overflow: hidden;
  }

  /* Inset Settings Rows */
  .setting-row {
    position: relative;
    display: grid;
    grid-template-columns: 104px minmax(0, 1fr);
    gap: 14px;
    align-items: center;
    padding: 10px 16px;
  }
  .setting-row.align-top {
    align-items: start;
  }
  .setting-row + .setting-row::before {
    content: "";
    position: absolute;
    top: 0;
    left: 16px;
    right: 0;
    height: 1px;
    background: var(--divider);
  }
  .setting-label {
    font-size: 13px;
    color: var(--text);
    user-select: none;
  }
  .setting-row.align-top .setting-label {
    padding-top: 6px;
  }
  .setting-control {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-width: 0;
  }
  .subtext {
    font-size: 11.5px;
    color: var(--text-tertiary);
    line-height: 1.4;
  }
  .mono {
    font-family: var(--font-mono);
    font-variant-numeric: tabular-nums;
  }

  /* Upstream Status Card */
  .upstream-main {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 14px;
    padding: 13px 16px;
    flex-wrap: wrap;
  }
  .upstream-id {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
    flex: 1;
  }
  .upstream-text {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .upstream-primary {
    display: flex;
    align-items: center;
    gap: 7px;
    font-size: 13px;
    font-weight: 500;
    color: var(--text);
    min-width: 0;
  }
  .upstream-who {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .upstream-sub {
    font-size: 11.5px;
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .plan-tag {
    display: inline-flex;
    align-items: center;
    padding: 1px 6px;
    border-radius: 5px;
    background: var(--surface-subtle);
    color: var(--text-secondary);
    font-size: 10.5px;
    font-weight: 600;
    letter-spacing: 0.03em;
    flex-shrink: 0;
  }

  .quota-strip {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 16px;
    padding: 10px 16px 12px;
    border-top: 1px solid var(--divider);
  }
  .quota-strip[hidden] { display: none; }
  .quota-item {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }
  .quota-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 11.5px;
    color: var(--text-secondary);
    font-variant-numeric: tabular-nums;
  }
  .quota-val {
    color: var(--text);
    font-weight: 500;
  }
  .quota-bar {
    height: 3.5px;
    border-radius: 999px;
    background: var(--track);
    overflow: hidden;
  }
  .quota-bar > i {
    display: block;
    height: 100%;
    border-radius: 999px;
    background: var(--accent);
    transition: width .35s var(--ease);
  }
  .quota-bar > i.warn { background: var(--warn); }
  .quota-bar > i.err { background: var(--err); }

  /* Status dot */
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    flex-shrink: 0;
    background: var(--text-tertiary);
  }
  .dot.ok { background: var(--ok); }
  .dot.warn { background: var(--warn); }
  .dot.err { background: var(--err); }

  /* Inputs */
  input[type="text"], input[type="password"] {
    width: 100%;
    height: 32px;
    border: 1px solid var(--input-border);
    background: var(--input-bg);
    color: var(--text);
    border-radius: 8px;
    padding: 0 10px;
    font: inherit;
    font-size: 13px;
    outline: none;
    transition: border-color .15s var(--ease), box-shadow .15s var(--ease), background-color .15s var(--ease);
  }
  input[type="text"]::placeholder,
  input[type="password"]::placeholder {
    color: var(--text-tertiary);
  }
  input[type="text"]:hover,
  input[type="password"]:hover {
    border-color: var(--input-border-hover);
  }
  input[type="text"]:focus,
  input[type="password"]:focus {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--focus-ring);
  }

  .input-wrap {
    position: relative;
    display: flex;
    align-items: center;
    width: 100%;
  }
  .input-wrap input {
    padding-right: 34px;
  }
  .input-action {
    position: absolute;
    right: 4px;
    width: 24px;
    height: 24px;
    border: none;
    background: transparent;
    color: var(--text-tertiary);
    border-radius: 6px;
    display: grid;
    place-items: center;
    cursor: pointer;
    transition: background-color .15s var(--ease), color .15s var(--ease);
  }
  .input-action:hover {
    background: var(--surface-subtle);
    color: var(--text);
  }

  /* Apple Segmented Control */
  .seg {
    display: inline-flex;
    align-items: center;
    background: var(--track);
    padding: 2px;
    border-radius: 8px;
    gap: 2px;
    align-self: flex-start;
    max-width: 100%;
    flex-wrap: wrap;
  }
  .seg button {
    border: none;
    background: transparent;
    color: var(--text-secondary);
    height: 26px;
    padding: 0 11px;
    border-radius: 6px;
    font: inherit;
    font-size: 12.5px;
    font-weight: 500;
    cursor: pointer;
    white-space: nowrap;
    transition: background-color .15s var(--ease), color .15s var(--ease), box-shadow .15s var(--ease);
  }
  .seg button:hover:not(.active):not(:disabled) {
    color: var(--text);
  }
  .seg button.active {
    background: var(--seg-active);
    color: var(--text);
    box-shadow: var(--seg-shadow);
  }
  .seg button:focus-visible {
    outline: none;
    box-shadow: 0 0 0 3px var(--focus-ring);
  }

  /* Inline Flex Helpers */
  .inline {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .inline.nowrap { flex-wrap: nowrap; }
  .inline .grow { flex: 1; min-width: 120px; }

  /* Buttons */
  .btn {
    height: 30px;
    padding: 0 12px;
    border-radius: 8px;
    border: 1px solid transparent;
    background: var(--btn-bg);
    color: var(--text);
    font: inherit;
    font-size: 12.5px;
    font-weight: 500;
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 5px;
    white-space: nowrap;
    user-select: none;
    transition: background-color .15s var(--ease), border-color .15s var(--ease), color .15s var(--ease), opacity .15s var(--ease);
  }
  .btn:hover:not(:disabled) {
    background: var(--btn-hover);
  }
  .btn:active:not(:disabled) {
    background: var(--btn-active);
  }
  .btn:focus-visible {
    outline: none;
    box-shadow: 0 0 0 3px var(--focus-ring);
  }
  .btn:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  .btn.subtle {
    border-color: transparent;
    background: var(--btn-bg);
  }
  .btn.subtle:hover:not(:disabled) {
    background: var(--btn-hover);
  }

  .btn.primary {
    background: var(--accent);
    border-color: transparent;
    color: #ffffff;
  }
  .btn.primary:hover:not(:disabled) {
    background: var(--accent-hover);
  }
  .btn.primary:active:not(:disabled) {
    background: var(--accent-active);
  }

  .btn.sm {
    height: 27px;
    padding: 0 10px;
    font-size: 12px;
    border-radius: 7px;
  }

  .link-btn {
    border: none;
    background: transparent;
    padding: 2px 4px;
    border-radius: 5px;
    color: var(--text-secondary);
    font: inherit;
    font-size: 12px;
    cursor: pointer;
    transition: color .15s var(--ease), background-color .15s var(--ease);
  }
  .link-btn:hover:not(:disabled) {
    color: var(--text);
    background: var(--surface-subtle);
  }
  .link-btn.accent {
    color: var(--accent);
    font-weight: 500;
  }
  .link-btn.accent:hover:not(:disabled) {
    background: var(--accent-soft);
  }
  .link-btn:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  .icon-btn {
    width: 26px;
    height: 26px;
    border: none;
    background: transparent;
    color: var(--text-secondary);
    border-radius: 6px;
    display: inline-grid;
    place-items: center;
    cursor: pointer;
    transition: background-color .15s var(--ease), color .15s var(--ease);
  }
  .icon-btn:hover:not(:disabled) {
    background: var(--surface-subtle);
    color: var(--text);
  }
  .icon-btn.danger:hover:not(:disabled) {
    background: var(--err-soft);
    color: var(--err-text);
  }
  .icon-btn:focus-visible {
    outline: none;
    box-shadow: 0 0 0 3px var(--focus-ring);
  }

  /* Probe Result Banner */
  .banner {
    display: none;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 11px;
    border-radius: 8px;
    font-size: 12px;
    line-height: 1.45;
    font-variant-numeric: tabular-nums;
  }
  .banner.show { display: flex; }
  .banner-body {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .banner-text {
    word-break: break-word;
  }
  .banner.info {
    background: var(--accent-soft);
    color: var(--text);
  }
  .banner.ok {
    background: var(--ok-soft);
    color: var(--ok-text);
  }
  .banner.err {
    background: var(--err-soft);
    color: var(--err-text);
  }

  /* Models Card */
  .models-toolbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 12px 16px;
    border-bottom: 1px solid var(--divider);
    flex-wrap: wrap;
  }
  .model-grid {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    padding: 14px 16px;
  }
  .model-chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 30px;
    padding: 0 11px;
    border-radius: 8px;
    border: 1px solid transparent;
    background: var(--chip-off-bg);
    color: var(--text-secondary);
    font: inherit;
    font-size: 12.5px;
    cursor: pointer;
    user-select: none;
    transition: background-color .15s var(--ease), border-color .15s var(--ease), color .15s var(--ease), box-shadow .15s var(--ease);
  }
  .model-chip:hover {
    background: var(--chip-off-hover);
    color: var(--text);
  }
  .model-chip.selected {
    border-color: var(--chip-on-border);
    background: var(--chip-on-bg);
    color: var(--text);
    font-weight: 500;
    box-shadow: var(--chip-on-shadow);
  }
  .model-chip.selected:hover {
    border-color: var(--input-border-hover);
  }
  .model-chip:focus-visible {
    outline: none;
    box-shadow: 0 0 0 3px var(--focus-ring);
  }
  .chip-check {
    width: 13px;
    height: 13px;
    color: var(--accent);
    flex-shrink: 0;
    display: none;
    align-items: center;
    justify-content: center;
  }
  .model-chip.selected .chip-check {
    display: inline-flex;
  }
  .chip-lat {
    font-size: 11px;
    font-weight: 500;
    font-variant-numeric: tabular-nums;
    padding: 1px 5px;
    border-radius: 5px;
    background: var(--surface-subtle);
    color: var(--text-secondary);
  }
  .chip-lat.ok {
    background: var(--ok-soft);
    color: var(--ok-text);
  }
  .chip-lat.err {
    background: var(--err-soft);
    color: var(--err-text);
  }
  .empty-state {
    font-size: 12.5px;
    color: var(--text-tertiary);
    padding: 4px 0;
  }

  .models-footer {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 16px;
    border-top: 1px solid var(--divider);
  }

  /* Accounts List */
  .acct-row {
    position: relative;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 11px 16px;
    flex-wrap: wrap;
  }
  .acct-row + .acct-row::before {
    content: "";
    position: absolute;
    top: 0;
    left: 44px;
    right: 0;
    height: 1px;
    background: var(--divider);
  }
  .acct-left {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }
  .acct-radio {
    width: 18px;
    height: 18px;
    border-radius: 50%;
    border: 1.5px solid var(--input-border-hover);
    background: transparent;
    padding: 0;
    display: grid;
    place-items: center;
    cursor: pointer;
    flex-shrink: 0;
    color: transparent;
    transition: background-color .15s var(--ease), border-color .15s var(--ease);
  }
  .acct-radio:hover {
    border-color: var(--accent);
  }
  .acct-radio.active {
    background: var(--accent);
    border-color: var(--accent);
    color: #ffffff;
  }
  .acct-key-block {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .acct-key-line {
    display: flex;
    align-items: center;
    gap: 7px;
  }
  .acct-key {
    font-family: var(--font-mono);
    font-size: 12.5px;
    font-weight: 500;
    color: var(--text);
  }
  .active-tag {
    font-size: 10.5px;
    font-weight: 500;
    padding: 1px 6px;
    border-radius: 5px;
    background: var(--surface-subtle);
    color: var(--text-secondary);
  }
  .acct-limits {
    display: flex;
    align-items: center;
    gap: 2px;
    flex-wrap: wrap;
    font-size: 11.5px;
    color: var(--text-tertiary);
    font-variant-numeric: tabular-nums;
  }
  .acct-limit-btn {
    border: none;
    background: transparent;
    padding: 1px 4px;
    margin-left: -4px;
    border-radius: 4px;
    font: inherit;
    color: inherit;
    cursor: pointer;
    transition: color .15s var(--ease), background-color .15s var(--ease);
  }
  .acct-limit-btn + .acct-limit-btn { margin-left: 0; }
  .acct-limit-btn.set {
    color: var(--text-secondary);
  }
  .acct-limit-btn:hover {
    background: var(--surface-subtle);
    color: var(--text);
  }
  .sep-dot {
    color: var(--text-tertiary);
    opacity: 0.6;
    user-select: none;
    padding: 0 2px;
  }
  .acct-actions {
    display: flex;
    align-items: center;
    gap: 2px;
    flex-shrink: 0;
  }

  .acct-add {
    position: relative;
    width: 100%;
    border: none;
    background: transparent;
    color: var(--accent);
    padding: 11px 16px;
    font: inherit;
    font-size: 12.5px;
    font-weight: 500;
    text-align: left;
    cursor: pointer;
    display: flex;
    align-items: center;
    gap: 8px;
    transition: background-color .15s var(--ease);
  }
  .acct-add::before {
    content: "";
    position: absolute;
    top: 0;
    left: 16px;
    right: 0;
    height: 1px;
    background: var(--divider);
  }
  .acct-add:hover {
    background: var(--surface-subtle);
  }

  /* Sticky Frosted Footer Bar */
  .dock {
    position: fixed;
    left: 0;
    right: 0;
    bottom: 0;
    background: var(--bar-bg);
    backdrop-filter: saturate(180%) blur(20px);
    -webkit-backdrop-filter: saturate(180%) blur(20px);
    border-top: 1px solid var(--divider);
    z-index: 40;
  }
  .dock-inner {
    max-width: 720px;
    margin: 0 auto;
    padding: 10px 20px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }
  .dirty-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: var(--text-secondary);
    opacity: 0;
    transition: opacity .18s var(--ease);
    pointer-events: none;
  }
  .dirty-pill.show {
    opacity: 1;
  }
  .dirty-pill i {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--accent);
  }

  /* Toast */
  .toast {
    position: fixed;
    left: 50%;
    bottom: 64px;
    transform: translate(-50%, 8px);
    background: var(--toast-bg);
    color: var(--toast-text);
    backdrop-filter: saturate(180%) blur(18px);
    -webkit-backdrop-filter: saturate(180%) blur(18px);
    border: 1px solid rgba(255, 255, 255, 0.1);
    padding: 8px 15px;
    border-radius: 999px;
    font-size: 12.5px;
    font-weight: 500;
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.18);
    opacity: 0;
    pointer-events: none;
    transition: opacity .2s var(--ease), transform .2s var(--ease);
    z-index: 110;
    max-width: calc(100vw - 32px);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .toast.show {
    opacity: 1;
    transform: translate(-50%, 0);
  }

  /* Apple Sheet Modal */
  .modal-backdrop {
    position: fixed;
    inset: 0;
    background: var(--scrim);
    backdrop-filter: blur(8px);
    -webkit-backdrop-filter: blur(8px);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 20px;
    z-index: 120;
    opacity: 0;
    pointer-events: none;
    transition: opacity .18s var(--ease);
  }
  .modal-backdrop.open {
    opacity: 1;
    pointer-events: auto;
  }
  .modal-card {
    width: 100%;
    max-width: 400px;
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 15px;
    padding: 18px 18px 16px;
    box-shadow: var(--modal-shadow);
    display: flex;
    flex-direction: column;
    gap: 12px;
    transform: scale(0.96);
    transition: transform .18s var(--ease);
  }
  .modal-backdrop.open .modal-card {
    transform: scale(1);
  }
  .modal-title {
    font-size: 14.5px;
    font-weight: 600;
    letter-spacing: -0.01em;
  }
  .modal-desc {
    font-size: 12px;
    color: var(--text-secondary);
    margin-top: -6px;
    line-height: 1.45;
  }
  .modal-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 2px;
  }

  @media (max-width: 600px) {
    .page { padding: 18px 14px 86px; gap: 18px; }
    .setting-row { grid-template-columns: 1fr; gap: 6px; padding: 12px 14px; }
    .setting-row.align-top .setting-label { padding-top: 0; }
    .setting-row + .setting-row::before { left: 14px; }
    .inline.nowrap { flex-wrap: wrap; }
    .quota-strip { grid-template-columns: 1fr; gap: 10px; }
    .dock-inner { padding: 10px 14px; }
  }

  @media (prefers-reduced-motion: reduce) {
    *, *::before, *::after {
      transition-duration: 0.01ms !important;
      animation-duration: 0.01ms !important;
    }
  }
</style>
</head>
<body>
  <main class="page">
    <!-- Minimal Header -->
    <header class="header">
      <div class="brand">
        <img id="topIcon" class="brand-icon" alt="" src="data:image/png;base64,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">
        <div class="brand-meta">
          <div id="topTitle" class="brand-title">Codex Atomic</div>
          <button type="button" id="addrLink" class="addr-btn" title="复制本地 Base URL">
            <span id="addrText">127.0.0.1:14336</span>
            <svg width="11" height="11" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <rect x="5.5" y="5.5" width="8" height="8" rx="1.8"/>
              <path d="M10.5 5.5V3.8A1.3 1.3 0 0 0 9.2 2.5H3.8A1.3 1.3 0 0 0 2.5 3.8v5.4a1.3 1.3 0 0 0 1.3 1.3h1.7"/>
            </svg>
          </button>
        </div>
      </div>

      <div class="header-right">
        <span id="enabledStateText" class="state-label">已启用</span>
        <label class="switch" title="启用或停用 Codex Atomic 本地网关">
          <input id="enabledToggle" type="checkbox" checked>
          <span class="slider"></span>
        </label>
      </div>
    </header>

    <!-- Section 1: Upstream Codex Auth -->
    <section class="section" aria-label="上游连接">
      <div class="section-head">
        <span class="section-title">上游连接</span>
      </div>
      <div class="card">
        <div class="upstream-main">
          <div class="upstream-id">
            <span id="upDot" class="dot"></span>
            <div class="upstream-text">
              <div class="upstream-primary">
                <span id="upStatusText" class="upstream-who">正在检测本机 Codex 登录…</span>
                <span id="upPlanTag" class="plan-tag" hidden></span>
              </div>
              <div id="upSubText" class="upstream-sub" hidden></div>
            </div>
          </div>
          <div class="inline">
            <button type="button" class="btn sm subtle" id="syncLocalBtn">同步本机登录</button>
            <button type="button" class="btn sm" id="manualTokenBtn">手动 Token</button>
          </div>
        </div>
        <div id="quotaStrip" class="quota-strip" hidden>
          <div class="quota-item">
            <div class="quota-head">
              <span>5 小时配额</span>
              <span id="quota5hVal" class="quota-val">—</span>
            </div>
            <div class="quota-bar"><i id="quota5hBar" style="width:0%"></i></div>
          </div>
          <div class="quota-item">
            <div class="quota-head">
              <span>7 天配额</span>
              <span id="quota7dVal" class="quota-val">—</span>
            </div>
            <div class="quota-bar"><i id="quota7dBar" style="width:0%"></i></div>
          </div>
        </div>
      </div>
    </section>

    <!-- Section 2: Gateway & Protocol -->
    <section class="section" aria-label="网关与协议">
      <div class="section-head">
        <span class="section-title">网关与协议</span>
      </div>
      <div class="card">
        <div class="setting-row">
          <label class="setting-label" for="nameInput">名称</label>
          <div class="setting-control">
            <input id="nameInput" type="text" value="Codex Atomic" autocomplete="off">
          </div>
        </div>

        <div class="setting-row align-top">
          <label class="setting-label" for="idInput">标识 ID</label>
          <div class="setting-control">
            <input id="idInput" class="mono" type="text" value="codex-atomic" autocomplete="off" spellcheck="false">
            <div class="subtext">在 Agent 中通过 <span id="idHint" class="mono">codex-atomic</span>/&lt;model&gt; 引用</div>
          </div>
        </div>

        <div class="setting-row">
          <div class="setting-label">协议</div>
          <div class="setting-control">
            <div class="seg" id="protoSeg" role="group" aria-label="API 协议">
              <button type="button" data-proto="responses" class="active">OpenAI Responses</button>
              <button type="button" data-proto="chat">OpenAI 兼容</button>
              <button type="button" data-proto="anthropic">Anthropic 兼容</button>
            </div>
          </div>
        </div>

        <div class="setting-row align-top">
          <div class="setting-label">速度档位</div>
          <div class="setting-control">
            <div class="seg" id="serviceTierSeg" role="group" aria-label="默认速度档位">
              <button type="button" data-tier="" class="active">标准</button>
              <button type="button" data-tier="fast">Fast</button>
              <button type="button" data-tier="flex">Flex</button>
            </div>
            <div id="serviceTierHint" class="subtext">默认按标准档位调用；请求体传 service_tier（fast / priority / flex / default）或请求头 X-Codex-Service-Tier 可按次覆盖。</div>
          </div>
        </div>

        <div class="setting-row">
          <label class="setting-label" for="baseUrlInput">Base URL</label>
          <div class="setting-control">
            <div class="input-wrap">
              <input id="baseUrlInput" class="mono" type="text" value="http://127.0.0.1:14336/v1" autocomplete="off" spellcheck="false">
              <button type="button" id="copyUrlBtn" class="input-action" title="复制 Base URL" aria-label="复制 Base URL">
                <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                  <rect x="5.5" y="5.5" width="8" height="8" rx="1.8"/>
                  <path d="M10.5 5.5V3.8A1.3 1.3 0 0 0 9.2 2.5H3.8A1.3 1.3 0 0 0 2.5 3.8v5.4a1.3 1.3 0 0 0 1.3 1.3h1.7"/>
                </svg>
              </button>
            </div>
          </div>
        </div>

        <div class="setting-row align-top">
          <label class="setting-label" for="trialModelInput">连通性</label>
          <div class="setting-control">
            <div class="inline nowrap">
              <input id="trialModelInput" class="grow mono" type="text" placeholder="试用模型 ID（留空自动选取）" autocomplete="off" spellcheck="false">
              <button type="button" class="btn" id="detectProtoBtn">检测协议</button>
              <button type="button" class="btn subtle" id="batchTestBtn">逐个检测已选模型</button>
            </div>
            <div id="protoBanner" class="banner" role="status" aria-live="polite">
              <div class="banner-body">
                <span id="protoBannerDot" class="dot"></span>
                <span id="protoBannerText" class="banner-text"></span>
              </div>
              <button type="button" id="dismissBannerBtn" class="icon-btn" title="关闭提示" aria-label="关闭提示">
                <svg width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" aria-hidden="true">
                  <path d="M4 4l8 8M12 4l-8 8"/>
                </svg>
              </button>
            </div>
          </div>
        </div>
      </div>
    </section>

    <!-- Section 3: Models -->
    <section class="section" aria-label="模型">
      <div class="section-head">
        <span class="section-title">模型</span>
        <div class="section-aux">
          <span id="selectedCountHint"></span>
          <button type="button" class="link-btn" id="selectAllBtn">全选</button>
          <button type="button" class="link-btn" id="selectNoneBtn">清空</button>
        </div>
      </div>
      <div class="card">
        <div class="models-toolbar">
          <div class="seg" id="modelFilterSeg" role="group" aria-label="筛选模型">
            <button type="button" data-filter="all" class="active">全部</button>
            <button type="button" data-filter="selected">已选</button>
            <button type="button" data-filter="latest">每系最新</button>
            <button type="button" data-filter="usage">用量</button>
          </div>
          <button type="button" class="btn sm subtle" id="refreshModelsBtn">
            <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M13.5 8a5.5 5.5 0 1 1-1.4-3.65"/>
              <path d="M13.5 2.75v2.75h-2.75"/>
            </svg>
            <span>重新获取模型</span>
          </button>
        </div>

        <div id="modelGrid" class="model-grid"></div>

        <div class="models-footer">
          <input id="customModelInput" class="grow mono" type="text" placeholder="添加自定义模型 ID…" autocomplete="off" spellcheck="false">
          <button type="button" class="btn subtle" id="addModelBtn">添加</button>
        </div>
      </div>
    </section>

    <!-- Section 4: Caller API Keys -->
    <section class="section" aria-label="访问密钥">
      <div class="section-head">
        <span class="section-title">访问密钥</span>
      </div>
      <div class="card">
        <div id="accountsList"></div>
        <button type="button" class="acct-add" id="addKeyBtn">
          <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" aria-hidden="true">
            <path d="M8 3.2v9.6M3.2 8h9.6"/>
          </svg>
          <span>添加密钥</span>
        </button>
      </div>
    </section>
  </main>

  <!-- Sticky Frosted Action Dock -->
  <footer class="dock">
    <div class="dock-inner">
      <div class="inline">
        <button type="button" class="link-btn" id="codexSetupBtn">追加模型到 Codex</button>
        <button type="button" class="link-btn" id="codexTakeoverBtn">接管桌面端</button>
        <button type="button" class="link-btn" id="codexRestoreBtn">恢复原配置</button>
        <button type="button" class="link-btn" id="copyConfigBtn">复制 JSON</button>
        <button type="button" class="link-btn" id="resetBtn">还原</button>
        <button type="button" class="link-btn" id="reloadBtn">刷新</button>
      </div>
      <div class="inline">
        <span id="dirtyPill" class="dirty-pill"><i></i><span>未保存</span></span>
        <button type="button" class="btn primary" id="saveBtn">保存</button>
      </div>
    </div>
  </footer>

  <!-- Input Sheet Modal -->
  <div id="modalBackdrop" class="modal-backdrop" aria-hidden="true">
    <div class="modal-card" role="dialog" aria-modal="true" aria-labelledby="modalTitle">
      <div id="modalTitle" class="modal-title"></div>
      <div id="modalDesc" class="modal-desc"></div>
      <input id="modalInput" class="mono" type="text" autocomplete="off" spellcheck="false">
      <div class="modal-actions">
        <button type="button" class="btn subtle" id="modalCancelBtn">取消</button>
        <button type="button" class="btn primary" id="modalOkBtn">确定</button>
      </div>
    </div>
  </div>

  <div id="toast" class="toast" role="status" aria-live="polite"></div>

<script>
(() => {
  const UI_TOKEN = "__UI_TOKEN_PLACEHOLDER__"
  const params = new URLSearchParams(location.search)
  const forcedTheme = params.get("theme")
  const mediaDark = matchMedia("(prefers-color-scheme: dark)")

  function applyTheme(dark) {
    if (dark) document.documentElement.setAttribute("data-theme", "dark")
    else document.documentElement.removeAttribute("data-theme")
  }
  applyTheme(forcedTheme === "dark" || (forcedTheme !== "light" && mediaDark.matches))
  if (forcedTheme !== "dark" && forcedTheme !== "light") {
    mediaDark.addEventListener?.("change", (ev) => applyTheme(ev.matches))
  }

  let appState = null
  let savedSnapshot = ""
  let upstreamInfo = null
  let rateLimits = null
  let modelFilter = "all"
  let batchRunning = false

  const $ = (id) => document.getElementById(id)

  const SVG_CHECK = \`<svg width="11" height="11" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3.5 8.5l3 3 6-6.5"/></svg>\`
  const SVG_COPY = \`<svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="5.5" y="5.5" width="8" height="8" rx="1.8"/><path d="M10.5 5.5V3.8A1.3 1.3 0 0 0 9.2 2.5H3.8A1.3 1.3 0 0 0 2.5 3.8v5.4a1.3 1.3 0 0 0 1.3 1.3h1.7"/></svg>\`
  const SVG_EDIT = \`<svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M11.4 2.6a1.5 1.5 0 0 1 2.1 2.1L6 12.2l-3 .8.8-3 7.6-7.4Z"/></svg>\`
  const SVG_TRASH = \`<svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 4.5h10M6.2 4.5V3.2a.7.7 0 0 1 .7-.7h2.2a.7.7 0 0 1 .7.7v1.3M4.5 4.5l.6 8.3a1 1 0 0 0 1 .9h3.8a1 1 0 0 0 1-.9l.6-8.3"/></svg>\`

  function toast(text) {
    const el = $("toast")
    el.textContent = text
    el.classList.add("show")
    clearTimeout(toast._t)
    toast._t = setTimeout(() => el.classList.remove("show"), 2400)
  }

  function copyText(text) {
    if (navigator.clipboard?.writeText) {
      return navigator.clipboard.writeText(text).catch(() => legacyCopy(text))
    }
    return Promise.resolve(legacyCopy(text))
  }

  function legacyCopy(text) {
    const ta = document.createElement("textarea")
    ta.value = text
    ta.style.position = "fixed"
    ta.style.opacity = "0"
    document.body.appendChild(ta)
    ta.select()
    try { document.execCommand("copy") } finally { document.body.removeChild(ta) }
  }

  function escapeHtml(s) {
    return String(s ?? "")
      .replaceAll("&", "&amp;")
      .replaceAll("<", "&lt;")
      .replaceAll(">", "&gt;")
      .replaceAll('"', "&quot;")
  }

  function currentDraftSnapshot() {
    if (!appState) return ""
    return JSON.stringify({
      enabled: $("enabledToggle").checked,
      name: $("nameInput").value.trim(),
      id: $("idInput").value.trim(),
      protocol: appState.protocol,
      defaultServiceTier: appState.defaultServiceTier || "",
      baseUrl: $("baseUrlInput").value.trim(),
      selected: (appState.models || []).filter((m) => m.selected).map((m) => m.id).sort(),
    })
  }

  function updateDirtyState() {
    if (!appState || !savedSnapshot) {
      $("dirtyPill").classList.remove("show")
      return
    }
    const dirty = currentDraftSnapshot() !== savedSnapshot
    $("dirtyPill").classList.toggle("show", dirty)
  }

  function markClean() {
    savedSnapshot = currentDraftSnapshot()
    updateDirtyState()
  }

  function syncSavedSelected() {
    if (!savedSnapshot || !appState) return
    try {
      const prev = JSON.parse(savedSnapshot)
      prev.selected = (appState.models || []).filter((m) => m.selected).map((m) => m.id).sort()
      savedSnapshot = JSON.stringify(prev)
      updateDirtyState()
    } catch {}
  }

  function openInputModal({ title, desc = "", value = "", placeholder = "", secret = false }) {
    return new Promise((resolve) => {
      const backdrop = $("modalBackdrop")
      const input = $("modalInput")
      $("modalTitle").textContent = title
      $("modalDesc").textContent = desc
      $("modalDesc").style.display = desc ? "block" : "none"
      input.type = secret ? "password" : "text"
      input.value = value
      input.placeholder = placeholder
      backdrop.classList.add("open")
      backdrop.setAttribute("aria-hidden", "false")
      setTimeout(() => { input.focus(); input.select() }, 20)

      const finish = (val) => {
        backdrop.classList.remove("open")
        backdrop.setAttribute("aria-hidden", "true")
        $("modalOkBtn").onclick = null
        $("modalCancelBtn").onclick = null
        backdrop.onclick = null
        input.onkeydown = null
        resolve(val)
      }
      $("modalOkBtn").onclick = () => finish(input.value)
      $("modalCancelBtn").onclick = () => finish(null)
      backdrop.onclick = (e) => { if (e.target === backdrop) finish(null) }
      input.onkeydown = (e) => {
        if (e.key === "Enter") finish(input.value)
        else if (e.key === "Escape") finish(null)
      }
    })
  }

  function setBanner(kind, text) {
    const el = $("protoBanner")
    const dot = $("protoBannerDot")
    const label = $("protoBannerText")
    if (!text) {
      el.className = "banner"
      label.textContent = ""
      return
    }
    el.className = \`banner show \${kind}\`
    dot.className = \`dot \${kind === "ok" ? "ok" : kind === "err" ? "err" : ""}\`
    if (kind === "info") dot.style.background = "var(--accent)"
    else dot.style.background = ""
    label.textContent = text
  }

  async function api(path, opts = {}) {
    const res = await fetch(path, {
      ...opts,
      headers: {
        "Content-Type": "application/json",
        "X-UI-Token": UI_TOKEN,
        ...(opts.headers || {}),
      },
    })
    const data = await res.json().catch(() => ({}))
    if (!res.ok) {
      const err = new Error(data.error || \`HTTP \${res.status}\`)
      err.data = data
      throw err
    }
    return data
  }

  function shortModelLabel(m) {
    if (m.displayName && String(m.displayName).trim()) return String(m.displayName).trim()
    return String(m.name || m.id || "").replace(/^Codex Atomic\\s*·\\s*/i, "")
  }

  function tierLabel(tier) {
    if (tier === "fast" || tier === "priority") return "Fast"
    if (tier === "flex") return "Flex"
    if (tier === "ultrafast") return "Ultrafast"
    return "标准"
  }

  function renderServiceTier() {
    const tier = appState?.defaultServiceTier || ""
    for (const btn of $("serviceTierSeg").querySelectorAll("button[data-tier]")) {
      const on = btn.dataset.tier === tier
      btn.classList.toggle("active", on)
      btn.setAttribute("aria-pressed", String(on))
    }
    const hint = $("serviceTierHint")
    if (tier === "fast") {
      hint.textContent = "已启用默认 Fast（aeon_child 传 serviceTier=\\"fast\\"，生成提速约 1.5x~2x，部分模型增加配额消耗；请求传 service_tier=\\"default\\" 可单次关闭）。"
    } else if (tier === "flex") {
      hint.textContent = "已启用默认 Flex（serviceTier=\\"flex\\"）；请求体传 service_tier 或请求头 X-Codex-Service-Tier 可按次覆盖。"
    } else {
      hint.textContent = "默认按标准档位调用；请求体传 service_tier（fast / priority / flex / default）或请求头 X-Codex-Service-Tier 可按次覆盖。"
    }
  }

  function render() {
    if (!appState) return
    $("topTitle").textContent = appState.name || appState.id
    $("topIcon").src = appState.icon
    $("addrText").textContent = \`127.0.0.1:\${appState.port}\`
    $("enabledToggle").checked = !!appState.enabled
    $("enabledStateText").textContent = appState.enabled ? "已启用" : "已停用"
    $("nameInput").value = appState.name
    $("idInput").value = appState.id
    $("idHint").textContent = appState.id
    $("baseUrlInput").value = appState.baseUrl

    for (const btn of $("protoSeg").querySelectorAll("button[data-proto]")) {
      const on = btn.dataset.proto === appState.protocol
      btn.classList.toggle("active", on)
      btn.setAttribute("aria-pressed", String(on))
    }

    renderServiceTier()
    renderAccounts()
    renderUpstream()
    renderModels()
    updateDirtyState()
  }

  function setQuotaBar(barEl, valEl, pctRaw) {
    const pct = Number(pctRaw)
    if (!Number.isFinite(pct)) {
      valEl.textContent = "—"
      barEl.style.width = "0%"
      barEl.className = ""
      return
    }
    const clamped = Math.max(0, Math.min(100, Math.round(pct)))
    valEl.textContent = \`\${clamped}%\`
    barEl.style.width = \`\${clamped}%\`
    barEl.className = clamped >= 90 ? "err" : clamped >= 75 ? "warn" : ""
  }

  function renderUpstream() {
    const dot = $("upDot")
    const txt = $("upStatusText")
    const sub = $("upSubText")
    const planTag = $("upPlanTag")
    const quota = $("quotaStrip")

    planTag.hidden = true
    sub.hidden = true
    quota.hidden = true

    if (!upstreamInfo || !upstreamInfo.connected) {
      dot.className = "dot err"
      txt.textContent = "未连接上游 Codex 凭据"
      sub.textContent = upstreamInfo?.codexAuthPath || "~/.codex/auth.json"
      sub.hidden = false
      return
    }

    if (upstreamInfo.verified === false) {
      dot.className = "dot warn"
      txt.textContent = "上游凭据已失效"
      sub.textContent = upstreamInfo.error || "请重新同步本机登录或填写新 Token"
      sub.hidden = false
      return
    }

    dot.className = "dot ok"
    txt.textContent = upstreamInfo.email || upstreamInfo.accountId || upstreamInfo.maskedToken || "已连接"
    if (upstreamInfo.plan) {
      planTag.textContent = String(upstreamInfo.plan).replace(/^PLAN_TYPE_/i, "").toUpperCase()
      planTag.hidden = false
    }
    const srcLabel = upstreamInfo.source === "manual" ? "手动 Token" : "本机 Codex 登录"
    sub.textContent = \`已通过\${srcLabel}连接\`
    sub.hidden = false

    if (rateLimits && (rateLimits.primary || rateLimits.secondary)) {
      setQuotaBar($("quota5hBar"), $("quota5hVal"), rateLimits.primary?.usedPercent)
      setQuotaBar($("quota7dBar"), $("quota7dVal"), rateLimits.secondary?.usedPercent)
      quota.hidden = false
    }
  }

  function renderAccounts() {
    const host = $("accountsList")
    host.innerHTML = ""
    const list = appState.accounts || []
    const canDelete = list.length > 1

    for (const a of list) {
      const row = document.createElement("div")
      row.className = "acct-row"
      const concSet = a.concurrencyLimit > 0
      const spendSet = a.spendLimit > 0
      const balSet = a.balance != null

      const concText = concSet ? \`并发 \${a.concurrencyLimit}\` : "不限并发"
      const spendText = spendSet ? \`上限 $\${a.spendLimit}\` : "无上限"
      const balText = balSet ? \`余额 $\${a.balance}\` : "余额"

      row.innerHTML = \`
        <div class="acct-left">
          <button type="button" class="acct-radio \${a.active ? "active" : ""}" data-act="activate" title="\${a.active ? "当前使用中" : "设为当前密钥"}" aria-label="设为当前密钥">\${SVG_CHECK}</button>
          <div class="acct-key-block">
            <div class="acct-key-line">
              <span class="acct-key">\${escapeHtml(a.maskedKey)}</span>
              \${a.active ? \`<span class="active-tag">使用中</span>\` : ""}
            </div>
            <div class="acct-limits">
              <button type="button" class="acct-limit-btn \${concSet ? "set" : ""}" data-act="conc" title="设置并发上限">\${concText}</button>
              <span class="sep-dot">·</span>
              <button type="button" class="acct-limit-btn \${spendSet ? "set" : ""}" data-act="spend" title="设置消费上限">\${spendText}</button>
              <span class="sep-dot">·</span>
              <button type="button" class="acct-limit-btn \${balSet ? "set" : ""}" data-act="balance" title="设置显示余额">\${balText}</button>
            </div>
          </div>
        </div>
        <div class="acct-actions">
          <button type="button" class="icon-btn" data-act="copy" title="复制完整密钥" aria-label="复制完整密钥">\${SVG_COPY}</button>
          <button type="button" class="icon-btn" data-act="edit" title="编辑密钥" aria-label="编辑密钥">\${SVG_EDIT}</button>
          \${canDelete ? \`<button type="button" class="icon-btn danger" data-act="delete" title="删除密钥" aria-label="删除密钥">\${SVG_TRASH}</button>\` : ""}
        </div>
      \`

      row.addEventListener("click", async (ev) => {
        const btn = ev.target.closest("[data-act]")
        if (!btn) return
        const act = btn.dataset.act
        try {
          if (act === "copy") {
            await copyText(a.key)
            toast("已复制完整密钥")
          } else if (act === "activate") {
            if (a.active) return
            const r = await api(\`/api/ui/accounts/\${encodeURIComponent(a.id)}\`, {
              method: "PUT",
              body: JSON.stringify({ active: true }),
            })
            appState = r.state
            renderAccounts()
            toast("已切换当前密钥")
          } else if (act === "edit") {
            const nextKey = await openInputModal({
              title: "编辑访问密钥",
              desc: "用于调用本地代理接口的 Bearer Token",
              value: a.key,
              placeholder: "cae_...",
            })
            if (nextKey && nextKey.trim()) {
              const r = await api(\`/api/ui/accounts/\${encodeURIComponent(a.id)}\`, {
                method: "PUT",
                body: JSON.stringify({ key: nextKey.trim() }),
              })
              appState = r.state
              renderAccounts()
              toast("密钥已更新")
            }
          } else if (act === "delete") {
            const r = await api(\`/api/ui/accounts/\${encodeURIComponent(a.id)}\`, { method: "DELETE" })
            appState = r.state
            renderAccounts()
            toast("已删除密钥")
          } else if (act === "conc") {
            const v = await openInputModal({
              title: "并发上限",
              desc: "填写 0 表示不限制并发",
              value: String(a.concurrencyLimit || 0),
            })
            if (v !== null && !Number.isNaN(Number(v))) {
              const r = await api(\`/api/ui/accounts/\${encodeURIComponent(a.id)}\`, {
                method: "PUT",
                body: JSON.stringify({ concurrencyLimit: Math.max(0, Number(v)) }),
              })
              appState = r.state
              renderAccounts()
            }
          } else if (act === "spend") {
            const v = await openInputModal({
              title: "消费上限 (USD)",
              desc: "填写 0 表示无消费上限",
              value: String(a.spendLimit || 0),
            })
            if (v !== null && !Number.isNaN(Number(v))) {
              const r = await api(\`/api/ui/accounts/\${encodeURIComponent(a.id)}\`, {
                method: "PUT",
                body: JSON.stringify({ spendLimit: Math.max(0, Number(v)) }),
              })
              appState = r.state
              renderAccounts()
            }
          } else if (act === "balance") {
            const v = await openInputModal({
              title: "显示余额 (USD)",
              desc: "留空则清除余额显示",
              value: a.balance == null ? "" : String(a.balance),
            })
            if (v !== null) {
              const balance = v.trim() === "" ? null : Number(v)
              if (balance === null || !Number.isNaN(balance)) {
                const r = await api(\`/api/ui/accounts/\${encodeURIComponent(a.id)}\`, {
                  method: "PUT",
                  body: JSON.stringify({ balance }),
                })
                appState = r.state
                renderAccounts()
              }
            }
          }
        } catch (err) {
          toast(\`操作失败：\${err.message}\`)
        }
      })
      host.appendChild(row)
    }
  }

  function filteredModels() {
    const list = appState.models || []
    if (modelFilter === "selected") return list.filter((m) => m.selected)
    if (modelFilter === "latest") return list.filter((m) => m.latest)
    if (modelFilter === "usage") return list.filter((m) => (m.usageCount || 0) > 0)
    return list
  }

  function renderModels() {
    const grid = $("modelGrid")
    grid.innerHTML = ""
    const all = appState.models || []
    const list = filteredModels()
    const totalSel = all.filter((m) => m.selected).length
    $("selectedCountHint").textContent = \`已选 \${totalSel} / \${all.length}\`

    for (const m of list) {
      const chip = document.createElement("button")
      chip.type = "button"
      chip.className = \`model-chip \${m.selected ? "selected" : ""}\`
      chip.dataset.modelId = m.id
      chip.title = m.id
      chip.setAttribute("aria-pressed", String(!!m.selected))

      let badge = ""
      if (m.lastTest) {
        if (m.lastTest.ok) {
          badge = \`<span class="chip-lat ok">\${(m.lastTest.latencyMs / 1000).toFixed(1)}s</span>\`
        } else {
          badge = \`<span class="chip-lat err" title="\${escapeHtml(m.lastTest.error || "failed")}">失败</span>\`
        }
      } else if (modelFilter === "usage") {
        badge = \`<span class="chip-lat">\${m.usageCount || 0} 次</span>\`
      }

      chip.innerHTML = \`<span class="chip-check">\${SVG_CHECK}</span><span>\${escapeHtml(shortModelLabel(m))}</span>\${badge}\`
      chip.addEventListener("click", () => {
        m.selected = !m.selected
        renderModels()
        updateDirtyState()
      })
      grid.appendChild(chip)
    }

    if (list.length === 0) {
      const empty = document.createElement("div")
      empty.className = "empty-state"
      empty.textContent = modelFilter === "usage" ? "暂无调用记录" : "当前筛选下没有模型"
      grid.appendChild(empty)
    }
  }

  async function loadState() {
    try {
      const data = await api("/api/ui/state")
      appState = data.state
      upstreamInfo = data.upstream
      rateLimits = data.rateLimits
      render()
      markClean()
    } catch (err) {
      setBanner("err", \`加载配置失败：\${err.message}\`)
    }
  }

  async function saveState() {
    if (!appState) return
    const payload = {
      enabled: $("enabledToggle").checked,
      name: $("nameInput").value.trim(),
      id: $("idInput").value.trim(),
      protocol: appState.protocol,
      defaultServiceTier: appState.defaultServiceTier || "",
      baseUrl: $("baseUrlInput").value.trim(),
      selectedModelIds: (appState.models || []).filter((m) => m.selected).map((m) => m.id),
    }
    const r = await api("/api/ui/state", { method: "POST", body: JSON.stringify(payload) })
    appState = r.state
    render()
    markClean()
    toast("配置已保存")
  }

  async function runProtocolProbe(triggerBtn) {
    if (triggerBtn) triggerBtn.disabled = true
    const trial = $("trialModelInput").value.trim()
    setBanner("info", \`正在检测\${trial ? \` \${trial}\` : "首选模型"}…\`)
    try {
      const r = await api("/api/ui/detect-protocol", {
        method: "POST",
        body: JSON.stringify({
          model: trial || undefined,
          effort: "low",
          serviceTier: appState?.defaultServiceTier || "default",
        }),
      })
      appState = r.state
      renderModels()
      const tierNote =
        r.requestedServiceTier && r.requestedServiceTier !== "default" && r.appliedServiceTier === "default"
          ? \`\${tierLabel(r.appliedServiceTier)}（已回退）\`
          : tierLabel(r.appliedServiceTier)
      setBanner(
        "ok",
        \`已连通 · \${r.model} · \${tierNote} · 首字 \${r.ttftMs}ms / 总耗时 \${r.latencyMs}ms\`,
      )
    } catch (err) {
      if (err?.data?.state) {
        appState = err.data.state
        renderModels()
      }
      setBanner("err", \`检测失败：\${err.message}\`)
    } finally {
      if (triggerBtn) triggerBtn.disabled = false
    }
  }

  async function addCustomModel() {
    const id = $("customModelInput").value.trim()
    if (!id) return toast("请输入模型 ID")
    try {
      const r = await api("/api/ui/models/add", { method: "POST", body: JSON.stringify({ id }) })
      appState = r.state
      $("customModelInput").value = ""
      renderModels()
      syncSavedSelected()
      toast(\`已添加 \${id}\`)
    } catch (err) {
      toast(\`添加失败：\${err.message}\`)
    }
  }

  // Events
  $("nameInput").addEventListener("input", () => {
    $("topTitle").textContent = $("nameInput").value.trim() || $("idInput").value.trim() || "Codex Atomic"
    updateDirtyState()
  })

  $("idInput").addEventListener("input", () => {
    $("idHint").textContent = $("idInput").value.trim() || "codex-atomic"
    updateDirtyState()
  })

  $("baseUrlInput").addEventListener("input", updateDirtyState)

  $("enabledToggle").addEventListener("change", () => {
    $("enabledStateText").textContent = $("enabledToggle").checked ? "已启用" : "已停用"
    saveState().catch((e) => toast(\`保存失败：\${e.message}\`))
  })

  async function copyBaseUrl() {
    const u = $("baseUrlInput").value.trim()
    try {
      await copyText(u)
      toast(\`已复制 \${u}\`)
    } catch {
      toast(u)
    }
  }
  $("addrLink").addEventListener("click", copyBaseUrl)
  $("copyUrlBtn").addEventListener("click", copyBaseUrl)

  $("protoSeg").addEventListener("click", (ev) => {
    const btn = ev.target.closest("button[data-proto]")
    if (!btn || btn.disabled || !appState) return
    appState.protocol = btn.dataset.proto
    for (const b of $("protoSeg").querySelectorAll("button[data-proto]")) {
      const on = b === btn
      b.classList.toggle("active", on)
      b.setAttribute("aria-pressed", String(on))
    }
    updateDirtyState()
  })

  $("serviceTierSeg").addEventListener("click", (ev) => {
    const btn = ev.target.closest("button[data-tier]")
    if (!btn || btn.disabled || !appState) return
    appState.defaultServiceTier = btn.dataset.tier || ""
    renderServiceTier()
    updateDirtyState()
  })

  $("modelFilterSeg").addEventListener("click", (ev) => {
    const btn = ev.target.closest("button[data-filter]")
    if (!btn) return
    modelFilter = btn.dataset.filter
    for (const b of $("modelFilterSeg").querySelectorAll("button")) {
      const on = b === btn
      b.classList.toggle("active", on)
      b.setAttribute("aria-pressed", String(on))
    }
    renderModels()
  })

  $("selectAllBtn").addEventListener("click", () => {
    if (!appState) return
    for (const m of appState.models) m.selected = true
    renderModels()
    updateDirtyState()
  })
  $("selectNoneBtn").addEventListener("click", () => {
    if (!appState) return
    for (const m of appState.models) m.selected = false
    renderModels()
    updateDirtyState()
  })

  $("addModelBtn").addEventListener("click", addCustomModel)
  $("customModelInput").addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault()
      addCustomModel()
    }
  })

  $("trialModelInput").addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault()
      runProtocolProbe($("detectProtoBtn"))
    }
  })

  $("refreshModelsBtn").addEventListener("click", async () => {
    const btn = $("refreshModelsBtn")
    btn.disabled = true
    try {
      const r = await api("/api/ui/models/refresh", { method: "POST" })
      appState = r.state
      renderModels()
      syncSavedSelected()
      toast(\`已同步 \${r.count} 个模型\`)
    } catch (err) {
      toast(\`获取模型失败：\${err.message}\`)
    } finally {
      btn.disabled = false
    }
  })

  $("detectProtoBtn").addEventListener("click", () => runProtocolProbe($("detectProtoBtn")))
  $("dismissBannerBtn").addEventListener("click", () => setBanner("", ""))

  $("batchTestBtn").addEventListener("click", async () => {
    if (batchRunning) return
    const selected = (appState?.models || []).filter((m) => m.selected)
    if (selected.length === 0) return toast("请先选择至少一个模型")
    batchRunning = true
    $("batchTestBtn").disabled = true
    let okCount = 0
    try {
      for (let i = 0; i < selected.length; i++) {
        const m = selected[i]
        setBanner("info", \`逐个检测中 (\${i + 1}/\${selected.length}) · \${shortModelLabel(m)}…\`)
        try {
          const r = await api("/api/ui/detect-protocol", {
            method: "POST",
            body: JSON.stringify({
              model: m.id,
              effort: "low",
              serviceTier: appState?.defaultServiceTier || "default",
            }),
          })
          appState = r.state
          okCount++
        } catch (err) {
          if (err?.data?.state) appState = err.data.state
        }
        renderModels()
      }
      setBanner(
        okCount === selected.length ? "ok" : "err",
        \`检测完成：\${okCount} / \${selected.length} 个模型通过\`,
      )
    } finally {
      batchRunning = false
      $("batchTestBtn").disabled = false
    }
  })

  $("syncLocalBtn").addEventListener("click", async () => {
    const btn = $("syncLocalBtn")
    btn.disabled = true
    try {
      const r = await api("/api/ui/auth/sync-local", { method: "POST" })
      appState = r.state
      upstreamInfo = r.upstream
      rateLimits = r.rateLimits
      render()
      markClean()
      toast(\`已同步本机登录（\${r.modelsCount} 个模型）\`)
    } catch (err) {
      toast(\`同步失败：\${err.message}\`)
    } finally {
      btn.disabled = false
    }
  })

  $("manualTokenBtn").addEventListener("click", async () => {
    const tok = await openInputModal({
      title: "粘贴 Token 或 auth.json",
      desc: "支持两种：① 直接贴 access_token（eyJ...）② 贴整段 auth.json 内容（从其他电脑拷来也行）。留空则恢复读取本机 ~/.codex/auth.json",
      placeholder: 'eyJhbGciOiJSUzI1NiIs...  或  {"tokens":{"access_token":"..."}}',
      secret: true,
    })
    if (tok === null) return
    try {
      const r = await api("/api/ui/auth/manual", {
        method: "POST",
        body: JSON.stringify({ accessToken: tok.trim() }),
      })
      upstreamInfo = r.upstream
      renderUpstream()
      toast(tok.trim() ? "Token 验证通过" : "已恢复自动读取本机登录")
    } catch (err) {
      toast(\`验证失败：\${err.message}\`)
    }
  })

  $("addKeyBtn").addEventListener("click", async () => {
    try {
      const r = await api("/api/ui/accounts", { method: "POST", body: JSON.stringify({}) })
      appState = r.state
      renderAccounts()
      toast(\`已生成新密钥 \${r.account.key.slice(0, 8)}…\`)
    } catch (err) {
      toast(\`添加失败：\${err.message}\`)
    }
  })

  $("saveBtn").addEventListener("click", () => saveState().catch((e) => toast(\`保存失败：\${e.message}\`)))
  $("reloadBtn").addEventListener("click", () => loadState().then(() => toast("已刷新")))
  $("resetBtn").addEventListener("click", () => loadState().then(() => toast("已还原")))

  const runCodexSetup = async (takeover) => {
    try {
      const app = appState || {}
      const models = (app.models || []).filter((m) => m.selected).map((m) => m.id)
      const r = await api("/api/ui/codex/setup", {
        method: "POST",
        body: JSON.stringify({ model: models[0] || "gpt-6-luna", takeover }),
      })
      toast(takeover ? "已接管桌面端默认 provider" : \`已追加 \${r.added?.length || 0} 个模型\`)
      alert(
        (takeover
          ? "已接管桌面端（会覆盖原有 provider）\\n\\n"
          : "已追加到现有模型列表，原有模型未动\\n\\n") +
        \`配置文件: \${r.catalogPath}\\n\` +
        \`模型总数: \${r.catalogCount}\\n\` +
        \`新增: \${(r.added || []).join(", ")}\`
      )
      loadState().catch(() => {})
    } catch (err) {
      toast(\`配置失败: \${err.message}\`)
    }
  }

  $("codexSetupBtn").addEventListener("click", () => runCodexSetup(false))
  $("codexTakeoverBtn").addEventListener("click", () => {
    if (confirm("接管会把默认 provider 改成 Codex Atomic，原来的 magpie 等配置会失效（可点「恢复原配置」还原）。继续？")) {
      runCodexSetup(true)
    }
  })
  $("codexRestoreBtn").addEventListener("click", async () => {
    try {
      const r = await api("/api/ui/codex/restore", { method: "POST", body: "{}" })
      toast(r.restored?.length ? \`已恢复 \${r.restored.join(", ")}\` : "没有可恢复的备份")
      loadState().catch(() => {})
    } catch (err) {
      toast(\`恢复失败: \${err.message}\`)
    }
  })

  $("copyConfigBtn").addEventListener("click", async () => {
    if (!appState) return
    const active = appState.accounts?.find((a) => a.active) || appState.accounts?.[0]
    const snippet = JSON.stringify(
      {
        id: appState.id,
        name: appState.name,
        protocol: appState.protocol,
        default_service_tier: appState.defaultServiceTier || "default",
        base_url: appState.baseUrl,
        api_key: active?.key || "",
        models: appState.models.filter((m) => m.selected).map((m) => m.id),
      },
      null,
      2,
    )
    try {
      await copyText(snippet)
      toast("已复制 JSON 配置")
    } catch {
      toast("复制失败")
    }
  })

  window.addEventListener("keydown", (e) => {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s") {
      e.preventDefault()
      saveState().catch((err) => toast(\`保存失败：\${err.message}\`))
    }
  })

  loadState()
})()
</script>
</body>
</html>
`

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
        let html = UI_HTML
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
if (true) {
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
