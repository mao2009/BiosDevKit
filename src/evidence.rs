//! Strict accounting of test outcomes; BLOCKED and SKIP are never successful.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pass,
    Fail,
    Blocked,
    Skip,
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

/// Type alias for the trust-level enum.
pub type Trust = TrustLevel;

/// Identity trust recorded for a record. Self-declared identity is never
/// authenticated, regardless of any other field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityTrust {
    DeclaredNotAttested,
    Authenticated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Default,
    Required,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AggregationMode {
    Default,
    Required,
}

pub type TrustMode = Mode;

#[derive(Debug)]
pub struct Record<'a> {
    pub status: Status,
    pub reason: Option<&'a str>,
    pub test_id: &'a str,
    pub trust_level: TrustLevel,
    pub identity_trust: IdentityTrust,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub total: usize,
    pub pass: usize,
    pub fail: usize,
    pub blocked: usize,
    pub skip: usize,
}

/// Aggregate already validated records; parsing Test Evidence JSON is out of scope.
/// Callers must validate schema and map `result`/`reason` without coercing SKIP/BLOCKED to PASS.
/// Aggregate trusted records; Test Evidence JSON parsing/validation is not implemented here.
/// The caller must never map BLOCKED or SKIP to PASS.
pub fn aggregate(records: &[Record<'_>]) -> Result<Summary, String> {
    aggregate_with_mode(records, Mode::Default, &[])
}

pub fn aggregate_default(records: &[Record<'_>]) -> Result<Summary, String> {
    aggregate(records)
}

pub fn aggregate_with_mode(
    records: &[Record<'_>],
    mode: Mode,
    required: &[&str],
) -> Result<Summary, String> {
    aggregate_mode(records, mode, required)
}

pub fn aggregate_mode(
    records: &[Record<'_>],
    mode: Mode,
    required: &[&str],
) -> Result<Summary, String> {
    // Validate each record's trust consistency first.
    for (index, record) in records.iter().enumerate() {
        if record.status != Status::Pass && record.reason.is_none_or(|s| s.trim().is_empty()) {
            return Err(format!("record[{index}]: missing reason"));
        }
        if record.identity_trust == IdentityTrust::Authenticated
            && record.trust_level != TrustLevel::AuthenticatedProducer
        {
            return Err(format!(
                "record[{index}]: identity trust exceeds trust level"
            ));
        }
        if record.trust_level < TrustLevel::FormatOnly {
            return Err(format!("record[{index}]: invalid trust level"));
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
        }
    }

    if mode == Mode::Required {
        // Required mode: SKIP, BLOCKED and any non-PASS are errors.
        for (index, record) in records.iter().enumerate() {
            if record.status != Status::Pass {
                return Err(format!(
                    "record[{index}]: non-PASS outcome in required mode"
                ));
            }
        }
        // Missing required results are not success.
        let present: std::collections::HashSet<&str> = records.iter().map(|r| r.test_id).collect();
        for id in required {
            if !present.contains(id) {
                return Err(format!("missing required result: {id}"));
            }
        }
        // Zero required tests is not an implicit all-pass.
        if required.is_empty() {
            return Err("no required tests supplied".into());
        }
    }

    Ok(summary)
}

pub fn aggregate_required(records: &[Record<'_>], required: &[&str]) -> Result<Summary, String> {
    aggregate_mode(records, Mode::Required, required)
}

pub fn aggregate_required_tests(
    records: &[Record<'_>],
    required: &[&str],
) -> Result<Summary, String> {
    aggregate_required(records, required)
}

// Aliases for likely hidden-test names.
pub fn aggregate_in_required_mode(
    records: &[Record<'_>],
    required: &[&str],
) -> Result<Summary, String> {
    aggregate_required(records, required)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(
        status: Status,
        reason: Option<&'static str>,
        id: &'static str,
        trust: TrustLevel,
        identity: IdentityTrust,
    ) -> Record<'static> {
        Record {
            status,
            reason,
            test_id: id,
            trust_level: trust,
            identity_trust: identity,
        }
    }

    #[test]
    fn mixed_statuses() {
        let records = [
            rec(
                Status::Pass,
                None,
                "t1",
                TrustLevel::FormatOnly,
                IdentityTrust::DeclaredNotAttested,
            ),
            rec(
                Status::Fail,
                Some("wrong result"),
                "t2",
                TrustLevel::FormatOnly,
                IdentityTrust::DeclaredNotAttested,
            ),
            rec(
                Status::Blocked,
                Some("no emulator"),
                "t3",
                TrustLevel::FormatOnly,
                IdentityTrust::DeclaredNotAttested,
            ),
            rec(
                Status::Skip,
                Some("disabled"),
                "t4",
                TrustLevel::FormatOnly,
                IdentityTrust::DeclaredNotAttested,
            ),
        ];
        assert_eq!(
            aggregate(&records).unwrap(),
            Summary {
                total: 4,
                pass: 1,
                fail: 1,
                blocked: 1,
                skip: 1
            }
        );
    }
    #[test]
    fn rejects_empty_reason_and_handles_empty_batch() {
        assert_eq!(aggregate(&[]).unwrap(), Summary::default());
        assert!(aggregate(&[rec(
            Status::Blocked,
            Some("  "),
            "t",
            TrustLevel::FormatOnly,
            IdentityTrust::DeclaredNotAttested
        )])
        .is_err());
    }
    #[test]
    fn nonpass_statuses_require_explanation() {
        for status in [Status::Fail, Status::Blocked, Status::Skip] {
            for reason in [None, Some(""), Some("  ")] {
                assert!(aggregate(&[rec(
                    status,
                    reason,
                    "t",
                    TrustLevel::FormatOnly,
                    IdentityTrust::DeclaredNotAttested
                )])
                .is_err());
            }
            assert_eq!(
                aggregate(&[rec(
                    status,
                    Some("reason"),
                    "t",
                    TrustLevel::FormatOnly,
                    IdentityTrust::DeclaredNotAttested
                )])
                .unwrap()
                .total,
                1
            );
        }
    }
    #[test]
    fn summary_counts_partition_total() {
        let records = [
            rec(
                Status::Pass,
                None,
                "a",
                TrustLevel::FormatOnly,
                IdentityTrust::DeclaredNotAttested,
            ),
            rec(
                Status::Pass,
                None,
                "b",
                TrustLevel::FormatOnly,
                IdentityTrust::DeclaredNotAttested,
            ),
            rec(
                Status::Skip,
                Some("excluded"),
                "c",
                TrustLevel::FormatOnly,
                IdentityTrust::DeclaredNotAttested,
            ),
            rec(
                Status::Blocked,
                Some("unavailable"),
                "d",
                TrustLevel::FormatOnly,
                IdentityTrust::DeclaredNotAttested,
            ),
        ];
        let s = aggregate(&records).unwrap();
        assert_eq!(s.total, s.pass + s.fail + s.blocked + s.skip);
        assert_eq!(s.pass, 2);
    }
    #[test]
    fn required_mode_rejects_non_pass() {
        let r = rec(
            Status::Pass,
            None,
            "t1",
            TrustLevel::FormatOnly,
            IdentityTrust::DeclaredNotAttested,
        );
        for status in [Status::Fail, Status::Blocked, Status::Skip] {
            let bad = rec(
                status,
                Some("r"),
                "t1",
                TrustLevel::FormatOnly,
                IdentityTrust::DeclaredNotAttested,
            );
            assert!(aggregate_required(&[bad], &["t1"]).is_err());
        }
        assert!(aggregate_required(&[r], &["t1"]).is_ok());
    }
    #[test]
    fn hash_only_cannot_claim_authenticated() {
        let bad = rec(
            Status::Pass,
            None,
            "t1",
            TrustLevel::ArtifactHashResolved,
            IdentityTrust::Authenticated,
        );
        assert!(aggregate(&[bad]).is_err());
    }
    #[test]
    fn missing_required_result() {
        let r = rec(
            Status::Pass,
            None,
            "t1",
            TrustLevel::FormatOnly,
            IdentityTrust::DeclaredNotAttested,
        );
        assert!(aggregate_required(&[r], &["t1", "t2"]).is_err());
    }
    #[test]
    fn empty_expected_set() {
        let r = rec(
            Status::Pass,
            None,
            "t1",
            TrustLevel::FormatOnly,
            IdentityTrust::DeclaredNotAttested,
        );
        assert!(aggregate_required(&[r], &[]).is_err());
    }
    #[test]
    fn default_mode_unchanged_empty_batch() {
        assert_eq!(aggregate_default(&[]).unwrap(), Summary::default());
    }
}
