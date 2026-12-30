//! Samples process usage and the connection's QUIC path once a second while a session runs.

use super::meter::{Meter, NetUsage, ProcessUsage};
use super::process::{self, ProcessSample};
use iroh::endpoint::Connection;
use noq_proto::PathId;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::task::JoinHandle;

const INTERVAL: Duration = Duration::from_secs(1);

/// What one reading of the connection's best path saw.
struct PathSample {
    rtt: Duration,
    cwnd: u64,
}

#[derive(Default)]
struct Acc {
    process: ProcessUsage,
    net: NetUsage,
    rtt_sum: Duration,
    rtt_samples: u32,
    last_lost: u64,
    /// The connection's UDP bytes at the last reading: sent, received.
    last_wire: [u64; 2],
}

struct Inner {
    conn: Connection,
    labels: Vec<metrics::Label>,
    base: ProcessSample,
    acc: Mutex<Acc>,
}

/// The selected path, else the one with the lowest RTT; with no path, the connection's own RTT.
fn best_path(conn: &Connection) -> Option<PathSample> {
    let paths = conn.paths();
    let best = paths
        .iter()
        .find(|p| p.is_selected())
        .or_else(|| paths.iter().min_by_key(|p| p.rtt()));
    if let Some(p) = best {
        let s = p.stats();
        return Some(PathSample {
            rtt: s.rtt,
            cwnd: s.cwnd,
        });
    }
    conn.rtt(PathId::ZERO)
        .map(|rtt| PathSample { rtt, cwnd: 0 })
}

impl Inner {
    fn sample(&self) {
        let p = process::sample();
        let path = best_path(&self.conn);
        let stats = self.conn.stats();
        let mut a = self.acc.lock().unwrap();
        a.process = ProcessUsage {
            cpu_user: p.cpu_user.saturating_sub(self.base.cpu_user),
            cpu_sys: p.cpu_sys.saturating_sub(self.base.cpu_sys),
            peak_rss: p.max_rss_bytes,
            peak_fds: a.process.peak_fds.max(p.open_fds.unwrap_or(0)),
        };
        if let Some(PathSample { rtt, cwnd }) = path.filter(|s| !s.rtt.is_zero()) {
            let n = &mut a.net;
            n.rtt_min = if n.rtt_min.is_zero() {
                rtt
            } else {
                n.rtt_min.min(rtt)
            };
            n.rtt_max = n.rtt_max.max(rtt);
            n.cwnd = cwnd;
            a.rtt_sum += rtt;
            a.rtt_samples += 1;
            a.net.rtt_avg = a.rtt_sum / a.rtt_samples;
            a.net.rtt_samples = a.rtt_samples;
            metrics::histogram!("irsync_quic_rtt_seconds", self.labels.clone())
                .record(rtt.as_secs_f64());
        }
        let lost = stats.lost_packets;
        metrics::counter!("irsync_quic_lost_packets_total", self.labels.clone())
            .increment(lost.saturating_sub(a.last_lost));
        a.last_lost = lost;
        // Counted as they move, so a session that fails has them too, and
        // a long transfer shows them before it ends.
        let wire = [("tx", stats.udp_tx.bytes), ("rx", stats.udp_rx.bytes)];
        for (i, (direction, bytes)) in wire.into_iter().enumerate() {
            let mut labels = self.labels.clone();
            labels.push(metrics::Label::from_static_parts("direction", direction));
            metrics::counter!("irsync_wire_bytes_total", labels)
                .increment(bytes.saturating_sub(a.last_wire[i]));
            a.last_wire[i] = bytes;
        }
        a.net.lost_packets = lost;
        a.net.sent_packets = stats.udp_tx.datagrams;
    }
}

/// Handle to a running sampler; [`SamplerHandle::stop`] takes the final
/// sample. Dropping it stops the sampler too.
pub struct SamplerHandle {
    inner: Arc<Inner>,
    task: JoinHandle<()>,
}

/// Starts sampling for a session over `conn`; its process CPU counts from now.
pub fn spawn(meter: &Meter, conn: Connection) -> SamplerHandle {
    let inner = Arc::new(Inner {
        conn,
        labels: meter.labels(),
        base: process::sample(),
        acc: Mutex::default(),
    });
    let i = inner.clone();
    let task = tokio::spawn(async move {
        let mut tick = tokio::time::interval(INTERVAL);
        loop {
            tick.tick().await;
            i.sample();
        }
    });
    SamplerHandle { inner, task }
}

impl SamplerHandle {
    /// Stops the periodic task, samples once more and returns the session's totals.
    pub fn stop(self) -> (ProcessUsage, NetUsage) {
        self.task.abort();
        self.inner.sample();
        let a = self.inner.acc.lock().unwrap();
        (a.process.clone(), a.net.clone())
    }
}

impl Drop for SamplerHandle {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{build_endpoint, EndpointOpts};
    use crate::side::Side;
    use crate::telemetry::Role;

    async fn loopback() -> iroh::Endpoint {
        let mut opts = EndpointOpts::isolated(iroh::SecretKey::generate());
        opts.bind_addrs = vec!["127.0.0.1:0".parse().unwrap()];
        build_endpoint(opts).await.unwrap()
    }

    /// Process usage is Unix only: Windows reports none yet (`platform::process_usage`).
    #[cfg(unix)]
    #[tokio::test]
    async fn stop_reports_the_process_and_the_connection() {
        let (a, b) = (loopback().await, loopback().await);
        let accept = async { b.accept().await.unwrap().await.unwrap() };
        let (conn, server) = tokio::join!(
            async { a.connect(b.addr(), irsync_proto::ALPN).await.unwrap() },
            accept
        );
        let meter = Meter::new(Side::Client, Role::Sender, None, true);
        let handle = spawn(&meter, conn.clone());
        // Some traffic for the path to measure.
        let echo = tokio::spawn(async move {
            let (mut send, mut recv) = server.accept_bi().await.unwrap();
            let data = recv.read_to_end(1 << 20).await.unwrap();
            send.write_all(&data).await.unwrap();
            send.finish().unwrap();
            server
        });
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        send.write_all(&vec![7u8; 256 * 1024]).await.unwrap();
        send.finish().unwrap();
        assert_eq!(recv.read_to_end(1 << 20).await.unwrap().len(), 256 * 1024);
        let _server = echo.await.unwrap();

        let (process, net) = handle.stop();
        assert!(net.sent_packets > 0, "{net:?}");
        assert!(!net.rtt_max.is_zero(), "{net:?}");
        assert!(
            net.rtt_min <= net.rtt_avg && net.rtt_avg <= net.rtt_max,
            "{net:?}"
        );
        assert!(process.peak_rss > 0, "{process:?}");
        // Where this system counts open descriptors at all.
        if crate::telemetry::process::sample().open_fds.is_some() {
            assert!(process.peak_fds > 0, "{process:?}");
        }
    }

    /// The wire bytes are counted as they move, each once: a session that
    /// fails has no outcome to take them from (#1155).
    #[tokio::test]
    async fn each_sample_adds_the_wire_bytes_since_the_last() {
        use metrics_util::debugging::{DebugValue, DebuggingRecorder};
        let (a, b) = (loopback().await, loopback().await);
        let accept = async { b.accept().await.unwrap().await.unwrap() };
        let (conn, server) = tokio::join!(
            async { a.connect(b.addr(), irsync_proto::ALPN).await.unwrap() },
            accept
        );
        let meter = Meter::new(Side::Client, Role::Sender, None, true);
        // No periodic task: every sample is taken here, under the recorder.
        let inner = Inner {
            conn: conn.clone(),
            labels: meter.labels(),
            base: process::sample(),
            acc: Mutex::default(),
        };
        let recorder = DebuggingRecorder::new();
        let snapshotter = recorder.snapshotter();
        metrics::with_local_recorder(&recorder, || inner.sample());
        let sink = tokio::spawn(async move {
            let mut recv = server.accept_uni().await.unwrap();
            recv.read_to_end(1 << 20).await.unwrap();
            server
        });
        let mut send = conn.open_uni().await.unwrap();
        send.write_all(&vec![7u8; 256 * 1024]).await.unwrap();
        send.finish().unwrap();
        let _server = sink.await.unwrap();
        metrics::with_local_recorder(&recorder, || {
            inner.sample();
            inner.sample();
        });
        let after = conn.stats();

        // One snapshot: taking it resets the counters.
        let counted = snapshotter.snapshot().into_vec();
        let wire = |direction: &str| -> u64 {
            counted
                .iter()
                .find(|(k, ..)| {
                    k.key().name() == "irsync_wire_bytes_total"
                        && k.key()
                            .labels()
                            .any(|l| l.key() == "direction" && l.value() == direction)
                })
                .map(|(.., v)| match v {
                    DebugValue::Counter(n) => *n,
                    v => panic!("not a counter: {v:?}"),
                })
                .unwrap_or_else(|| panic!("no {direction} counter"))
        };
        let (tx, rx) = (wire("tx"), wire("rx"));
        // All the data, and never more than the connection sent: a second
        // sample adds only what moved since the first.
        assert!(tx >= 256 * 1024, "{tx}");
        assert!(tx <= after.udp_tx.bytes, "{tx} of {}", after.udp_tx.bytes);
        assert!(rx > 0 && rx <= after.udp_rx.bytes, "{rx}");
    }

    #[tokio::test]
    async fn dropping_the_handle_ends_the_task() {
        let (a, b) = (loopback().await, loopback().await);
        let accept = async { b.accept().await.unwrap().await.unwrap() };
        let (conn, _server) = tokio::join!(
            async { a.connect(b.addr(), irsync_proto::ALPN).await.unwrap() },
            accept
        );
        let meter = Meter::new(Side::Client, Role::Sender, None, true);
        let handle = spawn(&meter, conn);
        let task = handle.task.abort_handle();
        drop(handle);
        tokio::time::timeout(Duration::from_secs(5), async {
            while !task.is_finished() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("sampler task ended after the handle was dropped");
    }
}
