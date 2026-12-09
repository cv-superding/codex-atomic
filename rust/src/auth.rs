//! Codex credential discovery, JWT inspection and OAuth refresh.

use crate::config;
use crate::util;
use base64::Engine;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, Default)]
pub struct Cred {
    pub access_token: String,
    pub refresh_token: String,
    pub id_token: String,
    pub account_id: String,
    pub email: String,
    pub plan: String,
    pub expires: i64,
    pub source: String,
    /// True when this process refreshed the token during the current call.
    pub refreshed: bool,
}

impl Cred {
    pub fn is_valid(&self) -> bool {
        !self.access_token.is_empty()
    }
}

pub fn decode_jwt_payload(jwt: &str) -> Option<Value> {
    let parts: Vec<&str> = jwt.split('.').collect();
    if parts.len() < 2 {
        return None;
    }
    let b64 = parts[1].replace('-', "+").replace('_', "/");
    let pad = (4 - (b64.len() % 4)) % 4;
    let padded = format!("{b64}{}", "=".repeat(pad));
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(padded.as_bytes())
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn claim<'a>(payload: &'a Value, ns: &str) -> Option<&'a Value> {
    payload.get(ns).filter(|v| v.is_object())
}

fn pick_str(v: Option<&Value>) -> String {
    v.and_then(|x| x.as_str()).unwrap_or("").to_string()
}

pub struct TokenMeta {
    pub account_id: String,
    pub email: String,
    pub plan: String,
    pub expires: i64,
    pub user_id: String,
}

pub fn extract_token_meta(access_token: &str, id_token: &str, explicit_account_id: &str) -> TokenMeta {
    let access = decode_jwt_payload(access_token).unwrap_or(Value::Null);
    let id = decode_jwt_payload(id_token).unwrap_or(Value::Null);

    let auth_access = claim(&access, "https://api.openai.com/auth");
    let auth_id = claim(&id, "https://api.openai.com/auth");
    let auth = auth_access.or(auth_id);

    let prof_access = claim(&access, "https://api.openai.com/profile");
    let prof_id = claim(&id, "https://api.openai.com/profile");
    let prof = prof_access.or(prof_id);

    let account_id = {
        let explicit = explicit_account_id.trim();
        if !explicit.is_empty() {
            explicit.to_string()
        } else {
            let a = auth
                .and_then(|v| v.get("chatgpt_account_id"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if !a.is_empty() {
                a.to_string()
            } else {
                let b = pick_str(access.get("account_id"));
                if !b.is_empty() {
                    b
                } else {
                    pick_str(id.get("account_id"))
                }
            }
        }
    };

    let email = {
        let a = prof.and_then(|v| v.get("email")).and_then(|v| v.as_str()).unwrap_or("");
        if !a.is_empty() {
            a.to_string()
        } else {
            let b = pick_str(id.get("email"));
            if !b.is_empty() {
                b
            } else {
                pick_str(access.get("email"))
            }
        }
    };

    let plan = {
        let a = auth
            .and_then(|v| v.get("chatgpt_plan_type"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !a.is_empty() {
            a.to_string()
        } else {
            pick_str(auth.and_then(|v| v.get("plan_type")))
        }
    };

    let exp = access.get("exp").and_then(|v| v.as_i64()).unwrap_or(0);
    let expires = if exp > 0 { exp * 1000 } else { 0 };

    let user_id = {
        let a = auth
            .and_then(|v| v.get("chatgpt_user_id"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !a.is_empty() {
            a.to_string()
        } else {
            let b = pick_str(auth.and_then(|v| v.get("user_id")));
            if !b.is_empty() {
                b
            } else {
                let c = pick_str(id.get("sub"));
                if !c.is_empty() {
                    c
                } else {
                    pick_str(access.get("sub"))
                }
            }
        }
    };

    TokenMeta {
        account_id,
        email,
        plan,
        expires,
        user_id,
    }
}

pub fn parse_codex_auth_text(raw: &str, source: &str) -> Result<Cred, String> {
    let parsed: Value =
        serde_json::from_str(raw).map_err(|_| format!("{source} is not valid JSON"))?;
    let tokens = parsed
        .get("tokens")
        .filter(|v| v.is_object())
        .unwrap_or(&parsed);

    let pick = |a: &str, b: &str| -> String {
        let first = tokens.get(a).and_then(|v| v.as_str()).unwrap_or("").trim();
        if !first.is_empty() {
            first.to_string()
        } else {
            tokens.get(b).and_then(|v| v.as_str()).unwrap_or("").trim().to_string()
        }
    };

    let access_token = pick("access_token", "access");
    if access_token.is_empty() {
        return Err(format!("{source} does not contain tokens.access_token"));
    }
    let refresh_token = pick("refresh_token", "refresh");
    let id_token = tokens
        .get("id_token")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let explicit_account = {
        let a = tokens.get("account_id").and_then(|v| v.as_str()).unwrap_or("");
        if !a.trim().is_empty() {
            a.trim().to_string()
        } else {
            parsed
                .get("account_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string()
        }
    };

    let meta = extract_token_meta(&access_token, &id_token, &explicit_account);
    Ok(Cred {
        access_token,
        refresh_token,
        id_token,
        account_id: meta.account_id,
        email: meta.email,
        plan: meta.plan,
        expires: meta.expires,
        source: source.to_string(),
        refreshed: false,
    })
}

pub fn read_magpie_codex_auth(path: &Path) -> Option<Cred> {
    let text = std::fs::read_to_string(path).ok()?;
    let list: Value = serde_json::from_str(&text).ok()?;
    let arr = list.as_array()?;
    let mut found: Vec<Cred> = Vec::new();
    for item in arr {
        if item.get("agent").and_then(|v| v.as_str()) != Some("codex") {
            continue;
        }
        let Some(auth) = item.get("auth") else { continue };
        let label = format!(
            "{}#{}",
            path.display(),
            item.get("id").and_then(|v| v.as_str()).unwrap_or("codex")
        );
        if let Ok(mut cred) = parse_codex_auth_text(&auth.to_string(), &label) {
            if cred.email.is_empty() {
                cred.email = item
                    .get("user")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
            }
            if cred.plan.is_empty() {
                cred.plan = item
                    .get("plan")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
            }
            cred.source = "magpie-codex".into();
            found.push(cred);
        }
    }
    found.sort_by(|a, b| b.expires.cmp(&a.expires));
    found.into_iter().next()
}

/// Local means `~/.codex/auth.json` first, then magpie's logins.json; the
/// credential with the latest expiry wins.
pub fn read_local_codex_auth(path: Option<&PathBuf>) -> Option<Cred> {
    let mut found: Vec<Cred> = Vec::new();
    let path = path.cloned().unwrap_or_else(config::codex_auth_path);
    if let Ok(text) = std::fs::read_to_string(&path) {
        if let Ok(cred) = parse_codex_auth_text(&text, &path.display().to_string()) {
            found.push(cred);
        }
    }
    if let Some(cred) = read_magpie_codex_auth(&config::magpie_logins_path()) {
        found.push(cred);
    }
    found.sort_by(|a, b| b.expires.cmp(&a.expires));
    found.into_iter().next()
}

fn sign_in_error(msg: String) -> String {
    format!("sign_in:expired::{msg}")
}

pub async fn refresh_oauth_token(
    client: &reqwest::Client,
    refresh_token: &str,
) -> Result<Cred, String> {
    if refresh_token.trim().is_empty() {
        return Err(sign_in_error("No refresh token available".into()));
    }
    let body = json!({
        "grant_type": "refresh_token",
        "client_id": config::OAUTH_CLIENT_ID,
        "refresh_token": refresh_token,
    });
    let res = client
        .post(config::OAUTH_TOKEN_URL)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .json(&body)
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .map_err(|e| format!("OpenAI OAuth refresh failed: {e}"))?;

    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    let data: Value = serde_json::from_str(&text).unwrap_or(Value::Null);

    if !status.is_success() {
        let msg = data
            .get("error_description")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .or_else(|| {
                data.get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
            .or_else(|| data.get("error").and_then(|v| v.as_str()).map(|s| s.to_string()))
            .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
        let lower = msg.to_lowercase();
        if status.as_u16() == 400
            || status.as_u16() == 401
            || lower.contains("invalid_grant")
            || lower.contains("revoked")
            || lower.contains("expired")
        {
            return Err(sign_in_error(format!("OpenAI OAuth refresh failed: {msg}")));
        }
        return Err(format!("OpenAI OAuth refresh failed: {msg}"));
    }

    let access_token = util::get_string(&data, "access_token").trim().to_string();
    if access_token.is_empty() {
        return Err("OpenAI OAuth refresh returned no access_token".into());
    }
    let next_refresh = {
        let v = util::get_string(&data, "refresh_token");
        if v.trim().is_empty() {
            refresh_token.to_string()
        } else {
            v.trim().to_string()
        }
    };
    let id_token = util::get_string(&data, "id_token").trim().to_string();
    let meta = extract_token_meta(&access_token, &id_token, "");
    let expires = if meta.expires > 0 {
        meta.expires
    } else {
        let ttl = data.get("expires_in").and_then(|v| v.as_i64()).unwrap_or(3600);
        (util::now_ms() as i64) + ttl * 1000
    };

    Ok(Cred {
        access_token,
        refresh_token: next_refresh,
        id_token,
        account_id: meta.account_id,
        email: meta.email,
        plan: meta.plan,
        expires,
        source: "oauth-refresh".into(),
        refreshed: true,
    })
}

/// Resolve a live upstream credential from a stored manual record, else from
/// the local Codex login. Mirrors `resolveUpstreamCredential` in the JS build.
pub async fn resolve_upstream_credential(
    client: &reqwest::Client,
    stored: Option<&Value>,
    allow_local_fallback: bool,
) -> Result<Option<Cred>, String> {
    let now = util::now_ms() as i64;

    if let Some(stored) = stored {
        // v1's state file spells the fields accessToken / refreshToken at the
        // top level; older/other writers nest them under `metadata`.
        let pick = |keys: &[&str]| -> String {
            for k in keys {
                if let Some(v) = stored.get(*k).and_then(|v| v.as_str()) {
                    if !v.trim().is_empty() {
                        return v.trim().to_string();
                    }
                }
            }
            String::new()
        };
        let access = {
            let a = pick(&["access", "accessToken", "key"]);
            a
        };
        if !access.is_empty() {
            let md = stored.get("metadata").cloned().unwrap_or(Value::Null);
            let mut access_token = access;
            let mut refresh_token = {
                let a = pick(&["refresh", "refreshToken"]);
                if a.is_empty() {
                    util::get_string(&md, "refreshToken").trim().to_string()
                } else {
                    a
                }
            };
            let mut id_token = {
                let a = pick(&["idToken"]);
                if a.is_empty() {
                    util::get_string(&md, "idToken").trim().to_string()
                } else {
                    a
                }
            };
            let mut account_id = {
                let a = pick(&["accountId"]);
                if a.is_empty() {
                    util::get_string(&md, "accountId").trim().to_string()
                } else {
                    a
                }
            };
            let mut expires = stored.get("expires").and_then(|v| v.as_i64()).unwrap_or(0);
            let source = {
                let a = util::get_string(stored, "source").trim().to_string();
                if a.is_empty() {
                    util::get_string(&md, "source")
                } else {
                    a
                }
            };

            if source == "codex-cli" || source == "magpie-codex" {
                let path = util::non_empty(md.get("authPath").and_then(|v| v.as_str()))
                    .map(PathBuf::from)
                    .unwrap_or_else(config::codex_auth_path);
                if let Some(local) = read_local_codex_auth(Some(&path)) {
                    if expires == 0 || (local.expires > 0 && local.expires > expires) {
                        access_token = local.access_token;
                        if !local.refresh_token.is_empty() {
                            refresh_token = local.refresh_token;
                        }
                        if !local.id_token.is_empty() {
                            id_token = local.id_token;
                        }
                        if !local.account_id.is_empty() {
                            account_id = local.account_id;
                        }
                        if local.expires > 0 {
                            expires = local.expires;
                        }
                    }
                }
            }

            let meta = extract_token_meta(&access_token, &id_token, &account_id);
            if account_id.is_empty() {
                account_id = meta.account_id.clone();
            }
            if expires == 0 {
                expires = meta.expires;
            }

            if expires > 0 && expires - now < 120_000 && !refresh_token.is_empty() {
                let refreshed = refresh_oauth_token(client, &refresh_token).await?;
                return Ok(Some(Cred {
                    email: if refreshed.email.is_empty() { meta.email } else { refreshed.email },
                    plan: if refreshed.plan.is_empty() { meta.plan } else { refreshed.plan },
                    account_id: if refreshed.account_id.is_empty() {
                        account_id
                    } else {
                        refreshed.account_id
                    },
                    id_token: if refreshed.id_token.is_empty() {
                        id_token
                    } else {
                        refreshed.id_token
                    },
                    ..refreshed
                }));
            }

            return Ok(Some(Cred {
                access_token,
                refresh_token,
                id_token,
                account_id,
                email: if meta.email.is_empty() {
                    let a = util::get_string(stored, "email").trim().to_string();
                    if a.is_empty() {
                        util::get_string(&md, "email")
                    } else {
                        a
                    }
                } else {
                    meta.email
                },
                plan: if meta.plan.is_empty() {
                    let a = util::get_string(stored, "plan").trim().to_string();
                    if a.is_empty() {
                        util::get_string(&md, "plan")
                    } else {
                        a
                    }
                } else {
                    meta.plan
                },
                expires,
                source: if source.is_empty() { "manual".into() } else { source },
                refreshed: false,
            }));
        }
    }

    if allow_local_fallback {
        if let Some(local) = read_local_codex_auth(None) {
            return Ok(Some(Cred {
                refreshed: false,
                ..local
            }));
        }
    }
    Ok(None)
}


fn str_at(v: &Value, keys: &[&str]) -> String {
    for k in keys {
        if let Some(s) = v.get(*k).and_then(|x| x.as_str()) {
            let t = s.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
    }
    String::new()
}

fn cred_from_access(access: &str, refresh: &str, account_id: &str) -> Cred {
    let meta = extract_token_meta(access, "", account_id);
    Cred {
        access_token: access.trim().to_string(),
        refresh_token: refresh.trim().to_string(),
        id_token: String::new(),
        account_id: meta.account_id,
        email: meta.email,
        plan: meta.plan,
        expires: meta.expires,
        source: "manual".into(),
        refreshed: false,
    }
}

/// Pull a credential out of any common JSON shape: a whole `auth.json`
/// (`tokens.access_token`), a flat record (`accessToken` / `access_token`),
/// a magpie logins entry, or our own state file.
pub fn cred_from_value(v: &Value) -> Option<Cred> {
    let containers: Vec<&Value> = [
        Some(v),
        v.get("tokens"),
        v.get("credentials"),
        v.get("auth"),
        v.get("metadata"),
        v.get("data"),
    ]
    .into_iter()
    .flatten()
    .filter(|c| c.is_object())
    .collect();
    if containers.is_empty() {
        return None;
    }

    let mut access = String::new();
    let mut refresh = String::new();
    let mut id_token = String::new();
    let mut account_id = String::new();
    let mut email = String::new();
    let mut plan = String::new();
    let mut source = String::new();
    let mut api_key = String::new();

    for c in &containers {
        if access.is_empty() {
            access = str_at(c, &["access_token", "accessToken", "access", "key"]);
        }
        if refresh.is_empty() {
            refresh = str_at(c, &["refresh_token", "refreshToken", "refresh"]);
        }
        if id_token.is_empty() {
            id_token = str_at(c, &["id_token", "idToken"]);
        }
        if account_id.is_empty() {
            account_id = str_at(c, &["account_id", "accountId", "chatgpt_account_id", "chatgptAccountId"]);
        }
        if email.is_empty() {
            email = str_at(c, &["email", "user_email"]);
        }
        if plan.is_empty() {
            plan = str_at(c, &["plan", "plan_type", "planType"]);
        }
        if source.is_empty() {
            source = str_at(c, &["source", "provider"]);
        }
        if api_key.is_empty() {
            api_key = str_at(c, &["OPENAI_API_KEY", "apiKey", "api_key"]);
        }
    }

    if access.is_empty() && !api_key.is_empty() && api_key != "null" {
        access = api_key;
    }
    if access.is_empty() {
        return None;
    }

    let mut cred = cred_from_access(&access, &refresh, &account_id);
    cred.id_token = id_token;
    if !email.is_empty() {
        cred.email = email;
    }
    if !plan.is_empty() {
        cred.plan = plan;
    }
    if let Some(exp) = v.get("expires").and_then(|x| x.as_i64()) {
        if exp > 0 {
            cred.expires = exp;
        }
    }
    if !source.is_empty() {
        cred.source = source;
    }
    Some(cred)
}

/// Accept whatever the user pastes: a bare JWT, a `Bearer ...` line, or a JSON
/// document with surrounding prose (people copy a whole auth.json by hand).
pub fn parse_credential_text(text: &str) -> Result<Cred, String> {
    let raw = text.trim().trim_start_matches('\u{feff}').trim();
    if raw.is_empty() {
        return Err("没收到任何内容".into());
    }
    let cleaned = raw.trim_matches(|c| c == '"' || c == '\'' || c == '\r' || c == '\n').trim();

    if let (Some(start), Some(end)) = (cleaned.find('{'), cleaned.rfind('}')) {
        if end > start {
            let slice = &cleaned[start..=end];
            if let Ok(v) = serde_json::from_str::<Value>(slice) {
                if let Some(cred) = cred_from_value(&v) {
                    return Ok(cred);
                }
                return Err("JSON 里没找到 access_token / accessToken 字段".into());
            }
            return Err("看着像 JSON，但解析失败（可能少复制了大括号或引号）".into());
        }
    }

    let body = cleaned.strip_prefix("Bearer ").or_else(|| cleaned.strip_prefix("bearer ")).unwrap_or(cleaned).trim();
    if let Some(tok) = body
        .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .find(|s| s.starts_with("eyJ") && s.len() > 40)
    {
        return Ok(cred_from_access(tok, "", ""));
    }
    if !body.contains(char::is_whitespace) && body.len() > 20 {
        return Ok(cred_from_access(body, "", ""));
    }
    Err("认不出这段内容：请贴 eyJ 开头的 token，或完整的 auth.json 文本".into())
}

/// Flatten `tokens.*`-style nesting so the older field readers keep working.
pub fn normalize_stored(v: &Value) -> Value {
    match cred_from_value(v) {
        None => v.clone(),
        Some(cred) => {
            let source = if cred.source.is_empty() { "manual".to_string() } else { cred.source.clone() };
            json!({
                "accessToken": cred.access_token,
                "refreshToken": cred.refresh_token,
                "idToken": cred.id_token,
                "accountId": cred.account_id,
                "email": cred.email,
                "plan": cred.plan,
                "expires": cred.expires,
                "source": source,
                "metadata": v.get("metadata").cloned().unwrap_or(Value::Null),
            })
        }
    }
}