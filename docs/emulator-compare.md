# Cross-emulator comparison (`biosdevkit::emulator_compare`)

Extends `trace_diff` (sanitized first difference over Trace Event v1
lanes) with field-level divergence candidates.

- Adapters (Opera, 5DO, ...) emit Trace Event v1 via `trace_ingest`;
  no emulator-specific output format is parsed here.
- `ComparePolicy.ignore_nondeterministic` drops events whose
  `details.nondeterministic == true` (counted in the report);
  `ignored_kinds` drops whole event kinds (also counted).
- The first divergence names differing fields: `event`, `address`,
  `registers.<k>`, first differing `details.<k>`, or `<missing>` for a
  truncated lane. Values and lane identifiers are not echoed
  (same publication-safety posture as `trace_diff`).

Pairing rule: lanes are `(stream_id, cpu)`; `run_id` is not part of
the lane key because different emulators naturally mint different
run ids. Adapters capturing several runs must use distinct
stream ids per run.

Limits: the first divergence is a *candidate* for the first causal
split, not proof of root cause. Screenshot comparison is not used and
never counts as compatibility evidence. Information an emulator
cannot emit is never fabricated; adapters that cannot produce
register/memory lanes simply produce fewer lanes.

CLI: `biosdevkit compare-traces EXPECTED.jsonl ACTUAL.jsonl`
(JSON report; exit 1 on divergence, 2 on invalid input).

## Round 2 verdicts (CR-BDK-01/02)

Verdicts are now `IDENTICAL`, `IDENTICAL_UNDER_POLICY`, `DIVERGED`,
`INSUFFICIENT_EVIDENCE` (plus `INVALID_INPUT` errors). Zero compared
events, everything filtered, or a lane present on only one side is
`INSUFFICIENT_EVIDENCE`, never success. The default policy does *not*
filter on input-side `nondeterministic` flags; filtering requires an
explicit trusted `ComparePolicy` opt-in and is counted/reported.
A lane mixing multiple `run_id`s is rejected (no silent session
mixing); lanes pair by `(stream_id, cpu)`.

## Round 3: public-report key allowlist (R3-03)

Differing-field names in public reports echo only allowlisted
standard names: registers `sp/lr/pc/fp/ip/cpsr/spsr/sr`, single
lowercase letters, `r<0-99>`, `d<0-7>`, `a<0-7>`; details
`nondeterministic` only. All other keys become `<redacted>` — a
charset check alone cannot keep identifier-shaped keys (game,
file or title slugs) out of published reports.
