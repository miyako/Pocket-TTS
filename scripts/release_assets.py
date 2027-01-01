#!/usr/bin/env python3
"""Verify downloaded accepted assets before creating a release tag and publication."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import stat
import subprocess
import zipfile

from build_provenance import commit, sha256, source_digest
from ci_config import (CLI_ASSET_TARGETS, ROOT, TARGETS, WINDOWS_TARGETS, cli_asset_names,
                       cli_executable_names, cli_resource_paths, load_config, read_cli_binaries, windows_policy_paths)
from release_ref import create_tag as create_release_tag, verify as verify_tag
from sign_release import release_policies, submission_uuid
from test_4d import _read_json, validate_status


def verify_windows_executable(archive, config, manifest, target="windows-x64"):
    """Bind the final archive's Windows executable to the accepted native build."""
    expected = config["repository"] + ".4dbase/Contents/" + windows_policy_paths(config)[target]
    expected_hash = manifest.get("binary_sha256")
    if not isinstance(expected_hash, str) or not re.fullmatch(r"[0-9a-f]{64}", expected_hash):
        raise ValueError("Windows build evidence must identify the executable SHA256")
    try:
        with zipfile.ZipFile(archive) as packed:
            matches = [entry for entry in packed.infolist() if entry.filename.casefold() == expected.casefold()]
            if (len(matches) != 1 or matches[0].filename != expected or matches[0].is_dir()
                    or stat.S_IFMT(matches[0].external_attr >> 16) not in (0, stat.S_IFREG)):
                raise ValueError("final ZIP must contain exactly the configured Windows executable: " + target)
            digest = hashlib.sha256()
            with packed.open(matches[0]) as executable:
                for block in iter(lambda: executable.read(1024 * 1024), b""):
                    digest.update(block)
            if digest.hexdigest() != expected_hash:
                raise ValueError("final ZIP Windows executable does not match the accepted native build")
    except zipfile.BadZipFile as error:
        raise ValueError("final component ZIP is invalid") from error


def dispatch_revision(release_revision, explicit=None):
    """Resolve the original run SHA while retaining standalone compatibility."""
    dispatch = explicit or os.environ.get("DISPATCH_SHA") or os.environ.get("GITHUB_SHA") or release_revision
    if os.environ.get("DISPATCH_SHA") and os.environ.get("GITHUB_SHA") not in ("", dispatch):
        raise ValueError("dispatch SHA does not match the workflow context")
    if not re.fullmatch(r"[0-9a-f]{40}", dispatch):
        raise ValueError("Windows signing requires the exact dispatch checkout")
    return dispatch


def verify_windows_signing(manifests, config, repository, revision, dispatch_sha=None):
    dispatch_sha = dispatch_revision(revision, dispatch_sha)
    if not isinstance(manifests, dict) or set(manifests) != set(WINDOWS_TARGETS):
        raise ValueError("Windows signing provenance requires both native Windows manifests")
    proof = manifests["windows-x64"].get("windows_signing")
    if proof is None:
        raise ValueError("Windows signing provenance is incomplete")
    if proof is not None and any(manifest.get("windows_signing") != proof
                                 for manifest in manifests.values()):
        raise ValueError("Windows signing evidence differs between native Windows builds")
    signing = proof
    if not isinstance(signing, dict) or set(signing) != {
            "service_workflow_ref", "policy_ref", "policy_sha", "unsigned_artifact_id",
            "unsigned_artifact_digest", "signed_artifact_id", "signed_artifact_digest",
            "unsigned_artifact_metadata", "signed_artifact_metadata",
            "files", "evidence"}:
        raise ValueError("Windows signing provenance is incomplete")
    service_ref = (
        "miyako/4d-windows-signing/.github/workflows/sign-windows.yml"
        "@64b109de5473650452815bffe045dc2006abfaf4"
    )
    if (signing["service_workflow_ref"] != service_ref
            or signing["policy_ref"] != "miyako/4d-windows-signing@refs/heads/main"
            or not isinstance(signing["policy_sha"], str)
            or not re.fullmatch(r"[0-9a-f]{40}", signing["policy_sha"])
            or not re.fullmatch(r"[0-9a-f]{64}", str(signing["unsigned_artifact_digest"]))
            or not re.fullmatch(r"[0-9a-f]{64}", str(signing["signed_artifact_digest"]))):
        raise ValueError("Windows signing proof does not bind the pinned service and binary hashes")
    source = signing["evidence"].get("source") if isinstance(signing["evidence"], dict) else None
    if (not isinstance(source, dict)
            or source.get("repository") != repository
            or source.get("workflow_ref") != repository + "/.github/workflows/build.yml@refs/heads/main"
            or source.get("ref") != "refs/heads/main"
            or source.get("event") != "workflow_dispatch"
            or source.get("commit") != dispatch_sha
            or source.get("service_workflow_ref") != service_ref
            or source.get("policy_ref") != signing["policy_ref"]
            or source.get("policy_sha") != signing["policy_sha"]
            or str(source.get("artifact_id")) != str(signing["unsigned_artifact_id"])
            or source.get("artifact_sha256") != signing["unsigned_artifact_digest"]):
        raise ValueError("Windows signing proof does not bind the release workflow and runner")
    for kind in ("unsigned", "signed"):
        artifact = signing[kind + "_artifact_metadata"]
        expected = {
            "id": signing[kind + "_artifact_id"],
            "name": "windows-" + kind + "-" + str(source["run_id"]) + "-" + str(source["run_attempt"]),
            "digest": signing[kind + "_artifact_digest"],
            "run_id": str(source["run_id"]),
            "repository_id": str(source["repository_id"]),
            "head_sha": dispatch_sha,
        }
        if (not isinstance(artifact, dict)
                or any(str(artifact.get(key)) != value for key, value in expected.items())
                or type(artifact.get("size_in_bytes")) is not int
                or artifact["size_in_bytes"] <= 0):
            raise ValueError("Windows signing artifact metadata does not match central run outputs")
    evidence_files = signing["evidence"].get("files")
    proof_files = signing.get("files")
    if (not isinstance(evidence_files, list) or len(evidence_files) != len(WINDOWS_TARGETS)
            or not isinstance(proof_files, list) or len(proof_files) != len(WINDOWS_TARGETS)):
        raise ValueError("central signing evidence must cover both configured Windows CLIs")
    paths = windows_policy_paths(config)
    evidence_by_path = {}
    for entry in evidence_files:
        if (not isinstance(entry, dict) or not isinstance(entry.get("path"), str)
                or entry["path"] in evidence_by_path):
            raise ValueError("central signing evidence has duplicate or invalid file entries")
        evidence_by_path[entry["path"]] = entry
    if set(evidence_by_path) != set(paths.values()):
        raise ValueError("central signing evidence file paths do not match component resources")
    proof_by_target = {}
    for entry in proof_files:
        if (not isinstance(entry, dict) or entry.get("target") not in WINDOWS_TARGETS
                or entry["target"] in proof_by_target):
            raise ValueError("Windows signing proof does not identify each Windows target")
        proof_by_target[entry["target"]] = entry
    if set(proof_by_target) != set(WINDOWS_TARGETS):
        raise ValueError("Windows signing proof does not cover both Windows targets")
    for target in WINDOWS_TARGETS:
        manifest = manifests[target]
        entry = proof_by_target[target]
        evidence = evidence_by_path[paths[target]]
        signature = entry.get("signature")
        if (entry.get("path") != paths[target]
                or entry.get("original_sha256") != evidence.get("original_sha256")
                or entry.get("binary_sha256") != evidence.get("signed_sha256")
                or manifest.get("binary_sha256") != entry.get("binary_sha256")
                or entry.get("target") != target
                or evidence.get("path") != paths[target]
                or not isinstance(signature, dict) or signature.get("valid") is not True
                or signature.get("timestamped") is not True
                or not isinstance(signature.get("subject"), str) or not signature["subject"]
                or not isinstance(signature.get("profile_eku"), str) or not signature["profile_eku"]
                or not re.fullmatch(r"[0-9a-fA-F]{64}", str(signature.get("signer_root_sha256", "")))
                or not re.fullmatch(r"[0-9a-fA-F]{64}", str(signature.get("timestamp_root_sha256", "")))
                or signature != evidence.get("signature")):
            raise ValueError("central signature evidence lacks verified publisher and timestamp details")
    return signing


def verify_signing_proof(root, config, revision, compile_input, unsigned_hash, assets):
    if not isinstance(revision, str) or not re.fullmatch(r"[0-9a-f]{40}", revision):
        raise ValueError("signing proof requires the normalized release SHA")
    proof = _read_json(Path(root) / "dist" / (config["repository"] + "-signing.json"))
    hashes = {asset["path"]: asset["sha256"] for asset in assets}
    prefix = "dist/" + config["repository"]
    if (not isinstance(proof, dict) or type(proof.get("schema")) is not int or proof["schema"] != 1
            or proof.get("version") != config["version"] or proof.get("sourceSHA") != revision
            or proof.get("releaseTag") != config["version"]
            or proof.get("unsignedCompileInputSHA256") != compile_input
            or proof.get("unsignedZIPHashSHA256") != unsigned_hash
            or proof.get("hostValidation") != "required-after-signing"):
        raise ValueError("signing proof does not match the accepted release provenance")
    notary, dmg, archive = (proof.get(name) for name in ("notarization", "dmg", "zip"))
    if (not isinstance(notary, dict) or notary.get("status") != "Accepted"
            or not isinstance(dmg, dict) or dmg.get("stapled") is not True
            or dmg.get("validated") is not True or dmg.get("sha256") != hashes.get(prefix + ".dmg")
            or not isinstance(archive, dict) or archive.get("sha256") != hashes.get(prefix + ".zip")
            or archive.get("stapled") is not False or archive.get("notarizedViaDMG") is not True
            or archive.get("origin") != "final-mounted-accepted-DMG"):
        raise ValueError("signing proof requires Accepted notarization, stapled DMG and final-mounted ZIP hashes")
    submission_uuid(notary.get("submissionUUID"))
    signed = proof.get("signedFiles")
    if (not isinstance(signed, list) or not signed
            or any(not isinstance(entry, dict) or not isinstance(entry.get("path"), str)
                   or entry.get("verified") is not True for entry in signed)):
        raise ValueError("signing proof requires verified CLI and native Libraries")
    paths = [entry["path"] for entry in signed]
    cli = "Contents/Resources/bin/macOS/" + config["cli"]
    if (len(set(paths)) != len(paths)
            or not {cli, "Contents/Libraries/lib4d-arm64.dylib"} <= set(paths)
            or any(path != cli and (not path.startswith("Contents/Libraries/")
                   or any(token in ("", ".", "..") for token in path.split("/"))
                   or "\\" in path or ":" in path) for path in paths)):
        raise ValueError("signing proof paths must identify the configured CLI and native Libraries")
    asset_names = cli_asset_names(config)
    executable_names = cli_executable_names(config)
    cli_assets = proof.get("cliAssets")
    if not isinstance(cli_assets, dict) or set(cli_assets) != set(CLI_ASSET_TARGETS):
        raise ValueError("signing proof must bind every standalone CLI asset")
    common = {"asset", "sha256", "executable", "executableSHA256"}
    for target in CLI_ASSET_TARGETS:
        entry = cli_assets[target]
        expected_keys = common | ({"notarization", "stapled", "stapleReason"}
                                  if target == "macos-universal" else set())
        if (not isinstance(entry, dict) or set(entry) != expected_keys
                or entry.get("asset") != asset_names[target]
                or entry.get("sha256") != hashes.get("dist/" + asset_names[target])
                or entry.get("executable") != executable_names[target]
                or not re.fullmatch(r"[0-9a-f]{64}", str(entry.get("executableSHA256", "")))):
            raise ValueError("signing proof does not bind every standalone CLI asset hash")
        if target == "macos-universal":
            notarization = entry.get("notarization")
            if (not isinstance(notarization, dict) or notarization.get("status") != "Accepted"
                    or entry.get("stapled") is not False
                    or not isinstance(entry.get("stapleReason"), str) or not entry["stapleReason"]):
                raise ValueError("standalone macOS CLI ZIP requires an Accepted notarization record")
            submission_uuid(notarization.get("submissionUUID"))
    return proof


def verify_cli_assets(root, config, component, windows_manifests, report, assets):
    hashes = {asset["path"]: asset["sha256"] for asset in assets}
    component_hashes = {
        target: hashlib.sha256(data).hexdigest()
        for target, data in read_cli_binaries(root, config, component).items()
    }
    entries = report.get("cli_assets")
    names = cli_asset_names(config)
    executables = cli_executable_names(config)
    resource_paths = {target: "Contents/" + path for target, path in cli_resource_paths(config).items()}
    if (not isinstance(entries, list) or len(entries) != len(CLI_ASSET_TARGETS)
            or not all(isinstance(entry, dict) for entry in entries)
            or [entry.get("target") for entry in entries] != list(CLI_ASSET_TARGETS)):
        raise ValueError("acceptance evidence must bind every standalone CLI asset")
    by_path = {asset["path"]: asset for asset in assets}
    for index, target in enumerate(CLI_ASSET_TARGETS):
        entry = entries[index]
        path_text = "dist/" + names[target]
        asset = by_path.get(path_text)
        expected_keys = {
            "target", "asset", "sha256", "bytes", "executable", "executable_sha256",
            "source_archive_sha256", "source_resource",
        }
        if (set(entry) != expected_keys or entry.get("asset") != path_text
                or asset is None or entry.get("sha256") != hashes.get(path_text)
                or entry.get("bytes") != asset.get("bytes")
                or entry.get("source_archive_sha256") != hashes.get("dist/" + config["repository"] + ".zip")
                or entry.get("source_resource") != resource_paths[target]
                or entry.get("executable") != executables[target]
                or entry.get("executable_sha256") != component_hashes[target]
                or not re.fullmatch(r"[0-9a-f]{64}", str(entry.get("executable_sha256", "")))):
            raise ValueError("CLI asset provenance does not match the final component: " + target)
        if target in WINDOWS_TARGETS and entry["executable_sha256"] != windows_manifests[target].get("binary_sha256"):
            raise ValueError("standalone Windows CLI asset does not match the accepted native build")
        source = root / path_text
        try:
            with zipfile.ZipFile(source) as packed:
                members = packed.infolist()
                if (len(members) != 1 or members[0].is_dir()
                        or members[0].filename != executables[target]):
                    raise ValueError("CLI asset ZIP must contain exactly the configured executable: " + target)
                mode = members[0].external_attr >> 16
                if stat.S_IFMT(mode) not in (0, stat.S_IFREG) or not mode & 0o111:
                    raise ValueError("CLI asset ZIP must preserve the executable mode: " + target)
                digest = hashlib.sha256()
                with packed.open(members[0]) as executable:
                    for block in iter(lambda: executable.read(1024 * 1024), b""):
                        digest.update(block)
        except zipfile.BadZipFile as error:
            raise ValueError("standalone CLI asset is not a valid ZIP: " + target) from error
        if digest.hexdigest() != entry["executable_sha256"]:
            raise ValueError("standalone CLI ZIP executable does not match its provenance: " + target)
    return {entry["target"]: entry for entry in entries}


def verify_assets(root, repository, tag, revision, apple_signing=False):
    root = Path(root).resolve()
    config = load_config(root, initialized=True, repository=repository, tag=tag)
    apple_policy, windows_policy = release_policies(root)
    if apple_policy and not apple_signing:
        raise ValueError("publication cannot downgrade the version signing policy")
    if not isinstance(revision, str) or not re.fullmatch(r"[0-9a-f]{40}", revision):
        raise ValueError("asset verification requires the normalized release SHA")
    if commit(root) != revision:
        raise ValueError("publication checkout must match the resolved release SHA")
    evidence = root / "dist" / (config["repository"] + ".acceptance.json")
    if not evidence.is_file() or any(path.is_symlink() for path in (evidence, *evidence.parents)):
        raise ValueError("regular adjacent acceptance evidence is required")
    report = _read_json(evidence)
    if (not isinstance(report, dict) or type(report.get("schema")) is not int or report["schema"] != 1
            or report.get("finished") is not True or report.get("result") != "partial"
            or report.get("scope") != "hosted" or report.get("commit") != revision
            or report.get("configuration") != config
            or report.get("windows_signing_required") is not windows_policy):
        raise ValueError("acceptance evidence must identify the exact completed release inputs")
    steps = report.get("steps")
    if not isinstance(steps, dict):
        raise ValueError("acceptance steps are missing")

    def passed(name):
        step = steps.get(name)
        if not isinstance(step, dict) or step.get("status") != "passed":
            raise ValueError("required acceptance step did not pass: " + name)
        return step.get("details")

    contract = _read_json(root / "tests/host/contract.json")
    validate_status(passed("source_host"), contract, False)
    validate_status(passed("compiled_host"), contract, True)
    for name in ("assembly", "package", "cli_assets"):
        passed(name)
    compiled = passed("compile")
    if (not isinstance(compiled, dict) or compiled.get("success") is not True
            or not isinstance(compiled.get("targets"), list)
            or set(compiled["targets"]) != {"x86_64_generic", "arm64_macOS_lib"}
            or any(not isinstance(compiled.get(field), str)
                   or not re.fullmatch(r"[0-9a-f]{64}", compiled[field])
                   for field in ("input_sha256", "output_sha256"))):
        raise ValueError("both compiler targets and input/output provenance are required")
    source = source_digest(root)
    windows_manifests = {}
    for target in TARGETS:
        manifest = passed("cli_test_" + target)
        if (not isinstance(manifest, dict) or manifest.get("target") != target
                or manifest.get("execution") != "passed" or manifest.get("commit") != revision
                or manifest.get("source_sha256") != source):
            raise ValueError("native build evidence does not match the release source: " + target)
        if target in WINDOWS_TARGETS:
            windows_manifests[target] = manifest
    name = config["repository"]
    expected = ["dist/" + name + ".zip"]
    expected += ["dist/" + cli_asset_names(config)[target] for target in CLI_ASSET_TARGETS]
    if apple_signing:
        passed("signing")
        passed("signing_proof")
        validate_status(passed("unsigned_compiled_host"), contract, True)
        expected += ["dist/" + name + ".dmg", "dist/" + name + "-signing.json"]
    elif not isinstance(steps.get("signing"), dict) or steps["signing"].get("status") != "not_run":
        raise ValueError("unsigned publication must not conceal signing evidence")
    assets = report.get("assets")
    if (not isinstance(assets, list) or len(assets) != len(expected)
            or not all(isinstance(asset, dict) for asset in assets)
            or [asset.get("path") for asset in assets] != expected
            or report.get("artifact") != assets[0]):
        raise ValueError("acceptance evidence does not list the exact policy-required assets")
    paths = []
    for asset in assets:
        path = root / asset["path"]
        if (type(asset.get("bytes")) is not int or asset["bytes"] <= 0
                or not isinstance(asset.get("sha256"), str)
                or not re.fullmatch(r"[0-9a-f]{64}", asset["sha256"])
                or not path.is_file() or any(item.is_symlink() for item in (path, *path.parents))
                or path.stat().st_size != asset["bytes"] or sha256(path) != asset["sha256"]):
            raise ValueError("downloaded asset does not match accepted bytes: " + path.name)
        paths.append(path)
    for target in WINDOWS_TARGETS:
        verify_windows_executable(paths[0], config, windows_manifests[target], target)
    cli_assets = verify_cli_assets(
        root, config, paths[0], windows_manifests, report, assets)
    windows_step = steps.get("windows_signing")
    if windows_policy:
        if not isinstance(windows_step, dict) or windows_step.get("status") != "passed":
            raise ValueError("Windows signing policy requires central signed-artifact acceptance")
        proof = verify_windows_signing(windows_manifests, config, repository, revision)
        if windows_step.get("details") != proof:
            raise ValueError("Windows signing acceptance differs from the native build manifest")
    elif (not isinstance(windows_step, dict) or windows_step.get("status") != "not_run"
          or any("windows_signing" in manifest for manifest in windows_manifests.values())):
        raise ValueError("unsigned Windows policy cannot conceal signing evidence")
    if apple_signing:
        unsigned = report.get("unsigned_artifact")
        if (not isinstance(unsigned, dict) or unsigned.get("path") != expected[0]
                or not isinstance(unsigned.get("sha256"), str)
                or not re.fullmatch(r"[0-9a-f]{64}", unsigned["sha256"])):
            raise ValueError("unsigned ZIP provenance is required before signing")
        proof = verify_signing_proof(
            root, config, revision, compiled["input_sha256"], unsigned["sha256"], assets)
        if passed("signing_proof") != proof:
            raise ValueError("accepted signing proof differs from the downloaded proof")
        for target, entry in cli_assets.items():
            if proof["cliAssets"][target]["executableSHA256"] != entry["executable_sha256"]:
                raise ValueError("signing proof executable hash differs from the standalone CLI asset")
    if {path.name for path in evidence.parent.iterdir()} != {
            path.name for path in (*paths, evidence)}:
        raise ValueError("release artifact directory contains unvalidated assets")
    return [*paths, evidence]


def publish(root, repository, tag, revision, apple_signing=False, *, create_tag=False):
    assets = verify_assets(root, repository, tag, revision, apple_signing)
    if create_tag:
        create_release_tag(root, repository, tag, revision)
    else:
        verify_tag(root, tag, revision)
    notes = (
        "Compiled component with universal macOS, Windows x64 and Windows ARM64 CLI resources. "
        "Class/method source is excluded; the exact final ZIP passed compiled-host acceptance. "
        "Standalone CLI ZIPs are packaged from the same final component resources. "
        + ("macOS CLI and native libraries are Developer ID signed; the DMG is notarized and stapled. "
           "The dependency-manager ZIP was repacked from that final mounted DMG. "
           if apple_signing else "Unsigned release; no Apple credentials were used. ")
        + "Adjacent acceptance evidence binds the assets, source revision, signing records, "
        "native manifests and host reports. Native Intel/Windows 4D and installed-release "
        "download checks remain separate observations.")
    subprocess.run(["gh", "release", "create", tag, *(str(path) for path in assets),
                    "--repo", repository, "--verify-tag", "--title", tag, "--notes", notes],
                   cwd=root, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--repository", required=True)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--sha", required=True)
    parser.add_argument("--require-apple-signing", action="store_true")
    parser.add_argument("--publish", action="store_true",
                        help="publish verified assets; default only verifies without creating tags/releases")
    parser.add_argument("--create-tag", action="store_true",
                        help="create a new main-only version tag after asset verification; requires --publish")
    args = parser.parse_args()
    try:
        if args.create_tag and not args.publish:
            raise ValueError("--create-tag requires --publish")
        if args.publish:
            publish(args.root, args.repository, args.tag, args.sha, args.require_apple_signing,
                    create_tag=args.create_tag)
        else:
            for asset in verify_assets(args.root, args.repository, args.tag, args.sha,
                                       args.require_apple_signing):
                print(asset)
    except (ValueError, OSError, TypeError, KeyError, subprocess.SubprocessError) as error:
        parser.exit(2, f"release asset verification/publication failed: {error}\n")


if __name__ == "__main__":
    main()
