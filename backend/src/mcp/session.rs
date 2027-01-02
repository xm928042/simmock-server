//! Bounded MCP session store with 30-minute idle TTL and `tokio::sync::watch` cancellation.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tokio::sync::watch;
use uuid::Uuid;

/// Maximum idle lifetime before an MCP session is evicted (30 minutes).
pub const MCP_SESSION_IDLE_TTL: Duration = Duration::from_secs(30 * 60);

/// Maximum concurrent sessions tracked in memory to prevent unbounded memory growth.
pub const MCP_MAX_SESSIONS: usize = 10_000;

/// Metadata retained for one active MCP Streamable HTTP session.
#[derive(Debug, Clone)]
pub struct McpSessionInfo {
    pub session_id: String,
    pub actor_id: Option<Uuid>,
    pub protocol_version: String,
    pub client_name: Option<String>,
    pub client_version: Option<String>,
    pub profile_header: Option<String>,
}

#[derive(Debug)]
struct SessionEntry {
    info: McpSessionInfo,
    last_seen: Instant,
    cancel_tx: watch::Sender<bool>,
}

/// Thread-safe in-memory session registry for Streamable HTTP `/mcp`.
#[derive(Debug, Default)]
pub struct McpSessionStore {
    sessions: Mutex<HashMap<String, SessionEntry>>,
}

impl McpSessionStore {
    /// Creates an empty session store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a new session, evicting expired entries and rejecting floods beyond [`MCP_MAX_SESSIONS`].
    #[must_use]
    pub fn create_session(
        &self,
        actor_id: Option<Uuid>,
        protocol_version: String,
        client_name: Option<String>,
        client_version: Option<String>,
        profile_header: Option<String>,
    ) -> Option<McpSessionInfo> {
        let now = Instant::now();
        let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        Self::evict_expired_locked(&mut map, now);
        if map.len() >= MCP_MAX_SESSIONS {
            return None;
        }
        let session_id = Uuid::new_v4().to_string();
        let (cancel_tx, _rx) = watch::channel(false);
        let info = McpSessionInfo {
            session_id: session_id.clone(),
            actor_id,
            protocol_version,
            client_name,
            client_version,
            profile_header,
        };
        map.insert(
            session_id,
            SessionEntry {
                info: info.clone(),
                last_seen: now,
                cancel_tx,
            },
        );
        Some(info)
    }

    /// Looks up a live session (verifying actor ownership when provided) and refreshes `last_seen`.
    #[must_use]
    pub fn touch(
        &self,
        session_id: &str,
        expected_actor_id: Option<Uuid>,
    ) -> Option<(McpSessionInfo, watch::Receiver<bool>)> {
        let now = Instant::now();
        let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        Self::evict_expired_locked(&mut map, now);
        let entry = map.get_mut(session_id)?;
        if entry.info.actor_id.is_some()
            && expected_actor_id.is_some()
            && entry.info.actor_id != expected_actor_id
        {
            return None;
        }
        entry.last_seen = now;
        Some((entry.info.clone(), entry.cancel_tx.subscribe()))
    }

    /// Closes a session belonging to `expected_actor_id` and broadcasts cancellation to waiters.
    pub fn remove(&self, session_id: &str, expected_actor_id: Option<Uuid>) -> bool {
        let now = Instant::now();
        let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        Self::evict_expired_locked(&mut map, now);
        let Some(existing) = map.get(session_id) else {
            return false;
        };
        if existing.info.actor_id.is_some()
            && expected_actor_id.is_some()
            && existing.info.actor_id != expected_actor_id
        {
            return false;
        }
        if let Some(removed) = map.remove(session_id) {
            let _ = removed.cancel_tx.send(true);
            return true;
        }
        false
    }

    /// Returns the number of currently tracked sessions (after evicting expired entries).
    #[must_use]
    pub fn active_count(&self) -> usize {
        let now = Instant::now();
        let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        Self::evict_expired_locked(&mut map, now);
        map.len()
    }

    fn evict_expired_locked(map: &mut HashMap<String, SessionEntry>, now: Instant) {
        let mut expired = Vec::new();
        for (id, entry) in map.iter() {
            if now.saturating_duration_since(entry.last_seen) >= MCP_SESSION_IDLE_TTL {
                expired.push(id.clone());
            }
        }
        for id in expired {
            if let Some(removed) = map.remove(&id) {
                let _ = removed.cancel_tx.send(true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_lifecycle_actor_binding_and_cancel() {
        let store = McpSessionStore::new();
        let user_a = Uuid::new_v4();
        let user_b = Uuid::new_v4();
        let info = store
            .create_session(
                Some(user_a),
                "2025-03-26".to_owned(),
                Some("claude-code".to_owned()),
                None,
                None,
            )
            .expect("create session");
        assert_eq!(store.active_count(), 1);
        assert!(store.touch(&info.session_id, Some(user_b)).is_none());

        let (_, mut rx) = store
            .touch(&info.session_id, Some(user_a))
            .expect("owner touch");
        assert!(!*rx.borrow());

        assert!(!store.remove(&info.session_id, Some(user_b)));
        assert!(store.remove(&info.session_id, Some(user_a)));
        assert!(*rx.borrow_and_update());
        assert_eq!(store.active_count(), 0);
    }
}
