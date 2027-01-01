"""Execute original-dispatch versus prepared-release SHA contract tests."""
import os
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import release_source


class DispatchShaTests(unittest.TestCase):
    def test_release_checkout_uses_prepared_sha_and_preserves_dispatch(self):
        dispatch = "a" * 40
        prepared = "b" * 40
        env = {
            "GITHUB_EVENT_NAME": "workflow_dispatch",
            "GITHUB_REF": "refs/heads/main",
            "GITHUB_SHA": dispatch,
            "DISPATCH_SHA": dispatch,
            "RELEASE_SHA": prepared,
        }
        def fake_git(root, *arguments):
            if arguments[0] == "check-ref-format":
                return ""
            if arguments[0] == "rev-parse":
                return prepared
            if arguments[0] == "status":
                return ""
            raise AssertionError(arguments)
        with patch.object(release_source, "git", side_effect=fake_git):
            ref, revision = release_source.dispatch_source(Path("."), env)
        self.assertEqual(ref, "refs/heads/main")
        self.assertEqual(revision, prepared)

    def test_github_sha_fallback_and_mismatched_dispatch_fail_closed(self):
        dispatch = "a" * 40
        prepared = "b" * 40
        env = {
            "GITHUB_EVENT_NAME": "workflow_dispatch",
            "GITHUB_REF": "refs/heads/main",
            "GITHUB_SHA": dispatch,
            "RELEASE_SHA": prepared,
        }
        def fake_git(root, *arguments):
            if arguments[0] == "check-ref-format":
                return ""
            if arguments[0] == "rev-parse":
                return prepared
            if arguments[0] == "status":
                return ""
            raise AssertionError(arguments)
        with patch.object(release_source, "git", side_effect=fake_git):
            _, revision = release_source.dispatch_source(Path("."), env)
        self.assertEqual(revision, prepared)
        mismatched = dict(env, DISPATCH_SHA=dispatch, GITHUB_SHA="c" * 40)
        with patch.object(release_source, "git", side_effect=fake_git):
            with self.assertRaisesRegex(ValueError, "does not match"):
                release_source.dispatch_source(Path("."), mismatched)

    def test_signing_helpers_use_dispatch_not_prepared_sha(self):
        dispatch = "a" * 40
        prepared = "b" * 40
        env = {"DISPATCH_SHA": dispatch, "GITHUB_SHA": dispatch, "RELEASE_SHA": prepared}
        with patch.dict(os.environ, env, clear=False):
            for name in ("windows_signing", "release_assets"):
                try:
                    module = __import__(name)
                except ImportError:
                    continue
                if not hasattr(module, "dispatch_revision"):
                    continue
                if name == "windows_signing":
                    self.assertEqual(module.dispatch_revision(), dispatch)
                else:
                    self.assertEqual(module.dispatch_revision(prepared), dispatch)


if __name__ == "__main__":
    unittest.main()
