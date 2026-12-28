//! What irsync relies on when the client's relay is one of its own
//! (#1272): the client gives iroh that relay's URL along with the daemon's
//! id, and iroh both tries it and runs the lookups. Both endpoints here
//! reach each other only through iroh's test relays.

mod common;

use std::future::Future;
use std::time::Duration;

use common::relay::StallableRelay;
use iroh::address_lookup::MemoryLookup;
use iroh::endpoint::presets;
use iroh::tls::CaTlsConfig;
use iroh::{Endpoint, EndpointAddr, RelayMap, RelayMode};
use irsync_engine::net::retry_relay_until_online;

/// How long a dial through a test relay may take; see `RELAY_LIMIT` in
/// `tests/relay_guard.rs` for why it is this long.
const RELAY_LIMIT: Duration = Duration::from_secs(30);

/// Awaits `fut`, panicking after [`RELAY_LIMIT`].
async fn within_relay<F: Future>(fut: F) -> F::Output {
    tokio::time::timeout(RELAY_LIMIT, fut)
        .await
        .unwrap_or_else(|_| panic!("gave up after {RELAY_LIMIT:?}"))
}

/// An endpoint whose only path is the relay of `map`, with no lookup but
/// `lookup`.
async fn relay_only(map: &RelayMap, lookup: Option<MemoryLookup>, alpns: Vec<Vec<u8>>) -> Endpoint {
    let mut b = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Custom(map.clone()))
        .ca_tls_config(CaTlsConfig::insecure_skip_verify())
        .alpns(alpns)
        .clear_ip_transports();
    if let Some(lookup) = lookup {
        b = b.address_lookup(lookup);
    }
    let ep = b.bind().await.expect("bind relay-only endpoint");
    tokio::spawn(retry_relay_until_online(ep.clone(), map.clone()));
    common::within(ep.online()).await;
    ep
}

/// A daemon stand-in on `relay` that accepts connections and holds them.
async fn daemon_on(relay: &StallableRelay) -> Endpoint {
    let ep = relay_only(&relay.map, None, vec![irsync_proto::ALPN.to_vec()]).await;
    let accept = ep.clone();
    tokio::spawn(async move {
        while let Some(incoming) = accept.accept().await {
            if let Ok(conn) = incoming.await {
                tokio::spawn(async move { conn.closed().await });
            }
        }
    });
    ep
}

/// Client and daemon on the same relay, no lookup at all: the relay's URL
/// is enough to connect.
#[tokio::test(flavor = "multi_thread")]
async fn the_same_relay_needs_no_lookup() {
    let relay = StallableRelay::start();
    let daemon = daemon_on(&relay).await;
    let client = relay_only(&relay.map, None, Vec::new()).await;
    let target = EndpointAddr::new(daemon.id()).with_relay_url(relay.url.clone());
    within_relay(client.connect(target, irsync_proto::ALPN))
        .await
        .expect("connect through the shared relay");
}

/// The daemon on another relay than the client's: the client's relay,
/// given along, does not keep a lookup from finding the daemon's.
#[tokio::test(flavor = "multi_thread")]
async fn a_lookup_still_finds_a_daemon_on_another_relay() {
    let ours = StallableRelay::start();
    let theirs = StallableRelay::start();
    let daemon = daemon_on(&theirs).await;
    let lookup = MemoryLookup::new();
    lookup.add_endpoint_info(EndpointAddr::new(daemon.id()).with_relay_url(theirs.url.clone()));
    let client = relay_only(&ours.map, Some(lookup), Vec::new()).await;
    let target = EndpointAddr::new(daemon.id()).with_relay_url(ours.url.clone());
    within_relay(client.connect(target, irsync_proto::ALPN))
        .await
        .expect("connect through the daemon's relay, found by the lookup");
}
