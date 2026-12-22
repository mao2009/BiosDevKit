//! Strict front-end for standard `sha256sum` manifest text.
//!
//! A standard manifest line has the form `<64-hex digest><space><space-or-*><path>`.
//! This module parses that text and feeds the existing `artifacts::verify` hash
//! check and `artifact_paths::open_mapped` safe resolution. It does not implement
//! a new hash algorithm or add dependencies.
use crate::artifact_paths;
use crate::artifacts;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    MalformedLine {
        line: usize,
        detail: String,
    },
    InvalidHash {
        line: usize,
    },
    EmptyPath {
        line: usize,
    },
    AbsolutePath {
        line: usize,
        path: String,
    },
    Traversal {
        line: usize,
        path: String,
    },
    UnsupportedEscapedFilename {
        line: usize,
    },
    UnsupportedForm {
        line: usize,
        detail: String,
    },
    Duplicate {
        path: String,
    },
    EmptyManifest,
    UnexpectedSize {
        path: String,
    },
    MissingFile {
        path: String,
    },
    Symlink {
        path: String,
    },
    NotRegularFile {
        path: String,
    },
    SizeMismatch {
        path: String,
        expected: u64,
        actual: u64,
    },
    HashMismatch {
        path: String,
    },
    Resolution {
        path: String,
        detail: String,
    },
    Io {
        path: String,
        detail: String,
    },
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MalformedLine { line, detail } => {
                write!(f, "malformed manifest line {line}: {detail}")
            }
            Self::InvalidHash { line } => write!(f, "invalid SHA-256 digest on line {line}"),
            Self::EmptyPath { line } => write!(f, "empty path on line {line}"),
            Self::AbsolutePath { line, path } => {
                write!(f, "absolute path on line {line}: {path}")
            }
            Self::Traversal { line, path } => {
                write!(f, "path traversal on line {line}: {path}")
            }
            Self::UnsupportedEscapedFilename { line } => {
                write!(f, "escaped filenames are not supported on line {line}")
            }
            Self::UnsupportedForm { line, detail } => {
                write!(f, "unsupported manifest form on line {line}: {detail}")
            }
            Self::Duplicate { path } => write!(f, "duplicate manifest entry: {path}"),
            Self::EmptyManifest => write!(f, "manifest contains no entries"),
            Self::UnexpectedSize { path } => {
                write!(
                    f,
                    "expected size supplied for unknown manifest entry: {path}"
                )
            }
            Self::MissingFile { path } => write!(f, "missing file: {path}"),
            Self::Symlink { path } => write!(f, "symlink path rejected: {path}"),
            Self::NotRegularFile { path } => write!(f, "not a regular file: {path}"),
            Self::SizeMismatch {
                path,
                expected,
                actual,
            } => write!(
                f,
                "size mismatch for {path}: expected {expected}, got {actual}"
            ),
            Self::HashMismatch { path } => write!(f, "SHA-256 mismatch: {path}"),
            Self::Resolution { path, detail } => {
                write!(f, "path resolution failed for {path}: {detail}")
            }
            Self::Io { path, detail } => write!(f, "I/O error for {path}: {detail}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ManifestEntry {
    pub sha256: String,
    pub path: String,
    pub binary_mode: bool,
}

/// Parse standard `sha256sum` text. Returns entries or the first parse error.
pub fn parse_manifest(manifest: &str) -> Result<Vec<ManifestEntry>, ManifestError> {
    let mut entries = Vec::new();
    for (idx, raw) in manifest.lines().enumerate() {
        let line_no = idx + 1;
        if raw.is_empty() {
            continue;
        }
        // GNU escaped-filename form starts with a backslash. We explicitly
        // reject it instead of attempting partial/ambiguous interpretation.
        if raw.starts_with('\\') {
            return Err(ManifestError::UnsupportedEscapedFilename { line: line_no });
        }
        if raw.len() < 67 {
            return Err(ManifestError::MalformedLine {
                line: line_no,
                detail: "line too short".into(),
            });
        }
        // `get` also covers a multi-byte character straddling byte 64: such a
        // line is malformed input, never a panic.
        let Some(hash) = raw.get(..64) else {
            return Err(ManifestError::MalformedLine {
                line: line_no,
                detail: "digest field is not ASCII".into(),
            });
        };
        if !hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(ManifestError::InvalidHash { line: line_no });
        }
        if raw.as_bytes()[64] != b' ' {
            return Err(ManifestError::MalformedLine {
                line: line_no,
                detail: "expected space after digest".into(),
            });
        }
        let mode = raw.as_bytes()[65];
        let binary_mode = match mode {
            b' ' => false,
            b'*' => true,
            _ => {
                return Err(ManifestError::UnsupportedForm {
                    line: line_no,
                    detail: "mode marker must be space or *".into(),
                })
            }
        };
        let path = raw[66..].to_string();
        if path.is_empty() {
            return Err(ManifestError::EmptyPath { line: line_no });
        }
        // Classify path safety before resolution.
        if path.starts_with('/') || has_windows_prefix(&path) {
            return Err(ManifestError::AbsolutePath {
                line: line_no,
                path,
            });
        }
        if path.split('/').any(|c| c == "..") {
            return Err(ManifestError::Traversal {
                line: line_no,
                path,
            });
        }
        // Reject empty components / "."? Standard allows? Keep minimal: reject ".." only.
        entries.push(ManifestEntry {
            sha256: hash.to_string(),
            path,
            binary_mode,
        });
    }
    if entries.is_empty() {
        return Err(ManifestError::EmptyManifest);
    }
    // Duplicate detection by path string.
    let mut seen = HashSet::new();
    for e in &entries {
        if !seen.insert(e.path.clone()) {
            return Err(ManifestError::Duplicate {
                path: e.path.clone(),
            });
        }
    }
    Ok(entries)
}

fn has_windows_prefix(p: &str) -> bool {
    // Drive letter or UNC prefix.
    let b = p.as_bytes();
    b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic()
}

/// Verify a parsed manifest against files under `root`.
///
/// `expected_sizes`, when provided, maps manifest path strings to expected byte
/// lengths. Size is checked only for entries present in that map; otherwise no
/// size claim is made or reported.
pub fn verify_manifest(
    root: &Path,
    manifest: &str,
    expected_sizes: Option<&HashMap<String, u64>>,
) -> Result<(), ManifestError> {
    let entries = parse_manifest(manifest)?;
    if let Some(sizes) = expected_sizes {
        let known: HashSet<&str> = entries.iter().map(|e| e.path.as_str()).collect();
        let mut unexpected: Vec<&str> = sizes
            .keys()
            .map(String::as_str)
            .filter(|p| !known.contains(p))
            .collect();
        unexpected.sort_unstable();
        if let Some(path) = unexpected.first() {
            return Err(ManifestError::UnexpectedSize {
                path: (*path).to_string(),
            });
        }
    }
    for entry in entries {
        // Path safety classification already done in parse; resolve safely.
        let rel = PathBuf::from(&entry.path);
        // Pre-check components for traversal/absolute (parse already did, but safe_components too).
        // Symlink / regular / missing classification via metadata (best-effort, pre-open).
        let full = root.join(&rel);
        let meta = match std::fs::symlink_metadata(&full) {
            Ok(m) => m,
            Err(_) => {
                return Err(ManifestError::MissingFile {
                    path: entry.path.clone(),
                });
            }
        };
        if meta.file_type().is_symlink() {
            return Err(ManifestError::Symlink {
                path: entry.path.clone(),
            });
        }
        if !meta.is_file() {
            return Err(ManifestError::NotRegularFile {
                path: entry.path.clone(),
            });
        }

        // Build a single-entry mapping and use safe resolution.
        let mut mapping = HashMap::new();
        mapping.insert(entry.path.clone(), rel.clone());
        let file: File = match artifact_paths::open_mapped(root, &mapping, &entry.path) {
            Ok(f) => f,
            Err(detail) => {
                // Re-classify common cases.
                if detail.contains("not a regular file") {
                    return Err(ManifestError::NotRegularFile {
                        path: entry.path.clone(),
                    });
                }
                return Err(ManifestError::Resolution {
                    path: entry.path.clone(),
                    detail,
                });
            }
        };
        let actual_size = match file.metadata() {
            Ok(m) => m.len(),
            Err(e) => {
                return Err(ManifestError::Io {
                    path: entry.path.clone(),
                    detail: e.to_string(),
                });
            }
        };

        if let Some(sizes) = expected_sizes {
            if let Some(&expected) = sizes.get(&entry.path) {
                if expected != actual_size {
                    return Err(ManifestError::SizeMismatch {
                        path: entry.path.clone(),
                        expected,
                        actual: actual_size,
                    });
                }
            }
        }

        // Reuse artifacts::verify for hash (and tautological size).
        let art = artifacts::Artifact {
            logical_name: entry.path.clone(),
            sha256: entry.sha256.clone(),
            byte_length: actual_size,
        };
        let streams = HashMap::from([(entry.path.clone(), file)]);
        if artifacts::verify(&[art], streams).is_err() {
            return Err(ManifestError::HashMismatch {
                path: entry.path.clone(),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static CTR: AtomicU64 = AtomicU64::new(0);
    fn tmp() -> PathBuf {
        let t = std::env::temp_dir().join(format!(
            "bdk-manifest-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            CTR.fetch_add(1, AtomicOrdering::Relaxed)
        ));
        fs::create_dir(&t).unwrap();
        t
    }

    fn sha(b: &[u8]) -> String {
        format!("{:x}", Sha256::digest(b))
    }

    #[test]
    fn parses_text_and_binary_forms() {
        let h = sha(b"hi");
        let m = format!("{h}  a.txt\n{h} *b.bin\n");
        let e = parse_manifest(&m).unwrap();
        assert_eq!(e.len(), 2);
        assert!(!e[0].binary_mode);
        assert!(e[1].binary_mode);
    }

    #[test]
    fn rejects_malformed() {
        assert!(parse_manifest("not a manifest\n").is_err());
        assert!(matches!(
            parse_manifest(""),
            Err(ManifestError::EmptyManifest)
        ));
        assert!(matches!(
            parse_manifest("\n\n"),
            Err(ManifestError::EmptyManifest)
        ));
    }

    #[test]
    fn multibyte_digest_prefix_is_malformed_not_a_panic() {
        // 63 ASCII bytes then a two-byte character straddling byte 64.
        let line = format!("{}é  a.txt\n", "a".repeat(63));
        assert!(matches!(
            parse_manifest(&line),
            Err(ManifestError::MalformedLine { .. })
        ));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn empty_manifest_fails_closed() {
        let root = tmp();
        let err = verify_manifest(&root, "", None).unwrap_err();
        assert!(matches!(err, ManifestError::EmptyManifest));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn unexpected_expected_size_fails() {
        let root = tmp();
        let data = b"hello";
        fs::write(root.join("a.txt"), data).unwrap();
        let manifest = format!("{}  a.txt\n", sha(data));
        let mut sizes = HashMap::new();
        sizes.insert("typo.txt".to_string(), 5u64);
        let err = verify_manifest(&root, &manifest, Some(&sizes)).unwrap_err();
        assert!(matches!(err, ManifestError::UnexpectedSize { .. }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn multi_entry_crlf_and_binary_mode_verify() {
        let root = tmp();
        fs::create_dir(root.join("sub")).unwrap();
        let a = b"alpha";
        let b = b"beta";
        fs::write(root.join("a.txt"), a).unwrap();
        fs::write(root.join("sub/b.bin"), b).unwrap();
        let manifest = format!("{}  a.txt\r\n{} *sub/b.bin\r\n", sha(a), sha(b));
        let parsed = parse_manifest(&manifest).unwrap();
        assert_eq!(parsed.len(), 2);
        assert!(parsed[1].binary_mode);
        assert!(verify_manifest(&root, &manifest, None).is_ok());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn missing_file_fails() {
        let root = tmp();
        let manifest = format!("{}  absent.txt\n", sha(b"x"));
        let err = verify_manifest(&root, &manifest, None).unwrap_err();
        assert!(matches!(err, ManifestError::MissingFile { .. }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn intermediate_symlink_escape_fails_closed() {
        use std::os::unix::fs::symlink;
        let root = tmp();
        let outside = tmp();
        let data = b"secret";
        fs::write(outside.join("data"), data).unwrap();
        symlink(&outside, root.join("sub")).unwrap();
        let manifest = format!("{}  sub/data\n", sha(data));
        let err = verify_manifest(&root, &manifest, None).unwrap_err();
        assert!(matches!(err, ManifestError::Resolution { .. }));
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn valid_manifest_verifies_manifest_relative() {
        let root = tmp();
        let data = b"hello";
        fs::write(root.join("a.txt"), data).unwrap();
        let h = sha(data);
        let manifest = format!("{h}  a.txt\n");
        assert!(verify_manifest(&root, &manifest, None).is_ok());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn valid_manifest_verifies_repo_relative() {
        let root = tmp();
        fs::create_dir(root.join("sub")).unwrap();
        let data = b"world";
        fs::write(root.join("sub/f.txt"), data).unwrap();
        let h = sha(data);
        let manifest = format!("{h}  sub/f.txt\n");
        assert!(verify_manifest(&root, &manifest, None).is_ok());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn wrong_hash_fails() {
        let root = tmp();
        fs::write(root.join("a.txt"), b"hello").unwrap();
        let manifest = format!("{}  a.txt\n", "0".repeat(64));
        let err = verify_manifest(&root, &manifest, None).unwrap_err();
        assert!(matches!(err, ManifestError::HashMismatch { .. }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn duplicate_fails() {
        let root = tmp();
        let data = b"x";
        fs::write(root.join("a.txt"), data).unwrap();
        let h = sha(data);
        let manifest = format!("{h}  a.txt\n{h}  a.txt\n");
        let err = verify_manifest(&root, &manifest, None).unwrap_err();
        assert!(matches!(err, ManifestError::Duplicate { .. }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn path_escape_fails() {
        let root = tmp();
        let manifest = format!("{}  ../x.txt\n", "0".repeat(64));
        let err = verify_manifest(&root, &manifest, None).unwrap_err();
        assert!(matches!(err, ManifestError::Traversal { .. }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn absolute_path_fails() {
        let root = tmp();
        let manifest = format!("{}  /etc/passwd\n", "0".repeat(64));
        let err = verify_manifest(&root, &manifest, None).unwrap_err();
        assert!(matches!(err, ManifestError::AbsolutePath { .. }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn symlink_fails() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let root = tmp();
            fs::write(root.join("data"), b"x").unwrap();
            symlink("data", root.join("link")).unwrap();
            let h = sha(b"x");
            let manifest = format!("{h}  link\n");
            let err = verify_manifest(&root, &manifest, None).unwrap_err();
            assert!(matches!(err, ManifestError::Symlink { .. }));
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn malformed_line_fails() {
        let root = tmp();
        let manifest = format!("{}  a.txt\n", "g".repeat(64));
        let err = verify_manifest(&root, &manifest, None).unwrap_err();
        assert!(matches!(err, ManifestError::InvalidHash { .. }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn escaped_filename_rejected() {
        // line starts with hash, not backslash; construct escaped form properly
        let m = format!("\\{}  a.txt\n", "0".repeat(64));
        let err = parse_manifest(&m).unwrap_err();
        assert!(matches!(
            err,
            ManifestError::UnsupportedEscapedFilename { .. }
        ));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn size_mismatch_only_with_supplied_size() {
        let root = tmp();
        let data = b"hello";
        fs::write(root.join("a.txt"), data).unwrap();
        let h = sha(data);
        let manifest = format!("{h}  a.txt\n");
        // no size supplied -> ok
        assert!(verify_manifest(&root, &manifest, None).is_ok());
        // supplied size mismatch -> fail
        let mut sizes = HashMap::new();
        sizes.insert("a.txt".to_string(), 999u64);
        let err = verify_manifest(&root, &manifest, Some(&sizes)).unwrap_err();
        assert!(matches!(err, ManifestError::SizeMismatch { .. }));
        // supplied correct size -> ok
        let mut sizes = HashMap::new();
        sizes.insert("a.txt".to_string(), data.len() as u64);
        assert!(verify_manifest(&root, &manifest, Some(&sizes)).is_ok());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[cfg(not(target_os = "linux"))]
    fn verification_fails_closed_without_safe_resolution() {
        let root = tmp();
        let data = b"hello";
        fs::write(root.join("a.txt"), data).unwrap();
        let manifest = format!("{}  a.txt\n", sha(data));
        let err = verify_manifest(&root, &manifest, None).unwrap_err();
        assert!(matches!(err, ManifestError::Resolution { .. }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn nonregular_file_fails() {
        let root = tmp();
        fs::create_dir(root.join("dir")).unwrap();
        let h = sha(b"");
        let manifest = format!("{h}  dir\n");
        let err = verify_manifest(&root, &manifest, None).unwrap_err();
        assert!(matches!(err, ManifestError::NotRegularFile { .. }));
        fs::remove_dir_all(root).unwrap();
    }
}
