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
- Media binding: a load from media with no save is a wrong-media
  violation when saves exist for other media — disc swaps cannot
  silently inherit another disc's save.
- An unfinished BIOS feature is reported non-compliant; the contract
  is never relaxed to manufacture a pass. An empty event sequence is
  vacuously compliant but `has_evidence()` is false.

## Round 2: data evidence and policy matrix (CR-BDK-03..05)

`SaveData`/`LoadData` carry id, generation, size, digest and result;
digest/generation/size mismatches are distinct violations
(`DATA_DIGEST_MISMATCH` etc.). Verdicts: `DATA_VERIFIED` (exact
read-back match), `EVENT_CONTRACT_COMPLIANT` (order only),
`NON_COMPLIANT`. `save_bound_to_media` x `load_requires_prior_save`
matrix is defined in code and table-tested. `to_public_json()` is the
publication-safe report: media/context identifiers appear only as
`sha256:<16hex>` digests.
