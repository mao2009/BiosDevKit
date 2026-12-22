//! Strict accounting of test outcomes; BLOCKED and SKIP are never successful.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pass,
    Fail,
    Blocked,
    Skip,
    NotRun,
}

/// How much of an evidence record was actually verified.
///
/// This is an in-memory/adjudication concept only. Test Evidence v1 and v2 are
/// closed schemas (`additionalProperties: false`), so a trust level is not
/// serialized into them; a new schema version is required for that.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TrustLevel {
    /// Only the format/schema shape was checked.
    FormatOnly,
    /// An artifact hash was resolved, but no producer was authenticated.
    ArtifactHashResolved,
    /// An authenticated producer made the claim.
    AuthenticatedProducer,
}

/// Identity trust recorded for a record. Self-declared identity is never
/// authenticated, regardless of any other field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityTrust {
    DeclaredNotAttested,
    Authenticated,
}

/// Trust metadata kept separate from `Record` so the public `Record` API stays
/// stable.
///
/// `trust` is positional-parallel to the `records` slice passed to aggregation
/// (same length); a mismatched length is an error. `Record` carries no test ID,
/// so the positional `test_id` label is a caller contract that cannot be
/// cross-checked here.
///
/// These values are caller declarations. BiosDevKit performs no producer
/// authentication, signature check, or attestation: `AuthenticatedProducer`
/// means the caller asserts an authenticated producer, not that this crate
/// verified one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordTrust<'a> {
    test_id: &'a str,
    trust_level: TrustLevel,
    identity_trust: IdentityTrust,
}

impl<'a> RecordTrust<'a> {
    /// Build trust metadata. A self-declared identity can never be
    /// `Authenticated` above the recorded trust level.
    pub fn new(
        test_id: &'a str,
        trust_level: TrustLevel,
        identity_trust: IdentityTrust,
    ) -> Result<Self, String> {
        if test_id.trim().is_empty() {
            return Err("empty trust test id".into());
        }
        if identity_trust == IdentityTrust::Authenticated
            && trust_level != TrustLevel::AuthenticatedProducer
        {
            return Err(format!(
                "test {test_id}: identity trust exceeds trust level"
            ));
        }
        Ok(Self {
            test_id,
            trust_level,
            identity_trust,
        })
    }

    pub fn test_id(&self) -> &'a str {
        self.test_id
    }

    pub fn trust_level(&self) -> TrustLevel {
        self.trust_level
    }

    pub fn identity_trust(&self) -> IdentityTrust {
        self.identity_trust
    }
}

#[derive(Debug)]
pub struct Record<'a> {
    pub status: Status,
    pub reason: Option<&'a str>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub total: usize,
    pub pass: usize,
    pub fail: usize,
    pub blocked: usize,
    pub skip: usize,
    pub not_run: usize,
}

/// Aggregate records in default mode. Parsing Test Evidence JSON is out of
/// scope; callers must never map BLOCKED or SKIP to PASS.
pub fn aggregate(records: &[Record<'_>]) -> Result<Summary, String> {
    aggregate_impl(records, None, None)
}

/// Aggregate records in required mode.
///
/// `required` lists caller-supplied required result IDs. `trust` is positional-
/// parallel to `records` (same length); a length mismatch is an error.
///
/// This is a result-counting gate over caller-supplied data, not an execution
/// certificate. Every record must be `PASS` (not only the required IDs), the
/// required IDs must be present, and the trust metadata is consistency-checked
/// (identity trust cannot exceed the trust level). A `PASS` with
/// `TrustLevel::FormatOnly` is accepted; callers that need a minimum trust
/// level must enforce it themselves.
pub fn aggregate_required(
    records: &[Record<'_>],
    required: &[&str],
    trust: &[RecordTrust<'_>],
) -> Result<Summary, String> {
    aggregate_impl(records, Some(trust), Some(required))
}

fn aggregate_impl(
    records: &[Record<'_>],
    trust: Option<&[RecordTrust<'_>]>,
    required: Option<&[&str]>,
) -> Result<Summary, String> {
    if let Some(trust) = trust {
        if trust.len() != records.len() {
            return Err("trust metadata length mismatch".into());
        }
        let mut ids = std::collections::HashSet::new();
        for t in trust {
            if !ids.insert(t.test_id) {
                return Err(format!("duplicate trust test id: {}", t.test_id));
            }
        }
    }
    if let Some(required) = required {
        let mut ids = std::collections::HashSet::new();
        for id in required {
            if id.trim().is_empty() {
                return Err("empty required result id".into());
            }
            if !ids.insert(*id) {
                return Err(format!("duplicate required result: {id}"));
            }
        }
    }

    for (index, record) in records.iter().enumerate() {
        if record.status != Status::Pass && record.reason.is_none_or(|s| s.trim().is_empty()) {
            return Err(format!("record[{index}]: missing reason"));
        }
        if let Some(trust) = trust {
            {
                let t = &trust[index];
                if t.identity_trust == IdentityTrust::Authenticated
                    && t.trust_level != TrustLevel::AuthenticatedProducer
                {
                    return Err(format!(
                        "record[{index}]: identity trust exceeds trust level"
                    ));
                }
            }
        }
    }

    let mut summary = Summary::default();
    for record in records {
        summary.total += 1;
        match record.status {
            Status::Pass => summary.pass += 1,
            Status::Fail => summary.fail += 1,
            Status::Blocked => summary.blocked += 1,
            Status::Skip => summary.skip += 1,
            Status::NotRun => summary.not_run += 1,
        }
    }

    if let Some(required) = required {
        for (index, record) in records.iter().enumerate() {
            if record.status != Status::Pass {
                return Err(format!(
                    "record[{index}]: non-PASS outcome in required mode: {:?}",
                    record.status
                ));
            }
        }
        let present: std::collections::HashSet<&str> = match trust {
            Some(trust) if !trust.is_empty() => trust.iter().map(|t| t.test_id).collect(),
            _ => std::collections::HashSet::new(),
        };
        for id in required {
            if !present.contains(id) {
                return Err(format!("missing required result: {id}"));
            }
        }
        if required.is_empty() {
            return Err("no required tests supplied".into());
        }
    }

    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(status: Status, reason: Option<&'static str>) -> Record<'static> {
        Record { status, reason }
    }

    fn trust(id: &'static str, level: TrustLevel, identity: IdentityTrust) -> RecordTrust<'static> {
        RecordTrust::new(id, level, identity).unwrap()
    }

    #[test]
    fn mixed_statuses() {
        let records = [
            rec(Status::Pass, None),
            rec(Status::Fail, Some("wrong result")),
            rec(Status::Blocked, Some("no emulator")),
            rec(Status::Skip, Some("disabled")),
        ];
        assert_eq!(
            aggregate(&records).unwrap(),
            Summary {
                total: 4,
                pass: 1,
                fail: 1,
                blocked: 1,
                skip: 1,
                not_run: 0
            }
        );
    }
    #[test]
    fn rejects_empty_reason_and_handles_empty_batch() {
        assert_eq!(aggregate(&[]).unwrap(), Summary::default());
        assert!(aggregate(&[rec(Status::Blocked, Some("  "))]).is_err());
    }
    #[test]
    fn nonpass_statuses_require_explanation() {
        for status in [Status::Fail, Status::Blocked, Status::Skip, Status::NotRun] {
            for reason in [None, Some(""), Some("  ")] {
                assert!(aggregate(&[rec(status, reason)]).is_err());
            }
            assert_eq!(aggregate(&[rec(status, Some("reason"))]).unwrap().total, 1);
        }
    }
    #[test]
    fn summary_counts_partition_total() {
        let records = [
            rec(Status::Pass, None),
            rec(Status::Pass, None),
            rec(Status::Skip, Some("excluded")),
            rec(Status::Blocked, Some("unavailable")),
        ];
        let s = aggregate(&records).unwrap();
        assert_eq!(s.total, s.pass + s.fail + s.blocked + s.skip + s.not_run);
        assert_eq!(s.pass, 2);
    }

    #[test]
    fn not_run_counted_separately_and_not_executed() {
        let records = [
            Record {
                status: Status::Pass,
                reason: None,
            },
            Record {
                status: Status::NotRun,
                reason: Some("DISABLED"),
            },
        ];
        let s = aggregate(&records).unwrap();
        assert_eq!(s.total, 2);
        assert_eq!(s.pass, 1);
        assert_eq!(s.not_run, 1);
        // NOT_RUN is not part of executed/pass/fail/blocked/skip counts.
        assert_eq!(s.pass + s.fail + s.blocked + s.skip, 1);
    }
    #[test]
    fn required_mode_rejects_non_pass() {
        let r = rec(Status::Pass, None);
        let t = trust(
            "t1",
            TrustLevel::FormatOnly,
            IdentityTrust::DeclaredNotAttested,
        );
        for status in [Status::Fail, Status::Blocked, Status::Skip] {
            let bad = rec(status, Some("r"));
            let bt = trust(
                "t1",
                TrustLevel::FormatOnly,
                IdentityTrust::DeclaredNotAttested,
            );
            let err = aggregate_required(&[bad], &["t1"], &[bt]).unwrap_err();
            assert!(err.contains("non-PASS outcome in required mode"), "{err}");
        }
        assert!(aggregate_required(&[r], &["t1"], &[t]).is_ok());
    }
    #[test]
    fn hash_only_cannot_claim_authenticated() {
        let err = RecordTrust::new(
            "t1",
            TrustLevel::ArtifactHashResolved,
            IdentityTrust::Authenticated,
        )
        .unwrap_err();
        assert!(err.contains("identity trust exceeds"), "{err}");
        // The aggregation path keeps the same defensive check.
        let r = rec(Status::Pass, None);
        let bad = RecordTrust {
            test_id: "t1",
            trust_level: TrustLevel::ArtifactHashResolved,
            identity_trust: IdentityTrust::Authenticated,
        };
        let err = aggregate_required(&[r], &["t1"], &[bad]).unwrap_err();
        assert!(err.contains("identity trust exceeds"), "{err}");
    }
    #[test]
    fn missing_required_result() {
        let r = rec(Status::Pass, None);
        let t = trust(
            "t1",
            TrustLevel::FormatOnly,
            IdentityTrust::DeclaredNotAttested,
        );
        assert!(aggregate_required(&[r], &["t1", "t2"], &[t]).is_err());
    }
    #[test]
    fn required_mode_rejects_non_required_non_pass() {
        // All records must PASS, not only the required IDs.
        let records = [
            rec(Status::Pass, None),
            rec(Status::Skip, Some("optional skipped")),
        ];
        let t1 = trust(
            "t1",
            TrustLevel::FormatOnly,
            IdentityTrust::DeclaredNotAttested,
        );
        let t2 = trust(
            "t2",
            TrustLevel::FormatOnly,
            IdentityTrust::DeclaredNotAttested,
        );
        let err = aggregate_required(&records, &["t1"], &[t1, t2]).unwrap_err();
        assert!(err.contains("non-PASS outcome"), "{err}");
    }

    #[test]
    fn empty_expected_set() {
        let r = rec(Status::Pass, None);
        let t = trust(
            "t1",
            TrustLevel::FormatOnly,
            IdentityTrust::DeclaredNotAttested,
        );
        assert!(aggregate_required(&[r], &[], &[t]).is_err());
    }
    #[test]
    fn default_mode_unchanged_empty_batch() {
        assert_eq!(aggregate(&[]).unwrap(), Summary::default());
    }
    #[test]
    fn trust_length_must_match_records() {
        let r = rec(Status::Pass, None);
        assert!(aggregate_required(&[r], &["t1"], &[]).is_err());
    }
    #[test]
    fn authenticated_producer_can_claim_authenticated_identity() {
        let r = rec(Status::Pass, None);
        let t = trust(
            "t1",
            TrustLevel::AuthenticatedProducer,
            IdentityTrust::Authenticated,
        );
        assert!(aggregate_required(&[r], &["t1"], &[t]).is_ok());
    }
    #[test]
    fn self_declared_never_authenticated() {
        // IdentityTrust::Authenticated cannot be paired with a non-auth trust level.
        assert!(
            RecordTrust::new("t1", TrustLevel::FormatOnly, IdentityTrust::Authenticated).is_err()
        );
        assert!(RecordTrust::new(
            "",
            TrustLevel::FormatOnly,
            IdentityTrust::DeclaredNotAttested
        )
        .is_err());
    }

    #[test]
    fn duplicate_and_empty_required_ids_are_rejected() {
        let r = rec(Status::Pass, None);
        let t = trust(
            "t1",
            TrustLevel::FormatOnly,
            IdentityTrust::DeclaredNotAttested,
        );
        let err = aggregate_required(&[rec(Status::Pass, None)], &["t1", "t1"], &[t]).unwrap_err();
        assert!(err.contains("duplicate required result"), "{err}");
        let err = aggregate_required(&[r], &[""], &[t]).unwrap_err();
        assert!(err.contains("empty required result"), "{err}");
    }

    #[test]
    fn duplicate_trust_ids_are_rejected() {
        let records = [rec(Status::Pass, None), rec(Status::Pass, None)];
        let t = trust(
            "t1",
            TrustLevel::FormatOnly,
            IdentityTrust::DeclaredNotAttested,
        );
        let err = aggregate_required(&records, &["t1"], &[t, t]).unwrap_err();
        assert!(err.contains("duplicate trust test id"), "{err}");
    }
}
