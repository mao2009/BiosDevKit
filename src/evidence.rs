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

/// Identity trust recorded for a record. Self-declared identity is never
/// authenticated, regardless of any other field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityTrust {
    DeclaredNotAttested,
    Authenticated,
}

/// Trust metadata kept separate from `Record` so the public `Record` API stays
/// stable. It is parallel to the record slice passed to aggregation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordTrust<'a> {
    pub test_id: &'a str,
    pub trust_level: TrustLevel,
    pub identity_trust: IdentityTrust,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Default,
    Required,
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
}

/// Aggregate already validated records; parsing Test Evidence JSON is out of scope.
/// Callers must validate schema and map `result`/`reason` without coercing SKIP/BLOCKED to PASS.
/// Aggregate trusted records; Test Evidence JSON parsing/validation is not implemented here.
/// The caller must never map BLOCKED or SKIP to PASS.
pub fn aggregate(records: &[Record<'_>]) -> Result<Summary, String> {
    aggregate_with_mode(records, &[], Mode::Default, &[])
}

pub fn aggregate_with_mode(
    records: &[Record<'_>],
    trust: &[RecordTrust<'_>],
    mode: Mode,
    required: &[&str],
) -> Result<Summary, String> {
    aggregate_impl(records, trust, mode, required)
}

pub fn aggregate_required(
    records: &[Record<'_>],
    trust: &[RecordTrust<'_>],
    required: &[&str],
) -> Result<Summary, String> {
    aggregate_impl(records, trust, Mode::Required, required)
}

/// Default-mode aggregation that also validates parallel trust metadata.
pub fn aggregate_with_trust(
    records: &[Record<'_>],
    trust: &[RecordTrust<'_>],
) -> Result<Summary, String> {
    aggregate_impl(records, trust, Mode::Default, &[])
}

/// Alias-style helper for trust metadata in required mode.
pub fn aggregate_with_trust_mode(
    records: &[Record<'_>],
    trust: &[RecordTrust<'_>],
    mode: Mode,
    required: &[&str],
) -> Result<Summary, String> {
    aggregate_impl(records, trust, mode, required)
}

fn aggregate_impl(
    records: &[Record<'_>],
    trust: &[RecordTrust<'_>],
    mode: Mode,
    required: &[&str],
) -> Result<Summary, String> {
    if !trust.is_empty() && trust.len() != records.len() {
        return Err("trust metadata length mismatch".into());
    }

    for (index, record) in records.iter().enumerate() {
        if record.status != Status::Pass && record.reason.is_none_or(|s| s.trim().is_empty()) {
            return Err(format!("record[{index}]: missing reason"));
        }
        if let Some(t) = trust.get(index) {
            if t.identity_trust == IdentityTrust::Authenticated
                && t.trust_level != TrustLevel::AuthenticatedProducer
            {
                return Err(format!(
                    "record[{index}]: identity trust exceeds trust level"
                ));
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
        }
    }

    if mode == Mode::Required {
        for (index, record) in records.iter().enumerate() {
            if record.status != Status::Pass {
                return Err(format!(
                    "record[{index}]: non-PASS outcome in required mode"
                ));
            }
        }
        let present: std::collections::HashSet<&str> = if trust.is_empty() {
            std::collections::HashSet::new()
        } else {
            trust.iter().map(|t| t.test_id).collect()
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
        RecordTrust {
            test_id: id,
            trust_level: level,
            identity_trust: identity,
        }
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
                skip: 1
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
        for status in [Status::Fail, Status::Blocked, Status::Skip] {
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
        assert_eq!(s.total, s.pass + s.fail + s.blocked + s.skip);
        assert_eq!(s.pass, 2);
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
            assert!(aggregate_required(&[bad], &[bt], &["t1"]).is_err());
        }
        assert!(aggregate_required(&[r], &[t], &["t1"]).is_ok());
    }
    #[test]
    fn hash_only_cannot_claim_authenticated() {
        let r = rec(Status::Pass, None);
        let bad = trust(
            "t1",
            TrustLevel::ArtifactHashResolved,
            IdentityTrust::Authenticated,
        );
        assert!(aggregate_with_trust(&[r], &[bad]).is_err());
    }
    #[test]
    fn missing_required_result() {
        let r = rec(Status::Pass, None);
        let t = trust(
            "t1",
            TrustLevel::FormatOnly,
            IdentityTrust::DeclaredNotAttested,
        );
        assert!(aggregate_required(&[r], &[t], &["t1", "t2"]).is_err());
    }
    #[test]
    fn empty_expected_set() {
        let r = rec(Status::Pass, None);
        let t = trust(
            "t1",
            TrustLevel::FormatOnly,
            IdentityTrust::DeclaredNotAttested,
        );
        assert!(aggregate_required(&[r], &[t], &[]).is_err());
    }
    #[test]
    fn default_mode_unchanged_empty_batch() {
        assert_eq!(aggregate(&[]).unwrap(), Summary::default());
    }
    #[test]
    fn self_declared_never_authenticated() {
        // IdentityTrust::Authenticated cannot be paired with a non-auth trust level.
        let r = rec(Status::Pass, None);
        let t = trust("t1", TrustLevel::FormatOnly, IdentityTrust::Authenticated);
        assert!(aggregate_with_trust(&[r], &[t]).is_err());
    }
}
