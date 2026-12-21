#!/bin/sh
# Temporary (#1066): runs fileset processes side by side on one manifest and
# counts what each one reports, for each store that is sealed.
set -u
FS=${FS:-target/debug/fileset}
ROUNDS=${ROUNDS:-40}
FILES=${FILES:-2000}
for store in sqlite redb; do
    d=$(mktemp -d)
    mkdir "$d/t"
    i=0
    while [ $i -lt "$FILES" ]; do echo "$i" >"$d/t/f$i"; i=$((i + 1)); done
    m="$d/m.$store"
    "$FS" init -q --store "$store" --manifest "$m" "$d/t" >/dev/null 2>"$d/init.err" ||
        { echo "$store: init failed"; cat "$d/init.err"; }
    r=0
    exits=""
    while [ $r -lt "$ROUNDS" ]; do
        echo "round $r" >"$d/t/f$((r % FILES))"
        "$FS" update -q --manifest "$m" "$d/t" >/dev/null 2>"$d/u1.$r" &
        p1=$!
        "$FS" update -q --manifest "$m" "$d/t" >/dev/null 2>"$d/u2.$r" &
        p2=$!
        "$FS" check -q --manifest "$m" "$d/t" >/dev/null 2>"$d/c.$r" &
        p3=$!
        "$FS" list --manifest "$m" "$d/t" >/dev/null 2>"$d/l.$r" &
        p4=$!
        wait $p1; e1=$?; wait $p2; e2=$?; wait $p3; e3=$?; wait $p4; e4=$?
        exits="$exits
update=$e1 update=$e2 check=$e3 list=$e4"
        r=$((r + 1))
    done
    echo "== $store: exit codes (count, update update check list)"
    echo "$exits" | sed '/^$/d' | sort | uniq -c | sort -rn
    echo "== $store: messages (count, text)"
    cat "$d"/u1.* "$d"/u2.* "$d"/c.* "$d"/l.* | grep -v '^added=' |
        sed "s#$d#D#g" | sort | uniq -c | sort -rn | head -30
    echo "== $store: a final check with --require-seal"
    "$FS" check -q --require-seal --manifest "$m" "$d/t" 2>&1 | tail -3
    echo "exit $?"
    rm -rf "$d"
done
