# Persistence contracts (`biosdevkit::persistence`)

Evaluates observed save/load / disc-swap / reset events against a
declared `PersistContract` and reports violations structurally
(`LOAD_WITHOUT_SAVE`, `LOAD_WRONG_MEDIA`,
`CONTEXT_LOST_ON_WARM_RESET`, `CONTEXT_LOST_ON_POWER_CYCLE`,
`CONTEXT_DOUBLE_CONSUME`, `CONTEXT_UNKNOWN_CONSUME`). One-shot
contexts cannot be consumed twice or consumed without being set;
`StateDiscarded` does not erase an already-incurred loss.
`media: None` always means internal NVRAM, regardless of disc state.

- Power cycle / cold boot: saves survive only if
  `nvram_survives_power_cycle`; volatile context survives only if
  declared.
- Warm reset: one-shot context (e.g. the 3DO DIPIR warm-resume
  context) survives only if `context_survives_warm_reset`.
- Media binding: untyped `Load` is satisfied by any saved media when
  `save_bound_to_media` is false; when bound, a load with no save on that
  media is `LOAD_WRONG_MEDIA` if saves exist on other media (disc swaps
  cannot silently inherit another disc's save). `LoadData` reports
  `LOAD_WRONG_MEDIA` only when the **same id** was saved on other media
  (`save_bound_to_media` true); an id absent from all media is
  `LOAD_WITHOUT_SAVE` when `load_requires_prior_save`, otherwise an allowed
  observed load that is not `DATA_VERIFIED`. See the R5 policy matrix
  (`data_load_matching_policy_matrix` in `src/persistence.rs`) for all four
  `save_bound_to_media` x `load_requires_prior_save` combinations; the
  Round 4 digest trust boundary is unchanged.
- An unfinished BIOS feature is reported non-compliant; the contract
  is never relaxed to manufacture a pass. An empty event sequence is
  vacuously compliant but `has_evidence()` is false.

## Round 2: data evidence and policy matrix (CR-BDK-03..05)

`SaveData`/`LoadData` carry id, generation, size, digest and result;
digest/generation/size mismatches are distinct violations
(`DATA_DIGEST_MISMATCH` etc.). Verdicts: `DATA_VERIFIED` (matching
full 64-hex SHA-256 digests supplied by the event producer on save and
load; see Round 4), `EVENT_CONTRACT_COMPLIANT` (order only),
`NON_COMPLIANT`. `save_bound_to_media` x `load_requires_prior_save`
matrix is defined in code and table-tested. `to_public_json()` is the
publication-safe report (CR-BDK-05, CR2-PERS-01): it **excludes** identifiers
entirely rather than hashing them — `final_media` is omitted and violations
carry only `index` and `kind` (no `detail`). Media/context identifiers and
violation details remain in `to_json()` only; truncated identifier hashes are
deliberately avoided because low-entropy labels are dictionary-reversible.

## Round 3 (R3-08/R3-09)

`DATA_VERIFIED` requires an exact generation/size match **and** a
full 64-hex SHA-256 digest on both save and load (case-insensitive
compare). A matching truncated digest (>= 8 hex, still ingested as
a shape-valid event) counts as an observed load only — it never
produces `DATA_VERIFIED`. With no evidence events at all the
verdict is `INSUFFICIENT_EVIDENCE` (distinct from both
`EVENT_CONTRACT_COMPLIANT` with evidence and `DATA_VERIFIED`);
`is_compliant()` remains the separate no-violations notion.

## Round 4: data-verification trust boundary and API compatibility (CR-BDK-R4-04/05)

**What `DATA_VERIFIED` means.** `SaveData`/`LoadData` carry a `digest` string
supplied by the event producer. `evaluate()` compares those producer-supplied
digests (along with generation and size) between the recorded save and load;
BiosDevKit does **not** read the saved/loaded data bytes or independently hash
actual data. `DATA_VERIFIED` therefore means: a load matched its save on
generation, size, and a full 64-hex SHA-256 digest supplied by **trusted event
producers** (e.g. the harness/emulator that actually measured the read-back
bytes). It is not independent recomputation of data hashes, nor producer
authentication or attestation; unfounded producer-supplied digests can reach
`DATA_VERIFIED`. Independent streaming SHA-256 verification over artifact files
is a separate facility (`artifacts::verify`, see `docs/artifacts.md`).

**Shortened-digest downgrade contract (unchanged).** Shape-valid truncated
digests (`>= 8` hex) remain ingestible events and may match a save, counting as
an observed load (`loads_ok`), but they never increment `loads_data_ok` and
never produce `DATA_VERIFIED` unless **both** save and load digests are full
64-hex SHA-256 strings (case-insensitive comparison). With no other violations
that yields `EVENT_CONTRACT_COMPLIANT`; malformed digests (`< 8` hex or non-hex)
are `OPERATION_FAILED` violations and hence `NON_COMPLIANT`; no evidence events
at all gives `INSUFFICIENT_EVIDENCE` (distinct from `EVENT_CONTRACT_COMPLIANT`;
`is_compliant()` remains the separate no-violations notion).

**API compatibility.** `PersistVerdict::InsufficientEvidence` (R3-09) and
`mutation::RunOutcome::ResidualInspectionFailed(String)` (R3-06) are newly added
public enum variants on enums that are not `#[non_exhaustive]`. This is a
source-level breaking change for external crates with exhaustive `match`es, so
any claim of "no API break" is incorrect; see `README.md` ("Public API
compatibility") for the required downstream action and the in-repo consumer
status (no in-repo edits needed).

## Round 6: context-operation evidence (CR-R6-02)

- Context operations (`ContextSet`, `ContextConsumed`) increment
  `PersistenceReport.context_ops_observed` and count as persistence
  evidence. A compliant context-only sequence (for example
  `ContextSet` -> `WarmReset` -> `ContextConsumed` under
  `context_survives_warm_reset=true`) is `EVENT_CONTRACT_COMPLIANT`,
  never `DATA_VERIFIED` (data verification still requires matching
  full 64-hex SHA-256 save/load digests). Empty, reset-only, and
  disc-swap-only sequences remain `INSUFFICIENT_EVIDENCE`.
  Violations still take precedence as `NON_COMPLIANT` (including
  double/unknown consume).
- `context_ops_observed` is a numeric count only; public JSON may
  expose it and it carries no identifiers. `to_public_json()`
  remains anonymized (no media/context IDs, no violation details).
- **Source-compatibility impact (public struct field):** adding the
  public `PersistenceReport.context_ops_observed` field is a
  source-level breaking change for external crates that construct
  `PersistenceReport` with struct literals or exhaustively
  destructure it. In-repo consumers construct it only inside
  `evaluate()` and were updated in the same change; external code
  must add the new field (or use `..` where applicable).
