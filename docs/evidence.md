# Test evidence v1

The v1 result statuses are intentionally distinct:

- `PASS`: expected observation matched.
- `FAIL`: executed and contradicted expectations.
- `BLOCKED`: execution could not safely proceed due to missing preconditions.
- `SKIP`: intentionally excluded by selection/configuration.

Test Evidence v3 adds `NOT_RUN`: neither executed nor intentionally skipped.
It requires a non-whitespace reason and is aggregated separately from PASS,
FAIL, BLOCKED and SKIP; it is never counted as executed.

Consumers must not treat `BLOCKED`, `SKIP` or `NOT_RUN` as successful
execution. Future semantic validation should require a non-empty `reason` for BLOCKED, SKIP and FAIL. `source_revision` must eventually be a verifiable commit/release identifier; synthetic examples are clearly labeled. No runner or report generator is implemented in this PR.

Schema v1 now enforces a non-whitespace `reason` on FAIL, BLOCKED and SKIP. Aggregators MUST count only `PASS` as successful execution; BLOCKED/SKIP/NOT_RUN MUST be reported separately, and none can increment an executed-pass count. A future runner must record an immutable source revision, runner version, environment, timestamps and artifact/trace references for reproducibility. Aggregation is implemented in `src/evidence.rs`; it counts only PASS as executed-pass.
