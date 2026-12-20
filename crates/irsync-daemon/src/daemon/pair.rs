//! The `pair` request (ADR-0059): a key the daemon does not know yet
//! sends the secret of an invite's code. It is the only request read from
//! such a key, and only while an invite is open. A wrong, used, expired or
//! cancelled secret gets one refusal that says nothing more, and each
//! failure doubles the wait of that key and that address before their
//! next try counts.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Result;
use iroh::endpoint::{Connection, SendStream};
use iroh::EndpointId;
use irsync_proto::v1::{error::Code, hello_reply, PairRequest, Paired};

use super::admin::{grants_text, unix_now};
use super::{answer, list_exports_for, reject, Shared};
use crate::authz::lock_config_waiting;
use crate::invites::RedeemError;
use crate::manage::pairing::pair_client;
use crate::manage::ManageError;
use irsync_engine::net::tap::StreamTap;

/// What a refused pair is told, whatever the reason.
pub const INVALID: &str = "invalid invite";

/// The longest wait after failures.
pub const MAX_WAIT: Duration = Duration::from_secs(3600);

/// The most keys and addresses remembered; past it the oldest go.
const MAX_ENTRIES: usize = 10_000;

#[derive(Debug, Clone, Copy)]
struct Failures {
    count: u32,
    until: Instant,
}

/// Failed pairs, by key and by direct address. After `n` failures the
/// next try counts only once `2^(n-1)` seconds have passed, up to
/// [`MAX_WAIT`]; a try before then is refused unchecked.
#[derive(Debug, Default)]
pub struct Backoff {
    keys: HashMap<EndpointId, Failures>,
    addrs: HashMap<IpAddr, Failures>,
}

impl Backoff {
    /// Whether `key` or `addr` must still wait.
    pub fn waiting(&self, key: &EndpointId, addr: Option<IpAddr>, now: Instant) -> bool {
        let late = |f: Option<&Failures>| f.is_some_and(|f| now < f.until);
        late(self.keys.get(key)) || late(addr.and_then(|a| self.addrs.get(&a)))
    }

    /// Counts a failure of `key` from `addr`.
    pub fn failed(&mut self, key: EndpointId, addr: Option<IpAddr>, now: Instant) {
        fn bump<K: std::hash::Hash + Eq + Copy>(m: &mut HashMap<K, Failures>, k: K, now: Instant) {
            if m.len() >= MAX_ENTRIES && !m.contains_key(&k) {
                // Forget those whose wait is over, else the one ending first.
                m.retain(|_, f| now < f.until);
                if m.len() >= MAX_ENTRIES {
                    if let Some(oldest) = m.iter().min_by_key(|(_, f)| f.until).map(|(k, _)| *k) {
                        m.remove(&oldest);
                    }
                }
            }
            let f = m.entry(k).or_insert(Failures {
                count: 0,
                until: now,
            });
            f.count = f.count.saturating_add(1);
            let wait = Duration::from_secs(1u64 << (f.count - 1).min(12)).min(MAX_WAIT);
            f.until = now + wait;
        }
        bump(&mut self.keys, key, now);
        if let Some(a) = addr {
            bump(&mut self.addrs, a, now);
        }
    }
}

/// Serves a `pair` Hello from `id`, at `addr` when it came directly.
pub(super) async fn serve_pair(
    shared: Arc<Shared>,
    conn: Connection,
    id: EndpointId,
    addr: Option<IpAddr>,
    mut send: SendStream,
    tap: StreamTap,
    req: PairRequest,
) -> Result<()> {
    let waiting = shared
        .backoff
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .waiting(&id, addr, Instant::now());
    let refuse_invalid = |shared: &Shared| {
        shared
            .backoff
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .failed(id, addr, Instant::now());
        tracing::warn!(peer = %id.fmt_short(), "pair refused: {INVALID}");
    };
    if waiting || req.secret.len() != irsync_engine::invite_code::SECRET_LEN {
        refuse_invalid(&shared);
        return reject(&conn, &mut send, &tap, Code::Unauthorized, INVALID.into()).await;
    }
    let Some(path) = shared.authz.config_path().map(|p| p.to_path_buf()) else {
        refuse_invalid(&shared);
        return reject(&conn, &mut send, &tap, Code::Unauthorized, INVALID.into()).await;
    };
    let sh = shared.clone();
    let done = tokio::task::spawn_blocking(move || {
        sh.invites.redeem(&req.secret, unix_now(), |invite| {
            let mut lock = lock_config_waiting(&path)?;
            let mut msg = lock.load()?;
            let name = pair_client(&mut msg, &path, id, &req.name, &invite.grants)?;
            lock.save(&mut msg)?;
            Ok::<_, ManageError>((
                name,
                invite.number,
                invite.created_by.clone(),
                invite.grants.clone(),
            ))
        })
    })
    .await;
    let (name, number, creator, grants) = match done {
        Ok(Ok(Some(done))) => done,
        Ok(Ok(None)) => {
            refuse_invalid(&shared);
            return reject(&conn, &mut send, &tap, Code::Unauthorized, INVALID.into()).await;
        }
        // The secret was right: the client may hear why it failed, and
        // the invite stays open.
        Ok(Err(RedeemError::Use(e))) => {
            tracing::warn!(peer = %id.fmt_short(), "pair failed: {e}");
            return reject(&conn, &mut send, &tap, Code::Internal, e.to_string()).await;
        }
        Ok(Err(RedeemError::Io(e))) => {
            tracing::error!(peer = %id.fmt_short(), "pair failed: {e}");
            return reject(
                &conn,
                &mut send,
                &tap,
                Code::Internal,
                "internal error".into(),
            )
            .await;
        }
        Err(e) => {
            tracing::error!(peer = %id.fmt_short(), "pair failed: {e}");
            return reject(
                &conn,
                &mut send,
                &tap,
                Code::Internal,
                "internal error".into(),
            )
            .await;
        }
    };
    tracing::info!(
        "admin: {creator} paired client {name} ({}) by invite {number}: {}",
        id.fmt_short(),
        grants_text(&grants)
    );
    let exports = match shared.authz.snapshot() {
        Ok(snap) => list_exports_for(&snap, &snap.permissions(&id)).exports,
        Err(e) => {
            tracing::warn!("{e:#}");
            Vec::new()
        }
    };
    let server_name = irsync_engine::platform::host_name()
        .ok()
        .and_then(|h| irsync_engine::config::names::short_host_name(&h))
        .unwrap_or_default();
    let paired = Paired {
        client_name: name,
        server_name,
        exports,
    };
    answer(&conn, &mut send, &tap, hello_reply::Reply::Paired(paired)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_failure_doubles_the_wait_of_the_key_and_the_address() {
        let key = iroh::SecretKey::from_bytes(&[1; 32]).public();
        let other = iroh::SecretKey::from_bytes(&[2; 32]).public();
        let ip: IpAddr = "192.0.2.1".parse().unwrap();
        let t0 = Instant::now();
        let mut b = Backoff::default();
        assert!(!b.waiting(&key, Some(ip), t0));
        b.failed(key, Some(ip), t0);
        assert!(b.waiting(&key, None, t0));
        assert!(b.waiting(&other, Some(ip), t0), "the address waits too");
        assert!(!b.waiting(&other, None, t0));
        assert!(!b.waiting(&key, None, t0 + Duration::from_secs(1)));
        b.failed(key, None, t0 + Duration::from_secs(1));
        assert!(b.waiting(&key, None, t0 + Duration::from_millis(2999)));
        assert!(!b.waiting(&key, None, t0 + Duration::from_secs(3)));
        for _ in 0..40 {
            b.failed(key, None, t0);
        }
        assert!(!b.waiting(&key, None, t0 + MAX_WAIT));
    }
}
