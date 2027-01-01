#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Sets up a development machine for this repo: everything after uv.

tools/dev-setup.sh is stage 1: it gets uv, at CI's version or newer, and
then runs this program with the same option. It passes
DEV_SETUP_UV_FETCHED=true when the uv is the one in ~/.cargo/bin (see
below), so the uv line here can say whether PATH leads to it.

Installs what it can without root: rustup itself, the toolchain from
rust-toolchain.toml with rustfmt and clippy, the musl targets on Linux, the
targets tools/ci.sh typecheck checks (tools/typecheck-targets), the nightly
from fuzz/rust-toolchain.toml, the llvm-tools component, and cargo-nextest, cargo-deny,
cargo-fuzz, cargo-llvm-cov, zizmor, dist, actionlint, shellcheck, mdbook,
mdbook-d2, d2, Zola, vl-convert, dx (Linux and macOS) and the pandoc that builds
the text man pages. Those fourteen
are downloaded
from their release pages and checked against SHA-256s kept here; cargo
builds one of the crates only where it has no binary for the machine, or
the hashes here are for another version than CI's (actionlint, shellcheck
and d2 are not crates; where there is no binary, the program names what to
install). They are held to the versions CI uses: another version
is replaced. Points git at the repo's hooks. Checks the rest, which comes
from the system package manager, and says which package to install (apt,
brew, or pkg on FreeBSD). Safe to run again. With all of it in place,
tools/ci.sh runs the CI checks here.

On Windows it runs in Git Bash and checks only what the Windows jobs
need: the MSVC build tools instead of the Unix system tools, Developer
Mode for the symlink tests and a short target directory. It leaves out
cargo-fuzz and the nightly, which only the Linux fuzz jobs use, and
cargo-llvm-cov with llvm-tools, which only tools/ci.sh coverage uses.

--check changes nothing; it only reports. The exit status is 1 when
something required is missing, else 0. Missing optional tools, and ones at
another version than CI's, only warn.
"""
import argparse
import os
import platform
import re
import shutil
import signal
import subprocess
import sys
import tarfile
import tempfile
import zipfile

ROOT = os.path.realpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))

# rustup and cargo install into $CARGO_HOME/bin, ~/.cargo/bin by default.
# A Windows Python started from Git Bash gets HOME as a Windows path.
CARGO_BIN = os.path.join(os.environ.get("CARGO_HOME")
                         or os.path.join(os.environ.get("HOME") or os.path.expanduser("~"), ".cargo"),
                         "bin")

# The tools below are downloaded as release binaries and checked against
# these hashes. To move one to a new version: change the pin where it lives
# (see the *_pin lines in main), change its version here, and replace its
# hash lines. tools/tests/test_dev_setup.py holds the pin and the version
# here together; when they differ, the tool is compiled instead.

# The version the hashes below are for.
TOOL_HASHES_FOR = {
    "cargo-nextest": "0.9.154",
    "cargo-deny": "0.22.3",
    "cargo-fuzz": "0.13.2",
    "cargo-llvm-cov": "0.9.4",
    "zizmor": "1.33.1",
    "cargo-dist": "0.34.0",
    "mdbook": "0.5.4",
    "mdbook-d2": "0.3.11",
}
# The SHA-256 of a tool's release archive for a target; a pair that is not
# here has none. nextest, deny and dist publish a .sha256 file next to each
# archive. mdbook publishes none: download its archives and hash them.
# cargo-fuzz publishes none either; GitHub shows each asset's SHA-256 on
# the release page. It has binaries for x86_64 Linux and Intel Macs only.
# cargo-deny has none for Intel Macs since 0.21, so cargo builds it there.
# zizmor's are on its release page too; on Linux they are glibc builds, which
# tool_archive picks for the musl target. On Windows, nextest has both
# arm64 and x86_64 builds, the others x86_64 only; nextest and deny come as
# .tar.gz there too, zizmor, dist and mdbook as .zip. mdbook-d2 publishes
# the SHA-256s on its release page; it comes as .tar.gz, and as .zip (the
# hashes here) on Windows, for arm64 too. cargo-llvm-cov's are on its
# release page; Windows, where tools/ci.sh coverage is not set up, has none
# here.
# .github/scripts/release-yml.sh reads cargo-dist's lines too: release.yml
# installs dist from these archives, checked against these hashes.
TOOL_SHA256 = {
    "cargo-nextest:x86_64-unknown-linux-musl": "20e8811cceb5e48aadaec635b5f8429933d358ab701891f2eebb31a8e1c080a1",
    "cargo-nextest:aarch64-unknown-linux-musl": "175cfa276c1a5f13e26ea45ff75fed7e97e22b38d06bcd1dd0645d9c420c6358",
    # One universal archive for both Macs.
    "cargo-nextest:x86_64-apple-darwin": "0418664e66de28e13d9e2cf8c3e0db947b2f59c6d5133c593538aef4e23f4ca8",
    "cargo-nextest:aarch64-apple-darwin": "0418664e66de28e13d9e2cf8c3e0db947b2f59c6d5133c593538aef4e23f4ca8",
    "cargo-nextest:x86_64-unknown-freebsd": "2b0cf21762a46cb0998482ecb08b1c72248f67354777d9ff1ea8394027c693ed",
    "cargo-deny:x86_64-unknown-linux-musl": "f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c",
    "cargo-deny:aarch64-unknown-linux-musl": "7058ed596d0c395c793f8b9da2a5f9c1701bcf80988bead0e3774b30fc15b68d",
    "cargo-deny:aarch64-apple-darwin": "be9bf38764d7b87998a27cd1897e507161bd6ac18fca12609cb292b6853ba4c9",
    "cargo-fuzz:x86_64-unknown-linux-musl": "b5b704018b63e0f151c17a057ac53b5111e1db545d1b9f72fee79f08a545931c",
    "cargo-fuzz:x86_64-apple-darwin": "27f1565e4d71b61ba57213e86feeb1a7adde0f6072b0bea6ffc6a1466f2e7853",
    "cargo-llvm-cov:x86_64-unknown-linux-musl": "bbb821cd0a04d712d80a667724b86139373fdf534e51cdbf158ece6d90613267",
    "cargo-llvm-cov:aarch64-unknown-linux-musl": "b167ba9b715c7d250583b39e7f5c69ede91e68eafe0d40d2b447b13bb4278505",
    "cargo-llvm-cov:x86_64-apple-darwin": "00bd9128d1212c7643f7a9251313999f38d4ffa0dc1de309b8a83e92b7c54683",
    "cargo-llvm-cov:aarch64-apple-darwin": "9e913b05b0c9760dd1149be824af3f57aa2f5123d546f6a15f200bd24f48ae21",
    "cargo-llvm-cov:x86_64-unknown-freebsd": "2167bb539480f6f7da503cccd3d57eb11368e58e22f193228cff529f9725f013",
    "zizmor:x86_64-unknown-linux-musl": "3e6a301c7a820a2501915f5a9de8c0486da82bdec7965f068477538a98743d43",
    "zizmor:aarch64-unknown-linux-musl": "aa487c792a7cbbe86e4f8dccd3b66de33b3b51813c090aaa0842d7ea08a3fc35",
    "zizmor:x86_64-apple-darwin": "8b609d38243c6dd6ddd29bf93d02d886eb507383fe4735b1cde73e66e4de4f29",
    "zizmor:aarch64-apple-darwin": "68516d45723aac36e9c87c47d56e8418009fcb919c6ceb44514d85b9d0c1c011",
    "cargo-dist:x86_64-unknown-linux-musl": "f274b9889e93333a52cdcab86b93ab04b875b8ef4eebc7f8589514e0aff827e6",
    "cargo-dist:aarch64-unknown-linux-musl": "aac7d48901f5283b53e136dd0498782c88a3350dfa4a5e88f4c3e0ba7e486eea",
    "cargo-dist:x86_64-apple-darwin": "6aa89bb1e7c18f51ae8b148ce2fc6ab00ac46ed8173d4f2ed9afa12101218773",
    "cargo-dist:aarch64-apple-darwin": "d1eec30e63eed23e5a5bd48fe96eae314799811bffca254ec1d2264638ba1890",
    "mdbook:x86_64-unknown-linux-musl": "5222beabd3e37dc5be0d18ff99b79058469354db5c220153a1b92db5ba12be89",
    "mdbook:aarch64-unknown-linux-musl": "753e5c5c363ee8a56972344dcf91466f005a51db84a7aeffe427ae3ef83d6d44",
    "mdbook:x86_64-apple-darwin": "a47d7bf0d5d670cff9ee6cce95537cbeb62dc10704d9e7131ffbd13e2b59a5de",
    "mdbook:aarch64-apple-darwin": "03e8a6d8b13a2971e0b3280affd03b388373c1485e26f73407c3a76b0b1838df",
    "cargo-nextest:x86_64-pc-windows-msvc": "f87b8ed439cdcee1a9d623a9535babf964ab02854904c8a25380d8bded267b40",
    "cargo-nextest:aarch64-pc-windows-msvc": "2a41a34bc81c5ae66d6f47c37a6444eb19bc6534f557574fea9f60370ef1db46",
    "cargo-deny:x86_64-pc-windows-msvc": "244ce1116e926a0c16dec32fffcaac92f6580c14768c8609c3be6861291d724c",
    "zizmor:x86_64-pc-windows-msvc": "f02ebeedf651da468b4de19d31f0609050af74e11be41dc46d82e355cf44f68b",
    "cargo-dist:x86_64-pc-windows-msvc": "7bb53fbc998321f77a3bbb044084a52747c8ed041cf6d6a604802aa57b9c80c6",
    "mdbook:x86_64-pc-windows-msvc": "8a6b2421aa522de06d746871d2b8fff9c8d71773467e310a4516d2566e7f2de4",
    "mdbook-d2:x86_64-unknown-linux-musl": "6afd973801505f3be148c9afd78295fcc728b1d08b3afe119bb9098a943c5db8",
    "mdbook-d2:aarch64-unknown-linux-musl": "4a4d07d6711b6a14031c43e9fd4dca2b6334a45072d0e5257e5ebb7f800af964",
    "mdbook-d2:x86_64-apple-darwin": "b01a8503a06bbb2ddf88ce222bb5caf6141711358a305dc6e30c284851bbf6d2",
    "mdbook-d2:aarch64-apple-darwin": "5dcdbd04e935421d6cb92afc5eb7d9374ba4985d8c1aecccda31f33fb2af7ddb",
    "mdbook-d2:x86_64-unknown-freebsd": "351735ee2b171208b6b64f9c55fce6c56b3789b569169f437f3751e14b7cafce",
    "mdbook-d2:x86_64-pc-windows-msvc": "89fb4b3c60aeae4e835ec85b9a0c823cfe4de7fd4f0c18196279efaf9a310b13",
    "mdbook-d2:aarch64-pc-windows-msvc": "cb3f63ad84fd6355e45709fdb50d0b93606373c5d4401ab58ebbc78d9387dcab",
}

# actionlint, for tools/ci.sh workflows. Not a crate: the release binary is
# downloaded, checked against the SHA-256 below and put next to the cargo
# tools. To move to a new version, change it in the workflows and replace
# these lines from actionlint_VERSION_checksums.txt on the release page;
# tools/tests/test_dev_setup.py holds the two together.
ACTIONLINT_PIN = "1.7.12"
ACTIONLINT_SHA256 = {
    "linux_amd64": "8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8",
    "linux_arm64": "325e971b6ba9bfa504672e29be93c24981eeb1c07576d730e9f7c8805afff0c6",
    "darwin_amd64": "5b44c3bc2255115c9b69e30efc0fecdf498fdb63c5d58e17084fd5f16324c644",
    "darwin_arm64": "aba9ced2dee8d27fecca3dc7feb1a7f9a52caefa1eb46f3271ea66b6e0e6953f",
    "freebsd_amd64": "3de1b027d0b749e81d6d972cbf5d14dc708a275248da1ba4eed4a9af707d1339",
    # .zip, not .tar.gz.
    "windows_amd64": "6e7241b51e6817ea6a047693d8e6fed13b31819c9a0dd6c5a726e1592d22f6e9",
    "windows_arm64": "cadcf7ea4efe3a68728893813643cebe1185e5b1d4be5b96245f65c9a4d5ea41",
}

# For tools/ci.sh shell-scripts: shellcheck. Like actionlint, the release
# binary is downloaded, checked against the SHA-256 below and put next to the
# cargo tools; there is none for FreeBSD, which gets the package's hint. To
# move to a new version, change it in ci.yml and take these lines from the
# release page (each .tar.gz's sha256, and the .zip's for Windows, which
# has an x86_64 build only, used on arm64 Windows too); tools/tests/test_dev_setup.py holds the two
# together.
SHELLCHECK_PIN = "0.12.0"
SHELLCHECK_SHA256 = {
    "linux.x86_64": "11b3672390576d2dc9d7172d52d51a90f917100b07e0f840a1a96bcc6bc9294e",
    "linux.aarch64": "67c620344c90f87fe229844d537bc45499c9e6bb93efeb136d0ccf05b6f51aed",
    "darwin.x86_64": "5d7d970bb3b1f4bbc085bb832931732628969873df9e13678cd0204ab540fc65",
    "darwin.aarch64": "c014f7e5f766d68c9ce6f2cd322f8c2b7e531dc7ad7f008b30ec76b6d606a307",
    "windows.x86_64": "42c9b96f4fe8a066c2895af28eb6ddfc95cc90ec17d0b7ddb8ced40237418507",
}

# pandoc, for the Windows text man pages (crates/irsync-man/pages): another
# version wraps plain text differently, so tools/build-man.sh builds and
# checks them only with the version in that folder's pandoc-version file.
# The release binary is downloaded, checked against the SHA-256 below and put
# next to the cargo tools; the system's pandoc stays and builds the man
# pages. There is none for FreeBSD. To move to a new version, change
# pandoc-version, rebuild the pages, and take these lines from the release
# page (check.yml has the Linux and macOS ones as well);
# tools/tests/test_dev_setup.py holds them together.
PANDOC_HASHES_FOR = "3.15"
PANDOC_SHA256 = {
    "linux-amd64": "b1b952cf00581713d9141f571b1855bc40fc766061ea97e51bba6f48efa0ddac",
    "linux-arm64": "715e5137b7594c243c4f5462ebae6d62d9d3f5bfa826f4ae833ade5e40a07052",
    # .zip, not .tar.gz, and its folder is named for the CPU.
    "arm64-macOS": "71b87dae3a842e217588afcc2a263562eed7e97c262b15793721d7a687f17903",
    "x86_64-macOS": "90e0c66d00fb4dd2333c11d26498f57093548a68e58a1d0f5ffe874dd8624ca8",
}

# d2, which draws the book's diagrams: mdbook-d2 runs it for each ```d2
# block. Not a crate (it is written in Go): the release archive is
# downloaded, checked against the SHA-256 below and its d2 put next to the
# cargo tools. There is none for FreeBSD, which gets the hint. To move to a
# new version, change D2_VERSION in site.yml and take these lines from the
# release's SHA256SUMS; tools/tests/test_dev_setup.py holds the two together.
D2_PIN = "0.12.0"
D2_SHA256 = {
    "linux-amd64": "8daa31858e841345798c8b1ab54ef815f07b3f4318f39e764784d23178124001",
    "linux-arm64": "fe0223eaa34336154766bbf945507cab79abfc91c8ad0f9a94f08fd4ec8d1ef5",
    "macos-amd64": "7639ba66af72e630c22c053ad9f04e104179268e895c707dd54f6946114b2663",
    "macos-arm64": "fb53ef28bfef32df520e7840fe3ce8f5c1ae65868781ae7ebe3beb681f5d8d4f",
    "windows-amd64": "f5c8086108c39c4e7da041974f92e59b7e27ffdfaf1c23fd976fcf28c66fabc6",
    "windows-arm64": "6ee6ff65f80a44b3b64a55df3a1694d9edb4db5473b111db5d239e7665e465d3",
}

# Zola, which builds the pages of irsync.org and dist.irsync.org. Not on
# crates.io: the release archive, with zola at its top, is downloaded, checked
# against the SHA-256 below and put next to the cargo tools. There is none for
# FreeBSD or Windows on arm64, where building the site is not supported
# (ADR-0073-zola-sites). To move to a new version, change ZOLA_VERSION in
# site.yml and packages.yml, and take these lines from the release page (each
# asset's sha256); tools/tests/test_dev_setup.py holds them together.
ZOLA_PIN = "0.23.6"
ZOLA_SHA256 = {
    "x86_64-unknown-linux-musl": "7d77a4220a4f699cba2fc0e0c7859f780e887e269159ad4fab90e11ea16c906f",
    "aarch64-unknown-linux-gnu": "266448fffbf7c7004ca399d0e76dd699541771096d8a42aede98cebe2a029d02",
    "x86_64-apple-darwin": "79a4d0ab51a4d863c068e6e594c6fce36f0aa17429a414ea63066f5910d14460",
    "aarch64-apple-darwin": "cbffbd29b3f59c3f52633507c8cb945a7a02d8b1399b43b235f5932912297aa3",
    "x86_64-pc-windows-msvc": "79179284f816febc281adbedb27189806cf22f83e8be4d0fca6835fbeeb09587",
}

# vl-convert, which draws the charts of the site and the book. The release
# archive, a .zip with the program in bin/, is downloaded, checked against the
# SHA-256 below and put next to the cargo tools. There is none for FreeBSD or
# Windows on arm64 (ADR-0073-zola-sites). To move to a new version, change
# VL_CONVERT_VERSION in site.yml, and take these lines from the release page
# (each asset's sha256); tools/tests/test_dev_setup.py holds them together.
VL_CONVERT_PIN = "1.9.0"
VL_CONVERT_SHA256 = {
    "linux-64": "f557637a159c7510a1486e1e41a86c3919abd71c18abc0826b499c76c712aa53",
    "linux-aarch64": "99a5f96436efbb46fa469b88c28c9c9d864c02c283f18c38fd2b730eeb0ea320",
    "osx-64": "16c3e64b41fa80dbab219efe1eeb88700cf1ae421c566dbf799f17ecf9ea1084",
    "osx-arm64": "794a4182f3717a4730eb0dc8c08f290880a6a56c010f7335e32ceda7a1a3178e",
    "win-64": "97ddf99e7f57133367bcda75fba172acb59db5a65350f28feb2bf29a24cc8b07",
}

# dx, Dioxus's build tool, for tools/build-web-app.sh: it builds the web
# admin panel (web/) to WebAssembly. Linux and macOS only, where that panel
# is built. The release archive (.tar.gz, with dx at its top) is downloaded,
# checked against the SHA-256 below and its dx put next to the cargo tools.
# Linux takes Dioxus's own release. A Mac takes irsync's build of the same
# version (DX_MACOS_RELEASE, from irsync-dev/dioxus): Dioxus's links
# Homebrew's OpenSSL and does not start without it (#1082, upstream #3492).
# To move to a new version, change DX_PIN and take these lines from the
# release pages (each asset's sha256), then rebuild the page and move the
# dioxus crate in web/Cargo.toml with it. For the Macs, first publish a new
# irsync build: see irsync-dev/dioxus#1.
DX_PIN = "0.7.12"
DX_MACOS_RELEASE = f"v{DX_PIN}-irsync.1"
DX_SHA256 = {
    "x86_64-unknown-linux-musl": "a0f51fb50f6bd5d9238906fb2614268ad42c5a576bab62baecc92e2f1821f566",
    "aarch64-unknown-linux-musl": "f361fa7452e3411f2af114e61d2ff2ce21bd5488c8e242b2e103f675b9394fa2",
    "x86_64-apple-darwin": "967c573667b1ea1ef62c03e9a391f2f91b0e558b4814ea9d3573bc01cd2b34c7",
    "aarch64-apple-darwin": "b26d56a6b83df911856e1b286f6e45745aa5014d300804f5ef0cbc04c8ee1ce2",
}

# Tools that print no version: mdbook-d2 has no --version. They are
# installed at the pin when missing, and any copy that is there is taken
# as it is, since nothing tells its version.
NO_VERSION = {"mdbook-d2"}

check_only = False
failed = False
# The directory a download is unpacked in. It goes away when the program
# ends, also when it is stopped half way (see main).
fetch_dir = ""


# ---------------------------------------------------------------- Helpers

def output(args, stderr=None, merge=False):
    """Runs args and returns (exit status, stdout as text), like $(...):
    trailing newlines go. A program that is not there exits 127, as in the
    shell. stderr=subprocess.DEVNULL drops its errors (2>/dev/null); merge
    takes them into the output (2>&1)."""
    try:
        r = subprocess.run(args, stdout=subprocess.PIPE, stdin=subprocess.DEVNULL,
                           stderr=subprocess.STDOUT if merge else stderr)
    except FileNotFoundError:
        return 127, ""
    except PermissionError:
        return 126, ""
    return r.returncode, r.stdout.decode(errors="replace").rstrip("\n")


def status(args, quiet=False):
    """The exit status of args, its output dropped when quiet."""
    sink = subprocess.DEVNULL if quiet else None
    try:
        return subprocess.run(args, stdout=sink, stderr=sink).returncode
    except FileNotFoundError:
        if not quiet:
            print(f"{args[0]}: command not found", file=sys.stderr)
        return 127
    except PermissionError:
        if not quiet:
            print(f"{args[0]}: permission denied", file=sys.stderr)
        return 126


def uname(flag):
    """uname -s or -m. The tests put a fake uname on PATH; where there is no
    uname at all, Python's own answer."""
    if shutil.which("uname"):
        return output(["uname", flag])[1]
    return platform.system() if flag == "-s" else platform.machine()


# Where Windows keeps the processor type of the machine itself.
WINDOWS_ENV_KEY = r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment"


def machine():
    """uname -m, except on Windows: Git Bash is an x86_64 program on arm64
    Windows too, and uname names what it runs as, not the machine. The
    registry names the machine. tools/dev-setup.sh does the same."""
    if OS == "Windows" and have("reg"):
        rc, out = output(["reg", "query", WINDOWS_ENV_KEY, "/v", "PROCESSOR_ARCHITECTURE"],
                         stderr=subprocess.DEVNULL)
        if rc == 0 and "ARM64" in out.upper():
            return "aarch64"
        if rc == 0 and "AMD64" in out.upper():
            return "x86_64"
    return uname("-m")


def ok(what):
    print(f"  ok       {what}")


# warn and bad take what is missing and, optionally, the command that
# installs it. The command gets a line of its own, easy to copy.
def fix(cmd):
    if cmd:
        print(f"               {cmd}")


def warn(what, cmd=""):
    print(f"  missing  {what} (optional)")
    fix(cmd)


def bad(what, cmd=""):
    global failed
    print(f"  missing  {what} (required)")
    fix(cmd)
    failed = True


def step(what):
    print(what)


def run(*args, fatal=True):
    """Says what it runs, and runs it. A failure ends the program with its
    status, unless fatal is false: then it returns the status."""
    print("  running  " + " ".join(args))
    rc = status(list(args))
    if rc and fatal:
        sys.exit(rc)
    return rc


def awk_num(s):
    """awk's s + 0: the leading number of s, else 0."""
    m = re.match(r"\s*[+-]?\d+", s)
    return int(m.group(0)) if m else 0


def version_ge(a, b):
    """True if version a >= b (dotted numbers)."""
    x, y = a.split("."), b.split(".")
    for i in range(max(len(x), len(y))):
        p = awk_num(x[i]) if i < len(x) else 0
        q = awk_num(y[i]) if i < len(y) else 0
        if p > q:
            return True
        if p < q:
            return False
    return True


def field(text, n):
    """awk '{print $n}': field n of each line, one line each."""
    return "\n".join((line.split() + [""] * n)[n - 1] for line in text.split("\n")) if text else ""


def sed_p(text, pattern):
    r"""sed -n 's/PATTERN/\1/p': for each line PATTERN matches, the line with
    the match replaced by its first group."""
    out = []
    for line in text.split("\n"):
        m = re.search(pattern, line)
        if m:
            out.append(line[:m.start()] + m.group(1) + line[m.end():])
    return out


def pin_in(path, pattern):
    """The first sed_p match in ROOT/path, or ""; like sed ... | sed -n 1p."""
    found = sed_p(read(path), pattern)
    return found[0] if found else ""


def pins_in(path, pattern):
    """Every sed_p match in ROOT/path, one per line."""
    return "\n".join(sed_p(read(path), pattern))


def read(path):
    with open(os.path.join(ROOT, path), encoding="utf-8") as f:
        return f.read().rstrip("\n")


def have(name):
    return shutil.which(name) is not None


# The command that installs a system tool, for the "missing" message.
def hint(tool):
    if OS == "Windows":
        return {"git": "winget install Git.Git",
                "curl": "winget install Git.Git"}.get(tool, f"winget install {tool}")
    if OS == "Darwin":
        return {"cc": "xcode-select --install", "git": "xcode-select --install",
                "python3": "brew install python", "node": "brew install node"}.get(tool, f"brew install {tool}")
    if OS == "FreeBSD":
        return {"cc": "sudo pkg install llvm", "node": "sudo pkg install node npm",
                "pandoc": "sudo pkg install hs-pandoc",
                "shellcheck": "sudo pkg install hs-ShellCheck",
                "d2": f"go install oss.terrastruct.com/d2@v{D2_PIN}"}.get(tool, f"sudo pkg install {tool}")
    return {"cc": "sudo apt install build-essential", "musl-gcc": "sudo apt install musl-tools",
            "xz": "sudo apt install xz-utils", "node": "sudo apt install nodejs npm",
            "apt-ftparchive": "sudo apt install apt-utils", "createrepo_c": "sudo apt install createrepo-c",
            "rpmsign": "sudo apt install rpm", "gpg": "sudo apt install gnupg",
            "dpkg-deb": "sudo apt install dpkg",
            "clang": "sudo apt install clang lld"}.get(tool, f"sudo apt install {tool}")


def first_version(text):
    """The first x.y.z in the first line of text, or nothing."""
    line = text.split("\n")[0]
    m = re.search(r"[^0-9]*([0-9]+\.[0-9]+\.[0-9]+).*", line)
    return line[:m.start()] + m.group(1) if m else ""


def tool_version(cmd):
    """The first x.y.z in the first line a version command prints, or nothing."""
    return first_version(output(cmd.split(), stderr=subprocess.DEVNULL)[1])


def version_in_cargo_bin(program, *args):
    """The same for a program in CARGO_BIN, whatever PATH finds."""
    return first_version(output([os.path.join(CARGO_BIN, program), *args], stderr=subprocess.DEVNULL)[1])


def sha256_of(path):
    # sha256 is FreeBSD's own; -q prints only the digest.
    if have("sha256sum"):
        args = ["sha256sum", path]
    elif have("shasum"):
        args = ["shasum", "-a", "256", path]
    else:
        args = ["sha256", "-q", path]
    rc, out = output(args)
    if rc:
        sys.exit(rc)
    # sha256sum puts a \ before the hash when the path has a \ in it, as
    # a Windows path does.
    return field(out, 1).lstrip("\\")


def exe(name):
    """A program's file name here: name.exe on Windows."""
    return name + ".exe" if OS == "Windows" else name


def install_member(archive, member):
    """Puts member, a path inside archive (.zip, or a tar with any
    compression), into CARGO_BIN under its base name, executable. Nothing
    else from the archive is written. Python unpacks it, not tar: Git Bash's
    tar takes C: in a Windows path for a remote host, and has no zip.
    Returns False when the archive or the member cannot be read or written."""
    dest = os.path.join(CARGO_BIN, os.path.basename(member))
    tmp = dest + ".dev-setup"
    try:
        if zipfile.is_zipfile(archive):
            with zipfile.ZipFile(archive) as z:
                data = z.read(member)
        else:
            with tarfile.open(archive) as t:
                f = t.extractfile(member)
                if f is None:
                    return False
                data = f.read()
        os.makedirs(CARGO_BIN, exist_ok=True)
        with open(tmp, "wb") as f:
            f.write(data)
        os.chmod(tmp, 0o755)
        os.replace(tmp, dest)
    except (OSError, KeyError, tarfile.TarError, zipfile.BadZipFile, EOFError) as e:
        print(f"unpack: {e}", file=sys.stderr)
        if os.path.exists(tmp):
            os.remove(tmp)
        return False
    return True


def fetch_tool(name, version, plat, url, want, member):
    """Downloads url, checks it against want (its SHA-256) and puts member (a
    path inside the archive, .tar.gz, .tar.xz or .zip) into CARGO_BIN under its
    base name. Nothing else from the archive lands there. Says what it
    downloads, and why when it fails or refuses a download with another
    hash. tools/dev-setup.sh has the same for uv.
    Returns 0 installed, 1 could not download or unpack, 2 refused."""
    global fetch_dir

    def fetch_failed(why):
        print(f"  failed   {name} download: {why}")

    if not have("curl"):
        fetch_failed("it needs curl")
        return 1
    if not have("sha256sum") and not have("shasum") and not have("sha256"):
        fetch_failed("there is no sha256sum, shasum or sha256 to check it with")
        return 1
    try:
        fetch_dir = tempfile.mkdtemp()
    except OSError:
        return 1
    d = fetch_dir
    rc = 0
    print(f"  running  download {name} {version} ({plat})")
    archive = os.path.join(d, "archive")
    if status(["curl", "--proto", "=https", "--tlsv1.2", "-fsSL", "-o", archive, url]) == 0:
        got = sha256_of(archive)
        if got != want:
            print(f"  refused  {name} download: SHA-256 is {got}, expected {want}")
            rc = 2
        elif not install_member(archive, member):
            fetch_failed(f"could not unpack it into {CARGO_BIN}")
            rc = 1
    else:
        fetch_failed(f"could not fetch {url}")
        rc = 1
    shutil.rmtree(d, ignore_errors=True)
    fetch_dir = ""
    return rc


def tool_target():
    """The Rust target whose release binaries run here, or nothing. Linux
    takes the static musl builds, so the host's libc does not matter.
    tools/dev-setup.sh has the same, for uv."""
    return {
        "Linux:x86_64": "x86_64-unknown-linux-musl",
        "Linux:aarch64": "aarch64-unknown-linux-musl",
        "Linux:arm64": "aarch64-unknown-linux-musl",
        "Darwin:x86_64": "x86_64-apple-darwin",
        "Darwin:arm64": "aarch64-apple-darwin",
        "FreeBSD:amd64": "x86_64-unknown-freebsd",
        "FreeBSD:x86_64": "x86_64-unknown-freebsd",
        "Windows:x86_64": "x86_64-pc-windows-msvc",
        "Windows:aarch64": "aarch64-pc-windows-msvc",
        "Windows:arm64": "aarch64-pc-windows-msvc",
    }.get(f"{OS}:{machine()}", "")


def tool_archive(crate, v, t):
    """The URL of a tool's release archive and the path of the binary in it."""
    win = t.endswith("-windows-msvc")
    if crate == "cargo-nextest":
        if t.endswith("-apple-darwin"):
            t = "universal-apple-darwin"
        return (f"https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-{v}/"
                f"cargo-nextest-{v}-{t}.tar.gz", exe("cargo-nextest"))
    if crate == "cargo-deny":
        return (f"https://github.com/EmbarkStudios/cargo-deny/releases/download/{v}/cargo-deny-{v}-{t}.tar.gz",
                f"cargo-deny-{v}-{t}/{exe('cargo-deny')}")
    if crate == "cargo-fuzz":
        return (f"https://github.com/rust-fuzz/cargo-fuzz/releases/download/{v}/cargo-fuzz-{v}-{t}.tar.gz",
                "cargo-fuzz")
    if crate == "cargo-llvm-cov":
        return (f"https://github.com/taiki-e/cargo-llvm-cov/releases/download/v{v}/cargo-llvm-cov-{t}.tar.gz",
                "cargo-llvm-cov")
    if crate == "zizmor":
        t = t.replace("-linux-musl", "-linux-gnu", 1)
        ext = "zip" if win else "tar.gz"
        return f"https://github.com/zizmorcore/zizmor/releases/download/v{v}/zizmor-{t}.{ext}", exe("zizmor")
    if crate == "cargo-dist":
        # The Windows zip has dist.exe at the top, not in a folder.
        if win:
            return (f"https://github.com/axodotdev/cargo-dist/releases/download/v{v}/cargo-dist-{t}.zip",
                    "dist.exe")
        return (f"https://github.com/axodotdev/cargo-dist/releases/download/v{v}/cargo-dist-{t}.tar.xz",
                f"cargo-dist-{t}/dist")
    if crate == "mdbook":
        ext = "zip" if win else "tar.gz"
        return f"https://github.com/rust-lang/mdBook/releases/download/v{v}/mdbook-v{v}-{t}.{ext}", exe("mdbook")
    if crate == "mdbook-d2":
        ext = "zip" if win else "tar.gz"
        return (f"https://github.com/danieleades/mdbook-d2/releases/download/v{v}/mdbook-d2-{t}.{ext}",
                exe("mdbook-d2"))
    raise ValueError(crate)


def installed_version(crate, cmd, pin):
    """The version of the tool PATH finds. One that prints none (NO_VERSION)
    counts as pin when it is there at all."""
    if crate in NO_VERSION:
        return pin if have(cmd.split()[0]) else ""
    return tool_version(cmd)


def cargo_tool(crate, pin, cmd, why, rust_ready):
    """A tool at the version CI pins.

    A missing tool is installed at the pinned version, and so is one at
    another version: it is replaced. The release binary is downloaded where
    there is one for this machine. A download that fails or is refused is
    reported; it is never made up for by compiling. Only where there is no
    binary, or the hashes above are for another version, cargo builds it. A
    build that fails is reported, and the program goes on."""
    if not pin:
        warn(f"{crate}: no pinned version found, skipped")
        return
    fetched = False
    # Installed by this run, so at the pin even if it cannot say so.
    downloaded = False
    # --force: cargo will not replace a binary it did not install itself.
    compile_cmd = ["cargo", "install", "--locked", crate, "--version", pin, "--force"]
    fix_cmd = " ".join(compile_cmd)
    target = tool_target()
    for_v = TOOL_HASHES_FOR.get(crate, "")
    want = TOOL_SHA256.get(f"{crate}:{target}", "") if target else ""
    have_v = installed_version(crate, cmd, pin)
    if want and for_v != pin:
        if have_v != pin and not check_only:
            if rust_ready:
                print(f"  note     {crate}: the hashes are for {for_v}, CI uses {pin}; compiling")
            else:
                print(f"  note     {crate}: the hashes are for {for_v}, CI uses {pin}; "
                      "cargo has to build it, and Rust is not ready")
        want = ""
    if want:
        fix_cmd = "tools/dev-setup.sh"
    if have_v != pin and not check_only:
        if want:
            url, member = tool_archive(crate, pin, target)
            binary = os.path.basename(member)
            if crate in NO_VERSION:
                there_v = pin if os.path.isfile(os.path.join(CARGO_BIN, binary)) else ""
            elif crate in ("cargo-nextest", "cargo-deny", "cargo-fuzz", "cargo-llvm-cov"):
                there_v = version_in_cargo_bin(binary, crate.removeprefix("cargo-"), "--version")
            else:
                there_v = version_in_cargo_bin(binary, "--version")
            # Already downloaded, but PATH does not lead to it: say so below,
            # do not download it again.
            if there_v == pin:
                fetched = True
            elif fetch_tool(crate, pin, target, url, want, member) == 0:
                fetched = downloaded = True
        elif rust_ready:
            downloaded = run(*compile_cmd, fatal=False) == 0
        have_v = installed_version(crate, cmd, pin)
    if have_v == pin and crate in NO_VERSION and not downloaded:
        ok(f"{crate}, which prints no version; CI uses {pin}")
    elif have_v == pin:
        ok(f"{crate} {have_v}")
    elif fetched and not have_v:
        warn(f"{crate} {pin}, {why}; it is in {CARGO_BIN}", f"add {CARGO_BIN} to PATH")
    elif fetched:
        # Another copy comes first on PATH.
        warn(f"{crate} {pin}, have {have_v}, {why}; {pin} is in {CARGO_BIN}", f"put {CARGO_BIN} first in PATH")
    elif not have_v:
        warn(f"{crate} {pin}, {why}", fix_cmd)
    else:
        warn(f"{crate} {pin}, have {have_v}, {why}", fix_cmd)


def pinned_tool(name, pin, have_v, fetched, why, how):
    """The report for actionlint, shellcheck and d2, held to pin exactly."""
    if have_v == pin:
        ok(f"{name} {have_v}")
    elif fetched and not have_v:
        warn(f"{name} {pin}, {why}; it is in {CARGO_BIN}", f"add {CARGO_BIN} to PATH")
    elif fetched:
        warn(f"{name} {pin}, have {have_v}, {why}; {pin} is in {CARGO_BIN}", f"put {CARGO_BIN} first in PATH")
    elif not have_v:
        warn(f"{name} {pin}, {why}", how)
    else:
        warn(f"{name} {pin}, have {have_v}, {why}", how)


def install_actionlint():
    """Returns False if it cannot install; the caller reports."""
    cpu = {"x86_64": "amd64", "amd64": "amd64",  # FreeBSD says amd64
           "aarch64": "arm64", "arm64": "arm64"}.get(machine())
    if cpu is None:
        return False
    plat = f"{OS.lower()}_{cpu}"
    want = ACTIONLINT_SHA256.get(plat)
    if not want:
        return False
    ext = "zip" if OS == "Windows" else "tar.gz"
    return fetch_tool("actionlint", ACTIONLINT_PIN, plat,
                      f"https://github.com/rhysd/actionlint/releases/download/v{ACTIONLINT_PIN}/"
                      f"actionlint_{ACTIONLINT_PIN}_{plat}.{ext}", want, exe("actionlint")) == 0


def shellcheck_plat():
    # ShellCheck's one Windows build is x86_64; Windows on ARM runs it
    # under emulation, so it is the one for both (#725).
    if OS == "Windows":
        return "windows.x86_64"
    cpu = {"x86_64": "x86_64", "amd64": "x86_64", "aarch64": "aarch64", "arm64": "aarch64"}.get(machine())
    return f"{OS.lower()}.{cpu}" if cpu else ""


def install_shellcheck():
    """Returns False if it cannot install; the caller reports."""
    plat = shellcheck_plat()
    want = SHELLCHECK_SHA256.get(plat)
    if not want:
        return False
    if OS == "Windows":
        # One zip, with shellcheck.exe at the top.
        return fetch_tool("shellcheck", SHELLCHECK_PIN, plat,
                          f"https://github.com/koalaman/shellcheck/releases/download/v{SHELLCHECK_PIN}/"
                          f"shellcheck-v{SHELLCHECK_PIN}.zip", want, "shellcheck.exe") == 0
    return fetch_tool("shellcheck", SHELLCHECK_PIN, plat,
                      f"https://github.com/koalaman/shellcheck/releases/download/v{SHELLCHECK_PIN}/"
                      f"shellcheck-v{SHELLCHECK_PIN}.{plat}.tar.gz", want,
                      f"shellcheck-v{SHELLCHECK_PIN}/shellcheck") == 0


def pandoc_plat():
    cpu = machine()
    if OS == "Linux":
        cpu = {"x86_64": "amd64", "aarch64": "arm64", "arm64": "arm64"}.get(cpu)
        return f"linux-{cpu}" if cpu else ""
    if OS == "Darwin":
        cpu = {"x86_64": "x86_64", "arm64": "arm64", "aarch64": "arm64"}.get(cpu)
        return f"{cpu}-macOS" if cpu else ""
    return ""


def install_pandoc(pin):
    """Returns False if it cannot install; the caller reports."""
    plat = pandoc_plat()
    want = PANDOC_SHA256.get(plat)
    if not want:
        return False
    base = f"https://github.com/jgm/pandoc/releases/download/{pin}/pandoc-{pin}-{plat}"
    if OS == "Darwin":
        return fetch_tool("pandoc", pin, plat, base + ".zip", want,
                          f"pandoc-{pin}-{plat.split('-')[0]}/bin/pandoc") == 0
    return fetch_tool("pandoc", pin, plat, base + ".tar.gz", want, f"pandoc-{pin}/bin/pandoc") == 0


def pandoc_version(program):
    """It prints "pandoc 3.14" first: two numbers, where first_version wants three."""
    out = output([program, "--version"], stderr=subprocess.DEVNULL)[1]
    return "\n".join(sed_p(out.split("\n")[0], r"^pandoc(?:\.exe)? +([0-9][0-9.]*).*"))


def d2_plat():
    """d2's name for this machine, as in its archives: linux-amd64 and so on."""
    os_part = {"Linux": "linux", "Darwin": "macos", "Windows": "windows"}.get(OS)
    cpu = {"x86_64": "amd64", "amd64": "amd64", "aarch64": "arm64", "arm64": "arm64"}.get(machine())
    return f"{os_part}-{cpu}" if os_part and cpu else ""


def install_d2():
    """Returns False if it cannot install; the caller reports. Every archive,
    the Windows ones too, is a .tar.gz with d2 in a bin folder."""
    plat = d2_plat()
    want = D2_SHA256.get(plat)
    if not want:
        return False
    return fetch_tool("d2", D2_PIN, plat,
                      f"https://github.com/terrastruct/d2/releases/download/v{D2_PIN}/"
                      f"d2-v{D2_PIN}-{plat}.tar.gz", want, f"d2-v{D2_PIN}/bin/{exe('d2')}") == 0


def zola_plat():
    """Zola's name for this machine, as in its archives; "" where it has none."""
    cpu = {"x86_64": "x86_64", "amd64": "x86_64", "aarch64": "aarch64", "arm64": "aarch64"}.get(machine())
    plat = {("Linux", "x86_64"): "x86_64-unknown-linux-musl",
            ("Linux", "aarch64"): "aarch64-unknown-linux-gnu",
            ("Darwin", "x86_64"): "x86_64-apple-darwin",
            ("Darwin", "aarch64"): "aarch64-apple-darwin",
            ("Windows", "x86_64"): "x86_64-pc-windows-msvc"}.get((OS, cpu), "")
    return plat


def install_zola():
    """Returns False if it cannot install; the caller reports."""
    plat = zola_plat()
    want = ZOLA_SHA256.get(plat)
    if not want:
        return False
    ext = "zip" if OS == "Windows" else "tar.gz"
    return fetch_tool("zola", ZOLA_PIN, plat,
                      f"https://github.com/getzola/zola/releases/download/v{ZOLA_PIN}/"
                      f"zola-v{ZOLA_PIN}-{plat}.{ext}", want, exe("zola")) == 0


def vl_convert_plat():
    """vl-convert's name for this machine, as in its archives; "" where it has none."""
    cpu = {"x86_64": "64", "amd64": "64", "aarch64": "arm64", "arm64": "arm64"}.get(machine())
    return {("Linux", "64"): "linux-64", ("Linux", "arm64"): "linux-aarch64",
            ("Darwin", "64"): "osx-64", ("Darwin", "arm64"): "osx-arm64",
            ("Windows", "64"): "win-64"}.get((OS, cpu), "")


def install_vl_convert():
    """Returns False if it cannot install; the caller reports."""
    plat = vl_convert_plat()
    want = VL_CONVERT_SHA256.get(plat)
    if not want:
        return False
    return fetch_tool("vl-convert", VL_CONVERT_PIN, plat,
                      f"https://github.com/vega/vl-convert/releases/download/v{VL_CONVERT_PIN}/"
                      f"vl-convert_{plat}.zip", want, f"bin/{exe('vl-convert')}") == 0


def install_dx():
    """Returns False if it cannot install; the caller reports."""
    plat = tool_target()
    want = DX_SHA256.get(plat)
    if not want:
        return False
    if plat.endswith("-apple-darwin"):
        release = f"irsync-dev/dioxus/releases/download/{DX_MACOS_RELEASE}"
    else:
        release = f"DioxusLabs/dioxus/releases/download/v{DX_PIN}"
    return fetch_tool("dx", DX_PIN, plat, f"https://github.com/{release}/dx-{plat}.tar.gz", want, "dx") == 0


def shellcheck_version(program):
    """It prints its version on the second line: "version: 0.11.0"."""
    out = output([program, "--version"], stderr=subprocess.DEVNULL)[1]
    return "\n".join(sed_p(out, r"^version: *([0-9][0-9.]*).*"))


def tar_xz_ok():
    """True if tar writes and reads .tar.xz."""
    try:
        d = tempfile.mkdtemp()
    except OSError:
        return False
    try:
        with open(os.path.join(d, "f"), "w") as f:
            f.write("x\n")
        t = os.path.join(d, "t.tar.xz")
        return (status(["tar", "-cJf", t, "-C", d, "f"], quiet=True) == 0
                and status(["tar", "-tJf", t], quiet=True) == 0)
    finally:
        shutil.rmtree(d, ignore_errors=True)


# ---------------------------------------------------------------- Main

def rust():
    """rustup, the toolchains and targets. Returns (rust_ready)."""
    step("Rust (rustup, and tools from their release pages)")

    # rustup is in CARGO_BIN, but PATH does not lead to it. The program goes
    # on with it; the shell that started it will not find it, nor the tools.
    rustup_hidden = False
    if not have("rustup") and os.access(os.path.join(CARGO_BIN, exe("rustup")), os.X_OK):
        os.environ["PATH"] = CARGO_BIN + os.pathsep + os.environ.get("PATH", "")
        rustup_hidden = True
    if rustup_hidden:
        bad(f"rustup on PATH; it is in {CARGO_BIN}, with the tools below", f"add {CARGO_BIN} to PATH")
    elif have("rustup"):
        ok("rustup")
    elif check_only:
        bad("rustup", "tools/dev-setup.sh")
    elif OS == "Windows":
        if not have("curl"):
            bad("curl, to download rustup", hint("curl"))
            sys.exit(1)
        install_rustup_windows()
        os.environ["PATH"] = CARGO_BIN + os.pathsep + os.environ.get("PATH", "")
        ok("rustup (installed; open a new shell to have it on PATH)")
    else:
        if not have("curl"):
            bad("curl, to download rustup", hint("curl"))
            sys.exit(1)
        # The official installer. It adds ~/.cargo/bin to the shell profile.
        curl = subprocess.Popen(["curl", "--proto", "=https", "--tlsv1.2", "-sSf", "https://sh.rustup.rs"],
                                stdout=subprocess.PIPE)
        sh = subprocess.Popen(["sh", "-s", "--", "-y", "--default-toolchain", "none"], stdin=curl.stdout)
        curl.stdout.close()
        sh_rc, curl_rc = sh.wait(), curl.wait()
        # As with pipefail: the pipe fails when either does.
        if sh_rc or curl_rc:
            sys.exit(sh_rc or curl_rc)
        os.environ["PATH"] = CARGO_BIN + os.pathsep + os.environ.get("PATH", "")
        ok("rustup (installed; open a new shell to have it on PATH)")

    rust_ready = False
    channel = ""
    if have("rustup"):
        channel = pins_in("rust-toolchain.toml", r'^channel *= *"(.*)"')
        need = pins_in("Cargo.toml", r'^rust-version *= *"(.*)"')

        def toolchain_ok():
            if status(["rustup", "run", channel, "rustc", "--version"], quiet=True):
                return False
            for component in ("rustfmt", "clippy"):
                rc, out = output(["rustup", "component", "list", "--installed", "--toolchain", channel],
                                 stderr=subprocess.DEVNULL)
                if rc or not any(line.startswith(component) for line in out.split("\n")):
                    return False
            return True

        def rustc_version():
            return field(output(["rustup", "run", channel, "rustc", "--version"])[1], 2)

        if not toolchain_ok() and not check_only:
            run("rustup", "toolchain", "install", channel, "--profile", "minimal",
                "--component", "rustfmt", "--component", "clippy")
        if toolchain_ok():
            have_v = rustc_version()
            if not version_ge(have_v, need) and not check_only:
                run("rustup", "update", channel)
                have_v = rustc_version()
            if version_ge(have_v, need):
                label = f"Rust {have_v}" if channel == have_v else f"Rust {channel} {have_v}"
                ok(f"{label} with rustfmt and clippy (needs {need})")
                rust_ready = True
            else:
                bad(f"Rust {need} or newer, have {have_v}", f"rustup update {channel}")
        else:
            bad(f"Rust {channel} toolchain with rustfmt and clippy",
                f"rustup toolchain install {channel} --profile minimal --component rustfmt --component clippy")

    # llvm-profdata and llvm-cov, which tools/ci.sh coverage reads the
    # tests' counts with. Not in rust-toolchain.toml: only that job needs it.
    if rust_ready and OS != "Windows":
        def llvm_tools_installed():
            rc, out = output(["rustup", "component", "list", "--installed", "--toolchain", channel],
                             stderr=subprocess.DEVNULL)
            return rc == 0 and any(line.startswith("llvm-tools") for line in out.split("\n"))

        if not llvm_tools_installed() and not check_only:
            run("rustup", "component", "add", "--toolchain", channel, "llvm-tools-preview", fatal=False)
        if llvm_tools_installed():
            ok("llvm-tools, for tools/ci.sh coverage")
        else:
            warn("llvm-tools, for tools/ci.sh coverage",
                 f"rustup component add --toolchain {channel} llvm-tools-preview")

    def installed_targets():
        return output(["rustup", "target", "list", "--installed", "--toolchain", channel])

    if rust_ready and OS == "Linux":
        # The release builds (dist build, CI's release-build job) are static musl.
        musl = f"{uname('-m')}-unknown-linux-musl"

        def musl_installed():
            rc, out = installed_targets()
            return rc == 0 and musl in out.split("\n")

        if not musl_installed() and not check_only:
            run("rustup", "target", "add", "--toolchain", channel, musl)
        if musl_installed():
            ok(f"target {musl}")
        else:
            warn(f"target {musl}, for release builds", f"rustup target add --toolchain {channel} {musl}")

    if rust_ready and OS in ("Linux", "Darwin"):
        # The web admin panel is WebAssembly (tools/build-web-app.sh).
        wasm = "wasm32-unknown-unknown"

        def wasm_installed():
            rc, out = installed_targets()
            return rc == 0 and wasm in out.split("\n")

        if not wasm_installed() and not check_only:
            run("rustup", "target", "add", "--toolchain", channel, wasm, fatal=False)
        if wasm_installed():
            ok(f"target {wasm}")
        else:
            warn(f"target {wasm}, for tools/build-web-app.sh", f"rustup target add --toolchain {channel} {wasm}")

    # The targets tools/ci.sh typecheck checks, from tools/typecheck-targets.
    if rust_ready:
        def missing_targets():
            """The listed targets that are not installed."""
            installed = installed_targets()[1].split("\n")
            listed = [line.split()[0] for line in
                      (re.sub(r"#.*", "", line) for line in read("tools/typecheck-targets").split("\n"))
                      if line.split()]
            return [t for t in listed if t not in installed]

        targets = missing_targets()
        if targets and not check_only:
            run("rustup", "target", "add", "--toolchain", channel, *targets, fatal=False)
            targets = missing_targets()
        if not targets:
            ok("targets for tools/ci.sh typecheck")
        else:
            warn(f"targets {' '.join(targets)}, for tools/ci.sh typecheck",
                 f"rustup target add --toolchain {channel} {' '.join(targets)}")

    # The nightly the fuzz targets build with: the one nightly pin. The fuzz
    # jobs run on Linux only; Windows leaves it out.
    if have("rustup") and OS != "Windows":
        nightly = pins_in("fuzz/rust-toolchain.toml", r'^channel = "(.*)"')
        nightly_install = ["rustup", "toolchain", "install", nightly, "--profile", "minimal",
                           "--component", "rust-src", "--component", "miri", "--component", "llvm-tools-preview"]

        def nightly_ok():
            return status(["rustup", "run", nightly, "rustc", "--version"], quiet=True) == 0

        if not nightly_ok() and not check_only:
            run(*nightly_install, fatal=False)
        if nightly_ok():
            ok(f"Rust {nightly} (fuzz/rust-toolchain.toml)")
        else:
            warn(f"Rust {nightly}, for tools/ci.sh fuzz-build", " ".join(nightly_install))
    return rust_ready


def release_tools(rust_ready):
    """The tools from their release pages, held to CI's versions."""
    ci = ".github/workflows/ci.yml"
    nextest_pin = pin_in(ci, r".*cargo-nextest@([0-9.]*).*")
    dist_pin = pins_in("dist-workspace.toml", r'^cargo-dist-version *= *"(.*)"')
    mdbook_pin = pin_in(".github/workflows/site.yml", r"^ *MDBOOK_VERSION: *([0-9.]*).*")
    deny_pin = pin_in(ci, r".*cargo-deny@([0-9.]*).*")
    fuzz_pin = pin_in(ci, r".*cargo-fuzz@([0-9.]*).*")
    zizmor_pin = pin_in(ci, r".*zizmor@([0-9.]*).*")
    cargo_tool("cargo-nextest", nextest_pin, "cargo nextest --version", "for tools/ci.sh check", rust_ready)
    cargo_tool("cargo-deny", deny_pin, "cargo deny --version", "for tools/ci.sh deny", rust_ready)
    if OS != "Windows":
        cargo_tool("cargo-fuzz", fuzz_pin, "cargo fuzz --version", "for tools/ci.sh fuzz-build", rust_ready)
    if OS != "Windows":
        llvm_cov_pin = pin_in(".github/workflows/nightly.yml", r".*cargo-llvm-cov@([0-9.]*).*")
        cargo_tool("cargo-llvm-cov", llvm_cov_pin, "cargo llvm-cov --version", "for tools/ci.sh coverage",
                   rust_ready)
    cargo_tool("zizmor", zizmor_pin, "zizmor --version", "for tools/ci.sh workflows", rust_ready)
    cargo_tool("cargo-dist", dist_pin, "dist --version", "for release builds and tools/ci.sh release-build",
               rust_ready)
    cargo_tool("mdbook", mdbook_pin, "mdbook --version", "to build the book, the site and release builds", rust_ready)
    mdbook_d2_pin = pin_in(".github/workflows/site.yml", r"^ *MDBOOK_D2_VERSION: *([0-9.]*).*")
    cargo_tool("mdbook-d2", mdbook_d2_pin, "mdbook-d2",
               "to draw the book's diagrams, also for release builds", rust_ready)

    actionlint_v = tool_version("actionlint -version")
    actionlint_fetched = False
    if actionlint_v != ACTIONLINT_PIN and not check_only:
        # As for the cargo tools: not again when it is there and PATH hides it.
        if version_in_cargo_bin("actionlint", "-version") == ACTIONLINT_PIN or install_actionlint():
            actionlint_fetched = True
        actionlint_v = tool_version("actionlint -version")
    pinned_tool("actionlint", ACTIONLINT_PIN, actionlint_v, actionlint_fetched, "for tools/ci.sh workflows",
                "tools/dev-setup.sh")

    # Where there is no release binary to download, the package manager.
    shellcheck_how = "tools/dev-setup.sh" if SHELLCHECK_SHA256.get(shellcheck_plat()) else hint("shellcheck")
    shellcheck_v = shellcheck_version("shellcheck")
    shellcheck_fetched = False
    if shellcheck_v != SHELLCHECK_PIN and not check_only:
        # As for the cargo tools: not again when it is there and PATH hides it.
        if shellcheck_version(os.path.join(CARGO_BIN, exe("shellcheck"))) == SHELLCHECK_PIN or install_shellcheck():
            shellcheck_fetched = True
        shellcheck_v = shellcheck_version("shellcheck")
    pinned_tool("shellcheck", SHELLCHECK_PIN, shellcheck_v, shellcheck_fetched, "for tools/ci.sh shell-scripts",
                shellcheck_how)

    # mdbook-d2 runs d2 to draw the book's diagrams. It prints "v0.10.1".
    d2_how = "tools/dev-setup.sh" if D2_SHA256.get(d2_plat()) else hint("d2")
    d2_v = tool_version("d2 --version")
    d2_fetched = False
    if d2_v != D2_PIN and not check_only:
        # As for the cargo tools: not again when it is there and PATH hides it.
        if version_in_cargo_bin(exe("d2"), "--version") == D2_PIN or install_d2():
            d2_fetched = True
        d2_v = tool_version("d2 --version")
    pinned_tool("d2", D2_PIN, d2_v, d2_fetched, "to draw the book's diagrams, also for release builds", d2_how)

    # It prints "zola 0.23.6".
    zola_how = ("tools/dev-setup.sh" if ZOLA_SHA256.get(zola_plat())
                else "Zola has no download for this system, and building the site is not supported on it")
    zola_v = tool_version("zola --version")
    zola_fetched = False
    if zola_v != ZOLA_PIN and not check_only:
        # As for the cargo tools: not again when it is there and PATH hides it.
        if version_in_cargo_bin(exe("zola"), "--version") == ZOLA_PIN or install_zola():
            zola_fetched = True
        zola_v = tool_version("zola --version")
    pinned_tool("zola", ZOLA_PIN, zola_v, zola_fetched, "to build the site", zola_how)

    # It prints "vl-convert 1.9.0".
    vl_how = ("tools/dev-setup.sh" if VL_CONVERT_SHA256.get(vl_convert_plat())
              else "vl-convert has no download for this system, and building the site or the book is not "
                   "supported on it; a release build takes a finished book from IRSYNC_BOOK_DIR")
    vl_v = tool_version("vl-convert --version")
    vl_fetched = False
    if vl_v != VL_CONVERT_PIN and not check_only:
        # As for the cargo tools: not again when it is there and PATH hides it.
        if version_in_cargo_bin(exe("vl-convert"), "--version") == VL_CONVERT_PIN or install_vl_convert():
            vl_fetched = True
        vl_v = tool_version("vl-convert --version")
    pinned_tool("vl-convert", VL_CONVERT_PIN, vl_v, vl_fetched,
                "to draw the book's charts, also for release builds", vl_how)

    # dx builds the web admin panel; only where that is built.
    if OS in ("Linux", "Darwin"):
        dx_how = "tools/dev-setup.sh" if DX_SHA256.get(tool_target()) else f"cargo install --locked dioxus-cli@{DX_PIN}"
        dx_v = tool_version("dx --version")
        dx_fetched = False
        if dx_v != DX_PIN and not check_only:
            if version_in_cargo_bin("dx", "--version") == DX_PIN or install_dx():
                dx_fetched = True
            dx_v = tool_version("dx --version")
        pinned_tool("dx", DX_PIN, dx_v, dx_fetched, "for tools/build-web-app.sh", dx_how)


def install_rustup_windows():
    """rustup-init.exe, the official installer for Windows, run as the Unix
    one is: no toolchain yet (rust-toolchain.toml picks it), and the MSVC
    host, which the shell script would get wrong for Git Bash. It adds
    ~/.cargo/bin to the user's PATH."""
    global fetch_dir
    cpu = "aarch64" if machine() in ("aarch64", "arm64") else "x86_64"
    fetch_dir = tempfile.mkdtemp()
    init = os.path.join(fetch_dir, "rustup-init.exe")
    try:
        rc = status(["curl", "--proto", "=https", "--tlsv1.2", "-fsSL", "-o", init,
                     f"https://static.rust-lang.org/rustup/dist/{cpu}-pc-windows-msvc/rustup-init.exe"])
        if rc:
            sys.exit(rc)
        rc = status([init, "-y", "--default-toolchain", "none", "--default-host", f"{cpu}-pc-windows-msvc"])
        if rc:
            sys.exit(rc)
    finally:
        shutil.rmtree(fetch_dir, ignore_errors=True)
        fetch_dir = ""


def msvc_installed():
    """True if the MSVC C++ build tools are there: cl on PATH (a developer
    prompt), else what vswhere, which comes with every Visual Studio
    installer, finds. cc-rs and rustc find them the same way."""
    if have("cl"):
        return True
    # bash passes no variable whose name is not a shell name, such as
    # ProgramFiles(x86), so the usual place is spelled out too.
    base = os.environ.get("ProgramFiles(x86)") or r"C:\Program Files (x86)"
    vswhere = shutil.which("vswhere") or os.path.join(base, "Microsoft Visual Studio", "Installer", exe("vswhere"))
    rc, out = output([vswhere, "-latest", "-products", "*", "-requires",
                      "Microsoft.VisualStudio.Component.VC.Tools.x86.x64", "-property", "installationPath"],
                     stderr=subprocess.DEVNULL)
    if rc == 0 and out.strip():
        return True
    rc, out = output([vswhere, "-latest", "-products", "*", "-requires",
                      "Microsoft.VisualStudio.Component.VC.Tools.ARM64", "-property", "installationPath"],
                     stderr=subprocess.DEVNULL)
    return rc == 0 and bool(out.strip())


def symlinks_allowed():
    """True if this process may make a symlink: on Windows that takes
    Developer Mode, an elevated process or the symlink privilege."""
    d = tempfile.mkdtemp()
    try:
        os.symlink("target", os.path.join(d, "link"))
        return True
    except OSError:
        return False
    finally:
        shutil.rmtree(d, ignore_errors=True)


# The longest target directory taken as short. The MSVC linker fails on a
# path over 260 characters, and cargo's deepest ones are long: CI uses C:\t.
SHORT_TARGET_DIR = 20


def windows_system_tools():
    """What the Windows jobs need instead of the Unix system tools: tools/ci.sh
    check runs no rsync, pandoc, mandoc or system Python there."""
    step("System tools (Windows)")
    if msvc_installed():
        ok("MSVC build tools")
    else:
        bad("Visual Studio Build Tools with the C++ tools and a Windows SDK",
            'winget install Microsoft.VisualStudio.2022.BuildTools --override '
            '"--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"')
    if have("git"):
        ok("git")
    else:
        bad("git", hint("git"))
    if have("curl"):
        ok("curl")
    else:
        bad("curl", hint("curl"))
    uv_tool()
    if symlinks_allowed():
        ok("symlinks (Developer Mode)")
    else:
        warn("Developer Mode, for the symlink tests; without it they skip",
             "Settings > System > For developers > Developer Mode")
    target = os.environ.get("CARGO_TARGET_DIR") or os.path.join(ROOT, "target")
    if len(target) <= SHORT_TARGET_DIR:
        ok(f"short target directory ({target})")
    else:
        warn(f"a short target directory, have {target}; the MSVC linker fails on long paths",
             "export CARGO_TARGET_DIR=C:/t")


def uv_tool():
    # uv runs the Python programs (foo.py, started by foo.sh or foo.cmd,
    # #389), this one too, and fetches the Python they pin. tools/ci.sh
    # check stops without it. tools/dev-setup.sh, stage 1, has found or
    # fetched one at CI's version (uv@VERSION in ci.yml) or newer; it keeps
    # the hashes. Here it is only reported, as the other tools are.
    uv_pin = pin_in(".github/workflows/ci.yml", r".*[ ,:]uv@([0-9.]*).*")
    uv_for = "for the Python programs (tools/*.py)"
    uv_v = tool_version("uv --version")
    uv_fetched = os.environ.get("DEV_SETUP_UV_FETCHED") == "true"
    if uv_v and version_ge(uv_v, uv_pin):
        ok(f"uv {uv_v}")
    elif uv_fetched and not uv_v:
        bad(f"uv {uv_pin}, {uv_for}; it is in {CARGO_BIN}", f"add {CARGO_BIN} to PATH")
    elif uv_fetched:
        bad(f"uv {uv_pin} or newer, have {uv_v}, {uv_for}; {uv_pin} is in {CARGO_BIN}",
            f"put {CARGO_BIN} first in PATH")
    elif OS == "FreeBSD":
        bad(f"uv {uv_pin} or newer{f', have {uv_v}' if uv_v else ''}, {uv_for}", "sudo pkg install uv")
    elif uv_v:
        bad(f"uv {uv_pin} or newer, have {uv_v}, {uv_for}", "uv self update, or tools/dev-setup.sh")
    else:
        bad(f"uv {uv_pin} or newer, {uv_for}", "tools/dev-setup.sh")


def system_tools():
    if OS == "Windows":
        windows_system_tools()
        return
    step("System tools (install these with your package manager)")

    if have("cc"):
        ok("C compiler (cc)")
    else:
        bad("C compiler (cc)", hint("cc"))
    if have("git"):
        ok("git")
    else:
        bad("git", hint("git"))

    # GNU rsync 3.1+, for the comparison test. macOS ships 2.6.9 or openrsync.
    rsync_v = ""
    if have("rsync"):
        out = output(["rsync", "--version"], stderr=subprocess.DEVNULL)[1].split("\n")[0]
        rsync_v = "\n".join(sed_p(out, r"^rsync *version ([0-9.]*).*"))
    if rsync_v and version_ge(rsync_v, "3.1"):
        ok(f"GNU rsync {rsync_v}")
    else:
        bad(f"GNU rsync 3.1 or newer{f', have {rsync_v}' if rsync_v else ''}", hint("rsync"))

    # pandoc and mandoc build and check the man pages (tools/build-man.sh).
    # tools/ci.sh check stops without them.
    if have("pandoc"):
        ok("pandoc")
    else:
        bad("pandoc, for the man pages", hint("pandoc"))
    if have("mandoc"):
        ok("mandoc")
    else:
        bad("mandoc, for the man pages", hint("mandoc"))
    # The pandoc the text pages are held to. tools/build-man.sh finds it on
    # PATH or in CARGO_BIN, so a system pandoc ahead of it does no harm.
    try:
        pandoc_pin = pin_in("crates/irsync-man/pages/pandoc-version", r"^([0-9][0-9.]*)$")
    except OSError:
        pandoc_pin = ""
    if OS != "Windows" and pandoc_pin == PANDOC_HASHES_FOR and PANDOC_SHA256.get(pandoc_plat()):
        in_cargo_bin = os.path.join(CARGO_BIN, "pandoc")
        found = pandoc_pin in (pandoc_version("pandoc"), pandoc_version(in_cargo_bin))
        if not found and not check_only:
            found = install_pandoc(pandoc_pin)
        if found:
            ok(f"pandoc {pandoc_pin}, for the text man pages")
        else:
            warn(f"pandoc {pandoc_pin}, for the text man pages (crates/irsync-man/pages)",
                 "tools/dev-setup.sh")

    # Python 3.11+ (tomllib), for the release, packaging and site scripts:
    # the system's python3, not the one uv runs this program with.
    py_v = ""
    if have("python3"):
        py_v = field(output(["python3", "--version"], merge=True)[1], 2)
    if py_v and version_ge(py_v, "3.11"):
        ok(f"Python {py_v}")
    else:
        bad(f"Python 3.11 or newer{f', have {py_v}' if py_v else ''}", hint("python3"))

    uv_tool()

    # curl, and a tar that writes and reads .tar.xz, for the tests of the
    # release download (crates/irsync/tests/ssh_release.rs). GNU tar needs the
    # xz program for that; macOS's tar has xz built in.
    if have("curl"):
        ok("curl")
    else:
        bad("curl", hint("curl"))
    if not have("tar"):
        bad("tar", hint("tar"))
    elif tar_xz_ok():
        ok("tar with xz")
    else:
        bad("xz, so tar can write and read .tar.xz", hint("xz"))

    if OS == "Linux":
        if have("musl-gcc"):
            ok("musl-gcc")
        else:
            warn("musl-gcc, for release builds and tools/ci.sh release-build", hint("musl-gcc"))
        if have("strace"):
            ok("strace")
        else:
            warn("strace, for tools/ci.sh release-build", hint("strace"))
        # clang and lld cross-build the arm64 FreeBSD tarball. clang finds
        # ld.lld in its own folder too, where Ubuntu's lld-NN puts it.
        if have("clang") and os.path.isabs(output(["clang", "--print-prog-name=ld.lld"],
                                                  stderr=subprocess.DEVNULL)[1].strip()):
            ok("clang and lld")
        else:
            warn("clang and lld, for tools/ci.sh freebsd-cross", hint("clang"))
    if have("node") and have("npx"):
        ok("node and npx")
    else:
        warn("node and npx, for site/build.sh, site/serve.sh and site/deploy.sh", hint("node"))

    # The shells Tab is pressed in (crates/irsync/tests/press_tab.rs), besides
    # bash. A test skips without its shell, and fails in CI.
    for shell in ["zsh", "fish"]:
        if have(shell):
            ok(shell)
        else:
            warn(f"{shell}, for the tab completion tests", hint(shell))

    # minisign signs releases (.github/scripts/sign-release.sh) and makes the
    # signature test files. Releases get an Ed25519 and a post-quantum
    # signature, and only minisign 2 makes the second kind
    # (ADR-0076-minisign2-signatures). It prints "minisign 2.0.1", with two
    # numbers or three.
    minisign_v = ""
    if have("minisign"):
        out = output(["minisign", "-v"], stderr=subprocess.DEVNULL)[1].split("\n")[0]
        minisign_v = "\n".join(sed_p(out, r"^minisign *([0-9][0-9.]*).*"))
    if minisign_v and version_ge(minisign_v, "2.0"):
        ok(f"minisign {minisign_v}")
    else:
        warn(f"minisign 2 or newer{f', have {minisign_v}' if minisign_v else ''}, to sign releases",
             hint("minisign"))

    if OS == "Linux":
        # nfpm at the version CI installs (.github/scripts/install-packaging-tools.py).
        nfpm_pin = pins_in(".github/scripts/install-packaging-tools.py", r'^NFPM_VERSION = "([0-9.]*)"$')
        nfpm_install = f"go install github.com/goreleaser/nfpm/v2/cmd/nfpm@{'v' + nfpm_pin if nfpm_pin else 'latest'}"
        nfpm_v = tool_version("nfpm --version")
        if not have("nfpm"):
            warn(f"nfpm{' ' + nfpm_pin if nfpm_pin else ''}, for the packaging tests", nfpm_install)
        elif not nfpm_v or not nfpm_pin or nfpm_v == nfpm_pin:
            # A build that does not print its version is taken as it is.
            ok(f"nfpm{' ' + nfpm_v if nfpm_v else ''}")
        else:
            warn(f"nfpm {nfpm_pin}, have {nfpm_v}, for the packaging tests", nfpm_install)
        for t in ["apt-ftparchive", "createrepo_c", "rpm", "rpmsign", "gpg", "dpkg-deb"]:
            if have(t):
                ok(t)
            else:
                warn(f"{t}, for the packaging tests", hint(t))


def checkout():
    step("This checkout")
    hooks = output(["git", "-C", ROOT, "config", "core.hooksPath"], stderr=subprocess.DEVNULL)[1]
    if hooks != ".githooks" and have("git") and not check_only:
        run("git", "-C", ROOT, "config", "core.hooksPath", ".githooks")
        hooks = ".githooks"
    if hooks == ".githooks":
        ok("git hooks from .githooks (formatting checked on push, text man pages on commit)")
    else:
        warn("git hooks", "git config core.hooksPath .githooks")


def leave_uv_environment():
    """uv runs this program in an environment of its own and puts its bin,
    with a python3 in it, first on PATH. The checks are of the system's
    tools, the system's python3 among them, so take it off again."""
    venv = os.environ.pop("VIRTUAL_ENV", None)
    if venv:
        # A Windows environment keeps its programs in Scripts.
        venv_bins = {os.path.normpath(os.path.join(venv, d)) for d in ("bin", "Scripts")}
        path = os.environ.get("PATH", "").split(os.pathsep)
        os.environ["PATH"] = os.pathsep.join(p for p in path if os.path.normpath(p) not in venv_bins)


def main():
    global check_only, OS
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="change nothing; only report")
    check_only = parser.parse_args().check
    sys.stdout.reconfigure(line_buffering=True)
    leave_uv_environment()

    OS = uname("-s")
    # Git Bash, MSYS2 and Cygwin name their Windows version, e.g.
    # MINGW64_NT-10.0-26100; tools/ci.py does the same.
    if OS.startswith(("MINGW", "MSYS", "CYGWIN")):
        OS = "Windows"
    rust_ready = rust()
    release_tools(rust_ready)
    system_tools()
    checkout()

    if not failed:
        print("Ready.")
    else:
        print("Something required is missing; see above.")
    return 1 if failed else 0


def stop(code):
    def handler(signum, frame):
        sys.exit(code)
    return handler


OS = ""

if __name__ == "__main__":
    signal.signal(signal.SIGINT, stop(130))
    signal.signal(signal.SIGTERM, stop(143))
    try:
        sys.exit(main())
    finally:
        if fetch_dir:
            shutil.rmtree(fetch_dir, ignore_errors=True)
