#!/usr/bin/env bash
# A repeatable benchmark of a push over a real link: irsync against
# rsync over ssh and tar|nc, on the same tree, to the same place.
#
# Usage:
#   tools/bench-link.sh init [--ssh DEST] [--port N] SOURCE HOST DEST
#   tools/bench-link.sh rsync  [-n RUNS]
#   tools/bench-link.sh tar_nc [-n RUNS]
#   tools/bench-link.sh irsync [-n RUNS] [--label TEXT] [--irsync BIN] [--pair] [-- FLAGS...]
#   tools/bench-link.sh show [SESSION]
#   tools/bench-link.sh sessions
#
# init starts a session: it saves SOURCE (a local directory), HOST (a
# server irsync has paired with, also the ssh destination unless --ssh
# names another) and DEST (a path on HOST; a relative one is under the
# home directory there), and takes a snapshot
# of the environment on both machines: the kernel, the network buffer
# limits, and the network card towards the other machine and its MTU.
#
# rsync, tar_nc and irsync each push SOURCE to DEST RUNS times (default 1)
# and add one row per run to the session. Record the baselines you want
# once, then run irsync as often as you change its code, flags or config.
# Each command first takes the snapshot again and stops when it differs
# from the session's: a changed environment needs a new session (init).
# It also stops when SOURCE no longer has the entries and bytes it had.
#
# Every run empties DEST first (it does not delete it: a deleted export
# directory breaks irsync's automatic export, #374), and afterwards checks
# that DEST has as many entries and bytes as SOURCE. For each run it
# records the wall time, the CPU time used on each machine (all of it, from
# /proc/stat: ssh, the kernel and the daemon count too), the bytes the
# client's network card sent and received, and the UDP buffer drops on each
# machine (RcvbufErrors and SndbufErrors, IPv4 and IPv6). CPU, bytes and
# drops need Linux; elsewhere they are "-". Keep both machines quiet while
# it runs.
#
# irsync runs BIN (default: target/release/irsync of this checkout) as
#   BIN -a FLAGS... SOURCE/ HOST:DEST/
# and stops when the server's ~/.local/bin/irsync is another build; --pair
# runs "BIN pair HOST" first, which installs this build there and restarts
# the daemon. The label (default: the commit and the flags) names the row
# group in show.
#
# tar_nc listens with "nc -l PORT" on HOST (port 5201 unless --port says
# otherwise), or "nc -l -p PORT" for a netcat that wants that, and connects
# to the address HOST's ssh server sees. The port must be open between the
# two machines.
#
# show prints the session as Markdown: the snapshot, then per method and
# label the number of runs and the medians, and the time next to the
# medians of rsync and tar_nc. Each run's output is kept in the session's
# logs/ directory.
#
# Sessions live in $IRSYNC_BENCH_DIR, default
# ${XDG_STATE_HOME:-~/.local/state}/irsync-bench-link, one directory each.
set -euo pipefail

prog=bench-link.sh
root=$(cd "$(dirname "$0")/.." && pwd -P)
state=${IRSYNC_BENCH_DIR:-${XDG_STATE_HOME:-$HOME/.local/state}/irsync-bench-link}

die() {
    echo "$prog: $*" >&2
    exit 1
}
usage() {
    sed -n 's/^#   tools/  tools/p' "$0" >&2
    exit 2
}
say() { echo "$prog: $*" >&2; }

# $1 single-quoted for a remote shell.
q() {
    local s=${1//\'/\'\\\'\'}
    printf "'%s'" "$s"
}

# The time in seconds, to the millisecond where date or perl can say.
now() {
    local t
    t=$(date +%s.%N)
    case $t in
        *N) perl -MTime::HiRes=time -e 'printf "%.3f\n", time' 2>/dev/null || echo "${t%.N}" ;;
        *) echo "$t" ;;
    esac
}

# Seconds between two now() values, with one decimal.
elapsed() { awk -v a="$1" -v b="$2" 'BEGIN { printf "%.1f", b - a }'; }

# --- What runs on both machines: sh, given on stdin. -------------------

# The environment snapshot: "SIDE key value" lines. $1: client or server,
# $2: the other machine's address.
# shellcheck disable=SC2016 # expanded by the shell that runs the snippet
snapshot_sh='
p=${BENCH_LINK_PROC:-/proc}
echo "$1 kernel $(uname -sr)"
for k in rmem_max wmem_max rmem_default wmem_default; do
    f=$p/sys/net/core/$k
    if [ -r "$f" ]; then echo "$1 net.core.$k $(cat "$f")"; fi
done
if [ -r "$p/sys/net/ipv4/udp_mem" ]; then
    echo "$1 net.ipv4.udp_mem $(tr -s "\t " "  " <"$p/sys/net/ipv4/udp_mem")"
fi
dev=$(ip route get "$2" 2>/dev/null | sed -n "s/.* dev \([^ ]*\).*/\1/p" | head -n 1)
if [ -n "$dev" ]; then
    echo "$1 nic $dev mtu $(cat "/sys/class/net/$dev/mtu" 2>/dev/null || echo "?")"
fi
'

# The counters, one line: CPU seconds used so far (all CPUs), UDP buffer
# drops, and the received and sent bytes of network card $1 (none: "- -").
# shellcheck disable=SC2016
counters_sh='
p=${BENCH_LINK_PROC:-/proc}
if [ -r "$p/stat" ]; then
    tck=$(getconf CLK_TCK 2>/dev/null || echo 100)
    cpu=$(awk -v t="$tck" "/^cpu /{ printf \"%.2f\", (\$2+\$3+\$4+\$7+\$8+\$9)/t; exit }" "$p/stat")
else
    cpu=-
fi
if [ -r "$p/net/snmp" ]; then
    drops=$(cat "$p/net/snmp" "$p/net/snmp6" 2>/dev/null | awk "
        \$1 == \"Udp:\" && !h { for (i = 2; i <= NF; i++) c[\$i] = i; h = 1; next }
        \$1 == \"Udp:\" { s += \$c[\"RcvbufErrors\"] + \$c[\"SndbufErrors\"] }
        \$1 == \"Udp6RcvbufErrors\" || \$1 == \"Udp6SndbufErrors\" { s += \$2 }
        END { print s + 0 }")
else
    drops=-
fi
nic="- -"
if [ -n "${1:-}" ] && [ -r "$p/net/dev" ]; then
    nic=$(awk -F "[: ]+" -v d="$1" "\$2 == d { print \$3, \$11 }" "$p/net/dev")
    [ -n "$nic" ] || nic="- -"
fi
echo "$cpu $drops $nic"
'

# Entries, and bytes of the regular files, under $1.
# shellcheck disable=SC2016
tree_sh='
cd "$1" || exit 1
find . | awk "END { printf \"%d \", NR }"
if find . -maxdepth 0 -printf "" 2>/dev/null; then
    find . -type f -printf "%s\n"
else
    find . -type f -exec stat -f %z {} +
fi | awk "{ s += \$1 } END { print s + 0 }"
'

# Empties directory $1 (made when missing), keeping the directory.
# shellcheck disable=SC2016
empty_sh='mkdir -p "$1" && find "$1" -mindepth 1 -delete'

# Runs a snippet here.
here() {
    local code=$1
    shift
    sh -c "$code" sh "$@"
}

# Runs a snippet on the server.
there() {
    local code=$1 args="" a
    shift
    for a in "$@"; do args+=" $(q "$a")"; done
    # shellcheck disable=SC2029 # $args is quoted for the server's shell
    printf '%s\n' "$code" | ssh "$ssh" "sh -s --$args"
}

# --- Sessions. -----------------------------------------------------------

load_session() {
    local name=${1:-}
    if [ -z "$name" ]; then
        [ -r "$state/current" ] || die "no session yet: start one with $prog init SOURCE HOST DEST"
        name=$(cat "$state/current")
    fi
    dir=$state/$name
    [ -r "$dir/session" ] || die "no session $name in $state"
    # shellcheck source=/dev/null
    . "$dir/session"
}

# Writes the snapshot of both machines to $1.
take_snapshot() {
    {
        here "$snapshot_sh" client "$server_ip"
        there "$snapshot_sh" server "$client_ip"
    } >"$1"
}

# Stops when the environment or SOURCE changed since init.
check_unchanged() {
    take_snapshot "$dir/snapshot.now"
    if ! cmp -s "$dir/snapshot" "$dir/snapshot.now"; then
        {
            echo "$prog: the environment changed since this session started:"
            # diff fails when the files differ, which they do here.
            { diff "$dir/snapshot" "$dir/snapshot.now" || true; } | sed -n 's/^</  was:/p; s/^>/  now:/p'
            echo "$prog: start a new session: $prog init $(q "$source") $(q "$host") $(q "$dest")"
        } >&2
        exit 1
    fi
    rm -f "$dir/snapshot.now"
    local tree
    tree=$(here "$tree_sh" "$source")
    [ "$tree" = "$source_tree" ] ||
        die "$source changed since this session started (entries and bytes: $source_tree, now $tree); start a new session"
}

cmd_init() {
    local ssh_opt="" port=5201
    while [ $# -gt 0 ]; do
        case $1 in
            --ssh) ssh_opt=$2; shift 2 ;;
            --port) port=$2; shift 2 ;;
            -*) usage ;;
            *) break ;;
        esac
    done
    [ $# -eq 3 ] || usage
    source=$(cd "$1" && pwd -P) || die "no directory $1"
    host=$2
    dest=$3
    ssh=${ssh_opt:-$host}
    case $dest in
        "") die "DEST is empty" ;;
        /*) ;;
        *)
            # Under the home directory on the server.
            local home
            home=$(ssh "$ssh" pwd) || die "ssh $ssh failed"
            dest=$home/$dest
            ;;
    esac
    case $dest in
        *[!A-Za-z0-9._/+-]*) die "DEST may hold only letters, digits and ._/+-: $dest" ;;
    esac
    [ "$dest" != / ] || die "DEST must not be /: every run empties it"
    case $port in
        *[!0-9]* | "") die "--port takes a number, not $port" ;;
    esac
    local conn
    # shellcheck disable=SC2016 # expanded by the server's shell
    conn=$(ssh "$ssh" 'echo $SSH_CONNECTION') || die "ssh $ssh failed"
    # shellcheck disable=SC2086 # split into its four words on purpose
    set -- $conn
    [ $# -eq 4 ] || die "ssh $ssh did not say its address (SSH_CONNECTION: $conn)"
    client_ip=$1
    server_ip=$3
    client_nic=$(ip route get "$server_ip" 2>/dev/null | sed -n 's/.* dev \([^ ]*\).*/\1/p' | head -n 1 || true)
    say "reading $source"
    source_tree=$(here "$tree_sh" "$source")
    local name
    name=$(date +%Y%m%d-%H%M%S)-$host
    dir=$state/$name
    mkdir -p "$dir/logs"
    {
        printf 'source=%s\nhost=%s\nssh=%s\ndest=%s\nport=%s\n' \
            "$(q "$source")" "$(q "$host")" "$(q "$ssh")" "$(q "$dest")" "$port"
        printf 'client_ip=%s\nserver_ip=%s\nclient_nic=%s\n' \
            "$(q "$client_ip")" "$(q "$server_ip")" "$(q "$client_nic")"
        printf 'source_tree=%s\nstarted=%s\n' "$(q "$source_tree")" "$(q "$(date -u +%Y-%m-%dT%H:%MZ)")"
    } >"$dir/session"
    take_snapshot "$dir/snapshot"
    printf 'n\twhen\tmethod\tlabel\tversion\tflags\twall_s\tclient_cpu_s\tserver_cpu_s\trx_bytes\ttx_bytes\tclient_drops\tserver_drops\tcomplete\n' >"$dir/results.tsv"
    echo "$name" >"$state/current"
    say "started session $name ($source -> $host:$dest)"
    cat "$dir/snapshot" >&2
}

# --- Runs. ---------------------------------------------------------------

# Warms the file cache: the first run should not be the only one to read
# SOURCE from disk.
warm() {
    say "reading $source into the cache"
    tar cf - -C "$source" . >/dev/null
}

# One run of $method, recorded with $label, $version and $flags. The push
# itself is the function push_$method; its output goes to the run's log.
run_once() {
    there "$empty_sh" "$dest" || die "emptying $host:$dest failed"
    local n log c0 s0 c1 s1 t0 t1 status=0
    n=$(($(wc -l <"$dir/results.tsv")))
    log=$dir/logs/$n-$method.log
    say "run $n: $method${label:+ ($label)}"
    if declare -F "prepare_$method" >/dev/null; then
        "prepare_$method" >"$log" 2>&1 || die "preparing $method failed: see $log"
    fi
    c0=$(here "$counters_sh" "$client_nic")
    s0=$(there "$counters_sh" "")
    t0=$(now)
    "push_$method" >>"$log" 2>&1 || status=$?
    t1=$(now)
    c1=$(here "$counters_sh" "$client_nic")
    s1=$(there "$counters_sh" "")
    local got complete=yes
    got=$(there "$tree_sh" "$dest")
    if [ "$status" -ne 0 ]; then
        complete="no (exit $status)"
    elif [ "$got" != "$source_tree" ]; then
        complete="no (entries and bytes: $got of $source_tree)"
    fi
    local row
    row=$(awk -v c0="$c0" -v c1="$c1" -v s0="$s0" -v s1="$s1" '
        function d(u, v, f) { return (u == "-" || v == "-" || u == "" || v == "") ? "-" : sprintf(f, v - u) }
        BEGIN {
            split(c0, a); split(c1, b); split(s0, x); split(s1, y)
            printf "%s\t%s\t%s\t%s\t%s\t%s", d(a[1], b[1], "%.1f"), d(x[1], y[1], "%.1f"),
                d(a[3], b[3], "%d"), d(a[4], b[4], "%d"), d(a[2], b[2], "%d"), d(x[2], y[2], "%d")
        }')
    printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$n" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$method" \
        "$label" "$version" "$flags" "$(elapsed "$t0" "$t1")" "$row" "$complete" >>"$dir/results.tsv"
    say "  $(elapsed "$t0" "$t1") s, complete: $complete (log: $log)"
    [ "$complete" = yes ]
}

push_rsync() {
    rsync -a -e ssh "$source/" "$ssh:$dest/"
}

# Starts the listener on the server; push_tar_nc waits for it ($nc_pid).
prepare_tar_nc() {
    nc_out=$dir/logs/nc-listen.out
    : >"$nc_out"
    # shellcheck disable=SC2016 # expanded by the server's shell
    there '
        cd "$1" || exit 1
        # A traditional netcat wants -p for the port to listen on; the
        # OpenBSD one and ncat take it as is.
        help=$(nc -h 2>&1 || true)
        case $help in
            *OpenBSD* | *Ncat* | *ncat*) listen="nc -l $2" ;;
            *"-p port"*) listen="nc -l -p $2" ;;
            *) listen="nc -l $2" ;;
        esac
        { $listen | tar xf -; } &
        sleep 1
        echo ready
        wait
    ' "$dest" "$port" >"$nc_out" 2>&1 &
    nc_pid=$!
    local _
    for _ in $(seq 1 100); do
        grep -q ready "$nc_out" && return 0
        kill -0 "$nc_pid" 2>/dev/null || break
        sleep 0.1
    done
    cat "$nc_out"
    return 1
}

push_tar_nc() {
    # Close the connection once tar is done, whichever netcat this is.
    local send=(nc) help
    help=$(nc -h 2>&1 || true)
    case $help in
        *" -N"*) send=(nc -N) ;;
        *" -q"*) send=(nc -q 0) ;;
    esac
    tar cf - -C "$source" . | "${send[@]}" "$server_ip" "$port"
    wait "$nc_pid"
    cat "$nc_out"
}

push_irsync() {
    "$irsync_bin" -a ${irsync_flags[@]+"${irsync_flags[@]}"} "$source/" "$host:$dest/"
}

# -n RUNS into $runs; the other arguments into the array rest.
parse_runs() {
    runs=1
    rest=()
    while [ $# -gt 0 ]; do
        case $1 in
            -n) runs=$2; shift 2 ;;
            *) rest+=("$1"); shift ;;
        esac
    done
    case $runs in
        *[!0-9]* | "" | 0) die "-n takes a number of runs, not $runs" ;;
    esac
}

# $runs runs of $method; fails when one was not complete.
runs_of() {
    local _ failed=0
    for _ in $(seq 1 "$runs"); do
        run_once || failed=1
    done
    return "$failed"
}

cmd_baseline() {
    method=$1
    shift
    parse_runs "$@"
    [ ${#rest[@]} -eq 0 ] || usage
    load_session
    check_unchanged
    label=$method
    case $method in
        rsync) version=$(rsync --version | sed -n 1p) ;;
        tar_nc) version=$(tar --version | sed -n 1p) ;;
    esac
    flags=""
    warm
    runs_of
}

cmd_irsync() {
    parse_runs "$@"
    set -- ${rest[@]+"${rest[@]}"}
    label=""
    irsync_bin=$root/target/release/irsync
    local pair=0
    irsync_flags=()
    while [ $# -gt 0 ]; do
        case $1 in
            --label) label=$2; shift 2 ;;
            --irsync) irsync_bin=$2; shift 2 ;;
            --pair) pair=1; shift ;;
            --) shift; irsync_flags=("$@"); break ;;
            *) usage ;;
        esac
    done
    [ -x "$irsync_bin" ] || die "no irsync at $irsync_bin: build it (cargo build --release -p irsync) or name it with --irsync"
    load_session
    check_unchanged
    version=$("$irsync_bin" --version | sed -n 1p)
    if [ "$pair" -eq 1 ]; then
        say "pairing $host with $version"
        "$irsync_bin" pair "$host" >"$dir/logs/pair.log" 2>&1 ||
            { cat "$dir/logs/pair.log" >&2; die "irsync pair $host failed"; }
    fi
    local theirs
    # shellcheck disable=SC2016 # expanded by the server's shell
    theirs=$(ssh "$ssh" '"$HOME/.local/bin/irsync" --version' 2>/dev/null | sed -n 1p || true)
    [ "$theirs" = "$version" ] ||
        die "$host runs ${theirs:-no irsync in ~/.local/bin}, this is $version: pass --pair to install this build there"
    flags=${irsync_flags[*]+"${irsync_flags[*]}"}
    if [ -z "$label" ]; then
        label=$(git -C "$root" describe --always --dirty 2>/dev/null || echo irsync)
        [ -z "$flags" ] || label="$label $flags"
    fi
    method=irsync
    warm
    runs_of
}

# --- Reports. ------------------------------------------------------------

cmd_show() {
    load_session "${1:-}"
    echo "## $(basename "$dir")"
    echo
    # shellcheck disable=SC2154 # $started comes from the session file
    echo "$source -> $host:$dest, $(echo "$source_tree" | awk '{ printf "%d entries, %.1f MB", $1, $2 / 1e6 }'), started $started"
    echo
    echo '| machine | setting | value |'
    echo '| --- | --- | --- |'
    awk '{ m = $1; k = $2; $1 = ""; $2 = ""; sub(/^  /, ""); printf "| %s | %s | %s |\n", m, k, $0 }' "$dir/snapshot"
    echo
    awk -F '\t' '
        function median(k, f,    m, i, j, t, a) {
            m = 0
            for (i = 1; i <= n[k]; i++) if (v[k, f, i] != "-") a[++m] = v[k, f, i] + 0
            if (m == 0) return "-"
            for (i = 2; i <= m; i++) { t = a[i]; for (j = i - 1; j >= 1 && a[j] > t; j--) a[j + 1] = a[j]; a[j + 1] = t }
            return (m % 2) ? a[(m + 1) / 2] : (a[m / 2] + a[m / 2 + 1]) / 2
        }
        function mb(x) { return x == "-" ? "-" : sprintf("%.1f", x / 1e6) }
        function vs(x, b) { return (b == "" || b == "-" || b == 0 || x == "-") ? "-" : sprintf("%.2f×", x / b) }
        NR == 1 { next }
        $14 != "yes" { bad[$3 "\t" $4]++; next }
        {
            k = $3 "\t" $4
            if (!(k in n)) order[++groups] = k
            i = ++n[k]
            for (f = 7; f <= 13; f++) v[k, f, i] = $f
        }
        END {
            for (g = 1; g <= groups; g++) {
                k = order[g]; split(k, mk, "\t")
                if (mk[1] != "irsync" && !(mk[1] in base)) base[mk[1]] = median(k, 7)
            }
            print "| method | label | runs | time (s) | vs rsync | vs tar_nc | client CPU (s) | server CPU (s) | sent (MB) | received (MB) | drops client | drops server |"
            print "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |"
            for (g = 1; g <= groups; g++) {
                k = order[g]; split(k, mk, "\t"); t = median(k, 7)
                printf "| %s | %s | %d | %s | %s | %s | %s | %s | %s | %s | %s | %s |\n", mk[1], mk[2], n[k], t,
                    vs(t, base["rsync"]), vs(t, base["tar_nc"]), median(k, 8), median(k, 9),
                    mb(median(k, 11)), mb(median(k, 10)), median(k, 12), median(k, 13)
            }
            for (k in bad) { split(k, mk, "\t"); printf "\n%d incomplete run(s) of %s (%s) left out.\n", bad[k], mk[1], mk[2] }
        }' "$dir/results.tsv"
}

cmd_sessions() {
    [ -d "$state" ] || return 0
    local cur="" s
    if [ -r "$state/current" ]; then cur=$(cat "$state/current"); fi
    for s in "$state"/*/; do
        [ -r "$s/session" ] || continue
        s=$(basename "$s")
        if [ "$s" = "$cur" ]; then echo "$s (current)"; else echo "$s"; fi
    done
}

[ $# -ge 1 ] || usage
cmd=$1
shift
case $cmd in
    init) cmd_init "$@" ;;
    rsync | tar_nc) cmd_baseline "$cmd" "$@" ;;
    irsync) cmd_irsync "$@" ;;
    show) [ $# -le 1 ] || usage; cmd_show "$@" ;;
    sessions) [ $# -eq 0 ] || usage; cmd_sessions ;;
    *) usage ;;
esac
