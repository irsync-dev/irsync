//! Reaching the daemon on this machine, as the admin client `web-admin`:
//! its id from its key, its address from its `daemon.addr`, read for
//! each call, so a daemon that restarted on another port is still found.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;

use anyhow::Context;
use irsync_client::admin::{run_remote, RemoteOutcome, RemoteRequest};
use irsync_engine::config::settings::Settings;
use irsync_engine::net::addr::HostPort;
use irsync_engine::options::SyncOptions;

/// Where to dial the daemon whose `daemon.addr` lists `addrs`: the
/// loopback address on each port first, then the addresses themselves.
pub fn dial_addrs(addrs: &[SocketAddr]) -> Vec<SocketAddr> {
    let mut out: Vec<SocketAddr> = Vec::new();
    for a in addrs {
        let lo = match a.ip() {
            IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::LOCALHOST),
        };
        let lo = SocketAddr::new(lo, a.port());
        if !out.contains(&lo) {
            out.push(lo);
        }
    }
    for a in addrs {
        if !out.contains(a) {
            out.push(*a);
        }
    }
    out
}

/// As [`ask_here`], on a thread of its own: the client's dial is not
/// `Send`, and a handler's future must be.
pub async fn ask(
    config: &Path,
    settings: &Settings,
    req: RemoteRequest,
) -> anyhow::Result<RemoteOutcome> {
    let (config, settings) = (config.to_path_buf(), settings.clone());
    let rt = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || rt.block_on(ask_here(&config, &settings, req)))
        .await
        .context("asking the daemon")?
}

/// Asks the daemon of `settings` (config file `config`) `req`.
async fn ask_here(
    config: &Path,
    settings: &Settings,
    req: RemoteRequest,
) -> anyhow::Result<RemoteOutcome> {
    let daemon = irsync_engine::identity::read_public(&settings.daemon.identity, "")
        .with_context(|| format!("the daemon's key {}", settings.daemon.identity.display()))?
        .id;
    let info = irsync_daemon::daemon_addr::read(&settings.state_dir).with_context(|| {
        format!(
            "the daemon is not running: no {}",
            irsync_daemon::daemon_addr::path(&settings.state_dir).display()
        )
    })?;
    let addrs = dial_addrs(&info.addrs);
    if addrs.is_empty() {
        anyhow::bail!("the daemon names no address it can be reached at");
    }
    let opts = SyncOptions {
        config: Some(config.to_path_buf()),
        identity: Some(settings.web_admin.identity.clone()),
        addresses: addrs.into_iter().map(HostPort::Ip).collect(),
        ..SyncOptions::default()
    };
    let c = irsync_client::connect(&daemon.to_string(), &opts, &|_| {}).await?;
    let answer = run_remote(&c, req).await;
    c.endpoint.close().await;
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_comes_first_then_the_addresses() {
        let a: SocketAddr = "192.0.2.5:4000".parse().unwrap();
        let b: SocketAddr = "[2001:db8::5]:4001".parse().unwrap();
        let lo: SocketAddr = "127.0.0.1:4000".parse().unwrap();
        assert_eq!(
            dial_addrs(&[a, b, lo]),
            vec![lo, "[::1]:4001".parse().unwrap(), a, b]
        );
    }
}
