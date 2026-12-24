# Boot milestones (`biosdevkit::milestones`)

A milestone is `REACHED` only when its required events are present in
execution evidence (an event sequence, typically extracted from
Trace Event v1 via `parse_trace_events`). A log line claiming success
is not evidence and can never satisfy a milestone.

Precedence: forbidden event observed > ordering violation (evidence
present but a predecessor not reached, or predecessor evidence
observed *after* this milestone's evidence) > `NOT_REACHED`.
Definitions with empty `requires` are rejected: a milestone with no
evidence requirement can never manufacture a pass.
`is_complete` is true only when the terminal milestone is reached.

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
