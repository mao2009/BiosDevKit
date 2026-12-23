//! Platform profiles and their validation reports.
//!
//! The core toolkit stays architecture-neutral. A platform profile owns the
//! CPU ISA subset, memory map and firmware layout rules for one machine, and
//! returns the same [`Report`] shape so callers can render any platform.
use serde_json::{json, Value};

pub mod three_do;

/// Byte order of a platform's instruction stream and on-disk structures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Endianness {
    Little,
    Big,
}

impl Endianness {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Little => "little",
            Self::Big => "big",
        }
    }
}

/// Static identity of a platform profile. Per-platform constants and
/// validators stay in the platform module rather than in this trait.
pub trait PlatformProfile {
    const ID: &'static str;
    const ARCHITECTURE: &'static str;
    const ENDIANNESS: Endianness;
}

/// Outcome of one named check. `Skip` means the required input (for example
/// an ELF file) was not supplied; it is not a pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pass,
    Fail,
    Warn,
    Skip,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Warn => "warn",
            Self::Skip => "skip",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub id: &'static str,
    pub status: Status,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub platform: &'static str,
    pub checks: Vec<Check>,
}

impl Report {
    pub fn new(platform: &'static str) -> Self {
        Self {
            platform,
            checks: Vec::new(),
        }
    }

    pub fn record(&mut self, id: &'static str, status: Status, detail: impl Into<String>) {
        self.checks.push(Check {
            id,
            status,
            detail: detail.into(),
        });
    }

    pub fn pass(&mut self, id: &'static str, detail: impl Into<String>) {
        self.record(id, Status::Pass, detail);
    }

    pub fn fail(&mut self, id: &'static str, detail: impl Into<String>) {
        self.record(id, Status::Fail, detail);
    }

    pub fn warn(&mut self, id: &'static str, detail: impl Into<String>) {
        self.record(id, Status::Warn, detail);
    }

    pub fn skip(&mut self, id: &'static str, detail: impl Into<String>) {
        self.record(id, Status::Skip, detail);
    }

    /// Append another report's checks. The receiving report keeps its own
    /// platform identity; this is how ROM, ELF and cross checks are combined.
    pub fn extend(&mut self, other: Report) {
        self.checks.extend(other.checks);
    }

    /// True when no check failed. Warnings and skips do not fail the report.
    pub fn passed(&self) -> bool {
        self.checks.iter().all(|check| check.status != Status::Fail)
    }

    pub fn count(&self, status: Status) -> usize {
        self.checks
            .iter()
            .filter(|check| check.status == status)
            .count()
    }

    pub fn to_json(&self) -> Value {
        json!({
            "platform": self.platform,
            "status": if self.passed() { "pass" } else { "fail" },
            "summary": {
                "pass": self.count(Status::Pass),
                "fail": self.count(Status::Fail),
                "warn": self.count(Status::Warn),
                "skip": self.count(Status::Skip),
            },
            "checks": self
                .checks
                .iter()
                .map(|check| json!({
                    "id": check.id,
                    "status": check.status.as_str(),
                    "detail": check.detail,
                }))
                .collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_summarizes_statuses_and_json() {
        let mut report = Report::new("synthetic");
        report.pass("a", "ok");
        report.warn("b", "careful");
        report.skip("c", "no input");
        assert!(report.passed());
        report.fail("d", "broken");
        assert!(!report.passed());
        assert_eq!(report.count(Status::Pass), 1);
        let value = report.to_json();
        assert_eq!(value["status"], "fail");
        assert_eq!(value["summary"]["fail"], 1);
        assert_eq!(value["checks"][3]["id"], "d");
        assert_eq!(value["checks"][3]["status"], "fail");
    }

    #[test]
    fn extending_keeps_receiver_platform() {
        let mut first = Report::new("one");
        first.pass("a", "ok");
        let mut second = Report::new("two");
        second.fail("b", "bad");
        first.extend(second);
        assert_eq!(first.platform, "one");
        assert_eq!(first.checks.len(), 2);
        assert!(!first.passed());
    }
}
