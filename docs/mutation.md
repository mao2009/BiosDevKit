# Mutation testing (`biosdevkit::mutation`)

Platform-neutral core generalized from the oss-3do-bios warm-resume
harness (`tools/mutate_warm_resume.py`, Rounds 18-23).

## States
`DEFINED APPLIED EXECUTED DETECTED SURVIVED SKIPPED INVALID ERROR TIMEOUT`
are reported per mutation in JSON (`biosdevkit-mutation-report-v1`).

Rules that keep the signal honest:
- `DETECTED` requires: applied (exactly one occurrence) + detector ran
  to a clean exit with a declared detector code (default `1`).
- Signal deaths, spawn failures and unexpected exit codes are `ERROR`.
- Timeouts are `TIMEOUT`. Stale/ambiguous patterns are `INVALID`.
- `SKIPPED` and partial runs are explicit and fail the clean gate.
- A baseline run on the unmodified tree must pass before any mutant
  verdict is produced (`run_mutations_with_baseline`).

## Restore guarantee
The target file's original bytes are rewritten after every mutation
(success, error and timeout paths alike) and verified byte-for-byte;
a failed restore downgrades the outcome to `ERROR`, aborts the run
(remaining definitions are reported `DEFINED` as not executed), and
partial-write failures also go through restore+verify. The
no-baseline entry point reports `baseline_verified: false` and can
never produce a clean gate.

## Parallelism
Execution is sequential by design: mutants of the same file cannot
overlap. Callers with disjoint target files may shard definitions
across processes; the JSON reports merge by `id`.

## CLI
`biosdevkit run-mutation --target FILE --find S --replace S --timeout-ms N -- CMD...`
prints the JSON report; exit 0 only on a clean-gate DETECTED.
