//! Measures what receiving data costs the CPU with no files involved
//! (issue 737): bytes sent between two irsync endpoints, or over plain TCP,
//! and thrown away on arrival. Linux only for the CPU numbers. Not part of
//! irsync.
//!
//! serve ADDR                  prints ID@ADDR, then takes QUIC and TCP on it
//! dial quic ID@ADDR MB ACK_EVERY
//! dial tcp ADDR MB
//!
//! The server prints one line per run: CPU seconds of its own process and of
//! the whole machine (the kernel's receive work is mostly not in the first).

use std::net::SocketAddr;
use std::str::FromStr;
use std::time::{Duration, Instant};

use iroh::{EndpointAddr, EndpointId, SecretKey};
use irsync_engine::net::{build_endpoint, EndpointOpts};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

// As in the irsync program.
#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// CPU seconds so far: this process's user and system time, then the
/// machine's user, system, interrupt and stolen time.
fn cpu() -> [f64; 6] {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    let own = read("/proc/self/stat");
    let own: Vec<f64> = own
        .rsplit(')')
        .next()
        .unwrap()
        .split_whitespace()
        .map(|f| f.parse().unwrap_or(0.0))
        .collect();
    let all = read("/proc/stat");
    let all: Vec<f64> = all
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .skip(1)
        .map(|f| f.parse().unwrap_or(0.0))
        .collect();
    let at = |v: &[f64], i: usize| v.get(i).copied().unwrap_or(0.0) / 100.0;
    [
        at(&own, 11),
        at(&own, 12),
        at(&all, 0) + at(&all, 1),
        at(&all, 2),
        at(&all, 5) + at(&all, 6),
        at(&all, 7),
    ]
}

fn report(kind: &str, bytes: u64, t0: Instant, before: [f64; 6], more: &str) {
    let now = cpu();
    let d: Vec<f64> = now.iter().zip(before).map(|(a, b)| a - b).collect();
    let gb = bytes as f64 / 1e9;
    println!(
        "{kind} gb {gb:.2} wall {:.1} own_user {:.2} own_sys {:.2} all_user {:.2} all_sys {:.2} \
         all_irq {:.2} steal {:.2} own_per_gb {:.2} all_per_gb {:.2}{more}",
        t0.elapsed().as_secs_f64(),
        d[0],
        d[1],
        d[2],
        d[3],
        d[4],
        d[5],
        (d[0] + d[1]) / gb,
        (d[2] + d[3] + d[4]) / gb,
    );
}

async fn take_quic(conn: iroh::endpoint::Connection) {
    let (t0, before) = (Instant::now(), cpu());
    let mut tasks = tokio::task::JoinSet::new();
    let mut bytes = 0u64;
    while let Ok(mut rx) = conn.accept_uni().await {
        tasks.spawn(async move {
            let mut n = 0u64;
            let mut buf = vec![0u8; 256 * 1024];
            while let Ok(Some(k)) = rx.read(&mut buf).await {
                n += k as u64;
            }
            n
        });
        if tasks.len() == STREAMS {
            break;
        }
    }
    while let Some(n) = tasks.join_next().await {
        bytes += n.unwrap();
    }
    let s = conn.stats();
    let more = format!(
        " rx_dgrams {} rx_bytes {} tx_dgrams {}",
        s.udp_rx.datagrams, s.udp_rx.bytes, s.udp_tx.datagrams
    );
    report("quic", bytes, t0, before, &more);
    conn.close(0u32.into(), b"done");
}

/// Streams of every run.
const STREAMS: usize = 8;

async fn serve(at: SocketAddr) {
    let opts = EndpointOpts {
        bind_addrs: vec![at],
        ..EndpointOpts::isolated(SecretKey::generate())
    };
    let ep = build_endpoint(opts).await.unwrap();
    println!("{}@{at}", ep.id());
    let tcp = tokio::net::TcpListener::bind(at).await.unwrap();
    tokio::spawn(async move {
        loop {
            let mut tasks = tokio::task::JoinSet::new();
            let mut start = None;
            while tasks.len() < STREAMS {
                let (mut s, _) = tcp.accept().await.unwrap();
                start.get_or_insert_with(|| (Instant::now(), cpu()));
                tasks.spawn(async move {
                    let mut n = 0u64;
                    let mut buf = vec![0u8; 256 * 1024];
                    while let Ok(k @ 1..) = s.read(&mut buf).await {
                        n += k as u64;
                    }
                    n
                });
            }
            let mut bytes = 0;
            while let Some(n) = tasks.join_next().await {
                bytes += n.unwrap();
            }
            let (t0, before) = start.unwrap();
            report("tcp", bytes, t0, before, "");
        }
    });
    while let Some(inc) = ep.accept().await {
        if let Ok(conn) = inc.await {
            tokio::spawn(take_quic(conn));
        }
    }
}

async fn dial_quic(to: &str, mb: usize, ack_every: u32) {
    let (id, at) = to.split_once('@').expect("ID@ADDR");
    let to = EndpointAddr::new(EndpointId::from_str(id).unwrap()).with_ip_addr(at.parse().unwrap());
    let opts = EndpointOpts {
        ack_every,
        ..EndpointOpts::isolated(SecretKey::generate())
    };
    let ep = build_endpoint(opts).await.unwrap();
    let conn = ep.connect(to, irsync_proto::ALPN).await.unwrap();
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..STREAMS {
        let mut tx = conn.open_uni().await.unwrap();
        tasks.spawn(async move {
            let buf = vec![0x5au8; 1 << 20];
            for _ in 0..mb / STREAMS {
                tx.write_all(&buf).await.unwrap();
            }
            tx.finish().unwrap();
            let _ = tx.stopped().await;
        });
    }
    tasks.join_all().await;
    let _ = tokio::time::timeout(Duration::from_secs(5), conn.closed()).await;
    ep.close().await;
}

async fn dial_tcp(to: SocketAddr, mb: usize) {
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..STREAMS {
        tasks.spawn(async move {
            let mut tx = tokio::net::TcpStream::connect(to).await.unwrap();
            let buf = vec![0x5au8; 1 << 20];
            for _ in 0..mb / STREAMS {
                tx.write_all(&buf).await.unwrap();
            }
            tx.shutdown().await.unwrap();
        });
    }
    tasks.join_all().await;
}

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a.iter().map(String::as_str).collect::<Vec<_>>()[1..] {
        ["serve", at] => serve(at.parse().unwrap()).await,
        ["dial", "quic", to, mb, every] => {
            dial_quic(to, mb.parse().unwrap(), every.parse().unwrap()).await
        }
        ["dial", "tcp", to, mb] => dial_tcp(to.parse().unwrap(), mb.parse().unwrap()).await,
        _ => eprintln!(
            "usage: stream_probe serve ADDR | dial quic ID@ADDR MB ACK_EVERY | dial tcp ADDR MB"
        ),
    }
}
