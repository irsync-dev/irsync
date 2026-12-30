"""Tests of site/deploy.py: what it refuses before it deploys."""

import importlib.util
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SPEC = importlib.util.spec_from_file_location("deploy", Path(__file__).resolve().parents[1] / "deploy.py")
deploy = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(deploy)


class DraftTests(unittest.TestCase):
    def test_a_build_with_drafts_is_not_deployed(self):
        with tempfile.TemporaryDirectory() as d, mock.patch.object(deploy, "run") as run, \
                mock.patch.object(deploy.shutil, "which", return_value="npx"):
            deploy.worker_deploy(d, "irsync-dev")
            run.assert_called_once()
            (Path(d) / "DRAFTS").write_text("x", encoding="utf-8")
            with self.assertRaisesRegex(deploy.Fail, "shows drafts"):
                deploy.worker_deploy(d, "irsync-dev")
            run.assert_called_once()


if __name__ == "__main__":
    unittest.main()
