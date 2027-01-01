"""Tests for packaging/container/image.py (ADR-0055): the build context it
lays out from the release tarballs, and the buildx command it runs. The
build itself needs docker; publish-container.yml builds and checks the
image."""
import hashlib
import importlib.util
import io
import os
import subprocess
import sys
import tarfile
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
SCRIPT = os.path.join(ROOT, "packaging", "container", "image.py")
DOCKERFILE = os.path.join(ROOT, "packaging", "container", "Dockerfile")


def load():
    spec = importlib.util.spec_from_file_location("image", SCRIPT)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


image = load()


def make_tarball(folder, target, files=("irsync", "fileset", "LICENSE"), sha=None):
    path = os.path.join(folder, f"irsync-{target}.tar.xz")
    with tarfile.open(path, "w:xz") as tar:
        for name in files:
            data = f"{name} for {target}\n".encode()
            info = tarfile.TarInfo(f"irsync-{target}/{name}")
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
    with open(path, "rb") as f:
        digest = sha or hashlib.sha256(f.read()).hexdigest()
    with open(path + ".sha256", "w") as f:
        f.write(f"{digest} *irsync-{target}.tar.xz\n")


def run(*args):
    return subprocess.run([sys.executable, SCRIPT, *args], capture_output=True, text=True)


class ContextTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.archives = os.path.join(self.tmp.name, "archives")
        os.mkdir(self.archives)
        self.out = os.path.join(self.tmp.name, "ctx")

    def tearDown(self):
        self.tmp.cleanup()

    def test_lays_out_both_platforms(self):
        for target in image.ARCHES.values():
            make_tarball(self.archives, target)
        r = run("context", self.archives, self.out)
        self.assertEqual(r.returncode, 0, r.stderr)
        for arch, target in image.ARCHES.items():
            for name in ("irsync", "fileset", "LICENSE"):
                with open(os.path.join(self.out, arch, name)) as f:
                    self.assertEqual(f.read(), f"{name} for {target}\n")
        for v in ("volumes/config", "volumes/state", "shared/data"):
            self.assertTrue(os.path.isdir(os.path.join(self.out, v)), v)
        with open(os.path.join(self.out, "Dockerfile")) as a, open(DOCKERFILE) as b:
            self.assertEqual(a.read(), b.read())

    def test_refuses_a_tarball_that_does_not_match_its_checksum(self):
        make_tarball(self.archives, image.ARCHES["amd64"])
        make_tarball(self.archives, image.ARCHES["arm64"], sha="0" * 64)
        r = run("context", self.archives, self.out)
        self.assertEqual(r.returncode, 1)
        self.assertIn("does not match its .sha256", r.stderr)
        self.assertFalse(os.path.exists(self.out))

    def test_refuses_a_missing_tarball(self):
        make_tarball(self.archives, image.ARCHES["amd64"])
        r = run("context", self.archives, self.out)
        self.assertEqual(r.returncode, 1)
        self.assertIn("not found", r.stderr)
        self.assertFalse(os.path.exists(self.out))

    def test_refuses_a_tarball_without_a_binary(self):
        make_tarball(self.archives, image.ARCHES["amd64"])
        make_tarball(self.archives, image.ARCHES["arm64"], files=("irsync", "LICENSE"))
        r = run("context", self.archives, self.out)
        self.assertEqual(r.returncode, 1)
        self.assertIn("fileset", r.stderr)

    def test_refuses_an_existing_folder(self):
        os.mkdir(self.out)
        r = run("context", self.archives, self.out)
        self.assertEqual(r.returncode, 1)
        self.assertIn("exists", r.stderr)


class BuildCommandTests(unittest.TestCase):
    def test_push_builds_both_platforms_by_digest(self):
        cmd = image.build_command("ctx", "1.2.3", "abc", "1766000000", push="ghcr.io/x/y")
        self.assertIn("--platform", cmd)
        self.assertEqual(cmd[cmd.index("--platform") + 1], "linux/amd64,linux/arm64")
        out = cmd[cmd.index("--output") + 1]
        for opt in ("name=ghcr.io/x/y", "push-by-digest=true", "push=true", "rewrite-timestamp=true"):
            self.assertIn(opt, out.split(","))
        # BuildKit's own attestations stay off: ours go on the index.
        self.assertIn("--provenance=false", cmd)
        self.assertIn("--sbom=false", cmd)
        self.assertIn("index,manifest:org.opencontainers.image.version=1.2.3", cmd)
        self.assertIn("org.opencontainers.image.created=2025-12-17T19:33:20Z", cmd)
        self.assertIn("org.opencontainers.image.revision=abc", cmd)
        self.assertIn("org.opencontainers.image.source=https://github.com/irsync-dev/irsync", cmd)

    def test_load_builds_amd64_only(self):
        cmd = image.build_command("ctx", "1.2.3", "abc", "0", load="irsync:test")
        self.assertEqual(cmd[cmd.index("--platform") + 1], "linux/amd64")
        self.assertIn("type=docker,name=irsync:test", cmd[cmd.index("--output") + 1])
        self.assertNotIn("--annotation", cmd)

    def test_build_refuses_a_bad_epoch_or_no_output(self):
        r = run("build", "ctx", "1.2.3", "abc", "yesterday", "--load", "x")
        self.assertEqual(r.returncode, 1)
        self.assertEqual(run("build", "ctx", "1.2.3", "abc", "0", "--builder", "b").returncode, 2)
        self.assertEqual(run("build", "ctx", "1.2.3", "abc", "0", "--push", "a", "--load", "b")
                         .returncode, 2)


class DockerfileTests(unittest.TestCase):
    def setUp(self):
        with open(DOCKERFILE) as f:
            self.text = f.read()

    def test_base_is_pinned_by_digest(self):
        froms = [l for l in self.text.splitlines() if l.startswith("FROM ")]
        self.assertEqual(len(froms), 1)
        self.assertRegex(froms[0], r"^FROM \S+:\S+@sha256:[0-9a-f]{64}$")

    def test_runs_as_the_unprivileged_user_with_its_folders(self):
        self.assertIn(f"USER {image.UID}:{image.UID}", self.text)
        self.assertIn(f"--chown={image.UID}:{image.UID}", self.text)
        self.assertIn("XDG_CONFIG_HOME=/config", self.text)
        self.assertIn("XDG_STATE_HOME=/state", self.text)

    def test_any_user_may_enter_data(self):
        # #1322: with --user, the folders mounted under /data stay in reach.
        self.assertIn("--chmod=0700 volumes/ /", self.text)
        self.assertIn("--chmod=0755 shared/ /", self.text)

    def test_tells_irsync_it_runs_in_a_container(self):
        # #1199: only folders mounted from outside are exported.
        self.assertIn("ENV IRSYNC_CONTAINER=1", self.text)

    def test_runs_serve_setup_and_declares_the_panels_port(self):
        # ADR-0059: one container runs the daemon and the panel.
        self.assertIn('CMD ["serve", "--setup", "-vv"]', self.text)
        self.assertIn("EXPOSE 8733/tcp", self.text)

    def test_checks_its_own_health(self):
        # #1322: there is no shell or curl in the image.
        self.assertRegex(self.text, r"(?m)^HEALTHCHECK ")
        self.assertIn('CMD ["/usr/local/bin/irsync", "health"]', self.text)


if __name__ == "__main__":
    unittest.main()
