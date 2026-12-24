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

## Round 2 hardening (CR-BDK-06..09)

- **Strict evidence (default)**: the detector must write evidence JSON
  to `$BDK_EVIDENCE_PATH` binding `schema_version=1`, `run_id`,
  `mutation_id`, `detector_id`, `target_sha256` (digest of the mutated
  bytes, supplied via `$BDK_TARGET_SHA256`), `verdict`
  (`detected|survived|syntax_error|uncaught_exception`) and
  `completed=true`. Stale, foreign, mismatched or missing evidence is
  `INSUFFICIENT_EVIDENCE`, never a detection. Exit-code-only mode
  remains as `exit_code_compat` for harness migration and can never
  pass `is_clean_gate`.
- **States** additionally include `SYNTAX_ERROR`, `UNCAUGHT_EXCEPTION`,
  `LAUNCH_FAILURE`, `ABNORMAL_EXIT`, `INSUFFICIENT_EVIDENCE`.
- **Process groups (unix)**: detectors run in their own process group;
  timeouts kill the group, residual descendants after exit are detected
  via /proc|ps scans, killed, and reported `ABNORMAL_EXIT`. If the
  residual scan itself cannot run (spawn/exit failure), the outcome is
  fail-closed `ABNORMAL_EXIT` ("residual inspection failed"), never a
  silent "no residual" (R3-06). On Linux, any non-`ENOENT` error while
  iterating `/proc` or reading `/proc/<pid>/stat` (e.g. `EACCES`,
  `EISDIR`) is likewise fail-closed `ABNORMAL_EXIT`; `ENOENT` from a
  process exiting between `read_dir` and `stat` is tolerated as a normal
  race. `TIMEOUT` and `ResidualProcesses` classifications are unchanged
  (R4). Windows: direct-child kill only (no Job
  Object without new dependencies) — **no process-tree or residual
  guarantee on Windows**; strict quality there rests on the direct
  child only (R3-07).
- **No-op mutations are `Invalid`** (R3-05): `find == replace`, or a
  mutation that does not change the target bytes, is rejected before
  the detector runs.
- **Isolation**: `run_mutations_strict` copies the work tree per
  mutation (symlinks abort as isolation violations), runs the detector
  there, and discards the copy; the original tree is never mutated by
  the harness. This is worktree separation, *not* an OS sandbox:
  a detector writing absolute paths outside the copy is outside this
  guarantee. Direct in-place mode is opt-in (`run_mutations_strict_direct`,
  journal file `.bdk-mutation-journal`; a leftover journal blocks runs).
- **Exit/evidence consistency (R3-04)**: strict `survived` evidence
  with a nonzero detector exit is contradictory and classified
  `Error`, never trusted as `Survived`. `detected`/`syntax_error`/
  `uncaught_exception` evidence requires exit 0 or an expected
  detector code (existing wrapper contract).
- **Gate**: requires strict mode, verified baseline, >=1 definition,
  unique ids, definitions==outcomes 1-1, every outcome DETECTED with
  verified evidence, no restore/isolation failures.
- Wrappers must scrub `BDK_*` environment variables before invoking
  code under test; evidence secrets inherit to descendants otherwise
  (CR2-MUT-03). Run ids include a random component; on non-unix the
  nonce fallback is a pid/nanos/counter hash and is **predictable** —
  it is not a strong evidence guarantee (R3-12).
- Direct-strict reports cannot pass `is_clean_gate` (isolated mode is
  required); hand-built reports are not trusted — use
  `validate_against(defs)` for runner-produced reports.
