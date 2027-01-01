Read `AGENTS.md` (canonical THINK/ASK → RUN playbook), `README.md`,
`template.json`, class documentation and relevant scripts/tests before editing.
For component adoption, also read `.github/skills/4d-cli-component/SKILL.md` if
the client did not load it; its presence does not prove invocation.
Choose either this CLI-backed component architecture or a separate native 4D
plug-in installed in the host. Never generate or propose a component-over-plug-in
hybrid as a self-contained component solution. A component cannot privately
load/deploy a plug-in; component packaging cannot hide, eliminate or satisfy
host plug-in installation. If native 4D SDK integration is required, choose the
separate plug-in architecture and document the host dependency explicitly.
This is a deployment boundary, not a blanket claim about host code calling
commands from an installed plug-in.
Never initialize the original `miyako/4d-component-template` repository.
In an uninitialized destination, use `scripts/initialize.py` with the exact
case-sensitive GitHub basename, user-selected Go/Rust/C++ language, independent
unique namespace, CLI basename and feature description. Initialization and
`rename_feature.py` do not implement the feature: replace its API/CLI/docs/tests.
Keep repository/component/project/catalog/package/release names equal; retain
only the selected language and keep generic execution separate from feature code.
Use real 4D APIs, scalar argument guards and strict NUL Position comparison;
never invent SystemWorker argv overloads, setup actions or success fallbacks.
Require same-revision binaries, actual source host tests, real compilation and
host tests against the unpacked source-stripped compiled ZIP. Report `not_run`
separately from `passed`; partial local acceptance is NOT release ready.
Follow AGENTS.md for fixed free tool4d, licensing, packaging and optional signing.
Complete AGENTS.md's workflow-building phase after initialization: preserve
Build and CI, verify destination workflow registration and all six repository Actions
secret names with the name-only readiness command. Missing names/access leave setup
incomplete; agents never run credential setup. Auxiliary workflows retain their own contracts.

Version signing policy defaults to unsigned; signed opt-in uses the implemented
isolated signing/notarized-DMG path and must retest the exact final ZIP.
Manual CI retains compiled ZIP/evidence without publication. One main-only **Build**
`workflow_dispatch` accepts `mode` patch/minor/major (default patch), reads the root plist,
bumps and synchronizes version metadata, commits the prepared source, and preflights that
prepared commit before reusable CI. `DISPATCH_SHA` / `github.sha` remains the original run
identity for artifact metadata; `RELEASE_SHA` is the prepared commit used for native evidence,
signing proofs and the new prefix-free tag. Signing policy remains in `release-policy.json`;
all package, compiler, runtime, provenance, signing and final-asset gates remain mandatory.
Existing tags/releases are preserved and no automatic tag-push publication is used.


Never initialize or publish the original template.
Component release tags must equal the prefix-free SemVer version (`0.1.0`,
never `v0.1.0`); this is not a plug-in tag rule.
Legacy prefixed tags are read-only migration baselines.
Follow4D host-aligned LTS/R tags are a distinct convention, not implied by
ordinary component SemVer; see AGENTS.md and its official reference.
Unsigned local acceptance needs no license activation or signing secrets.
