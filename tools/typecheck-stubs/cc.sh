#!/bin/sh
# A stand-in C compiler for tools/typecheck-target.sh: it compiles nothing
# and writes an empty file where the output was asked for.
#
# It passes for clang, not clang-cl: the cc crate runs -E on a probe file
# and looks for "clang" in what comes out, and takes a compiler that
# accepts -? for an MSVC one. ring builds its C code for Windows on arm64
# with a clang it finds on PATH unless the compiler it was given is clang.
prev=
for arg in "$@"; do
    if [ "$prev" = -o ]; then
        : >"$arg"
    fi
    case $arg in
        -o?*) : >"${arg#-o}" ;;
        # MSVC targets call it as cl.exe: -FoFILE or /FoFILE.
        -Fo?* | /Fo?*) : >"${arg#?Fo}" ;;
        --version | -dumpversion) echo 12.0.0 ;;
        -E) echo '"clang"' ;;
        "-?") exit 1 ;;
    esac
    prev=$arg
done
