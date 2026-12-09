//! Small helpers shared by every module.

use rand::RngCore;
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

pub fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn now_unix() -> i64 {
    (now_ms() / 1000) as i64
}

pub fn random_hex(n: usize) -> String {
    let mut buf = vec![0u8; n];
    rand::thread_rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

pub fn new_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn sha256_hex(s: &str) -> String {
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    hex::encode(h.finalize())
}

pub fn short_hash(s: &str, len: usize) -> String {
    sha256_hex(s).chars().take(len).collect()
}

/// `cae_<40 hex>` — the caller key format the UI shows.
pub fn generate_caller_key() -> String {
    format!("cae_{}", random_hex(20))
}

pub fn mask_secret(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() <= 10 {
        return if chars.is_empty() {
            String::new()
        } else {
            format!("{}...", chars.iter().take(3).collect::<String>())
        };
    }
    let head: String = chars.iter().take(4).collect();
    let tail: String = chars.iter().skip(chars.len() - 4).collect();
    format!("{head}...{tail}")
}

/// `Some(v)` when the string is non-empty after trimming.
pub fn non_empty(s: Option<&str>) -> Option<String> {
    s.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

pub fn get_str<'a>(v: &'a serde_json::Value, key: &str) -> &'a str {
    v.get(key).and_then(|x| x.as_str()).unwrap_or("")
}

pub fn get_string(v: &serde_json::Value, key: &str) -> String {
    get_str(v, key).to_string()
}

/// Same as `get_str` for an already-borrowed object map.
pub fn get_str_map<'a>(m: &'a serde_json::Map<String, serde_json::Value>, key: &str) -> &'a str {
    m.get(key).and_then(|x| x.as_str()).unwrap_or("")
}

pub fn get_string_map(m: &serde_json::Map<String, serde_json::Value>, key: &str) -> String {
    get_str_map(m, key).to_string()
}

pub fn get_i64(v: &serde_json::Value, key: &str) -> i64 {
    v.get(key).and_then(|x| x.as_i64()).unwrap_or(0)
}

/// Protobuf JSON encodes int64 as a quoted string, so accept both forms.
pub fn num_i64(v: Option<&serde_json::Value>) -> i64 {
    match v {
        Some(serde_json::Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(serde_json::Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        Some(serde_json::Value::Bool(b)) => *b as i64,
        _ => 0,
    }
}

pub fn num_i64_field(v: &serde_json::Value, key: &str) -> i64 {
    num_i64(v.get(key))
}

pub fn get_bool(v: &serde_json::Value, key: &str, fallback: bool) -> bool {
    v.get(key).and_then(|x| x.as_bool()).unwrap_or(fallback)
}

/// Read a field that may be a JSON string or a number.
pub fn as_string_loose(v: Option<&serde_json::Value>) -> String {
    match v {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        Some(serde_json::Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

pub fn json_len(v: &serde_json::Value) -> usize {
    serde_json::to_string(v).map(|s| s.len()).unwrap_or(0)
}
