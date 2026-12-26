//! `irsync.toml`: client and daemon settings.

use super::{expand_tilde_with, paths, ConfigError};
use crate::net::addr::HostPort;
use irsync_proto::config as pb;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use url::Url;

/// An enum key of the config file: its values as the file spells them
/// and as the message numbers them. [`spelled!`] writes each spelling
/// once; the reader, the writer and `irsync config set` all go through it.
pub trait Spelled: Copy + std::str::FromStr<Err = String> {
    /// The value as the file spells it.
    fn as_str(self) -> &'static str;
    /// The value as the message holds it.
    fn to_message(self) -> i32;
    /// A value of the message; an error for a number no value has.
    fn from_message(n: i32) -> Result<Self, String>;

    /// The value of the message, if set.
    fn from_optional(n: Option<i32>) -> Result<Option<Self>, String> {
        n.map(Self::from_message).transpose()
    }
}

/// `"a or b"`, `"a, b or c"`: the spellings a value may take.
fn alternatives(spellings: &[&str]) -> String {
    match spellings {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    }
}

/// Implements [`Spelled`] and `FromStr` for `$T`, whose message enum is
/// `pb::$pb` with variants of the same names; `$key` names the key in
/// errors.
macro_rules! spelled {
    ($T:ident, $pb:ident, $key:literal, $($V:ident => $s:literal),+ $(,)?) => {
        impl Spelled for $T {
            fn as_str(self) -> &'static str {
                match self {
                    $($T::$V => $s),+
                }
            }

            fn to_message(self) -> i32 {
                (match self {
                    $($T::$V => pb::$pb::$V),+
                }) as i32
            }

            fn from_message(n: i32) -> Result<$T, String> {
                match pb::$pb::try_from(n) {
                    $(Ok(pb::$pb::$V) => Ok($T::$V),)+
                    _ => Err(format!(concat!($key, ": unknown value {}"), n)),
                }
            }
        }

        impl std::str::FromStr for $T {
            type Err = String;
            fn from_str(s: &str) -> Result<$T, String> {
                match s {
                    $($s => Ok($T::$V),)+
                    _ => Err(format!("{s:?}: expected {}", alternatives(&[$($s),+]))),
                }
            }
        }
    };
}

/// Which relay servers an endpoint uses: `relay` in `[daemon]`,
/// `[defaults]` and a server's table, and `--relay`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Relay {
    /// n0's public relays, to connect only: a sync session that ends up
    /// on a relay is closed.
    #[default]
    Connect,
    /// n0's public relays, for the sync as well.
    Transfer,
    /// No relay: direct connections only. The lookups stay on.
    Disabled,
    /// A self-hosted relay.
    Url(Url),
}

/// The refusal for the old spelling `default`.
pub const RELAY_DEFAULT_RENAMED: &str = "relay \"default\" was renamed: use \"connect\" (n0's relays to connect, syncs only over a direct path) or \"transfer\" (syncs may also run over n0's relays)";

impl Relay {
    /// Whether a sync session must stay off n0's relays: true for
    /// `Connect`, and for a URL (any relay but n0's is allowed).
    pub fn guarded(&self) -> bool {
        matches!(self, Relay::Connect | Relay::Url(_))
    }
}

impl std::fmt::Display for Relay {
    /// As the file spells it.
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Relay::Connect => f.write_str("connect"),
            Relay::Transfer => f.write_str("transfer"),
            Relay::Disabled => f.write_str("disabled"),
            Relay::Url(u) => f.write_str(u.as_str()),
        }
    }
}

impl std::str::FromStr for Relay {
    type Err = String;
    fn from_str(s: &str) -> Result<Relay, String> {
        match s {
            "connect" => Ok(Relay::Connect),
            "transfer" => Ok(Relay::Transfer),
            "default" => Err(RELAY_DEFAULT_RENAMED.to_string()),
            "disabled" => Ok(Relay::Disabled),
            _ => Url::parse(s)
                .map(Relay::Url)
                .map_err(|e| format!("{s:?}: expected connect, transfer, disabled or a URL ({e})")),
        }
    }
}

/// A relay of the message, if set.
pub(crate) fn relay_from(s: Option<&str>) -> Result<Option<Relay>, String> {
    s.map(str::parse).transpose()
}

/// The congestion controller of the side that sends: the client's for a
/// push, the daemon's for a pull. BBR keeps the bottleneck's queue short
/// and copes with random loss (mobile links); Cubic fills the queue but
/// keeps a link busy when the reverse path delays acknowledgements, e.g.
/// an upload beside a saturated download (see decision 5 of
/// `docs/adr/ADR-0024-performance-and-durability-defaults.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Congestion {
    #[default]
    Bbr,
    Cubic,
}

spelled!(Congestion, Congestion, "congestion", Bbr => "bbr", Cubic => "cubic");

/// Whether a connection must have used the post-quantum hybrid key
/// exchange (`X25519MLKEM768`). Every endpoint offers it first either way;
/// this says what happens when the other side does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PqKeyExchange {
    /// Use the hybrid when the other side offers it, a classical key
    /// exchange otherwise.
    #[default]
    Prefer,
    /// Refuse a connection that did not get the hybrid.
    Require,
}

spelled!(PqKeyExchange, PqKeyExchange, "pq_key_exchange", Prefer => "prefer", Require => "require");

/// Which ciphers the daemon accepts from clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Ciphers {
    /// Every TLS 1.3 cipher; the client's order decides.
    #[default]
    All,
    /// ChaCha20-Poly1305, for a CPU without AES instructions, where AES is
    /// slow. AES-128-GCM stays on the list, after it: QUIC needs it for the
    /// first packets of every connection. Every irsync client lists
    /// ChaCha20 before it.
    Chacha20,
}

spelled!(Ciphers, Ciphers, "ciphers", All => "all", Chacha20 => "chacha20");

/// How clients may find the daemon: `dht`, `dns` and `mdns` in
/// `[daemon]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discovery {
    pub dht: bool,
    pub dns: bool,
    pub mdns: bool,
}

impl Default for Discovery {
    fn default() -> Self {
        Discovery {
            dht: true,
            dns: true,
            mdns: true,
        }
    }
}

/// The message for a `parallel` of 0, which could send nothing; `None`
/// for any other.
pub(crate) fn parallel_problem(n: u32) -> Option<&'static str> {
    (n == 0).then_some("parallel must be at least 1")
}

/// The message for an `ack_every` of 0, which means nothing; `None` for
/// any other.
pub(crate) fn ack_every_problem(n: u32) -> Option<&'static str> {
    (n == 0).then_some("ack_every must be at least 1")
}

/// The message for a `listen` with two addresses of one family, or
/// `None` when it has at most one of each.
pub(crate) fn listen_problem(listen: &[HostPort]) -> Option<&'static str> {
    let (mut v4, mut v6) = (0, 0);
    for entry in listen {
        match entry {
            HostPort::Ip(a) if a.is_ipv4() => v4 += 1,
            HostPort::Ip(_) => v6 += 1,
            HostPort::Name { .. } => {}
        }
    }
    (v4 > 1 || v6 > 1).then_some("at most one IPv4 and one IPv6 listen address")
}

/// Resolves `listen` to the sockets to bind: each entry contributes the
/// first IPv4 and the first IPv6 address it yields; two entries landing in
/// one family is an error naming both.
pub async fn listen_sockets(listen: &[HostPort]) -> anyhow::Result<Vec<SocketAddr>> {
    use anyhow::{anyhow, Context};
    let mut out: Vec<(SocketAddr, &HostPort)> = Vec::new();
    for entry in listen {
        let resolved = entry
            .resolve()
            .await
            .with_context(|| format!("resolving listen address {entry}"))?;
        if resolved.is_empty() {
            return Err(anyhow!("listen address {entry} resolved to no addresses"));
        }
        let mut taken = [false, false];
        for addr in resolved {
            let fam = usize::from(addr.is_ipv6());
            if taken[fam] {
                continue;
            }
            taken[fam] = true;
            if let Some((_, prev)) = out.iter().find(|(a, _)| a.is_ipv6() == addr.is_ipv6()) {
                let family = if addr.is_ipv6() { "IPv6" } else { "IPv4" };
                return Err(anyhow!(
                    "listen: {entry} and {prev} are both {family}; at most one per family"
                ));
            }
            out.push((addr, entry));
        }
    }
    Ok(out.into_iter().map(|(a, _)| a).collect())
}

/// A debug HTTP address: `IP:PORT`, or a bare port on `127.0.0.1`.
pub fn parse_debug_addr(s: &str) -> Result<SocketAddr, String> {
    if let Ok(port) = s.parse::<u16>() {
        return Ok(SocketAddr::from(([127, 0, 0, 1], port)));
    }
    s.parse()
        .map_err(|_| format!("bad debug address {s:?}: expected PORT or IP:PORT"))
}

/// The size at which the daemon's `--log-file` moves to `FILE.1` when the
/// config names none: 10 MiB.
pub const DEFAULT_LOG_SIZE: u64 = 10 << 20;

/// The smallest log size: a few hundred lines, so a log is never all but
/// empty right after it moved.
pub const MIN_LOG_SIZE: u64 = 64 << 10;

/// A log size: a whole number, then a unit or none. No unit is bytes;
/// `K`, `M`, `G` and `KiB`, `MiB`, `GiB` are powers of 1024, `KB`, `MB`,
/// `GB` powers of 1000, in any case. At least [`MIN_LOG_SIZE`].
pub fn parse_log_size(s: &str) -> Result<u64, String> {
    let bad = || format!("bad log size {s:?}: expected a size such as 10MiB, at least 64KiB");
    let lower = s.trim().to_ascii_lowercase();
    let split = lower
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(lower.len());
    let (num, unit) = lower.split_at(split);
    let n: u64 = num.parse().map_err(|_| bad())?;
    let mult: u64 = match unit {
        "" | "b" => 1,
        "k" | "kib" => 1 << 10,
        "m" | "mib" => 1 << 20,
        "g" | "gib" => 1 << 30,
        "kb" => 1_000,
        "mb" => 1_000_000,
        "gb" => 1_000_000_000,
        _ => return Err(bad()),
    };
    match n.checked_mul(mult) {
        Some(size) if size >= MIN_LOG_SIZE => Ok(size),
        _ => Err(bad()),
    }
}

/// `size` as [`parse_log_size`] reads it: in the largest of `GiB`, `MiB`
/// and `KiB` that it is a whole number of, else in bytes.
pub fn format_log_size(size: u64) -> String {
    for (unit, shift) in [("GiB", 30), ("MiB", 20), ("KiB", 10)] {
        if size >= 1 << shift && size.is_multiple_of(1 << shift) {
            return format!("{}{unit}", size >> shift);
        }
    }
    size.to_string()
}

/// `[defaults]` as the file says it, but for `identity` (see
/// [`Settings::identity`]): a key left out is `None`. A dial decides
/// each from here, the command line and the server's table in
/// [`super::dial::Dial::resolve`], which also holds the built-in
/// defaults.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Defaults {
    pub parallel: Option<u32>,
    pub reconnect: Option<Duration>,
    /// Retries for a server that has not answered yet.
    pub dial_retries: Option<u32>,
    /// Set the server up over ssh by copying irsync there. `false` is
    /// `--no-ssh-install` for every run.
    pub ssh_install: Option<bool>,
    pub relay: Option<Relay>,
    pub dht: Option<bool>,
    pub dns: Option<bool>,
    pub mdns: Option<bool>,
    /// For pushes.
    pub congestion: Option<Congestion>,
    /// Packets per acknowledgement asked of the daemon.
    pub ack_every: Option<u32>,
    pub pq_key_exchange: Option<PqKeyExchange>,
    /// Drop a connection idle this long; zero: never.
    pub idle_timeout: Option<Duration>,
    /// How long a sync waits for a direct path under `connect` or a URL.
    pub direct_timeout: Option<Duration>,
}

/// How long an interrupted session and its partial files are kept: the
/// daemon's default `dormant_session_timeout`, and the age `irsync gc`
/// collects at on a client.
pub const DORMANT_SESSION_TIMEOUT: Duration = Duration::from_secs(7 * 86400);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonSettings {
    pub identity: PathBuf,
    pub idle_timeout: Duration,
    /// How long a sync waits for a direct path before it is closed, when
    /// the relay is `connect` or a URL.
    pub direct_timeout: Duration,
    pub dormant_session_timeout: Duration,
    /// How many dormant sessions one key may leave in an export; the oldest
    /// goes when there are more. Zero: no limit.
    pub max_dormant_sessions_per_key: u32,
    pub listen: Vec<HostPort>,
    pub portmap: bool,
    pub relay: Relay,
    /// For pulls.
    pub congestion: Congestion,
    /// `require`: close a connection that did not get the hybrid key
    /// exchange. For the whole daemon; read at every connection, so a
    /// reload applies.
    pub pq_key_exchange: PqKeyExchange,
    pub ciphers: Ciphers,
    pub discovery: Discovery,
    /// The debug HTTP port's address (see [`parse_debug_addr`]); off when unset.
    pub debug_addr: Option<SocketAddr>,
    /// Let a client with the `all_paths` right reach any path (and create
    /// auto exports for them): `allow_all_paths`.
    pub allow_all_paths: bool,
    /// Let the daemon run as root (see `irsync daemon`'s refusal).
    pub allow_root: bool,
    /// The size at which `--log-file` moves to `FILE.1`; read at start.
    pub log_size: u64,
    /// The folders the admin folder picker may look into, as written:
    /// absolute, or under `~`, the daemon's home (ADR-0059). Empty: none.
    pub browse_roots: Vec<PathBuf>,
    /// `browse_roots` is in the file. When it is not, a container starts
    /// the picker at its mounts from outside instead (#1199).
    pub browse_roots_set: bool,
}

/// How OTLP export talks to the collector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OtlpProtocol {
    Grpc,
    Http,
}

impl OtlpProtocol {
    /// The protocol when neither the config file nor the environment
    /// names one.
    pub const DEFAULT: OtlpProtocol = OtlpProtocol::Http;
}

spelled!(OtlpProtocol, OtlpProtocol, "otlp_protocol", Grpc => "grpc", Http => "http");

/// `[web_admin]`: the web admin of this machine's daemon (ADR-0059).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebAdminSettings {
    /// Its key, `identity`: `irsync id add web-admin` or `irsync setup
    /// --web-admin=yes` makes it, beside the config by default.
    pub identity: PathBuf,
    /// Where it serves the page, `listen`.
    pub listen: SocketAddr,
    /// HTTPS, `tls`; plain HTTP only on a loopback address.
    pub tls: bool,
    /// Its certificate and the certificate's private key, in PEM:
    /// `irsync setup --web-admin=yes` makes a self-signed one when they
    /// are missing.
    pub cert: PathBuf,
    pub cert_key: PathBuf,
}

/// Where the web admin serves the page when `[web_admin] listen` is unset.
pub const DEFAULT_WEB_LISTEN: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 8443);

/// The web admin's address: `IP:PORT`, or a bare port on every address.
pub fn parse_web_listen(s: &str) -> Result<SocketAddr, String> {
    if let Ok(port) = s.parse::<u16>() {
        return Ok(SocketAddr::new(DEFAULT_WEB_LISTEN.ip(), port));
    }
    s.parse()
        .map_err(|_| format!("bad web admin address {s:?}: expected PORT or IP:PORT"))
}

impl Default for WebAdminSettings {
    fn default() -> Self {
        let dir = paths::config_dir();
        WebAdminSettings {
            identity: paths::beside_config(&dir, "web_admin_ed25519"),
            listen: DEFAULT_WEB_LISTEN,
            tls: true,
            cert: paths::beside_config(&dir, "web_admin_cert.pem"),
            cert_key: paths::beside_config(&dir, "web_admin_cert_key.pem"),
        }
    }
}

/// `[telemetry]`: OTLP export, for either side.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TelemetrySettings {
    pub otlp_endpoint: Option<Url>,
    pub otlp_protocol: Option<OtlpProtocol>,
}

impl Default for DaemonSettings {
    fn default() -> Self {
        DaemonSettings {
            identity: paths::beside_config(&paths::config_dir(), "daemon_ed25519"),
            idle_timeout: crate::session::engine::DAEMON_IDLE_TIMEOUT,
            direct_timeout: super::dial::DEFAULT_DIRECT_TIMEOUT,
            dormant_session_timeout: DORMANT_SESSION_TIMEOUT,
            max_dormant_sessions_per_key: 25,
            listen: Vec::new(),
            portmap: true,
            relay: Relay::Connect,
            congestion: Congestion::Bbr,
            pq_key_exchange: PqKeyExchange::Prefer,
            ciphers: Ciphers::All,
            discovery: Discovery::default(),
            debug_addr: None,
            allow_all_paths: true,
            allow_root: false,
            log_size: DEFAULT_LOG_SIZE,
            browse_roots: vec![PathBuf::from("~")],
            browse_roots_set: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// True: the config file, a private key and a passphrase file are used
    /// even when other users can read or change them, or own them.
    pub unsafe_config_allowed: bool,
    /// The client identity, `[defaults] identity`: the key to load. It is
    /// never made on the way; `irsync id add` makes it.
    pub identity: PathBuf,
    pub state_dir: PathBuf,
    /// How many files and directories irsync opens at once below a root,
    /// for a sync or the daemon; 0: no limit. See [`crate::fs::opens`].
    pub concurrent_opens: u32,
    /// `[defaults]`: this machine's defaults for dialling a server.
    pub defaults: Defaults,
    pub daemon: DaemonSettings,
    pub telemetry: TelemetrySettings,
    pub web_admin: WebAdminSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            unsafe_config_allowed: false,
            identity: paths::identity(),
            state_dir: paths::state_dir(),
            concurrent_opens: crate::fs::opens::default_concurrent_opens(),
            defaults: Defaults::default(),
            daemon: DaemonSettings::default(),
            telemetry: TelemetrySettings::default(),
            web_admin: WebAdminSettings::default(),
        }
    }
}

/// A duration of the message, if set.
pub(crate) fn duration_from(d: Option<&prost_types::Duration>) -> Result<Option<Duration>, String> {
    d.map(|d| Duration::try_from(*d).map_err(|e| format!("bad duration: {e}")))
        .transpose()
}

/// A URL of the message, if set; the message the reader gives for a bad one.
pub(crate) fn url_from(s: Option<&str>) -> Result<Option<Url>, String> {
    s.map(|s| Url::parse(s).map_err(|e| format!("{e}: {s:?}")))
        .transpose()
}

/// An address array of the message.
pub(crate) fn addresses_from(entries: &[pb::Entry]) -> Result<Vec<HostPort>, String> {
    entries
        .iter()
        .map(|e| e.value.parse::<HostPort>().map_err(|e| e.to_string()))
        .collect()
}

impl Defaults {
    fn from_message(c: &pb::Defaults) -> Result<Defaults, String> {
        if let Some(problem) = c.parallel.and_then(parallel_problem) {
            return Err(problem.to_string());
        }
        if let Some(problem) = c.ack_every.and_then(ack_every_problem) {
            return Err(problem.to_string());
        }
        Ok(Defaults {
            parallel: c.parallel,
            reconnect: duration_from(c.reconnect.as_ref())?,
            dial_retries: c.dial_retries,
            dht: c.dht,
            dns: c.dns,
            ssh_install: c.ssh_install,
            mdns: c.mdns,
            relay: relay_from(c.relay.as_deref())?,
            congestion: Congestion::from_optional(c.congestion)?,
            ack_every: c.ack_every,
            pq_key_exchange: PqKeyExchange::from_optional(c.pq_key_exchange)?,
            idle_timeout: duration_from(c.idle_timeout.as_ref())?,
            direct_timeout: duration_from(c.direct_timeout.as_ref())?,
        })
    }
}

/// One `browse_roots` entry: absolute, or `~` and what follows it.
fn browse_root(value: &str) -> Result<PathBuf, String> {
    let home = value == "~"
        || value
            .strip_prefix('~')
            .and_then(|r| r.bytes().next())
            .is_some_and(|b| crate::platform::Platform::CURRENT.is_separator(b));
    if home || Path::new(value).is_absolute() {
        Ok(PathBuf::from(value))
    } else {
        Err(format!(
            "browse_roots: {value:?} must be an absolute path or start with ~"
        ))
    }
}

impl DaemonSettings {
    fn from_message(d: &pb::Daemon) -> Result<DaemonSettings, String> {
        let defaults = DaemonSettings::default();
        let listen = addresses_from(&d.listen)?;
        if let Some(problem) = listen_problem(&listen) {
            return Err(problem.to_string());
        }
        let discovery = Discovery {
            dht: d.dht.unwrap_or(defaults.discovery.dht),
            dns: d.dns.unwrap_or(defaults.discovery.dns),
            mdns: d.mdns.unwrap_or(defaults.discovery.mdns),
        };
        Ok(DaemonSettings {
            identity: d.identity.as_ref().map_or(defaults.identity, PathBuf::from),
            idle_timeout: duration_from(d.idle_timeout.as_ref())?.unwrap_or(defaults.idle_timeout),
            direct_timeout: duration_from(d.direct_timeout.as_ref())?
                .unwrap_or(defaults.direct_timeout),
            dormant_session_timeout: duration_from(d.dormant_session_timeout.as_ref())?
                .unwrap_or(defaults.dormant_session_timeout),
            max_dormant_sessions_per_key: d
                .max_dormant_sessions_per_key
                .unwrap_or(defaults.max_dormant_sessions_per_key),
            listen,
            portmap: d.portmap.unwrap_or(defaults.portmap),
            relay: relay_from(d.relay.as_deref())?.unwrap_or(defaults.relay),
            congestion: Congestion::from_optional(d.congestion)?.unwrap_or(defaults.congestion),
            pq_key_exchange: PqKeyExchange::from_optional(d.pq_key_exchange)?
                .unwrap_or(defaults.pq_key_exchange),
            ciphers: Ciphers::from_optional(d.ciphers)?.unwrap_or(defaults.ciphers),
            discovery,
            debug_addr: d.debug_addr.as_deref().map(parse_debug_addr).transpose()?,
            allow_all_paths: d.allow_all_paths.unwrap_or(defaults.allow_all_paths),
            allow_root: d.allow_root.unwrap_or(defaults.allow_root),
            browse_roots: if d.browse_roots_set {
                d.browse_roots
                    .iter()
                    .map(|e| browse_root(&e.value))
                    .collect::<Result<_, _>>()?
            } else {
                defaults.browse_roots
            },
            browse_roots_set: d.browse_roots_set,
            log_size: d
                .log_size
                .as_deref()
                .map(parse_log_size)
                .transpose()?
                .unwrap_or(defaults.log_size),
        })
    }
}

impl TelemetrySettings {
    fn from_message(t: &pb::Telemetry) -> Result<TelemetrySettings, String> {
        Ok(TelemetrySettings {
            otlp_endpoint: url_from(t.otlp_endpoint.as_deref())?,
            otlp_protocol: OtlpProtocol::from_optional(t.otlp_protocol)?,
        })
    }
}

impl Settings {
    /// The settings the message holds: the defaults for what it leaves
    /// unset, and `~` expanded in paths. `path` is the file named in
    /// errors.
    pub fn from_message(msg: &pb::Config, path: &Path) -> Result<Settings, ConfigError> {
        let in_table = |table: &'static str| {
            move |message: String| super::file_error(path, format!("[{table}]: {message}"))
        };
        let defaults = Settings::default();
        let mut settings = Settings {
            unsafe_config_allowed: msg.unsafe_config_allowed.unwrap_or(false),
            identity: msg
                .defaults
                .as_ref()
                .and_then(|d| d.identity.as_ref())
                .map_or(defaults.identity, PathBuf::from),
            state_dir: msg
                .state_dir
                .as_ref()
                .map_or(defaults.state_dir, PathBuf::from),
            concurrent_opens: msg.concurrent_opens.unwrap_or(defaults.concurrent_opens),
            defaults: msg
                .defaults
                .as_ref()
                .map(Defaults::from_message)
                .transpose()
                .map_err(in_table("defaults"))?
                .unwrap_or_default(),
            daemon: msg
                .daemon
                .as_ref()
                .map(DaemonSettings::from_message)
                .transpose()
                .map_err(in_table("daemon"))?
                .unwrap_or_default(),
            telemetry: msg
                .telemetry
                .as_ref()
                .map(TelemetrySettings::from_message)
                .transpose()
                .map_err(in_table("telemetry"))?
                .unwrap_or_default(),
            web_admin: {
                let w = msg.web_admin.clone().unwrap_or_default();
                let d = defaults.web_admin;
                WebAdminSettings {
                    identity: w.identity.map_or(d.identity, PathBuf::from),
                    listen: w
                        .listen
                        .as_deref()
                        .map(parse_web_listen)
                        .transpose()
                        .map_err(in_table("web_admin"))?
                        .unwrap_or(d.listen),
                    tls: w.tls.unwrap_or(d.tls),
                    cert: w.cert.map_or(d.cert, PathBuf::from),
                    cert_key: w.cert_key.map_or(d.cert_key, PathBuf::from),
                }
            },
        };
        let home = paths::home_dir();
        for (key, p) in [
            ("[defaults] identity", &mut settings.identity),
            ("state_dir", &mut settings.state_dir),
            ("[daemon] identity", &mut settings.daemon.identity),
            ("[web_admin] identity", &mut settings.web_admin.identity),
            ("[web_admin] cert", &mut settings.web_admin.cert),
            ("[web_admin] cert_key", &mut settings.web_admin.cert_key),
        ] {
            let written = p.to_string_lossy().into_owned();
            let expanded = expand_tilde_with(&written, home.as_deref())
                .ok_or_else(|| super::file_error(path, super::no_home_for(key, &written)))?;
            // As this system means it (on Unix the path as written).
            *p = crate::platform::local_path(&expanded);
        }
        Ok(settings)
    }

    /// The settings of a merged document (see [`super::file::Config`]).
    pub fn parse(text: &str, path: &Path) -> Result<Settings, ConfigError> {
        super::file::Config::parse(text, path).map(|c| c.settings)
    }
}

#[cfg(test)]
mod log_size_tests {
    use super::{format_log_size, parse_log_size};

    #[test]
    fn a_log_size_reads_back_as_written() {
        for (size, text) in [
            (10 << 20, "10MiB"),
            (64 << 10, "64KiB"),
            (1 << 30, "1GiB"),
            (100_000, "100000"),
        ] {
            assert_eq!(format_log_size(size), text);
            assert_eq!(parse_log_size(text), Ok(size));
        }
    }
}

#[cfg(test)]
mod relay_tests {
    use super::*;

    #[test]
    fn default_is_renamed_and_guarding_follows_the_value() {
        assert_eq!(
            "default".parse::<Relay>(),
            Err(RELAY_DEFAULT_RENAMED.to_string())
        );
        assert_eq!("connect".parse::<Relay>(), Ok(Relay::Connect));
        assert_eq!("transfer".parse::<Relay>(), Ok(Relay::Transfer));
        assert_eq!(Relay::default(), Relay::Connect);
        assert!(Relay::Connect.guarded());
        assert!(Relay::Url("https://r.example/".parse().unwrap()).guarded());
        assert!(!Relay::Transfer.guarded());
        assert!(!Relay::Disabled.guarded());
    }
}
