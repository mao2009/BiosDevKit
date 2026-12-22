# Runner lifecycle and ownership-safe cleanup (Issue #36)

Investigation only: no runner or process-supervision implementation exists in
BiosDevKit, no ABI verification, compatibility claim, or release authorization
is implied by this document.

## Scope and evidence limits

- Pinned public source: `oss-pce-cd-bios` at
  `01330162d07da807e95596802f4e4ccb71f9654f`.
- Finding is a static review observation in
  `tests/host/test_refobs_process_isolation.py::test_a_timed_out_group_is_stopped_and_confirmed_gone`
  (lines ~1030-1066). It was **not reproduced** here; no tests were run for it.
- This document does not modify `oss-pce-cd-bios`; the defect and its fix remain
  the owning repository's responsibility.
- No proprietary ROM/media, customer data, private fixtures, or signing
  infrastructure is involved.

## Existing runner facilities and #19 overlap

BiosDevKit today has no process-supervision facility:

- `src/main.rs` only parses the CLI (`About`, `ValidateTrace`) and calls
  `std::process::exit`; no `Command::new`, `Child`, or `kill`.
- `src/artifact_paths.rs` uses `std::process::id()` only to name a temp dir
  and uses threads in tests; it does not supervise processes.
- `src/evidence_import.rs` consumes runner-reported evidence and exposes
  `identity_trust=DECLARED_NOT_ATTESTED`; provenance v2 records runner
  version/source commit as untrusted declarations.
- No `Command`/`Child`/`kill` usage exists in `src` or tests.

What exists instead: CLI parsing, artifact path resolution (#15), evidence/trace
importers, provenance schemas, ABI adapter examples (#20), CI workflows.

Overlap with #19: `docs/extraction-audit.md` lists candidate row
"Test orchestration | Structured execution result | Emulator launch and fixtures |
Run against clean clone per target"; `docs/extraction-audit-worklist.md` records
PCE/MCD host test entry points and states extraction is BLOCKED. No runner
source has been moved. Conclusion: no reusable runner lifecycle code is
demonstrated; this is a planning inventory, not an extraction approval.

## Observed test-cleanup defect

In the pinned PCE test, after `assertRaises(ProcessLookupError)` proves the
survivor PID is gone, the `finally` block still unconditionally calls
`os.kill(survivor, signal.SIGKILL)`. Because the PID is now numeric and
unowned, PID reuse could deliver `SIGKILL` to an unrelated process. This is
test-cleanup code, not product teardown: the product separately handles
ESRCH/lost ownership/descriptor sweep/group cleanup. The blast radius is
test harness only, but the pattern is unsafe and should not be copied.

## Ownership-safe cleanup contract

Rules for any future runner/adapter implementation:

- Acquire an identity-proven handle while identity is still established; never
  rely on a bare numeric PID as an ownership token.
- Success path sends no signal.
- `ESRCH`/`ECHILD`/lost identity are terminal: never retry against a numeric
  PID; record and stop.
- Stop the process group while the leader PID is still reserved, then reap the
  leader; a post-reap group-absence check is observational only (the ID may be
  reused).
- Bounded escalation: `TERM`, then `KILL` after a grace period, under one
  overall deadline.
- Record a typed abort reason (timeout vs. cleanup failure vs. reap failure).
- Never signal a PID or PGID whose ownership token no longer matches.

## Timeout boundary

- Use a monotonic deadline; a non-cooperating child cannot extend it.
- Teardown is bounded by the deadline.
- Distinguish deadline abort from cleanup/reap failure in recorded results.
- PASS only when acceptance criteria were actually met.
- FAIL when the test executed and violated its contract, including exceeding a
  contractual time limit.
- BLOCKED when environment/preconditions prevent a valid verdict.
- NOT_RUN when the target test did not execute at all.
- Classify from the test contract and execution state, never from the word
  "timeout" alone.
- Distinguish a harness/parent deadline abort from the test's own measured
  deadline.
- Detailed evidence semantics belong to #39/#40; keep this short.

## Descriptor inheritance boundary

- Explicit stdio/pipes only; parent descriptors close-on-exec.
- A child must not inherit unrelated descriptors.
- A survivor holding the result pipe must not deadlock the parent.
- Do not assume `os.closerange`/`SC_OPEN_MAX` on Windows; enumerate and
  close explicitly or use platform inheritance flags.

## Cross-platform boundaries

- POSIX: process groups/sessions/`killpg`/`waitpid`; do not assume `/proc`
  (not on macOS) or POSIX groups on Windows.
- Windows: process handles, Job Objects, kill-on-close, explicit inheritance.
- OS-specific mechanisms belong in adapters, not shared core.

## Synthetic test guidance

Not warranted now: there is no runner API in BiosDevKit to exercise, and a
test-only fake would test the fake, not real OS behavior. The real regression
belongs to the owning repository's harness. When a runner/adapter exists,
warranted tests are:

- A deterministic fake carrying an ownership token proving no signal is sent
  after reap or PID reuse.
- Real-child tests only on an owned child, with group-gone assertions.

Illustrative Python `unittest` shape (not executed here). The unsafe part is
retaining a bare numeric PID and killing it after the group was proven gone:

```text
# NON-RUNNABLE PSEUDOCODE (illustration only; not executable).
# Unsafe pattern (do not copy): runs even after the survivor PID is proven gone.
finally:
    if survivor is not None:
        kill(survivor)   # bare numeric PID; may already be reused
```

Process identity and process-group identity are distinct: a PID identifies one
process, while a PGID identifies a group whose membership changes as processes
exit. A pidfd or Windows process handle pins a single process, not a group, so
storing a numeric PGID alongside such a handle does not prove group ownership.

No signal may be sent to a PID or PGID without proven ownership of that
identity. `ESRCH`/`ECHILD`/lost identity are terminal: never retry against a
numeric PID or PGID; record and stop.

On POSIX, while the leader is unreaped its PID/PGID remains reserved (the
zombie is still a group member), so stopping the group before reaping the
leader addresses the original group. After reap, a group-absence check is
observational and can race with ID reuse, so never signal afterwards. Windows
has no POSIX process-group identity: a Job Object handle with members assigned
can own a job, while a process handle owns only a process. No OS-specific
mechanism is a generic safety guarantee.

```text
# NON-RUNNABLE PSEUDOCODE (illustration only; not executable).
# Preconditions: the leader is still unreaped (POSIX PID/PGID reservation)
# or a group-level OS handle owns the group (e.g. a Windows Job Object); a
# bare numeric PID/PGID is never an ownership token.
# Safer shape: one owner takes the handle, signals the group only while it
# still exists, and treats ESRCH as terminal.
def _cleanup_on_failure(self):
    handle, self.handle = self.handle, None   # own it exactly once
    if handle is None:
        return
    try:
        signal_group(handle, KILL)            # only while group exists
    except ProcessLookupError:
        pass                                  # terminal; never retry by PID/PGID
```

The snippet illustrates only terminal ESRCH/no-retry handling; it is not a
complete cleanup sequence. A complete sequence still needs leader-PID
reservation while stopping the group, reap, group-absence confirmation,
bounded TERM to KILL escalation, and an overall deadline (see the contract
above).

`killpg` reduces but does not eliminate the reuse race: the group is still
addressable only while it exists, but a fully empty group ID can eventually be
reused. A pidfd or process handle pins only one process, not the group, so it
does not close this race by itself. On POSIX the reliable window is the
unreaped-leader reservation described above; on Windows a Job Object handle
can own the job. After the leader is reaped, do not signal by PID or PGID.

Rust note: `Child` is not automatically safe here. `Child::wait(&mut self)`
borrows rather than consumes the handle, so a later `Child::kill` remains
callable; locally on Linux it returned `Ok` even though the child had already
been reaped. Drop the handle after reap and never signal afterwards.

## Evidence, ABI and release separation

- Local observation (this document) is not imported evidence, verified ABI,
  or release authorization.
- Imported runner evidence is `DECLARED_NOT_ATTESTED` until independently
  verified.
- Coordinates with #15 (artifact paths, fail-closed), #19 (extraction audit),
  #20 (ABI adapter examples, synthetic), #31 (evidence import), #32 (trace
  ingest, no cross-CPU causality), Test Evidence v1/v2.

## Decision and follow-up

- No new abstraction in BiosDevKit now; no source extraction.
- Future work only when an adapter implements process supervision.
- The PCE-side test fix remains in the owning repo and is not performed here.
