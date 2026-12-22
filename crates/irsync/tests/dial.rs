//! A dial's settings: the command line, then the server's table, then
//! `[defaults]`, then the built-in default, and the endpoint they make.

use iroh::SecretKey;
use irsync_engine::config::dial::{Dial, DialFlags, DEFAULT_DIRECT_TIMEOUT};
use irsync_engine::config::servers::ServerEntry;
use irsync_engine::config::settings::{Congestion, Defaults, PqKeyExchange, Relay};
use irsync_engine::net::client_endpoint_opts;
use std::time::Duration;

/// A server entry that sets nothing but its id.
fn server() -> ServerEntry {
    ServerEntry {
        endpoint_id: SecretKey::from_bytes(&[1; 32]).public(),
        relay: None,
        congestion: None,
        ack_every: None,
        pq_key_exchange: None,
        address: Vec::new(),
        parallel: None,
        reconnect: None,
        direct_timeout: None,
        dial_retries: None,
        dht: None,
        dns: None,
        mdns: None,
        ssh: None,
        ssh_aliases: Vec::new(),
    }
}

fn resolve(flags: &DialFlags, s: Option<&ServerEntry>, d: &Defaults) -> Dial {
    Dial::resolve(flags, s, d).unwrap()
}

fn url(s: &str) -> url::Url {
    s.parse().unwrap()
}

#[test]
fn nothing_set_is_the_built_in_default() {
    let d = resolve(&DialFlags::default(), None, &Defaults::default());
    assert_eq!(d, Dial::default());
    assert_eq!(d.parallel, 256);
    assert_eq!(d.reconnect, Duration::from_secs(86400));
    assert_eq!(d.dial_retries, 4);
    assert!(d.ssh_install && d.dht && d.dns && d.mdns);
    assert_eq!(d.relay, Relay::Connect);
    assert_eq!(d.congestion, Congestion::Bbr);
    assert_eq!(d.ack_every, 10);
    assert_eq!(d.pq_key_exchange, PqKeyExchange::Prefer);
    assert_eq!(d.idle_timeout, Duration::ZERO);
    assert_eq!(d.direct_timeout, DEFAULT_DIRECT_TIMEOUT);
    assert_eq!(DEFAULT_DIRECT_TIMEOUT, Duration::from_secs(15));
}

#[test]
fn direct_timeout_takes_flag_then_server_then_defaults() {
    let secs = Duration::from_secs;
    let defaults = Defaults {
        direct_timeout: Some(secs(20)),
        ..Defaults::default()
    };
    let entry = ServerEntry {
        direct_timeout: Some(secs(10)),
        ..server()
    };
    let flags = DialFlags {
        direct_timeout: Some(secs(5)),
        ..DialFlags::default()
    };
    assert_eq!(
        resolve(&flags, Some(&entry), &defaults).direct_timeout,
        secs(5)
    );
    let none = DialFlags::default();
    assert_eq!(
        resolve(&none, Some(&entry), &defaults).direct_timeout,
        secs(10)
    );
    assert_eq!(
        resolve(&none, Some(&server()), &defaults).direct_timeout,
        secs(20)
    );
    assert_eq!(resolve(&none, None, &defaults).direct_timeout, secs(20));
    assert_eq!(
        resolve(&none, Some(&server()), &Defaults::default()).direct_timeout,
        DEFAULT_DIRECT_TIMEOUT
    );
}

/// `--idle-timeout` over `[defaults]`; a server table has no such key.
#[test]
fn idle_timeout_is_the_flag_then_the_defaults() {
    let defaults = Defaults {
        idle_timeout: Some(Duration::from_secs(30)),
        ..Defaults::default()
    };
    let d = resolve(&DialFlags::default(), Some(&server()), &defaults);
    assert_eq!(d.idle_timeout, Duration::from_secs(30));
    let flags = DialFlags {
        idle_timeout: Some(Duration::ZERO),
        ..DialFlags::default()
    };
    assert_eq!(
        resolve(&flags, None, &defaults).idle_timeout,
        Duration::ZERO
    );
}

/// Each key: the flag over the server over `[defaults]`.
#[test]
fn the_flag_then_the_server_then_the_defaults_decide() {
    let defaults = Defaults {
        parallel: Some(2),
        reconnect: Some(Duration::from_secs(2)),
        dial_retries: Some(2),
        dht: Some(false),
        dns: Some(false),
        mdns: Some(false),
        congestion: Some(Congestion::Cubic),
        ack_every: Some(20),
        pq_key_exchange: Some(PqKeyExchange::Require),
        ..Defaults::default()
    };
    let d = resolve(&DialFlags::default(), None, &defaults);
    assert_eq!(
        (d.parallel, d.reconnect.as_secs(), d.dial_retries),
        (2, 2, 2)
    );
    assert!(!d.dht && !d.dns && !d.mdns);
    assert_eq!(d.congestion, Congestion::Cubic);
    assert_eq!(d.ack_every, 20);
    assert_eq!(d.pq_key_exchange, PqKeyExchange::Require);

    let s = ServerEntry {
        parallel: Some(3),
        reconnect: Some(Duration::from_secs(3)),
        dial_retries: Some(3),
        dht: Some(true),
        dns: Some(true),
        mdns: Some(true),
        congestion: Some(Congestion::Bbr),
        ack_every: Some(1),
        pq_key_exchange: Some(PqKeyExchange::Prefer),
        ..server()
    };
    let d = resolve(&DialFlags::default(), Some(&s), &defaults);
    assert_eq!(
        (d.parallel, d.reconnect.as_secs(), d.dial_retries),
        (3, 3, 3)
    );
    assert!(d.dht && d.dns && d.mdns);
    assert_eq!(d.congestion, Congestion::Bbr);
    assert_eq!(d.pq_key_exchange, PqKeyExchange::Prefer);

    let flags = DialFlags {
        parallel: Some(4),
        reconnect: Some(Duration::from_secs(4)),
        dial_retries: Some(4),
        no_dht: true,
        pq_key_exchange: Some(PqKeyExchange::Require),
        ..DialFlags::default()
    };
    let d = resolve(&flags, Some(&s), &defaults);
    assert_eq!(
        (d.parallel, d.reconnect.as_secs(), d.dial_retries),
        (4, 4, 4)
    );
    assert!(!d.dht && d.dns && d.mdns);
    assert_eq!(d.pq_key_exchange, PqKeyExchange::Require);

    let flags = DialFlags {
        no_dns: true,
        no_mdns: true,
        ..DialFlags::default()
    };
    let d = resolve(&flags, Some(&s), &defaults);
    assert!(d.dht && !d.dns && !d.mdns);
}

#[test]
fn ssh_install_comes_from_the_defaults() {
    let off = Defaults {
        ssh_install: Some(false),
        ..Defaults::default()
    };
    assert!(!resolve(&DialFlags::default(), None, &off).ssh_install);
}

/// One `relay` key: the flag, then the server's, then `[defaults]`'s,
/// whatever each says.
#[test]
fn the_first_relay_that_is_set_decides() {
    let r = |s: &str| s.parse::<Relay>().unwrap();
    let relay = |flag: Option<&str>, entry: Option<&str>, defaults: Option<&str>| {
        let flags = DialFlags {
            relay: flag.map(r),
            ..DialFlags::default()
        };
        let s = ServerEntry {
            relay: entry.map(r),
            ..server()
        };
        let d = Defaults {
            relay: defaults.map(r),
            ..Defaults::default()
        };
        resolve(&flags, Some(&s), &d).relay
    };
    assert_eq!(relay(None, None, None), Relay::Connect);
    assert_eq!(relay(None, None, Some("disabled")), Relay::Disabled);
    // A server's URL wins over [defaults]' "disabled", and its "disabled"
    // over [defaults]' URL.
    assert_eq!(
        relay(None, Some("https://s.example"), Some("disabled")),
        r("https://s.example")
    );
    assert_eq!(
        relay(None, Some("disabled"), Some("https://d.example")),
        Relay::Disabled
    );
    assert_eq!(
        relay(None, Some("connect"), Some("disabled")),
        Relay::Connect
    );
    // The flag wins over both, either way round.
    assert_eq!(
        relay(Some("https://c.example"), Some("disabled"), None),
        r("https://c.example")
    );
    assert_eq!(
        relay(Some("disabled"), Some("https://s.example"), None),
        Relay::Disabled
    );
    // Relays off: the lookups stay.
    let flags = DialFlags {
        relay: Some(Relay::Disabled),
        ..DialFlags::default()
    };
    let d = resolve(&flags, None, &Defaults::default());
    assert!(d.dht && d.dns && d.mdns);
}

#[test]
fn addresses_make_the_endpoint_isolated() {
    let s = ServerEntry {
        address: vec!["127.0.0.1:1".parse().unwrap()],
        dht: Some(true),
        ..server()
    };
    let cubic = Defaults {
        congestion: Some(Congestion::Cubic),
        ..Defaults::default()
    };
    let d = resolve(&DialFlags::default(), Some(&s), &cubic);
    assert_eq!(d.address, s.address);
    let o = client_endpoint_opts(SecretKey::generate(), &d);
    assert_eq!(o.relay, Relay::Disabled);
    assert!(!o.dht && !o.dns && !o.mdns && !o.portmap && !o.publish);
    assert_eq!(o.congestion, Congestion::Cubic);
    // --address replaces the server's list.
    let flags = DialFlags {
        address: vec!["localhost:2".parse().unwrap()],
        ..DialFlags::default()
    };
    assert_eq!(resolve(&flags, Some(&s), &cubic).address, flags.address);
    // --relay with the server's addresses is refused.
    let flags = DialFlags {
        relay: Some(Relay::Url(url("https://c.example"))),
        ..DialFlags::default()
    };
    let e = Dial::resolve(&flags, Some(&s), &cubic).unwrap_err();
    assert!(e.contains("--relay"), "{e}");
}

#[test]
fn without_addresses_the_endpoint_follows_the_dial() {
    let d = Dial {
        dht: false,
        relay: Relay::Url(url("https://c.example")),
        ..Dial::default()
    };
    let o = client_endpoint_opts(SecretKey::generate(), &d);
    assert_eq!(o.relay, d.relay);
    assert!(!o.dht && o.dns && o.mdns && o.portmap && !o.publish);
    assert_eq!(o.congestion, Congestion::Bbr);
}

/// A server `irsync pair` saved is dialled once, unless a dial_retries is
/// set: the flag, the server's or `[defaults]`'s.
#[test]
fn a_paired_server_is_dialled_once_unless_dial_retries_is_set() {
    let mut paired = ServerEntry {
        ssh: Some("me@nas".into()),
        ..server()
    };
    let none = Defaults::default();
    let d = resolve(&DialFlags::default(), Some(&paired), &none);
    assert_eq!(d.dial_retries, 0);
    let flags = DialFlags {
        dial_retries: Some(5),
        ..DialFlags::default()
    };
    assert_eq!(resolve(&flags, Some(&paired), &none).dial_retries, 5);
    let two = Defaults {
        dial_retries: Some(2),
        ..Defaults::default()
    };
    assert_eq!(
        resolve(&DialFlags::default(), Some(&paired), &two).dial_retries,
        2
    );
    paired.dial_retries = Some(3);
    assert_eq!(
        resolve(&DialFlags::default(), Some(&paired), &two).dial_retries,
        3
    );
}
