---
name: 4d-cli-component
description: WHEN TO USE - select the CLI-backed component versus host-installed native 4D plug-in architecture; create or adapt a real 4D component wrapping a Go, Rust or C++ CLI from this template; initialize an exact destination repository; build or audit its Build, Bump version and CI workflows and required repository-secret setup; change a feature class or namespace; replace Greeting with a feature API; diagnose SystemWorker quoting and errors; compile locally with free pinned tool4d; run source and compiled host tests; guide user-owned signing credential setup; or package and assess release readiness.
---

# 4D CLI component adoption and acceptance

Read the repository root `AGENTS.md` first: it is the canonical detailed
THINK/ASK → RUN playbook, including stop rules and workflow adoption gates.
Then read `README.md`, `template.json`, class documentation and relevant
scripts/tests. Resolve all paths below from the repository root, not this folder.

## Architecture gate: CLI-backed component or host-installed plug-in

This template supports a component facade over a **bundled native CLI executable**
running as a separate process through `4D.SystemWorker`. Install the component
through the Dependency manager or the host's `Components/` folder; the CLI ships
in `Resources/bin/`. If native 4D SDK integration is required, choose a **separate
native 4D plug-in architecture**, with the plug-in installed in the host and its
installation/compatibility requirements explicit.

Never generate or propose a component-over-plug-in hybrid as a self-contained
component solution. A component cannot privately load or deploy a 4D plug-in;
component packaging cannot hide, eliminate or satisfy host plug-in installation.
Wrapping commands from an already installed plug-in leaves an explicit host
dependency; this is not a blanket claim about whether host code can call those
commands. Component compiler `Libraries/` and standalone CLI libraries are not
a private 4D plug-in backend. Follow AGENTS.md's architecture gate before adoption
or packaging; do not turn an SDK requirement into a component resource.

## Adoption and acceptance sequence

1. **THINK / ASK:** select the architecture above, then establish exact
   case-sensitive GitHub identity, one
   user-selected language, independent unique namespace, CLI basename, feature
   API/protocol/error/limits, licenses and acceptance scope. Never initialize the
   original template repository or guess material missing decisions.
2. **Inspect:** `python3 scripts/doctor.py --root .` reports configuration,
   platform/tools; optional `--tool4d PATH` checks the supplied tool. Do not
   interpret this read-only report as feature/runtime acceptance.
3. **Initialize the destination only:** use the initializer flags documented
   in AGENTS.md. It records the feature description and selects/renames a starter;
   it does not implement the feature.
4. **Build and verify workflow setup:** follow the dedicated
   [workflow-building phase](#workflow-building-phase) below; initialization
   validates inherited files but cannot provision secrets or register workflows
   on GitHub. Do not defer this phase to a release attempt.
5. **Replace the whole feature contract:** API class, CLI, docs, language/Python
   tests, `tests/cli-contract.json` native smoke vectors, host fixture and `tests/host/contract.json`
   feature/report expectations, metadata/notices and compiler completion metadata.
   Preserve the registry's separate generic execution checks. Optional
   `python3 scripts/rename_feature.py --root . --class NAME` is a bounded Greeting
   identity rewrite, not automatic feature implementation.
6. **Preserve real 4D execution:** keep `_CLI`/`_Process` generic, quote into
   SystemWorker command-line Text, guard scalar values before object-instance
   checks, use strict `Position(Char(0); argument; *)`, close stdin and preserve
   separate stdout/stderr/exitCode/system errors. Test native argument round trips.
7. **Validate:** follow AGENTS.md's Python/icon/native CLI/source-host/real
   compiler/pack/unpack/compiled-host sequence. Optional
   `python3 scripts/accept_local.py --root . --repository OWNER/NAME --tool4d PATH`
   orchestrates the existing stages and records `build/acceptance.json`.
   `--cross` is optional **Go-only artifact production**, not native foreign
   execution; available Rosetta CLI tests are separate translated evidence.
   Rust/C++ cross mode is unsupported. Packed output is `dist/<repository>.zip`
   only when required artifact/package checks succeed.
   Without `--cross`, all three current artifacts/manifests are still needed.
   For Rust/C++, restore binaries plus `build-manifest.json` from same-commit
   native CI into `build/<target>/`; never mix stale or changed inputs/outputs.
   Every 4D project opened headlessly (component, host fixture,
   `tooling/compiler/`, any added project) must ship
   `Project/Sources/dependencies.json` **before its first open**, e.g.
   `{"version":2100,"dependencies":{}}`; otherwise 4D can show a modal
   "import components" dialog that hangs `--startup-method` runs (see AGENTS.md).
8. **Report:** identify exact revision/platform/tools, commands, artifact/evidence
   paths, `passed` / `failed` / `not_run` per check and blockers. Partial local success
   is **NOT release ready**. Do not publish or add credentials without approval.
   Unsigned free tool4d local compilation needs no license/signing secrets.
   Manual initialized CI with `FOURD_ENABLED=true` retains an accepted compiled
   ZIP and adjacent evidence without publishing. Release signing is implemented:
   `release-policy.json.apple_notarized_versions` defaults to unsigned; a listed
   version (or the list `["*"]` for every version) opts in. Only that branch receives
   the signing secrets, takes the signing identity from the imported
   certificate (exactly one Developer ID Application identity of
   `NOTARYTOOL_TEAM_ID`; optional `CODESIGN_APPLE_ID` only pins it), signs an isolated copy, notarizes/staples its DMG, repacks
   the ZIP from the final mounted DMG and reruns exact final ZIP compiled-host
   acceptance. Missing credentials or signing errors never downgrade to unsigned.
   Windows CLI signing is a separate opt-in:
   `release-policy.json.windows_authenticode_versions` defaults to empty and
   delegates the bundled Windows `.exe` to the central workflow pinned at
   `miyako/4d-windows-signing/.github/workflows/sign-windows.yml@64b109de5473650452815bffe045dc2006abfaf4`.
   It uses no per-repository Azure secrets; central authorization must enroll
   the repository first. This template is not enrolled (central policy
   currently authorizes Shadow only); it does not sign `.4DX` plug-ins or
   `.4DZ` archives.
   Keep CI nonpublishing plus two manual release-facing actions: **Bump version**
   in `bump-version.yml` and **Build** in `build.yml`. Bump version accepts
   patch/minor/major (default patch). `release_source.py bump` validates immutable
   dispatch SHA, clean checkout, current version surfaces and selected branch
   remote HEAD exactly equal to dispatch SHA (fails if moved). It increments the
   greater of current authoritative source version and stable `X.Y.Z`/legacy
   `vX.Y.Z` history, or source alone without stable history; each Bump increments
   source, never reusing an old retry candidate. It synchronizes version metadata/contracts/
   docs and commits only synchronized source metadata to the explicitly selected
   dispatch branch, staging bounded surfaces and non-force pushing only that
   branch. It performs no builds, tags, releases or workflow dispatch.
   Separately authorized Build remains main-only and accepts no
   inputs, never version/tag/bump/mode/signing input. It checks out
   immutable dispatch `github.sha`, derives stable prefix-free `X.Y.Z` from
   synchronized source metadata. Before expensive reusable CI, nonmutating
   `release_source.py` preflight requires main dispatch/HEAD exactly equal to
   `github.sha`, clean/exact source, all version surfaces validated with
   `bump_release.plan` at the same version, source version greater than stable
   published tag history, no collisions and main ancestry. Main may advance
   later, but source stays at dispatch SHA, never newer main HEAD. Pass that same full SHA
   through CI, acceptance and final publication, preserving every package,
   compiler, runtime, provenance and signing gate. Downloaded asset/hash/
   final-host acceptance precedes tag/release creation; recheck collisions and
   ancestry before publication. Never clobber, precreate tags or enable tag-push
   publication. Build does not bump or commit source metadata.

## Hosted CI failure signatures (triage before touching workflows)

These GitHub Actions failure modes were observed live in a derived
repository; none of them surface a normal error message:

- **Digit-leading job identifiers invalidate the entire workflow file.**
  A job id like `4d-acceptance` (must start with a letter or underscore)
  makes every run fail at creation: the run is labeled by the file path
  instead of the workflow `name:`, concludes `failure`, and shows **zero
  jobs and zero check runs**. `workflow_contract.py` rejects such
  identifiers proactively. If a run ever appears path-labeled with no
  jobs, suspect the workflow text itself, not the code under test.
- **Hosted runner labels retire.** Pin concrete labels (`macos-26`,
  `ubuntu-24.04`) and keep them aligned with the audited gold-standard
  repositories; never `macos-latest` in a pinned pipeline. A retired
  label cancels the affected job within a second of start with the
  annotation `The configuration '<label>-<arch>-us-default' is not
  supported` — preflight succeeds first, which makes it look like an
  acceptance failure. Bump the label; do not add workarounds.
- **Hosted arm64 pools can starve.** A job that stays queued for about an
  hour and is then cancelled with `The job was not acquired by Runner of
  type hosted even after multiple attempts` (plus a macOS arm64 capacity
  notice) has no steps and no logs; it is runner capacity, not the code.
  In December 2026 the `macos-15` arm64 pool starved repeatedly while
  `macos-26` (image `macos-26-arm64`) acquired jobs, so the arm64 label
  moved to `macos-26`. Change the label in `ci_config.matrix`, the
  `assembly`/`compile` jobs and `workflow_contract.py` together.
- **Cross-job evidence must be root-relative.** Acceptance evidence,
  manifests and locks written by an earlier job must store root-relative
  POSIX paths (`dist/<component>.zip`), never absolute ones: the
  verifying job may run on a different runner OS and recomputes paths
  (`/Users/runner` vs `/home/runner`). The release scripts enforce the
  relative form; keep it in any extension.
- **Expect cache directories to be absent on hosted runners.** Dirs like
  `cli/assets/` are gitignored; any staged download must create the
  destination's parent (`mkdir(parents=True, exist_ok=True)`) before
  writing `.downloading` temp files.
- **Artifacts flatten their common path prefix.** A step uploading a
  single `4d/dist/webp.zip` entry yields a top-level `webp.zip` in the
  archive; a later `actions/download-artifact` must set `path:` so the
  verified layout (`4d/dist/`) is reconstructed, or the verifying script
  will not find the files.

## Workflow-building phase

Use [miyako/shadow](https://github.com/miyako/shadow/actions) as the
CLI-backed **component** reference and
[miyako/docling-4d](https://github.com/miyako/docling-4d/actions) as the
**CLI build/dependency** reference. Inspect the current workflow files and
supporting scripts, not just the Actions names. The
[reference comparison](../../../AGENTS.md#workflow-adoption-and-reference-boundaries)
records differences; do not copy weaker gates, alternate secret names or
project-specific dependencies.

1. Confirm the exact target repository and whether it owns the component,
   the CLI, or both. Keep component compilation, `.4dbase` packaging and final
   4D host acceptance in the component repository. A separately owned standalone
   CLI needs its own native build/tests/notices/signing/asset contract, not
   invented component compilation. This template's initializer/profile creates
   a component, not a standalone-CLI workflow generator.
2. Retain exactly **Build** (`build.yml`), **Bump version**
   (`bump-version.yml`) and **CI** (`ci.yml`), including their helpers and
   configuration. Adapt actual dependency builds, notices and version surfaces
   together with tests/provenance; do not replace the validated release path
   with ad-hoc YAML or bypass the validator to accommodate changes. Build is
   separately authorized, main-only, input-free and revision-bound; Bump version
   is a source-only patch/minor/major action on the selected branch; CI never
   publishes. No automatic chaining follows from these names.
3. Run the offline contract below before and after initialization/adaptation.
   Commit workflow files on the destination's default branch through its normal
   review process before claiming manual Actions availability. Do not open a PR
   or push/merge merely to satisfy this phase without authorization.
4. Require these six **repository Actions secret names** in each target repo
   owning an Apple release workflow:
   `APPLE_DEVELOPER_ID_CERTIFICATE`,
   `APPLE_DEVELOPER_ID_CERTIFICATE_PASSWORD`, `KEYCHAIN_PASSWORD`,
   `NOTARYTOOL_APPLE_ID`, `NOTARYTOOL_PASSWORD`, `NOTARYTOOL_TEAM_ID`.
   Secrets are not inherited from this template, another repository or a
   developer's Keychain. `CODESIGN_APPLE_ID` is only an optional identity pin;
   GitHub supplies `GITHUB_TOKEN`. Hand the user the setup guide below and
   inspect names/timestamps only; never perform credential operations.
5. For an initialized component destination, run
   `python3 scripts/workflow_contract.py --root . --repository OWNER/NAME`.
   It validates local semantics and reads only canonical repository identity,
   registered workflow names/paths/states, default-branch workflow blob hashes
   and repository secret names/timestamps.
   It fails if workflows are missing/renamed/disabled/extra or any of the six
   names is absent, or default-branch workflow files differ from the validated
   local files. Permission/network failures are blockers, not empty
   successful checks. Recheck after user setup. For a separate CLI repo use
   its own structural validator and the same name-only setup check; do not
   run the component initializer/profile there.
6. Report workflow files/registration, credential-name setup, effective signing
   policy and runtime acceptance separately. All six names are required for
   complete workflow setup **even when current signing policy is unsigned**.
   Name presence proves neither credential validity nor notarization; the live
   check always leaves `release_ready:false`. Local unsigned acceptance and
   nonpublishing CI remain available without secrets. Setup never authorizes
   publication or switches policy; missing required signing credentials must
   stop a signed build, never silently downgrade it.

### Canonical generated workflow contract

Before initialization or workflow tests, install the pinned development-only
`tooling/requirements-workflow.txt` in a Python environment and run
`python3 scripts/workflow_contract.py --root .`. Initialization, CI, Bump version and Build
enforce the inherited workflows. Use `workflow-contract.json` only for supported
configuration; see [the extension contract](../../../AGENTS.md#enforced-generated-contract-and-bounded-configuration).
Follow [the release entry points and handoff rules](../../../AGENTS.md#release-entry-points-handoff-and-bounded-waiting)
for evidence and event-driven waiting. Do not invent per-project release flows.

## Required repository credential setup

For workflow setup, follow the canonical
[user-owned setup and reuse guide](../../../AGENTS.md#user-owned-credential-setup-and-reuse).
Inspect the actual destination workflow first; an explicitly Windows-only
standalone CLI is outside this Apple-release setup contract. The bundled
[scripts/set-release-secrets.sh](../../../scripts/set-release-secrets.sh)
is **user-run only** and sets the six required secrets. Signed Build infers
the signing identity from the imported certificate; `CODESIGN_APPLE_ID` is an
optional pin (identity or SHA-1 fingerprint, not email). Agents must not execute the helper or real Keychain/secret operations,
read values, choose certificates or ask for secrets in chat; only
`gh secret list --repo OWNER/REPOSITORY` names/timestamps may be inspected.
Setup never authorizes publication or changes the unsigned-default policy.
Missing names or unavailable name-only verification leave workflow setup
incomplete, even if unsigned CI succeeds.

## Component release versions and tags

New component release tags must equal the prefix-free SemVer version:
`0.1.0`, never `v0.1.0`. Build publishes stable `X.Y.Z`; package validation,
signing proofs and publication reject a `v` prefix. Do not rename/delete/move
published history or automatically alias old tags/releases; legacy stable tags
are read only to avoid downgrades. New builds need fresh acceptance evidence
and unchanged exact-version signing policy gates. Upstream Actions/toolchain
tags and historical external URLs are not component-tag rewrite targets.
This component rule is not a native 4D plug-in tag convention.

The official [Follow 4D version guide](https://blog.4d.com/follow-4d-version-a-smarter-way-to-manage-your-dependencies/)
requires **host-version-aligned** LTS `x.y.p` (e.g. `20.2.3`) or R-release
`xRy.p` (e.g. `20R3.2`) tags. Ordinary component SemVer `0.1.0` does not enable
Follow4D matching or prove host compatibility. This template does not implement
non-SemVer R-tag publication; do not invent support or select that dependency
rule without a deliberate host-aligned distribution contract. The resolver
uses the tag, not a custom release display title. See AGENTS.md for migration.

## Discovery is supported, invocation is not guaranteed

Official Copilot documentation supports project skills at
`.github/skills/<lowercase-hyphen-name>/SKILL.md`, with YAML `name` and
`description`; Copilot chooses relevant skills using the prompt/description.
This file does not install a toolchain, run scripts automatically, or guarantee
that every client/version/session sees it. No shell tools are pre-approved here.

On a supported Copilot CLI, start a new session or use `/skills reload`, then
`/skills info 4d-cli-component` to inspect discovery. These are **CLI slash
commands**, not shell commands; do not run them through Bash. Other surfaces
use their documented controls. If unavailable, read this file and AGENTS.md
directly and report skill invocation as unverified.

Conventions verified November 1, 2026:
[Agent skills](https://docs.github.com/en/copilot/concepts/customizations/agent-skills),
[adding skills](https://docs.github.com/en/copilot/how-tos/copilot-on-github/customize-copilot/customize-cloud-agent/add-skills),
[CLI skill setup/discovery](https://docs.github.com/en/copilot/how-tos/copilot-cli/customize-copilot/add-skills).
