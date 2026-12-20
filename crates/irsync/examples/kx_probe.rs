//! Times QUIC connects with the post-quantum hybrid key exchange against
//! the classical groups, directly or through a relay (issue 254). Not part of
//! irsync.
//!
//! serve KX MODE [BIND]        prints ID@ADDR, then answers every dial
//! dial KXS MODE ID@ADDR N     N rounds; KXS like hybrid,classical
//!
//! KX: hybrid (as irsync offers) or classical (as a ring build offers).
//! MODE: direct (IP only, no relay) or relay (relay only, no IP).
//! KX_CC=bbr|cubic: irsync's transport config with that congestion
//! controller; unset: iroh's default config.

use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Instant;

use iroh::endpoint::presets;
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl};
use irsync_engine::config::settings::Congestion;
use rustls::crypto::aws_lc_rs::{self, kx_group};

const ALPN: &[u8] = b"irsync/kx-probe";

fn provider(kx: &str) -> Arc<rustls::crypto::CryptoProvider> {
    let mut p = aws_lc_rs::default_provider();
    p.kx_groups = match kx {
        "hybrid" => vec![
            kx_group::X25519MLKEM768,
            kx_group::SECP384R1,
            kx_group::X25519,
            kx_group::SECP256R1,
        ],
        "classical" => vec![kx_group::X25519, kx_group::SECP256R1, kx_group::SECP384R1],
        other => panic!("unknown kx {other}"),
    };
    Arc::new(p)
}

async fn endpoint(kx: &str, mode: &str, bind: Option<SocketAddr>) -> Endpoint {
    let keylog = std::env::var_os("SSLKEYLOGFILE").is_some();
    let b = match mode {
        "direct" => {
            let b = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled);
            match bind {
                Some(a) => b.clear_ip_transports().bind_addr(a).unwrap(),
                None => b,
            }
        }
        "relay" => Endpoint::builder(presets::N0)
            .clear_address_lookup()
            .clear_ip_transports(),
        other => panic!("unknown mode {other}"),
    };
    // KX_CC: bbr or cubic for irsync's own transport config; unset for
    // iroh's default (Cubic, without irsync's windows and ACK settings).
    let b = match std::env::var("KX_CC").as_deref() {
        Ok("bbr") => b.transport_config(irsync_engine::net::transport_config(Congestion::Bbr)),
        Ok("cubic") => b.transport_config(irsync_engine::net::transport_config(Congestion::Cubic)),
        Ok(other) => panic!("unknown KX_CC {other}"),
        Err(_) => b,
    };
    let ep = b
        .keylog(keylog)
        .crypto_provider(provider(kx))
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    if mode == "relay" {
        ep.online().await;
    }
    ep
}

fn group(conn: &iroh::endpoint::Connection) -> String {
    conn.handshake_data()
        .and_then(|d| {
            d.downcast::<noq_proto::crypto::rustls::HandshakeData>()
                .ok()
        })
        .and_then(|d| d.negotiated_key_exchange_group)
        .map(|g| format!("{g:?}"))
        .unwrap_or_else(|| "?".into())
}

fn parse_addr(s: &str) -> EndpointAddr {
    let (id, at) = s.split_once('@').expect("ID@ADDR");
    let addr = EndpointAddr::new(EndpointId::from_str(id).unwrap());
    match SocketAddr::from_str(at) {
        Ok(ip) => addr.with_ip_addr(ip),
        Err(_) => addr.with_relay_url(RelayUrl::from_str(at).unwrap()),
    }
}

async fn serve(kx: &str, mode: &str, bind: Option<SocketAddr>) {
    let ep = endpoint(kx, mode, bind).await;
    let at = match mode {
        "relay" => ep.addr().relay_urls().next().unwrap().to_string(),
        _ => ep.bound_sockets()[0].to_string(),
    };
    println!("{}@{}", ep.id(), at);
    while let Some(inc) = ep.accept().await {
        tokio::spawn(async move {
            let Ok(conn) = (async { inc.accept()?.await }).await else {
                return;
            };
            eprintln!("served {}", group(&conn));
            if let Ok((mut tx, mut rx)) = conn.accept_bi().await {
                let mut b = [0u8; 1];
                if rx.read_exact(&mut b).await.is_ok() {
                    let _ = tx.write_all(&b).await;
                    let _ = tx.finish();
                }
            }
            conn.closed().await;
        });
    }
}

async fn dial(kxs: &str, mode: &str, to: &str, n: usize) {
    let to = parse_addr(to);
    println!("round\tkx\tgroup\tconnect_ms\techo_ms\ttx_dgrams\ttx_bytes\trx_dgrams\trx_bytes");
    for round in 0..n {
        for kx in kxs.split(',') {
            let ep = endpoint(kx, mode, None).await;
            let t0 = Instant::now();
            let conn = ep.connect(to.clone(), ALPN).await.unwrap();
            let t1 = t0.elapsed();
            let s = conn.stats();
            let (mut tx, mut rx) = conn.open_bi().await.unwrap();
            tx.write_all(&[7]).await.unwrap();
            tx.finish().unwrap();
            let mut b = [0u8; 1];
            rx.read_exact(&mut b).await.unwrap();
            let t2 = t0.elapsed();
            println!(
                "{round}\t{kx}\t{}\t{:.1}\t{:.1}\t{}\t{}\t{}\t{}",
                group(&conn),
                t1.as_secs_f64() * 1e3,
                t2.as_secs_f64() * 1e3,
                s.udp_tx.datagrams,
                s.udp_tx.bytes,
                s.udp_rx.datagrams,
                s.udp_rx.bytes,
            );
            conn.close(0u32.into(), b"done");
            ep.close().await;
        }
    }
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_timer(tracing_subscriber::fmt::time::uptime())
        .with_writer(std::io::stderr)
        .init();
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("serve") => serve(&a[2], &a[3], a.get(4).map(|s| s.parse().unwrap())).await,
        Some("dial") => dial(&a[2], &a[3], &a[4], a[5].parse().unwrap()).await,
        _ => eprintln!("usage: kx_probe serve KX MODE [BIND] | dial KXS MODE ID@ADDR N"),
    }
}
