//! What `pair` and the irsync on the server have in common: the protocols
//! each speaks and the versions of the commands `pair` runs there
//! (ADR-0046 decision 4). Each is a list, so one binary can speak more
//! than one.

/// The versions of the commands `pair` runs on the server (`ssh-info`,
/// `ssh-setup`, the installer's flags) that this build understands,
/// oldest first. Version 1 is the first with `ssh-info`; an irsync
/// without it is older than every version.
pub const SETUP_INTERFACES: &[u32] = &[1];

/// The protocols and command versions one irsync speaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Speaks {
    pub protocols: Vec<u32>,
    pub setup: Vec<u32>,
}

impl Speaks {
    pub fn this_build() -> Speaks {
        Speaks {
            protocols: irsync_proto::PROTOCOL_VERSIONS.to_vec(),
            setup: SETUP_INTERFACES.to_vec(),
        }
    }
}

/// What `pair` can do with the irsync on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// They share a protocol and a command version: pair with it as it is.
    Talk,
    /// The server only speaks older versions: upgrading it would help.
    UpgradeServer,
    /// The server only speaks newer versions: upgrading this client would.
    UpgradeClient,
    /// Neither upgrade is sure to help (the lists interleave, or the
    /// protocols and the command versions point different ways).
    Apart,
}

/// Which way one list lies from the other, when they share nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Shared,
    ServerOlder,
    ServerNewer,
    Mixed,
}

fn side(client: &[u32], server: &[u32]) -> Side {
    if client.iter().any(|v| server.contains(v)) {
        return Side::Shared;
    }
    match (
        client.iter().min(),
        client.iter().max(),
        server.iter().min(),
        server.iter().max(),
    ) {
        (Some(_), Some(_), None, None) => Side::ServerOlder,
        (Some(&cmin), _, _, Some(&smax)) if smax < cmin => Side::ServerOlder,
        (_, Some(&cmax), Some(&smin), _) if smin > cmax => Side::ServerNewer,
        _ => Side::Mixed,
    }
}

/// What to do with the server's irsync, `None` when it is too old to say
/// what it speaks (it counts as older). Sharing a protocol and a command
/// version is enough to pair, an older server included: an upgrade is
/// offered only when there is no other way.
pub fn decide(client: &Speaks, server: Option<&Speaks>) -> Verdict {
    let Some(server) = server else {
        return Verdict::UpgradeServer;
    };
    let sides = [
        side(&client.protocols, &server.protocols),
        side(&client.setup, &server.setup),
    ];
    let apart: Vec<Side> = sides.into_iter().filter(|s| *s != Side::Shared).collect();
    match apart.as_slice() {
        [] => Verdict::Talk,
        s if s.iter().all(|s| *s == Side::ServerOlder) => Verdict::UpgradeServer,
        s if s.iter().all(|s| *s == Side::ServerNewer) => Verdict::UpgradeClient,
        _ => Verdict::Apart,
    }
}

/// What `irsync ssh-info` prints: one `key=value` line each. A reader
/// ignores keys it does not know, so later versions can add some.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Info {
    /// The version, as `--version` prints it after the program name.
    pub version: String,
    pub speaks: Speaks,
    /// This machine has the client role: a client key.
    pub client: bool,
    /// This machine has the daemon role: a daemon key and its daemon set up.
    pub daemon: bool,
    /// A daemon is running here, ours or another irsync's.
    pub running: bool,
    /// The EndpointId of the daemon key, when there is one.
    pub daemon_id: Option<String>,
}

fn yes_no(b: bool) -> &'static str {
    if b {
        "yes"
    } else {
        "no"
    }
}

fn list(v: &[u32]) -> String {
    v.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
}

fn parse_list(key: &str, value: Option<&str>) -> Result<Vec<u32>, String> {
    let value = value.ok_or_else(|| format!("no {key}= line"))?;
    let v = value
        .split(',')
        .map(|n| n.trim().parse::<u32>())
        .collect::<Result<Vec<u32>, _>>()
        .map_err(|_| format!("{key}={value} is not a list of numbers"))?;
    Ok(v)
}

impl Info {
    pub fn to_lines(&self) -> String {
        let id = match &self.daemon_id {
            Some(id) => format!("daemon_id={id}\n"),
            None => String::new(),
        };
        format!(
            "version={}\nprotocols={}\nsetup={}\nclient={}\ndaemon={}\nrunning={}\n{id}",
            self.version,
            list(&self.speaks.protocols),
            list(&self.speaks.setup),
            yes_no(self.client),
            yes_no(self.daemon),
            yes_no(self.running)
        )
    }

    pub fn parse(text: &str) -> Result<Info, String> {
        let get = |key: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
                .map(str::trim)
        };
        let version = get("version").ok_or("no version= line")?.to_string();
        let protocols = parse_list("protocols", get("protocols"))?;
        let setup = parse_list("setup", get("setup"))?;
        let flag = |key: &str| match get(key) {
            Some("yes") => Ok(true),
            Some("no") => Ok(false),
            other => Err(format!("{key}={} is not yes or no", other.unwrap_or(""))),
        };
        Ok(Info {
            version,
            speaks: Speaks { protocols, setup },
            client: flag("client")?,
            daemon: flag("daemon")?,
            running: flag("running")?,
            daemon_id: get("daemon_id")
                .filter(|v| !v.is_empty())
                .map(str::to_owned),
        })
    }
}

/// A question `pair` asks before it changes the server or this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    /// Upgrade the server's irsync to this client's release.
    UpgradeServer,
    /// Upgrade this machine's irsync to the server's release.
    UpgradeClient,
    /// Set up the daemon role on the server (`irsync setup --daemon=yes`).
    DaemonRole,
}

/// What `pair` does on the server before it grants this client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Pair with the irsync there, as it is.
    Pair,
    /// Nothing there: install this client's release.
    Install,
    /// Upgrade the server to this client's release.
    Upgrade,
    /// Run `irsync setup --daemon=yes` there, keeping its client role as
    /// `client` says.
    AddDaemonRole { client: bool },
    /// The daemon role is there but its daemon is not running: run
    /// `irsync setup --daemon=yes` there, which starts it and sets up
    /// nothing new.
    StartDaemon { client: bool },
    /// Upgrade this machine to the server's `version`, then stop: `pair`
    /// never carries on with a binary that was replaced under it.
    UpgradeClient { version: String },
}

/// Why `pair` stops before it changes anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// `--no-ssh-install`, and no irsync there.
    NoIrsync,
    /// `--no-ssh-install`, and the irsync there is too old to talk to.
    NoUpgrade,
    /// The user said no to the offer.
    Declined(Offer),
    /// The offer could not be asked: no terminal, and no `--yes`.
    CannotAsk(Offer),
    /// The two share no protocol or command version, and neither upgrade is
    /// sure to help.
    Apart,
}

/// What `pair` does with the server: `installed` says whether there is
/// an irsync in `~/.local/bin`, `server` what it said it speaks
/// (`None`: nothing there, or too old to say). `answer` asks an [`Offer`]:
/// `Some(yes)`, or `None` when nothing can be asked (no terminal, no
/// `--yes`). `no_install` (`--no-ssh-install`) never installs or upgrades
/// the server; setting up its daemon role and upgrading this machine are
/// not installs there.
pub fn plan(
    client: &Speaks,
    installed: bool,
    server: Option<&Info>,
    no_install: bool,
    answer: &mut dyn FnMut(Offer) -> Option<bool>,
) -> Result<Step, Stop> {
    let mut offer = |o: Offer| match answer(o) {
        Some(true) => Ok(()),
        Some(false) => Err(Stop::Declined(o)),
        None => Err(Stop::CannotAsk(o)),
    };
    if !installed {
        return if no_install {
            Err(Stop::NoIrsync)
        } else {
            Ok(Step::Install)
        };
    }
    match decide(client, server.map(|i| &i.speaks)) {
        Verdict::Talk => {
            // `decide` says Talk only with an answer.
            let info = server.expect("an irsync that talks said what it speaks");
            if info.daemon && info.running {
                Ok(Step::Pair)
            } else if info.daemon {
                Ok(Step::StartDaemon {
                    client: info.client,
                })
            } else {
                offer(Offer::DaemonRole)?;
                Ok(Step::AddDaemonRole {
                    client: info.client,
                })
            }
        }
        Verdict::UpgradeServer if no_install => Err(Stop::NoUpgrade),
        Verdict::UpgradeServer => {
            offer(Offer::UpgradeServer)?;
            Ok(Step::Upgrade)
        }
        Verdict::UpgradeClient => {
            offer(Offer::UpgradeClient)?;
            let info = server.expect("a newer irsync said what it speaks");
            Ok(Step::UpgradeClient {
                version: info.version.clone(),
            })
        }
        Verdict::Apart => Err(Stop::Apart),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speaks(protocols: &[u32], setup: &[u32]) -> Speaks {
        Speaks {
            protocols: protocols.to_vec(),
            setup: setup.to_vec(),
        }
    }

    #[test]
    fn a_shared_protocol_and_interface_talk() {
        let c = speaks(&[14], &[1]);
        assert_eq!(decide(&c, Some(&speaks(&[14], &[1]))), Verdict::Talk);
        // A server that also speaks something newer still talks.
        assert_eq!(decide(&c, Some(&speaks(&[14, 15], &[1, 2]))), Verdict::Talk);
        // An older server that shares a protocol is never upgraded.
        assert_eq!(decide(&speaks(&[14, 15], &[1, 2]), Some(&c)), Verdict::Talk);
    }

    #[test]
    fn an_older_server_without_overlap_is_offered_an_upgrade() {
        let c = speaks(&[15, 16], &[2]);
        assert_eq!(
            decide(&c, Some(&speaks(&[13, 14], &[1]))),
            Verdict::UpgradeServer
        );
    }

    #[test]
    fn a_server_too_old_to_answer_counts_as_older() {
        assert_eq!(decide(&speaks(&[14], &[1]), None), Verdict::UpgradeServer);
    }

    #[test]
    fn a_newer_server_without_overlap_means_upgrading_the_client() {
        let c = speaks(&[13, 14], &[1]);
        assert_eq!(
            decide(&c, Some(&speaks(&[15], &[2]))),
            Verdict::UpgradeClient
        );
    }

    #[test]
    fn interleaved_lists_without_overlap_are_apart() {
        let c = speaks(&[13, 15], &[1]);
        assert_eq!(decide(&c, Some(&speaks(&[14, 16], &[1]))), Verdict::Apart);
    }

    #[test]
    fn a_shared_protocol_without_a_shared_interface_goes_by_the_interface() {
        let c = speaks(&[14], &[2]);
        assert_eq!(
            decide(&c, Some(&speaks(&[14], &[1]))),
            Verdict::UpgradeServer
        );
        assert_eq!(
            decide(&c, Some(&speaks(&[14], &[3]))),
            Verdict::UpgradeClient
        );
    }

    #[test]
    fn protocol_and_interface_pointing_apart_are_apart() {
        // Newer protocols but an older interface: neither upgrade helps for sure.
        let c = speaks(&[14], &[2]);
        assert_eq!(decide(&c, Some(&speaks(&[15], &[1]))), Verdict::Apart);
    }

    #[test]
    fn info_round_trips() {
        let info = Info {
            version: "0.1.0-beta.10".into(),
            speaks: speaks(&[14, 15], &[1]),
            client: false,
            daemon: true,
            running: false,
            daemon_id: Some("abc".into()),
        };
        assert_eq!(Info::parse(&info.to_lines()), Ok(info.clone()));
        let without = Info {
            daemon_id: None,
            ..info.clone()
        };
        assert_eq!(Info::parse(&without.to_lines()), Ok(without.clone()));
        assert!(!without.to_lines().contains("daemon_id"));
        let lines = info.to_lines();
        assert!(lines.starts_with("version=0.1.0-beta.10\n"), "{lines}");
        assert!(lines.contains("\nprotocols=14,15\n"), "{lines}");
        assert!(lines.contains("\nsetup=1\n"), "{lines}");
        assert!(lines.contains("\nclient=no\n"), "{lines}");
        assert!(lines.contains("\ndaemon=yes\n"), "{lines}");
        assert!(lines.contains("\nrunning=no\n"), "{lines}");
        assert!(lines.ends_with("\ndaemon_id=abc\n"), "{lines}");
    }

    #[test]
    fn info_ignores_lines_it_does_not_know() {
        let text = "version=1.2.3\nprotocols=20\nsetup=4\nclient=yes\ndaemon=no\nrunning=no\nfuture=thing\n";
        let info = Info::parse(text).unwrap();
        assert_eq!(info.speaks, speaks(&[20], &[4]));
        assert!(info.client);
        assert!(!info.daemon);
    }

    #[test]
    fn info_missing_or_garbled_is_refused() {
        let ok = "version=1\nprotocols=14\nsetup=1\nclient=no\ndaemon=no\nrunning=no\n";
        assert!(Info::parse(ok).is_ok());
        for bad in [
            ok.replace("protocols=14\n", ""),
            ok.replace("setup=1\n", ""),
            ok.replace("protocols=14", "protocols=x"),
            ok.replace("protocols=14", "protocols="),
            ok.replace("client=no\n", ""),
            ok.replace("daemon=no", "daemon=maybe"),
        ] {
            assert!(Info::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn this_build_speaks_its_protocol() {
        let me = Speaks::this_build();
        assert!(me.protocols.contains(&irsync_proto::PROTOCOL_VERSION));
        assert_eq!(me.setup, SETUP_INTERFACES);
    }
}

#[cfg(test)]
mod plan_tests {
    use super::*;

    fn info(protocols: &[u32], client: bool, daemon: bool) -> Info {
        Info {
            version: "9.9.9".into(),
            speaks: Speaks {
                protocols: protocols.to_vec(),
                setup: SETUP_INTERFACES.to_vec(),
            },
            client,
            daemon,
            running: daemon,
            daemon_id: None,
        }
    }

    fn me() -> Speaks {
        Speaks {
            protocols: vec![14],
            setup: SETUP_INTERFACES.to_vec(),
        }
    }

    /// `plan` with every offer answered `answer`; also returns the offers made.
    fn run(
        installed: bool,
        server: Option<&Info>,
        no_install: bool,
        answer: Option<bool>,
    ) -> (Result<Step, Stop>, Vec<Offer>) {
        let mut asked = Vec::new();
        let r = plan(&me(), installed, server, no_install, &mut |o| {
            asked.push(o);
            answer
        });
        (r, asked)
    }

    #[test]
    fn nothing_there_is_installed_without_a_question() {
        assert_eq!(run(false, None, false, None), (Ok(Step::Install), vec![]));
    }

    #[test]
    fn nothing_there_and_no_install_stops() {
        assert_eq!(
            run(false, None, true, Some(true)),
            (Err(Stop::NoIrsync), vec![])
        );
    }

    #[test]
    fn a_server_that_talks_and_has_a_daemon_is_paired_as_it_is() {
        let i = info(&[14], false, true);
        assert_eq!(run(true, Some(&i), false, None), (Ok(Step::Pair), vec![]));
        // Older, but sharing a protocol: no upgrade is offered.
        let i = info(&[13, 14], false, true);
        assert_eq!(
            run(true, Some(&i), false, Some(true)),
            (Ok(Step::Pair), vec![])
        );
    }

    /// A daemon set up as a service that has stopped is started again,
    /// without a question: nothing new is set up. Also under
    /// --no-ssh-install, which is about installing.
    #[test]
    fn a_stopped_daemon_is_started_without_a_question() {
        let i = Info {
            running: false,
            ..info(&[14], false, true)
        };
        for no_install in [false, true] {
            assert_eq!(
                run(true, Some(&i), no_install, None),
                (Ok(Step::StartDaemon { client: false }), vec![])
            );
        }
    }

    #[test]
    fn a_server_without_the_daemon_role_is_offered_it() {
        let i = info(&[14], true, false);
        assert_eq!(
            run(true, Some(&i), false, Some(true)),
            (
                Ok(Step::AddDaemonRole { client: true }),
                vec![Offer::DaemonRole]
            )
        );
        assert_eq!(
            run(true, Some(&i), false, Some(false)),
            (
                Err(Stop::Declined(Offer::DaemonRole)),
                vec![Offer::DaemonRole]
            )
        );
        assert_eq!(
            run(true, Some(&i), false, None),
            (
                Err(Stop::CannotAsk(Offer::DaemonRole)),
                vec![Offer::DaemonRole]
            )
        );
        // Setting up a role installs nothing, so --no-ssh-install allows it.
        assert_eq!(
            run(true, Some(&i), true, Some(true)).0,
            Ok(Step::AddDaemonRole { client: true })
        );
    }

    #[test]
    fn an_older_server_that_cannot_talk_is_offered_an_upgrade() {
        let i = info(&[12], false, true);
        let up = Offer::UpgradeServer;
        assert_eq!(
            run(true, Some(&i), false, Some(true)),
            (Ok(Step::Upgrade), vec![up])
        );
        assert_eq!(
            run(true, Some(&i), false, Some(false)),
            (Err(Stop::Declined(up)), vec![up])
        );
        assert_eq!(
            run(true, Some(&i), false, None),
            (Err(Stop::CannotAsk(up)), vec![up])
        );
        // Too old to answer at all counts the same.
        assert_eq!(run(true, None, false, Some(true)).0, Ok(Step::Upgrade));
    }

    #[test]
    fn no_install_never_upgrades_the_server() {
        let i = info(&[12], false, true);
        assert_eq!(
            run(true, Some(&i), true, Some(true)),
            (Err(Stop::NoUpgrade), vec![])
        );
        assert_eq!(
            run(true, None, true, Some(true)),
            (Err(Stop::NoUpgrade), vec![])
        );
    }

    #[test]
    fn a_newer_server_that_cannot_talk_offers_to_upgrade_this_machine() {
        let i = info(&[15], false, true);
        let up = Offer::UpgradeClient;
        assert_eq!(
            run(true, Some(&i), false, Some(true)),
            (
                Ok(Step::UpgradeClient {
                    version: "9.9.9".into()
                }),
                vec![up]
            )
        );
        assert_eq!(
            run(true, Some(&i), false, Some(false)),
            (Err(Stop::Declined(up)), vec![up])
        );
        assert_eq!(
            run(true, Some(&i), false, None),
            (Err(Stop::CannotAsk(up)), vec![up])
        );
        // --no-ssh-install is about the server; this machine may still be upgraded.
        assert_eq!(run(true, Some(&i), true, Some(true)).1, vec![up]);
    }

    #[test]
    fn lists_that_interleave_stop_without_a_question() {
        let mut i = info(&[13, 15], false, true);
        i.speaks.setup = SETUP_INTERFACES.to_vec();
        let mine = Speaks {
            protocols: vec![14, 16],
            setup: SETUP_INTERFACES.to_vec(),
        };
        let mut asked = 0;
        let r = plan(&mine, true, Some(&i), false, &mut |_| {
            asked += 1;
            Some(true)
        });
        assert_eq!(r, Err(Stop::Apart));
        assert_eq!(asked, 0);
    }
}
