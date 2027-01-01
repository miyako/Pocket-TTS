"""Publication verifies downloaded bytes and full host contracts; gh is always mocked."""
import copy
import hashlib
import io
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import patch
import zipfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import ci_config
import release_assets
import test_delivery
import test_host_runner


class ReleaseAssetsTests(unittest.TestCase):
    def setUp(self):
        self.fixture = test_delivery.DeliveryTests("test_matrix_only_selected_language")
        self.fixture.setUp()
        self.addCleanup(self.fixture.doCleanups)
        self.root = self.fixture.root
        self.revision = "a" * 40
        contract = self.root / "tests/host/contract.json"
        contract.parent.mkdir(parents=True)
        contract.write_text(json.dumps(test_host_runner.CONTRACT))
        archive = self.fixture.package()
        self.archive = archive
        self.evidence = archive.with_suffix(".acceptance.json")
        self.report = {
            "schema": 1, "scope": "hosted", "commit": self.revision,
            "finished": True, "result": "partial", "release_ready": False,
            "windows_signing_required": False,
            "configuration": self.fixture.config,
            "steps": {
                "assembly": {"status": "passed"}, "package": {"status": "passed"},
                "cli_assets": {"status": "passed"},
                "compile": {"status": "passed", "details": self.fixture.status},
                "source_host": {"status": "passed", "details": test_host_runner.valid_status(False)},
                "compiled_host": {"status": "passed", "details": test_host_runner.valid_status(True)},
                "signing": {"status": "not_run"},
                "windows_signing": {"status": "not_run"},
            },
            "assets": [{"path": "dist/" + archive.name, "sha256": release_assets.sha256(archive),
                        "bytes": archive.stat().st_size}],
        }
        for target in release_assets.TARGETS:
            self.report["steps"]["cli_test_" + target] = {
                "status": "passed", "details": {
                    "target": target, "execution": "passed", "commit": self.revision,
                    "source_sha256": release_assets.source_digest(self.root)}}
        self.report["steps"]["cli_test_windows-x64"]["details"]["binary_sha256"] = (
            release_assets.sha256(self.fixture.windows))
        self.report["steps"]["cli_test_windows-arm"]["details"]["binary_sha256"] = (
            release_assets.sha256(self.fixture.windows_arm))
        self.report["artifact"] = self.report["assets"][0]
        self.refresh_cli_assets()
        self.save()

    def save(self):
        self.evidence.write_text(json.dumps(self.report))

    def verify(self, signed=False):
        with patch.dict("os.environ", {"DISPATCH_SHA": "", "GITHUB_SHA": ""}), patch.object(
                release_assets, "commit", return_value=self.revision):
            return release_assets.verify_assets(
                self.root, "owner/example-component", "0.1.0", self.revision, signed)

    def refresh_cli_assets(self):
        records = ci_config.package_cli_assets(
            self.root, self.fixture.config, self.archive, self.archive.parent, inspection=False)
        by_path = {asset["path"]: asset for asset in self.report["assets"]}
        entries = []
        for record in records:
            path = "dist/" + record["asset"]
            asset = by_path.get(path)
            if asset is None:
                asset = {"path": path}
                self.report["assets"].append(asset)
                by_path[path] = asset
            asset.update(sha256=record["sha256"], bytes=record["bytes"])
            entries.append({
                "target": record["target"], "asset": path, "sha256": record["sha256"],
                "bytes": record["bytes"], "executable": record["executable"],
                "executable_sha256": record["executable_sha256"],
                "source_archive_sha256": release_assets.sha256(self.archive),
                "source_resource": record["source_resource"],
            })
        self.report["cli_assets"] = entries

    def test_unsigned_exact_bytes_and_complete_contract_pass_without_secrets(self):
        with patch.dict("os.environ", {}, clear=True):
            assets = self.verify()
        names = ci_config.cli_asset_names(self.fixture.config)
        self.assertEqual([path.name for path in assets], [
            "example-component.zip", *(names[target] for target in ci_config.CLI_ASSET_TARGETS),
            "example-component.acceptance.json"])

    def test_false_finished_wrong_commit_and_source_shaped_host_are_rejected(self):
        original = copy.deepcopy(self.report)
        for field, value in (("finished", False), ("finished", 1), ("commit", "b" * 40),
                             ("result", "failed"), ("scope", "local")):
            self.report = {**copy.deepcopy(original), field: value}
            self.save()
            with self.subTest(field=field, value=value), self.assertRaises(ValueError):
                self.verify()
        self.report = original
        self.report["steps"]["compiled_host"]["details"]["compiled"] = False
        self.save()
        with self.assertRaisesRegex(ValueError, "exact compiled"):
            self.verify()

    def test_missing_negative_assertion_and_compiler_provenance_fail(self):
        original = copy.deepcopy(self.report)
        del self.report["steps"]["source_host"]["details"]["rejectedNul"]
        self.save()
        with self.assertRaisesRegex(ValueError, "missing host contract"):
            self.verify()
        self.report = original
        del self.report["steps"]["compile"]["details"]["output_sha256"]
        self.save()
        with self.assertRaisesRegex(ValueError, "compiler targets"):
            self.verify()

    def test_cross_only_or_other_source_native_evidence_fails(self):
        details = self.report["steps"]["cli_test_windows-x64"]["details"]
        original = details.copy()
        for field, value in (("execution", "not_run"), ("commit", "b" * 40),
                             ("source_sha256", "0" * 64)):
            details.clear()
            details.update({**original, field: value})
            self.save()
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, "native build evidence"):
                self.verify()

    def test_final_windows_executable_must_match_native_manifest(self):
        manifest = self.report["steps"]["cli_test_windows-x64"]["details"]
        original = manifest["binary_sha256"]
        for value in (None, "0" * 64):
            manifest["binary_sha256"] = value
            self.save()
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, "Windows"):
                self.verify()
        manifest["binary_sha256"] = original
        archive = self.root / self.report["artifact"]["path"]
        with zipfile.ZipFile(archive) as source:
            files = [(entry, source.read(entry)) for entry in source.infolist()]
        altered = io.BytesIO()
        with zipfile.ZipFile(altered, "w") as packed:
            for entry, content in files:
                if entry.filename.endswith("/Windows/example-cli.exe"):
                    content += b"modified"
                packed.writestr(entry, content)
        archive.write_bytes(altered.getvalue())
        self.report["artifact"].update(sha256=release_assets.sha256(archive), bytes=archive.stat().st_size)
        self.save()
        with self.assertRaisesRegex(ValueError, "does not match"):
            self.verify()

    def test_final_zip_rejects_case_colliding_windows_executables(self):
        archive = self.root / self.report["artifact"]["path"]
        with zipfile.ZipFile(archive, "a") as packed:
            packed.writestr(
                "example-component.4dbase/Contents/Resources/bin/windows/example-cli.exe",
                self.fixture.windows.read_bytes())
        self.report["artifact"].update(sha256=release_assets.sha256(archive), bytes=archive.stat().st_size)
        self.save()
        with self.assertRaisesRegex(ValueError, "exactly the configured Windows executable"):
            self.verify()

    def test_invalid_zip_cannot_pass_even_with_matching_asset_hash(self):
        archive = self.root / self.report["artifact"]["path"]
        archive.write_bytes(b"not a zip")
        self.report["artifact"].update(sha256=release_assets.sha256(archive), bytes=archive.stat().st_size)
        self.save()
        with self.assertRaisesRegex(ValueError, "ZIP is invalid"):
            self.verify()

    def test_tampered_extra_or_traversal_assets_fail(self):
        archive = self.root / self.report["artifact"]["path"]
        original = archive.read_bytes()
        archive.write_bytes(original + b"tamper")
        with self.assertRaisesRegex(ValueError, "accepted bytes"):
            self.verify()
        archive.write_bytes(original)
        self.report["assets"][0]["path"] = "../outside.zip"
        self.save()
        with self.assertRaisesRegex(ValueError, "exact policy-required"):
            self.verify()
        self.report["assets"][0]["path"] = "dist/" + archive.name
        self.save()
        (archive.parent / "unexpected.zip").write_bytes(b"unvalidated")
        with self.assertRaisesRegex(ValueError, "unvalidated assets"):
            self.verify()

    def test_inspection_marker_never_becomes_a_release_asset(self):
        marker = self.root / "dist" / "UNSIGNED-INSPECTION.json"
        marker.write_text('{"inspection":true,"publishable":false}\n')
        with self.assertRaisesRegex(ValueError, "unvalidated assets"):
            self.verify()
        marker.unlink()
        self.report["steps"]["cli_assets"] = {"status": "not_run"}
        self.save()
        with self.assertRaisesRegex(ValueError, "required acceptance step did not pass: cli_assets"):
            self.verify()

    def test_standalone_cli_zip_rejects_unexpected_entries(self):
        name = ci_config.cli_asset_names(self.fixture.config)["macos-universal"]
        path = self.root / "dist" / name
        with zipfile.ZipFile(path, "a") as packed:
            packed.writestr("unexpected/", b"")
        digest = release_assets.sha256(path)
        size = path.stat().st_size
        for asset in self.report["assets"]:
            if asset["path"] == "dist/" + name:
                asset.update(sha256=digest, bytes=size)
        for entry in self.report["cli_assets"]:
            if entry["target"] == "macos-universal":
                entry.update(sha256=digest, bytes=size)
        self.save()
        with self.assertRaisesRegex(ValueError, "exactly the configured executable"):
            self.verify()

    def test_windows_policy_cannot_accept_an_unsigned_release(self):
        (self.root / "release-policy.json").write_text(json.dumps({
            "schema": 1, "apple_notarized_versions": [],
            "windows_authenticode_versions": ["0.1.0"]}))
        self.report["windows_signing_required"] = True
        self.report["steps"]["windows_signing"] = {"status": "passed", "details": {}}
        self.save()
        with self.assertRaisesRegex(ValueError, "Windows signing provenance is incomplete"):
            self.verify()

    def test_policy_cannot_downgrade_or_approve_missing_signed_assets(self):
        with self.assertRaisesRegex(ValueError, "signing"):
            self.verify(signed=True)
        self.report["steps"]["signing"] = {"status": "passed"}
        self.report["steps"]["signing_proof"] = {"status": "passed"}
        self.report["steps"]["unsigned_compiled_host"] = {
            "status": "passed", "details": test_host_runner.valid_status(True)}
        self.save()
        with self.assertRaisesRegex(ValueError, "unsigned publication"):
            self.verify()
        with self.assertRaisesRegex(ValueError, "policy-required"):
            self.verify(signed=True)

    def test_publication_rechecks_version_policy_without_secrets(self):
        (self.root / "release-policy.json").write_text(
            '{"schema":1,"apple_notarized_versions":["0.1.0"]}')
        with self.assertRaisesRegex(ValueError, "cannot downgrade"):
            self.verify()

    def test_windows_signing_policy_requires_exact_central_evidence(self):
        archive = self.root / self.report["artifact"]["path"]
        signed = {
            "windows-x64": test_delivery.synthetic_pe(0x8664) + b"signed",
            "windows-arm": test_delivery.synthetic_pe(0xAA64) + b"signed",
        }
        locations = {
            "windows-x64": "Resources/bin/Windows/example-cli.exe",
            "windows-arm": "Resources/bin/Windows/arm64/example-cli.exe",
        }
        with zipfile.ZipFile(archive) as source:
            files = [(entry, source.read(entry)) for entry in source.infolist()]
        altered = io.BytesIO()
        with zipfile.ZipFile(altered, "w") as packed:
            for entry, content in files:
                for target, location in locations.items():
                    if entry.filename.endswith("/" + location):
                        content = signed[target]
                packed.writestr(entry, content)
        archive.write_bytes(altered.getvalue())
        manifests = {
            target: self.report["steps"]["cli_test_" + target]["details"]
            for target in ci_config.WINDOWS_TARGETS
        }
        originals = {target: manifest["binary_sha256"] for target, manifest in manifests.items()}
        for target, manifest in manifests.items():
            manifest["binary_sha256"] = hashlib.sha256(signed[target]).hexdigest()
        signature = {
            "valid": True, "timestamped": True, "subject": "CN=Example",
            "profile_eku": "publisher", "signer_root_sha256": "c" * 64,
            "timestamp_root_sha256": "d" * 64,
        }
        evidence_files = [{
            "path": locations[target],
            "original_sha256": originals[target],
            "signed_sha256": manifests[target]["binary_sha256"],
            "signature": signature,
        } for target in ci_config.WINDOWS_TARGETS]
        signing = {
            "service_workflow_ref": (
                "miyako/4d-windows-signing/.github/workflows/sign-windows.yml"
                "@64b109de5473650452815bffe045dc2006abfaf4"),
            "policy_ref": "miyako/4d-windows-signing@refs/heads/main",
            "policy_sha": "b" * 40,
            "unsigned_artifact_id": "345678",
            "unsigned_artifact_digest": "1" * 64,
            "signed_artifact_id": "456789",
            "signed_artifact_digest": "2" * 64,
            "unsigned_artifact_metadata": {
                "id": "345678", "name": "windows-unsigned-789012-2",
                "digest": "1" * 64, "run_id": "789012",
                "repository_id": "123456", "head_sha": self.revision, "size_in_bytes": 100,
            },
            "signed_artifact_metadata": {
                "id": "456789", "name": "windows-signed-789012-2",
                "digest": "2" * 64, "run_id": "789012",
                "repository_id": "123456", "head_sha": self.revision, "size_in_bytes": 200,
            },
            "files": [{
                "target": target, "path": locations[target],
                "original_sha256": originals[target],
                "binary_sha256": manifests[target]["binary_sha256"],
                "signature": signature,
            } for target in ci_config.WINDOWS_TARGETS],
            "evidence": {
                "schema_version": 1,
                "source": {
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
                },
                "files": evidence_files,
            },
        }
        for manifest in manifests.values():
            manifest["windows_signing"] = signing
        self.report["windows_signing_required"] = True
        self.report["steps"]["windows_signing"] = {"status": "passed", "details": signing}
        self.report["assets"][0].update(
            sha256=release_assets.sha256(archive), bytes=archive.stat().st_size)
        self.report["artifact"] = self.report["assets"][0]
        self.refresh_cli_assets()
        (self.root / "release-policy.json").write_text(json.dumps({
            "schema": 1, "apple_notarized_versions": [],
            "windows_authenticode_versions": ["0.1.0"],
        }))
        self.save()
        with patch.dict("os.environ", {}, clear=True):
            self.assertEqual(len(self.verify()), 5)
        signing["signed_artifact_metadata"]["digest"] = "0" * 64
        self.save()
        with self.assertRaisesRegex(ValueError, "artifact metadata"):
            self.verify()
        signing["signed_artifact_metadata"]["digest"] = "2" * 64
        self.report["steps"]["windows_signing"] = {"status": "not_run"}
        self.save()
        with self.assertRaisesRegex(ValueError, "Windows signing policy"):
            self.verify()

    def signed_assets(self):
        self.refresh_cli_assets()
        name = "example-component"
        dmg = self.root / "dist" / (name + ".dmg")
        dmg.write_bytes(b"synthetic DMG, not Apple evidence")
        proof = {
            "schema": 1, "version": "0.1.0", "sourceSHA": self.revision, "releaseTag": "0.1.0",
            "unsignedCompileInputSHA256": self.fixture.status["input_sha256"],
            "unsignedZIPHashSHA256": "0" * 64, "hostValidation": "required-after-signing",
            "notarization": {"status": "Accepted", "submissionUUID": "12345678-1234-4321-8765-123456789abc"},
            "dmg": {"stapled": True, "validated": True, "sha256": release_assets.sha256(dmg)},
            "zip": {"stapled": False, "notarizedViaDMG": True, "origin": "final-mounted-accepted-DMG",
                    "sha256": self.report["artifact"]["sha256"]},
            "signedFiles": [{"path": path, "verified": True} for path in (
                "Contents/Resources/bin/macOS/example-cli", "Contents/Libraries/lib4d-arm64.dylib")],
            "cliAssets": {},
        }
        for entry in self.report["cli_assets"]:
            record = {
                "asset": entry["asset"].split("/", 1)[1], "sha256": entry["sha256"],
                "executable": entry["executable"],
                "executableSHA256": entry["executable_sha256"],
            }
            if entry["target"] == "macos-universal":
                record.update({
                    "notarization": {"status": "Accepted",
                                     "submissionUUID": "12345678-1234-4321-8765-123456789abc"},
                    "stapled": False,
                    "stapleReason": "Bare CLI ZIPs cannot be stapled; the DMG is notarized.",
                })
            proof["cliAssets"][entry["target"]] = record
        signing = dmg.with_name(name + "-signing.json")
        signing.write_text(json.dumps(proof))
        self.report["unsigned_artifact"] = {"path": "dist/" + name + ".zip", "sha256": "0" * 64}
        self.report["steps"]["signing"] = {"status": "passed"}
        self.report["steps"]["signing_proof"] = {"status": "passed", "details": proof}
        self.report["steps"]["unsigned_compiled_host"] = {
            "status": "passed", "details": test_host_runner.valid_status(True)}
        self.report["assets"] += [
            {"path": "dist/" + path.name, "sha256": release_assets.sha256(path),
             "bytes": path.stat().st_size} for path in (dmg, signing)]
        self.save()
        return signing, proof

    def test_signed_publication_requires_proof_and_separate_final_host(self):
        signing, proof = self.signed_assets()
        self.assertEqual(len(self.verify(signed=True)), 7)
        original = copy.deepcopy(proof)
        for section, field, value in (
                ("notarization", "status", "Rejected"), ("notarization", "submissionUUID", "bad"),
                ("dmg", "stapled", False), ("dmg", "validated", 1), ("dmg", "sha256", "0" * 64),
                ("zip", "origin", "staged-copy"), ("zip", "stapled", True)):
            altered = copy.deepcopy(original)
            altered[section][field] = value
            signing.write_text(json.dumps(altered))
            asset = self.report["assets"][-1]
            asset.update(sha256=release_assets.sha256(signing), bytes=signing.stat().st_size)
            self.save()
            with self.subTest(section=section, field=field), self.assertRaises(ValueError):
                self.verify(signed=True)
        proof = copy.deepcopy(original)
        proof["signedFiles"][0]["verified"] = False
        signing.write_text(json.dumps(proof))
        self.report["assets"][-1].update(
            sha256=release_assets.sha256(signing), bytes=signing.stat().st_size)
        self.save()
        with self.assertRaisesRegex(ValueError, "verified CLI"):
            self.verify(signed=True)

    def test_legacy_prefixed_signing_proof_cannot_approve_new_release(self):
        signing, proof = self.signed_assets()
        proof["releaseTag"] = "v0.1.0"
        signing.write_text(json.dumps(proof))
        self.report["steps"]["signing_proof"]["details"] = proof
        self.report["assets"][-1].update(
            sha256=release_assets.sha256(signing), bytes=signing.stat().st_size)
        self.save()
        with self.assertRaisesRegex(ValueError, "release provenance"):
            self.verify(signed=True)

    def test_prefixed_publication_never_creates_tag_or_release(self):
        with patch.object(release_assets, "create_release_tag") as tag, patch.object(
                release_assets.subprocess, "run") as run:
            with self.assertRaisesRegex(ValueError, "without a v prefix"):
                release_assets.publish(self.root, "owner/example-component", "v0.1.0",
                                       self.revision, create_tag=True)
            tag.assert_not_called()
            run.assert_not_called()

    def test_gh_receives_only_verified_literal_assets_and_existing_tag(self):
        with patch.object(release_assets, "commit", return_value=self.revision), patch.object(
                release_assets, "verify_tag") as tag, patch.object(
                release_assets.subprocess, "run") as run:
            release_assets.publish(self.root, "owner/example-component", "0.1.0", self.revision)
        tag.assert_called_once_with(self.root, "0.1.0", self.revision)
        arguments = run.call_args.args[0]
        self.assertEqual(arguments[:4], ["gh", "release", "create", "0.1.0"])
        self.assertIn("--verify-tag", arguments)
        self.assertIn(str(self.evidence), arguments)
        self.assertNotIn("shell", run.call_args.kwargs)
        self.assertNotIn("*.zip", arguments)

    def test_release_secret_gate_follows_version_policy(self):
        workflow = (ROOT / ".github/workflows/build.yml").read_text()
        unsigned = workflow.split("name: Build and accept unsigned component without Apple secrets")[1].split(
            "name: Sign, notarize, staple")[0]
        self.assertIn("apple_signing == 'false'", unsigned)
        self.assertNotIn("secrets.", unsigned)
        signed = workflow.split("name: Sign, notarize, staple")[1].split(
            "uses: actions/upload-artifact")[0]
        self.assertIn("apple_signing == 'true'", signed)
        self.assertEqual(signed.count("secrets."), 7)
        self.assertIn("--require-apple-signing", signed)
        self.assertNotIn("require_apple_signing", workflow)
        self.assertIn("scripts/release_assets.py", workflow)
        self.assertNotIn("continue-on-error", workflow)

    def test_new_tag_is_created_only_after_assets_pass_and_before_release(self):
        order = []
        with patch.object(release_assets, "verify_assets", side_effect=lambda *args: order.append("assets") or [
                self.evidence]), patch.object(
                release_assets, "create_release_tag", side_effect=lambda *args: order.append("tag")), patch.object(
                release_assets.subprocess, "run", side_effect=lambda *args, **kwargs: order.append("release")):
            release_assets.publish(self.root, "owner/example-component", "0.1.0",
                                   self.revision, create_tag=True)
        self.assertEqual(order, ["assets", "tag", "release"])

    def test_failed_or_unexecuted_acceptance_never_mutates_refs_or_releases(self):
        baseline = copy.deepcopy(self.report)
        for check in ("assembly", "package", "compile", "source_host", "compiled_host",
                      "cli_test_macos-x64", "cli_test_macos-arm64", "cli_test_windows-x64"):
            for status in ("failed", "not_run"):
                self.report = copy.deepcopy(baseline)
                self.report["steps"][check]["status"] = status
                self.save()
                with self.subTest(check=check, status=status), patch.object(
                        release_assets, "commit", return_value=self.revision), patch.object(
                        release_assets, "create_release_tag") as tag, patch.object(
                        release_assets.subprocess, "run") as run:
                    with self.assertRaisesRegex(ValueError, "did not pass"):
                        release_assets.publish(self.root, "owner/example-component", "0.1.0",
                                               self.revision, create_tag=True)
                    tag.assert_not_called()
                    run.assert_not_called()

    def test_invalid_assets_or_tag_collision_never_create_release(self):
        with patch.object(release_assets, "verify_assets", side_effect=ValueError("asset mismatch")), patch.object(
                release_assets, "create_release_tag") as tag, patch.object(
                release_assets.subprocess, "run") as run:
            with self.assertRaisesRegex(ValueError, "asset mismatch"):
                release_assets.publish(self.root, "owner/example-component", "0.1.0",
                                       self.revision, create_tag=True)
            tag.assert_not_called()
            run.assert_not_called()
        with patch.object(release_assets, "verify_assets", return_value=[self.evidence]), patch.object(
                release_assets, "create_release_tag", side_effect=ValueError("collision")), patch.object(
                release_assets.subprocess, "run") as run:
            with self.assertRaisesRegex(ValueError, "collision"):
                release_assets.publish(self.root, "owner/example-component", "0.1.0",
                                       self.revision, create_tag=True)
            run.assert_not_called()


if __name__ == "__main__":
    unittest.main()
