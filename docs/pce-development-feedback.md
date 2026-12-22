# Feedback from oss-pce-cd-bios development

Status: investigation report. No product code changes are included.

This document records what the development of
[oss-pce-cd-bios](https://github.com/mao2009/oss-pce-cd-bios) (PCE) shows that
BiosDevKit (BDK) should provide, what it should not provide, and which parts
belong to each consuming project. The goal is not generalization for its own
sake: it is faster, better-verified compatible-BIOS development across PCE,
3DO and future targets.

## 1. Investigated revisions

| Repository | Revision | Role |
| --- | --- | --- |
| mao2009/oss-pce-cd-bios | `b0645d67` (origin/main) | Mature HuC6280/CD BIOS project with extensive host tooling |
| mao2009/BiosDevKit | `b9fa8e6` (origin/main) | Early-stage Rust toolkit |
| mao2009/oss-3do-bios | `65e78bc` (origin/main) | Empty project: only `LICENSE` and `.gitignore` |

The 3DO architecture facts used in §9 come from the public RePlay3DO
documentation at its checked-out revision; they are emulator/alpha
documentation, not a 3DO specification, and are treated as uncertain.

## 2. Method and limits

- Both repositories and their histories, documentation, schemas, tools and
  tests were inspected read-only. No emulator or ROM was executed.
- The PCE project was not modified. The BDK test suite was run in a temporary
  clone: 59 Rust tests passed at `b9fa8e6` (`cargo test --locked --all-targets`).
- Exact commands for the size and count figures are in §14.
- Claims below are tied to files at the pinned revisions. Line numbers drift;
  the SHA is the anchor.
- No commercial BIOS, commercial disc content, private media or `./rom/`
  content was read or included.

## 3. Current state

### 3.1 BiosDevKit

BDK is an early toolkit: about 3k lines of Rust, six JSON schemas, eight CI
workflows and 13 documents. Its modules are library-only:

- API contract validation (`src/contracts.rs`);
- candidate-only contract import with a publication allowlist
  (`src/contract_import.rs`);
- evidence status aggregation (`src/evidence.rs`);
- allowlist-only evidence import (`src/evidence_import.rs`);
- artifact hashing and handle-relative path resolution
  (`src/artifacts.rs`, `src/artifact_paths.rs`);
- trace validation, ingestion and first-difference comparison
  (`src/traces.rs`, `src/trace_ingest.rs`, `src/trace_diff.rs`).

The CLI exposes only `about` and `validate-trace` (`src/main.rs`); only the
trace validator is wired to the CLI. `examples/` contains synthetic adapter
documents, but no module has a Rust integration test. The README correctly
says "Early bootstrap. No BIOS compatibility claims are made."

### 3.2 oss-pce-cd-bios

PCE is far more mature operationally: 163 Python tools (about 56k lines),
239 Markdown documents under `docs/`, 448 host test files with over 11k test functions, 163
integration test files, and 85 HuC6280 assembly sources (about 11.5k lines).
Its API contract ledger has 81 slots; at this revision the DEV ledger reports
30 implemented slots and 51 non-returning stubs, owner-approved
`DEV_CALLABLE` 0, reference ABI `VERIFIED` 0/81 and reference JSR permitted
0/81. `release_eligible` is false.

### 3.3 The actual relationship

**PCE does not depend on BDK.** There is no Rust code, no submodule, no Python
import and no CI job in PCE that consumes BDK. The only textual mention is a
boundary note in `docs/abi2-getver-observation.md` that separates future BDK
evidence authentication from a PCE module.

The dependency currently runs the other way: BDK's
`.github/workflows/source-audit-baseline.yml` checks out PCE at a pinned old
revision and runs its host tests. That step does **not** set
`OSS_PCE_REQUIRE_CC65=1`, so PCE's cc65-gated tests SKIP there; a green BDK
baseline can therefore hide skipped tests (see F2). BDK's
`docs/extraction-audit-worklist.md` audits PCE and oss-mcd-bios sources, and
records extraction as BLOCKED.

This is the central finding: **BDK is not yet part of the PCE development
loop.** Feedback must therefore target concrete, independently useful pieces,
not an imagined integration.

## 4. Summary of findings

- The most reusable PCE experience is not a large tool but a set of
  **verification semantics**: claim states that cannot be promoted across
  axes, a trust ladder, required-gate treatment of `SKIP`/`BLOCKED`, and an
  explicit `NOT_RUN`.
- BDK already has the right neutral boundaries (contracts, evidence, traces,
  artifact hashing). It lacks the state model that makes those boundaries
  fail closed.
- BDK has no executor and should not gain one yet. PCE's executor is
  Geargrafx-specific and its generic envelope is small; a second concrete
  adapter is needed before designing it.
- Several PCE mechanisms are deliberately project policy, not shared
  infrastructure: the 81-slot table, MPR/stack semantics, CD/PSG device
  models, reference-JSR execution policy and release gates.
- The highest-value near-term transfers are small: remove CPU hardcoding from
  BDK's ABI adapter path, add claim/trust semantics, add `NOT_RUN`, and add a
  standard manifest front-end.

## 5. Candidate classifications

`P0` is defined as an issue blocking current development. There is **no P0**:
PCE development is not blocked by BDK because PCE does not use BDK, and the
real blockers (reference ABI evidence, hardware access, provenance) cannot be
supplied by BDK. Promoting any item to P0 would be arbitrary.

Priority rubric used consistently below:

- **P1**: incorrect evidence semantics are reachable in BDK's current public
  API/schema, or BDK contradicts its own stated neutrality.
- **P2**: improves reuse or maintainability, or needs a new consumer workflow
  that does not exist yet.
- **P3**: no consumer; keep as a documented possibility only.
- **REJECTED / PROJECT_SPECIFIC**: fails the overdesign test now, or belongs to
  one project's policy.

| ID | Candidate | Class |
| --- | --- | --- |
| F1 | Fail-closed ABI claim-state model and non-promotion adjudicator | P1 |
| F2 | Evidence trust ladder and required-gate aggregation | P1 |
| F3 | `NOT_RUN` as a first-class Test Evidence status | P1 |
| F4 | Adapter-owned CPU register/flag vocabulary | P1 |
| F5 | Sealed observation record and measurement-point binding | P2 |
| F6 | `sha256sum` manifest front-end for artifact verification | P2 |
| F7 | Minimal project bootstrap (`init`, manifest, doctor, CI/agent templates) | P2 |
| R1 | Executor / emulator adapter in BDK now | REJECTED (deferred) |
| R2 | MCP integration in BDK core | REJECTED |
| R3 | Porting PCE's GitHub-specific provenance/artifact guards | REJECTED |
| R4 | Four-axis ABI ledger as a core schema | REJECTED (document the pattern only) |
| R5 | PCE compatibility stage ladder names | REJECTED |
| R6 | PCE CPU/memory/CD semantics, reference-JSR gate, release policy | PROJECT_SPECIFIC |
| R7 | 3DO BIOS API surface and ABI | PROJECT_SPECIFIC (pending specification) |
| R8 | Generic GitHub-attestation identity verifier | P3 (deferred; no second consumer) |
| R9 | Hypothesis worklist export | P3 (deferred; no consumer) |

## 6. Detailed candidates

### F1 (P1) Fail-closed ABI claim-state model and non-promotion adjudicator

**Problem observed.** BDK contract v1 can describe inputs, outputs and side
effects, but not the *state of knowledge* for each field. It cannot represent
"not measured", "hypothesis from a source", "observed by a run" or "blocked",
and it cannot make `VERIFIED` unrepresentable. Contract import correctly stamps
`verification = "UNVERIFIED"`, `execution_permitted: false` and
`release_eligible: false`, but that is a single per-API import stamp: there is
no per-field state model and nothing adjudicates a later promotion attempt.

**Evidence.**

- PCE `tools/contracts.py` defines 11 contract fields split by
  callee/hardware meaning, `CLAIM_STATUSES` without `VERIFIED`, and a pure
  `adjudicate_claim()` that rejects `VERIFIED`, requires an executed callee
  for callee fields, and always refuses `OBSERVED` while the producer is
  unauthenticated.
- PCE `docs/abi-verification-tiers.md` and
  `docs/abi-evidence-classification.md` document the no-implication rules
  between source evidence, provenance approval, callee verification and DEV
  implementation.
- BDK `src/contracts.rs` validates structure only; `src/contract_import.rs`
  stamps `verification = "UNVERIFIED"` at import, which is a good seed but
  not a state model.
- BDK's own `source-audit-baseline.yml` runs PCE host tests without
  `OSS_PCE_REQUIRE_CC65=1`, so the required-gate policy is not applied even in
  the one cross-project baseline BDK runs.

**Proposal.** Define a neutral per-field claim-state vocabulary in BDK, with
an adjudicator that:

- cannot construct `VERIFIED` (or any release-eligibility state);
- never promotes source/static evidence to execution evidence;
- requires a recorded execution and trust level for an execution claim;
- returns stable, documented reason codes on refusal;
- treats adapter-declared field names as opaque data.

**Shared scope.** Vocabulary, adjudication rules, refusal reasons, negative
test matrix.

**Not shared.** PCE's four axes as mandatory schema objects, HuC6280 flags,
MPR/zero-page fields, the 81-slot table.

**Acceptance criteria.**

- `VERIFIED` is unrepresentable in the type/schema, not merely rejected by
  convention.
- Static/source-only evidence cannot produce an execution state.
- Missing evidence or reason fails closed.
- One negative test per forbidden promotion edge, each mutating one property.

**Tests.** Forged evidence, self-declared approval, static-only `OBSERVED`,
DEV PASS treated as ABI PASS, cross-axis promotion.

**Safety/license.** No gate is weakened. Original MIT code; no third-party
data.

**Dependencies.** None. F2 and F5 build on its vocabulary.

### F2 (P1) Evidence trust ladder and required-gate aggregation

**Problem observed.** BDK's `Status` counts PASS/FAIL/BLOCKED/SKIP, but a
record does not say *what was checked*: shape only, artifact hash, or an
authenticated producer. In a required gate, `SKIP` or `BLOCKED` can be read as
"not failed" by a caller.

**Evidence.**

- PCE `Makefile` sets `OSS_PCE_REQUIRE_CC65=1` so a missing tool is a FAILURE,
  never a SKIP; `docs/testing.md` states the policy explicitly.
- PCE `tools/contracts.py` distinguishes `FORMAT_ONLY` evidence from
  `ARTIFACT_HASH_RESOLVED`, and refuses `OBSERVED` without producer
  authentication.
- BDK `src/evidence.rs` has statuses and an aggregator but no trust level and
  no required mode; `src/evidence_import.rs` records
  `identity_trust=DECLARED_NOT_ATTESTED` but this is not connected to
  aggregation.

**Proposal.** Add a documented trust-level enum to evidence records and a
`required` aggregation mode in which `SKIP` and `BLOCKED` are errors, not
successes. No status may outrank its recorded trust level. Keep the default
mode unchanged for compatibility.

The trust level should live in the in-memory `Record`/adjudicator first, not
silently in JSON: Test Evidence v1 and v2 are closed schemas
(`additionalProperties: false`), so serializing a new field requires a new
schema version. Test Evidence v2's `run_provenance` is an explicitly
**untrusted declaration** of runner, commit, environment and timestamps; it is
not a trust level and must not be treated as one.

**Shared scope.** Trust vocabulary, required-mode aggregation, reason codes.

**Not shared.** GitHub attestation policy, PCE's cc65 gate, project-specific
test IDs.

**Acceptance criteria.** Required mode rejects `SKIP`/`BLOCKED`; a
hash-resolved record cannot claim authenticated identity; counts remain
separate for non-PASS outcomes.

**Tests.** Aggregation unit tests for each status in both modes; a
hash-only record attempting an authenticated claim.

**Dependencies.** Coordinates with F1 and F3; can land independently.

### F3 (P1) `NOT_RUN` as a first-class Test Evidence status

**Problem observed.** BDK's evidence importer has an explicit `NotRun`
outcome, but Test Evidence v1 and v2 schemas cannot encode it. The importer
must return it out of band, which invites callers to conflate it with `SKIP`.

**Evidence.** `src/evidence_import.rs` (`Outcome`, `NotRun` handling),
`schemas/test-evidence-v1.schema.json` and
`schemas/test-evidence-v2.schema.json` (result enum is PASS/FAIL/BLOCKED/SKIP),
`docs/evidence-import.md` ("cannot encode NOT_RUN without conflating it with
SKIP").

**Proposal.** Add `NOT_RUN` in a new schema version (do not silently reinterpret
v1/v2; the version number is a maintainer decision), aggregate it separately,
and require that no reader maps it to PASS or SKIP. A reason is required.
In-process, `ImportedRecord::NotRun` is already a distinct typed variant; the
gap is specifically the serialization boundary.

**Acceptance criteria.** Schema fixture round-trips; aggregation counts it
separately; a negative test proves it is not counted as executed.

**Dependencies.** F1/F2 vocabulary; schema version coordination.

### F4 (P1) Adapter-owned CPU register/flag vocabulary

**Problem observed.** BDK's stated neutrality is contradicted by CPU tables in
its ABI adapter path: the schema enumerates `pce`/`mcd` and
`huc6280`/`m68000`, and `tools/abi_semantics.py` hardcodes register widths and
platform↔architecture pairs. Adding a third CPU requires editing BDK core
tooling.

**Evidence.** `schemas/abi-adapter-v1.schema.json` (platform/architecture
enums), `tools/abi_semantics.py` (`REGISTER_WIDTHS`, `pairs`),
`docs/contracts.md` (neutral intent), `docs/abi-adapters.md` (synthetic
examples only).

**Proposal.** Move CPU register/flag names and widths into adapter-supplied
data. Core validates shape, uniqueness, overlap and declared width
consistency; it knows no register names. Provide PCE and MCD synthetic
adapters as examples, not as core constants.

**Acceptance criteria.** No CPU name appears in core validation code; two
synthetic architectures use one path; an undeclared register is refused.

**Not shared.** HuC6280 flags/MPR meaning, M68K semantics, platform IDs beyond
opaque strings.

**Dependencies.** Relates to open issue #20 (platform ABI adapter examples);
this issue is the core-neutrality fix, not a duplicate of the examples.

### F5 (P2) Sealed observation record and measurement-point binding

**Problem observed.** BDK has no record type for "call the callee, observe
before/after state, and state what was not measured". PCE has one, and it
binds each declared observation kind to a reviewed measurement point, which
prevents a record from claiming a kind/field it did not cover.

**Evidence.** PCE `tools/getver_observation.py` (before/after record, echoed
input check, canonical digest, unchanged SP/MPR checks, cold/warm pairing),
`tools/jsr_observation.py` (registers/MPR/RAM/IRQ/return PC),
`tools/measurement_evidence.py` (registry digest pin and review marker),
`tools/contracts.py` (kind↔field coverage check; explicitly registry
consistency, not authenticity).

**Proposal.** Start with a minimal generic record: adapter-declared state
keys, explicit `NOT_MEASURED`, echoed-input check, integrity digest, and an
optional pair policy. Add a measurement-point registry only as a small
kind↔field consistency check; defer digest/review ceremony until a second
project needs it.

**Not shared.** Cold/warm equality as a universal rule, MPR/zero-page keys,
PCE pin ceremony.

**Acceptance criteria.** Tampered record refused; pair mismatch refused; a
point cannot claim an uncovered field.

Duplicate JSON keys are out of scope for this issue: `serde_json::Value`
collapses them and detecting them needs a custom deserializer or a new
dependency. Make that a separate decision if a consumer needs it.

**Dependencies.** F1/F2.

### F6 (P2) `sha256sum` manifest front-end for artifact verification

**Problem observed.** PCE evidence directories publish standard
`MANIFEST.sha256` files (`<hash>  <repo-relative path>`), but no PCE tool
parses them. BDK can verify hashes (`src/artifacts.rs`) and resolve safe paths
(`src/artifact_paths.rs`), but requires an in-memory logical-name model and a
caller-supplied mapping.

**Proposal.** Add a strict parser for the ubiquitous `sha256sum` format that
feeds BDK's existing artifact verification and safe path resolution. The
parser must take an explicit root/base directory; manifests are not uniform:
some list paths relative to the manifest directory (`docs/evidence/1024-laneC-t1irq/MANIFEST.sha256`),
others list repository-relative paths (`docs/evidence/1215-mb42-realcore/MANIFEST.sha256`).
Reject absolute paths, traversal, duplicates, malformed lines, symlinks and
non-regular files. Do not add a new hash implementation. Standard
`sha256sum` lines carry only the hash and filename, so hash verification and
safe path resolution are the standard-format checks; size validation applies
only when an expected size is supplied separately.

**Acceptance criteria.** Valid manifest verifies for both path forms under an
explicit root; wrong hash, duplicate entry, path escape and symlink are refused
with distinct reasons; size mismatch is refused only when an expected size is
supplied separately; missing size information is never reported as
size-verified.

**Not shared.** PCE's evidence directory layout or file naming policy.

**Dependencies.** None; small and independently testable.

### F7 (P2) Minimal project bootstrap

**Problem observed.** A new compatible-BIOS project starts from nothing:
oss-3do-bios has only `LICENSE` and `.gitignore`. BDK has no template,
manifest, doctor or CI starter. PCE spreads bootstrap facts across a Makefile,
`tools/dependencies.json`, `tools/system_deps.json`, `documentation.contract.json`
and `requirements-host.txt`, and two shell scripts parse the same system
dependency data.

**Proposal.** Provide a deliberately small `biosdevkit init` (or a static
template directory) with:

- `README.md`, `CONTRIBUTING.md`, a short `AGENTS.md`;
- one machine-readable project manifest (platform, host packages, tool pins,
  commands);
- `Makefile` with `setup/build/test/check`;
- `docs/README.md`, `tools/`, `tests/host/`;
- one CI workflow with read-only permissions and pinned actions;
- a read-only `doctor` command (no sudo, no package installation).

Refuse a non-empty target. No plugin hooks, interactive questionnaire, logging
framework, MCP integration or CI DSL.

**Acceptance criteria.** The generated skeleton builds a synthetic fixture and
passes host tests with no private media; `init` is idempotent and refuses
collisions; malformed manifest fields fail closed; doctor exits 0/1/2 for
ok/missing/unsupported.

**Dependencies.** None, but should follow F1-F4 so the template teaches the
right semantics.

## 7. Rejected or deferred

| ID | Item | Reason |
| --- | --- | --- |
| R1 | Executor / emulator adapter in BDK now | BDK has no executor, and PCE's is Geargrafx-specific. The generic part (adapter protocol, process-group timeout, stderr cap, result envelope) is small but has no second concrete adapter. Designing it now would lock in PCE assumptions. Revisit when a second adapter exists. If added later, reuse process-group supervision and require adapter identity pinning. |
| R2 | MCP integration in BDK core | PCE's MCP clients are Geargrafx-specific (~2k lines), and their live desktop path is blocked by host graphics/CMake issues. Per-request deadlines, schema discovery and image caps belong in a platform adapter. |
| R3 | Porting PCE's artifact/provenance guards | They encode GitHub Actions workflow security, repository allowlists, approver policy and Owner-approval paths. The generic seeds (content denylist, hash pinning, safe upload staging) are already better expressed as policy in each project. |
| R4 | Four-axis ABI ledger as a core schema | The axes are a valuable *documented pattern*, but four new schema objects for one project is premature. F1 captures the enforceable invariant; the pattern can be documented without schema. |
| R5 | PCE compatibility stage ladder | Stage names (`source-only` … `completion-tested`) are PCE CD-boot domain policy. Only the rule "computed support is the minimum; never PASS on missing evidence" is generic and is covered by F2. |
| R6 | PCE CPU/memory/CD semantics, reference-JSR gate, release policy | HuC6280 MPR/stack/flags, the 81-slot jump table, CD/PSG device models, `spec/reference_jsr_gate.json`, provenance approvers and release gates are project-owned. They must not enter BDK core. |
| R7 | 3DO BIOS API/ABI | Undefined. See §9. |
| R8 | Generic GitHub-attestation identity verifier | Useful idea, but BDK has no consumer and the mechanism is GitHub-specific. Keep in PCE until a second project needs it. |
| R9 | Hypothesis worklist export | No consumer. The fields are PCE-specific. Defer. |

## 8. Responsibility split

| Responsibility | BDK core | Platform adapter | Consuming project |
| --- | --- | --- | --- |
| Contract/evidence/trace schemas and validation | Yes | Provides vocabulary and mappings | Owns contract contents |
| Claim states, non-promotion, trust levels | Yes | Declares state keys and meanings | Owns verification policy and approvals |
| Artifact hashing and safe path handling | Yes | Supplies manifests/mappings | Owns artifact provenance and publication |
| Execution (emulator, CPU, probe) | No (deferred) | Yes | Owns hardware assumptions, media and safety |
| ABI observation records | Generic record shape | State descriptors, register semantics | Owns measurement points and review |
| Compatibility stage ladder and release gates | No | No | Yes |
| Commercial media handling | No | No | Yes |
| Provenance approval | No | No | Yes (human approvers) |

## 9. Applicability to oss-3do-bios

oss-3do-bios is empty at `65e78bc` (only `LICENSE` and `.gitignore`), so there
is no 3DO design to integrate with. Documented 3DO architecture from the
public RePlay3DO project describes an ARM60 (ARMv3, big-endian) with a BIOS ROM
overlay at reset, a CLIO CD-ROM packet interface, and an early emulator that
executes the boot ROM but does not yet load the in-disc OS. No 3DO BIOS API
inventory, SWI/entry ABI, register convention or verified game boot exists in
the inspected sources.

Mapping of BDK capabilities:

- **Directly reusable now:** artifact manifest and safe path resolution for
  user-supplied BIOS images and build outputs; Trace Event v1 schema and trace
  diff (once an exporter exists); Test Evidence statuses (PASS/FAIL/BLOCKED/SKIP).
- **Needs a 3DO adapter:** evidence import (test IDs, platform ID, runner
  version), trace ingest (RePlay3DO currently has bounded in-memory PC/MMIO
  rings, not JSONL), and ABI adapter (ARM60 registers/flags/stack).
- **Pending specification:** API Contract v1 contents, BIOS entry points,
  memory-map contract, CD command requirements, emulator support policy,
  real-game verification criteria.
- **Not applicable yet:** CD media descriptors.

Recommendation: do not design 3DO ABI support from guesses. First define the
3DO BIOS scope and a publication-approved API inventory in oss-3do-bios; use
artifact verification immediately because it needs no 3DO ABI decisions; then
extend the ABI adapter for ARM60 after the calling convention is fixed.

## 10. Recommended implementation order

1. **F4** (remove CPU hardcoding) - small, independent, restores stated
   neutrality.
2. **F1** (claim states + adjudicator) - foundation for all evidence work.
3. **F2** (trust ladder + required mode) and **F3** (`NOT_RUN`) - coordinate
   schema versions.
4. **F5** (observation record + measurement point) - after F1/F2.
5. **F6** (`sha256sum` manifest) - independent, immediately useful.
6. **F7** (bootstrap) - after the semantics above stabilize, so the template
   does not teach a superseded model.

## 11. Overdesign assessment

The following were checked against the six criteria (observed problem,
≥2-project reuse, existing-feature substitution, simplest implementation,
abstraction cost, development/verification cost):

- F1-F3: pass on observed problem, existing-feature substitution, simplicity
  and dependency cost. The **≥2-project reuse criterion is unproven**: only
  PCE supplies evidence; oss-3do-bios is empty at `65e78bc`. They are kept at
  P1 because they close reachable evidence-semantics gaps in BDK's existing
  neutral schemas, but the reuse claim is projected, not demonstrated.
- F4: passes with two synthetic platforms (PCE and MCD adapter examples); a
  real third adapter is still absent.
- F5: passes only in its minimal form; the registry pin/review ceremony is
  deferred and reuse is unproven.
- F6: passes on observed manifest variety and reuses existing hashing/path
  resolution; only PCE publishes the manifests today.
- F7: passes as static templates on bootstrap evidence from an empty project;
  a generator framework or manifest inheritance would fail.
- R1-R5: fail the "observed problem" or "≥2 projects" test at this time.
- The 3DO ABI extension is deferred because a single empty project is not
  evidence for a shared interface.

## 12. Unresolved items and owner decisions

1. Whether BDK or PCE owns the generic attestation identity checks (R8).
2. Which schema version carries `NOT_RUN` (F3; v3 is the conservative default).
   The same decision applies to serializing evidence trust levels (F2).
3. Whether a measurement-point registry belongs in BDK now or only its
   kind↔field rule (F5).
4. 3DO BIOS scope, API surface, ABI and emulator support policy (R7).
5. PCE provenance approval bootstrap and the disposition of the
   CC BY-NC-SA candidate-name source - an Owner decision in PCE, not BDK.
6. Whether BDK should consume PCE's published evidence manifests (F6) or
   remain independent of a specific project layout.

Filed feedback: F1 -> #38, F2 -> #39, F3 -> #40, F5 -> #41, F7 -> #42;
F4 is a comment on #20 and F6 is a comment on #15. No P0 issue was filed.

Issue mapping: F1-F3 and F5 are new semantics, not extraction requests, so
closed #6 (PCE/MCD candidate audit) and #19 (extraction audit) do not cover
them. F4 is appended to open #20 (adapter examples), and F6 is appended to open
#15 (safe artifact resolution) instead of creating duplicates. F7 (project
bootstrap) is new: no existing BDK issue covers project scaffolding. Open #36
already investigates runner lifecycle and ownership-safe cleanup, so R1 stays a
deferral rather than a new issue.

## 13. Provenance and licensing

All three repositories are MIT-licensed (PCE and BDK: Copyright 2026
mao2009; 3DO: Copyright 2026 loach). MIT-to-MIT porting is compatible when
copyright notices and permission notices are retained and modifications are
marked.

Do not port: commercial BIOS bytes or disassembly, commercial disc contents,
private media, GPL/LGPL code (including Geargrafx, Hu-Go! BIOS code), Hudson-
derived code with unknown base rights, or CC BY-NC-SA content. In particular,
PCE's candidate API names and slot data derived from a CC BY-NC-SA secondary
source are provenance-PENDING and must not be imported into BDK.

The RePlay3DO documentation cited in §9 has **no finalized license**
(`LICENSE-NOTES.md` states the license is an Owner decision). Only documented
facts were used, not prose or code; do not copy either until a license is
settled. More generally, confirm the license of every emulator, SDK or
reference source before reusing anything beyond facts.

Any code implementing these candidates should be written independently in
BDK. If a specific PCE implementation is adapted, record its origin commit and
files and keep both copyright notices.

## 14. Appendix: reproducible counts

Run from the pinned checkouts. Line numbers and counts are revision-specific.

```sh
# oss-pce-cd-bios @ b0645d67
ls tools/*.py | wc -l; cat tools/*.py | wc -l
ls docs/*.md | wc -l
ls tests/host/test_*.py | wc -l
grep -rhoE '^\s+def test_[a-zA-Z0-9_]+' tests/host | wc -l
ls tests/integration/*.py | wc -l
find src -name '*.s' | wc -l; find src -name '*.s' -exec cat {} + | wc -l
python3 -c 'import json;d=json.load(open("spec/dev_implementations.json"));s=d["slots"];print(len(s),sum(1 for x in s if x.get("implementation")))'

# BiosDevKit @ b9fa8e6
cat src/*.rs | wc -l
ls schemas | wc -l; ls .github/workflows | wc -l; ls docs | wc -l
git rev-list --count HEAD
cargo test --locked --all-targets
```

At the pinned revisions these yield: PCE 163 tools / 56,026 lines; 239 docs;
448 host test files; 11,326 test functions; 163 integration files; 85 assembly
files / 11,584 lines; 81 slots with 30 implementations. BDK: 2,983 Rust lines;
6 schemas; 8 workflows; 13 docs; 19 commits; 59 passing Rust tests.
