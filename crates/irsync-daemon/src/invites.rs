//! The daemon's open invites (ADR-0059), kept in `<state_dir>/invites` so
//! a restart does not lose them. Only a hash of each secret is kept; the
//! code is shown once, when the invite is made. An invite works once: it
//! goes when it is used, cancelled or past its time, and every write
//! leaves out the ones past their time.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use iroh::EndpointId;
use irsync_engine::invite_code::{secret_hash, Code};
use irsync_proto::state::v1::{InviteStore, StoredInvite};
use irsync_proto::v1::{Invite, InviteGrant};
use prost::Message;

/// How long an invite lasts when its maker names no time.
pub const DEFAULT_LIFETIME: Duration = Duration::from_secs(3600);
/// The shortest and longest life an invite may be given.
pub const MIN_LIFETIME: Duration = Duration::from_secs(60);
pub const MAX_LIFETIME: Duration = Duration::from_secs(7 * 86400);
/// The most invites open at once.
pub const MAX_OPEN: usize = 100;

/// The file's name in the state directory.
pub const FILE: &str = "invites";

/// The invites of one state directory. Every call reads the file afresh
/// and a change writes it whole, under one lock.
pub struct InviteBook {
    path: PathBuf,
    lock: Mutex<()>,
}

/// Why an invite could not be made or cancelled. The text is the reply.
#[derive(Debug, thiserror::Error)]
pub enum InviteError {
    #[error("an invite needs at least one export to grant")]
    NoGrants,
    #[error("an invite lasts from 1 minute to 7 days")]
    BadLifetime,
    #[error("too many open invites (at most {MAX_OPEN}); cancel some first")]
    TooMany,
    #[error("no open invite {0}")]
    NotFound(u64),
    #[error("{}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
}

impl InviteBook {
    pub fn new(state_dir: &Path) -> InviteBook {
        InviteBook {
            path: state_dir.join(FILE),
            lock: Mutex::new(()),
        }
    }

    fn io(&self) -> impl Fn(io::Error) -> InviteError + '_ {
        |source| InviteError::Io {
            path: self.path.clone(),
            source,
        }
    }

    /// The file; a missing one is no invites, and so is one that does not
    /// decode (logged): no invite opens the door then.
    fn load(&self) -> io::Result<InviteStore> {
        match std::fs::read(&self.path) {
            Ok(bytes) => Ok(InviteStore::decode(&bytes[..]).unwrap_or_else(|e| {
                tracing::warn!(path = %self.path.display(), "unreadable invites, ignored: {e}");
                InviteStore::default()
            })),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(InviteStore::default()),
            Err(e) => Err(e),
        }
    }

    /// Writes `store` whole, without the invites past their time, for
    /// the daemon's account only.
    fn save(&self, store: &mut InviteStore, now: u64) -> io::Result<()> {
        store.invites.retain(|i| i.expires_at > now);
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("tmp");
        let how = irsync_engine::platform::Open {
            read: false,
            write: true,
            create: irsync_engine::platform::Create::IfMissing,
            truncate: true,
            nonblock: false,
            mode: 0o600,
        };
        let mut f = irsync_engine::platform::open_private(&tmp, how)?;
        f.write_all(&store.encode_to_vec())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, &self.path)
    }

    /// The open invites, by number.
    pub fn list(&self, now: u64) -> Result<Vec<Invite>, InviteError> {
        let _g = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        let store = self.load().map_err(self.io())?;
        Ok(store
            .invites
            .iter()
            .filter(|i| i.expires_at > now)
            .map(shown)
            .collect())
    }

    /// Whether any invite is open. An unreadable file: none.
    pub fn any_open(&self, now: u64) -> bool {
        let _g = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        self.load()
            .map(|s| s.invites.iter().any(|i| i.expires_at > now))
            .unwrap_or(false)
    }

    /// Makes an invite for `grants`, lasting `lifetime` (zero: the
    /// default), made by `created_by`. Returns its code, for `daemon`
    /// at `addresses`, and the invite.
    pub fn create(
        &self,
        grants: Vec<InviteGrant>,
        lifetime: Duration,
        created_by: &str,
        daemon: EndpointId,
        addresses: Vec<String>,
        now: u64,
    ) -> Result<(String, Invite), InviteError> {
        if grants.is_empty() {
            return Err(InviteError::NoGrants);
        }
        let lifetime = if lifetime.is_zero() {
            DEFAULT_LIFETIME
        } else {
            lifetime
        };
        if !(MIN_LIFETIME..=MAX_LIFETIME).contains(&lifetime) {
            return Err(InviteError::BadLifetime);
        }
        let _g = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut store = self.load().map_err(self.io())?;
        store.invites.retain(|i| i.expires_at > now);
        if store.invites.len() >= MAX_OPEN {
            return Err(InviteError::TooMany);
        }
        let code = Code::new(daemon, addresses);
        let number = store.next.max(1);
        store.next = number + 1;
        let stored = StoredInvite {
            number,
            secret_hash: secret_hash(&code.secret).to_vec(),
            grants,
            created_by: created_by.to_string(),
            created_at: now,
            expires_at: now + lifetime.as_secs(),
        };
        let invite = shown(&stored);
        store.invites.push(stored);
        self.save(&mut store, now).map_err(self.io())?;
        Ok((code.encode(), invite))
    }

    /// Cancels invite `number`.
    pub fn cancel(&self, number: u64, now: u64) -> Result<(), InviteError> {
        let _g = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut store = self.load().map_err(self.io())?;
        let before = store.invites.len();
        store
            .invites
            .retain(|i| i.number != number || i.expires_at <= now);
        if store.invites.len() == before {
            return Err(InviteError::NotFound(number));
        }
        self.save(&mut store, now).map_err(self.io())
    }

    /// The open invite whose secret is `secret`, if any, with `use_it`
    /// run on it under the book's lock: when `use_it` succeeds the invite
    /// is gone, so no second pair can use it; when it fails the invite
    /// stays open.
    pub fn redeem<T, E>(
        &self,
        secret: &[u8],
        now: u64,
        use_it: impl FnOnce(&StoredInvite) -> Result<T, E>,
    ) -> Result<Option<T>, RedeemError<E>> {
        let _g = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut store = self.load().map_err(|e| RedeemError::Io(self.io()(e)))?;
        let hash = blake3::Hash::from(secret_hash(secret));
        // Every open invite is compared, each in constant time.
        let mut found = None;
        for (i, inv) in store.invites.iter().enumerate() {
            let stored = <[u8; 32]>::try_from(inv.secret_hash.as_slice())
                .map(blake3::Hash::from)
                .ok();
            if inv.expires_at > now && stored == Some(hash) {
                found = Some(i);
            }
        }
        let Some(i) = found else { return Ok(None) };
        let value = use_it(&store.invites[i]).map_err(RedeemError::Use)?;
        store.invites.remove(i);
        self.save(&mut store, now)
            .map_err(|e| RedeemError::Io(self.io()(e)))?;
        Ok(Some(value))
    }
}

/// Why [`InviteBook::redeem`] failed.
#[derive(Debug)]
pub enum RedeemError<E> {
    Use(E),
    Io(InviteError),
}

/// What an admin sees of a stored invite.
fn shown(i: &StoredInvite) -> Invite {
    Invite {
        number: i.number,
        grants: i.grants.clone(),
        created_by: i.created_by.clone(),
        created_at: i.created_at,
        expires_at: i.expires_at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> EndpointId {
        iroh::SecretKey::from_bytes(&[3; 32]).public()
    }

    fn grant(e: &str) -> Vec<InviteGrant> {
        vec![InviteGrant {
            export: e.into(),
            ro: false,
        }]
    }

    #[test]
    fn an_invite_works_once_and_is_kept_across_books() {
        let dir = tempfile::tempdir().unwrap();
        let book = InviteBook::new(dir.path());
        assert!(!book.any_open(100));
        let (code, inv) = book
            .create(grant("photos"), Duration::ZERO, "me", id(), vec![], 100)
            .unwrap();
        assert_eq!(inv.number, 1);
        assert_eq!(inv.expires_at, 100 + 3600);
        let secret = Code::decode(&code).unwrap().secret;
        // A restart: a new book on the same folder.
        let book = InviteBook::new(dir.path());
        assert!(book.any_open(200));
        let got = book
            .redeem(&secret, 200, |i| Ok::<_, ()>(i.grants.clone()))
            .unwrap();
        assert_eq!(got, Some(grant("photos")));
        assert_eq!(
            book.redeem(&secret, 201, |_| Ok::<_, ()>(())).unwrap(),
            None
        );
        assert!(!book.any_open(201));
        // The file holds no secret.
        let bytes = std::fs::read(dir.path().join(FILE)).unwrap();
        assert!(!bytes.windows(secret.len()).any(|w| w == secret));
    }

    #[test]
    fn a_failed_use_keeps_the_invite_and_wrong_or_late_secrets_find_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let book = InviteBook::new(dir.path());
        let (code, _) = book
            .create(grant("p"), Duration::from_secs(60), "me", id(), vec![], 0)
            .unwrap();
        let secret = Code::decode(&code).unwrap().secret;
        assert!(matches!(
            book.redeem(&secret, 1, |_| Err::<(), _>("no")),
            Err(RedeemError::Use("no"))
        ));
        assert_eq!(book.redeem(&[0; 16], 1, |_| Ok::<_, ()>(())).unwrap(), None);
        assert_eq!(book.redeem(&secret, 60, |_| Ok::<_, ()>(())).unwrap(), None);
    }

    #[test]
    fn cancel_and_numbers() {
        let dir = tempfile::tempdir().unwrap();
        let book = InviteBook::new(dir.path());
        for _ in 0..2 {
            book.create(grant("p"), Duration::ZERO, "me", id(), vec![], 0)
                .unwrap();
        }
        book.cancel(1, 0).unwrap();
        assert!(matches!(book.cancel(1, 0), Err(InviteError::NotFound(1))));
        let (_, third) = book
            .create(grant("p"), Duration::ZERO, "me", id(), vec![], 0)
            .unwrap();
        assert_eq!(third.number, 3, "a number is never reused");
        let numbers: Vec<u64> = book.list(0).unwrap().iter().map(|i| i.number).collect();
        assert_eq!(numbers, [2, 3]);
    }

    #[test]
    fn limits() {
        let dir = tempfile::tempdir().unwrap();
        let book = InviteBook::new(dir.path());
        assert!(matches!(
            book.create(vec![], Duration::ZERO, "me", id(), vec![], 0),
            Err(InviteError::NoGrants)
        ));
        for secs in [59, 7 * 86400 + 1] {
            assert!(matches!(
                book.create(grant("p"), Duration::from_secs(secs), "me", id(), vec![], 0),
                Err(InviteError::BadLifetime)
            ));
        }
    }
}
