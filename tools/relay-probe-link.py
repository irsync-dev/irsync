#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Times how long a fresh endpoint takes to reach a relay over a simulated
mobile link (#1168): runs the relay_probe example under named link profiles.

Usage:
  tools/relay-probe-link.sh list
  tools/relay-probe-link.sh run [-n RUNS] [--mode iroh|irsync|both] [--jobs N]
                                [--seed N] [--probe BIN] [--tsv FILE] PROFILE...
  tools/relay-probe-link.sh script [--mode MODE] [--seed N] [--run N] PROFILE
  tools/relay-probe-link.sh summary FILE

list shows the profiles, their numbers and where each number comes from.

run starts the probe RUNS times (default 30) per profile and mode, each time
as a new process in a new network sandbox, so every run is a cold start on a
link that has just been set up. PROFILE "all" means every profile. It prints
one row per run (the profile, the mode, the run, the seed, then the probe's
milliseconds for bind() and for going online, or "never" after 40 s, and how
often irsync asked iroh to look again), then the summary. --tsv also writes
the rows to FILE. --jobs runs that many sandboxes at once (default 4): they
do not share a link, but they do share this machine and n0's relays, so keep
it small.

Both modes of a run get the same seed, and with it the same link: the same
radio wake-up, the same bad spells and blackouts at the same times. --seed
(default 1) changes them all.

script prints the shell script one run would execute in its sandbox, to read
or to try by hand. summary prints the summary of a FILE that --tsv wrote.

What a profile shapes, in both directions unless it says otherwise:
- delay and jitter per direction (netem, with its paretonormal spread);
- the rate, up and down;
- loss in spells: the link is good or bad for a random time each (drawn from
  an exponential spread around the profile's means), with a loss rate for
  each. The spells follow the clock, not the packet count, because the probe
  sends only a handful of packets;
- blackouts, as a handover that goes wrong: every packet lost for a while;
- the radio's wake-up: the first packets wait until the radio is connected
  (a plug below netem, on the way out only);
- UDP dropped on the way out, DNS left alone.

It needs Linux, the probe (cargo build -p irsync --example relay_probe), and
pasta, ip, tc and nft on PATH. No root: pasta gives each run a network
namespace of its own, in which the script may shape the link.

A simulation shows only what was put into it. The profiles' numbers are from
the measurements "list" names where there are any, and chosen where it says
so; none of this replaces a run over a real phone.
"""
import argparse
import concurrent.futures
import dataclasses
import os
import random
import shlex
import shutil
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PROBE = os.path.join(ROOT, "target", "debug", "examples", "relay_probe")
MODES = ("iroh", "irsync")
# The probe gives up after 40 s; the link's events are planned a little past it.
PLAN_S = 45.0
# A run that has not ended by then is stopped and counted as an error.
RUN_TIMEOUT_S = 90

HUANG = ("Huang, 'Performance and Power Characteristics of Cellular Networks', "
         "thesis, University of Michigan 2013 (with the MobiSys 2012 LTE paper)")
NIELSEN = ("Nielsen, Leyva-Mayorga, Popovski, 'Reliability and Error Burst Length "
           "Analysis of Wireless Multi-Connectivity', arXiv:1909.03875")
NETSIM = "the 4g-vehicle profile in crates/irsync-engine/src/net/netsim/profile.rs"
TRAMMELL = "Trammell, Kuehlewind, 'Using UDP for Internet Transport Evolution', arXiv:1612.07816"


@dataclasses.dataclass(frozen=True)
class Profile:
    about: str
    sources: tuple
    delay_ms: int = 0            # per direction
    jitter_ms: int = 0
    down_kbit: tuple = (0, 0)    # lowest and highest; a run draws one; 0: no limit
    up_kbit: tuple = (0, 0)
    good_s: float = 0.0          # mean length of a good spell; 0: no bad spells
    bad_s: float = 0.0
    loss_good: float = 0.0       # percent
    loss_bad: float = 0.0
    blackout_every_s: tuple = (0, 0)
    blackout_ms: tuple = (0, 0)
    wake_ms: tuple = (0, 0)
    block_udp: bool = False

    def shaped(self):
        return self != Profile(self.about, self.sources)


# LTE spells: Nielsen and others sent a packet every 100 ms and fitted a bad
# state entered with p = 0.018 and left with r = 0.26 per packet: good for
# 5.6 s and bad for 0.39 s on average. Their bad state is "later than 38 ms",
# not "lost", so the loss rates in it are ours.
LTE_SPELLS = {"good_s": 5.6, "bad_s": 0.39}

PROFILES = {
    "clean": Profile(
        about="No shaping: the control.",
        sources=()),
    "4g-good": Profile(
        about="LTE with good signal, standing still.",
        sources=(
            f"delay, rate: median LTE round trip 69.5 ms, 12.7 Mbit/s down, 5.6 Mbit/s up ({HUANG}, chapter 4)",
            f"wake-up: 260 ms on the phone; 319, 435 and 558 ms at the quartiles seen from the network ({HUANG}, chapters 4 and 5)",
            f"spells: {NIELSEN}, table I",
            f"loss in a spell: chosen, as in {NETSIM}",
        ),
        delay_ms=30, jitter_ms=8, down_kbit=(12700, 12700), up_kbit=(5600, 5600),
        loss_good=0.2, loss_bad=20, wake_ms=(260, 560), **LTE_SPELLS),
    "4g-vehicle": Profile(
        about="LTE from a moving car or train, as irsync's own fault layer has it.",
        sources=(
            f"delay, jitter, rates, loss rates, blackouts: {NETSIM}; one rate per run, where that profile changes it every 2 to 6 s",
            f"spells: {NIELSEN}, table I",
            f"wake-up: {HUANG}",
        ),
        delay_ms=30, jitter_ms=20, down_kbit=(2000, 30000), up_kbit=(700, 10000),
        loss_good=0.2, loss_bad=20, blackout_every_s=(30, 90), blackout_ms=(200, 2000),
        wake_ms=(260, 560), **LTE_SPELLS),
    "4g-weak": Profile(
        about="LTE with poor signal: a slow uplink, long bad spells, blackouts.",
        sources=(
            "all chosen, as a link clearly worse than 4g-vehicle; no measurement behind it",
        ),
        delay_ms=60, jitter_ms=40, down_kbit=(2000, 2000), up_kbit=(500, 500),
        good_s=3.0, bad_s=1.0, loss_good=1, loss_bad=50,
        blackout_every_s=(20, 60), blackout_ms=(500, 3000), wake_ms=(320, 800)),
    "3g": Profile(
        about="UMTS: long round trips and a radio that takes 2 s to wake.",
        sources=(
            f"delay, rate down: median UMTS round trip 495 ms, about 1 Mbit/s down ({HUANG}, chapter 3)",
            f"wake-up: about 2 s from idle, 1.5 s from the low-power state ({HUANG}, chapter 5)",
            "rate up, jitter, spells and loss: chosen",
        ),
        delay_ms=240, jitter_ms=40, down_kbit=(1000, 1000), up_kbit=(400, 400),
        loss_good=0.5, loss_bad=20, wake_ms=(1500, 2000), **LTE_SPELLS),
    "udp-blocked": Profile(
        about="4g-good behind a network that drops UDP, all but DNS.",
        sources=(
            f"that such networks exist: 2 to 5% of access networks block UDP ({TRAMMELL})",
            "the link: as 4g-good",
        ),
        delay_ms=30, jitter_ms=8, down_kbit=(12700, 12700), up_kbit=(5600, 5600),
        loss_good=0.2, loss_bad=20, wake_ms=(260, 560), block_udp=True, **LTE_SPELLS),
}


def die(message):
    sys.exit(f"relay-probe-link: {message}")


def netem(profile, loss, rate_kbit, seed):
    """The netem arguments of one direction with this loss, in percent."""
    args = []
    if profile.delay_ms:
        args.append(f"delay {profile.delay_ms}ms")
        if profile.jitter_ms:
            args.append(f"{profile.jitter_ms}ms distribution paretonormal")
    args.append(f"loss {loss:g}%")
    if rate_kbit:
        args.append(f"rate {rate_kbit}kbit")
    args.append(f"seed {seed}")
    return " ".join(args)


def plan(profile, seed):
    """What the link does in one run: the rates, the wake-up in ms, and
    (seconds from the start, loss in percent) for every change of the loss."""
    rng = random.Random(seed)
    # The rate is drawn on a log scale: a link is as often at half its best as at twice its worst.
    def rate(lo, hi):
        return 0 if hi == 0 else round(lo * (hi / lo) ** rng.random())
    down, up = rate(*profile.down_kbit), rate(*profile.up_kbit)
    wake = rng.randint(*profile.wake_ms)
    edges = []  # (time, kind, on)
    if profile.good_s and profile.bad_s:
        # Start somewhere in the cycle: bad as often as the link is bad.
        bad = rng.random() < profile.bad_s / (profile.good_s + profile.bad_s)
        if bad:
            edges.append((0.0, "bad", True))
        t = 0.0
        while t < PLAN_S:
            t += rng.expovariate(1 / (profile.bad_s if bad else profile.good_s))
            bad = not bad
            edges.append((t, "bad", bad))
    if profile.blackout_every_s[1]:
        t = rng.uniform(0, profile.blackout_every_s[1])
        while t < PLAN_S:
            length = rng.uniform(*profile.blackout_ms) / 1000
            edges += [(t, "out", True), (t + length, "out", False)]
            t += length + rng.uniform(*profile.blackout_every_s)
    state = {"bad": False, "out": False}
    losses, last = [], None
    for t, kind, on in sorted(e for e in edges if e[0] < PLAN_S):
        state[kind] = on
        loss = 100 if state["out"] else profile.loss_bad if state["bad"] else profile.loss_good
        if loss != last:
            if losses and losses[-1][0] == t:
                losses.pop()
            losses.append((round(t, 3), loss))
            last = loss
    first = losses.pop(0)[1] if losses and losses[0][0] == 0 else profile.loss_good
    return {"down": down, "up": up, "wake": wake, "first": first, "losses": losses}


def sandbox_script(profile, mode, seed, probe):
    """The sh script of one run: shape the link, then run the probe once."""
    run = f"{shlex.quote(probe)} {mode} 1"
    if not profile.shaped():
        return f"exec {run}\n"
    p = plan(profile, seed)
    # Each change of the loss gets seeds of its own: the same seed again
    # would start netem's dice over, and every bad spell would lose the same
    # packets.
    up = lambda loss, n=0: netem(profile, loss, p["up"], seed + 2 * n)
    down = lambda loss, n=0: netem(profile, loss, p["down"], seed + 2 * n + 1)
    lines = [
        "set -e",
        "IF=$(ip -br link | awk '$1 != \"lo\" { print $1; exit }')",
        "# What comes in goes through ifb0, so it can be shaped like what goes out.",
        "ip link add ifb0 type ifb",
        "ip link set ifb0 up",
        "tc qdisc add dev $IF handle ffff: ingress",
        "tc filter add dev $IF parent ffff: matchall action mirred egress redirect dev ifb0",
        f"tc qdisc add dev $IF root handle 1: netem {up(p['first'])}",
        f"tc qdisc add dev ifb0 root handle 1: netem {down(p['first'])}",
    ]
    if profile.block_udp:
        lines += [
            "nft add table inet probe",
            "nft add chain inet probe out '{ type filter hook output priority 0; }'",
            "nft add rule inet probe out udp dport != 53 drop",
        ]
    events = [(t, [f"tc qdisc change dev $IF root handle 1: netem {up(loss, n)}",
                   f"tc qdisc change dev ifb0 root handle 1: netem {down(loss, n)}"])
              for n, (t, loss) in enumerate(p["losses"], 1)]
    if p["wake"]:
        lines += ["# The radio sleeps: what goes out waits below netem until it is awake.",
                  "tc qdisc add dev $IF parent 1:1 handle 10: plug limit 4000000"]
        events.append((p["wake"] / 1000,
                       ["tc qdisc change dev $IF parent 1:1 handle 10: plug release_indefinite"]))
    events.sort(key=lambda e: e[0])
    lines.append("set +e")
    if events:
        lines.append("(")
        at = 0.0
        for t, commands in events:
            lines.append(f"    sleep {t - at:.3f}")
            lines += [f"    {c}" for c in commands]
            at = t
        lines += [") &", "LINK=$!"]
    lines += [run, "CODE=$?"]
    if events:
        lines.append("kill $LINK 2>/dev/null")
    lines.append("exit $CODE")
    return "\n".join(lines) + "\n"


def run_seed(seed, name, run):
    """The seed of a run: the same for both modes."""
    return random.Random(f"{seed}/{name}/{run}").randrange(1, 2**31)


def one_run(name, mode, run, seed, probe):
    """Runs the probe once in a sandbox; the row, or the error as text."""
    script = sandbox_script(PROFILES[name], mode, seed, probe)
    try:
        done = subprocess.run(["pasta", "--config-net", "--", "sh", "-c", script],
                              capture_output=True, text=True, timeout=RUN_TIMEOUT_S)
    except subprocess.TimeoutExpired:
        return f"{name} {mode} run {run}: still running after {RUN_TIMEOUT_S} s"
    rows = [line.split("\t") for line in done.stdout.splitlines() if line.startswith(mode + "\t")]
    if done.returncode != 0 or len(rows) != 1 or len(rows[0]) != 5:
        return (f"{name} {mode} run {run}: exit {done.returncode}\n"
                f"{done.stdout}{done.stderr}".rstrip())
    _, _, bind, online, retries = rows[0]
    return [name, mode, str(run), str(seed), bind, online, retries]


def summary(rows):
    """The table of rows (as one_run returns them), as text."""
    groups = {}
    for name, mode, _run, _seed, _bind, online, retries in rows:
        groups.setdefault((name, mode), []).append((online, int(retries)))
    head = ["profile", "mode", "runs", "<3 s", "3-5 s", "5-20 s", ">=20 s", "never",
            "median", "p90", "retried"]
    table = [head]
    for (name, mode), runs in groups.items():
        times = sorted(float("inf") if o == "never" else int(o) / 1000 for o, _ in runs)
        count = lambda lo, hi: sum(1 for t in times if lo <= t < hi)
        show = lambda t: "never" if t == float("inf") else f"{t:.1f} s"
        at = lambda q: show(times[min(len(times) - 1, int(len(times) * q))])
        table.append([name, mode, str(len(times)), str(count(0, 3)), str(count(3, 5)),
                      str(count(5, 20)), str(count(20, float("inf"))),
                      str(times.count(float("inf"))), at(0.5), at(0.9),
                      str(sum(1 for _, r in runs if r > 0))])
    widths = [max(len(row[i]) for row in table) for i in range(len(head))]
    return "\n".join("  ".join(cell.ljust(w) if i < 2 else cell.rjust(w)
                               for i, (cell, w) in enumerate(zip(row, widths))).rstrip()
                     for row in table)


def cmd_list(_args):
    for name, p in PROFILES.items():
        print(f"{name}: {p.about}")
        if p.shaped():
            rate = lambda r: f"{r[0]}" if r[0] == r[1] else f"{r[0]} to {r[1]}"
            print(f"  delay {p.delay_ms} ms, jitter {p.jitter_ms} ms per direction; "
                  f"{rate(p.down_kbit)} kbit/s down, {rate(p.up_kbit)} kbit/s up")
            print(f"  loss {p.loss_good:g}% for {p.good_s:g} s, then {p.loss_bad:g}% for "
                  f"{p.bad_s:g} s, on average")
            if p.blackout_every_s[1]:
                print(f"  a blackout of {p.blackout_ms[0]} to {p.blackout_ms[1]} ms every "
                      f"{p.blackout_every_s[0]} to {p.blackout_every_s[1]} s")
            print(f"  radio wake-up {p.wake_ms[0]} to {p.wake_ms[1]} ms"
                  + ("; UDP dropped, all but DNS" if p.block_udp else ""))
        for source in p.sources:
            print(f"  - {source}")


def profiles_of(names):
    if "all" in names:
        return list(PROFILES)
    for name in names:
        if name not in PROFILES:
            die(f"no profile {name}: one of {', '.join(PROFILES)}, or all")
    return names


def modes_of(mode):
    return list(MODES) if mode == "both" else [mode]


def cmd_script(args):
    (name,) = profiles_of([args.profile])
    seed = run_seed(args.seed, name, args.run)
    for mode in modes_of(args.mode):
        sys.stdout.write(sandbox_script(PROFILES[name], mode, seed, args.probe))


def cmd_run(args):
    if sys.platform != "linux":
        die("run needs Linux: it shapes the link with tc in a network namespace")
    for tool in ("pasta", "ip", "tc", "nft"):
        if shutil.which(tool) is None:
            die(f"needs {tool} on PATH")
    if not os.access(args.probe, os.X_OK):
        die(f"no probe at {args.probe}: cargo build -p irsync --example relay_probe")
    if args.runs < 1 or args.jobs < 1:
        die("-n and --jobs must be 1 or more")
    todo = [(name, mode, run, run_seed(args.seed, name, run), args.probe)
            for name in profiles_of(args.profile)
            for run in range(1, args.runs + 1)
            for mode in modes_of(args.mode)]
    rows, errors = [], []
    out = open(args.tsv, "w", encoding="utf-8") if args.tsv else None
    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        for result in pool.map(lambda job: one_run(*job), todo):
            if isinstance(result, str):
                errors.append(result)
                print(result, file=sys.stderr)
                if not rows:
                    pool.shutdown(cancel_futures=True)
                    die("the first run failed: stopping")
                continue
            rows.append(result)
            line = "\t".join(result)
            print(line, flush=True)
            if out:
                out.write(line + "\n")
                out.flush()
    if out:
        out.close()
    print()
    print(summary(rows))
    if errors:
        die(f"{len(errors)} of {len(todo)} runs failed and are not in the summary")


def cmd_summary(args):
    with open(args.file, encoding="utf-8") as f:
        rows = [line.rstrip("\n").split("\t") for line in f if line.strip()]
    for row in rows:
        if len(row) != 7:
            die(f"{args.file}: not a file that run --tsv wrote: {row}")
    print(summary(rows))


def main():
    parser = argparse.ArgumentParser(
        prog="relay-probe-link", description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("list").set_defaults(run_command=cmd_list)
    run = sub.add_parser("run")
    run.add_argument("-n", dest="runs", type=int, default=30)
    run.add_argument("--jobs", type=int, default=4)
    run.add_argument("--tsv")
    run.add_argument("profile", nargs="+")
    run.set_defaults(run_command=cmd_run)
    script = sub.add_parser("script")
    script.add_argument("--run", type=int, default=1)
    script.add_argument("profile")
    script.set_defaults(run_command=cmd_script)
    for p in (run, script):
        p.add_argument("--mode", choices=MODES + ("both",), default="both")
        p.add_argument("--seed", type=int, default=1)
        p.add_argument("--probe", default=PROBE)
    show = sub.add_parser("summary")
    show.add_argument("file")
    show.set_defaults(run_command=cmd_summary)
    args = parser.parse_args()
    args.run_command(args)


if __name__ == "__main__":
    main()
