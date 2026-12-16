#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Checks that the Mac tarballs of a release carry Developer ID signed
binaries (ADR-0048), on any system: it reads the signature out of the
Mach-O files itself, without codesign.

  macos-signature.sh TARBALL...

Each TARBALL (irsync-TARGET.tar.xz) must hold irsync and fileset, and each
of them, in every architecture it has, must be signed:
- not ad hoc, with a CMS signature from a "Developer ID Application"
  certificate, issued by Apple's Developer ID Certification Authority;
- for the team in packaging/signing/apple-team-id;
- with the hardened runtime and a secure timestamp, which notarization
  needs;
- with the identifier org.irsync.NAME (packaging/dist/macos_signing.py).

It can't check that Apple accepted the notarization; the build that signs
fails unless it did. It doesn't check the signature's cryptography either:
macOS does that, and a binary that fails it doesn't run. This catches an
unsigned or wrongly signed build before it is released by accident.
"""
import lzma
import os
import re
import struct
import sys
import tarfile

import releaselib as rl

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
TEAM_FILE = "packaging/signing/apple-team-id"
BINARIES = ("irsync", "fileset")
IDENTIFIER_PREFIX = "org.irsync."

MH_MAGIC_64 = 0xFEEDFACF
FAT_MAGIC = 0xCAFEBABE
FAT_MAGIC_64 = 0xCAFEBABF
LC_CODE_SIGNATURE = 0x1D
SUPERBLOB = 0xFADE0CC0
CODEDIRECTORY = 0xFADE0C02
BLOBWRAPPER = 0xFADE0B01
SLOT_CODEDIRECTORY = 0
SLOT_CMS = 0x10000
CS_ADHOC = 0x2
CS_RUNTIME = 0x10000
# id-aa-timeStampToken (1.2.840.113549.1.9.16.2.14), as DER: an RFC 3161
# timestamp from Apple's server in the CMS signature's unsigned attributes.
TIMESTAMP_OID = bytes.fromhex("060b2a864886f70d010910020e")


class Bad(Exception):
    pass


def slices(data):
    """The thin Mach-O images in data: data itself, or each slice of a
    universal binary."""
    if len(data) < 8:
        raise Bad("too short to be a Mach-O file")
    (magic,) = struct.unpack_from(">I", data)
    if magic in (FAT_MAGIC, FAT_MAGIC_64):
        (n,) = struct.unpack_from(">I", data, 4)
        out = []
        for i in range(n):
            if magic == FAT_MAGIC:
                _, _, off, size, _ = struct.unpack_from(">iiIII", data, 8 + 20 * i)
            else:
                _, _, off, size, _, _ = struct.unpack_from(">iiQQII", data, 8 + 32 * i)
            out.append(data[off:off + size])
        return out
    return [data]


def signature(image):
    """The code signature (a SuperBlob) of a thin 64-bit Mach-O image."""
    (magic,) = struct.unpack_from("<I", image)
    if magic != MH_MAGIC_64:
        raise Bad(f"not a 64-bit Mach-O file (magic {magic:#x})")
    ncmds, _ = struct.unpack_from("<II", image, 16)
    off = 32
    for _ in range(ncmds):
        cmd, size = struct.unpack_from("<II", image, off)
        if cmd == LC_CODE_SIGNATURE:
            dataoff, datasize = struct.unpack_from("<II", image, off + 8)
            return image[dataoff:dataoff + datasize]
        if size < 8:
            raise Bad("a load command is broken")
        off += size
    raise Bad("not signed at all")


def blobs(sig):
    """The SuperBlob's blobs, by slot."""
    magic, _, count = struct.unpack_from(">III", sig)
    if magic != SUPERBLOB:
        raise Bad(f"the signature is not a SuperBlob (magic {magic:#x})")
    out = {}
    for i in range(count):
        slot, off = struct.unpack_from(">II", sig, 12 + 8 * i)
        _, length = struct.unpack_from(">II", sig, off)
        out[slot] = sig[off:off + length]
    return out


def cstring(blob, off):
    end = blob.index(b"\0", off)
    return blob[off:end].decode("utf-8", "replace")


def check_image(image, name, team):
    """Raises Bad unless image is signed as the module doc says."""
    found = blobs(signature(image))
    cd = found.get(SLOT_CODEDIRECTORY)
    if not cd or struct.unpack_from(">I", cd)[0] != CODEDIRECTORY:
        raise Bad("the signature has no code directory")
    version, flags = struct.unpack_from(">II", cd, 8)
    if flags & CS_ADHOC:
        raise Bad("signed ad hoc, not with a Developer ID")
    (ident_off,) = struct.unpack_from(">I", cd, 20)
    ident = cstring(cd, ident_off)
    if ident != IDENTIFIER_PREFIX + name:
        raise Bad(f"identifier {ident!r}, not {IDENTIFIER_PREFIX + name!r}")
    got_team = ""
    if version >= 0x20200:
        (team_off,) = struct.unpack_from(">I", cd, 48)
        if team_off:
            got_team = cstring(cd, team_off)
    if got_team != team:
        raise Bad(f"team {got_team or '(none)'}, not {team}")
    if not flags & CS_RUNTIME:
        raise Bad("no hardened runtime")
    cms = found.get(SLOT_CMS, b"")
    if len(cms) <= 8 or struct.unpack_from(">I", cms)[0] != BLOBWRAPPER:
        raise Bad("no CMS signature")
    if b"Developer ID Application: " not in cms or f"({team})".encode() not in cms:
        raise Bad("the CMS signature has no Developer ID Application certificate of the team")
    if b"Developer ID Certification Authority" not in cms:
        raise Bad("the certificate is not from Apple's Developer ID Certification Authority")
    if TIMESTAMP_OID not in cms:
        raise Bad("no secure timestamp")


def check_binary(data, name, team):
    for image in slices(data):
        check_image(image, name, team)


def check_tarball(path, team):
    """The problems with one tarball, as lines; empty when it is fine."""
    problems = []
    try:
        with lzma.open(path) as xz, tarfile.open(fileobj=xz, mode="r|") as tar:
            seen = set()
            for member in tar:
                name = os.path.basename(member.name)
                if name not in BINARIES or not member.isfile():
                    continue
                seen.add(name)
                try:
                    check_binary(tar.extractfile(member).read(), name, team)
                except (Bad, struct.error, ValueError, IndexError) as e:
                    msg = str(e) if isinstance(e, Bad) else f"broken signature ({e})"
                    problems.append(f"{path}: {member.name}: {msg}")
    except (OSError, lzma.LZMAError, tarfile.TarError) as e:
        return [f"{path}: cannot read it: {e}"]
    for name in BINARIES:
        if name not in seen:
            problems.append(f"{path}: has no {name}")
    return problems


def read_team():
    try:
        with open(os.path.join(ROOT, TEAM_FILE), encoding="utf-8") as f:
            team = f.read().strip()
    except OSError as e:
        rl.fail(f"{TEAM_FILE}: {e.strerror}")
    if not re.fullmatch(r"[A-Z0-9]{10}", team):
        rl.fail(f"{TEAM_FILE} must hold the 10-character Apple team ID, not {team!r}")
    return team


def run(argv):
    if not argv or any(a.startswith("-") for a in argv):
        raise rl.Usage
    team = read_team()
    problems = [p for path in argv for p in check_tarball(path, team)]
    for p in problems:
        rl.error(p)
    if problems:
        return 1
    for path in argv:
        print(f"{path}: irsync and fileset are Developer ID signed for team {team}")
    return 0


if __name__ == "__main__":
    rl.main(run, "macos-signature.sh TARBALL...", __doc__)
