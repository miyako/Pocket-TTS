import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
import sys


ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
SPEC = importlib.util.spec_from_file_location("test_4d_layout_runner", ROOT / "scripts/test_4d.py")
RUNNER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(RUNNER)
CONFIG = json.loads((ROOT / "template.json").read_text(encoding="utf-8"))
REPOSITORY = CONFIG["repository"]
CLI = CONFIG["cli"]


class HostComponentLayoutTests(unittest.TestCase):
    def make_contents_component(self, root):
        installed = root / "Components" / (REPOSITORY + ".4dbase")
        contents = installed / "Contents"
        (contents / "Resources/bin/macOS").mkdir(parents=True)
        (contents / "Libraries").mkdir()
        (contents / (REPOSITORY + ".4DZ")).write_bytes(b"compiled-component")
        (contents / "Resources/bin/macOS" / CLI).write_bytes(b"native-helper")
        (contents / "Libraries/lib4d-arm64.dylib").write_bytes(b"runtime-library")
        return installed

    def test_contents_runtime_view_preserves_exact_bytes_and_removes_duplicate(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            installed = self.make_contents_component(root)
            contents = installed / "Contents"
            archived = {
                path.relative_to(contents).as_posix(): path.read_bytes()
                for path in contents.rglob("*") if path.is_file()
            }
            layout, compiled = RUNNER._prepare_host_component(installed, REPOSITORY)
            self.assertTrue(layout)
            self.assertFalse(installed.exists())
            self.assertEqual(compiled, root / "Components" / (REPOSITORY + ".4DZ"))
            self.assertEqual(compiled.read_bytes(), archived[REPOSITORY + ".4DZ"])
            for relative in ("Resources/bin/macOS/" + CLI, "Libraries/lib4d-arm64.dylib"):
                self.assertEqual((root / "Components" / relative).read_bytes(), archived[relative])

    def test_legacy_component_is_left_in_place(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            installed = root / "Components" / (REPOSITORY + ".4dbase")
            (installed / "Resources/bin/macOS").mkdir(parents=True)
            (installed / (REPOSITORY + ".4DZ")).write_bytes(b"compiled-component")
            layout, compiled = RUNNER._prepare_host_component(installed, REPOSITORY)
            self.assertFalse(layout)
            self.assertEqual(compiled, installed / (REPOSITORY + ".4DZ"))
            self.assertTrue(installed.is_dir())

    def test_runtime_view_rejects_changed_or_missing_files(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / "source"
            destination = root / "destination"
            source.mkdir()
            destination.mkdir()
            (source / "payload").write_bytes(b"expected")
            (destination / "payload").write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "bytes differ"):
                RUNNER._assert_same_tree(source, destination)
            (destination / "payload").write_bytes(b"expected")
            (destination / "extra").write_bytes(b"unexpected")
            with self.assertRaisesRegex(ValueError, "inventory differs"):
                RUNNER._assert_same_tree(source, destination)

    def test_contents_layout_requires_runtime_libraries(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            installed = self.make_contents_component(root)
            (installed / "Contents/Libraries/lib4d-arm64.dylib").unlink()
            (installed / "Contents/Libraries").rmdir()
            with self.assertRaisesRegex(ValueError, "requires .*Resources and Libraries"):
                RUNNER._prepare_host_component(installed, REPOSITORY)


if __name__ == "__main__":
    unittest.main()
