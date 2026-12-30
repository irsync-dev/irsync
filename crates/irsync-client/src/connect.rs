//! Reaching a server: the configuration, the client identity and the
//! endpoint a sync, a listing or `remote` dials from.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context};
use iroh::{EndpointAddr, EndpointId, RelayUrl, TransportAddr};

use irsync_engine::config::clients::Clients;
use irsync_engine::config::dial::{Dial, DialFlags};
use irsync_engine::config::file::Config;
use irsync_engine::config::paths::{state_dir, Paths};
use irsync_engine::config::servers::{ServerEntry, Servers};
use irsync_engine::config::settings::{PqKeyExchange, Relay, Settings};
use irsync_engine::identity::{
    load_existing, parse_endpoint_id, IdentityError, KeyRole, PassphraseSource,
};
use irsync_engine::net::relay_guard::guard_for;
use irsync_engine::net::{build_endpoint, client_endpoint_opts};
use irsync_engine::options::SyncOptions;
use irsync_engine::session::reconnect::{
    dial_once, never_reached, ReconnectOpts, PAIRED_FIRST_DIAL,
};

/// The saved server whose `ssh` value is `typed`, when `typed` is neither
/// a server or client name nor an id: a saved server may have been set up
/// by this very ssh destination (an address, say). Then it is that server.
pub fn saved_by_ssh(
    servers: &Servers,
    clients: &Clients,
    typed: &str,
) -> anyhow::Result<Option<String>> {
    if servers.get(typed).is_some()
        || clients.get(typed).is_some()
        || parse_endpoint_id(typed).is_ok()
    {
        return Ok(None);
    }
    match servers.by_ssh(typed) {
        Ok(name) => Ok(name.map(str::to_string)),
        Err(names) => bail!(
            "{typed} is the ssh destination of several saved servers with \
             different ids ({}); name one of them, or change an `ssh` \
             value in {}",
            names.join(", "),
            servers.path.display()
        ),
    }
}

/// The daemon's EndpointId: a server's name, else the host string itself
/// must be an EndpointId. `clients` is only for the message about a name
/// that is a client's and no server's.
pub(crate) fn resolve_target(
    servers: &Servers,
    clients: &Clients,
    host: &str,
) -> anyhow::Result<EndpointId> {
    if let Some(entry) = servers.get(host) {
        return Ok(entry.endpoint_id);
    }
    if clients.get(host).is_some() {
        bail!(
            "{host} is saved in {} as a client only: it has no endpoint_id to dial",
            servers.path.display()
        );
    }
    parse_endpoint_id(host).map_err(|_| {
        let missing = if servers.path.exists() {
            ""
        } else {
            "; no such file"
        };
        anyhow::anyhow!(
            "{host:?} is not a server in {} and not an EndpointId{missing}",
            servers.path.display()
        )
    })
}

/// A client endpoint ready to dial `host`, plus what the session setup
/// still needs from the configuration.
pub struct Connected {
    pub endpoint: iroh::Endpoint,
    pub target: EndpointAddr,
    pub host_entry: Option<ServerEntry>,
    /// The settings of the dial, decided.
    pub dial: Dial,
    /// The saved name `host_entry` is under: the host as typed, or the
    /// name a first run saved it as.
    pub name: Option<String>,
    /// `opts` with `parallel` and `state_dir` filled in from the config.
    pub opts: SyncOptions,
}

impl Connected {
    /// The name of a server `irsync pair` saved (one with an `ssh` value).
    pub fn paired(&self) -> Option<&str> {
        self.host_entry
            .as_ref()
            .filter(|h| h.ssh.is_some())
            .and(self.name.as_deref())
    }

    /// The bound on each dial before the daemon has answered: see
    /// [`first_dial_for`].
    pub(crate) fn first_dial(&self) -> Option<std::time::Duration> {
        first_dial_limit(first_dial_for(self.paired().is_some(), &self.dial))
    }

    /// A server that never answered, explained: [`never_reached`], and
    /// when the client looked for it on its own relay alone, where else it
    /// could be.
    pub fn never_reached(&self, err: anyhow::Error) -> anyhow::Error {
        let err = never_reached(err, self.paired());
        match own_relay_only(&self.dial) {
            Some(url) => anyhow::anyhow!("{err:#}; {}", not_on_own_relay(url)),
            None => err,
        }
    }

    /// How a session or a one-request exchange with this server dials and
    /// redials, from the dial's settings.
    pub(crate) fn reconnect_opts(&self) -> ReconnectOpts {
        ReconnectOpts {
            max: self.dial.reconnect,
            dial_retries: self.dial.dial_retries,
            first_dial_timeout: self.first_dial(),
            require_pq: self.dial.pq_key_exchange == PqKeyExchange::Require,
            // Direct addresses mean no relay at all: nothing to guard.
            relay_guard: if self.dial.address.is_empty() {
                guard_for(&self.dial.relay, self.dial.direct_timeout)
            } else {
                None
            },
            ..ReconnectOpts::default()
        }
    }
}

/// Resolves `host`, the direct addresses, the client identity and the
/// endpoint, the same way for a sync, a listing and `remote`. `say`
/// prints a line for the user (above a live progress block).
pub async fn connect(
    host: &str,
    opts: &SyncOptions,
    say: &(dyn Fn(&str) + Sync),
) -> anyhow::Result<Connected> {
    let paths = Paths::resolve(opts.config.as_deref());
    let config = Config::load(&paths)?;
    let pass = PassphraseSource::from_env(
        opts.passphrase_file.clone(),
        config.settings.unsafe_config_allowed,
    );
    // An address that is the `ssh` value of a saved server finds that
    // server: no ssh is needed for that.
    let by_ssh = saved_by_ssh(&config.servers, &config.clients, host)?;
    if let Some(name) = &by_ssh {
        say(&format!("irsync: {host} is saved as {name}"));
    }
    let host = by_ssh.as_deref().unwrap_or(host);
    // A sync never sets a server up: it says how to.
    if config.servers.get(host).is_none() && parse_endpoint_id(host).is_err() {
        if config.clients.get(host).is_some() {
            bail!(irsync_engine::session::reconnect::client_only(host));
        }
        bail!(irsync_engine::session::reconnect::not_paired(
            host,
            &paths.config
        ));
    }
    let Config {
        settings,
        servers,
        clients,
        ..
    } = config;
    let host_entry = servers.get(host).cloned();
    let target = resolve_target(&servers, &clients, host)?;
    let mut opts = opts.clone();
    opts.state_dir = Some(settings.state_dir.clone());
    // Before anything is dialled, generated or created: a sync with no
    // place for its index stops here.
    irsync_engine::config::paths::require_state_dir(&client_state_dir(&opts))?;
    let dial = Dial::resolve(&dial_flags(&opts)?, host_entry.as_ref(), &settings.defaults)
        .map_err(anyhow::Error::msg)?;
    opts.parallel = Some(dial.parallel);
    opts.idle_timeout = Some(dial.idle_timeout).filter(|t| !t.is_zero());
    opts.direct_timeout = Some(dial.direct_timeout);
    // Any direct address means isolated mode: dial those and nothing else.
    // Resolved before the identity is loaded so a bad address never prompts
    // for a passphrase.
    let addresses = &dial.address;
    let mut resolved = Vec::new();
    for entry in addresses {
        let addrs = entry
            .resolve()
            .await
            .with_context(|| format!("resolving address {entry}"))?;
        if addrs.is_empty() {
            bail!("address {entry} resolved to no addresses");
        }
        resolved.extend(addrs);
    }
    let secret = load_client_key(&opts, &settings, &pass)?;
    if !addresses.is_empty() {
        tracing::info!(
            addresses = ?resolved,
            "isolated mode: dialling directly, relay and lookups off"
        );
    }
    let mut endpoint_opts = client_endpoint_opts(secret, &dial);
    if !addresses.is_empty() {
        // Bound to every interface, the client would offer the daemon all
        // of them for extra paths; bound to the source of the dial, only
        // that one.
        endpoint_opts.bind_addrs = irsync_engine::net::addr::source_binds(&resolved);
        tracing::debug!(binds = ?endpoint_opts.bind_addrs, "isolated mode: binding");
    } else if irsync_engine::platform::wildcard_send_is_slow() {
        // Bound to all addresses only, the client would send slowly to a
        // server on a local network (#1106). Those sockets stay for every
        // other server and for a change of network.
        endpoint_opts.subnet_binds = irsync_engine::net::addr::subnet_binds();
        tracing::debug!(binds = ?endpoint_opts.subnet_binds, "also binding");
    }
    let endpoint = build_endpoint(endpoint_opts).await?;
    // Direct addresses replace everything; else a relay of the client's
    // own goes along with the lookups: a daemon on it needs none (#1272).
    let target = if addresses.is_empty() {
        EndpointAddr::from_parts(target, relay_hint(&dial.relay))
    } else {
        EndpointAddr::from_parts(target, dial_addrs(resolved)?)
    };
    Ok(Connected {
        endpoint,
        target,
        name: host_entry.is_some().then(|| host.to_string()),
        host_entry,
        dial,
        opts,
    })
}

/// Where to look for the daemon besides the lookups: the client's own
/// relay, when it has one. iroh tries it and runs the lookups as well, so
/// a daemon on another relay is still found (by a lookup that is on).
fn relay_hint(relay: &Relay) -> Vec<TransportAddr> {
    match relay {
        Relay::Url(url) => vec![TransportAddr::Relay(RelayUrl::from(url.clone()))],
        _ => Vec::new(),
    }
}

/// The client's own relay when it is the only place the client looks for
/// the daemon: no direct address, and neither the DHT nor n0's DNS
/// service. (mDNS reaches the local network only.)
fn own_relay_only(dial: &Dial) -> Option<&str> {
    match &dial.relay {
        Relay::Url(url) if dial.address.is_empty() && !dial.dht && !dial.dns => Some(url.as_str()),
        _ => None,
    }
}

/// How long each dial waits when the client looks for the daemon on its
/// own relay alone ([`own_relay_only`]). A daemon there answers within a
/// second or two, but one that is not there never does: the relay drops
/// what is sent to an endpoint it does not know and tells the sender
/// nothing, so without this bound each dial would wait for iroh's
/// handshake timeout, about 30 s (#1285).
pub const OWN_RELAY_FIRST_DIAL: std::time::Duration = std::time::Duration::from_secs(10);

/// The bound on each dial before the daemon has answered, the shortest
/// that applies: [`PAIRED_FIRST_DIAL`] for a `paired` server,
/// [`OWN_RELAY_FIRST_DIAL`] when the own relay is the only place looked;
/// else none (iroh's own).
fn first_dial_for(paired: bool, dial: &Dial) -> Option<std::time::Duration> {
    [
        paired.then_some(PAIRED_FIRST_DIAL),
        own_relay_only(dial).map(|_| OWN_RELAY_FIRST_DIAL),
    ]
    .into_iter()
    .flatten()
    .min()
}

/// Why a daemon may not have answered on the client's own relay.
fn not_on_own_relay(url: &str) -> String {
    format!(
        "with the DHT and DNS lookups off, this client looks for the daemon on \
         its relay {url} only. If the daemon uses another relay, set its relay \
         to {url} too, turn a lookup on (dht or dns), or dial it with --address"
    )
}

/// What the command line says about a dial.
fn dial_flags(opts: &SyncOptions) -> anyhow::Result<DialFlags> {
    Ok(DialFlags {
        parallel: opts.parallel,
        reconnect: opts.reconnect,
        dial_retries: opts.dial_retries,
        relay: opts.relay.clone(),
        no_dht: opts.no_dht,
        no_dns: opts.no_dns,
        no_mdns: opts.no_mdns,
        pq_key_exchange: opts.pq_key_exchange,
        idle_timeout: opts.idle_timeout,
        direct_timeout: opts.direct_timeout,
        address: opts.addresses.clone(),
    })
}

/// The bound on each dial until the server has answered once: `usual`
/// (`None`: iroh's own handshake timeout, about 60 s). A test-hooks build
/// takes `IRSYNC_TEST_DIAL_SECS` seconds instead, when that is set, so a
/// test of a host that does not answer need not wait the real time out.
fn first_dial_limit(usual: Option<std::time::Duration>) -> Option<std::time::Duration> {
    #[cfg(feature = "test-hooks")]
    if let Some(secs) = std::env::var("IRSYNC_TEST_DIAL_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
    {
        return Some(std::time::Duration::from_secs(secs));
    }
    usual
}

/// The client identity for a sync, with a stderr notice when it was generated.
fn load_client_key(
    opts: &SyncOptions,
    settings: &Settings,
    pass: &PassphraseSource,
) -> anyhow::Result<iroh::SecretKey> {
    client_key(opts.identity.as_deref(), settings, pass)
}

/// As `load_client_key`, for the identity file named on the command line.
pub fn client_key(
    explicit: Option<&Path>,
    settings: &Settings,
    pass: &PassphraseSource,
) -> anyhow::Result<iroh::SecretKey> {
    client_identity(explicit, settings, pass)
}

/// The transport addresses to dial: the fault layer's custom ones when it is on.
fn dial_addrs(resolved: Vec<std::net::SocketAddr>) -> anyhow::Result<Vec<TransportAddr>> {
    #[cfg(feature = "netsim")]
    if irsync_engine::net::netsim::active()?.is_some() {
        return resolved
            .into_iter()
            .map(|a| match a {
                std::net::SocketAddr::V4(v4) => Ok(TransportAddr::Custom(
                    irsync_engine::net::netsim::custom_addr(v4),
                )),
                std::net::SocketAddr::V6(_) => bail!("netsim dials IPv4 addresses only, got {a}"),
            })
            .collect();
    }
    Ok(resolved.into_iter().map(TransportAddr::Ip).collect())
}

/// A throwaway state directory a listing swaps in for the configured one.
static CLIENT_STATE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// The client's state directory: a listing's throwaway one, else the
/// config's `state_dir`, else the default.
pub(super) fn client_state_dir(opts: &SyncOptions) -> PathBuf {
    CLIENT_STATE
        .get()
        .or(opts.state_dir.as_ref())
        .cloned()
        .unwrap_or_else(state_dir)
}

/// Swaps in `dir` for the configured state directory for the rest of the
/// process: a listing keeps its index in a throwaway one.
pub fn use_state_dir(dir: PathBuf) {
    let _ = CLIENT_STATE.set(dir);
}

/// The client identity: `explicit` (`--identity`), else the config's
/// `identity`, else the default key. A missing key is an error that says
/// how to make one; none is made here.
pub fn client_identity(
    explicit: Option<&std::path::Path>,
    settings: &irsync_engine::config::settings::Settings,
    pass: &PassphraseSource,
) -> anyhow::Result<iroh::SecretKey> {
    let path = explicit.unwrap_or(settings.identity.as_path());
    match load_existing(path, pass, KeyRole::Client) {
        // The error names the path already.
        Err(e @ (IdentityError::NoKey { .. } | IdentityError::NoKeyWithPassphraseFile(_))) => {
            Err(e.into())
        }
        r => r.with_context(|| format!("loading identity {}", path.display())),
    }
}

/// Dials the daemon of `c` once, bounded as a first dial is, and checks the
/// post-quantum key exchange when it is required. For the one-shot exchanges
/// (a listing, `remote`); the caller closes the connection.
pub async fn dial(c: &Connected) -> anyhow::Result<iroh::endpoint::Connection> {
    let conn = dial_once(&c.endpoint, &c.target, c.first_dial())
        .await
        .map_err(|msg| c.never_reached(anyhow::anyhow!(msg)))?;
    irsync_engine::session::reconnect::check_pq_key_exchange(
        &conn,
        c.dial.pq_key_exchange == PqKeyExchange::Require,
        &c.target.id,
    )?;
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name saved as a client only cannot be dialled. A sync stops before
    /// this and names `irsync pair`, so this is the error for a config that
    /// changed in between.
    #[test]
    fn a_client_only_host_is_no_target() {
        let key = |n: u8| iroh::SecretKey::from_bytes(&[n; 32]).public();
        let path = Path::new("/c/irsync.toml");
        let text = format!(
            "[clients.phone]\nclient_id = \"{}\"\n\
             [servers.box]\nendpoint_id = \"{}\"\n[clients.box]\nclient_id = \"{}\"\n",
            key(1),
            key(2),
            key(3)
        );
        let Config {
            servers, clients, ..
        } = Config::parse(&text, path).unwrap();
        let target = |host: &str| resolve_target(&servers, &clients, host);
        let e = target("phone").unwrap_err().to_string();
        assert_eq!(
            e,
            "phone is saved in /c/irsync.toml as a client only: it has no endpoint_id to dial"
        );
        // The daemon's id is the one dialled, not the client's.
        assert_eq!(target("box").unwrap(), key(2));
        assert_eq!(target(&key(4).to_string()).unwrap(), key(4));
        assert!(target("nobody").is_err());
    }

    /// The client's own relay goes along with the lookups; n0's relays and
    /// none at all add nothing (#1272).
    #[test]
    fn own_relay_is_where_the_daemon_is_looked_for_too() {
        let own: Relay = "https://relay.example/".parse().unwrap();
        let url: RelayUrl = "https://relay.example/".parse().unwrap();
        assert_eq!(relay_hint(&own), vec![TransportAddr::Relay(url)]);
        for r in [Relay::Connect, Relay::Transfer, Relay::Disabled] {
            assert!(relay_hint(&r).is_empty(), "{r}");
        }
    }

    /// The hint about another relay comes only when the own relay was the
    /// only place looked: no DHT, no DNS, no direct address.
    #[test]
    fn own_relay_only_without_dht_dns_or_address() {
        let own = Dial {
            relay: "https://relay.example".parse().unwrap(),
            dht: false,
            dns: false,
            mdns: false,
            ..Dial::default()
        };
        assert_eq!(own_relay_only(&own), Some("https://relay.example/"));
        let msg = not_on_own_relay("https://relay.example/");
        assert!(msg.contains("relay https://relay.example/ only"), "{msg}");
        assert!(own_relay_only(&Dial {
            dht: true,
            ..own.clone()
        })
        .is_none());
        assert!(own_relay_only(&Dial {
            dns: true,
            ..own.clone()
        })
        .is_none());
        // mDNS finds the local network only: the hint still applies.
        assert!(own_relay_only(&Dial {
            mdns: true,
            ..own.clone()
        })
        .is_some());
        let connect = Dial {
            relay: Relay::Connect,
            ..own.clone()
        };
        assert!(own_relay_only(&connect).is_none());
        let direct = Dial {
            address: vec!["127.0.0.1:4433".parse().unwrap()],
            ..own
        };
        assert!(own_relay_only(&direct).is_none());
    }

    /// A dial that can only find the daemon on the own relay is bounded,
    /// paired or not; other dials keep their usual bound (#1285).
    #[test]
    fn a_dial_to_the_own_relay_alone_is_bounded() {
        let own = Dial {
            relay: "https://relay.example".parse().unwrap(),
            dht: false,
            dns: false,
            ..Dial::default()
        };
        assert_eq!(first_dial_for(false, &own), Some(OWN_RELAY_FIRST_DIAL));
        assert_eq!(first_dial_for(true, &own), Some(OWN_RELAY_FIRST_DIAL));
        let looked_up = Dial { dht: true, ..own };
        assert_eq!(first_dial_for(false, &looked_up), None);
        assert_eq!(first_dial_for(true, &looked_up), Some(PAIRED_FIRST_DIAL));
        assert!(OWN_RELAY_FIRST_DIAL < PAIRED_FIRST_DIAL);
    }
}
