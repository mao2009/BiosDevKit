//! Strict accounting of test outcomes; BLOCKED and SKIP are never successful.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pass,
    Fail,
    Blocked,
    Skip,
    NotRun,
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
/// Aggregate already validated records; parsing Test Evidence JSON is out of scope.
/// Callers must validate schema and map `result`/`reason` without coercing SKIP/BLOCKED to PASS.
/// Aggregate trusted records; Test Evidence JSON parsing/validation is not implemented here.
/// The caller must never map BLOCKED or SKIP to PASS.
pub fn aggregate(records: &[Record<'_>]) -> Result<Summary, String> {
    let mut summary = Summary::default();
    for (index, record) in records.iter().enumerate() {
        if record.status != Status::Pass && record.reason.is_none_or(|s| s.trim().is_empty()) {
            return Err(format!("record[{index}]: missing reason"));
        }
        summary.total += 1;
        match record.status {
            Status::Pass => summary.pass += 1,
            Status::Fail => summary.fail += 1,
            Status::Blocked => summary.blocked += 1,
            Status::Skip => summary.skip += 1,
            Status::NotRun => summary.not_run += 1,
        }
    }
    Ok(summary)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_statuses() {
        let records = [
            Record {
                status: Status::Pass,
                reason: None,
            },
            Record {
                status: Status::Fail,
                reason: Some("wrong result"),
            },
            Record {
                status: Status::Blocked,
                reason: Some("no emulator"),
            },
            Record {
                status: Status::Skip,
                reason: Some("disabled"),
            },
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
        assert!(aggregate(&[Record {
            status: Status::Blocked,
            reason: Some("  ")
        }])
        .is_err());
    }
    #[test]
    fn nonpass_statuses_require_explanation() {
        for status in [Status::Fail, Status::Blocked, Status::Skip, Status::NotRun] {
            for reason in [None, Some(""), Some("  ")] {
                assert!(aggregate(&[Record { status, reason }]).is_err());
            }
            assert_eq!(
                aggregate(&[Record {
                    status,
                    reason: Some("reason")
                }])
                .unwrap()
                .total,
                1
            );
        }
    }
    #[test]
    fn summary_counts_partition_total() {
        let records = [
            Record {
                status: Status::Pass,
                reason: None,
            },
            Record {
                status: Status::Pass,
                reason: None,
            },
            Record {
                status: Status::Skip,
                reason: Some("excluded"),
            },
            Record {
                status: Status::Blocked,
                reason: Some("unavailable"),
            },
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
}
