"""Windows signing tests use synthetic PE files and central evidence fixtures."""
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import struct
import sys
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
sys.path.insert(0, str(ROOT / "tests"))
import build_provenance
import test_delivery
import windows_signing

VERIFY_ARTIFACT_METADATA = windows_signing.verify_artifact_metadata


def unsigned_pe():
    data = bytearray(512)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 60, 64)
    data[64:68] = b"PE\0\0"
    struct.pack_into("<H", data, 68, 0x8664)
    struct.pack_into("<H", data, 84, 240)
    struct.pack_into("<H", data, 88, 0x20B)
    struct.pack_into("<I", data, 88 + 108, 16)
    return bytes(data)


def signed_pe(data):
    output = bytearray(data)
    offset = (len(output) + 7) // 8 * 8
    output.extend(bytes(offset - len(output)))
    output.extend(struct.pack("<IHH", 16, 0x200, 2) + b"signhere")
    struct.pack_into("<II", output, 88 + 144, offset, 16)
    struct.pack_into("<I", output, 88 + 64, 42)
    return bytes(output)


class WindowsSigningTests(unittest.TestCase):
    def setUp(self):
        self.fixture = test_delivery.DeliveryTests("test_matrix_only_selected_language")
        self.fixture.setUp()
        self.addCleanup(self.fixture.doCleanups)
        self.root = self.fixture.root
        self.binary = self.root / "build/windows-x64/example-cli.exe"
        self.binary.parent.mkdir()
        self.binary.write_bytes(unsigned_pe())
        self.revision = "a" * 40
        self.env = patch.dict(os.environ, {
            "RELEASE_SHA": self.revision,
            "WINDOWS_SIGNING": "true",
            "GITHUB_REPOSITORY": "owner/example-component",
            "GITHUB_REPOSITORY_ID": "123456",
            "GITHUB_REPOSITORY_OWNER_ID": "654321",
            "GITHUB_TOKEN": "synthetic-token",
            "GITHUB_RUN_ID": "789012",
            "GITHUB_RUN_ATTEMPT": "2",
            "INPUT_UNSIGNED_ARTIFACT_ID": "345678",
            "INPUT_UNSIGNED_ARTIFACT_DIGEST": "sha256:" + "1" * 64,
            "SIGNED_ARTIFACT_ID": "456789",
            "SIGNED_ARTIFACT_DIGEST": "sha256:" + "2" * 64,
        })
        self.env.start()
        self.addCleanup(self.env.stop)
        for module in (windows_signing, build_provenance):
            mock = patch.object(module, "commit", return_value=self.revision)
            mock.start()
            self.addCleanup(mock.stop)
        metadata = patch.object(
            windows_signing, "verify_artifact_metadata", side_effect=self.artifact_metadata)
        metadata.start()
        self.addCleanup(metadata.stop)
        build_provenance.record(self.root, "windows-x64", self.binary, True, "test")
        self.signed_dir = self.root / "build/central-signed"

    @staticmethod
    def sha256(data):
        return hashlib.sha256(data).hexdigest()

    def artifact_metadata(self, artifact_id, artifact_digest, label):
        return {
            "id": artifact_id,
            "name": "windows-" + label + "-789012-2",
            "digest": artifact_digest,
            "run_id": "789012",
            "repository_id": "123456",
            "head_sha": self.revision,
            "size_in_bytes": 100 if label == "unsigned" else 200,
        }

    def central_artifact(self):
        original = self.binary.read_bytes()
        signed = signed_pe(original)
        self.signed_dir.mkdir(parents=True)
        (self.signed_dir / "original").mkdir()
        (self.signed_dir / "signed").mkdir()
        (self.signed_dir / "original/example-cli.exe").write_bytes(original)
        (self.signed_dir / "signed/example-cli.exe").write_bytes(signed)
        source = {
            "repository": "owner/example-component",
            "repository_id": "123456",
            "owner_id": "654321",
            "workflow_ref": "owner/example-component/.github/workflows/build.yml@refs/heads/main",
            "service_workflow_ref": (
                "miyako/4d-windows-signing/.github/workflows/sign-windows.yml"
                "@64b109de5473650452815bffe045dc2006abfaf4"),
            "ref": "refs/heads/main",
            "event": "workflow_dispatch",
            "commit": self.revision,
            "run_id": "789012",
            "run_attempt": "2",
            "artifact_id": "345678",
            "artifact_sha256": "1" * 64,
            "policy_ref": "miyako/4d-windows-signing@refs/heads/main",
            "policy_sha": "b" * 40,
        }
        evidence = {
            "schema_version": 1,
            "source": source,
            "files": [{
                "path": "example-cli.exe",
                "original_sha256": self.sha256(original),
                "signed_sha256": self.sha256(signed),
                "signature": {
                    "valid": True,
                    "timestamped": True,
                    "subject": "CN=Example",
                    "profile_eku": "publisher",
                    "signer_root_sha256": "c" * 64,
                    "timestamp_root_sha256": "d" * 64,
                },
            }],
        }
        (self.signed_dir / "evidence.json").write_text(json.dumps(evidence))
        return evidence, signed

    def test_central_signed_binary_is_verified_and_manifest_bound(self):
        evidence, signed = self.central_artifact()
        with patch.object(windows_signing, "verify_signature") as signature, \
                patch.object(windows_signing, "smoke_test") as smoke:
            windows_signing.finalize(self.root, self.signed_dir)
        signature.assert_called_once_with(self.signed_dir / "signed/example-cli.exe", "CN=Example")
        smoke.assert_called_once()
        self.assertEqual(self.binary.read_bytes(), signed)
        manifest = build_provenance.verify(self.root, "windows-x64", self.binary)
        self.assertEqual(manifest["windows_signing"]["evidence"], evidence)
        self.assertEqual(manifest["windows_signing"]["unsigned_binary_sha256"],
                         self.sha256((self.signed_dir / "original/example-cli.exe").read_bytes()))
        self.assertEqual(manifest["windows_signing"]["signed_artifact_id"], "456789")
        self.assertEqual(manifest["windows_signing"]["signed_artifact_metadata"]["size_in_bytes"], 200)
        self.assertEqual(manifest["binary_sha256"], self.sha256(signed))

    def test_central_evidence_must_match_repository_event_run_and_artifacts(self):
        evidence, _ = self.central_artifact()
        mutations = (
            ("event", "pull_request"), ("repository_id", "1"), ("run_attempt", "1"),
            ("artifact_id", "2"), ("service_workflow_ref", "untrusted"),
        )
        for key, value in mutations:
            changed = json.loads(json.dumps(evidence))
            changed["source"][key] = value
            (self.signed_dir / "evidence.json").write_text(json.dumps(changed))
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, "caller "):
                windows_signing.finalize(self.root, self.signed_dir)

    def test_original_binary_and_file_set_must_be_exact(self):
        self.central_artifact()
        extra = self.signed_dir / "unexpected.txt"
        extra.write_text("extra")
        with self.assertRaisesRegex(ValueError, "unexpected or missing files"):
            windows_signing.finalize(self.root, self.signed_dir)
        extra.unlink()
        (self.signed_dir / "original/example-cli.exe").write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "exact native Windows build"):
            windows_signing.finalize(self.root, self.signed_dir)

    def test_payload_change_or_manifest_tampering_is_rejected(self):
        self.central_artifact()
        signed = self.signed_dir / "signed/example-cli.exe"
        changed = bytearray(signed.read_bytes())
        changed[300] ^= 1
        signed.write_bytes(changed)
        evidence_path = self.signed_dir / "evidence.json"
        evidence = json.loads(evidence_path.read_text())
        evidence["files"][0]["signed_sha256"] = self.sha256(changed)
        evidence_path.write_text(json.dumps(evidence))
        with self.assertRaisesRegex(ValueError, "changed executable content"):
            windows_signing.finalize(self.root, self.signed_dir)
        shutil.rmtree(self.signed_dir)
        self.central_artifact()
        manifest = self.binary.with_name("build-manifest.json")
        status = json.loads(manifest.read_text())
        status["binary_sha256"] = "0" * 64
        manifest.write_text(json.dumps(status))
        with self.assertRaisesRegex(ValueError, "stale or mixed-source CLI build manifest"):
            windows_signing.finalize(self.root, self.signed_dir)

    def test_signature_and_smoke_failures_do_not_update_manifest(self):
        self.central_artifact()
        manifest = self.binary.with_name("build-manifest.json")
        before = manifest.read_bytes()
        with patch.object(windows_signing, "verify_signature", side_effect=ValueError("untrusted")):
            with self.assertRaisesRegex(ValueError, "untrusted"):
                windows_signing.finalize(self.root, self.signed_dir)
        self.assertEqual(manifest.read_bytes(), before)
        with patch.object(windows_signing, "verify_signature"), \
                patch.object(windows_signing, "smoke_test", side_effect=ValueError("CLI failure")):
            with self.assertRaisesRegex(ValueError, "CLI failure"):
                windows_signing.finalize(self.root, self.signed_dir)
        self.assertEqual(manifest.read_bytes(), before)

    def test_unsigned_policy_is_an_explicit_noop(self):
        with patch.dict(os.environ, {"WINDOWS_SIGNING": "false"}):
            manifest = self.binary.with_name("build-manifest.json").read_bytes()
            windows_signing.finalize(self.root)
        self.assertEqual(self.binary.read_bytes(), unsigned_pe())
        self.assertEqual(self.binary.with_name("build-manifest.json").read_bytes(), manifest)
        with patch.dict(os.environ, {"WINDOWS_SIGNING": "false"}):
            with self.assertRaisesRegex(ValueError, "not authorized"):
                windows_signing.finalize(self.root, self.root / "elsewhere")

    def test_unsigned_snapshot_requires_native_test_and_exact_revision(self):
        manifest = self.binary.with_name("build-manifest.json")
        status = json.loads(manifest.read_text())
        status["execution"] = "not_run"
        manifest.write_text(json.dumps(status))
        with self.assertRaisesRegex(ValueError, "natively tested"):
            windows_signing.snapshot(self.root)
        with patch.dict(os.environ, {"RELEASE_SHA": "b" * 40}):
            with self.assertRaisesRegex(ValueError, "exact release checkout"):
                windows_signing.snapshot(self.root)

    def test_artifact_metadata_requires_matching_digest_run_and_revision(self):
        metadata = {
            "id": 345678, "name": "windows-unsigned-789012-2",
            "digest": "sha256:" + "1" * 64, "expired": False,
            "size_in_bytes": 100,
            "workflow_run": {
                "id": 789012, "repository_id": 123456, "head_sha": self.revision,
            },
        }
        with patch.object(windows_signing.urllib.request, "urlopen",
                          return_value=io.BytesIO(json.dumps(metadata).encode())) as request:
            result = VERIFY_ARTIFACT_METADATA("345678", "1" * 64, "unsigned")
        self.assertEqual(result["digest"], "1" * 64)
        request.assert_called_once()
        self.assertEqual(
            request.call_args.args[0].get_header("Authorization"),
            "Bearer " + os.environ["GITHUB_TOKEN"])
        for key, value in (("digest", "sha256:" + "2" * 64), ("expired", True),
                           ("name", "unexpected")):
            altered = dict(metadata, **{key: value})
            with patch.object(windows_signing.urllib.request, "urlopen",
                              return_value=io.BytesIO(json.dumps(altered).encode())):
                with self.subTest(key=key), self.assertRaisesRegex(ValueError, "metadata does not match"):
                    VERIFY_ARTIFACT_METADATA("345678", "1" * 64, "unsigned")

    def test_malformed_pe_signature_is_rejected(self):
        self.central_artifact()
        signed = self.signed_dir / "signed/example-cli.exe"
        data = bytearray(signed.read_bytes())
        struct.pack_into("<I", data, 512 + 4, 1)
        signed.write_bytes(data)
        evidence_path = self.signed_dir / "evidence.json"
        evidence = json.loads(evidence_path.read_text())
        evidence["files"][0]["signed_sha256"] = self.sha256(data)
        evidence_path.write_text(json.dumps(evidence))
        with self.assertRaisesRegex(ValueError, "certificate"):
            windows_signing.finalize(self.root, self.signed_dir)


if __name__ == "__main__":
    unittest.main()
