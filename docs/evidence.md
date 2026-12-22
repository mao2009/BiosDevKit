# Test evidence v1

The four result statuses are intentionally distinct:

- `PASS`: expected observation matched.
- `FAIL`: executed and contradicted expectations.
- `BLOCKED`: execution could not safely proceed due to missing preconditions.
- `SKIP`: intentionally excluded by selection/configuration.

Consumers must not treat `BLOCKED` and `SKIP` as successful execution. Semantic validation requires a non-empty `reason` for BLOCKED, SKIP and FAIL; schema v1 enforces this. `source_revision` must eventually be a verifiable commit/release identifier; synthetic examples are clearly labeled. No runner or report generator is implemented in this PR.

Schema v1 now enforces a non-whitespace `reason` on FAIL, BLOCKED and SKIP. Aggregators MUST count only `PASS` as successful execution; BLOCKED/SKIP MUST be reported separately, and neither can increment an executed-pass count. A future runner must record an immutable source revision, runner version, environment, timestamps and artifact/trace references for reproducibility. Aggregation is implemented in `src/evidence.rs`: default mode counts each status separately, and required mode rejects any non-PASS outcome.

## Trust levels (in-memory only)

Trust is an adjudication concept and is not serialized into Test Evidence v1 or v2
(`additionalProperties: false`); those schemas remain unchanged. Trust metadata lives
only in memory via `RecordTrust`.

Levels, from weakest to strongest:

- `FormatOnly`: only format/schema shape was checked.
- `ArtifactHashResolved`: an artifact hash was resolved, but no producer was authenticated.
- `AuthenticatedProducer`: an authenticated producer made the claim.

Consistency rules:

- an `Authenticated` identity requires `AuthenticatedProducer` trust level.
- a self-declared identity is never authenticated.

## Required aggregation mode

`aggregate_required(records, required, trust)` enforces:

- every record must be `PASS`; any non-PASS is an error.
- every caller-supplied required result must be present; a missing required result is an error.
- an empty required set is an error (not an implicit all-pass).
- `trust` is positional-parallel to `records` (same length); a mismatched length is an error.
- required-ID membership is read from the positional `RecordTrust::test_id`, so callers must keep that label truthful.
- required and trust IDs must be non-empty and unique; duplicates are an error, not a silent collapse.
- `RecordTrust::new` rejects an authenticated identity above the recorded trust level.
- PASS is not yet gated on a minimum trust level; only authenticated-identity consistency is enforced.

Default mode (`aggregate`) is unchanged.
