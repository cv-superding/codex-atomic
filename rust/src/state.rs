//! Local state store (`~/.config/magpie/codex-atomic-state.json`).
//!
//! The on-disk shape is deliberately kept identical to the JS build so an
//! existing state file, caller keys and model selection survive the rewrite.

use crate::config;
use crate::util;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const ICON_DATA_URI: &str = "data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAxMDAgMTAwIj48cmVjdCB4PSI0IiB5PSI0IiB3aWR0aD0iOTIiIGhlaWdodD0iOTIiIHJ4PSIyMiIgZmlsbD0iIzE0MUMyRSIvPjxnIGZpbGw9Im5vbmUiIHN0cm9rZS13aWR0aD0iNCIgc3Ryb2tlLWxpbmVjYXA9InJvdW5kIj48ZWxsaXBzZSBjeD0iNTAiIGN5PSI1MCIgcng9IjM0IiByeT0iMTQiIHN0cm9rZT0iIzk4QThDMCIgdHJhbnNmb3JtPSJyb3RhdGUoMCA1MCA1MCkiLz48ZWxsaXBzZSBjeD0iNTAiIGN5PSI1MCIgcng9IjM0IiByeT0iMTQiIHN0cm9rZT0iIzZBNUZBNCIgdHJhbnNmb3JtPSJyb3RhdGUoNjAgNTAgNTApIi8+PGVsbGlwc2UgY3g9IjUwIiBjeT0iNTAiIHJ4PSIzNCIgcnk9IjE0IiBzdHJva2U9IiM0RkIwQzYiIHRyYW5zZm9ybT0icm90YXRlKDEyMCA1MCA1MCkiLz48L2c+PGNpcmNsZSBjeD0iNTAiIGN5PSI1MCIgcj0iNyIgZmlsbD0iI0ZGRkZGRiIvPjxjaXJjbGUgY3g9IjUwIiBjeT0iNTAiIHI9IjMiIGZpbGw9IiM2QTVGQTQiLz48L3N2Zz4=";

pub fn default_state(port: u16) -> Value {
    let first_key = util::generate_caller_key();
    json!({
        "version": 1,
        "enabled": true,
        "name": config::PROVIDER_NAME,
        "id": config::PROVIDER_ID,
        "protocol": "responses",
        "port": port,
        "baseUrl": format!("http://127.0.0.1:{port}/v1"),
        "icon": ICON_DATA_URI,
        "iconPreset": "cube",
        "defaultEffort": "ultra",
        "defaultServiceTier": "",
        "reasoningSummary": true,
        "warmThreadPool": true,
        "requireCallerKey": false,
        "accounts": [{
            "id": util::new_uuid(),
            "key": first_key,
            "label": "default",
            "active": true,
            "concurrencyLimit": 0,
            "spendLimit": 0,
            "balance": Value::Null,
            "createdAt": util::now_iso(),
        }],
        "models": config::default_models()
            .iter()
            .map(|m| m.to_json(true))
            .collect::<Vec<_>>(),
        "customModels": [],
        "usageHistory": [],
        "upstreamAuth": Value::Null,
    })
}

pub struct StateStore {
    pub path: PathBuf,
    pub state: Value,
}

impl StateStore {
    pub fn load(path: Option<PathBuf>, port: u16) -> Self {
        let path = path.unwrap_or_else(config::state_path);
        let state = Self::read_or_init(&path, port);
        StateStore { path, state }
    }

    fn read_or_init(path: &Path, port: u16) -> Value {
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Ok(parsed) = serde_json::from_str::<Value>(&text) {
                if parsed.is_object() {
                    let mut merged = default_state(port);
                    if let (Some(base), Some(patch)) = (merged.as_object_mut(), parsed.as_object()) {
                        for (k, v) in patch {
                            base.insert(k.clone(), v.clone());
                        }
                    }
                    // Arrays that must never end up empty.
                    let accounts_ok = merged
                        .get("accounts")
                        .and_then(|v| v.as_array())
                        .map(|a| !a.is_empty())
                        .unwrap_or(false);
                    if !accounts_ok {
                        merged["accounts"] = default_state(port)["accounts"].clone();
                    }
                    let models_ok = merged
                        .get("models")
                        .and_then(|v| v.as_array())
                        .map(|a| !a.is_empty())
                        .unwrap_or(false);
                    if !models_ok {
                        merged["models"] = default_state(port)["models"].clone();
                    }
                    if merged.get("customModels").and_then(|v| v.as_array()).is_none() {
                        merged["customModels"] = json!([]);
                    }
                    if let Some(hist) = merged.get("usageHistory").and_then(|v| v.as_array()) {
                        if hist.len() > 200 {
                            let tail = hist[hist.len() - 200..].to_vec();
                            merged["usageHistory"] = Value::Array(tail);
                        }
                    } else {
                        merged["usageHistory"] = json!([]);
                    }
                    if let Some(p) = parsed.get("port").and_then(|v| v.as_u64()) {
                        if p > 0 {
                            merged["port"] = json!(p);
                        }
                    } else {
                        merged["port"] = json!(port);
                    }
                    let has_active = merged
                        .get("accounts")
                        .and_then(|v| v.as_array())
                        .map(|a| {
                            a.iter()
                                .any(|x| x.get("active").and_then(|b| b.as_bool()).unwrap_or(false))
                        })
                        .unwrap_or(false);
                    if !has_active {
                        if let Some(first) = merged
                            .get_mut("accounts")
                            .and_then(|v| v.as_array_mut())
                            .and_then(|a| a.first_mut())
                        {
                            first["active"] = json!(true);
                        }
                    }
                    return merged;
                }
            }
        }
        let fresh = default_state(port);
        let _ = write_atomic(path, &fresh);
        fresh
    }

    pub fn save(&self) {
        let _ = write_atomic(&self.path, &self.state);
    }

    pub fn get(&self) -> &Value {
        &self.state
    }

    pub fn update(&mut self, patch: &Value) {
        let Some(obj) = patch.as_object() else { return };
        let s = &mut self.state;
        if let Some(v) = obj.get("enabled").and_then(|v| v.as_bool()) {
            s["enabled"] = json!(v);
        }
        if let Some(v) = obj.get("name").and_then(|v| v.as_str()) {
            let trimmed: String = v.trim().chars().take(64).collect();
            if !trimmed.is_empty() {
                s["name"] = json!(trimmed);
            }
        }
        if let Some(v) = obj.get("id").and_then(|v| v.as_str()) {
            let t = v.trim();
            let ok = !t.is_empty()
                && t.len() <= 41
                && t.chars().next().map(|c| c.is_ascii_alphanumeric()).unwrap_or(false)
                && t.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-');
            if ok {
                s["id"] = json!(t);
            }
        }
        if let Some(v) = obj.get("protocol").and_then(|v| v.as_str()) {
            if matches!(v, "chat" | "responses" | "anthropic") {
                s["protocol"] = json!(v);
            }
        }
        if let Some(v) = obj.get("baseUrl").and_then(|v| v.as_str()) {
            if !v.trim().is_empty() {
                s["baseUrl"] = json!(v.trim());
            }
        }
        if let Some(v) = obj.get("icon").and_then(|v| v.as_str()) {
            let t = v.trim();
            let lower = t.to_lowercase();
            if lower.starts_with("data:image/") || lower.starts_with("https://") {
                s["icon"] = json!(t);
            }
        }
        if let Some(v) = obj.get("iconPreset").and_then(|v| v.as_str()) {
            s["iconPreset"] = json!(v.chars().take(32).collect::<String>());
        }
        if let Some(v) = obj.get("defaultEffort").and_then(|v| v.as_str()) {
            s["defaultEffort"] = json!(v);
        }
        if let Some(v) = obj.get("defaultServiceTier") {
            let tier = config::normalize_service_tier(v.as_str(), None).unwrap_or_default();
            s["defaultServiceTier"] = json!(tier);
        }
        if let Some(v) = obj.get("reasoningSummary").and_then(|v| v.as_bool()) {
            s["reasoningSummary"] = json!(v);
        }
        if let Some(v) = obj.get("warmThreadPool").and_then(|v| v.as_bool()) {
            s["warmThreadPool"] = json!(v);
        }
        if let Some(v) = obj.get("requireCallerKey").and_then(|v| v.as_bool()) {
            s["requireCallerKey"] = json!(v);
        }
        // Advertising overrides for context window / max output. 0 keeps the
        // per-model value that came from the upstream catalog.
        if let Some(v) = obj.get("limits").and_then(|v| v.as_object()) {
            let num = |key: &str| -> i64 {
                v.get(key)
                    .and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f as i64)))
                    .unwrap_or(0)
                    .clamp(0, 10_000_000)
            };
            s["limits"] = json!({ "context": num("context"), "maxOutput": num("maxOutput") });
        }
        if let Some(ids) = obj.get("selectedModelIds").and_then(|v| v.as_array()) {
            let wanted: Vec<String> = ids
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect();
            if let Some(models) = s.get_mut("models").and_then(|v| v.as_array_mut()) {
                for m in models.iter_mut() {
                    let id = m.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let sel = wanted.iter().any(|w| w == &id);
                    m["selected"] = json!(sel);
                }
            }
        }
        if let Some(v) = obj.get("upstreamAuth") {
            s["upstreamAuth"] = v.clone();
        }
        self.save();
    }

    pub fn sync_models(&mut self, live: &[Value]) {
        if live.is_empty() {
            return;
        }
        let old_models = self
            .state
            .get("models")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let lookup = |id: &str| -> Option<Value> {
            old_models
                .iter()
                .find(|m| m.get("id").and_then(|v| v.as_str()) == Some(id))
                .cloned()
        };

        let mut next: Vec<Value> = live
            .iter()
            .map(|m| {
                let id = util::get_string(m, "id");
                let old = lookup(&id);
                let mut entry = m.clone();
                entry["selected"] = json!(old
                    .as_ref()
                    .and_then(|o| o.get("selected"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true));
                entry["usageCount"] = old
                    .as_ref()
                    .and_then(|o| o.get("usageCount"))
                    .cloned()
                    .unwrap_or(json!(0));
                entry["lastTest"] = old
                    .as_ref()
                    .and_then(|o| o.get("lastTest"))
                    .cloned()
                    .unwrap_or(Value::Null);
                entry
            })
            .collect();

        let custom = self
            .state
            .get("customModels")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        for cm in custom {
            let id = util::get_string(&cm, "id");
            if next.iter().any(|x| util::get_string(x, "id") == id) {
                continue;
            }
            let old = lookup(&id);
            let mut entry = cm.clone();
            entry["selected"] = json!(old
                .as_ref()
                .and_then(|o| o.get("selected"))
                .and_then(|v| v.as_bool())
                .unwrap_or(true));
            entry["usageCount"] = old
                .as_ref()
                .and_then(|o| o.get("usageCount"))
                .cloned()
                .unwrap_or(json!(0));
            entry["lastTest"] = old
                .as_ref()
                .and_then(|o| o.get("lastTest"))
                .cloned()
                .unwrap_or(Value::Null);
            next.push(entry);
        }

        self.state["models"] = Value::Array(next);
        self.save();
    }

    pub fn add_custom_model(&mut self, id: &str, display_name: &str) -> Result<Value, String> {
        let clean_id = id.trim().to_string();
        if clean_id.is_empty() {
            return Err("Model ID is required".into());
        }
        if let Some(existing) = self
            .state
            .get_mut("models")
            .and_then(|v| v.as_array_mut())
            .and_then(|arr| {
                arr.iter_mut()
                    .find(|m| m.get("id").and_then(|v| v.as_str()) == Some(clean_id.as_str()))
            })
        {
            existing["selected"] = json!(true);
            let out = existing.clone();
            self.save();
            return Ok(out);
        }
        let clean_name = if display_name.trim().is_empty() {
            clean_id.clone()
        } else {
            display_name.trim().to_string()
        };
        let name = if clean_name.starts_with("Codex Atomic") {
            clean_name.clone()
        } else {
            format!("{}{}", config::DISPLAY_PREFIX, clean_name)
        };
        let entry = json!({
            "id": clean_id,
            "displayName": clean_name,
            "name": name,
            "context": 272000,
            "output": 128000,
            "efforts": config::VALID_EFFORTS,
            "defaultEffort": "medium",
            "family": "custom",
            "latest": true,
            "image": true,
            "custom": true,
            "selected": true,
            "usageCount": 0,
            "lastTest": Value::Null,
        });
        if let Some(arr) = self.state.get_mut("customModels").and_then(|v| v.as_array_mut()) {
            arr.push(entry.clone());
        }
        if let Some(arr) = self.state.get_mut("models").and_then(|v| v.as_array_mut()) {
            arr.push(entry.clone());
        }
        self.save();
        Ok(entry)
    }

    pub fn record_model_test(&mut self, model_id: &str, result: Value) {
        if let Some(m) = self
            .state
            .get_mut("models")
            .and_then(|v| v.as_array_mut())
            .and_then(|arr| {
                arr.iter_mut()
                    .find(|m| m.get("id").and_then(|v| v.as_str()) == Some(model_id))
            })
        {
            let mut r = result;
            r["at"] = json!(util::now_iso());
            m["lastTest"] = r;
        }
        self.save();
    }

    pub fn record_error(&mut self, model_id: &str, message: &str) {
        let entry = json!({
            "at": util::now_iso(),
            "model": model_id,
            "message": message,
        });
        let arr = self
            .state
            .as_object_mut()
            .unwrap()
            .entry("recentErrors".to_string())
            .or_insert_with(|| json!([]));
        if let Some(list) = arr.as_array_mut() {
            list.insert(0, entry);
            list.truncate(20);
        }
        self.save();
    }

    /// Access log: proves whether the desktop actually reaches THIS instance,
    /// on which port, with what body size and which status came back.
    pub fn record_request(&mut self, method: &str, path: &str, bytes: i64, status: u16, ms: u64) {
        let entry = json!({
            "at": util::now_iso(),
            "method": method,
            "path": path,
            "bytes": bytes,
            "status": status,
            "ms": ms,
            "outcome": "streaming",
        });
        let arr = self
            .state
            .as_object_mut()
            .unwrap()
            .entry("recentRequests".to_string())
            .or_insert_with(|| json!([]));
        if let Some(list) = arr.as_array_mut() {
            list.insert(0, entry);
            list.truncate(50);
        }
        self.save();
    }

    /// Fill in how the stream actually ended (completed / failed / client left /
    /// silent upstream end). The access line alone only proves the request was
    /// accepted; this is what tells apart "upstream broke" from "desktop gave up".
    pub fn finish_request(&mut self, outcome: &str) {
        let outcome: String = outcome.chars().take(300).collect();
        if let Some(list) = self
            .state
            .get_mut("recentRequests")
            .and_then(|v| v.as_array_mut())
        {
            if let Some(first) = list.first_mut() {
                first["outcome"] = json!(outcome);
            }
        }
        self.save();
    }

    pub fn record_usage(&mut self, model_id: &str, usage: Option<&Value>) {
        if let Some(m) = self
            .state
            .get_mut("models")
            .and_then(|v| v.as_array_mut())
            .and_then(|arr| {
                arr.iter_mut()
                    .find(|m| m.get("id").and_then(|v| v.as_str()) == Some(model_id))
            })
        {
            let count = m.get("usageCount").and_then(|v| v.as_i64()).unwrap_or(0);
            m["usageCount"] = json!(count + 1);
        }
        let entry = json!({
            "at": util::now_iso(),
            "model": model_id,
            "inputTokens": usage.and_then(|u| u.get("inputTokens")).and_then(|v| v.as_i64()).unwrap_or(0),
            "cachedInputTokens": usage.and_then(|u| u.get("cachedInputTokens")).and_then(|v| v.as_i64()).unwrap_or(0),
            "outputTokens": usage.and_then(|u| u.get("outputTokens")).and_then(|v| v.as_i64()).unwrap_or(0),
            "reasoningOutputTokens": usage.and_then(|u| u.get("reasoningOutputTokens")).and_then(|v| v.as_i64()).unwrap_or(0),
        });
        if let Some(arr) = self.state.get_mut("usageHistory").and_then(|v| v.as_array_mut()) {
            arr.push(entry);
            if arr.len() > 200 {
                let tail = arr.split_off(arr.len() - 200);
                *arr = tail;
            }
        }
        self.save();
    }

    pub fn add_account(&mut self, key: Option<&str>, label: &str) -> Value {
        let key = match key.map(|k| k.trim()).filter(|k| !k.is_empty()) {
            Some(k) => k.to_string(),
            None => util::generate_caller_key(),
        };
        let n = self
            .state
            .get("accounts")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        let acct = json!({
            "id": util::new_uuid(),
            "key": key,
            "label": if label.trim().is_empty() { format!("key-{}", n + 1) } else { label.trim().to_string() },
            "active": false,
            "concurrencyLimit": 0,
            "spendLimit": 0,
            "balance": Value::Null,
            "createdAt": util::now_iso(),
        });
        if let Some(arr) = self.state.get_mut("accounts").and_then(|v| v.as_array_mut()) {
            arr.push(acct.clone());
        }
        self.save();
        acct
    }

    pub fn update_account(&mut self, id: &str, patch: &Value) -> Result<Value, String> {
        let accounts = self
            .state
            .get_mut("accounts")
            .and_then(|v| v.as_array_mut())
            .ok_or_else(|| "Account not found".to_string())?;
        let idx = accounts
            .iter()
            .position(|a| a.get("id").and_then(|v| v.as_str()) == Some(id))
            .ok_or_else(|| "Account not found".to_string())?;
        {
            let a = &mut accounts[idx];
            if let Some(v) = patch.get("key").and_then(|v| v.as_str()) {
                if !v.trim().is_empty() {
                    a["key"] = json!(v.trim());
                }
            }
            if let Some(v) = patch.get("label").and_then(|v| v.as_str()) {
                a["label"] = json!(v.trim());
            }
            if let Some(v) = patch.get("concurrencyLimit").and_then(|v| v.as_f64()) {
                if v >= 0.0 {
                    a["concurrencyLimit"] = json!(v.trunc() as i64);
                }
            }
            if let Some(v) = patch.get("spendLimit").and_then(|v| v.as_f64()) {
                if v >= 0.0 {
                    a["spendLimit"] = json!(v);
                }
            }
            if let Some(v) = patch.get("balance") {
                if v.is_null() || v.as_f64().map(|f| f.is_finite()).unwrap_or(false) {
                    a["balance"] = v.clone();
                }
            }
        }
        if patch.get("active").and_then(|v| v.as_bool()) == Some(true) {
            for item in accounts.iter_mut() {
                let same = item.get("id").and_then(|v| v.as_str()) == Some(id);
                item["active"] = json!(same);
            }
        }
        let out = accounts[idx].clone();
        self.save();
        Ok(out)
    }

    pub fn remove_account(&mut self, id: &str) -> Result<(), String> {
        let accounts = self
            .state
            .get_mut("accounts")
            .and_then(|v| v.as_array_mut())
            .ok_or_else(|| "Account not found".to_string())?;
        if accounts.len() <= 1 {
            return Err("Cannot delete the last caller key".into());
        }
        accounts.retain(|a| a.get("id").and_then(|v| v.as_str()) != Some(id));
        let has_active = accounts
            .iter()
            .any(|a| a.get("active").and_then(|v| v.as_bool()).unwrap_or(false));
        if !has_active {
            if let Some(first) = accounts.first_mut() {
                first["active"] = json!(true);
            }
        }
        self.save();
        Ok(())
    }

    pub fn require_caller_key(&self) -> bool {
        util::get_bool(&self.state, "requireCallerKey", false)
    }

    pub fn is_valid_caller_key(&self, token: &str) -> bool {
        if !self.require_caller_key() {
            return true;
        }
        if token.is_empty() {
            return false;
        }
        let hit = self
            .state
            .get("accounts")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .any(|x| x.get("key").and_then(|v| v.as_str()) == Some(token))
            })
            .unwrap_or(false);
        if hit {
            return true;
        }
        // The ChatGPT/Codex desktop app signs in with its own OAuth JWT
        // (`requires_openai_auth = true`); trust it locally.
        token.starts_with("eyJ") && token.matches('.').count() >= 2 && token.len() > 80
    }

    pub fn active_caller_key(&self) -> String {
        let accounts = self.state.get("accounts").and_then(|v| v.as_array());
        if let Some(a) = accounts {
            let active = a
                .iter()
                .find(|x| x.get("active").and_then(|v| v.as_bool()).unwrap_or(false))
                .or_else(|| a.first());
            if let Some(x) = active {
                return util::get_string(x, "key");
            }
        }
        String::new()
    }

    pub fn public_view(&self) -> Value {
        let s = &self.state;
        let accounts: Vec<Value> = s
            .get("accounts")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|a| {
                        let key = util::get_string(a, "key");
                        json!({
                            "id": util::get_string(a, "id"),
                            "key": key,
                            "maskedKey": util::mask_secret(&key),
                            "label": util::get_string(a, "label"),
                            "active": a.get("active").and_then(|v| v.as_bool()).unwrap_or(false),
                            "concurrencyLimit": a.get("concurrencyLimit").cloned().unwrap_or(json!(0)),
                            "spendLimit": a.get("spendLimit").cloned().unwrap_or(json!(0)),
                            "balance": a.get("balance").cloned().unwrap_or(Value::Null),
                            "createdAt": a.get("createdAt").cloned().unwrap_or(Value::Null),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let history: Vec<Value> = s
            .get("usageHistory")
            .and_then(|v| v.as_array())
            .map(|arr| {
                if arr.len() > 50 {
                    arr[arr.len() - 50..].to_vec()
                } else {
                    arr.clone()
                }
            })
            .unwrap_or_default();

        let tier = util::get_string(s, "defaultServiceTier");
        let tier = config::normalize_service_tier(Some(&tier), None).unwrap_or_default();

        let limits = json!({
            "context": s.get("limits").and_then(|x| x.get("context")).and_then(|v| v.as_i64()).unwrap_or(0),
            "maxOutput": s.get("limits").and_then(|x| x.get("maxOutput")).and_then(|v| v.as_i64()).unwrap_or(0),
        });

        json!({
            "enabled": s.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true),
            "name": util::get_string(s, "name"),
            "id": util::get_string(s, "id"),
            "protocol": util::get_string(s, "protocol"),
            "port": s.get("port").cloned().unwrap_or(json!(config::DEFAULT_LOCAL_PORT)),
            "baseUrl": util::get_string(s, "baseUrl"),
            "icon": util::get_string(s, "icon"),
            "iconPreset": util::get_string(s, "iconPreset"),
            "defaultEffort": util::get_string(s, "defaultEffort"),
            "defaultServiceTier": tier,
            "reasoningSummary": s.get("reasoningSummary").and_then(|v| v.as_bool()).unwrap_or(true),
            "warmThreadPool": s.get("warmThreadPool").and_then(|v| v.as_bool()).unwrap_or(true),
            "requireCallerKey": s.get("requireCallerKey").and_then(|v| v.as_bool()).unwrap_or(false),
            "accounts": accounts,
            "models": s.get("models").cloned().unwrap_or(json!([])),
            "limits": limits,
            "usageHistory": history,
            "recentErrors": s.get("recentErrors").cloned().unwrap_or(json!([])),
            "recentRequests": s.get("recentRequests").cloned().unwrap_or(json!([])),
        })
    }
}

fn write_atomic(path: &Path, value: &Value) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let body = serde_json::to_string_pretty(value)?;
    std::fs::write(&tmp, body)?;
    #[cfg(windows)]
    {
        // rename over an existing file fails on Windows; remove first.
        let _ = std::fs::remove_file(path);
    }
    std::fs::rename(&tmp, path)
}
