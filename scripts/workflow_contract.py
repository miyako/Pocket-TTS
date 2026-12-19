#!/usr/bin/env python3
"""Validate the inherited CI, Bump version and Build roles without mutations."""
import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import shlex
import subprocess

from initialize import github_repository


ROOT = Path(__file__).resolve().parents[1]
REQUIRED_SECRETS = {
    "APPLE_DEVELOPER_ID_CERTIFICATE", "APPLE_DEVELOPER_ID_CERTIFICATE_PASSWORD",
    "KEYCHAIN_PASSWORD", "NOTARYTOOL_APPLE_ID", "NOTARYTOOL_TEAM_ID",
    "NOTARYTOOL_PASSWORD",
}
SECRETS = REQUIRED_SECRETS | {"CODESIGN_APPLE_ID"}
COMMANDS = {
    "workflow_contract.py": "python scripts/workflow_contract.py",
    "generate_icons.py": "python scripts/generate_icons.py --check",
    "unittest discover": "python -m unittest discover -s tests -v",
    "ci_config.py matrix": "python scripts/ci_config.py matrix",
    "test_cli.py": "python -m unittest discover -s tests -p test_cli.py -v",
    "scripts/build_cli.py": 'python scripts/build_cli.py --target "$CLI_TARGET" --language "$CLI_LANGUAGE"',
    "ci_config.py assemble": "python scripts/ci_config.py assemble",
    "ci_config.py cli-assets": "python scripts/ci_config.py cli-assets --inspection",
    "ci_config.py download-tool4d": "python scripts/ci_config.py download-tool4d",
    "release_source.py --repository": 'python scripts/release_source.py --repository "$GITHUB_REPOSITORY" preflight',
    "release_source.py": 'python scripts/release_source.py --repository "$GITHUB_REPOSITORY" bump --mode "$MODE"',
    "sign_release.py": "python scripts/sign_release.py policy --root .",
    "ci_config.py validate": 'python scripts/ci_config.py validate --release --tag "$RELEASE_TAG"',
    "pip install -r tooling/requirements-workflow.txt": "python -m pip install -r tooling/requirements-workflow.txt",
    "scripts/release_assets.py": '''
signing=()
if [ "$APPLE_SIGNING" = "true" ]; then signing+=(--require-apple-signing); fi
python scripts/release_assets.py --repository "$GH_REPO" --tag "$RELEASE_TAG" \\
  --sha "$RELEASE_SHA" "${signing[@]}" --create-tag --publish
''',
}
def shell_tokens(text):
    tokens = shlex.split(text.replace("\\\n", ""), comments=True)
    if tokens and tokens[0] == "python3":
        tokens[0] = "python"
    return tokens


def invocation(step, expected, label):
    require(shell_tokens(step["run"]) == shell_tokens(expected),
            "required executable invocation: " + label)


def require(condition, message):
    if not condition:
        raise ValueError("workflow contract: " + message)


def regular(root, relative):
    path = root / relative
    require(path.is_file() and not any(p.is_symlink() for p in (path, *path.parents)),
            "required regular file: " + str(relative))
    return path


def unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "duplicate configuration key: " + str(key))
        result[key] = value
    return result


def configuration(root):
    value = json.loads(regular(root, "workflow-contract.json").read_text(),
                       object_pairs_hook=unique)
    require(isinstance(value, dict) and set(value) == {"schema", "profile", "version_surfaces"},
            "unsupported configuration fields")
    require(type(value["schema"]) is int and value["schema"] == 1
            and value["profile"] == "cli-universal-v2", "unsupported workflow profile")
    require(isinstance(value["version_surfaces"], list), "version_surfaces must be an array")
    identities = set()
    for surface in value["version_surfaces"]:
        require(isinstance(surface, dict), "version surface must be an object")
        kind = surface.get("kind")
        fields = ({"kind", "path", "pointer"} if kind == "json-pointer"
                  else {"kind", "path", "prefix", "suffix", "count"})
        require(kind in {"json-pointer", "literal"} and set(surface) == fields,
                "unsupported version surface")
        path = surface["path"]
        require(isinstance(path, str) and path and "\\" not in path and ":" not in path
                and not PurePosixPath(path).is_absolute()
                and all(part not in {"", ".", ".."} for part in path.split("/"))
                and path.split("/")[0] not in {".git", ".github", "build", "dist", ".tools"}
                and path not in {"workflow-contract.json", "release-policy.json"},
                "unsafe version surface path")
        if kind == "json-pointer":
            pointer = surface["pointer"]
            require(isinstance(pointer, str) and pointer.startswith("/")
                    and not re.search(r"~(?![01])", pointer), "invalid version JSON pointer")
            identity = (path, kind, pointer)
        else:
            require(all(isinstance(surface[field], str) and surface[field]
                        for field in ("prefix", "suffix"))
                    and type(surface["count"]) is int and surface["count"] > 0,
                    "literal surface requires delimiters and a positive exact count")
            identity = (path, kind, surface["prefix"], surface["suffix"])
        require(identity not in identities, "duplicate version surface")
        identities.add(identity)
    return value


def yaml_document(path):
    try:
        import yaml
    except ImportError as error:
        raise ValueError("install tooling/requirements-workflow.txt before workflow validation") from error

    class Loader(yaml.SafeLoader):
        pass

    Loader.yaml_implicit_resolvers = {
        key: [(tag, regex) for tag, regex in entries
              if tag != "tag:yaml.org,2002:bool"]
        for key, entries in Loader.yaml_implicit_resolvers.items()
    }
    Loader.add_implicit_resolver("tag:yaml.org,2002:bool",
                                 re.compile(r"^(?:true|false)$"), list("tf"))

    def mapping(loader, node):
        require(not any(key.value == "<<" for key, _ in node.value),
                "YAML merge keys are not supported")
        return unique([(loader.construct_object(key), loader.construct_object(value))
                       for key, value in node.value])

    Loader.add_constructor("tag:yaml.org,2002:map", mapping)
    try:
        value = yaml.load(path.read_text(encoding="utf-8"), Loader=Loader)
    except yaml.YAMLError as error:
        raise ValueError("invalid workflow YAML: " + str(error)) from error
    require(isinstance(value, dict), "workflow YAML must be an object")
    return value


def validate(root=ROOT):
    root = Path(root).resolve()
    configuration(root)
    folder = root / ".github/workflows"
    require(folder.is_dir() and not folder.is_symlink(), "missing workflow directory")
    require({p.name for p in folder.iterdir()} == {"ci.yml", "bump-version.yml", "build.yml"},
            "exactly ci.yml, bump-version.yml and build.yml are required")
    documents = {name: yaml_document(regular(root, ".github/workflows/" + name + ".yml"))
                 for name in ("ci", "bump-version", "build")}
    ci, bump, build = documents["ci"], documents["bump-version"], documents["build"]
    require(ci.get("name") == "CI" and bump.get("name") == "Bump version"
            and build.get("name") == "Build", "workflow names must be CI/Bump version/Build")
    ci_trigger = ci.get("on")
    require(isinstance(ci_trigger, dict), "CI triggers must be an object")
    reusable = ci_trigger.get("workflow_call")
    require(isinstance(reusable, dict) and set(reusable) == {"inputs"}, "unexpected reusable CI fields")
    calls = reusable["inputs"]
    require(isinstance(calls, dict) and all(isinstance(value, dict) for value in calls.values()),
            "reusable CI inputs must be objects")
    semantic_trigger = dict(ci_trigger, workflow_call={"inputs": {
        name: {key: value for key, value in fields.items() if key != "description"}
        for name, fields in calls.items()}})
    require(semantic_trigger == {
        "push": {"branches": ["**"]}, "pull_request": None, "workflow_dispatch": None,
        "workflow_call": {"inputs": {
            "source_sha": {"type": "string", "default": ""},
            "release_call": {"type": "boolean", "default": False}}},
    }, "CI triggers/reusable inputs must retain the canonical contract")
    for document in (bump, build):
        trigger = document.get("on")
        require(isinstance(trigger, dict) and set(trigger) == {"workflow_dispatch"},
                "release-facing actions must be manual only")
    bump_inputs = bump["on"]["workflow_dispatch"]["inputs"]
    require(set(bump_inputs) == {"mode"}, "Bump version accepts only mode")
    mode = bump_inputs["mode"]
    require(mode.get("type") == "choice" and mode.get("required") is True
            and mode.get("options") == ["patch", "minor", "major"] and mode.get("default") == "patch",
            "Bump version requires patch/minor/major with default patch")
    dispatch = build["on"]["workflow_dispatch"]
    require(not (dispatch or {}).get("inputs"), "Build has no inputs: signing follows the version policy")
    require(build.get("concurrency") == {"group": "publish", "cancel-in-progress": False},
            "Build must not cancel an active publication")
    require(bump.get("concurrency") == {
        "group": "bump-version-${{ github.ref }}", "cancel-in-progress": False},
        "serialize source bumps per selected branch")
    expected_jobs = {
        "ci": {"configuration": None, "native": "configuration", "assembly": ["configuration", "native"]},
        "bump-version": {"bump": None},
        "build": {"preflight": None, "native": "preflight",
                  "windows_stage": ["preflight", "native"],
                  "windows_sign": ["preflight", "windows_stage"],
                  "windows_verify": ["preflight", "native", "windows_stage", "windows_sign"],
                  "compile": ["preflight", "native", "windows_verify"],
                  "publish": ["preflight", "compile"]},
    }
    for name, document in documents.items():
        require(document.get("permissions") == {"contents": "read"}, "default contents permission must be read")
        jobs = document["jobs"]
        # GitHub rejects entire workflow files whose job identifiers start with
        # a digit: the run is created, fails, and carries zero jobs/check runs
        # while being labeled by the file path instead of the workflow name.
        # Observed live with a job id "4d-acceptance" (miyako/webp run
        # 44876802506); the renamed identical file parsed and ran (44876936674).
        for job_name in jobs:
            require(re.fullmatch(r"[A-Za-z_][A-Za-z0-9_-]*", job_name),
                    "job identifiers must start with a letter or underscore "
                    "(the workflow file is invalid otherwise): " + name + ":" + job_name)
        require(set(jobs) == set(expected_jobs[name]), "unsupported job graph: " + name)
        for job_name, job in jobs.items():
            require(job.get("needs") == expected_jobs[name][job_name], "missing mandatory job dependency")
            permissions = ({"contents": "write"} if (name, job_name) in {
                ("bump-version", "bump"), ("build", "publish")} else None)
            if (name, job_name) == ("build", "windows_sign"):
                permissions = {"contents": "read", "actions": "read", "id-token": "write"}
            elif (name, job_name) == ("build", "windows_verify"):
                permissions = {"contents": "read", "actions": "read"}
            require(job.get("permissions") == permissions, "unexpected job write permission")
            require(name == "ci" or (job_name in {"windows_sign", "windows_verify"} and "if" in job)
                    or "if" not in job, "release jobs cannot bypass acceptance")
            require("continue-on-error" not in job, "job failure bypass prohibited")
            for step in job.get("steps", []):
                require("continue-on-error" not in step, "step failure bypass prohibited")
                if step.get("uses") == "actions/checkout@v4":
                    expected_ref = ("${{ inputs.source_sha || github.sha }}" if name == "ci" else
                                    "${{ github.sha }}" if job_name in {"bump", "preflight"}
                                    else "${{ needs.preflight.outputs.source_sha }}")
                    require(step.get("with", {}).get("ref") == expected_ref, "checkout must use canonical source SHA")
                    if job_name in {"bump", "preflight", "publish"}:
                        require(step["with"].get("fetch-depth") == 0, "release source requires full history")
    native = build["jobs"]["native"]
    require(native.get("uses") == "./.github/workflows/ci.yml"
            and native.get("with") == {"source_sha": "${{ needs.preflight.outputs.source_sha }}", "release_call": True},
            "Build must reuse CI at the dispatch SHA without duplicate host acceptance")

    def command(job, needle, condition=None):
        steps = job["steps"]
        matches = [(index, step) for index, step in enumerate(steps) if needle in step.get("run", "")]
        require(len(matches) == 1, "required unique entry point: " + needle)
        require(matches[0][1].get("if") == condition, "required step cannot be skipped: " + needle)
        if needle in COMMANDS:
            invocation(matches[0][1], COMMANDS[needle], needle)
        return matches[0]

    version = build["jobs"]["preflight"]
    guard = version["steps"][0]
    guard_commands = [tokens for line in guard.get("run", "").splitlines()
                      if (tokens := shell_tokens(line))]
    require(guard.get("if") == "github.ref != 'refs/heads/main'"
            and len(guard_commands) == 2 and guard_commands[0][0] == "echo"
            and guard_commands[1] == ["exit", "1"], "Build requires a fail-closed main guard")
    order = [command(version, needle)[0] for needle in (
        "scripts/workflow_contract.py", "release_source.py --repository",
        "ci_config.py validate", "sign_release.py")]
    require(order == sorted(order), "release preparation order changed")
    require(version["outputs"] == {
        "source_sha": "${{ steps.source.outputs.source_sha }}", "release_tag": "${{ steps.source.outputs.release_tag }}",
        "apple_signing": "${{ steps.signing_policy.outputs.apple_signing }}",
        "windows_signing": "${{ steps.signing_policy.outputs.windows_signing }}"},
        "preflight outputs must identify the dispatch SHA/source version/policy")
    source = command(version, "release_source.py --repository")[1]
    require(source.get("id") == "source" and source.get("env") == {"GH_TOKEN": "${{ github.token }}"},
            "preflight must check authenticated remote availability")
    bump_job = bump["jobs"]["bump"]
    require(command(bump_job, "scripts/workflow_contract.py")[0]
            < command(bump_job, "release_source.py")[0], "validate before source mutation")
    require(command(bump_job, "release_source.py")[1].get("env") == {"MODE": "${{ inputs.mode }}"},
            "source-only bump consumes the semantic selector")
    require(command(version, "ci_config.py validate")[1].get("env") == {
        "FOURD_ENABLED": "${{ vars.FOURD_ENABLED }}", "RELEASE_TAG": "${{ steps.source.outputs.release_tag }}"},
        "preflight requires explicit hosted 4D opt-in for the source version")
    for job, allowed in ((bump_job, {"workflow_contract.py", "release_source.py",
                                    "pip install -r tooling/requirements-workflow.txt"}),
                         (version, {"workflow_contract.py", "release_source.py --repository",
                                    "ci_config.py validate", "sign_release.py",
                                    "pip install -r tooling/requirements-workflow.txt"})):
        for step in job["steps"]:
            if step is guard:
                continue
            if "run" in step:
                require(sum(needle in step["run"] for needle in allowed) == 1,
                        "source preparation cannot build, tag, release or dispatch")
            else:
                require(step.get("uses") in {"actions/checkout@v4", "actions/setup-python@v5"},
                        "source preparation may only use checkout and Python setup")
        require(sum(step.get("uses") == "actions/checkout@v4" for step in job["steps"]) == 1,
                "source preparation requires exactly one immutable checkout")
    stage = build["jobs"]["windows_stage"]
    require(stage.get("runs-on") == "windows-2022"
            and stage.get("outputs") == {
                "artifact_id": "${{ steps.unsigned.outputs.artifact-id }}",
                "artifact_digest": "${{ steps.unsigned.outputs.artifact-digest }}"},
            "Windows staging must expose upload-artifact ID and digest")
    stage_steps = stage["steps"]
    require(len(stage_steps) == 6
            and stage_steps[0].get("uses") == "actions/checkout@v4"
            and stage_steps[0].get("with") == {"ref": "${{ needs.preflight.outputs.source_sha }}"}
            and stage_steps[1].get("uses") == "actions/setup-python@v5"
            and stage_steps[2].get("uses") == "actions/download-artifact@v4"
            and stage_steps[2].get("with") == {"name": "cli-windows-x64", "path": "build/windows-x64"}
            and stage_steps[3].get("uses") == "actions/download-artifact@v4"
            and stage_steps[3].get("with") == {"name": "cli-windows-arm", "path": "build/windows-arm"}
            and stage_steps[4].get("id") is None
            and stage_steps[4].get("env") == {"RELEASE_SHA": "${{ needs.preflight.outputs.source_sha }}"}
            and stage_steps[4].get("run") == "python scripts/windows_signing.py snapshot"
            and stage_steps[5].get("id") == "unsigned"
            and stage_steps[5].get("with") == {
                "name": "windows-unsigned-${{ github.run_id }}-${{ github.run_attempt }}",
                "path": "build/windows-unsigned",
                "if-no-files-found": "error", "retention-days": 1}
            and stage_steps[5].get("uses") == "actions/upload-artifact@v4",
            "Windows signer input must be an exact, run-attempt-bound unsigned directory")
    signer = build["jobs"]["windows_sign"]
    signer_sha = "64b109de5473650452815bffe045dc2006abfaf4"
    require(signer.get("if") == "needs.preflight.outputs.windows_signing == 'true'"
            and signer.get("uses") == (
                "miyako/4d-windows-signing/.github/workflows/sign-windows.yml@" + signer_sha)
            and signer.get("with") == {
                "unsigned-artifact-id": "${{ needs.windows_stage.outputs.artifact_id }}",
                "unsigned-artifact-digest": "${{ needs.windows_stage.outputs.artifact_digest }}"},
            "Windows signing must call only the centrally authorized immutable workflow")
    verify_job = build["jobs"]["windows_verify"]
    verify_condition = (
        "always() && needs.windows_stage.result == 'success' && "
        "((needs.preflight.outputs.windows_signing == 'true' && needs.windows_sign.result == 'success') || "
        "(needs.preflight.outputs.windows_signing == 'false' && needs.windows_sign.result == 'skipped'))"
    )
    require(verify_job.get("if") == verify_condition
            and verify_job.get("strategy") == {
                "fail-fast": False,
                "matrix": {"include": [
                    {"target": "windows-x64", "runner": "windows-2022", "artifact": "x64"},
                    {"target": "windows-arm", "runner": "windows-11-arm", "artifact": "arm"},
                ]}}
            and verify_job.get("runs-on") == "${{ matrix.runner }}"
            and verify_job.get("env") == {
                "RELEASE_SHA": "${{ needs.preflight.outputs.source_sha }}",
                "WINDOWS_SIGNING": "${{ needs.preflight.outputs.windows_signing }}",
                "INPUT_UNSIGNED_ARTIFACT_ID": "${{ needs.windows_stage.outputs.artifact_id }}",
                "INPUT_UNSIGNED_ARTIFACT_DIGEST": "${{ needs.windows_stage.outputs.artifact_digest }}",
                "SIGNED_ARTIFACT_ID": "${{ needs.windows_sign.outputs.signed-artifact-id }}",
                "SIGNED_ARTIFACT_DIGEST": "${{ needs.windows_sign.outputs.signed-artifact-digest }}",
                "GITHUB_REPOSITORY_ID": "${{ github.repository_id }}",
                "GITHUB_REPOSITORY_OWNER_ID": "${{ github.repository_owner_id }}",
                "GITHUB_TOKEN": "${{ github.token }}"},
            "Windows verification must handle only signed success or policy-disabled skip")
    verify_steps = verify_job["steps"]
    require(len(verify_steps) == 8
            and verify_steps[0].get("uses") == "actions/checkout@v4"
            and verify_steps[0].get("with") == {"ref": "${{ needs.preflight.outputs.source_sha }}"}
            and verify_steps[1].get("uses") == "actions/setup-python@v5"
            and verify_steps[2].get("uses") == "actions/download-artifact@v4"
            and verify_steps[2].get("with") == {"name": "cli-windows-x64", "path": "build/windows-x64"}
            and verify_steps[3].get("uses") == "actions/download-artifact@v4"
            and verify_steps[3].get("with") == {"name": "cli-windows-arm", "path": "build/windows-arm"}
            and verify_steps[4].get("if") == "needs.preflight.outputs.windows_signing == 'true'"
            and verify_steps[4].get("uses") == "actions/download-artifact@v4"
            and verify_steps[4].get("with") == {
                "artifact-ids": "${{ needs.windows_sign.outputs.signed-artifact-id }}",
                "merge-multiple": True,
                "path": "build/central-signed"}
            and verify_steps[5].get("if") == "needs.preflight.outputs.windows_signing == 'false'"
            and verify_steps[5].get("run") ==
            "python scripts/windows_signing.py finalize --target \"${{ matrix.target }}\""
            and verify_steps[6].get("if") == "needs.preflight.outputs.windows_signing == 'true'"
            and verify_steps[6].get("run") ==
            "python scripts/windows_signing.py finalize --target \"${{ matrix.target }}\" "
            "--signed-artifact build/central-signed"
            and verify_steps[7].get("uses") == "actions/upload-artifact@v4"
            and verify_steps[7].get("with") == {
                "name": "cli-windows-${{ matrix.artifact }}-release",
                "path": "build/${{ matrix.target }}/*",
                "if-no-files-found": "error", "retention-days": 7},
            "Windows verification must produce the exact manifest-bound native artifact")
    compile_job = build["jobs"]["compile"]
    windows_downloads = [(step["with"]["name"], step["with"]["path"])
                         for step in compile_job["steps"]
                         if step.get("uses") == "actions/download-artifact@v4"
                         and step.get("with", {}).get("path") in {"build/windows-x64", "build/windows-arm"}]
    require(windows_downloads == [
        ("cli-windows-x64-release", "build/windows-x64"),
        ("cli-windows-arm-release", "build/windows-arm"),
    ], "component assembly must consume both verified Windows release artifacts")
    require(compile_job["env"].get("RELEASE_SHA") == "${{ needs.preflight.outputs.source_sha }}"
            and compile_job["env"].get("RELEASE_TAG") == "${{ needs.preflight.outputs.release_tag }}",
            "compiler/signing environment must use the version SHA/tag")
    command(compile_job, "ci_config.py validate")
    command(compile_job, "ci_config.py download-tool4d")
    acceptance = [step for step in compile_job["steps"] if "scripts/accept_hosted.py" in step.get("run", "")]
    require(len(acceptance) == 2, "require separate unsigned/signed acceptance branches")
    for step, enabled in zip(acceptance, ("false", "true")):
        require(step.get("if") == "needs.preflight.outputs.apple_signing == '" + enabled + "'",
                "acceptance must follow effective signing policy")
        require(("--require-apple-signing" in step["run"]) == (enabled == "true"),
                "signing cannot be downgraded")
        expected = ('python scripts/accept_hosted.py --repository "$GITHUB_REPOSITORY" '
                    '--tool4d .tools/tool4d.app/Contents/MacOS/tool4d --tag "$RELEASE_TAG"'
                    + (" --require-apple-signing" if enabled == "true" else ""))
        invocation(step, expected, "final package acceptance")
        require(step.get("env", {}) == ({key: "${{ secrets." + key + " }}" for key in SECRETS}
                                       if enabled == "true" else {}), "signing secret contract changed")
    for name, document in documents.items():
        references = re.findall(r"secrets\.([A-Z_]+)", json.dumps(document))
        require(sorted(references) == (sorted(SECRETS) if name == "build" else []),
                "secret references outside the signed acceptance step")
        for job in document["jobs"].values():
            for step in job.get("steps", []):
                text = json.dumps(step)
                require("set-release-secrets.sh" not in text and "gh secret set" not in text,
                        "credential setup is user-owned")
                if step is not acceptance[1]:
                    require("secrets." not in text, "secrets must only reach the gated signing stage")
    publication = command(build["jobs"]["publish"], "scripts/release_assets.py")[1]
    require("--create-tag --publish" in publication["run"]
            and '"$RELEASE_SHA"' in publication["run"], "verify accepted assets before atomic tag/publication")
    require(publication["env"].get("RELEASE_SHA") == "${{ needs.preflight.outputs.source_sha }}"
            and publication["env"].get("RELEASE_TAG") == "${{ needs.preflight.outputs.release_tag }}"
            and publication["env"].get("APPLE_SIGNING") == "${{ needs.preflight.outputs.apple_signing }}",
            "publication environment must use the accepted SHA/tag/policy")
    for needle in ("workflow_contract.py", "generate_icons.py", "unittest discover", "ci_config.py matrix"):
        command(ci["jobs"]["configuration"], needle)
    native_job = ci["jobs"]["native"]
    require(native_job.get("runs-on") == "${{ matrix.runner }}"
            and native_job.get("strategy") == {
                "fail-fast": False, "matrix": "${{ fromJSON(needs.configuration.outputs.matrix) }}"},
            "native jobs must consume the configured target matrix")
    command(native_job, "test_cli.py")
    command(native_job, "scripts/build_cli.py")
    command(ci["jobs"]["assembly"], "ci_config.py assemble")
    for job in (native_job, ci["jobs"]["assembly"]):
        require(job.get("if") == "needs.configuration.outputs.initialized == 'true'",
                "native/assembly jobs must require initialization")
    for name, jobs in documents.items():
        for job_name, job in jobs["jobs"].items():
            if name == "build" and job_name == "windows_verify":
                # Checked above as a native matrix over Windows x64 and ARM64.
                pass
            elif not (name == "ci" and job_name == "native") and "uses" not in job:
                expected_runner = ("macos-26" if job_name in {"assembly", "compile"} else
                                   "windows-2022" if job_name == "windows_stage"
                                   else "ubuntu-24.04")
                require(job.get("runs-on") == expected_runner, "unsupported runner for the canonical profile")
            for step in job.get("steps", []):
                if step.get("uses") == "actions/download-artifact@v4":
                    require("if" not in step or
                            (name == "build" and job_name == "windows_verify"
                             and step.get("with", {}).get("artifact-ids")
                             == "${{ needs.windows_sign.outputs.signed-artifact-id }}"),
                            "mandatory artifact download cannot be skipped")
                run = step.get("run", "")
                require(not re.search(r"\bgh\s+release\s+(?:create|edit|upload)\b|\bgit\s+tag\b", run),
                        "release mutations belong only in the validated publication helper")
    optional = "vars.FOURD_ENABLED == 'true' && github.ref_type != 'tag' && !inputs.release_call"
    host = command(ci["jobs"]["assembly"], "scripts/accept_hosted.py", optional)[1]
    require(host.get("if") == optional, "CI host acceptance must remain opt-in and nonduplicated")
    invocation(host, 'python scripts/accept_hosted.py --repository "$GITHUB_REPOSITORY" '
                     '--tool4d .tools/tool4d.app/Contents/MacOS/tool4d', "CI package acceptance")
    standalone = command(
        ci["jobs"]["assembly"], "ci_config.py cli-assets",
        "github.ref_type != 'tag' && !inputs.release_call")
    for name, job, artifacts in (
        ("ci", ci["jobs"]["assembly"], {"component-resources", "cli-assets-inspection",
                                         "compiled-component", "component-acceptance-diagnostics"}),
        ("build", compile_job, {"compiled-release", "release-acceptance-diagnostics"}),
    ):
        uploads = {step["with"]["name"]: (index, step) for index, step in enumerate(job["steps"])
                   if step.get("uses") == "actions/upload-artifact@v4"}
        require(set(uploads) == artifacts, "missing canonical acceptance artifacts")
        if name == "ci":
            require(standalone[0] < uploads["cli-assets-inspection"][0],
                    "standalone CLI archives must be generated before upload")
        for artifact, (_, step) in uploads.items():
            if artifact == "cli-assets-inspection":
                require(step.get("if") == "github.ref_type != 'tag' && !inputs.release_call",
                        "standalone CLI inspection must not run for release callers or tags")
                require(step["with"]["path"] == "build/cli-assets"
                        and step["with"].get("if-no-files-found") == "error",
                        "standalone CLI inspection artifact must retain the full labeled directory")
            elif artifact.endswith("diagnostics"):
                require(step.get("if", "").startswith("always()"), "diagnostics must survive failure")
            elif artifact != "component-resources":
                require("dist/*.zip" in step["with"]["path"]
                        and "dist/*.acceptance.json" in step["with"]["path"]
                        and step["with"].get("if-no-files-found") == "error",
                        "accepted ZIP and adjacent evidence are required")
                if artifact == "compiled-component":
                    require("dist/UNSIGNED-INSPECTION.json" in step["with"]["path"],
                            "unsigned CI component inspection must remain labeled")
                if artifact == "compiled-release":
                    require("UNSIGNED-INSPECTION.json" not in step["with"]["path"],
                            "signed release publication must exclude inspection labeling")
    policy = command(version, "sign_release.py")[1]
    require(policy.get("env") is None and policy.get("shell") is None,
            "signing policy comes only from release-policy.json")
    for job in (ci["jobs"]["configuration"], version, bump_job):
        install = command(job, "pip install -r tooling/requirements-workflow.txt")[0]
        require(install < command(job, "workflow_contract.py")[0],
                "install pinned parser before contract validation")
    for helper in ("workflow_contract.py", "bump_release.py", "release_source.py", "ci_config.py", "build_cli.py",
                   "accept_hosted.py", "sign_release.py", "windows_signing.py", "release_assets.py", "release_ref.py",
                   "set-release-secrets.sh"):
        regular(root, "scripts/" + helper)
    if (root / "release-policy.json").exists():
        regular(root, "release-policy.json")
    regular(root, "tooling/requirements-workflow.txt")
    return {"schema": 1, "profile": "cli-universal-v2", "status": "passed"}


def github_metadata(root, arguments):
    try:
        result = subprocess.run(
            ["gh", *arguments], cwd=root, stdin=subprocess.DEVNULL,
            capture_output=True, text=True, encoding="utf-8", timeout=30, check=False)
    except (OSError, subprocess.TimeoutExpired) as error:
        raise ValueError("GitHub metadata unavailable; check gh installation and repository access") from error
    require(result.returncode == 0,
            f"GitHub metadata query failed (exit {result.returncode}); "
            "check authentication and repository Actions/secret-list permissions")
    return json.loads(result.stdout)


def adoption_readiness(root, repository):
    """Check local semantics and live names only; never inspect secret values."""
    root = Path(root).resolve()
    require(isinstance(repository, str)
            and re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9-]*/[A-Za-z0-9][A-Za-z0-9_-]{0,79}", repository),
            "repository must be an exact GitHub owner/name")
    validate(root)
    from ci_config import load_config
    load_config(root, initialized=True, repository=repository)
    require(github_repository(root) == repository,
            "repository must match the checkout's GitHub origin including owner and case")
    identity = github_metadata(root, ["repo", "view", repository, "--json", "nameWithOwner"])
    require(isinstance(identity, dict) and identity.get("nameWithOwner") == repository,
            "repository must match the canonical GitHub identity including case")
    workflows = github_metadata(root, [
        "workflow", "list", "--repo", repository, "--all", "--limit", "4",
        "--json", "name,path,state"])
    expected = {(".github/workflows/" + file + ".yml", name, "active")
                for file, name in (("build", "Build"), ("bump-version", "Bump version"), ("ci", "CI"))}
    require(isinstance(workflows, list) and all(isinstance(item, dict)
            and all(isinstance(item.get(key), str) for key in ("name", "path", "state"))
            for item in workflows),
            "invalid workflow metadata")
    workflow_ready = len(workflows) == 3 and {
        (item.get("path"), item.get("name"), item.get("state")) for item in workflows
    } == expected
    secrets = github_metadata(root, [
        "secret", "list", "--repo", repository, "--app", "actions", "--json", "name,updatedAt"])
    require(isinstance(secrets, list) and all(isinstance(item, dict)
            and isinstance(item.get("name"), str) and isinstance(item.get("updatedAt"), str)
            for item in secrets), "invalid secret name/timestamp metadata")
    present = {item["name"] for item in secrets}
    missing = sorted(REQUIRED_SECRETS - present)
    deployed = github_metadata(root, [
        "api", "repos/" + repository + "/contents/.github/workflows",
        "--jq", "[.[] | {path, sha, type}]"])
    require(isinstance(deployed, list) and all(isinstance(item, dict)
            and all(isinstance(item.get(key), str) for key in ("path", "sha", "type"))
            for item in deployed), "invalid default-branch workflow metadata")
    expected_files = set()
    for relative, _, _ in expected:
        content = regular(root, relative).read_bytes()
        blob = hashlib.sha1(b"blob " + str(len(content)).encode("ascii") + b"\0" + content).hexdigest()
        expected_files.add((relative, blob, "file"))
    deployed_ready = len(deployed) == 3 and {
        (item["path"], item["sha"], item["type"]) for item in deployed
    } == expected_files
    ready = workflow_ready and deployed_ready and not missing
    return {
        "schema": 1, "repository": repository, "status": "passed" if ready else "failed",
        "workflow_setup_ready": ready, "release_ready": False,
        "checks": {
            "local_workflow_contract": {"status": "passed"},
            "registered_workflows": {
                "status": "passed" if workflow_ready else "failed",
                "expected": ["Build", "Bump version", "CI"],
                "observed": [{key: item.get(key) for key in ("name", "path", "state")}
                             for item in workflows]},
            "repository_secret_names": {
                "status": "failed" if missing else "passed", "missing": missing,
                "present": [{"name": item["name"], "updatedAt": item["updatedAt"]}
                            for item in secrets if item["name"] in REQUIRED_SECRETS]},
            "default_branch_workflow_files": {
                "status": "passed" if deployed_ready else "failed",
                "reason": "default-branch workflow blobs must match the validated local files"},
            "signing_and_runtime_acceptance": {"status": "not_run"},
        },
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--repository", help="opt-in live adoption readiness: exact owner/name; metadata only")
    args = parser.parse_args()
    try:
        report = (adoption_readiness(args.root, args.repository) if args.repository
                  else validate(args.root))
        print(json.dumps(report))
        if report["status"] != "passed":
            parser.exit(2)
    except (ValueError, OSError, KeyError, TypeError) as error:
        parser.exit(2, f"workflow validation failed: {error}\n")


if __name__ == "__main__":
    main()
