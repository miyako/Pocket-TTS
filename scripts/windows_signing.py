#!/usr/bin/env python3
"""Verify an Authenticode signing transformation of the native Windows CLI."""
import argparse
import json
import os
from pathlib import Path
import platform
import re
import shutil
import struct
import subprocess
import hashlib
import urllib.error
import urllib.request

from build_cli import smoke_test
from build_provenance import commit, sha256, verify
from ci_config import load_config


TARGET = "windows-x64"


def paths(root):
    root = Path(root).resolve()
    config = load_config(root, initialized=True)
    binary = root / "build" / TARGET / (config["cli"] + ".exe")
    backup = root / "build" / "windows-unsigned"
    return root, config, binary, backup


def release_revision(root):
    revision = os.environ.get("RELEASE_SHA", "")
    if not re.fullmatch(r"[0-9a-f]{40}", revision) or commit(root) != revision:
        raise ValueError("Windows signing requires the exact release checkout")


def regular(path):
    if not path.is_file() or any(item.is_symlink() for item in (path, *path.parents)):
        raise ValueError("Windows signing requires regular files without symlinks: " + str(path))


def snapshot(root):
    root, config, binary, backup = paths(root)
    release_revision(root)
    manifest = binary.with_name("build-manifest.json")
    regular(binary)
    regular(manifest)
    status = verify(root, TARGET, binary)
    if status.get("execution") != "passed":
        raise ValueError("Windows signing requires a natively tested CLI")
    if backup.exists() or any(path.is_symlink() for path in (backup, *backup.parents)):
        raise ValueError("Windows unsigned snapshot already exists or traverses a symlink")
    backup.mkdir()
    shutil.copyfile(binary, backup / binary.name)
    shutil.copyfile(manifest, backup / manifest.name)
    if os.environ.get("GITHUB_OUTPUT"):
        with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as output:
            output.write("cli=" + config["cli"] + "\n")


def pe_fields(data):
    def require(condition):
        if not condition:
            raise ValueError("invalid Windows x64 PE image")

    require(len(data) >= 64 and data[:2] == b"MZ")
    header = struct.unpack_from("<I", data, 60)[0]
    require(header >= 64 and header + 24 <= len(data) and data[header:header + 4] == b"PE\0\0")
    require(struct.unpack_from("<H", data, header + 4)[0] == 0x8664)
    optional = header + 24
    optional_size = struct.unpack_from("<H", data, header + 20)[0]
    require(optional_size >= 152 and optional + optional_size <= len(data))
    require(struct.unpack_from("<H", data, optional)[0] == 0x20B)
    require(struct.unpack_from("<I", data, optional + 108)[0] >= 5)
    directory = optional + 144
    return optional + 64, directory, struct.unpack_from("<II", data, directory)


def verify_transformation(unsigned, signed):
    before = unsigned.read_bytes()
    after = signed.read_bytes()
    checksum, directory, old_certificate = pe_fields(before)
    new_checksum, new_directory, (offset, size) = pe_fields(after)
    if (old_certificate != (0, 0) or (checksum, directory) != (new_checksum, new_directory)
            or offset < len(before) or offset > len(before) + 7 or offset % 8
            or size < 8 or offset + size != len(after) or any(after[len(before):offset])):
        raise ValueError("unexpected Authenticode certificate layout")
    length, revision, kind = struct.unpack_from("<IHH", after, offset)
    if (length < 8 or (length + 7) // 8 * 8 != size
            or revision != 0x200 or kind != 2 or any(after[offset + length:])):
        raise ValueError("invalid Authenticode certificate record")
    original, result = bytearray(before), bytearray(after[:len(before)])
    for position, width in ((checksum, 4), (directory, 8)):
        original[position:position + width] = result[position:position + width] = bytes(width)
    if original != result:
        raise ValueError("signing changed executable content outside signature fields")


def verify_signature(binary, publisher):
    if not publisher or not publisher.strip():
        raise ValueError("the expected Windows publisher must be configured")
    if platform.system() != "Windows" or not os.environ.get("SystemRoot"):
        raise ValueError("Authenticode verification requires a Windows host")
    env = dict(os.environ, SIGNED_FILE=str(binary), EXPECTED_PUBLISHER=publisher)
    command = (
        "$ErrorActionPreference = 'Stop'; "
        "Import-Module (Join-Path $env:SystemRoot "
        "'System32\\WindowsPowerShell\\v1.0\\Modules\\Microsoft.PowerShell.Security\\Microsoft.PowerShell.Security.psd1') "
        "-ErrorAction Stop; "
        "$signature = Get-AuthenticodeSignature -LiteralPath $env:SIGNED_FILE -ErrorAction Stop; "
        "if ($signature.Status -ne 'Valid') { throw ('Authenticode status: ' + $signature.Status) }; "
        "if ($null -eq $signature.SignerCertificate -or "
        "$signature.SignerCertificate.Subject -cne $env:EXPECTED_PUBLISHER) "
        "{ throw 'Authenticode publisher mismatch' }; "
        "if ($null -eq $signature.TimeStamperCertificate) { throw 'Authenticode timestamp missing' }"
    )
    executable = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
    subprocess.run([str(executable), "-NoProfile", "-NonInteractive", "-Command", command],
                   env=env, check=True, timeout=60)


def digest(value, label):
    match = re.fullmatch(r"(?:sha256:)?([0-9a-fA-F]{64})", str(value).strip())
    if not match:
        raise ValueError(label + " must be a SHA-256 digest")
    return match.group(1).lower()


def verify_artifact_metadata(artifact_id, expected_digest, label):
    repository = os.environ.get("GITHUB_REPOSITORY", "")
    token = os.environ.get("GITHUB_TOKEN", "")
    api_url = "https://api.github.com"
    run_id = os.environ.get("GITHUB_RUN_ID", "")
    attempt = os.environ.get("GITHUB_RUN_ATTEMPT", "")
    revision = os.environ.get("RELEASE_SHA", "")
    repository_id = os.environ.get("GITHUB_REPOSITORY_ID", "")
    if (not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository)
            or not token or not re.fullmatch(r"[0-9]+", run_id)
            or not re.fullmatch(r"[0-9]+", attempt)
            or not re.fullmatch(r"[0-9a-f]{40}", revision)
            or not re.fullmatch(r"[0-9]+", repository_id)):
        raise ValueError("GitHub artifact verification requires repository, token and release-run identity")
    request = urllib.request.Request(
        api_url + "/repos/" + repository + "/actions/artifacts/" + artifact_id,
        headers={
            "Accept": "application/vnd.github+json",
            "Authorization": "Bearer " + token,
            "X-GitHub-Api-Version": "2022-11-28",
        })
    try:
        with urllib.request.urlopen(request, timeout=20) as response:
            metadata = json.loads(response.read().decode("utf-8"))
    except (OSError, ValueError, urllib.error.URLError, TimeoutError):
        raise ValueError("GitHub " + label + " artifact metadata could not be verified") from None
    run = metadata.get("workflow_run") if isinstance(metadata, dict) else None
    expected_name = "windows-" + label + "-" + run_id + "-" + attempt
    if (not isinstance(run, dict)
            or str(metadata.get("id")) != artifact_id
            or metadata.get("name") != expected_name
            or metadata.get("expired") is not False
            or digest(metadata.get("digest", ""), label + " artifact metadata digest") != expected_digest
            or str(run.get("id")) != run_id
            or str(run.get("repository_id")) != repository_id
            or str(run.get("head_sha")) != revision
            or type(metadata.get("size_in_bytes")) is not int or metadata["size_in_bytes"] <= 0):
        raise ValueError("GitHub " + label + " artifact metadata does not match the release run and digest")
    return {
        "id": artifact_id,
        "name": expected_name,
        "digest": expected_digest,
        "run_id": run_id,
        "repository_id": repository_id,
        "head_sha": revision,
        "size_in_bytes": metadata["size_in_bytes"],
    }


def verify_central_artifact(root, config, binary, manifest, signed_dir):
    signed_dir = Path(signed_dir).resolve()
    if signed_dir.is_symlink() or not signed_dir.is_dir():
        raise ValueError("central signed artifact directory is missing or unsafe")
    expected_names = {"evidence.json", "original/" + binary.name, "signed/" + binary.name}
    actual_names = {
        path.relative_to(signed_dir).as_posix()
        for path in signed_dir.rglob("*")
        if path.is_file()
    }
    directories = {
        path.relative_to(signed_dir).as_posix()
        for path in signed_dir.rglob("*")
        if path.is_dir()
    }
    if (actual_names != expected_names or directories - {"original", "signed"}
            or any(path.is_symlink() for path in signed_dir.rglob("*"))):
        raise ValueError("central signed artifact contains unexpected or missing files")
    evidence_path = signed_dir / "evidence.json"
    regular(evidence_path)
    evidence = json.loads(evidence_path.read_text(encoding="utf-8"))
    source = evidence.get("source") if isinstance(evidence, dict) else None
    expected_service = (
        "miyako/4d-windows-signing/.github/workflows/sign-windows.yml"
        "@64b109de5473650452815bffe045dc2006abfaf4"
    )
    repository = os.environ.get("GITHUB_REPOSITORY", "")
    revision = os.environ.get("RELEASE_SHA", "")
    input_id = os.environ.get("INPUT_UNSIGNED_ARTIFACT_ID", "")
    input_digest = digest(os.environ.get("INPUT_UNSIGNED_ARTIFACT_DIGEST", ""), "unsigned artifact digest")
    signed_id = os.environ.get("SIGNED_ARTIFACT_ID", "")
    signed_digest = digest(os.environ.get("SIGNED_ARTIFACT_DIGEST", ""), "signed artifact digest")
    run_id = os.environ.get("GITHUB_RUN_ID", "")
    attempt = os.environ.get("GITHUB_RUN_ATTEMPT", "")
    expected_source = {
        "repository": repository,
        "repository_id": os.environ.get("GITHUB_REPOSITORY_ID"),
        "owner_id": os.environ.get("GITHUB_REPOSITORY_OWNER_ID"),
        "workflow_ref": repository + "/.github/workflows/build.yml@refs/heads/main",
        "service_workflow_ref": expected_service,
        "ref": "refs/heads/main",
        "event": "workflow_dispatch",
        "commit": revision,
        "run_id": run_id,
        "run_attempt": attempt,
        "artifact_id": input_id,
        "artifact_sha256": input_digest,
        "policy_ref": "miyako/4d-windows-signing@refs/heads/main",
    }
    if evidence.get("schema_version") != 1 or not isinstance(source, dict):
        raise ValueError("central signing evidence has an unsupported schema")
    for key, expected in expected_source.items():
        actual = source.get(key) if isinstance(source, dict) else None
        if expected is None or str(actual) != str(expected):
            raise ValueError("central signing evidence does not match caller " + key)
    if (not re.fullmatch(r"[0-9a-f]{40}", revision)
            or not re.fullmatch(r"[0-9]+", input_id)
            or not re.fullmatch(r"[0-9]+", signed_id)
            or not re.fullmatch(r"[0-9]+", run_id)
            or not re.fullmatch(r"[0-9]+", attempt)
            or not re.fullmatch(r"[0-9a-f]{40}", str(source.get("policy_sha", "")))):
        raise ValueError("central signing run, artifact or policy provenance is malformed")
    unsigned_artifact = verify_artifact_metadata(input_id, input_digest, "unsigned")
    signed_artifact = verify_artifact_metadata(signed_id, signed_digest, "signed")
    native = json.loads(manifest.read_text(encoding="utf-8"))
    original = signed_dir / "original" / binary.name
    signed = signed_dir / "signed" / binary.name
    for path in (original, signed):
        regular(path)
    original_hash = hashlib.sha256(original.read_bytes()).hexdigest()
    signed_hash = hashlib.sha256(signed.read_bytes()).hexdigest()
    if (original.read_bytes() != binary.read_bytes()
            or original_hash != native.get("binary_sha256")):
        raise ValueError("central signing did not preserve the exact native Windows build")
    files = evidence.get("files")
    if not isinstance(files, list) or len(files) != 1 or not isinstance(files[0], dict):
        raise ValueError("central signing evidence must cover exactly one configured CLI")
    file_record = files[0]
    signature = file_record.get("signature")
    if (file_record.get("path") != binary.name
            or file_record.get("original_sha256") != original_hash
            or file_record.get("signed_sha256") != signed_hash
            or not isinstance(signature, dict)
            or signature.get("valid") is not True
            or signature.get("timestamped") is not True
            or not isinstance(signature.get("subject"), str) or not signature["subject"]
            or not isinstance(signature.get("profile_eku"), str) or not signature["profile_eku"]
            or not re.fullmatch(r"[0-9a-f]{64}", str(signature.get("signer_root_sha256", "")).lower())
            or not re.fullmatch(r"[0-9a-f]{64}", str(signature.get("timestamp_root_sha256", "")).lower())):
        raise ValueError("central signing evidence lacks valid publisher, profile and timestamp checks")
    verify_transformation(binary, signed)
    verify_signature(signed, signature["subject"])
    return {
        "service_workflow_ref": expected_service,
        "policy_ref": source["policy_ref"],
        "policy_sha": source["policy_sha"],
        "unsigned_artifact_id": input_id,
        "unsigned_artifact_digest": input_digest,
        "signed_artifact_id": signed_id,
        "signed_artifact_digest": signed_digest,
        "unsigned_artifact_metadata": unsigned_artifact,
        "signed_artifact_metadata": signed_artifact,
        "unsigned_binary_sha256": original_hash,
        "binary_sha256": signed_hash,
        "evidence": evidence,
    }, signed


def finalize(root, signed_dir=None):
    root, config, binary, backup = paths(root)
    release_revision(root)
    manifest = binary.with_name("build-manifest.json")
    for path in (binary, manifest):
        regular(path)
    status = verify(root, TARGET, binary)
    if status.get("execution") != "passed":
        raise ValueError("Windows release requires a natively tested CLI")
    if signed_dir is None:
        if os.environ.get("WINDOWS_SIGNING") != "false":
            raise ValueError("signed Windows policy requires the central signer artifact")
        return
    if os.environ.get("WINDOWS_SIGNING") != "true":
        raise ValueError("central signing artifact is not authorized by version policy")
    signing, signed = verify_central_artifact(root, config, binary, manifest, signed_dir)
    signed_hash = signing["binary_sha256"]
    backup.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(binary, backup / binary.name)
    shutil.copyfile(manifest, backup / manifest.name)
    shutil.copyfile(signed, binary)
    smoke_test(binary, config["version"], root / "tests" / "cli-contract.json")
    if sha256(binary) != signed_hash:
        raise ValueError("signed Windows executable changed during CLI verification")
    status["windows_signing"] = signing
    status["binary_sha256"] = signed_hash
    temporary = manifest.with_name("build-manifest.json.tmp")
    if temporary.exists() or temporary.is_symlink():
        raise ValueError("Windows signing manifest temporary path already exists")
    temporary.write_text(json.dumps(status, indent=2) + "\n", encoding="utf-8")
    temporary.replace(manifest)
    verify(root, TARGET, binary)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", choices=("snapshot", "finalize"))
    parser.add_argument("--root", type=Path, default=Path("."))
    parser.add_argument("--signed-artifact", type=Path)
    args = parser.parse_args()
    try:
        if args.stage == "snapshot":
            snapshot(args.root)
        else:
            finalize(args.root, args.signed_artifact)
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        parser.exit(2, "Windows signing verification failed: " + str(error) + "\n")


if __name__ == "__main__":
    main()
