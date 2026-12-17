"""Content identity for same-source CLI builds, independent of checkout directory."""
import hashlib
import json
from pathlib import Path
import subprocess


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def source_digest(root):
    root = Path(root).resolve()
    files = [root / "template.json", root / "package.json"]
    if (root / "workflow-contract.json").exists():
        files.append(root / "workflow-contract.json")
    # Sort by the ordinal POSIX path string: sorting Path objects directly is
    # case-insensitive on Windows and case-sensitive elsewhere, which made the
    # same checkout hash differently per platform (vendored mixed-case names).
    files += sorted((path for path in (root / "cli").rglob("*")
                     if path.is_file() and path.relative_to(root / "cli").parts[0] not in {"target", "build"}),
                    key=lambda path: path.relative_to(root).as_posix())
    digest = hashlib.sha256()
    for path in files:
        if any(parent.is_symlink() for parent in [path, *path.parents]):
            raise ValueError("CLI source inputs must not traverse symlinks")
        digest.update(path.relative_to(root).as_posix().encode("utf-8") + b"\0" + path.read_bytes() + b"\0")
    return digest.hexdigest()


def commit(root):
    result = subprocess.run(["git", "rev-parse", "--show-toplevel", "HEAD"], cwd=root,
                            capture_output=True, text=True)
    if result.returncode:
        return None  # Disposable Use-this-template validation fixtures may have no .git.
    lines = result.stdout.splitlines()
    if len(lines) != 2:
        return None
    # A component may be hosted inside a larger worktree (monorepo): the
    # enclosing repository's HEAD is its release revision, matching the exact
    # dispatch SHA the workflows bind evidence to. Only reject roots outside
    # any repository (or outside the resolved toplevel).
    toplevel = Path(lines[0]).resolve()
    if not Path(root).resolve().is_relative_to(toplevel):
        return None
    return lines[1]


def record(root, target, executable, tested, toolchain):
    status = {"schema": 1, "target": target, "source_sha256": source_digest(root),
              "commit": commit(root), "binary_sha256": sha256(executable),
              "execution": "passed" if tested else "not_run", "toolchain": toolchain}
    executable.with_name("build-manifest.json").write_text(json.dumps(status, indent=2) + "\n")
    return status


def verify(root, target, executable):
    manifest = executable.with_name("build-manifest.json")
    if not manifest.is_file() or manifest.is_symlink():
        raise ValueError("missing build-manifest.json; rebuild all targets from the current source")
    status = json.loads(manifest.read_text())
    expected = {"target": target, "source_sha256": source_digest(root),
                "commit": commit(root), "binary_sha256": sha256(executable)}
    mismatched = sorted(name for name, value in expected.items() if status.get(name) != value)
    if mismatched:
        raise ValueError("stale or mixed-source CLI build manifest ({}): {}".format(
            ", ".join(mismatched), target))
    return status
