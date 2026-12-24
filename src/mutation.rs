//! Platform-neutral mutation testing core.
//!
//! Generalizes the single-target Python harness used by oss-3do-bios
//! (`tools/mutate_warm_resume.py`, Round 18-23) into a reusable Rust core.
//!
//! State discipline (the point of the exercise):
//! - a mutation is only `Detected` when it was *applied*, the detector
//!   command was *executed to a clean exit* with one of the declared
//!   detector exit codes. Syntax errors in the harness, spawn failures,
//!   signal deaths and timeouts are `Error`/`Timeout`, never detections.
//! - a mutation that is not applied is `Invalid`, never `Detected`.
//! - the tested file is restored byte-for-byte after every mutation,
//!   including timeout and error paths, and restoration is verified.
//! - `Skipped` mutations are reported explicitly; partial runs are visible
//!   in the JSON report and fail the clean-gate predicate.
//!
//! Execution is sequential. Mutations against the *same* target file
//! cannot run in parallel safely; parallelism is only sound for callers
//! whose mutations target disjoint files (see docs/mutation.md).
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MutationState {
    Defined,
    Applied,
    Executed,
    Detected,
    Survived,
    Skipped,
    Invalid,
    Error,
    Timeout,
}

impl MutationState {
    pub fn as_str(&self) -> &'static str {
        match self {
            MutationState::Defined => "DEFINED",
            MutationState::Applied => "APPLIED",
            MutationState::Executed => "EXECUTED",
            MutationState::Detected => "DETECTED",
            MutationState::Survived => "SURVIVED",
            MutationState::Skipped => "SKIPPED",
            MutationState::Invalid => "INVALID",
            MutationState::Error => "ERROR",
            MutationState::Timeout => "TIMEOUT",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutationDef {
    pub id: String,
    pub target: PathBuf,
    pub find: String,
    pub replace: String,
    pub skip: bool,
    /// Exit codes that count as a detector *detection* (clean exit only).
    /// Default `[1]`, mirroring the oss-3do-bios harness convention where
    /// the source test exits 1 with a FAIL message. Any other clean exit
    /// code is an `Error`, because the harness itself misbehaved.
    pub expected_detector_codes: Vec<i32>,
}

impl MutationDef {
    pub fn new(
        id: impl Into<String>,
        target: impl Into<PathBuf>,
        find: impl Into<String>,
        replace: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            target: target.into(),
            find: find.into(),
            replace: replace.into(),
            skip: false,
            expected_detector_codes: vec![1],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutationOutcome {
    pub id: String,
    pub state: MutationState,
    pub detail: String,
    /// True when byte-exact restore failed; the run aborts after this
    /// outcome and remaining definitions are not executed.
    pub restore_failed: bool,
}

impl MutationOutcome {
    pub fn to_json(&self) -> Value {
        json!({"id": self.id, "state": self.state.as_str(), "detail": self.detail, "restore_failed": self.restore_failed})
    }
}

/// Apply one text-replacement mutation. Exactly one occurrence is
/// required; zero (stale pattern) or many (ambiguous) are `Invalid`.
pub fn apply_mutation(text: &str, def: &MutationDef) -> Result<String, String> {
    if def.find.is_empty() {
        return Err("empty find pattern".to_string());
    }
    let count = text.matches(&def.find).count();
    match count {
        1 => Ok(text.replacen(&def.find, &def.replace, 1)),
        0 => Err("pattern not found".to_string()),
        n => Err(format!("pattern occurs {n} times (ambiguous)")),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    ExitCode(i32),
    Signaled(i32),
    Timeout,
    SpawnError(String),
}

/// Run a command with a hard timeout. Stdout/stderr go to null so a
/// chatty detector cannot deadlock on a full pipe; classification never
/// depends on output text (freshness of evidence beats log scraping).
pub fn run_command_timeout(cmd: &[String], cwd: &Path, timeout: Duration) -> RunOutcome {
    if cmd.is_empty() {
        return RunOutcome::SpawnError("empty command".to_string());
    }
    let mut child = match Command::new(&cmd[0])
        .args(&cmd[1..])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return RunOutcome::SpawnError(format!("spawn failed: {e}")),
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                #[cfg(unix)]
                {
                    use std::os::unix::process::ExitStatusExt;
                    if let Some(sig) = status.signal() {
                        return RunOutcome::Signaled(sig);
                    }
                }
                return RunOutcome::ExitCode(status.code().unwrap_or(-1));
            }
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return RunOutcome::Timeout;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return RunOutcome::SpawnError(format!("wait failed: {e}"));
            }
        }
    }
}

/// Baseline gate: the detector must pass on the unmodified tree before
/// any mutant result is meaningful (same rule as the oss-3do harness).
pub fn run_baseline(cmd: &[String], cwd: &Path, timeout: Duration) -> bool {
    matches!(
        run_command_timeout(cmd, cwd, timeout),
        RunOutcome::ExitCode(0)
    )
}

fn run_one(def: &MutationDef, cmd: &[String], cwd: &Path, timeout: Duration) -> MutationOutcome {
    if def.skip {
        return MutationOutcome {
            id: def.id.clone(),
            state: MutationState::Skipped,
            detail: "skipped by definition".to_string(),
            restore_failed: false,
        };
    }
    let original = match std::fs::read(&def.target) {
        Ok(b) => b,
        Err(e) => {
            return MutationOutcome {
                id: def.id.clone(),
                state: MutationState::Invalid,
                detail: format!("target unreadable: {e}"),
                restore_failed: false,
            }
        }
    };
    let original_text = match String::from_utf8(original.clone()) {
        Ok(t) => t,
        Err(_) => {
            return MutationOutcome {
                id: def.id.clone(),
                state: MutationState::Invalid,
                detail: "target is not valid UTF-8".to_string(),
                restore_failed: false,
            }
        }
    };
    let mutated = match apply_mutation(&original_text, def) {
        Ok(m) => m,
        Err(e) => {
            return MutationOutcome {
                id: def.id.clone(),
                state: MutationState::Invalid,
                detail: e,
                restore_failed: false,
            }
        }
    };
    let restore_original = |target: &Path, original: &[u8]| -> Result<(), String> {
        std::fs::write(target, original).map_err(|e| format!("restore failed: {e}"))?;
        let now = std::fs::read(target).map_err(|e| format!("restore check failed: {e}"))?;
        if now == original {
            Ok(())
        } else {
            Err("restored content differs from original".to_string())
        }
    };
    if let Err(e) = std::fs::write(&def.target, &mutated) {
        // A partial write must not strand mutant bytes: restore + verify.
        let restored = restore_original(&def.target, &original);
        return MutationOutcome {
            id: def.id.clone(),
            state: MutationState::Error,
            detail: match &restored {
                Ok(()) => format!("could not write mutant: {e}"),
                Err(re) => format!("could not write mutant: {e}; restore also failed: {re}"),
            },
            restore_failed: restored.is_err(),
        };
    }
    let outcome = run_command_timeout(cmd, cwd, timeout);
    // Restore unconditionally and verify byte-for-byte.
    let restore = restore_original(&def.target, &original);
    let (state, detail) = match outcome {
        RunOutcome::Timeout => (MutationState::Timeout, "detector timed out".to_string()),
        RunOutcome::SpawnError(e) => (MutationState::Error, e),
        RunOutcome::Signaled(sig) => (
            MutationState::Error,
            format!("detector killed by signal {sig}"),
        ),
        RunOutcome::ExitCode(0) => (
            MutationState::Survived,
            "detector passed on mutant".to_string(),
        ),
        RunOutcome::ExitCode(code) if def.expected_detector_codes.contains(&code) => (
            MutationState::Detected,
            format!("detector exit {code} on mutant"),
        ),
        RunOutcome::ExitCode(code) => (
            MutationState::Error,
            format!("unexpected detector exit {code}"),
        ),
    };
    match restore {
        Ok(()) => MutationOutcome {
            id: def.id.clone(),
            state,
            detail,
            restore_failed: false,
        },
        Err(e) => MutationOutcome {
            id: def.id.clone(),
            state: MutationState::Error,
            detail: format!("{e}; original outcome: {detail}"),
            restore_failed: true,
        },
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MutationReport {
    pub outcomes: Vec<MutationOutcome>,
    /// True when the baseline gate failed and no mutant was executed.
    pub baseline_failed: bool,
    /// True only when the detector was verified against the unmodified
    /// tree in this run. The no-baseline entry point reports false and
    /// can never produce a clean gate.
    pub baseline_verified: bool,
}

impl MutationReport {
    pub fn count(&self, state: MutationState) -> usize {
        self.outcomes.iter().filter(|o| o.state == state).count()
    }
    pub fn defined(&self) -> usize {
        self.outcomes.len()
    }
    /// Detection rate over mutants that reached a verdict. `None` when
    /// nothing was executed (never report 0% or 100% on no evidence).
    pub fn detection_rate(&self) -> Option<f64> {
        let escaped = self.count(MutationState::Survived);
        let detected = self.count(MutationState::Detected);
        let denom = escaped + detected;
        if denom == 0 {
            None
        } else {
            Some(detected as f64 / denom as f64)
        }
    }
    /// Clean gate: at least one mutant executed, every non-skipped
    /// mutant Detected, and nothing Invalid/Error/Timeout/Survived.
    pub fn is_clean_gate(&self) -> bool {
        if self.baseline_failed || !self.baseline_verified {
            return false;
        }
        let executed_ok = self.count(MutationState::Detected) > 0;
        executed_ok
            && self.count(MutationState::Survived) == 0
            && self.count(MutationState::Invalid) == 0
            && self.count(MutationState::Error) == 0
            && self.count(MutationState::Timeout) == 0
            && self.count(MutationState::Skipped) == 0
    }
    pub fn to_json(&self) -> Value {
        json!({
            "schema": "biosdevkit-mutation-report-v1",
            "baseline_failed": self.baseline_failed,
            "baseline_verified": self.baseline_verified,
            "defined": self.defined(),
            "counts": {
                "DETECTED": self.count(MutationState::Detected),
                "SURVIVED": self.count(MutationState::Survived),
                "SKIPPED": self.count(MutationState::Skipped),
                "INVALID": self.count(MutationState::Invalid),
                "ERROR": self.count(MutationState::Error),
                "TIMEOUT": self.count(MutationState::Timeout),
            },
            "detection_rate": self.detection_rate(),
            "clean_gate": self.is_clean_gate(),
            "outcomes": self.outcomes.iter().map(|o| o.to_json()).collect::<Vec<_>>(),
        })
    }
}

/// Run all mutations sequentially. Mutations sharing a target file are
/// serialized by construction (each is applied, run and restored in
/// turn), so state leakage between mutants is impossible.
fn run_all(
    defs: &[MutationDef],
    cmd: &[String],
    cwd: &Path,
    timeout: Duration,
) -> Vec<MutationOutcome> {
    let mut outcomes = Vec::new();
    let mut aborted = false;
    for def in defs {
        if aborted {
            outcomes.push(MutationOutcome {
                id: def.id.clone(),
                state: MutationState::Defined,
                detail: "not executed: prior restore failed".to_string(),
                restore_failed: false,
            });
            continue;
        }
        let o = run_one(def, cmd, cwd, timeout);
        aborted = o.restore_failed;
        outcomes.push(o);
    }
    outcomes
}

pub fn run_mutations_with_baseline(
    defs: &[MutationDef],
    cmd: &[String],
    cwd: &Path,
    timeout: Duration,
) -> MutationReport {
    if !run_baseline(cmd, cwd, timeout) {
        return MutationReport {
            outcomes: defs
                .iter()
                .map(|d| MutationOutcome {
                    id: d.id.clone(),
                    state: MutationState::Defined,
                    detail: "not executed: baseline failed".to_string(),
                    restore_failed: false,
                })
                .collect(),
            baseline_failed: true,
            baseline_verified: false,
        };
    }
    MutationReport {
        outcomes: run_all(defs, cmd, cwd, timeout),
        baseline_failed: false,
        baseline_verified: true,
    }
}

pub fn run_mutations(
    defs: &[MutationDef],
    cmd: &[String],
    cwd: &Path,
    timeout: Duration,
) -> MutationReport {
    MutationReport {
        outcomes: run_all(defs, cmd, cwd, timeout),
        baseline_failed: false,
        baseline_verified: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "bdk-mut-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&d).unwrap();
        d
    }
    fn sh(script: &str) -> Vec<String> {
        vec!["sh".into(), "-c".into(), script.into()]
    }

    #[test]
    fn apply_requires_exactly_one_occurrence() {
        let def = MutationDef::new("m", "f", "AA", "B");
        assert_eq!(apply_mutation("xAAy", &def).unwrap(), "xBy");
        assert!(apply_mutation("xy", &def)
            .unwrap_err()
            .contains("not found"));
        assert!(apply_mutation("AAAA", &def)
            .unwrap_err()
            .contains("ambiguous"));
    }

    #[test]
    fn survived_and_detected_restore_file() {
        let dir = tmpdir("run");
        let target = dir.join("src.txt");
        fs::write(&target, "hello AA world").unwrap();
        let cwd = dir.clone();
        let surv = MutationDef::new("s", target.clone(), "AA", "ZZ");
        let det = MutationDef::new("d", target.clone(), "AA", "ZZ");
        let r1 = run_mutations(&[surv], &sh("true"), &cwd, Duration::from_secs(5));
        assert_eq!(r1.outcomes[0].state, MutationState::Survived);
        assert_eq!(fs::read_to_string(&target).unwrap(), "hello AA world");
        let r2 = run_mutations(&[det], &sh("exit 1"), &cwd, Duration::from_secs(5));
        assert_eq!(r2.outcomes[0].state, MutationState::Detected);
        assert_eq!(fs::read_to_string(&target).unwrap(), "hello AA world");
        // no-baseline entry point can never claim a clean gate (R1-08)
        assert!(!r2.is_clean_gate());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unexpected_exit_and_timeout_are_not_detections() {
        let dir = tmpdir("err");
        let target = dir.join("src.txt");
        fs::write(&target, "AA").unwrap();
        let def = MutationDef::new("e", target.clone(), "AA", "ZZ");
        let r = run_mutations(
            std::slice::from_ref(&def),
            &sh("exit 7"),
            &dir,
            Duration::from_secs(5),
        );
        assert_eq!(r.outcomes[0].state, MutationState::Error);
        let t0 = Instant::now();
        let r = run_mutations(&[def], &sh("sleep 10"), &dir, Duration::from_millis(150));
        assert_eq!(r.outcomes[0].state, MutationState::Timeout);
        assert!(t0.elapsed() < Duration::from_secs(5));
        assert_eq!(fs::read_to_string(&target).unwrap(), "AA");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_target_invalid_and_skip_untouched() {
        let dir = tmpdir("inv");
        let missing = MutationDef::new("gone", dir.join("nope.txt"), "AA", "Z");
        let target = dir.join("src.txt");
        fs::write(&target, "AA").unwrap();
        let mut skip = MutationDef::new("skip", target.clone(), "AA", "Z");
        skip.skip = true;
        let r = run_mutations(
            &[missing, skip],
            &sh("exit 1"),
            &dir,
            Duration::from_secs(5),
        );
        assert_eq!(r.outcomes[0].state, MutationState::Invalid);
        assert_eq!(r.outcomes[1].state, MutationState::Skipped);
        assert_eq!(fs::read_to_string(&target).unwrap(), "AA");
        assert!(!r.is_clean_gate());
        assert_eq!(r.detection_rate(), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn signal_death_is_error_not_detected() {
        let dir = tmpdir("sig");
        let target = dir.join("src.txt");
        fs::write(&target, "AA").unwrap();
        let def = MutationDef::new("sig", target.clone(), "AA", "Z");
        let r = run_mutations(&[def], &sh("kill -SEGV $$"), &dir, Duration::from_secs(5));
        assert_eq!(r.outcomes[0].state, MutationState::Error);
        assert_eq!(fs::read_to_string(&target).unwrap(), "AA");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn baseline_failure_blocks_execution() {
        let dir = tmpdir("base");
        let target = dir.join("src.txt");
        fs::write(&target, "AA").unwrap();
        let def = MutationDef::new("b", target.clone(), "AA", "Z");
        let r = run_mutations_with_baseline(&[def], &sh("exit 1"), &dir, Duration::from_secs(5));
        assert!(r.baseline_failed);
        assert_eq!(r.outcomes[0].state, MutationState::Defined);
        assert_eq!(fs::read_to_string(&target).unwrap(), "AA");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_failure_restores_and_aborts_run() {
        // RE-04 failure injection: target file read-only so both the
        // mutant write and any restore write fail.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = tmpdir("readonly");
            let target = dir.join("src.txt");
            fs::write(&target, "AA").unwrap();
            fs::set_permissions(&target, fs::Permissions::from_mode(0o400)).unwrap();
            let d1 = MutationDef::new("w1", target.clone(), "AA", "Z");
            let d2 = MutationDef::new("w2", target.clone(), "AA", "Y");
            let r = run_mutations(&[d1, d2], &sh("exit 1"), &dir, Duration::from_secs(5));
            fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(r.outcomes[0].state, MutationState::Error);
            assert!(r.outcomes[0].restore_failed);
            assert_eq!(r.outcomes[1].state, MutationState::Defined);
            assert_eq!(fs::read_to_string(&target).unwrap(), "AA");
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn json_report_marks_partial_runs() {
        let dir = tmpdir("json");
        let target = dir.join("src.txt");
        fs::write(&target, "AA").unwrap();
        let def = MutationDef::new("j", target.clone(), "AA", "Z");
        let r = run_mutations(&[def], &sh("exit 0"), &dir, Duration::from_secs(5));
        let v = r.to_json();
        assert_eq!(v["counts"]["SURVIVED"], 1);
        assert_eq!(v["detection_rate"], 0.0);
        assert_eq!(v["clean_gate"], false);
        let _ = fs::remove_dir_all(&dir);
    }
}
