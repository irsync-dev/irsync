"""Tests of tools/build-web-app.py's stand-in for rustc's wrapper, which
gives each crate a hash that is the same on every machine (#1040)."""
import importlib.util
import os
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
SPEC = importlib.util.spec_from_file_location(
    "build_web_app", os.path.join(HERE, "..", "build-web-app.py"))
web_app = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(web_app)

PKG = {"CARGO_PKG_NAME": "wasm-bindgen", "CARGO_PKG_VERSION": "0.2.130"}


def rustc(home, *, metadata="2ba144142f078ab4", target="wasm32-unknown-unknown",
          features=("default", "std")):
    args = ["/rustup/bin/rustc", "--crate-name", "wasm_bindgen", "--edition=2021",
            f"{home}/registry/src/index.crates.io-x/wasm-bindgen-0.2.130/src/lib.rs",
            "--crate-type", "lib", "-C", "opt-level=s"]
    for f in features:
        args += ["--cfg", f'feature="{f}"']
    args += ["-C", f"metadata={metadata}", "-C", "extra-filename=-cf5e9c301cb2528e"]
    if target:
        args += ["--target", target]
    args += ["--extern", f"cfg_if={home}/target/libcfg_if-b455bb588d454d9e.rmeta"]
    return args


class RustcWrapperTest(unittest.TestCase):
    def key(self, argv, home="/home/a/.cargo", web="/home/a/irsync/web", env=PKG):
        with mock.patch.dict(os.environ, env):
            return web_app.rustc_wrapper_key(argv[1:], home, web)

    def test_same_on_two_machines(self):
        # Another home, another checkout, another hash from Cargo (it holds
        # the system of the machine): the same key.
        a = self.key(rustc("/home/a/.cargo"), "/home/a/.cargo", "/home/a/irsync/web")
        b = self.key(rustc("/Users/b/.cargo", metadata="f6489944513b81cd"),
                     "/Users/b/.cargo", "/Users/b/work/irsync/web")
        self.assertEqual(a, b)

    def test_workspace_source_is_named_from_web(self):
        a = ["rustc", "--crate-name", "irsync_web_ui", "/home/a/irsync/web/irsync-web-ui/src/lib.rs"]
        b = ["rustc", "--crate-name", "irsync_web_ui", "/Users/b/irsync/web/irsync-web-ui/src/lib.rs"]
        self.assertEqual(self.key(a, web="/home/a/irsync/web"),
                         self.key(b, web="/Users/b/irsync/web"))

    def test_differs_by_what_makes_crates_differ(self):
        base = self.key(rustc("/c"), "/c")
        self.assertNotEqual(base, self.key(rustc("/c", target=None), "/c"), "for the machine")
        self.assertNotEqual(base, self.key(rustc("/c", features=("default",)), "/c"), "features")
        self.assertNotEqual(base, self.key(rustc("/c"), "/c",
                                           env=dict(PKG, CARGO_PKG_VERSION="0.2.131")), "version")

    def test_only_the_metadata_changes(self):
        argv = rustc("/c")
        with mock.patch.dict(os.environ, PKG):
            out = web_app.rustc_wrapper_args(argv, "/c", "/w")
        self.assertEqual(len(out), len(argv))
        changed = [(a, b) for a, b in zip(argv, out) if a != b]
        self.assertEqual(len(changed), 1)
        self.assertEqual(changed[0][1], "metadata=" + self.key(argv, "/c", "/w"))
        self.assertIn("extra-filename=-cf5e9c301cb2528e", out)

    def test_dx_before_rustc_is_kept(self):
        argv = ["/opt/dx", *rustc("/c")]
        with mock.patch.dict(os.environ, PKG):
            out = web_app.rustc_wrapper_args(argv, "/c", "/w")
        self.assertEqual(out[:2], ["/opt/dx", "/rustup/bin/rustc"])

    def test_rustc_by_name_is_found_in_path(self):
        # Cargo passes a bare "rustc" when its rustc is not rustup's own
        # proxy, as on the dedicated runners (ADR-0066-dedicated-runners)
        with mock.patch.object(web_app.os, "execvp") as execvp, \
                mock.patch.object(web_app.os, "execv", side_effect=FileNotFoundError):
            web_app.rustc_wrapper(["rustc", "-vV"])
        execvp.assert_called_once_with("rustc", ["rustc", "-vV"])

    def test_without_metadata_nothing_changes(self):
        argv = ["/rustup/bin/rustc", "-vV"]
        self.assertEqual(web_app.rustc_wrapper_args(argv, "/c", "/w"), argv)


if __name__ == "__main__":
    unittest.main()
