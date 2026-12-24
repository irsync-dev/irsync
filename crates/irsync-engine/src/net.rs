//! Networking: the iroh endpoint and length-prefixed protobuf framing.

pub mod addr;
mod answer;
mod endpoint;
pub mod frame;
#[cfg(feature = "netsim")]
pub mod netsim;
pub mod relay_guard;
pub mod tap;
pub mod udp_buffers;
pub mod udp_watch;

pub use answer::{finish_answer, ANSWER_WAIT};
#[cfg(feature = "test-hooks")]
pub use endpoint::build_endpoint_with_stream_window;
#[cfg(feature = "netsim")]
pub use endpoint::build_netsim_endpoint;
pub use endpoint::{
    build_endpoint, build_endpoint_on_own_thread, client_endpoint_opts, crypto_provider,
    daemon_endpoint_opts, has_pq_key_exchange, key_exchange, retry_relay_until_online,
    transport_config, EndpointOpts, NetError, DEFAULT_ACK_EVERY, DIRECT_REQUIRED_CLOSE,
    PQ_REQUIRED_CLOSE,
};

/// Two offline loopback endpoints, connected: `(client_side, server_side)`.
/// The endpoints are leaked so the connections stay open for the test.
#[cfg(test)]
pub(crate) async fn loopback_conn_pair() -> (iroh::endpoint::Connection, iroh::endpoint::Connection)
{
    let endpoint = || async {
        let mut opts = EndpointOpts::isolated(iroh::SecretKey::generate());
        opts.bind_addrs = vec!["127.0.0.1:0".parse().unwrap()];
        build_endpoint(opts).await.unwrap()
    };
    let (a, b) = (endpoint().await, endpoint().await);
    let pair = tokio::join!(
        async { a.connect(b.addr(), irsync_proto::ALPN).await.unwrap() },
        async { b.accept().await.unwrap().await.unwrap() },
    );
    std::mem::forget((a, b));
    pair
}
