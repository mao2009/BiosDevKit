# Observations

A sealed observation record describes one measured callee invocation without
claiming ABI verification.

Scope:
- Adapter-declared state keys; core has no CPU names or platform specifics.
- Before/after state maps use an explicit `NOT_MEASURED` marker.
- Echoed inputs must match requested inputs; mismatch is refused.
- Integrity digest over a canonical serialization (sorted keys, explicit
  `NOT_MEASURED` marker) using SHA-256.
- Measurement points declare which state fields they cover; a record cannot
  claim coverage of a field its point does not cover.
- Optional, caller-supplied pair policy (pair key/expectation/observed).

Non-claims:
- The digest is integrity evidence only. It is not authentication,
  attestation, or ABI verification.
- No signing or attestation is performed.
- No ROM access and no proprietary data.
- Cold/warm equality is not a universal rule; pair policy is caller-supplied.
