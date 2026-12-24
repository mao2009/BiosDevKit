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
#[cfg(unix)]
use std::io::Read;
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
    SyntaxError,
    UncaughtException,
    LaunchFailure,
    AbnormalExit,
    InsufficientEvidence,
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
            MutationState::SyntaxError => "SYNTAX_ERROR",
            MutationState::UncaughtException => "UNCAUGHT_EXCEPTION",
            MutationState::LaunchFailure => "LAUNCH_FAILURE",
            MutationState::AbnormalExit => "ABNORMAL_EXIT",
            MutationState::InsufficientEvidence => "INSUFFICIENT_EVIDENCE",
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
    pub detector_id: String,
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
            detector_id: "detector".to_string(),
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
    pub evidence_verified: bool,
}

impl MutationOutcome {
    pub fn to_json(&self) -> Value {
        json!({"id": self.id, "state": self.state.as_str(), "detail": self.detail, "restore_failed": self.restore_failed, "evidence_verified": self.evidence_verified})
    }
}

/// Apply one text-replacement mutation. Exactly one occurrence is
/// required; zero (stale pattern) or many (ambiguous) are `Invalid`.
pub fn apply_mutation(text: &str, def: &MutationDef) -> Result<String, String> {
    if def.find.is_empty() {
        return Err("empty find pattern".to_string());
    }
    if def.find == def.replace {
        return Err("find and replace must differ (no-op mutation)".to_string());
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
    ResidualProcesses,
    /// Residual-descendant inspection itself failed (R3-06): absence
    /// of residual processes could not be established. Fail-closed.
    ResidualInspectionFailed(String),
}

/// Legacy timeout runner (compat semantics; delegates to env-aware one).
pub fn run_command_timeout(cmd: &[String], cwd: &Path, timeout: Duration) -> RunOutcome {
    run_command_timeout_env(cmd, cwd, timeout, &[])
}

fn kill_grouped(pid: u32, child: &mut std::process::Child) {
    #[cfg(not(unix))]
    let _ = pid;
    #[cfg(unix)]
    {
        // Kill members by scanning /proc (Linux) / ps (macOS): sending
        // SIGKILL to a negative pgid via external kill proved unreliable
        // in this environment, per-pid kills are deterministic.
        let mut members: Vec<u32> = Vec::new();
        if let Ok(entries) = std::fs::read_dir("/proc") {
            for e in entries.flatten() {
                let name = e.file_name();
                let Some(name) = name.to_str() else { continue };
                let Ok(p) = name.parse::<u32>() else { continue };
                if let Ok(stat) = std::fs::read_to_string(e.path().join("stat")) {
                    if let Some(rest) = stat.rsplit(')').next() {
                        let fields: Vec<&str> = rest.split_whitespace().collect();
                        if fields.len() > 2 && fields[2] == pid.to_string() {
                            members.push(p);
                        }
                    }
                }
            }
        }
        if members.is_empty() {
            if let Ok(out) = Command::new("ps")
                .args(["-eo", "pid=,pgid="])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
            {
                for line in String::from_utf8_lossy(&out.stdout).lines() {
                    let parts: Vec<&str> = line.split_whitespace().collect();
                    if parts.len() == 2 && parts[1] == pid.to_string() {
                        if let Ok(p) = parts[0].parse::<u32>() {
                            members.push(p);
                        }
                    }
                }
            }
        }
        for m in members {
            let _ = Command::new("kill")
                .args(["-KILL", &m.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
    let _ = child.kill();
}

#[cfg(unix)]
fn parse_proc_stat_pgrp(stat: &str) -> Result<u32, String> {
    // Format: pid (comm) state ppid pgrp ...; comm may contain spaces
    // or ')', so the final ')' is the delimiter before numeric fields.
    let close = stat
        .rfind(')')
        .ok_or_else(|| "missing final ')'".to_string())?;
    if !stat[..close].contains('(') {
        return Err("missing '(' before final ')'".to_string());
    }
    let fields: Vec<&str> = stat[close + 1..].split_whitespace().collect();
    // fields[0]=state, fields[1]=ppid, fields[2]=pgrp
    if fields.len() < 3 {
        return Err("too few fields after ')'".to_string());
    }
    if fields[0].len() != 1
        || !(fields[0].chars().all(|c| c.is_ascii_alphanumeric()) || fields[0] == "?")
    {
        return Err(format!("invalid state '{}'", fields[0]));
    }
    fields[1]
        .parse::<u32>()
        .map_err(|_| format!("invalid ppid '{}'", fields[1]))?;
    fields[2]
        .parse::<u32>()
        .map_err(|_| format!("invalid pgrp '{}'", fields[2]))
}

#[cfg(unix)]
fn group_alive_in_proc(proc_root: &Path, pid: u32) -> Result<bool, String> {
    // /proc scan (Linux): pgrp is field 5 of /proc/<pid>/stat.
    let entries = std::fs::read_dir(proc_root).map_err(|e| format!("proc read_dir failed: {e}"))?;
    for e in entries {
        let e = e.map_err(|e| format!("proc read_dir entry failed: {e}"))?;
        let name = e.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let stat = match std::fs::read_to_string(e.path().join("stat")) {
            Ok(stat) => stat,
            // Normal race: process exited between read_dir and stat.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            // Any other error means the scan is incomplete: fail closed.
            Err(e) => return Err(format!("stat for pid {name} failed: {e}")),
        };
        let pgrp = parse_proc_stat_pgrp(&stat)
            .map_err(|e| format!("stat for pid {name} malformed: {e}"))?;
        if pgrp == pid {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(unix)]
fn group_alive(pid: u32) -> Result<bool, String> {
    // /proc scan (Linux), ps fallback (macOS).
    if Path::new("/proc").is_dir() {
        return group_alive_in_proc(Path::new("/proc"), pid);
    }
    // Fallback (macOS): ps pgid column. Any failure here is an
    // inspection failure (Err), never a silent "no residual".
    let out = Command::new("ps")
        .args(["-eo", "pgid="])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| format!("ps spawn failed: {e}"))?;
    if !out.status.success() {
        return Err(format!("ps exited with {}", out.status));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .any(|l| l.trim() == pid.to_string()))
}

/// Run a command with a hard timeout in its own process group (unix).
/// On timeout the whole group is killed; after any exit, residual
/// group members are detected and killed, reported as
/// `ResidualProcesses`. Windows has no Job Object here (no new deps);
/// only the direct child is killed and residual detection is skipped
/// — documented limitation, not silent equivalence.
pub fn run_command_timeout_env(
    cmd: &[String],
    cwd: &Path,
    timeout: Duration,
    envs: &[(String, String)],
) -> RunOutcome {
    if cmd.is_empty() {
        return RunOutcome::SpawnError("empty command".to_string());
    }
    let mut builder = Command::new(&cmd[0]);
    builder
        .args(&cmd[1..])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .envs(envs.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        builder.process_group(0);
    }
    let mut child = match builder.spawn() {
        Ok(c) => c,
        Err(e) => return RunOutcome::SpawnError(format!("spawn failed: {e}")),
    };
    let pid = child.id();
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                #[cfg(unix)]
                match group_alive(pid) {
                    Ok(true) => {
                        kill_grouped(pid, &mut child);
                        return RunOutcome::ResidualProcesses;
                    }
                    Ok(false) => {}
                    Err(e) => {
                        kill_grouped(pid, &mut child);
                        return RunOutcome::ResidualInspectionFailed(e);
                    }
                }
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
                    kill_grouped(pid, &mut child);
                    let _ = child.wait();
                    return RunOutcome::Timeout;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                kill_grouped(pid, &mut child);
                return RunOutcome::SpawnError(format!("wait failed: {e}"));
            }
        }
    }
}

fn run_one(
    def: &MutationDef,
    cmd: &[String],
    cwd: &Path,
    timeout: Duration,
    mode: EvidenceMode,
    run_id: &str,
) -> MutationOutcome {
    fn oc(
        id: &str,
        state: MutationState,
        detail: String,
        restore_failed: bool,
        ev: bool,
    ) -> MutationOutcome {
        MutationOutcome {
            id: id.to_string(),
            state,
            detail,
            restore_failed,
            evidence_verified: ev,
        }
    }
    if def.skip {
        return oc(
            &def.id,
            MutationState::Skipped,
            "skipped by definition".into(),
            false,
            false,
        );
    }
    // def.target may be absolute (direct mode tests) or relative to cwd.
    let target_path: PathBuf = if def.target.is_absolute() {
        def.target.clone()
    } else {
        cwd.join(&def.target)
    };
    let original = match std::fs::read(&target_path) {
        Ok(b) => b,
        Err(e) => {
            return oc(
                &def.id,
                MutationState::Invalid,
                format!("target unreadable: {e}"),
                false,
                false,
            )
        }
    };
    let original_text = match String::from_utf8(original.clone()) {
        Ok(t) => t,
        Err(_) => {
            return oc(
                &def.id,
                MutationState::Invalid,
                "target is not valid UTF-8".into(),
                false,
                false,
            )
        }
    };
    let mutated = match apply_mutation(&original_text, def) {
        Ok(m) => m,
        Err(e) => return oc(&def.id, MutationState::Invalid, e, false, false),
    };
    if mutated == original_text {
        return oc(
            &def.id,
            MutationState::Invalid,
            "mutation would not change target bytes".into(),
            false,
            false,
        );
    }
    let restore_original = |target: &Path, orig: &[u8]| -> Result<(), String> {
        std::fs::write(target, orig).map_err(|e| format!("restore failed: {e}"))?;
        let now = std::fs::read(target).map_err(|e| format!("restore check failed: {e}"))?;
        if now == orig {
            Ok(())
        } else {
            Err("restored content differs from original".into())
        }
    };
    if let Err(e) = std::fs::write(&target_path, &mutated) {
        let restored = restore_original(&target_path, &original);
        return oc(
            &def.id,
            MutationState::Error,
            match &restored {
                Ok(()) => format!("could not write mutant: {e}"),
                Err(re) => format!("could not write mutant: {e}; restore also failed: {re}"),
            },
            restored.is_err(),
            false,
        );
    }
    let envs = detector_env(
        run_id,
        &def.id,
        &def.detector_id,
        &target_path,
        mutated.as_bytes(),
        cwd,
    );
    let outcome = run_command_timeout_env(cmd, cwd, timeout, &envs);
    let restore = restore_original(&target_path, &original);
    let (state, detail, ev) = classify(&outcome, def, mode, run_id, &envs);
    match restore {
        Ok(()) => oc(&def.id, state, detail, false, ev),
        Err(e) => oc(
            &def.id,
            MutationState::Error,
            format!("{e}; original outcome: {detail}"),
            true,
            false,
        ),
    }
}

fn detector_env(
    run_id: &str,
    mutation_id: &str,
    detector_id: &str,
    _target_path: &Path,
    mutated: &[u8],
    cwd: &Path,
) -> Vec<(String, String)> {
    let evidence_path = cwd.join(".bdk-mutation-evidence.json");
    vec![
        ("BDK_RUN_ID".into(), run_id.to_string()),
        ("BDK_MUTATION_ID".into(), mutation_id.to_string()),
        ("BDK_DETECTOR_ID".into(), detector_id.to_string()),
        (
            "BDK_EVIDENCE_PATH".into(),
            evidence_path.to_string_lossy().into_owned(),
        ),
        ("BDK_TARGET_SHA256".into(), sha256_hex(mutated)),
    ]
}

fn classify(
    outcome: &RunOutcome,
    def: &MutationDef,
    mode: EvidenceMode,
    run_id: &str,
    envs: &[(String, String)],
) -> (MutationState, String, bool) {
    match outcome {
        RunOutcome::Timeout => (MutationState::Timeout, "detector timed out".into(), false),
        RunOutcome::SpawnError(e) => (MutationState::LaunchFailure, e.clone(), false),
        RunOutcome::Signaled(sig) => (
            MutationState::AbnormalExit,
            format!("detector killed by signal {sig}"),
            false,
        ),
        RunOutcome::ResidualProcesses => (
            MutationState::AbnormalExit,
            "detector left residual descendant processes".into(),
            false,
        ),
        RunOutcome::ResidualInspectionFailed(e) => (
            MutationState::AbnormalExit,
            format!("residual inspection failed: {e}"),
            false,
        ),
        RunOutcome::ExitCode(_) => match mode {
            EvidenceMode::ExitCodeCompat => match outcome {
                RunOutcome::ExitCode(0) => (
                    MutationState::Survived,
                    "detector passed on mutant".into(),
                    false,
                ),
                RunOutcome::ExitCode(code) if def.expected_detector_codes.contains(code) => (
                    MutationState::Detected,
                    format!("detector exit {code} on mutant (compat mode, no evidence)"),
                    false,
                ),
                RunOutcome::ExitCode(code) => (
                    MutationState::Error,
                    format!("unexpected detector exit {code}"),
                    false,
                ),
                _ => unreachable!(),
            },
            EvidenceMode::StrictEvidence => {
                if let RunOutcome::ExitCode(code) = outcome {
                    if *code != 0 && !def.expected_detector_codes.contains(code) {
                        return (
                            MutationState::Error,
                            format!("unexpected detector exit {code} in strict mode"),
                            false,
                        );
                    }
                }
                let evidence_path = envs
                    .iter()
                    .find(|(k, _)| k == "BDK_EVIDENCE_PATH")
                    .map(|(_, v)| PathBuf::from(v));
                let target_digest = envs
                    .iter()
                    .find(|(k, _)| k == "BDK_TARGET_SHA256")
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default();
                match evidence_path {
                    Some(p) => {
                        match read_evidence(&p, run_id, &def.id, &def.detector_id, &target_digest) {
                            Ok(ev) => match ev.verdict.as_str() {
                                "detected" => (
                                    MutationState::Detected,
                                    "strict evidence: detected".into(),
                                    true,
                                ),
                                "survived" => {
                                    // R3-04: survived evidence contradicts a
                                    // nonzero detector exit (expected detection
                                    // code or not) - never trust it as Survived.
                                    if let RunOutcome::ExitCode(c) = outcome {
                                        if *c != 0 {
                                            return (
                                                MutationState::Error,
                                                format!(
                                                    "survived evidence but detector exited {c}"
                                                ),
                                                false,
                                            );
                                        }
                                    }
                                    (
                                        MutationState::Survived,
                                        "strict evidence: survived".into(),
                                        true,
                                    )
                                }
                                "syntax_error" => (
                                    MutationState::SyntaxError,
                                    "strict evidence: syntax error".into(),
                                    true,
                                ),
                                "uncaught_exception" => (
                                    MutationState::UncaughtException,
                                    "strict evidence: uncaught exception".into(),
                                    true,
                                ),
                                other => (
                                    MutationState::InsufficientEvidence,
                                    format!("unknown evidence verdict '{other}'"),
                                    false,
                                ),
                            },
                            Err(e) => (
                                MutationState::InsufficientEvidence,
                                format!("evidence rejected: {e}"),
                                false,
                            ),
                        }
                    }
                    None => (
                        MutationState::InsufficientEvidence,
                        "no evidence path configured".into(),
                        false,
                    ),
                }
            }
        },
    }
}

/// Detector evidence document (strict mode). The detector writes this
/// JSON to `$BDK_EVIDENCE_PATH` after actually running its checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectorEvidence {
    pub verdict: String,
}

pub fn read_evidence(
    path: &Path,
    expected_run: &str,
    expected_mutation: &str,
    expected_detector: &str,
    expected_target_sha256: &str,
) -> Result<DetectorEvidence, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("evidence unreadable: {e}"))?;
    let v: Value =
        serde_json::from_str(&text).map_err(|_| "evidence is not valid JSON".to_string())?;
    let get = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("");
    if v.get("schema_version").and_then(|x| x.as_u64()) != Some(1) {
        return Err("unsupported evidence schema_version".into());
    }
    if get("run_id") != expected_run {
        return Err("evidence run_id mismatch (stale or foreign evidence)".into());
    }
    if get("mutation_id") != expected_mutation {
        return Err("evidence mutation_id mismatch".into());
    }
    if get("detector_id") != expected_detector {
        return Err("evidence detector_id mismatch".into());
    }
    if !get("target_sha256").eq_ignore_ascii_case(expected_target_sha256) {
        return Err("evidence target digest mismatch".into());
    }
    if v.get("completed").and_then(|x| x.as_bool()) != Some(true) {
        return Err("evidence does not prove completion".into());
    }
    let verdict = get("verdict");
    if verdict.is_empty() {
        return Err("evidence verdict missing".into());
    }
    Ok(DetectorEvidence {
        verdict: verdict.to_string(),
    })
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn run_all(
    defs: &[MutationDef],
    cmd: &[String],
    cwd: &Path,
    timeout: Duration,
    mode: EvidenceMode,
    run_id: &str,
) -> Vec<MutationOutcome> {
    let mut outcomes = Vec::new();
    let mut aborted = false;
    for def in defs {
        if aborted {
            outcomes.push(MutationOutcome {
                id: def.id.clone(),
                state: MutationState::Defined,
                detail: "not executed: prior restore failed".into(),
                restore_failed: false,
                evidence_verified: false,
            });
            continue;
        }
        // Freshness: any stale evidence file must not survive into the run.
        let _ = std::fs::remove_file(cwd.join(".bdk-mutation-evidence.json"));
        let o = run_one(def, cmd, cwd, timeout, mode, run_id);
        aborted = o.restore_failed;
        outcomes.push(o);
    }
    outcomes
}

fn new_run_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let nonce = random_hex(16);
    format!(
        "{}-{}-{}-{}",
        std::process::id(),
        nanos,
        nonce,
        COUNTER.with(|c| {
            let v = c.get() + 1;
            c.set(v);
            v
        })
    )
}

fn random_hex(bytes: usize) -> String {
    #[cfg(unix)]
    {
        if bytes == 0 {
            return String::new();
        }
        let mut buf = vec![0u8; bytes];
        if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
            if Read::read_exact(&mut f, &mut buf).is_ok() {
                return buf.iter().map(|b| format!("{b:02x}")).collect();
            }
        }
    }
    // Non-unix fallback: hash of pid+nanos+counter (predictable;
    // documented — unix is the supported strict-evidence platform).
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    sha256_hex(
        format!(
            "{}-{}-{}",
            std::process::id(),
            nanos,
            COUNTER.with(|c| c.get())
        )
        .as_bytes(),
    )[..bytes * 2]
        .to_string()
}

thread_local! {
    static COUNTER: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub fn validate_defs(defs: &[MutationDef]) -> Result<(), String> {
    if defs.is_empty() {
        return Err("no mutation definitions".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    for d in defs {
        if d.id.trim().is_empty() {
            return Err("empty mutation id".into());
        }
        if !seen.insert(d.id.clone()) {
            return Err(format!("duplicate mutation id {}", d.id));
        }
        // Target must not escape via parent components (relative form).
        if d.target
            .as_os_str()
            .to_string_lossy()
            .split(['/', '\\'])
            .any(|c| c == "..")
        {
            return Err(format!("mutation {} target escapes via '..'", d.id));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MutationReport {
    pub outcomes: Vec<MutationOutcome>,
    pub baseline_failed: bool,
    /// True only when the detector was verified against the unmodified
    /// tree in this run (strict evidence when in strict mode).
    pub baseline_verified: bool,
    pub run_id: String,
    /// "strict" or "exit_code_compat" (compat can never pass the gate).
    pub evidence_mode: String,
    /// "isolated" or "direct".
    pub isolation_mode: String,
    pub isolation_violations: usize,
    pub definition_error: Option<String>,
}

impl MutationReport {
    pub fn count(&self, state: MutationState) -> usize {
        self.outcomes.iter().filter(|o| o.state == state).count()
    }
    pub fn defined(&self) -> usize {
        self.outcomes.len()
    }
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
    /// Strict clean gate: strict evidence mode, verified baseline, at
    /// least one definition, unique ids, 1-1 outcomes, every outcome
    /// DETECTED with verified evidence, no restore/isolation failures,
    /// and no intermediate states (DEFINED/APPLIED/EXECUTED included).
    pub fn is_clean_gate(&self) -> bool {
        if self.baseline_failed || !self.baseline_verified || self.definition_error.is_some() {
            return false;
        }
        if self.evidence_mode != "strict"
            || self.isolation_mode != "isolated"
            || self.isolation_violations > 0
        {
            return false;
        }
        if self.outcomes.is_empty() {
            return false;
        }
        let mut ids = std::collections::BTreeSet::new();
        if self.outcomes.iter().any(|o| !ids.insert(o.id.clone())) {
            return false;
        }
        self.outcomes
            .iter()
            .all(|o| o.state == MutationState::Detected && o.evidence_verified && !o.restore_failed)
    }
    pub fn validate_against(&self, defs: &[MutationDef]) -> Result<(), String> {
        validate_defs(defs)?;
        if self.outcomes.len() != defs.len() {
            return Err(format!(
                "outcome count {} != definition count {}",
                self.outcomes.len(),
                defs.len()
            ));
        }
        let def_ids: std::collections::BTreeSet<&str> =
            defs.iter().map(|d| d.id.as_str()).collect();
        let out_ids: std::collections::BTreeSet<&str> =
            self.outcomes.iter().map(|o| o.id.as_str()).collect();
        if def_ids != out_ids {
            return Err("outcome ids do not match definition ids 1-1".into());
        }
        Ok(())
    }
    pub fn to_json(&self) -> Value {
        json!({
            "schema": "biosdevkit-mutation-report-v1",
            "schema_version": 1,
            "run_id": self.run_id,
            "evidence_mode": self.evidence_mode,
            "isolation_mode": self.isolation_mode,
            "isolation_violations": self.isolation_violations,
            "definition_error": self.definition_error,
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
                "SYNTAX_ERROR": self.count(MutationState::SyntaxError),
                "UNCAUGHT_EXCEPTION": self.count(MutationState::UncaughtException),
                "LAUNCH_FAILURE": self.count(MutationState::LaunchFailure),
                "ABNORMAL_EXIT": self.count(MutationState::AbnormalExit),
                "INSUFFICIENT_EVIDENCE": self.count(MutationState::InsufficientEvidence),
                "DEFINED": self.count(MutationState::Defined),
            },
            "detection_rate": self.detection_rate(),
            "clean_gate": self.is_clean_gate(),
            "outcomes": self.outcomes.iter().map(|o| o.to_json()).collect::<Vec<_>>(),
        })
    }
}

fn defined_outcomes(defs: &[MutationDef], detail: &str) -> Vec<MutationOutcome> {
    defs.iter()
        .map(|d| MutationOutcome {
            id: d.id.clone(),
            state: MutationState::Defined,
            detail: detail.to_string(),
            restore_failed: false,
            evidence_verified: false,
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn report_from(
    outcomes: Vec<MutationOutcome>,
    baseline_failed: bool,
    baseline_verified: bool,
    run_id: &str,
    mode: EvidenceMode,
    isolation: &str,
    isolation_violations: usize,
    definition_error: Option<String>,
) -> MutationReport {
    MutationReport {
        outcomes,
        baseline_failed,
        baseline_verified,
        run_id: run_id.to_string(),
        evidence_mode: mode.as_str().to_string(),
        isolation_mode: isolation.to_string(),
        isolation_violations,
        definition_error,
    }
}

/// Copy a tree without following symlinks (isolation boundary).
/// Symlinks and special files abort the copy as an isolation violation.
fn copy_tree(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| format!("copy mkdir: {e}"))?;
    for entry in std::fs::read_dir(src).map_err(|e| format!("copy readdir: {e}"))? {
        let entry = entry.map_err(|e| format!("copy entry: {e}"))?;
        let name = entry.file_name();
        if name == ".git" || name == "target" || name == ".bdk-mutation-evidence.json" {
            continue;
        }
        let from = entry.path();
        let ft = std::fs::symlink_metadata(&from).map_err(|e| format!("copy stat: {e}"))?;
        let to = dst.join(&name);
        if ft.file_type().is_symlink() {
            return Err(format!("symlink in isolated tree: {}", from.display()));
        } else if ft.is_dir() {
            copy_tree(&from, &to)?;
        } else if ft.is_file() {
            std::fs::copy(&from, &to).map_err(|e| format!("copy file: {e}"))?;
        } else {
            return Err(format!("special file in isolated tree: {}", from.display()));
        }
    }
    Ok(())
}

fn temp_copy_root(tag: &str) -> PathBuf {
    let tag: String = tag
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(32)
        .collect();
    std::env::temp_dir().join(format!(
        "bdk-mut-iso-{}-{}-{}",
        tag,
        std::process::id(),
        new_run_id().replace('-', "_")
    ))
}

/// Direct in-place mode with a persistent journal (opt-in only).
/// A leftover journal from a crashed run blocks subsequent runs.
const JOURNAL_NAME: &str = ".bdk-mutation-journal";

fn run_direct(
    defs: &[MutationDef],
    cmd: &[String],
    cwd: &Path,
    timeout: Duration,
    mode: EvidenceMode,
    run_id: &str,
    baseline_first: bool,
) -> MutationReport {
    let journal = cwd.join(JOURNAL_NAME);
    if journal.exists() {
        return report_from(
            defined_outcomes(
                defs,
                "not executed: leftover mutation journal (recover manually)",
            ),
            false,
            false,
            run_id,
            mode,
            "direct",
            1,
            Some("leftover mutation journal".into()),
        );
    }
    if let Err(e) = std::fs::write(&journal, format!("run={run_id}\n")) {
        return report_from(
            defined_outcomes(defs, "not executed: mutation journal could not be written"),
            false,
            false,
            run_id,
            mode,
            "direct",
            1,
            Some(format!("journal write failed: {e}")),
        );
    }
    let mut baseline_verified = false;
    let baseline_failed = if baseline_first {
        let ok = run_baseline_mode(cmd, cwd, timeout, mode, run_id);
        baseline_verified = ok;
        !ok
    } else {
        false
    };
    if baseline_failed {
        let _ = std::fs::remove_file(&journal);
        return report_from(
            defined_outcomes(defs, "not executed: baseline failed"),
            true,
            false,
            run_id,
            mode,
            "direct",
            0,
            None,
        );
    }
    let outcomes = run_all(defs, cmd, cwd, timeout, mode, run_id);
    let restore_failed_any = outcomes.iter().any(|o| o.restore_failed);
    if !restore_failed_any {
        let _ = std::fs::remove_file(&journal);
    }
    report_from(
        outcomes,
        false,
        baseline_verified,
        run_id,
        mode,
        "direct",
        0,
        None,
    )
}

fn run_isolated(
    defs: &[MutationDef],
    cmd: &[String],
    work_root: &Path,
    timeout: Duration,
    mode: EvidenceMode,
    run_id: &str,
    baseline_first: bool,
) -> MutationReport {
    let mut isolation_violations = 0usize;
    // Baseline in a pristine copy.
    if baseline_first {
        let copy = temp_copy_root("base");
        let ok = match copy_tree(work_root, &copy) {
            Ok(()) => {
                let _ = std::fs::remove_file(copy.join(".bdk-mutation-evidence.json"));
                let envs = detector_env(run_id, "baseline", "detector", work_root, b"", &copy);
                let outcome = run_command_timeout_env(cmd, &copy, timeout, &envs);
                let passed = match mode {
                    EvidenceMode::StrictEvidence => {
                        matches!(outcome, RunOutcome::ExitCode(0))
                            && read_evidence(
                                &copy.join(".bdk-mutation-evidence.json"),
                                run_id,
                                "baseline",
                                "detector",
                                &sha256_hex(b""),
                            )
                            .map(|ev| ev.verdict == "survived")
                            .unwrap_or(false)
                    }
                    EvidenceMode::ExitCodeCompat => matches!(outcome, RunOutcome::ExitCode(0)),
                };
                let _ = std::fs::remove_dir_all(&copy);
                passed
            }
            Err(_) => {
                isolation_violations += 1;
                false
            }
        };
        if !ok {
            return report_from(
                defined_outcomes(defs, "not executed: baseline failed"),
                true,
                false,
                run_id,
                mode,
                "isolated",
                isolation_violations,
                None,
            );
        }
    }
    let mut outcomes = Vec::new();
    let mut aborted = false;
    for def in defs {
        if aborted {
            outcomes.push(MutationOutcome {
                id: def.id.clone(),
                state: MutationState::Defined,
                detail: "not executed: prior isolation/restore failure".into(),
                restore_failed: false,
                evidence_verified: false,
            });
            continue;
        }
        if def.target.is_absolute() {
            isolation_violations += 1;
            aborted = true;
            outcomes.push(MutationOutcome {
                id: def.id.clone(),
                state: MutationState::Invalid,
                detail:
                    "absolute target not allowed in isolated mode; use a work-root-relative path"
                        .into(),
                restore_failed: false,
                evidence_verified: false,
            });
            continue;
        }
        let copy = temp_copy_root(&def.id);
        if copy.symlink_metadata().is_ok() {
            isolation_violations += 1;
            aborted = true;
            outcomes.push(MutationOutcome {
                id: def.id.clone(),
                state: MutationState::Error,
                detail: "isolated copy root already exists (possible pre-planted path); refusing"
                    .into(),
                restore_failed: false,
                evidence_verified: false,
            });
            continue;
        }
        match copy_tree(work_root, &copy) {
            Ok(()) => {
                let o = run_one(def, cmd, &copy, timeout, mode, run_id);
                // Original tree must be untouched apart from cases where
                // the caller deliberately passed work_root == copy root.
                let _ = std::fs::remove_dir_all(&copy);
                if o.restore_failed {
                    isolation_violations += 1;
                    aborted = true;
                }
                outcomes.push(o);
            }
            Err(e) => {
                isolation_violations += 1;
                aborted = true;
                outcomes.push(MutationOutcome {
                    id: def.id.clone(),
                    state: MutationState::Error,
                    detail: format!("isolation copy failed: {e}"),
                    restore_failed: false,
                    evidence_verified: false,
                });
            }
        }
    }
    report_from(
        outcomes,
        false,
        baseline_first,
        run_id,
        mode,
        "isolated",
        isolation_violations,
        None,
    )
}

fn run_baseline_mode(
    cmd: &[String],
    cwd: &Path,
    timeout: Duration,
    mode: EvidenceMode,
    run_id: &str,
) -> bool {
    let _ = std::fs::remove_file(cwd.join(".bdk-mutation-evidence.json"));
    let envs = detector_env(run_id, "baseline", "detector", cwd, b"", cwd);
    let outcome = run_command_timeout_env(cmd, cwd, timeout, &envs);
    match mode {
        EvidenceMode::ExitCodeCompat => matches!(outcome, RunOutcome::ExitCode(0)),
        EvidenceMode::StrictEvidence => {
            matches!(outcome, RunOutcome::ExitCode(0))
                && read_evidence(
                    &cwd.join(".bdk-mutation-evidence.json"),
                    run_id,
                    "baseline",
                    "detector",
                    &sha256_hex(b""),
                )
                .map(|ev| ev.verdict == "survived")
                .unwrap_or(false)
        }
    }
}

/// Legacy baseline helper (exit-code semantics, compat mode only).
pub fn run_baseline(cmd: &[String], cwd: &Path, timeout: Duration) -> bool {
    matches!(
        run_command_timeout(cmd, cwd, timeout),
        RunOutcome::ExitCode(0)
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceMode {
    /// Detector must emit bound evidence JSON; only mode that can pass
    /// the strict clean gate.
    StrictEvidence,
    /// Legacy exit-code classification (never a strict gate success).
    ExitCodeCompat,
}

impl EvidenceMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            EvidenceMode::StrictEvidence => "strict",
            EvidenceMode::ExitCodeCompat => "exit_code_compat",
        }
    }
}

/// Standard entry point: isolated copies, strict evidence, verified
/// baseline. This is the only path whose clean gate is meaningful.
pub fn run_mutations_strict(
    defs: &[MutationDef],
    cmd: &[String],
    work_root: &Path,
    timeout: Duration,
) -> MutationReport {
    let run_id = new_run_id();
    if let Err(e) = validate_defs(defs) {
        return report_from(
            defined_outcomes(defs, &e),
            false,
            false,
            &run_id,
            EvidenceMode::StrictEvidence,
            "isolated",
            0,
            Some(e),
        );
    }
    run_isolated(
        defs,
        cmd,
        work_root,
        timeout,
        EvidenceMode::StrictEvidence,
        &run_id,
        true,
    )
}

/// Strict evidence, direct in-place mutation with journal (opt-in).
pub fn run_mutations_strict_direct(
    defs: &[MutationDef],
    cmd: &[String],
    cwd: &Path,
    timeout: Duration,
) -> MutationReport {
    let run_id = new_run_id();
    if let Err(e) = validate_defs(defs) {
        return report_from(
            defined_outcomes(defs, &e),
            false,
            false,
            &run_id,
            EvidenceMode::StrictEvidence,
            "direct",
            0,
            Some(e),
        );
    }
    run_direct(
        defs,
        cmd,
        cwd,
        timeout,
        EvidenceMode::StrictEvidence,
        &run_id,
        true,
    )
}

/// Compat entry point (exit-code classification, direct in-place).
/// Reports evidence_mode="exit_code_compat" and can never pass the
/// strict clean gate. Retained for harness migration only.
pub fn run_mutations_with_baseline(
    defs: &[MutationDef],
    cmd: &[String],
    cwd: &Path,
    timeout: Duration,
) -> MutationReport {
    let run_id = new_run_id();
    if let Err(e) = validate_defs(defs) {
        return report_from(
            defined_outcomes(defs, &e),
            false,
            false,
            &run_id,
            EvidenceMode::ExitCodeCompat,
            "direct",
            0,
            Some(e),
        );
    }
    run_direct(
        defs,
        cmd,
        cwd,
        timeout,
        EVIDENCE_CODE_COMPAT_MARKER,
        &run_id,
        true,
    )
}

const EVIDENCE_CODE_COMPAT_MARKER: EvidenceMode = EvidenceMode::ExitCodeCompat;

/// Compat, no baseline. baseline_verified is always false.
pub fn run_mutations(
    defs: &[MutationDef],
    cmd: &[String],
    cwd: &Path,
    timeout: Duration,
) -> MutationReport {
    let run_id = new_run_id();
    if let Err(e) = validate_defs(defs) {
        return report_from(
            defined_outcomes(defs, &e),
            false,
            false,
            &run_id,
            EvidenceMode::ExitCodeCompat,
            "direct",
            0,
            Some(e),
        );
    }
    run_direct(
        defs,
        cmd,
        cwd,
        timeout,
        EvidenceMode::ExitCodeCompat,
        &run_id,
        false,
    )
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
        // Unix: signal death => ABNORMAL_EXIT. Windows sh has no
        // signal exit; the process exits nonzero via its own path,
        // which classifies as ERROR. Either way: never DETECTED.
        assert!(matches!(
            r.outcomes[0].state,
            MutationState::AbnormalExit | MutationState::Error
        ));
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

    fn strict_wrapper(verdict: &str) -> Vec<String> {
        // Detector wrapper: runs a trivial check then emits bound evidence.
        let script = format!(
            "python3 -c \"import json,os,hashlib,subprocess,sys;              ev={{'schema_version':1,'run_id':os.environ['BDK_RUN_ID'],             'mutation_id':os.environ['BDK_MUTATION_ID'],             'detector_id':os.environ.get('BDK_DETECTOR_ID','detector'),             'target_sha256':os.environ.get('BDK_TARGET_SHA256',''),             'verdict':('survived' if os.environ['BDK_MUTATION_ID']=='baseline' else '{verdict}'),'completed':True}};              open(os.environ['BDK_EVIDENCE_PATH'],'w').write(json.dumps(ev))\""
        );
        sh(&script)
    }

    #[test]
    fn strict_detected_requires_bound_evidence() {
        let dir = tmpdir("strict");
        let target = dir.join("src.txt");
        fs::write(&target, "AA").unwrap();
        let def = MutationDef::new("m1", PathBuf::from("src.txt"), "AA", "Z");
        let r = run_mutations_strict(
            &[def],
            &strict_wrapper("detected"),
            &dir,
            Duration::from_secs(10),
        );
        assert_eq!(r.outcomes[0].state, MutationState::Detected, "{r:?}");
        assert!(r.outcomes[0].evidence_verified);
        assert!(r.is_clean_gate(), "{:?}", r.to_json());
        // original untouched by isolated mode
        assert_eq!(fs::read_to_string(&target).unwrap(), "AA");
        let _ = fs::remove_dir_all(&dir);
    }

    fn wrapper_file(dir: &Path, mutant_mode: &str) -> Vec<String> {
        // mutant_mode: "evidence" | "none" | "stale"
        let py = format!(
            "import json,os,sys\nmode='{mutant_mode}'\nmid=os.environ['BDK_MUTATION_ID']\nev={{'schema_version':1,'run_id':os.environ['BDK_RUN_ID'],'mutation_id':mid,'detector_id':os.environ.get('BDK_DETECTOR_ID','detector'),'target_sha256':os.environ.get('BDK_TARGET_SHA256',''),'verdict':'survived' if mid=='baseline' else 'detected','completed':True}}\nif mid!='baseline' and mode=='none': sys.exit(1)\nif mid!='baseline' and mode=='stale': ev['run_id']='stale-run'\nopen(os.environ['BDK_EVIDENCE_PATH'],'w').write(json.dumps(ev))\n"
        );
        let path = dir.join("wrapper.py");
        fs::write(&path, py).unwrap();
        vec!["python3".into(), path.to_string_lossy().into_owned()]
    }

    #[test]
    fn strict_missing_evidence_is_insufficient_not_detected() {
        let dir = tmpdir("strict2");
        fs::write(dir.join("src.txt"), "AA").unwrap();
        let def = MutationDef::new("m1", PathBuf::from("src.txt"), "AA", "Z");
        let r = run_mutations_strict(
            &[def],
            &wrapper_file(&dir, "none"),
            &dir,
            Duration::from_secs(10),
        );
        assert_eq!(
            r.outcomes[0].state,
            MutationState::InsufficientEvidence,
            "{r:?}"
        );
        assert!(!r.is_clean_gate());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn strict_stale_evidence_rejected_and_gate_needs_verification() {
        let dir = tmpdir("strict3");
        fs::write(dir.join("src.txt"), "AA").unwrap();
        // pre-seed stale evidence with wrong run id handled by wrapper overwrite? use exit-code wrapper that writes wrong run
        let def = MutationDef::new("m1", PathBuf::from("src.txt"), "AA", "Z");
        let r = run_mutations_strict(
            &[def],
            &wrapper_file(&dir, "stale"),
            &dir,
            Duration::from_secs(10),
        );
        assert_eq!(r.outcomes[0].state, MutationState::InsufficientEvidence);
        assert!(!r.is_clean_gate());
        // compat mode can never pass strict gate even when detected
        let def2 = MutationDef::new("m2", dir.join("src.txt"), "AA", "Z");
        // baseline for compat direct run uses exit1 detector -> baseline fails; use true-baseline trick: detector exits 1 only on mutant is impossible here, so just check mode flag on a direct run
        let r2 = run_mutations(&[def2], &sh("exit 1"), &dir, Duration::from_secs(5));
        assert_eq!(r2.evidence_mode, "exit_code_compat");
        assert!(!r2.is_clean_gate());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn strict_unexpected_exit_code_is_error_even_with_evidence() {
        let dir = tmpdir("strict7");
        fs::write(dir.join("src.txt"), "AA").unwrap();
        let def = MutationDef::new("m1", PathBuf::from("src.txt"), "AA", "Z");
        // wrapper: baseline ok (exit 0 + baseline evidence), mutant writes
        // bound evidence then exits 7
        let py = "import json,os,sys\nmid=os.environ['BDK_MUTATION_ID']\nev={'schema_version':1,'run_id':os.environ['BDK_RUN_ID'],'mutation_id':mid,'detector_id':'detector','target_sha256':os.environ['BDK_TARGET_SHA256'],'verdict':'survived' if mid=='baseline' else 'detected','completed':True}\nopen(os.environ['BDK_EVIDENCE_PATH'],'w').write(json.dumps(ev))\nsys.exit(0 if mid=='baseline' else 7)\n";
        let wp = dir.join("w7.py");
        fs::write(&wp, py).unwrap();
        let cmd = vec!["python3".into(), wp.to_string_lossy().into_owned()];
        let r = run_mutations_strict(&[def], &cmd, &dir, Duration::from_secs(10));
        assert_eq!(r.outcomes[0].state, MutationState::Error, "{r:?}");
        assert!(!r.is_clean_gate());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn isolated_mode_rejects_absolute_targets() {
        let dir = tmpdir("strictabs");
        let target = dir.join("src.txt");
        fs::write(&target, "AA").unwrap();
        let def = MutationDef::new("m1", target.clone(), "AA", "Z");
        let r = run_mutations_strict(
            &[def],
            &strict_wrapper("detected"),
            &dir,
            Duration::from_secs(10),
        );
        // baseline copies fine; mutant rejected without touching original
        assert_eq!(r.outcomes[0].state, MutationState::Invalid, "{r:?}");
        assert_eq!(fs::read_to_string(&target).unwrap(), "AA");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn journal_failure_blocks_direct_run() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = tmpdir("journal");
            let target = dir.join("src.txt");
            fs::write(&target, "AA").unwrap();
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
            let def = MutationDef::new("j1", target.clone(), "AA", "Z");
            let r =
                run_mutations_with_baseline(&[def], &sh("exit 1"), &dir, Duration::from_secs(5));
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
            assert!(r.definition_error.is_some(), "{r:?}");
            assert_eq!(r.outcomes[0].state, MutationState::Defined);
            assert_eq!(fs::read_to_string(&target).unwrap(), "AA");
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn direct_strict_never_passes_clean_gate() {
        let dir = tmpdir("directgate");
        fs::write(dir.join("src.txt"), "AA").unwrap();
        let def = MutationDef::new("m1", dir.join("src.txt"), "AA", "Z");
        let r = run_mutations_strict_direct(
            &[def],
            &strict_wrapper("detected"),
            &dir,
            Duration::from_secs(10),
        );
        assert_eq!(r.outcomes[0].state, MutationState::Detected, "{r:?}");
        assert!(!r.is_clean_gate());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn noop_mutation_is_invalid() {
        // R3-05: find==replace can never be a real mutation.
        let def = MutationDef::new("noop", "f", "AA", "AA");
        assert!(apply_mutation("AA", &def).unwrap_err().contains("differ"));
        let dir = tmpdir("noop");
        fs::write(dir.join("src.txt"), "AA").unwrap();
        let def = MutationDef::new("noop", "src.txt", "AA", "AA");
        let r = run_mutations(&[def], &sh("exit 1"), &dir, Duration::from_secs(5));
        assert_eq!(r.outcomes[0].state, MutationState::Invalid, "{r:?}");
        assert_eq!(fs::read_to_string(dir.join("src.txt")).unwrap(), "AA");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn residual_inspection_failure_is_fail_closed() {
        // R3-06: inspection failure must not classify as Detected.
        let def = MutationDef::new("m1", "f", "a", "b");
        let (state, _, ev) = classify(
            &RunOutcome::ResidualInspectionFailed("ps exited with exit status: 1".into()),
            &def,
            EvidenceMode::StrictEvidence,
            "run",
            &[],
        );
        assert_eq!(state, MutationState::AbnormalExit);
        assert!(!ev);
    }

    #[test]
    #[cfg(unix)]
    fn proc_inspection_failure_is_not_no_residual() {
        // R4: non-ENOENT stat failure during /proc scan must be an
        // inspection failure (Err), not an absence of residual processes.
        let dir = tmpdir("procstat");
        let fake_proc = dir.join("proc");
        // EISDIR on stat read: a non-ENOENT per-process inspection failure.
        fs::create_dir_all(fake_proc.join("4242").join("stat")).unwrap();
        let err = group_alive_in_proc(&fake_proc, 9999).unwrap_err();
        let def = MutationDef::new("m1", "f", "a", "b");
        let (state, _, ev) = classify(
            &RunOutcome::ResidualInspectionFailed(err),
            &def,
            EvidenceMode::StrictEvidence,
            "run",
            &[],
        );
        assert_eq!(state, MutationState::AbnormalExit);
        assert!(!ev);
        // Normal exit race (ENOENT) is tolerated as no residual.
        fs::remove_dir_all(fake_proc.join("4242")).unwrap();
        fs::create_dir_all(fake_proc.join("4243")).unwrap();
        assert!(!group_alive_in_proc(&fake_proc, 9999).unwrap());
        // A real residual group member is still detected.
        fs::write(
            fake_proc.join("4243").join("stat"),
            "4243 (x) S 1 9999 9999 0 -1\n",
        )
        .unwrap();
        assert!(group_alive_in_proc(&fake_proc, 9999).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn malformed_proc_stat_is_fail_closed() {
        // CR-BDK-R4-03: malformed /proc/<pid>/stat is an inspection
        // failure, never evidence of "no residual processes".
        let dir = tmpdir("procmalformed");
        let fake_proc = dir.join("proc");
        fs::create_dir_all(fake_proc.join("4244")).unwrap();
        fs::write(fake_proc.join("4244").join("stat"), "not a valid stat\n").unwrap();
        let err = group_alive_in_proc(&fake_proc, 9999).unwrap_err();
        assert!(err.contains("4244"), "{err}");
        assert!(err.contains("malformed"), "{err}");
        let def = MutationDef::new("m1", "f", "a", "b");
        let (state, detail, ev) = classify(
            &RunOutcome::ResidualInspectionFailed(err),
            &def,
            EvidenceMode::StrictEvidence,
            "run",
            &[],
        );
        assert_eq!(state, MutationState::AbnormalExit);
        assert!(detail.contains("residual inspection failed"));
        assert!(!ev);
        // Other malformed shapes: missing ')', too few fields, bad ppid/pgrp.
        for bad in [
            "4244 (x S 1 9999\n",
            "4244 (x) S 1\n",
            "4244 (x) S abc 9999\n",
            "4244 (x) S 1 abc\n",
            "4244 (x) bogus 1 9999\n",
        ] {
            fs::write(fake_proc.join("4244").join("stat"), bad).unwrap();
            assert!(
                group_alive_in_proc(&fake_proc, 9999).is_err(),
                "accepted malformed stat: {bad}"
            );
        }
        // Valid stat with nonmatching pgrp still reports no residual.
        fs::write(
            fake_proc.join("4244").join("stat"),
            "4244 (x) S 1 1234 1234 0 -1\n",
        )
        .unwrap();
        assert!(!group_alive_in_proc(&fake_proc, 9999).unwrap());
        // Valid stat with matching pgrp still detects residual.
        fs::write(
            fake_proc.join("4244").join("stat"),
            "4244 (x) S 1 9999 9999 0 -1\n",
        )
        .unwrap();
        assert!(group_alive_in_proc(&fake_proc, 9999).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn survived_evidence_with_nonzero_exit_is_error() {
        // R3-04: 'survived' evidence + expected detection exit code (1)
        // is contradictory; must not be trusted as Survived.
        let dir = tmpdir("survcontra");
        fs::write(dir.join("src.txt"), "AA").unwrap();
        let def = MutationDef::new("m1", PathBuf::from("src.txt"), "AA", "Z");
        let py = "import json,os,sys\nmid=os.environ['BDK_MUTATION_ID']\nev={'schema_version':1,'run_id':os.environ['BDK_RUN_ID'],'mutation_id':mid,'detector_id':'detector','target_sha256':os.environ['BDK_TARGET_SHA256'],'verdict':'survived','completed':True}\nopen(os.environ['BDK_EVIDENCE_PATH'],'w').write(json.dumps(ev))\nsys.exit(0 if mid=='baseline' else 1)\n";
        let wp = dir.join("ws.py");
        fs::write(&wp, py).unwrap();
        let cmd = vec!["python3".into(), wp.to_string_lossy().into_owned()];
        let r = run_mutations_strict(&[def], &cmd, &dir, Duration::from_secs(10));
        assert_eq!(r.outcomes[0].state, MutationState::Error, "{r:?}");
        assert!(!r.is_clean_gate());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_ids_fail_validation() {
        let d1 = MutationDef::new("dup", "f", "a", "b");
        let d2 = MutationDef::new("dup", "f", "a", "b");
        assert!(validate_defs(&[d1, d2]).unwrap_err().contains("duplicate"));
        assert!(validate_defs(&[]).is_err());
    }
}
