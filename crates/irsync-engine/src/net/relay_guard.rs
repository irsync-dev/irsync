//! Which kind of path a connection is on, and waiting for an acceptable one.
//!
//! A sync session may not run over n0's public relays unless the user
//! allowed it. These helpers sort the selected path into a class and wait
//! until it is not n0's relay.

use std::time::Duration;

use futures_util::{Stream, StreamExt};
use iroh::endpoint::Connection;
use iroh::{RelayUrl, TransportAddr};

use crate::config::settings::Relay;

/// The kind of path a connection runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathClass {
    /// A direct path (an IP address, or a custom transport such as netsim).
    Direct,
    /// One of n0's public relays.
    PublicRelay,
    /// Any other relay.
    OtherRelay,
}

/// n0's public relays: a list of URLs, and for [`PublicRelays::n0`] also
/// every host under [`N0_DOMAIN`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicRelays {
    urls: Vec<RelayUrl>,
    /// Whether any relay under [`N0_DOMAIN`] counts too.
    n0_domain: bool,
}

/// The domain n0's relays live under. Any relay host that is this domain
/// or ends in `.` and it is n0's: staging relays, relays added or renamed
/// after this build, and other spellings of the same host.
pub const N0_DOMAIN: &str = "n0.iroh.link";

impl PublicRelays {
    /// n0's production relays, and any other relay under [`N0_DOMAIN`].
    pub fn n0() -> PublicRelays {
        PublicRelays {
            urls: iroh::defaults::prod::default_relay_map().urls::<Vec<_>>(),
            n0_domain: true,
        }
    }

    /// A list of your own, for tests: exactly these URLs, no domain rule.
    pub fn with(urls: impl IntoIterator<Item = RelayUrl>) -> PublicRelays {
        PublicRelays {
            urls: urls.into_iter().collect(),
            n0_domain: false,
        }
    }

    /// Whether `url` is one of these relays.
    pub fn contains(&self, url: &RelayUrl) -> bool {
        self.urls.contains(url) || (self.n0_domain && under_n0_domain(url))
    }
}

/// Whether `url`'s host is [`N0_DOMAIN`] or below it (case and a
/// trailing dot ignored).
fn under_n0_domain(url: &RelayUrl) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    host == N0_DOMAIN
        || host
            .strip_suffix(N0_DOMAIN)
            .is_some_and(|rest| rest.ends_with('.'))
}

/// Sorts one path address into its class.
pub fn classify(addr: &TransportAddr, public: &PublicRelays) -> PathClass {
    match addr {
        TransportAddr::Relay(url) if public.contains(url) => PathClass::PublicRelay,
        TransportAddr::Relay(_) => PathClass::OtherRelay,
        _ => PathClass::Direct,
    }
}

/// What a client or daemon needs to hold a session off n0's relays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayGuard {
    /// The relays to keep off.
    pub public: PublicRelays,
    /// How long to wait for a path that is not one of them.
    pub direct_timeout: Duration,
}

/// The guard for a relay setting, or `None` when sessions may use any relay.
pub fn guard_for(relay: &Relay, direct_timeout: Duration) -> Option<RelayGuard> {
    relay.guarded().then(|| RelayGuard {
        public: PublicRelays::n0(),
        direct_timeout,
    })
}

/// The class of the selected path each time it changes (repeats dropped).
pub fn selected_classes<'a>(
    conn: &'a Connection,
    public: &'a PublicRelays,
) -> impl Stream<Item = PathClass> + 'a {
    let mut last = None;
    conn.paths_stream().filter_map(move |list| {
        let class = list
            .iter()
            .find(|p| p.is_selected())
            .map(|p| classify(p.remote_addr(), public));
        let fresh = class.filter(|c| Some(*c) != last);
        if fresh.is_some() {
            last = fresh;
        }
        std::future::ready(fresh)
    })
}

/// No path other than n0's relays appeared in time.
#[derive(Debug, thiserror::Error)]
#[error("no direct path after {0:?}")]
pub struct NoDirectPath(pub Duration);

/// Waits until the path is direct or on another relay. Fails after
/// `timeout`, or when the stream ends first.
pub async fn wait_allowed(
    classes: impl Stream<Item = PathClass>,
    timeout: Duration,
) -> Result<(), NoDirectPath> {
    let wait = async {
        let mut classes = std::pin::pin!(classes);
        while let Some(class) = classes.next().await {
            if class != PathClass::PublicRelay {
                return true;
            }
        }
        false
    };
    match tokio::time::timeout(timeout, wait).await {
        Ok(true) => Ok(()),
        _ => Err(NoDirectPath(timeout)),
    }
}

/// How long the selected direct path may hear nothing, while n0's relay is
/// its only alternative, before a guarded session gives the connection up.
///
/// iroh drops a dead path only after 15 s without a packet, and in that
/// instant noq resends the data it had in flight on the next path, n0's
/// relay, before the switch can be seen and the connection closed (#1169).
/// Closing first keeps that data off the relay. Each side asks for a packet
/// every 5 s, so a quiet but healthy path still hears something about every
/// 5 s: 10 s is two of those gone.
pub const DIRECT_SILENCE: Duration = Duration::from_secs(10);

/// One look at a connection's paths, for [`SilenceWatch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathLook {
    /// The selected path's address and the datagrams it has received; `None`
    /// when the selected path is not direct, or there is none.
    pub direct: Option<(String, u64)>,
    /// Whether n0's relay is the only other path.
    pub only_n0_besides: bool,
}

impl PathLook {
    /// What `conn`'s paths show now.
    pub fn of(conn: &Connection, public: &PublicRelays) -> PathLook {
        let paths = conn.paths();
        let selected = paths.iter().find(|p| p.is_selected());
        let direct = selected
            .filter(|p| classify(p.remote_addr(), public) == PathClass::Direct)
            .map(|p| (format!("{:?}", p.remote_addr()), p.stats().udp_rx.datagrams));
        let others: Vec<_> = paths
            .iter()
            .filter(|p| !p.is_selected())
            .map(|p| classify(p.remote_addr(), public))
            .collect();
        PathLook {
            direct,
            only_n0_besides: !others.is_empty()
                && others.iter().all(|c| *c == PathClass::PublicRelay),
        }
    }
}

/// Tells when the selected direct path has heard nothing for a while, with
/// n0's relay as its only alternative.
#[derive(Debug)]
pub struct SilenceWatch {
    silence: Duration,
    /// The direct path watched, its datagram count, and since when that count stands.
    last: Option<(String, u64, tokio::time::Instant)>,
}

impl SilenceWatch {
    pub fn new(silence: Duration) -> SilenceWatch {
        SilenceWatch {
            silence,
            last: None,
        }
    }

    /// Takes a look made at `now`; true once the same direct path has
    /// received nothing for the whole silence, n0's relay its only
    /// alternative. Any other look starts the count afresh.
    pub fn look(&mut self, look: PathLook, now: tokio::time::Instant) -> bool {
        let Some((addr, rx)) = look.direct.filter(|_| look.only_n0_besides) else {
            self.last = None;
            return false;
        };
        match &self.last {
            Some((a, r, since)) if *a == addr && *r == rx => now - *since >= self.silence,
            _ => {
                self.last = Some((addr, rx, now));
                false
            }
        }
    }
}

/// How often [`until_direct_silent`] looks at the paths.
const SILENCE_TICK: Duration = Duration::from_millis(500);

/// Resolves when `conn`'s selected direct path has heard nothing for
/// `silence` while n0's relay is its only alternative.
pub async fn until_direct_silent(conn: &Connection, public: &PublicRelays, silence: Duration) {
    let mut watch = SilenceWatch::new(silence);
    let mut tick = tokio::time::interval(SILENCE_TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let now = tick.tick().await;
        if watch.look(PathLook::of(conn, public), now) {
            return;
        }
    }
}

/// Resolves when the path moves onto n0's relay; stays pending for ever
/// when the stream ends.
pub async fn until_public(classes: impl Stream<Item = PathClass>) {
    let mut classes = std::pin::pin!(classes);
    while let Some(class) = classes.next().await {
        if class == PathClass::PublicRelay {
            return;
        }
    }
    std::future::pending::<()>().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;
    use tokio::time::{timeout, Instant};

    fn url(s: &str) -> RelayUrl {
        s.parse().unwrap()
    }

    fn ip() -> TransportAddr {
        TransportAddr::Ip("192.0.2.1:4000".parse().unwrap())
    }

    #[test]
    fn classify_sorts_ip_custom_n0_and_other() {
        let public = PublicRelays::n0();
        assert_eq!(classify(&ip(), &public), PathClass::Direct);
        let n0 = public.urls[0].clone();
        assert_eq!(
            classify(&TransportAddr::Relay(n0), &public),
            PathClass::PublicRelay
        );
        assert_eq!(
            classify(
                &TransportAddr::Relay(url("https://relay.example.net")),
                &public
            ),
            PathClass::OtherRelay
        );
    }

    #[test]
    fn n0_list_is_not_empty() {
        assert!(!PublicRelays::n0().urls.is_empty());
    }

    #[test]
    fn any_relay_under_n0_domain_is_n0s() {
        let public = PublicRelays::n0();
        let class = |s: &str| classify(&TransportAddr::Relay(url(s)), &public);
        for n0 in [
            "https://use1-1.relay.n0.iroh.link./",
            "https://staging-use1-1.relay.n0.iroh.link",
            "https://new-relay.n0.iroh.link",
            "https://NEW-Relay.N0.Iroh.Link.",
            "https://n0.iroh.link",
        ] {
            assert_eq!(class(n0), PathClass::PublicRelay, "{n0}");
        }
        for other in [
            "https://relay.example.net",
            "https://evil-n0.iroh.link.example.net",
            "https://xn0.iroh.link",
        ] {
            assert_eq!(class(other), PathClass::OtherRelay, "{other}");
        }
        // A test list is exactly its URLs: the domain rule is n0()'s only.
        let test = PublicRelays::with([url("https://relay.example.net")]);
        assert_eq!(
            classify(
                &TransportAddr::Relay(url("https://new-relay.n0.iroh.link")),
                &test
            ),
            PathClass::OtherRelay
        );
    }

    #[tokio::test(start_paused = true)]
    async fn wait_allowed_returns_on_direct() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send(PathClass::PublicRelay).unwrap();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(3)).await;
            tx.send(PathClass::Direct).unwrap();
            std::future::pending::<()>().await;
        });
        let rx = stream::poll_fn(move |cx| rx.poll_recv(cx));
        let start = Instant::now();
        wait_allowed(rx, Duration::from_secs(15)).await.unwrap();
        assert_eq!(start.elapsed(), Duration::from_secs(3));
    }

    #[tokio::test(start_paused = true)]
    async fn wait_allowed_accepts_another_relay() {
        let s = stream::iter([PathClass::PublicRelay, PathClass::OtherRelay]);
        wait_allowed(s, Duration::from_secs(15)).await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn wait_allowed_times_out_on_n0() {
        let s = stream::iter([PathClass::PublicRelay]).chain(stream::pending());
        let start = Instant::now();
        let err = wait_allowed(s, Duration::from_secs(15)).await.unwrap_err();
        assert_eq!(err.0, Duration::from_secs(15));
        assert_eq!(start.elapsed(), Duration::from_secs(15));
    }

    #[tokio::test(start_paused = true)]
    async fn wait_allowed_fails_when_the_stream_ends() {
        let s = stream::iter([PathClass::PublicRelay]);
        let start = Instant::now();
        assert!(wait_allowed(s, Duration::from_secs(15)).await.is_err());
        assert!(start.elapsed() < Duration::from_secs(15));
    }

    #[tokio::test(start_paused = true)]
    async fn until_public_fires_on_n0_only() {
        let quiet = stream::iter([PathClass::Direct, PathClass::OtherRelay]);
        assert!(timeout(Duration::from_secs(60), until_public(quiet))
            .await
            .is_err());
        let s = stream::iter([PathClass::Direct, PathClass::PublicRelay]);
        timeout(Duration::from_secs(60), until_public(s))
            .await
            .unwrap();
    }

    fn look(addr: &str, rx: u64, only_n0: bool) -> PathLook {
        PathLook {
            direct: Some((addr.to_string(), rx)),
            only_n0_besides: only_n0,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn silence_fires_after_the_whole_quiet_spell() {
        let mut w = SilenceWatch::new(Duration::from_secs(10));
        let t = Instant::now();
        assert!(!w.look(look("a", 5, true), t));
        assert!(!w.look(look("a", 5, true), t + Duration::from_millis(9_999)));
        assert!(w.look(look("a", 5, true), t + Duration::from_secs(10)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_packet_starts_the_count_afresh() {
        let mut w = SilenceWatch::new(Duration::from_secs(10));
        let t = Instant::now();
        w.look(look("a", 5, true), t);
        assert!(!w.look(look("a", 6, true), t + Duration::from_secs(8)));
        assert!(!w.look(look("a", 6, true), t + Duration::from_secs(17)));
        assert!(w.look(look("a", 6, true), t + Duration::from_secs(18)));
    }

    #[tokio::test(start_paused = true)]
    async fn silence_counts_only_with_n0_the_only_way_out() {
        let mut w = SilenceWatch::new(Duration::from_secs(10));
        let t = Instant::now();
        // Another direct path or relay: iroh may move there, no harm done.
        w.look(look("a", 5, false), t);
        assert!(!w.look(look("a", 5, false), t + Duration::from_secs(20)));
        // On n0's relay, or no path selected: nothing to watch.
        let off = PathLook {
            direct: None,
            only_n0_besides: true,
        };
        assert!(!w.look(off.clone(), t + Duration::from_secs(21)));
        // A new direct path, or the same after a break, starts afresh.
        w.look(look("a", 5, true), t + Duration::from_secs(22));
        assert!(!w.look(look("b", 5, true), t + Duration::from_secs(31)));
        assert!(!w.look(off, t + Duration::from_secs(40)));
        assert!(!w.look(look("b", 5, true), t + Duration::from_secs(41)));
        assert!(w.look(look("b", 5, true), t + Duration::from_secs(51)));
    }

    #[test]
    fn guard_for_maps_each_relay() {
        let t = Duration::from_secs(7);
        for relay in [
            Relay::Connect,
            Relay::Url("https://r.example.net".parse().unwrap()),
        ] {
            let g = guard_for(&relay, t).unwrap();
            assert_eq!(g.direct_timeout, t);
            assert_eq!(g.public, PublicRelays::n0());
        }
        assert!(guard_for(&Relay::Transfer, t).is_none());
        assert!(guard_for(&Relay::Disabled, t).is_none());
    }
}
