#!/usr/bin/env python3
"""A stand-in for minisign, for the release script tests.

Every call is appended, as a JSON list, to the file named by
FAKE_MINISIGN_LOG.

If FAKE_MINISIGN_REAL names a real minisign, the call is passed on to it.
Otherwise this script signs and verifies by itself. Its signatures are in
minisign's file format and tied to the key pair, but they are sha512 hashes,
not Ed25519: a signature made with one key does not verify with another, and
a changed file or trusted comment does not verify either. That is enough to
test what the scripts do with minisign without needing it installed.

Only the calls the scripts make are understood:
  -v                                  prints FAKE_MINISIGN_VERSION, or
                                      "minisign 2.0.1"
  -S [-s KEY | -E] -t COMMENT -m FILE...
                                      writes FILE.minisig for each FILE, or
                                      FILE.minisig2 with a post-quantum
                                      (SLH-DSA) key, as minisign 2 does
  -V [-H] -Q -p PUBKEY [-x SIG] -m FILE
                                      prints the trusted comment (a legacy
                                      signature always fails, as with -H, and
                                      so does a key of the other kind)

A post-quantum key file has the same layout as an Ed25519 one here, with
"SL" for "Ed" at the start, so the fake treats both alike.
"""
import base64
import hashlib
import json
import os
import subprocess
import sys

args = sys.argv[1:]
with open(os.environ["FAKE_MINISIGN_LOG"], "a") as f:
    f.write(json.dumps(args) + "\n")

real = os.environ.get("FAKE_MINISIGN_REAL")
if real:
    # Not os.execv: on Windows it does not quote the arguments, so a trusted
    # comment with a space in it would arrive as two.
    sys.exit(subprocess.run([real] + args).returncode)


def fail(msg):
    print(msg, file=sys.stderr)
    sys.exit(1)


def opt(name):
    return args[args.index(name) + 1] if name in args else None


def key_line(path):
    with open(path) as f:
        lines = f.read().splitlines()
    if len(lines) < 2 or not lines[0].startswith("untrusted comment:"):
        fail(f"{path}: not a minisign key file")
    return base64.b64decode(lines[1])


def file_hash(path):
    with open(path, "rb") as f:
        return hashlib.sha512(f.read()).digest()


def sign_bytes(pk, data):
    return hashlib.sha512(pk + data).digest()


def default_key():
    """minisign 2's default secret key: with -E the Ed25519 one, else the
    post-quantum one if it is there."""
    pq = os.path.expanduser("~/.minisign/minisign2.key")
    if "-E" not in args and os.path.exists(pq):
        return pq
    return os.path.expanduser("~/.minisign/minisign.key")


if args == ["-v"]:
    print(os.environ.get("FAKE_MINISIGN_VERSION", "minisign 2.0.1"))
elif args[0] == "-S":
    sk = key_line(opt("-s") or default_key())
    pq = sk[:2] == b"SL"
    # The unencrypted secret key (minisign -G -W): the key id at 54, then the
    # Ed25519 secret key, whose second half is the public key.
    keyid, pk = sk[54:62], sk[94:126]
    comment = opt("-t")
    files = args[args.index("-m") + 1:]
    for name in files:
        sig = sign_bytes(pk, file_hash(name))
        glob = sign_bytes(pk, sig + comment.encode())
        with open(name + (".minisig2" if pq else ".minisig"), "w", encoding="utf-8",
                  newline="\n") as f:
            f.write("untrusted comment: signature from fake minisign\n"
                    + base64.b64encode((b"SL" if pq else b"ED") + keyid + sig).decode() + "\n"
                    + f"trusted comment: {comment}\n"
                    + base64.b64encode(glob).decode() + "\n")
elif args[0] == "-V" and "-Q" in args:
    pub = key_line(opt("-p"))
    keyid, pk = pub[2:10], pub[10:42]
    pq = pub[:2] == b"SL"
    name = opt("-m")
    sig_file = opt("-x") or name + (".minisig2" if pq else ".minisig")
    with open(sig_file) as f:
        lines = f.read().splitlines()
    raw = base64.b64decode(lines[1])
    comment = lines[2].removeprefix("trusted comment: ")
    if raw[:2] == b"Ed":
        fail("legacy signature")
    if raw[:2] != (b"SL" if pq else b"ED"):
        fail(f"{sig_file} is not a signature of this key's kind")
    if raw[2:10] != keyid:
        fail(f"Signature key id in {sig_file} is {raw[2:10].hex()}\n"
             f"but the key id in the public key is {keyid.hex()}")
    if raw[10:] != sign_bytes(pk, file_hash(name)):
        fail("Signature verification failed")
    if base64.b64decode(lines[3]) != sign_bytes(pk, raw[10:] + comment.encode()):
        fail("Comment signature verification failed")
    print(comment)
else:
    fail(f"unexpected call {args}")
