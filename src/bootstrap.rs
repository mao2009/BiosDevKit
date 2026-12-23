//! Minimal project bootstrap: static template materialization, manifest
//! validation, and a read-only doctor.

use std::fs::{self, OpenOptions};
use std::io::Write;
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

    let mut files: Vec<PathBuf> = Vec::new();
    let mut dirs: Vec<PathBuf> = Vec::new();
    for (rel, content) in TEMPLATE_FILES {
        let dest = target.join(rel);
        if let Some(parent) = dest.parent() {
            if let Err(e) = create_dirs_tracked(parent, &mut dirs) {
                rollback(&files, &dirs);
                return Err(format!("creating {}: {e}", parent.display()));
            }
        }
        if let Err(e) = write_new_file(&dest, content) {
            rollback(&files, &dirs);
            return Err(e);
        }
        files.push(dest);
    }
    Ok(TEMPLATE_FILES
        .iter()
        .map(|(rel, _)| (*rel).to_string())
        .collect())
}

/// Create `dir` and missing ancestors, recording only the directories this
/// call created (outermost first). An existing directory is never recorded,
/// and a symlink is treated as existing rather than traversed for deletion.
fn create_dirs_tracked(dir: &Path, created: &mut Vec<PathBuf>) -> std::io::Result<()> {
    if dir.exists() {
        return Ok(());
    }
    if let Some(parent) = dir.parent() {
        create_dirs_tracked(parent, created)?;
    }
    fs::create_dir(dir)?;
    created.push(dir.to_path_buf());
    Ok(())
}

/// Create `dest` exclusively and write `content`.
///
/// An existing file is never opened, truncated or removed, even if it appeared
/// after the caller's emptiness check. A file created here is removed again if
/// the write fails.
fn write_new_file(dest: &Path, content: &str) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)
        .map_err(|e| format!("creating {}: {e}", dest.display()))?;
    if let Err(e) = file.write_all(content.as_bytes()) {
        drop(file);
        let _ = fs::remove_file(dest);
        return Err(format!("writing {}: {e}", dest.display()));
    }
    Ok(())
}

/// Undo a partial materialization using only the paths this run created, in
/// reverse order. `remove_dir` refuses non-empty directories, so third-party
/// content is never deleted.
fn rollback(files: &[PathBuf], dirs: &[PathBuf]) {
    for path in files.iter().rev() {
        let _ = fs::remove_file(path);
    }
    for path in dirs.iter().rev() {
        let _ = fs::remove_dir(path);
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
    } else if !manifest_path.is_file() {
        missing.push(format!("not a file: {}", MANIFEST_FILE));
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
        let path = target.join(rel);
        if !path.exists() {
            missing.push(format!("missing {rel}"));
        } else if !path.is_file() {
            missing.push(format!("not a file: {rel}"));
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
    fn rollback_removes_only_created_paths() {
        let t = temp_dir("rollback");
        fs::create_dir_all(t.join("keep/nested")).unwrap();
        fs::write(t.join("keep/nested/data"), "x").unwrap();
        let created_dir = t.join("created");
        let created_sub = created_dir.join("sub");
        fs::create_dir_all(&created_sub).unwrap();
        let created_file = created_sub.join("f");
        fs::write(&created_file, "y").unwrap();
        // Nested created dirs in creation order: rollback must run in reverse.
        rollback(&[created_file], &[created_dir.clone(), created_sub]);
        assert!(!created_dir.exists(), "created directory not removed");
        assert!(
            t.join("keep/nested/data").exists(),
            "pre-existing data was removed"
        );
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn rollback_keeps_non_empty_directory() {
        let t = temp_dir("rollbacknonempty");
        let d = t.join("d");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("third-party"), "x").unwrap();
        rollback(&[], std::slice::from_ref(&d));
        assert!(d.join("third-party").exists());
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    #[cfg(unix)]
    fn rollback_does_not_follow_symlinks() {
        let t = temp_dir("rollbacklink");
        let outside = temp_dir("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("data"), "x").unwrap();
        fs::create_dir_all(&t).unwrap();
        std::os::unix::fs::symlink(&outside, t.join("link")).unwrap();
        rollback(&[], &[t.join("link")]);
        assert!(outside.join("data").exists(), "symlink target touched");
        assert!(
            fs::symlink_metadata(t.join("link"))
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false),
            "symlink itself was removed"
        );
        let _ = fs::remove_dir_all(&t);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn exclusive_create_never_overwrites() {
        let t = temp_dir("exclusive");
        fs::create_dir_all(&t).unwrap();
        fs::write(t.join("f"), "original").unwrap();
        assert!(write_new_file(&t.join("f"), "new").is_err());
        assert_eq!(fs::read_to_string(t.join("f")).unwrap(), "original");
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
    fn doctor_rejects_directory_in_place_of_file() {
        let t = temp_dir("doctordir");
        init(&t).unwrap();
        fs::remove_file(t.join("Makefile")).unwrap();
        fs::create_dir(t.join("Makefile")).unwrap();
        let r = doctor(&t);
        assert_eq!(r.code, 1, "{:?}", r.messages);
        assert!(
            r.messages.iter().any(|m| m.contains("Makefile")),
            "{:?}",
            r.messages
        );
        let _ = fs::remove_dir_all(&t);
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
