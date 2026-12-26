//! Times how long a fresh endpoint takes to reach one of n0's relays
//! (issue 1168). Not part of irsync.
//!
//! relay_probe MODE RUNS
//!
//! MODE: iroh (a bare iroh endpoint, which looks again only after 20 to
//! 26 s when its first network check finds no relay) or irsync (irsync's
//! own endpoint, which asks iroh to look again at 2, 6, 14 and 30 s).
//!
//! Prints one line per run: the mode, the run, the milliseconds bind()
//! took, the milliseconds from before bind() until online() (or "never"
//! after 40 s), and how often irsync asked iroh to look again. Then a
//! summary. Each run has a new key and a new endpoint. For a cold start,
//! run it with RUNS 1 in a loop.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use iroh::endpoint::{presets, PortmapperConfig};
use iroh::{Endpoint, SecretKey};
use irsync_engine::config::settings::Relay;
use irsync_engine::net::{build_endpoint, EndpointOpts};
use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::Layer;

/// How long a run waits for a relay before it gives up.
const GIVE_UP: Duration = Duration::from_secs(40);

/// How often irsync has asked iroh to look again, over all runs.
static RETRIES: AtomicU32 = AtomicU32::new(0);

/// Counts irsync's "asking iroh to look again" debug lines.
struct CountRetries;

struct Message(bool);

impl Visit for Message {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" && format!("{value:?}").contains("asking iroh to look again") {
            self.0 = true;
        }
    }
}

impl<S: tracing::Subscriber> Layer<S> for CountRetries {
    fn on_event(&self, event: &tracing::Event<'_>, _ctx: Context<'_, S>) {
        let mut message = Message(false);
        event.record(&mut message);
        if message.0 {
            RETRIES.fetch_add(1, Ordering::Relaxed);
        }
    }
}

async fn endpoint(mode: &str) -> Endpoint {
    match mode {
        "iroh" => Endpoint::builder(presets::N0)
            .clear_address_lookup()
            .portmapper_config(PortmapperConfig::Disabled)
            .secret_key(SecretKey::generate())
            .bind()
            .await
            .unwrap(),
        "irsync" => build_endpoint(EndpointOpts {
            relay: Relay::Connect,
            ..EndpointOpts::isolated(SecretKey::generate())
        })
        .await
        .unwrap(),
        other => panic!("unknown mode {other}"),
    }
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [mode, runs] = args.as_slice() else {
        panic!("usage: relay_probe iroh|irsync RUNS");
    };
    let runs: u32 = runs.parse().expect("RUNS is a number");
    tracing::subscriber::set_global_default(tracing_subscriber::registry().with(CountRetries))
        .unwrap();

    // Online within 3 s, 5 s, 20 s, later, never.
    let mut buckets = [0u32; 5];
    let mut with_retry = 0;
    let mut times = Vec::new();
    for run in 1..=runs {
        let before = RETRIES.load(Ordering::Relaxed);
        let start = Instant::now();
        let ep = endpoint(mode).await;
        let bound = start.elapsed();
        let online = tokio::time::timeout(GIVE_UP.saturating_sub(bound), ep.online())
            .await
            .ok()
            .map(|()| start.elapsed());
        let retries = RETRIES.load(Ordering::Relaxed) - before;
        ep.close().await;
        let bucket = match online {
            Some(t) if t < Duration::from_secs(3) => 0,
            Some(t) if t < Duration::from_secs(5) => 1,
            Some(t) if t < Duration::from_secs(20) => 2,
            Some(_) => 3,
            None => 4,
        };
        buckets[bucket] += 1;
        if retries > 0 && online.is_some() {
            with_retry += 1;
        }
        let shown = match online {
            Some(t) => {
                times.push(t);
                t.as_millis().to_string()
            }
            None => "never".into(),
        };
        println!("{mode}\t{run}\t{}\t{shown}\t{retries}", bound.as_millis());
    }
    times.sort();
    let ms = |t: Option<&Duration>| t.map_or("-".into(), |t| t.as_millis().to_string());
    eprintln!(
        "{mode}: {runs} runs; online under 3 s: {}, 3 to 5 s: {}, 5 to 20 s: {}, later: {}, never: {}; \
         online after a retry: {with_retry}; median {} ms, slowest {} ms",
        buckets[0],
        buckets[1],
        buckets[2],
        buckets[3],
        buckets[4],
        ms(times.get(times.len() / 2)),
        ms(times.last()),
    );
}
