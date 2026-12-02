//! Which end of a connection a process is: the client dials, the daemon
//! answers. Whether it sends or receives file data is its
//! [`Role`](crate::telemetry::Role), a separate thing.

/// Which end of the connection this process is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Client,
    Daemon,
}

impl Side {
    /// `client` or `daemon`, as logs, metrics and `IRSYNC_NETSIM` write it.
    pub fn label(self) -> &'static str {
        match self {
            Side::Client => "client",
            Side::Daemon => "daemon",
        }
    }
}
