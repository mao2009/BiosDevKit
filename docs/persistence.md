# Persistence contracts (`biosdevkit::persistence`)

Evaluates observed save/load / disc-swap / reset events against a
declared `PersistContract` and reports violations structurally
(`LOAD_WITHOUT_SAVE`, `LOAD_WRONG_MEDIA`,
`CONTEXT_LOST_ON_WARM_RESET`, `CONTEXT_LOST_ON_POWER_CYCLE`).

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
