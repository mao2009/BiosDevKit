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
