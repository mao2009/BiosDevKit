//! Minimal project bootstrap: static template materialization, manifest
//! validation, and a read-only doctor.

use std::fs;
use std::path::{Path, PathBuf};

pub const MANIFEST_FILE: &str = "project.json";

const TEMPLATE_FILES: &[(&str, &str)] = &[
    (
        "README.md",
        include_str!("../templates/bootstrap/README.md"),
    ),
    (
        "CONTRIBUTING.md",
        include_str!("../templates/bootstrap/CONTRIBUTING.md"),
    ),
    (
        "AGENTS.md",
        include_str!("../templates/bootstrap/AGENTS.md"),
    ),
    (
        "project.json",
        include_str!("../templates/bootstrap/project.json"),
    ),
    ("Makefile", include_str!("../templates/bootstrap/Makefile")),
    (
        "docs/README.md",
        include_str!("../templates/bootstrap/docs/README.md"),
    ),
    (
        "tools/README.md",
        include_str!("../templates/bootstrap/tools/README.md"),
    ),
    (
        "tests/host/test_synthetic.sh",
        include_str!("../templates/bootstrap/tests/host/test_synthetic.sh"),
    ),
    (
        "tests/fixtures/synthetic.json",
        include_str!("../templates/bootstrap/tests/fixtures/synthetic.json"),
    ),
    (
        ".github/workflows/ci.yml",
        include_str!("../templates/bootstrap/.github/workflows/ci.yml"),
    ),
];

const REQUIRED_FILES: &[&str] = &[
    "README.md",
    "CONTRIBUTING.md",
    "AGENTS.md",
    "project.json",
    "Makefile",
    "docs/README.md",
    "tools/README.md",
    "tests/host/test_synthetic.sh",
    "tests/fixtures/synthetic.json",
    ".github/workflows/ci.yml",
];

pub fn init(target: &Path) -> Result<Vec<String>, String> {
    if target.exists() {
        if !target.is_dir() {
            return Err(format!("target is not a directory: {}", target.display()));
        }
    } else {
        fs::create_dir_all(target)
            .map_err(|e| format!("creating target {}: {e}", target.display()))?;
    }

    let is_empty = fs::read_dir(target)
        .map_err(|e| format!("reading target {}: {e}", target.display()))?
        .next()
        .is_none();
    if !is_empty {
        // Idempotent re-run: a target that already holds exactly this template
        // is a no-op. Anything else is a collision and is refused.
        for (rel, content) in TEMPLATE_FILES {
            match fs::read_to_string(target.join(rel)) {
                Ok(existing) if existing == *content => {}
                _ => {
                    return Err(format!(
                        "target is not empty and not an initialized project: {}",
                        target.display()
                    ))
                }
            }
        }
        return Ok(Vec::new());
    }

    // Never overwrite: check every destination first.
    for (rel, _) in TEMPLATE_FILES {
        let dest = target.join(rel);
        if dest.exists() {
            return Err(format!("collision: {rel} already exists"));
        }
    }

    let mut written: Vec<PathBuf> = Vec::new();
    for (rel, content) in TEMPLATE_FILES {
        let dest = target.join(rel);
        if let Some(parent) = dest.parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                rollback(&written, target);
                return Err(format!("creating {}: {e}", parent.display()));
            }
        }
        if let Err(e) = fs::write(&dest, content) {
            // A partially written file is not in `written` yet.
            let _ = fs::remove_file(&dest);
            rollback(&written, target);
            return Err(format!("writing {}: {e}", dest.display()));
        }
        written.push(dest);
    }
    Ok(TEMPLATE_FILES
        .iter()
        .map(|(rel, _)| (*rel).to_string())
        .collect())
}

/// Undo a partial materialization so the target can be retried.
fn rollback(written: &[PathBuf], target: &Path) {
    for path in written.iter().rev() {
        let _ = fs::remove_file(path);
    }
    remove_empty_dirs(target);
}

fn remove_empty_dirs(root: &Path) {
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                remove_empty_dirs(&path);
                let _ = fs::remove_dir(&path);
            }
        }
    }
}

pub fn validate_manifest(document: &serde_json::Value) -> Result<(), String> {
    let obj = document
        .as_object()
        .ok_or_else(|| "manifest must be an object".to_string())?;

    if obj.get("schema_version").and_then(|v| v.as_u64()) != Some(1) {
        return Err("unsupported schema_version".into());
    }

    const ALLOWED: &[&str] = &[
        "schema_version",
        "platform",
        "host_packages",
        "tool_pins",
        "commands",
    ];
    for name in obj.keys() {
        if !ALLOWED.contains(&name.as_str()) {
            return Err(format!("manifest: unknown field {name}"));
        }
    }

    let platform = obj
        .get("platform")
        .and_then(|v| v.as_str())
        .ok_or("missing platform")?;
    if platform.is_empty() {
        return Err("empty platform".into());
    }

    // host_packages: array of nonempty strings
    if let Some(v) = obj.get("host_packages") {
        let arr = v.as_array().ok_or("host_packages must be array")?;
        for (i, item) in arr.iter().enumerate() {
            let s = item
                .as_str()
                .ok_or(format!("host_packages[{i}] must be string"))?;
            if s.is_empty() {
                return Err(format!("host_packages[{i}] must be nonempty"));
            }
        }
    } else {
        return Err("missing host_packages".into());
    }

    // tool_pins: object string->string
    if let Some(v) = obj.get("tool_pins") {
        let map = v.as_object().ok_or("tool_pins must be object")?;
        for (k, val) in map {
            if k.is_empty() {
                return Err("tool_pins key must be nonempty".into());
            }
            let s = val
                .as_str()
                .ok_or(format!("tool_pins.{k} must be string"))?;
            if s.is_empty() {
                return Err(format!("tool_pins.{k} must be nonempty"));
            }
        }
    } else {
        return Err("missing tool_pins".into());
    }

    // commands: object string->string
    if let Some(v) = obj.get("commands") {
        let map = v.as_object().ok_or("commands must be object")?;
        for (k, val) in map {
            if k.is_empty() {
                return Err("commands key must be nonempty".into());
            }
            let s = val.as_str().ok_or(format!("commands.{k} must be string"))?;
            if s.is_empty() {
                return Err(format!("commands.{k} must be nonempty"));
            }
        }
    } else {
        return Err("missing commands".into());
    }

    Ok(())
}

#[derive(Debug, Clone)]
pub struct DoctorReport {
    pub code: i32,
    pub messages: Vec<String>,
}

pub fn doctor(target: &Path) -> DoctorReport {
    let mut messages: Vec<String> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let mut unsupported = false;

    // Manifest
    let manifest_path = target.join(MANIFEST_FILE);
    if !manifest_path.exists() {
        missing.push(format!("missing {}", MANIFEST_FILE));
    } else {
        match fs::read_to_string(&manifest_path) {
            Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
                Ok(val) => {
                    if let Err(e) = validate_manifest(&val) {
                        unsupported = true;
                        messages.push(format!("manifest invalid: {e}"));
                    }
                }
                Err(e) => {
                    unsupported = true;
                    messages.push(format!("manifest malformed: {e}"));
                }
            },
            Err(e) => {
                missing.push(format!("cannot read {}: {e}", MANIFEST_FILE));
            }
        }
    }

    for rel in REQUIRED_FILES.iter().filter(|rel| **rel != MANIFEST_FILE) {
        if !target.join(rel).exists() {
            missing.push(format!("missing {rel}"));
        }
    }

    for m in &missing {
        messages.push(m.clone());
    }

    let code = if unsupported {
        2
    } else if !missing.is_empty() {
        1
    } else {
        0
    };

    if code == 0 {
        messages.push("doctor: ok".to_string());
    }

    DoctorReport { code, messages }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!("bdk-{label}-{nanos}"));
        let _ = fs::remove_dir_all(&p);
        p
    }

    #[test]
    fn init_creates_template() {
        let t = temp_dir("init");
        let written = init(&t).unwrap();
        assert_eq!(written.len(), TEMPLATE_FILES.len());
        for rel in REQUIRED_FILES {
            assert!(t.join(rel).exists(), "missing {rel}");
        }
        // manifest validates
        let text = fs::read_to_string(t.join(MANIFEST_FILE)).unwrap();
        let val: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(validate_manifest(&val).is_ok());
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn init_refuses_nonempty() {
        let t = temp_dir("nonempty");
        fs::create_dir_all(&t).unwrap();
        fs::write(t.join("existing.txt"), "x").unwrap();
        assert!(init(&t).is_err());
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn init_is_idempotent() {
        let t = temp_dir("idempotent");
        assert_eq!(init(&t).unwrap().len(), TEMPLATE_FILES.len());
        // Second run on an initialized target is a no-op.
        assert!(init(&t).unwrap().is_empty());
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn init_refuses_conflicting_content() {
        let t = temp_dir("conflict");
        init(&t).unwrap();
        fs::write(t.join("README.md"), "locally edited").unwrap();
        assert!(init(&t).is_err());
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn init_refuses_non_directory_target() {
        let t = temp_dir("filetarget");
        fs::write(&t, "x").unwrap();
        assert!(init(&t).is_err());
        let _ = fs::remove_file(&t);
    }

    #[test]
    fn template_workflow_is_read_only_and_pinned() {
        // A Windows checkout may materialize the template with CRLF.
        let wf =
            include_str!("../templates/bootstrap/.github/workflows/ci.yml").replace("\r\n", "\n");
        assert!(wf.contains("permissions:\n  contents: read"), "{wf}");
        for line in wf
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with("- uses:"))
        {
            let reference = line
                .split('@')
                .nth(1)
                .unwrap_or("")
                .split_whitespace()
                .next()
                .unwrap_or("");
            assert_eq!(reference.len(), 40, "action is not SHA-pinned: {line}");
            assert!(
                reference.chars().all(|c| c.is_ascii_hexdigit()),
                "action ref is not a commit SHA: {line}"
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn generated_skeleton_passes_host_tests() {
        let t = temp_dir("skeleton");
        init(&t).unwrap();
        let out = std::process::Command::new("sh")
            .arg("tests/host/test_synthetic.sh")
            .current_dir(&t)
            .output()
            .expect("running generated host test");
        assert!(
            out.status.success(),
            "stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn rollback_removes_partial_template() {
        let t = temp_dir("rollback");
        fs::create_dir_all(t.join(".github/workflows")).unwrap();
        fs::write(t.join(".github/workflows/ci.yml"), "x").unwrap();
        fs::write(t.join("README.md"), "x").unwrap();
        let written = vec![t.join(".github/workflows/ci.yml"), t.join("README.md")];
        rollback(&written, &t);
        assert!(
            fs::read_dir(&t).unwrap().next().is_none(),
            "target not recovered"
        );
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn manifest_rejects_unknown_field() {
        let base = include_str!("../templates/bootstrap/project.json");
        let mut val: serde_json::Value = serde_json::from_str(base).unwrap();
        val.as_object_mut()
            .unwrap()
            .insert("extra".into(), serde_json::json!(1));
        assert!(validate_manifest(&val).is_err());
    }

    #[test]
    fn manifest_rejects_malformed() {
        assert!(validate_manifest(&serde_json::json!("not object")).is_err());
        let mut val = serde_json::json!({"schema_version":1,"platform":"g","host_packages":[],"tool_pins":{},"commands":{}});
        // missing? actually present empty ok; test unsupported version
        val["schema_version"] = serde_json::json!(2);
        assert!(validate_manifest(&val).is_err());
    }

    #[test]
    fn doctor_exit_codes() {
        let t = temp_dir("doctor");
        init(&t).unwrap();
        let r = doctor(&t);
        assert_eq!(r.code, 0, "{:?}", r.messages);

        // missing file -> 1
        let t2 = temp_dir("doctormissing");
        fs::create_dir_all(&t2).unwrap();
        // create manifest only? no, empty -> missing many
        let r2 = doctor(&t2);
        assert_eq!(r2.code, 1);

        // unsupported manifest -> 2
        let t3 = temp_dir("doctorbad");
        init(&t3).unwrap();
        let bad = serde_json::json!({"schema_version":99,"platform":"g","host_packages":[],"tool_pins":{},"commands":{},"extra":1});
        fs::write(t3.join(MANIFEST_FILE), serde_json::to_string(&bad).unwrap()).unwrap();
        let r3 = doctor(&t3);
        assert_eq!(r3.code, 2);

        for p in [t, t2, t3] {
            let _ = fs::remove_dir_all(&p);
        }
    }
}
