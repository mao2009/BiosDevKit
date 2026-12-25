# BiosDevKit

Open-source BIOS development and compatibility testing toolkit.

BiosDevKit aims to provide architecture-neutral tooling for BIOS contract validation, firmware artifact provenance, test evidence, and differential trace comparison.

## Targets

- PC Engine CD-ROM² / Super CD-ROM² (planned adapter)
- Sega Mega-CD (planned adapter)
- Sega Saturn (planned adapter)

This project does **not** bundle proprietary BIOS images, commercial game ROMs, or copyrighted firmware data. A test passing does not imply system-wide compatibility.

## Roadmap

1. Establish Rust CLI and continuous integration.
2. Define machine-readable, versioned BIOS API contracts.
3. Add firmware artifact hashes and test evidence reports.
4. Add reference-vs-implementation trace comparisons.
5. Build per-platform adapters without placing platform specifics in the core.

## Project bootstrap

```
biosdevkit init <target>   # materialize the minimal project template
biosdevkit doctor [path]   # read-only check: 0 ok, 1 missing, 2 unsupported
```

`init` refuses a non-empty target unless it already contains this template
unchanged (idempotent re-run), never overwrites files, and embeds no media.
`doctor` never installs packages and never runs `sudo`.

## Public API compatibility (Round 3 -> Round 4)

The Round 3 evidence-hardening changes are **source-level breaking changes** for
external Rust consumers; any "no API break" or "additive-only" claim is
incorrect:

- `biosdevkit::mutation::RunOutcome` gained `ResidualInspectionFailed(String)`
  (fail-closed residual-inspection failure, R3-06).
- `biosdevkit::persistence::PersistVerdict` gained `InsufficientEvidence`
  (no evidence events, R3-09).
- Round 4 also adds the public `MilestoneResult::session_run_id` field to
  preserve effective session provenance through legacy empty-run events. This
  breaks external `MilestoneResult` struct literals/destructuring patterns
  that enumerate every field.
- Round 6 (CR-R6-02) adds the public `PersistenceReport.context_ops_observed`
  field (numeric context-operation evidence count). This is a source-level
  breaking change for external crates that construct `PersistenceReport` with
  struct literals or exhaustively destructure it; add the new field (or use
  `..` in patterns where applicable). In-repo construction is confined to
  `evaluate()` and was updated in the same change.

Neither enum is `#[non_exhaustive]`, so downstream `match` expressions that
enumerate all variants without a wildcard arm fail to compile. Add explicit
arms for the new variants (or a fail-closed `_` arm) when upgrading; do not
fold them into a success/clean path. Consumers constructing/destructuring
`MilestoneResult` must likewise account for `session_run_id` (or use `..` in
patterns). All in-repo consumers already handle both enum variants
(`src/mutation.rs::classify`, `src/persistence.rs::PersistVerdict::as_str`);
other call sites use `as_str()`, equality, or JSON verdict strings, so **no
in-repo consumer edits are required**. See `docs/mutation.md`,
`docs/persistence.md`, and `docs/milestones.md` for the semantics.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Prefer one focused issue and one draft PR per change; test and review before merging.

## Status

Early bootstrap. No BIOS compatibility claims are made.
