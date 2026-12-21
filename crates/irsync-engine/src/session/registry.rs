//! The sessions a daemon hosts: one connection per session id, and what
//! the daemon shares with every session it serves.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use iroh::endpoint::Connection;

use super::control;
#[cfg(feature = "test-hooks")]
use super::{EventLog, FaultInjector, SideHooks};

/// Close code for a connection whose session was taken over by a newer
/// connection resuming it.
pub const CLOSE_SUPERSEDED: u32 = 3;
/// How long a resuming connection waits for the session's previous host to stop.
const TAKEOVER_TIMEOUT: Duration = Duration::from_secs(30);

struct Hosted {
    conn: Connection,
    lock: Arc<tokio::sync::Mutex<()>>,
}

/// The sessions a daemon is hosting. A session id runs on at most one
/// connection: a resuming connection closes the previous one and waits until
/// its role has stopped (and persisted) before loading the session.
#[derive(Default)]
pub struct SessionRegistry {
    map: std::sync::Mutex<HashMap<[u8; 16], Hosted>>,
    /// Every id hosted so far, in order (test hook).
    #[cfg(feature = "test-hooks")]
    pub hosted: Arc<std::sync::Mutex<Vec<[u8; 16]>>>,
}

/// Holding this means the session runs on this connection only.
pub struct SessionClaim {
    registry: Arc<SessionRegistry>,
    id: [u8; 16],
    conn_id: usize,
    _guard: tokio::sync::OwnedMutexGuard<()>,
}

impl Drop for SessionClaim {
    fn drop(&mut self) {
        let mut map = self.registry.map.lock().unwrap_or_else(|e| e.into_inner());
        if map
            .get(&self.id)
            .is_some_and(|h| h.conn.stable_id() == self.conn_id)
        {
            map.remove(&self.id);
        }
    }
}

impl SessionRegistry {
    /// The ids of the sessions a connection hosts right now.
    pub fn live(&self) -> std::collections::HashSet<[u8; 16]> {
        let map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        map.keys().copied().collect()
    }

    /// Makes `conn` the host of session `id`, closing any earlier host and
    /// waiting (bounded) until it has let go.
    pub async fn claim(
        self: &Arc<Self>,
        id: [u8; 16],
        conn: &Connection,
    ) -> anyhow::Result<SessionClaim> {
        self.claim_within(id, conn, TAKEOVER_TIMEOUT).await
    }

    /// [`Self::claim`], waiting at most `wait` for the earlier host.
    async fn claim_within(
        self: &Arc<Self>,
        id: [u8; 16],
        conn: &Connection,
        wait: Duration,
    ) -> anyhow::Result<SessionClaim> {
        let (previous, lock) = {
            let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
            let lock = map.get(&id).map(|h| h.lock.clone()).unwrap_or_default();
            let previous = map.insert(
                id,
                Hosted {
                    conn: conn.clone(),
                    lock: lock.clone(),
                },
            );
            (previous, lock)
        };
        if let Some(old) = &previous {
            tracing::info!(session = %control::hex(&id), "taking over the session from an older connection");
            old.conn.close(CLOSE_SUPERSEDED.into(), b"superseded");
        }
        let Ok(guard) = tokio::time::timeout(wait, lock.lock_owned()).await else {
            // The older connection still holds the session: it stays its
            // host, and leaves the map when it lets go (see the claim's
            // `Drop`). Left naming this connection, the entry would outlive
            // it, and the session would count as hosted for good (#821).
            // Unless a newer claim has taken this one's place meanwhile.
            let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
            if map
                .get(&id)
                .is_some_and(|h| h.conn.stable_id() == conn.stable_id())
            {
                match previous {
                    Some(old) => map.insert(id, old),
                    None => map.remove(&id),
                };
            }
            anyhow::bail!("the session's previous connection did not stop");
        };
        #[cfg(feature = "test-hooks")]
        self.hosted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(id);
        Ok(SessionClaim {
            registry: self.clone(),
            id,
            conn_id: conn.stable_id(),
            _guard: guard,
        })
    }
}

/// What the daemon shares with every session it serves.
#[derive(Clone, Default)]
pub struct DaemonSessions {
    pub registry: Arc<SessionRegistry>,
    /// How long an authenticated session may go without activity (default
    /// [`engine::DAEMON_IDLE_TIMEOUT`]; zero disables the limit).
    pub idle_timeout: Option<Duration>,
    /// How many sessions that no connection hosts one key may leave stored
    /// in an export's index; zero is no limit.
    /// Shared, so a reload reaches the sessions already running.
    pub max_dormant_sessions: Arc<std::sync::atomic::AtomicU32>,
    /// What the kernel granted this daemon's UDP sockets, probed when they
    /// were bound; every `HelloAck` carries it.
    pub socket_buffers: Option<crate::net::udp_buffers::BufferProbe>,
    /// The addresses the UDP sockets of the session's endpoint are bound
    /// to, set for each connection: it reports how full their buffers are.
    pub udp_addrs: Vec<std::net::SocketAddr>,
    #[cfg(feature = "test-hooks")]
    pub fault: Option<Arc<FaultInjector>>,
    /// `NeedChunks` re-requests sent by daemon receivers (test hook).
    #[cfg(feature = "test-hooks")]
    pub rerequests: Arc<std::sync::atomic::AtomicU64>,
    /// The event log of every daemon receiver (test hook).
    #[cfg(feature = "test-hooks")]
    pub events: EventLog,
    /// Every daemon receiver's finalize takes this much longer (test hook,
    /// settable after the daemon is built).
    #[cfg(feature = "test-hooks")]
    pub slow_finalize: Arc<std::sync::Mutex<Option<Duration>>>,
    /// Streams a daemon sender runs at once, instead of the default (test
    /// hook; zero keeps the default). Bounded, a byte-count fault lands with
    /// some files complete and others still to come.
    #[cfg(feature = "test-hooks")]
    pub sender_parallel: Arc<std::sync::atomic::AtomicUsize>,
    /// The hooks every daemon session starts with: each session clones
    /// them, then takes `events` and `slow_finalize` from the fields above
    /// (test hook, settable after the daemon is built).
    #[cfg(feature = "test-hooks")]
    pub daemon_hooks: Arc<std::sync::Mutex<SideHooks>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::loopback_conn_pair;

    /// The connection hosting session `id`, by its stable id.
    fn host(r: &SessionRegistry, id: [u8; 16]) -> Option<usize> {
        let map = r.map.lock().unwrap();
        map.get(&id).map(|h| h.conn.stable_id())
    }

    /// A takeover whose older host does not let go in time leaves that host
    /// in place, not the connection that gave up: once the older one lets
    /// go, the session is no longer hosted (#821).
    #[tokio::test]
    async fn a_takeover_that_times_out_leaves_the_older_host() {
        let r = Arc::new(SessionRegistry::default());
        let id = [7; 16];
        let ((old, _o), (new, _n)) = (loopback_conn_pair().await, loopback_conn_pair().await);
        let held = r.claim(id, &old).await.unwrap();
        let err = r
            .claim_within(id, &new, Duration::from_millis(50))
            .await
            .err()
            .expect("the older host still holds the session");
        assert!(err.to_string().contains("did not stop"), "{err}");
        assert_eq!(host(&r, id), Some(old.stable_id()));
        drop(held);
        assert!(r.live().is_empty(), "the session still counts as hosted");
    }

    /// A takeover in time replaces the older host, and the session leaves
    /// the map when the new claim is dropped.
    #[tokio::test]
    async fn a_takeover_in_time_hosts_the_session() {
        let r = Arc::new(SessionRegistry::default());
        let id = [8; 16];
        let ((old, _o), (new, _n)) = (loopback_conn_pair().await, loopback_conn_pair().await);
        drop(r.claim(id, &old).await.unwrap());
        assert!(r.live().is_empty());
        let held = r.claim(id, &old).await.unwrap();
        let r2 = r.clone();
        let new2 = new.clone();
        let taking = tokio::spawn(async move { r2.claim(id, &new2).await });
        tokio::task::yield_now().await;
        drop(held);
        let claim = taking.await.unwrap().unwrap();
        assert_eq!(host(&r, id), Some(new.stable_id()));
        drop(claim);
        assert!(r.live().is_empty());
    }
}
