#!/bin/sh
# Install irsync: find the newest release for a channel and run its installer.
#
#   curl -LsSf https://irsync.org/install.sh | sh
#   curl -LsSf https://irsync.org/install.sh | sh -s -- --beta
#
# Channels: stable by default; --beta also allows beta releases; --alpha allows
# alpha and beta. --require-signature fails if the installer's signature
# cannot be checked (no irsync with verify-signature, no minisign and no
# OpenSSL 1.1.1 or newer) instead of only warning. These three flags must come first, in any order. The first
# other argument and everything after it go to the release's own installer
# unchanged; --require-signature is never passed on.
#
# For maintainers only: --untrusted-release-testing VERSION installs the draft
# release vVERSION before it is signed and published, with gh (logged in as a
# maintainer, who alone can see a draft). It checks no signature, since a
# draft has none yet, and says so loudly; the release installer still checks
# the tarball against its checksum. It cannot go with --require-signature.
# See "Trying the draft" in book/src/contributing/releasing.md.
#
# For tests only: IRSYNC_INSTALL_RELEASES_FILE reads the releases JSON from a
# file instead of GitHub, IRSYNC_INSTALL_DRY_RUN=1 prints what would be
# installed instead of downloading it, IRSYNC_INSTALL_DOWNLOAD_DIR reads
# irsync-installer.sh and its signatures (.minisig, .minisig2) from that
# directory instead of downloading them, and IRSYNC_INSTALL_PUBLIC_KEYS and
# IRSYNC_INSTALL_PQ_PUBLIC_KEYS (one key per line) replace the built-in
# Ed25519 and post-quantum public keys.
set -eu

# --untrusted-release-testing: install the draft release v$draft with gh.
install_draft() {
  if [ -n "$require_signature" ]; then
    die "--untrusted-release-testing installs a draft, which has no signatures yet; it cannot go with --require-signature"
  fi
  case $draft in
    v*) die "give the version without the v: ${draft#v}" ;;
  esac
  if ! printf '%s\n' "$draft" |
       grep -Eqx '[0-9]{1,9}\.[0-9]{1,9}\.[0-9]{1,9}(-(alpha|beta)\.[0-9]{1,9})?'; then
    die "$draft is not a release version (X.Y.Z, X.Y.Z-beta.N or X.Y.Z-alpha.N)"
  fi
  tag=v$draft
  command -v gh >/dev/null 2>&1 ||
    die "--untrusted-release-testing needs gh, logged in to GitHub as a maintainer: only they can see a draft release"
  is_draft=$(gh release view "$tag" --repo "$repo" --json isDraft --jq .isDraft) ||
    die "could not find the release $tag (see gh's message above). Is gh logged in as a maintainer?"
  if [ "$is_draft" != true ]; then
    die "$tag is published, not a draft: install it without --untrusted-release-testing"
  fi
  say "WARNING: installing the DRAFT release $tag for testing."
  say "WARNING: it is not signed yet, so NO SIGNATURE IS CHECKED. Only the checksums"
  say "WARNING: in the draft's own installer are. Never use this on a machine you"
  say "WARNING: care about, or for a release that is not yours to test."
  tmp=$(mktemp -d "${TMPDIR:-/tmp}/irsync-install.XXXXXX")
  trap 'rm -rf "$tmp"' EXIT
  # The installer and every tarball: the installer picks its own.
  gh release download "$tag" --repo "$repo" --dir "$tmp" \
    --pattern irsync-installer.sh --pattern 'irsync-*.tar.xz' >&2 ||
    die "could not download the draft's files with gh"
  [ -f "$tmp/irsync-installer.sh" ] || die "the draft $tag has no irsync-installer.sh"
  IRSYNC_INSTALLER_ARCHIVE_DIR=$tmp sh "$tmp/irsync-installer.sh" "$@"
}

# Everything runs inside main, called on the last line, so a download cut short
# under `curl | sh` runs nothing.
main() {
  repo=irsync-dev/irsync
  api="https://api.github.com/repos/$repo/releases?per_page=100"
  page="https://github.com/$repo/releases"

  say() { printf 'irsync: %s\n' "$*" >&2; }
  die() { say "$*"; exit 1; }

  # The public keys of irsync's release signatures, one per line: the key
  # lines of packaging/signing/release-keys.pub. test_keys_match_release_keys_file
  # keeps the two in sync. The Ed25519 keys (.minisig) and the post-quantum
  # ones (.minisig2) are kept apart: an older irsync given a post-quantum key
  # stops with an error (ADR-0076-minisign2-signatures, decision 4).
  keys="RWR6ngoFwyY7D9i4MAL2T4n1UkGwrCdSGA/SMowtANaffYWkTZdrAtAZ"
  pq_keys="U0yReumm9aZu5BRF+vrLUJPu/aBsSRrv9s1AwK7jTDD5gBtNyQOXOQG2"
  if [ -n "${IRSYNC_INSTALL_PUBLIC_KEYS-}" ]; then
    keys=$IRSYNC_INSTALL_PUBLIC_KEYS
  fi
  if [ -n "${IRSYNC_INSTALL_PQ_PUBLIC_KEYS-}" ]; then
    pq_keys=$IRSYNC_INSTALL_PQ_PUBLIC_KEYS
  fi
  # The first release with signatures. The ones before it are listed by name
  # below and never installed: they can't be checked, and an attacker who can
  # change releases could delete the newer ones to make the script pick one.
  first_signed=v0.1.0-beta.5

  channel=stable
  require_signature=
  draft=
  while [ $# -gt 0 ]; do
    case $1 in
      --beta) channel=beta ;;
      --alpha) channel=alpha ;;
      --require-signature) require_signature=1 ;;
      --untrusted-release-testing)
        [ $# -ge 2 ] || die "--untrusted-release-testing needs a version, such as 1.2.0-beta.3"
        draft=$2
        shift ;;
      *) break ;;
    esac
    shift
  done

  if [ -n "$draft" ]; then
    install_draft "$@"
    return
  fi

  # HTTPS only, also after a redirect: a redirect to plain HTTP would let
  # anyone on the network path swap the download.
  fetch() { # URL: print the body on stdout
    if command -v curl >/dev/null 2>&1; then
      curl --proto '=https' --tlsv1.2 -fsSL "$1"
    elif command -v wget >/dev/null 2>&1; then
      wget --https-only -qO- "$1"
    else
      die "need curl or wget to download releases"
    fi
  }

  # BusyBox wget (Alpine's default) has no --https-only. Checked here, before
  # any download, so the message isn't lost inside a $(fetch ...).
  if ! command -v curl >/dev/null 2>&1 && command -v wget >/dev/null 2>&1 &&
     ! wget --help 2>&1 | grep -q -- --https-only; then
    die "this wget cannot refuse plain HTTP downloads; install curl and run again"
  fi

  unreachable() {
    die "could not reach GitHub to list releases. Check your network; GitHub also
  limits anonymous requests (the rate limit), so try again later. Releases are
  listed at $page"
  }

  if [ -n "${IRSYNC_INSTALL_RELEASES_FILE-}" ]; then
    releases=$(cat "$IRSYNC_INSTALL_RELEASES_FILE" 2>/dev/null) || unreachable
  else
    releases=$(fetch "$api") || unreachable
  fi

  # Each tag becomes a sortable record: X Y Z rank N tag, with rank
  # alpha=0 < beta=1 < stable=2. Tags of any other shape are ignored, and so
  # are numbers longer than 9 digits, which some awks can't hold.
  tag=$(printf '%s\n' "$releases" |
    grep -o '"tag_name"[[:space:]]*:[[:space:]]*"[^"]*"' |
    sed 's/.*:[[:space:]]*"\([^"]*\)"$/\1/' |
    grep -E '^v[0-9]{1,9}\.[0-9]{1,9}\.[0-9]{1,9}(-(alpha|beta)\.[0-9]{1,9})?$' |
    awk -v channel="$channel" '
      {
        t = $0
        v = substr(t, 2)
        rank = 2; n = 0
        i = index(v, "-")
        if (i) {
          pre = substr(v, i + 1); v = substr(v, 1, i - 1)
          split(pre, p, ".")
          rank = (p[1] == "alpha") ? 0 : 1
          n = p[2] + 0
        }
        if (channel == "stable" && rank < 2) next
        if (channel == "beta" && rank < 1) next
        split(v, x, ".")
        if (!found || newer(x[1] + 0, x[2] + 0, x[3] + 0, rank, n)) {
          found = 1; b[1] = x[1] + 0; b[2] = x[2] + 0; b[3] = x[3] + 0
          b[4] = rank; b[5] = n; best = t
        }
      }
      function newer(a1, a2, a3, a4, a5) {
        if (a1 != b[1]) return a1 > b[1]
        if (a2 != b[2]) return a2 > b[2]
        if (a3 != b[3]) return a3 > b[3]
        if (a4 != b[4]) return a4 > b[4]
        return a5 > b[5]
      }
      END { if (found) print best }
    ')

  if [ -z "$tag" ]; then
    if [ "$channel" = stable ]; then
      die "no stable release yet. To install a pre-release, run again with --alpha. Releases are listed at $page"
    fi
    die "no release found. Releases are listed at $page"
  fi

  url="https://github.com/$repo/releases/download/$tag/irsync-installer.sh"

  if [ -n "${IRSYNC_INSTALL_DRY_RUN-}" ]; then
    printf 'would install %s %s' "$tag" "$url"
    for a in "$@"; do printf ' %s' "$a"; done
    printf '\n'
    exit 0
  fi

  # The releases from before signing, by name: no arithmetic to get wrong.
  case $tag in
    v0.1.0-alpha.*|v0.1.0-beta.[1-4])
      die "$tag is from before $first_signed, the first signed release, so its installer can't be checked; not installing it. Releases are listed at $page" ;;
  esac

  # Every release from v0.1.0-beta.13 on also has a post-quantum signature,
  # .minisig2. The ones before it, by name: no arithmetic to get wrong.
  case $tag in
    v0.1.0-alpha.*|v0.1.0-beta.[1-9]|v0.1.0-beta.1[0-2]) pq_release= ;;
    *) pq_release=1 ;;
  esac

  # Which tool checks the signature. First one that knows the post-quantum
  # kind: an irsync whose verify-signature names .minisig2, or minisign 2.
  # Then irsync if it has verify-signature (older ones do not), minisign 0.x,
  # OpenSSL if it can (1.1.1 or newer: Ed25519, BLAKE2b and pkeyutl -rawin;
  # macOS's LibreSSL can't), else none. OpenSSL is on most Linux systems, so
  # a first install there is checked too.
  verifier=none
  pq_tool=
  irsync_help=
  if command -v irsync >/dev/null 2>&1; then
    irsync_help=$(irsync verify-signature --help 2>&1) || irsync_help=
  fi
  minisign_major=
  if command -v minisign >/dev/null 2>&1; then
    # "minisign 2.0.1", or "minisign 0.11"
    minisign_major=$(minisign -v 2>/dev/null | sed -n '1s/^minisign \([0-9][0-9]*\)\..*/\1/p')
    [ -n "$minisign_major" ] || minisign_major=0
  fi
  case $irsync_help in *.minisig2*) has_pq_irsync=1 ;; *) has_pq_irsync= ;; esac
  if [ -n "$has_pq_irsync" ]; then
    verifier=irsync pq_tool=1
  elif [ -n "$minisign_major" ] && [ "$minisign_major" -ge 2 ]; then
    verifier=minisign pq_tool=1
  elif case $irsync_help in *minisign*) true ;; *) false ;; esac; then
    verifier=irsync
  elif [ -n "$minisign_major" ]; then
    verifier=minisign
  elif command -v openssl >/dev/null 2>&1 &&
       openssl genpkey -algorithm ED25519 >/dev/null 2>&1 &&
       printf '' | openssl dgst -blake2b512 -binary >/dev/null 2>&1 &&
       openssl pkeyutl -help 2>&1 | grep -q -- -rawin; then
    verifier=openssl
  elif [ -n "$require_signature" ]; then
    die "cannot check the installer's signature: install minisign, or drop --require-signature"
  else
    say "cannot check the installer's signature (install minisign or OpenSSL to check it); relying on HTTPS and checksums"
  fi

  say "installing $tag"
  # Download to a file first: a failed download must not run as an empty script.
  tmp=$(mktemp -d "${TMPDIR:-/tmp}/irsync-install.XXXXXX")
  trap 'rm -rf "$tmp"' EXIT
  get() { # URL FILE: download, or copy from the test directory
    if [ -n "${IRSYNC_INSTALL_DOWNLOAD_DIR-}" ]; then
      cat "$IRSYNC_INSTALL_DOWNLOAD_DIR/${1##*/}" >"$2" 2>/dev/null
    else
      fetch "$1" >"$2"
    fi
  }
  get "$url" "$tmp/installer.sh" || die "could not download $url"

  bad_signature() {
    die "the signature of $url does not match: not running it. Please report this at https://github.com/irsync-dev/irsync/blob/main/SECURITY.md"
  }
  # A tool that knows the post-quantum kind checks only the .minisig2 of a
  # release that has one, against only the post-quantum keys: a good .minisig
  # is no stand-in for it (ADR-0076-minisign2-signatures, "The rule every
  # checker follows"). Everything else checks the .minisig.
  if [ -n "$pq_tool" ] && [ -n "$pq_release" ]; then
    sig_ext=.minisig2 check_keys=$pq_keys kind="post-quantum signature"
  else
    sig_ext=.minisig check_keys=$keys kind=signature
  fi
  sig=$tmp/installer.sh$sig_ext
  # irsync's own message, if any, stays on stderr.
  verify_irsync() {
    set --
    for k in $check_keys; do set -- "$@" --public-key "$k"; done
    irsync verify-signature "$@" --trusted-comment "irsync $tag" \
      --signature "$sig" "$tmp/installer.sh" >/dev/null
  }
  verify_minisign() {
    for k in $check_keys; do
      # -H: only a prehashed signature passes. Not -q: it hides the comment.
      if out=$(minisign -V -H -P "$k" -x "$sig" \
                 -m "$tmp/installer.sh" 2>/dev/null); then
        # Any failure is a bad signature (1), never irsync's usage error (2).
        printf '%s\n' "$out" | grep -qxF "Trusted comment: irsync $tag" || return 1
        return 0
      fi
    done
    return 1
  }
  # minisign's format, checked by hand: a key is base64 of "Ed", an 8-byte
  # key id and the 32-byte Ed25519 key. Line 2 of the signature is base64 of
  # "ED" (prehashed: the signature is over the file's BLAKE2b-512), the key id
  # and the 64-byte signature; line 4 signs that signature followed by the
  # trusted comment. A wrong key fails the check, so the key id is not
  # compared.
  verify_openssl() {
    # "RU" is base64 for "ED": the legacy, not prehashed, kind is refused.
    case $(sed -n 2p "$sig") in RU*) ;; *) return 1 ;; esac
    [ "$(sed -n 3p "$sig")" = "trusted comment: irsync $tag" ] || return 1
    sed -n 2p "$sig" | openssl base64 -d -A >"$tmp/sig.bin" 2>/dev/null || return 1
    tail -c 64 "$tmp/sig.bin" >"$tmp/sig1"
    sed -n 4p "$sig" | openssl base64 -d -A >"$tmp/sig2" 2>/dev/null || return 1
    openssl dgst -blake2b512 -binary "$tmp/installer.sh" >"$tmp/hash" || return 1
    { cat "$tmp/sig1"; printf '%s' "irsync $tag"; } >"$tmp/global"
    for k in $keys; do
      printf '%s' "$k" | openssl base64 -d -A >"$tmp/key.bin" 2>/dev/null || continue
      # The DER header of an Ed25519 public key, then the key itself.
      { printf '\060\052\060\005\006\003\053\145\160\003\041\000'
        tail -c 32 "$tmp/key.bin"; } >"$tmp/key.der"
      if openssl pkeyutl -verify -pubin -keyform DER -inkey "$tmp/key.der" -rawin \
           -in "$tmp/hash" -sigfile "$tmp/sig1" >/dev/null 2>&1 &&
         openssl pkeyutl -verify -pubin -keyform DER -inkey "$tmp/key.der" -rawin \
           -in "$tmp/global" -sigfile "$tmp/sig2" >/dev/null 2>&1; then
        return 0
      fi
    done
    return 1
  }
  case $verifier in
    irsync|minisign|openssl)
      get "$url$sig_ext" "$sig" ||
        die "missing signature: could not download $url$sig_ext"
      "verify_$verifier" && status=0 || status=$?
      case $status in
        # The check required exactly this trusted comment, so it is the
        # signed one.
        0) say "good $kind on irsync-installer.sh (checked with $verifier), trusted comment: irsync $tag"
           if [ -n "$pq_release" ] && [ -z "$pq_tool" ]; then
             say "this release also has a post-quantum signature; install minisign 2 or a newer irsync to check that one instead"
           fi ;;
        # Exit 2 is irsync's usage error: it could not check, not a bad signature.
        2) die "irsync could not check the signature (see above); install minisign, or update irsync, and run again" ;;
        *) bad_signature ;;
      esac
      ;;
  esac

  sh "$tmp/installer.sh" "$@"
}

main "$@"
