# Boot milestones (`biosdevkit::milestones`)

A milestone is `REACHED` only when its required events are present in
execution evidence (a typed event sequence, typically extracted from
Trace Event v1 via `parse_typed_events` when session integrity is required).
The legacy `parse_trace_events` helper drops provenance and is not suitable
for strict completion. A log line claiming success is not evidence and can
never satisfy a milestone.

Precedence: forbidden event observed > ordering violation (evidence
present but a predecessor not reached, or predecessor evidence
observed *after* this milestone's evidence) > `NOT_REACHED`.
Definitions with empty `requires` are rejected: a milestone with no
evidence requirement can never manufacture a pass.
`is_complete` (legacy API) is true only when the terminal milestone is
reached; it has no session-integrity check (see Round 5).

Adapters supply concrete ids. Example 3DO adapter data (not core):
`reset_entry -> dram_init -> os_handoff`, warm-resume milestones
guarded by the one-shot context contract in `persistence`.

## Round 2: typed evidence (CR-BDK-10..12)

`Predicate` (kind/address/register/detail/run/stream/cpu/sequence)
and `TypedEvent` with session provenance replace name-only matching.
Each milestone consumes a distinct witness event after its
predecessors' witnesses unless `allow_event_reuse(true)` is explicit;
later occurrences are searched, so repeated events are handled.
`MilestoneReport` separates `terminal_reached`,
`required_all_reached`, `contract_compliant`, `evidence_sufficient`
and `overall_complete`. Empty contracts are rejected.

## Round 3 notes (R3-10/R3-11)

- **Session integrity**: along an `after` chain, a witness whose
  `run_id` is non-empty must share the predecessor witness's
  `run_id`; evidence from different runs is never implicitly
  combined (empty `run_id` = legacy kind-only events, unconstrained).
  Sequence values are not compared across lanes (stream/cpu).
- **Assignment**: witnesses are assigned greedily in topological
  definition order (declaration order does not matter). This is not
  a global optimum solver; a lawful assignment it misses is a
  false negative, never a false completion.

## Round 4 notes (CR-BDK-R4-01/R4-02)

- **One effective session**: all `after` predecessors must agree on at
  most one non-empty `run_id`. A single effective session constraint is
  propagated along the chain and recorded as `session_run_id` on each
  `MilestoneResult`. An empty `run_id` (legacy kind-only event) is
  compatible but never resets the inherited session, so
  `A(run-1) -> B(empty) -> C(run-2)` cannot complete. Conflicting
  predecessor sessions prevent a witness even when `allow_event_reuse(true)`
  is set; matching successor evidence records a `<session-conflict>`
  violation, while absent successor evidence remains not reached.
- **Completion scope**: `overall_complete` additionally requires all
  required milestones to belong to that one session, so independent
  milestones cannot aggregate evidence across sessions. All-empty legacy
  IDs remain mutually compatible for witness assignment only; this does
  **not** satisfy Round 5 strict `overall_complete` unless every
  required milestone has the same non-empty effective `run_id` (see
  Round 5). Event-order, witness-consumption and reuse rules are unchanged.
- **API note**: `MilestoneResult::session_run_id` is a new public field; external
  struct literals and exhaustive destructuring patterns must account for it
  (or use `..` in patterns).

## Round 5 notes (R5-01/R5-04)

- **Strict completion gate**: `MilestoneReport::overall_complete` (with
  `evaluate_typed` / `parse_typed_events`) now requires **every** required
  milestone to resolve to a **non-empty** effective `run_id`, with all of
  them identical, in addition to the existing reach/compliance/evidence
  checks. Empty legacy `run_id`s remain mutually compatible for witness
  assignment, and an `after` successor may inherit a predecessor's
  non-empty session, but partial provenance (some required milestones
  non-empty and others empty) cannot satisfy the strict completion gate;
  Trace Event v1 requires a non-empty `run_id` on every event.
- **Legacy session-integrity limitation**: `parse_trace_events` extracts
  event names only and `evaluate` wraps them in empty-`run_id` typed
  events, so `evaluate` + `is_complete` (and `summary_json`) cannot detect
  cross-run evidence aggregation. These functions remain intact for
  compatibility; they are **not** strict success gates. Use
  `parse_typed_events` + `evaluate_typed` + `overall_complete` for any
  completion decision requiring session integrity.
- **JSON diagnostic**: `MilestoneReport::to_json` (`biosdevkit-milestones-v2`)
  adds an additive boolean `single_session`, true only when every required
  milestone resolves to the same non-empty effective `run_id`; it is false
  for differing sessions, all-empty legacy provenance, or partial
  (mixed empty/non-empty) provenance. This explains an
  `overall_complete: false` report whose other flags are all true without
  emitting raw `run_id`s or other identifiers; existing v2 keys are
  unchanged.
