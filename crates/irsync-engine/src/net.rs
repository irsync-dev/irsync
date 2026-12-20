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
    build_endpoint, client_endpoint_opts, crypto_provider, daemon_endpoint_opts,
    has_pq_key_exchange, key_exchange, transport_config, EndpointOpts, NetError, DEFAULT_ACK_EVERY,
    DIRECT_REQUIRED_CLOSE, PQ_REQUIRED_CLOSE,
};
