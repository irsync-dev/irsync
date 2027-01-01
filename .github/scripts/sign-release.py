#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Signs the draft GitHub Release of VERSION with minisign. With --publish it
then publishes it; without, the release stays a draft you can look at.
VERSION is written without the "v" (1.3.0, 1.3.0-beta.1). The release gate
ends at the draft and says when to run sign-release.sh. Run it on your own
computer: the signing key never goes to GitHub.

It stops at the first failed check:
 1. gh and minisign are there, minisign is 2 or newer (it makes the
    post-quantum signatures), and the post-quantum secret key file is
    there; the version is valid.
 2. The release vVERSION exists and is a draft. Its commit is on the
    branch the release is cut from (release-branch.sh), and the keys file
    here is the same as in that commit, which irsync is built from.
 3. It holds exactly the files a release should have (signatures aside),
    and, for each Tier 3 target, its tarball and .sha256 or neither.
 4. Every checksum in sha256.sum and in the .sha256 files matches.
 5. Every file has an attestation from release-gate.yml, made from that
    commit on release-X.Y (where the gate runs and makes the draft from a
    prerelease run's files, ADR-0045), on a GitHub-hosted runner; a Tier 3
    tarball and its .sha256 one from release-extra.yml, made the same way.
 6. You say yes to the list of files.
 7. minisign signs them all twice, each time in one go (one password
    each), with the trusted comment "irsync vVERSION"
    (ADR-0076-minisign2-signatures): first with the post-quantum (SLH-DSA)
    key into FILE.minisig2, then with the Ed25519 key into FILE.minisig.
    --pq-key picks the post-quantum secret key, by default
    ~/.minisign/minisign2.key. --key picks the Ed25519 one; without it
    minisign is told -E, which uses ~/.minisign/minisign.key.
 8. Every new signature verifies with a key in
    packaging/signing/release-keys.pub, each kind with a key of its kind,
    so a wrong key is caught here.
 9. The signatures are uploaded (replacing old ones). The release is still
    the same one, and GitHub's sha256 of every file and both its
    signatures on it is that of the file that was signed.
10. Only with --publish: the tag must still not exist (a tag pushed by hand
    while the draft waited would take over the release). The release is
    published, must then be immutable with the same files (checked as in
    9), and release-distribute.yml is started. It then re-runs the newest
    staging build of the site, so the site reads this release from its
    tag, and prints how to promote the site to irsync.org; it does not
    start that.

IRSYNC_SIGN_KEYS_FILE replaces release-keys.pub; it is for the tests. It is
still compared with the keys file in the release's commit.
"""
import glob
import hashlib
import os
import re
import shutil
import subprocess
import sys
import tempfile
from collections import Counter

import releaselib as rl

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
REPO = "irsync-dev/irsync"


def die(msg):
    print(f"sign-release.sh: {msg}", file=sys.stderr)
    sys.exit(1)


def sha256_of(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def read_text(path):
    with open(path, "rb") as f:
        return f.read().decode("utf-8", "surrogateescape")


def blank_split(s, maxsplit=0):
    """s split on blanks and tabs, as awk and read split a line."""
    return re.split(r"[ \t]+", s.strip(" \t"), maxsplit=maxsplit) if s.strip(" \t") else []


def head_and_rest(out, n):
    """The first line of out split into n words (the last one taking the
    rest, as read does), and the other lines."""
    first, _, rest = out.partition("\n")
    words = blank_split(first, n - 1)
    return words + [""] * (n - len(words)), [l for l in rest.split("\n")] if rest else []


def bash_quote(s):
    """s quoted as bash's printf %q quotes it, for the usual characters."""
    if s == "":
        return "''"
    if any(not c.isprintable() for c in s):
        return "$'" + s.encode("unicode_escape").decode().replace("'", "\\'") + "'"
    out = []
    for i, c in enumerate(s):
        if (c.isascii() and c.isalnum()) or c in "_./-+:,@%=^" or (c in "~#" and i):
            out.append(c)
        else:
            out.append("\\" + c)
    return "".join(out)


def read_answer():
    """One line from stdin, read a byte at a time as read does, so whatever
    follows it (a password for minisign) stays on stdin. A line typed on
    Windows ends in CR LF; the CR goes too."""
    data = b""
    while True:
        b = os.read(0, 1)
        if not b or b == b"\n":
            break
        data += b
    return data.decode("utf-8", "surrogateescape").strip(" \t\r")


def run(argv):
    sys.stdout.reconfigure(line_buffering=True)
    key = ""
    pq_key = ""
    publish = False
    version = ""
    i = 0
    while i < len(argv):
        a = argv[i]
        if a == "--key":
            if i + 1 >= len(argv):
                raise rl.Usage
            key = argv[i + 1]
            i += 2
        elif a == "--pq-key":
            if i + 1 >= len(argv):
                raise rl.Usage
            pq_key = argv[i + 1]
            i += 2
        elif a == "--publish":
            publish = True
            i += 1
        elif a.startswith("-"):
            raise rl.Usage
        else:
            if version:
                raise rl.Usage
            version = a
            i += 1
    if not version:
        raise rl.Usage

    os.environ["GH_REPO"] = REPO
    keys_file = (os.environ.get("IRSYNC_SIGN_KEYS_FILE")
                 or os.path.join(ROOT, "packaging", "signing", "release-keys.pub"))

    # 1. Tools and version.
    if version.startswith("v"):
        die(f"Give the version without the v: {version[1:]}")
    tag = f"v{version}"
    rl.check_release_tag(tag)
    for tool in ("gh", "minisign"):
        if not shutil.which(tool):
            die(f"needs {tool}, which is not on PATH.")
    r = subprocess.run(rl.program("minisign", "-v"), stdout=subprocess.PIPE,
                       stderr=subprocess.STDOUT, text=True)
    m = re.search(r"minisign (\d+)\.(\d+)", r.stdout)
    if m is None or int(m[1]) < 2:
        die(f"needs minisign 2 or newer, for the post-quantum signatures; 'minisign -v' says: "
            f"{r.stdout.strip()!r}")
    # minisign 2 picks the key by -s; without it, -E means the Ed25519 key.
    # The post-quantum key is always named, so that a missing one can't
    # quietly become the Ed25519 key.
    pq_key = pq_key or os.path.join(os.path.expanduser("~"), ".minisign", "minisign2.key")
    if not os.path.isfile(pq_key):
        die(f"The post-quantum secret key {pq_key} does not exist. Name it with --pq-key "
            "(book/src/contributing/release-signing-key.md).")
    if not os.path.isfile(keys_file):
        die(f"{keys_file} does not exist.")

    # 2. The draft.
    # isImmutable is read here too, only so that a gh too old to know it (it
    # is needed in step 10) fails before anything is signed.
    info = rl.gh("release", "view", tag, "--json",
                 "isDraft,isImmutable,assets,targetCommitish,databaseId",
                 "--jq", '"\\(.isDraft) \\(.targetCommitish) \\(.databaseId)", .assets[].name')
    if info is None:
        die(f"Could not read the GitHub Release {tag} (see the gh error above). An unknown "
            "field isImmutable means gh is too old.")
    (is_draft, commit, rid), assets = head_and_rest(info, 3)
    if is_draft != "true":
        die(f"{tag} is not a draft. Only a draft can be signed: a published release is "
            "immutable. If this script published it but could not start release-distribute.yml, "
            f"start it with: gh workflow run release-distribute.yml --ref {tag} -f tag={tag}")
    if not re.fullmatch(r"[0-9]+", rid):
        die(f"gh gave the release id '{rid}', which is not a number.")
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        die(f"The draft's commit is '{commit}', not a full commit id. release.yml always gives "
            "one; was the draft made by hand?")

    # The commit must be on the branch the release is cut from: "identical" or
    # "ahead" means the branch holds the commit.
    branch = rl.release_branch(version)
    status = rl.gh("api", f"repos/{REPO}/compare/{commit}...{branch}", "--jq", ".status")
    if status is None:
        die(f"Could not compare {commit} with the branch {branch}.")
    if status not in ("identical", "ahead"):
        die(f"The draft's commit {commit} is not on {branch} (GitHub says '{status}'). Not "
            "signing a build of another branch.")

    # The irsync built from the commit trusts the keys in its release-keys.pub.
    # The signatures are checked below against the local file, so the two must
    # agree.
    remote_keys = rl.gh("api", f"repos/{REPO}/contents/packaging/signing/release-keys.pub"
                        f"?ref={commit}", "--jq", ".content | @base64d")
    if remote_keys is None:
        die(f"Could not read packaging/signing/release-keys.pub at {commit}.")
    if remote_keys != read_text(keys_file).rstrip("\n"):
        die(f"{keys_file} is not the same as packaging/signing/release-keys.pub at {commit}, "
            f"which the release is built from. Check out {commit} (or pull) and run this again.")

    # 3. The files. The release must hold exactly these (plus signatures).
    targets = []
    for line in read_text(os.path.join(ROOT, "dist-workspace.toml")).splitlines():
        m = re.match(r"targets *= *\[(.*)\]", line)
        if m:
            s = (m[1] + line[m.end():]).replace('"', "").replace(" ", "").replace(",", " ")
            targets += s.split()
    if not targets:
        die("found no targets in dist-workspace.toml.")
    files = []
    for t in targets:
        # dist packs Windows builds as zips, the others as tarballs.
        archive = f"irsync-{t}.zip" if t.endswith("-windows-msvc") else f"irsync-{t}.tar.xz"
        files += [archive, archive + ".sha256"]
    files += ["source.tar.gz", "source.tar.gz.sha256", "irsync-installer.sh",
              "irsync-installer.ps1", "irsync.rb",
              "sha256.sum", "dist-manifest.json"]
    names = [a for a in assets if a]
    # The Tier 3 tarballs release-extra.yml may have added (ADR-0045): each
    # with its .sha256, or not at all.
    for t in rl.EXTRA_TARGETS:
        pair = [f"irsync-{t}.tar.xz", f"irsync-{t}.tar.xz.sha256"]
        if any(p in names for p in pair):
            files += pair

    want = sorted(files)
    want_set = set(want)
    have = sorted(a for a in names if not a.endswith((".minisig", ".minisig2")))
    missing = sorted((Counter(want) - Counter(have)).elements())
    extra = sorted((Counter(have) - Counter(want)).elements())
    # An old signature is fine (it is replaced), but only for a release file.
    for name in names:
        for suffix in (".minisig", ".minisig2"):
            if name.endswith(suffix) and name.removesuffix(suffix) not in want_set:
                extra.append(name)
    if missing or extra:
        if missing:
            print(f"{tag} is missing these files:\n" + "\n".join(missing), file=sys.stderr)
        if extra:
            print(f"{tag} has files a release should not have:\n" + "\n".join(extra),
                  file=sys.stderr)
        die(f"Not signing: the files on {tag} are not what release.yml makes.")

    with tempfile.TemporaryDirectory() as tmp:
        return sign(tmp, tag, version, commit, rid, key, pq_key, publish, keys_file, files,
                    want_set)


def signer(name):
    """The workflow that attests a release file: release-extra.yml for a
    Tier 3 tarball, the release gate for the rest (ADR-0045)."""
    extra = {f"irsync-{t}.tar.xz{s}" for t in rl.EXTRA_TARGETS for s in ("", ".sha256")}
    return "release-extra.yml" if name in extra else "release-gate.yml"


def sign(tmp, tag, version, commit, rid, key, pq_key, publish, keys_file, files, want_set):
    d = os.path.join(tmp, "files")
    os.mkdir(d)
    print(f"Downloading the files of {tag}...")
    if subprocess.run(rl.program("gh", "release", "download", tag, "--dir", d)).returncode:
        die(f"Could not download the files of {tag}.")
    for old in glob.glob(os.path.join(glob.escape(d), "*.minisig*")):
        os.remove(old)
    paths = []
    for f in files:
        if not os.path.isfile(os.path.join(d, f)):
            die(f"{f} was not downloaded.")
        paths.append(os.path.join(d, f))

    # 4. Checksums.
    bad = []
    for f in files:
        if f.endswith(".sha256"):
            content = read_text(os.path.join(d, f))
            words = blank_split(content.split("\n")[0]) if content else []
            s = words[0] if words else ""
            if sha256_of(os.path.join(d, f.removesuffix(".sha256"))) != s:
                bad.append(f"{f.removesuffix('.sha256')} (in {f})")
    if os.path.getsize(os.path.join(d, "sha256.sum")) == 0:
        die("sha256.sum is empty.")
    # Every line, also the last one when it has no newline at the end.
    lines = read_text(os.path.join(d, "sha256.sum")).split("\n")
    if lines[-1] == "":
        lines.pop()
    for line in lines:
        words = blank_split(line, 1)
        if not words:
            continue
        s, name = words[0], (words[1] if len(words) > 1 else "")
        name = name.removeprefix("*")
        if name not in want_set:
            die(f"sha256.sum names {name}, which is not a release file.")
        if sha256_of(os.path.join(d, name)) != s:
            bad.append(f"{name} (in sha256.sum)")
    if bad:
        print("".join(f"  {b}\n" for b in bad), end="", file=sys.stderr)
        die("Not signing: the checksum of these files does not match.")

    # 5. Build attestations.
    print("Checking the build attestations...")
    for f in files:
        r = subprocess.run(rl.program("gh", "attestation", "verify", os.path.join(d, f), "--repo", REPO,
                            "--signer-workflow", f"{REPO}/.github/workflows/{signer(f)}",
                            "--source-digest", commit,
                            "--source-ref", f"refs/heads/{rl.release_branch(version)}",
                            "--deny-self-hosted-runners"),
                           stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        if r.returncode:
            sys.stderr.buffer.write(r.stdout)
            sys.stderr.flush()
            die(f"Not signing: the build attestation of {f} does not verify.")

    # 6. Ask.
    print()
    print(f"Release: {tag} (draft)")
    print(f"Commit:  {commit}")
    print("Files:")
    for f in files:
        print(f"  {f}")
    print("Sign these files? [y/N] ", end="", flush=True)
    if read_answer() not in ("y", "Y", "yes", "Yes", "YES"):
        die("Nothing signed.")

    # 7. Sign, all files in one go per key (one password prompt each). The
    # key file decides what minisign writes: FILE.minisig2 for a
    # post-quantum key, FILE.minisig for an Ed25519 one. Step 8 finds a key
    # given in the wrong place, as the file it should have made is missing.
    print("Signing with the post-quantum key...")
    if subprocess.run(rl.program("minisign", "-S", "-s", pq_key, "-t", f"irsync {tag}", "-m",
                       *paths)).returncode:
        die("minisign failed with the post-quantum key; nothing was uploaded.")
    print("Signing with the Ed25519 key...")
    sign_key = ["-s", key] if key else ["-E"]
    if subprocess.run(rl.program("minisign", "-S", *sign_key, "-t", f"irsync {tag}", "-m",
                       *paths)).returncode:
        die("minisign failed with the Ed25519 key; nothing was uploaded.")

    # 8. Check every signature against the public keys, one key at a time.
    keys_dir = os.path.join(tmp, "keys")
    os.mkdir(keys_dir)
    n = 0
    for line in read_text(keys_file).splitlines():
        if line.startswith("untrusted comment:"):
            n += 1
        if n and blank_split(line):
            with open(os.path.join(keys_dir, f"{n}.pub"), "a", encoding="utf-8",
                      errors="surrogateescape") as out:
                out.write(line + "\n")
    keys = sorted(glob.glob(os.path.join(glob.escape(keys_dir), "*.pub")))
    if not keys:
        die(f"{keys_file} holds no key.")
    # Line 2 of a signature file starts with the kind, in base64: "RU" is
    # "ED", a prehashed Ed25519 signature (the legacy kind, "Ed", is refused
    # by irsync); "U0" is "SL", a post-quantum one. -H checks the first too;
    # this second look does not rely on minisign.
    kinds = [(".minisig2", "U0", "post-quantum", "--pq-key"), (".minisig", "RU", "Ed25519", "--key")]
    for f in files:
        for suffix, prefix, kind, flag in kinds:
            sig = os.path.join(d, f + suffix)
            if not os.path.isfile(sig):
                die(f"minisign wrote no {f}{suffix}. Does {flag} name the {kind} secret key? "
                    "Nothing was uploaded.")
            comment = None
            for k in keys:
                # -H: accept only a prehashed signature (post-quantum ones are).
                r = subprocess.run(rl.program("minisign", "-V", "-H", "-Q", "-p", k, "-x", sig,
                                              "-m", os.path.join(d, f)),
                                   stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
                if r.returncode == 0:
                    comment = r.stdout.rstrip("\n")
                    break
            if comment is None:
                die(f"The signature {f}{suffix} does not verify with any key in {keys_file}. Does "
                    f"{flag} name the {kind} secret key? Nothing was uploaded.")
            if comment != f"irsync {tag}":
                die(f"The signature {f}{suffix} has the trusted comment '{comment}', not "
                    f"'irsync {tag}'. Nothing was uploaded.")
            sig_lines = read_text(sig).split("\n")
            if len(sig_lines) < 2 or sig_lines[1][:2] != prefix:
                die(f"The signature {f}{suffix} is not a prehashed {kind} signature. Use "
                    "minisign 2, without -l. Nothing was uploaded.")

    # 9. Upload, then check what is on the release.

    def check_release(draft, note):
        """Checks that the release is still release rid, that isDraft is draft
        (and, when it is false, that it is immutable), and that it holds
        exactly the signed files and their signatures, by GitHub's sha256 of
        each. note is added to every error message."""
        out = rl.gh("release", "view", tag, "--json", "isDraft,isImmutable,databaseId,assets",
                    "--jq", '"\\(.isDraft) \\(.isImmutable) \\(.databaseId)", '
                    '(.assets[] | "\\(.digest) \\(.name)")')
        if out is None:
            die(f"Could not read {tag}. {note}")
        (is_d, is_i, now), digests = head_and_rest(out, 3)
        if now != rid:
            die(f"{tag} is now release {now}, not {rid}, the one that was checked and signed. "
                f"{note}")
        if is_d != draft:
            die(f"{tag} should have isDraft = {draft}, but gh says {is_d}. {note}")
        if draft == "false" and is_i != "true":
            die(f"{tag} should now be immutable, but gh says isImmutable = {is_i}. Check the "
                f"repository's immutable releases setting. {note}")
        expect = []
        for f in files:
            p = os.path.join(d, f)
            expect += [f"sha256:{sha256_of(p)} {f}", f"sha256:{sha256_of(p + '.minisig')} {f}.minisig",
                       f"sha256:{sha256_of(p + '.minisig2')} {f}.minisig2"]
        bad = [line.split(" ", 1)[1] for line in expect if line not in digests]
        count = sum(1 for line in digests if line)
        if count != len(expect):
            bad.append(f"(it holds {count} files, not {len(expect)})")
        if bad:
            print("".join(f"  {b}\n" for b in bad), end="", file=sys.stderr)
            die(f"These files on {tag} are missing or are not the ones that were signed. {note}")

    sigs = [os.path.join(d, f + s) for f in files for s in (".minisig", ".minisig2")]
    if subprocess.run(rl.program("gh", "release", "upload", tag, "--clobber", *sigs)).returncode:
        die("The upload failed. The release is still a draft; run this script again.")
    check_release("true", "Not publishing; the release is still a draft. Check it, then run this "
                  "script again.")
    print(f"Signed {tag} and uploaded the signatures.")

    if not publish:
        print("The release is still a draft. Check it on GitHub, then publish it (this signs it "
              "again):")
        # The command as it was typed: the stand-in sign-release.sh runs this
        # program from the same directory.
        cmd = [os.path.join(os.path.dirname(sys.argv[0]), "sign-release.sh")]
        if key:
            cmd += ["--key", key]
        cmd += ["--pq-key", pq_key]
        print("".join(f" {bash_quote(a)}" for a in [*cmd, "--publish", version]))
        return 0

    # 10. Publish. The tag must not exist yet: publishing the draft creates it.
    tags = rl.gh("api", "--paginate", f"repos/{REPO}/git/matching-refs/tags/{tag}",
                 "--jq", '.[].ref | ltrimstr("refs/tags/")')
    if tags is None:
        die(f"Could not look up the tag {tag}. The release is still a draft.")
    if tag in tags.split("\n"):
        die(f"The tag {tag} exists, but its release is still a draft: someone pushed the tag by "
            "hand. Not publishing. Delete the draft and release the next version.")
    # Not "gh release edit --draft=false": that marks every release Latest,
    # even a patch on an older line. make_latest=legacy lets GitHub decide by
    # date and version, as "gh release create" does.
    if subprocess.run(rl.program("gh", "api", "-X", "PATCH", f"repos/{REPO}/releases/{rid}",
                       "-F", "draft=false", "-f", "make_latest=legacy"),
                      stdout=subprocess.DEVNULL).returncode:
        die(f"Publishing {tag} failed. It is signed; run this script again.")
    check_release("false", "It was published; check it on GitHub. release-distribute.yml has not "
                  "been started.")
    print(f"Published {tag}.")

    if subprocess.run(rl.program("gh", "workflow", "run", "release-distribute.yml", "--ref", tag,
                       "-f", f"tag={tag}")).returncode:
        die("Could not start release-distribute.yml. Start it with: gh workflow run "
            f"release-distribute.yml --ref {tag} -f tag={tag}")
    print(f"Started release-distribute.yml for {tag}: packages, Homebrew and release notes.")
    # Keep main off a version crates.io has (ADR-0047).
    print("Move main past the release, with a pull request of its own (the script stops when "
          "main is past it already):")
    print("  git switch main && git pull --ff-only && git fetch --tags")
    print("  .github/scripts/bump-version.sh --dev")

    # Rebuild the staging site. It has shown this version since its bump was
    # merged, built from the branch, which may have moved on since. Now the tag
    # exists, so a build reads the release from the tag, and the promote job
    # accepts it (book/src/contributing/website.md). The release is published
    # either way: a site that cannot be rebuilt is a message, not a failure.
    site_run = rl.gh("run", "list", "--workflow", "site.yml", "--branch", "main",
                     "--event", "push", "--limit", "1", "--json", "databaseId",
                     "--jq", ".[0].databaseId // empty")
    if site_run and subprocess.run(rl.program("gh", "run", "rerun", site_run)).returncode == 0:
        print(f"Rebuilding the staging site (run {site_run}), so it shows {tag} as published.")
    else:
        print("Could not rebuild the staging site. Wait until its newest run on main is "
              "finished, then re-run it:")
        print("  gh run list --workflow site.yml --branch main --event push --limit 1")
        print("  gh run rerun <its id>")
        print("If GitHub refuses (a run can be re-run for 30 days), any push to main that "
              "touches site/ or book/ rebuilds it.")
    # The site is promoted by hand.
    print(f"To put {tag} on irsync.org: wait for that run, check that https://dev.irsync.org/ "
          "shows it, then run:")
    print("  gh workflow run site.yml --ref main")
    return 0


if __name__ == "__main__":
    rl.main(run, "sign-release.sh [--key PATH] [--pq-key PATH] [--publish] VERSION", __doc__)
