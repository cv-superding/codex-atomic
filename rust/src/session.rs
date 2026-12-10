//! Prewarmed standby threads, `previous_response_id` chains, paused tool turns
//! and conversation-prefix reuse. This is what keeps first-token latency low
//! and multi-turn tool loops continuous.

use crate::auth::Cred;
use crate::rpc::{self, RpcResult};
use crate::translate::ToolMeta;
use crate::util;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

#[derive(Clone, Debug)]
pub struct Standby {
    pub key: String,
    pub thread_id: String,
    pub applied_service_tier: Option<Option<String>>,
    pub created_at: u128,
}

#[derive(Clone, Debug)]
pub struct Chain {
    pub thread_id: String,
    pub model: String,
    pub updated_at: u128,
}

#[derive(Clone, Debug)]
pub struct CallEntry {
    pub call_id: String,
    pub request_id: String,
    pub name: String,
    pub answered: bool,
}

#[derive(Clone, Debug)]
pub struct PendingTurn {
    pub thread_id: String,
    pub turn_id: String,
    pub model: String,
    pub applied_service_tier: Option<Option<String>>,
    pub cred_account_id: String,
    pub calls: HashMap<String, CallEntry>,
    pub answered_request_ids: HashSet<String>,
    pub tool_meta: HashMap<String, ToolMeta>,
    pub in_flight: bool,
    pub updated_at: u128,
}

#[derive(Clone, Debug)]
pub struct ConvEntry {
    pub thread_id: String,
    pub account_id: String,
    pub model: String,
    pub applied_service_tier: Option<Option<String>>,
    pub updated_at: u128,
    pub in_flight: bool,
}

pub struct SessionManager {
    pub max_standby: usize,
    pub standby_ttl_ms: u128,
    pub max_chains: usize,
    pub pending_ttl_ms: u128,
    pub conv_ttl_ms: u128,
    pub max_conv_threads: usize,

    pub standby: Vec<Standby>,
    pub chains: HashMap<String, Chain>,
    pub replenishing: HashSet<String>,
    pub pending_turns: HashMap<String, PendingTurn>,
    pub pending_by_call: HashMap<String, String>,
    pub conv_threads: HashMap<String, ConvEntry>,
}

impl Default for SessionManager {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionManager {
    pub fn new() -> Self {
        SessionManager {
            max_standby: 2,
            standby_ttl_ms: 4 * 60 * 1000,
            max_chains: 200,
            pending_ttl_ms: 10 * 60 * 1000,
            conv_ttl_ms: 15 * 60 * 1000,
            max_conv_threads: 100,
            standby: vec![],
            chains: HashMap::new(),
            replenishing: HashSet::new(),
            pending_turns: HashMap::new(),
            pending_by_call: HashMap::new(),
            conv_threads: HashMap::new(),
        }
    }

    fn key(account_id: &str, model: &str, dev: &str, tier: &str) -> String {
        util::short_hash(
            &format!("{account_id}\0{model}\0{tier}\0{dev}"),
            16,
        )
    }

    pub fn prune(&mut self) {
        let now = util::now_ms();
        self.standby
            .retain(|x| now.saturating_sub(x.created_at) < self.standby_ttl_ms);

        if self.chains.len() > self.max_chains {
            let mut items: Vec<(String, u128)> = self
                .chains
                .iter()
                .map(|(k, v)| (k.clone(), v.updated_at))
                .collect();
            items.sort_by_key(|(_, t)| *t);
            let drop_n = self.chains.len() - self.max_chains;
            for (k, _) in items.into_iter().take(drop_n) {
                self.chains.remove(&k);
            }
        }

        let expired: Vec<String> = self
            .pending_turns
            .iter()
            .filter(|(_, p)| !p.in_flight && now.saturating_sub(p.updated_at) > self.pending_ttl_ms)
            .map(|(k, _)| k.clone())
            .collect();
        for tid in expired {
            self.clear_pending_turn(&tid);
        }

        let expired: Vec<String> = self
            .conv_threads
            .iter()
            .filter(|(_, e)| !e.in_flight && now.saturating_sub(e.updated_at) > self.conv_ttl_ms)
            .map(|(k, _)| k.clone())
            .collect();
        for k in expired {
            self.conv_threads.remove(&k);
        }

        if self.conv_threads.len() > self.max_conv_threads {
            let mut idle: Vec<(String, u128)> = self
                .conv_threads
                .iter()
                .filter(|(_, v)| !v.in_flight)
                .map(|(k, v)| (k.clone(), v.updated_at))
                .collect();
            idle.sort_by_key(|(_, t)| *t);
            let drop_n = self.conv_threads.len().saturating_sub(self.max_conv_threads);
            for (k, _) in idle.into_iter().take(drop_n) {
                self.conv_threads.remove(&k);
            }
        }
    }

    pub fn get_chain(&self, response_id: &str) -> Option<Chain> {
        if response_id.is_empty() {
            return None;
        }
        self.chains.get(response_id).cloned()
    }

    pub fn save_chain(&mut self, response_id: &str, thread_id: &str, model: &str) {
        if response_id.is_empty() || thread_id.is_empty() {
            return;
        }
        self.chains.insert(
            response_id.to_string(),
            Chain {
                thread_id: thread_id.to_string(),
                model: model.to_string(),
                updated_at: util::now_ms(),
            },
        );
        self.prune();
    }

    pub fn register_pending(
        &mut self,
        cred_account_id: &str,
        thread_id: &str,
        turn_id: &str,
        model: &str,
        applied: Option<Option<String>>,
        calls: &[(String, String, String)], // (call_id, request_id, name)
        answered_request_ids: &HashSet<String>,
        tool_meta: Option<HashMap<String, ToolMeta>>,
    ) {
        if thread_id.is_empty() || calls.is_empty() {
            return;
        }
        let mut pending = self
            .pending_turns
            .remove(thread_id)
            .unwrap_or(PendingTurn {
                thread_id: thread_id.to_string(),
                turn_id: String::new(),
                model: String::new(),
                applied_service_tier: None,
                cred_account_id: cred_account_id.to_string(),
                calls: HashMap::new(),
                answered_request_ids: HashSet::new(),
                tool_meta: HashMap::new(),
                in_flight: false,
                updated_at: util::now_ms(),
            });
        if !turn_id.is_empty() {
            pending.turn_id = turn_id.to_string();
        }
        if !model.is_empty() {
            pending.model = model.to_string();
        }
        if applied.is_some() {
            pending.applied_service_tier = applied;
        }
        if let Some(meta) = tool_meta {
            if !meta.is_empty() {
                pending.tool_meta = meta;
            }
        }
        pending.in_flight = false;
        pending.updated_at = util::now_ms();
        pending.answered_request_ids.extend(answered_request_ids.iter().cloned());
        for (call_id, request_id, name) in calls {
            pending.calls.insert(
                call_id.clone(),
                CallEntry {
                    call_id: call_id.clone(),
                    request_id: request_id.clone(),
                    name: name.clone(),
                    answered: false,
                },
            );
            self.pending_by_call
                .insert(call_id.clone(), thread_id.to_string());
        }
        self.pending_turns.insert(thread_id.to_string(), pending);
        self.prune();
    }

    /// Which paused turn do these client tool results belong to?
    pub fn match_pending(&self, cred_account_id: &str, call_ids: &[String]) -> Option<String> {
        for cid in call_ids.iter().rev() {
            let Some(tid) = self.pending_by_call.get(cid) else { continue };
            let Some(pending) = self.pending_turns.get(tid) else { continue };
            if pending.in_flight {
                continue;
            }
            if !pending.cred_account_id.is_empty()
                && !cred_account_id.is_empty()
                && pending.cred_account_id != cred_account_id
            {
                continue;
            }
            if let Some(entry) = pending.calls.get(cid) {
                if !entry.answered {
                    return Some(tid.clone());
                }
            }
        }
        None
    }

    pub fn clear_pending_turn(&mut self, thread_id: &str) {
        if let Some(pending) = self.pending_turns.remove(thread_id) {
            for cid in pending.calls.keys() {
                if self.pending_by_call.get(cid).map(|s| s.as_str()) == Some(thread_id) {
                    self.pending_by_call.remove(cid);
                }
            }
        }
    }

    pub fn checkout_conversation_thread(
        &mut self,
        account_id: &str,
        prefix_hash: &str,
    ) -> Option<ConvEntry> {
        self.prune();
        if prefix_hash.is_empty() {
            return None;
        }
        let entry = self.conv_threads.get(prefix_hash)?.clone();
        if entry.in_flight {
            return None;
        }
        if !entry.account_id.is_empty()
            && !account_id.is_empty()
            && entry.account_id != account_id
        {
            return None;
        }
        if let Some(e) = self.conv_threads.get_mut(prefix_hash) {
            e.in_flight = true;
            e.updated_at = util::now_ms();
        }
        Some(entry)
    }

    pub fn save_conversation_thread(
        &mut self,
        prefix_hash: &str,
        thread_id: &str,
        account_id: &str,
        model: &str,
        applied: Option<Option<String>>,
    ) {
        if prefix_hash.is_empty() || thread_id.is_empty() {
            return;
        }
        self.conv_threads.insert(
            prefix_hash.to_string(),
            ConvEntry {
                thread_id: thread_id.to_string(),
                account_id: account_id.to_string(),
                model: model.to_string(),
                applied_service_tier: applied,
                updated_at: util::now_ms(),
                in_flight: false,
            },
        );
        self.prune();
    }

    pub fn release_conversation_thread(&mut self, prefix_hash: &str, drop: bool) {
        if prefix_hash.is_empty() {
            return;
        }
        if drop {
            self.conv_threads.remove(prefix_hash);
        } else if let Some(entry) = self.conv_threads.get_mut(prefix_hash) {
            entry.in_flight = false;
            entry.updated_at = util::now_ms();
        }
    }
}

pub type SharedSessions = Arc<Mutex<SessionManager>>;

pub struct Acquired {
    pub thread_id: String,
    pub reused: bool,
    pub chained: bool,
    pub applied_service_tier: Option<Option<String>>,
}

pub struct AcquireArgs {
    pub model: String,
    pub service_tier: Option<String>,
    pub developer_instructions: Option<String>,
    pub base_instructions: Option<String>,
    pub dynamic_tools: Vec<Value>,
    pub warm_pool: bool,
    pub previous_response_id: String,
}

/// Pick a thread: chain → standby → fresh prewarm. Keeps one warm standby
/// thread per (account, model, tier, instructions) key in the background.
pub async fn acquire_thread(
    sessions: &SharedSessions,
    client: &reqwest::Client,
    cred: &Cred,
    args: AcquireArgs,
) -> RpcResult<Acquired> {
    let tier = args.service_tier.clone();
    let has_tools = !args.dynamic_tools.is_empty();

    if !args.previous_response_id.is_empty() {
        let existing = {
            let mgr = sessions.lock().await;
            mgr.get_chain(&args.previous_response_id)
        };
        if let Some(chain) = existing {
            let _ = rpc::resume_thread(client, cred, &chain.thread_id).await;
            return Ok(Acquired {
                thread_id: chain.thread_id,
                reused: true,
                chained: true,
                applied_service_tier: Some(tier),
            });
        }
    }

    let can_standby = args.warm_pool && args.base_instructions.is_none() && !has_tools;
    let key = SessionManager::key(
        &cred.account_id,
        &args.model,
        args.developer_instructions.as_deref().unwrap_or(""),
        tier.as_deref().unwrap_or(""),
    );

    if can_standby {
        let picked = {
            let mut mgr = sessions.lock().await;
            mgr.prune();
            let pos = mgr.standby.iter().position(|x| x.key == key);
            pos.map(|i| mgr.standby.remove(i))
        };
        if let Some(p) = picked {
            spawn_replenish(
                sessions.clone(),
                client.clone(),
                cred.clone(),
                key,
                args.model.clone(),
                tier.clone(),
                args.developer_instructions.clone(),
            );
            return Ok(Acquired {
                thread_id: p.thread_id,
                reused: true,
                chained: false,
                applied_service_tier: p.applied_service_tier.or(Some(tier)),
            });
        }
    }

    let pre = rpc::prewarm(
        client,
        cred,
        rpc::PrewarmOptions {
            model: args.model.clone(),
            service_tier: tier.clone(),
            developer_instructions: args.developer_instructions.clone(),
            base_instructions: args.base_instructions.clone(),
            dynamic_tools: args.dynamic_tools.clone(),
            context_window: {
                let (ctx, _) = crate::server::current_limits();
                if ctx > 0 { Some(ctx) } else { None }
            },
            ..Default::default()
        },
    )
    .await?;

    if can_standby {
        spawn_replenish(
            sessions.clone(),
            client.clone(),
            cred.clone(),
            key,
            args.model.clone(),
            tier.clone(),
            args.developer_instructions.clone(),
        );
    }

    Ok(Acquired {
        thread_id: pre.thread_id,
        reused: false,
        chained: false,
        applied_service_tier: pre.applied_service_tier,
    })
}

fn spawn_replenish(
    sessions: SharedSessions,
    client: reqwest::Client,
    cred: Cred,
    key: String,
    model: String,
    tier: Option<String>,
    developer_instructions: Option<String>,
) {
    tokio::spawn(async move {
        {
            let mut mgr = sessions.lock().await;
            if mgr.replenishing.contains(&key)
                || mgr.standby.iter().any(|x| x.key == key)
                || mgr.standby.len() >= mgr.max_standby
            {
                return;
            }
            mgr.replenishing.insert(key.clone());
        }
        let result = rpc::prewarm(
            &client,
            &cred,
            rpc::PrewarmOptions {
                model,
                service_tier: tier,
                developer_instructions,
                context_window: {
                    let (ctx, _) = crate::server::current_limits();
                    if ctx > 0 { Some(ctx) } else { None }
                },
                ..Default::default()
            },
        )
        .await;
        let mut mgr = sessions.lock().await;
        if let Ok(res) = result {
            mgr.prune();
            if mgr.standby.len() < mgr.max_standby {
                mgr.standby.push(Standby {
                    key: key.clone(),
                    thread_id: res.thread_id,
                    applied_service_tier: res.applied_service_tier,
                    created_at: util::now_ms(),
                });
            }
        }
        mgr.replenishing.remove(&key);
    });
    let _ = Duration::from_millis(0);
}
