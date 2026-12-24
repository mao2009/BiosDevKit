use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "biosdevkit",
    version,
    about = "BIOS development and compatibility testing toolkit"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Print project status and supported roadmap targets
    About,
    /// Validate Trace Event v1 JSONL from a file or standard input (-).
    ValidateTrace { input: String },
    /// Verify a standard sha256sum manifest against files under a root directory.
    VerifyManifest {
        manifest: String,
        #[arg(long)]
        root: std::path::PathBuf,
        #[arg(long = "expected-size", value_name = "PATH=BYTES")]
        expected_size: Vec<String>,
    },
    /// Materialize a minimal project template into an empty target directory.
    Init { target: std::path::PathBuf },
    /// Read-only project doctor (exit 0 ok, 1 missing, 2 unsupported).
    Doctor { target: Option<std::path::PathBuf> },
    /// Run one text mutation against a detector command; JSON report on
    /// stdout, exit 0 only when the mutation is DETECTED (file restored).
    RunMutation {
        #[arg(long)]
        target: std::path::PathBuf,
        #[arg(long)]
        find: String,
        #[arg(long)]
        replace: String,
        #[arg(long)]
        id: Option<String>,
        #[arg(long, default_value_t = 60000)]
        timeout_ms: u64,
        #[arg(long, default_value_t = 1)]
        detector_code: i32,
        /// Work root holding the target tree (isolated mode copies it).
        #[arg(long)]
        work_root: Option<std::path::PathBuf>,
        /// isolated (default) or direct (opt-in, journaled in-place).
        #[arg(long, default_value = "isolated")]
        isolation: String,
        /// strict (default; detector must emit bound evidence JSON to
        /// $BDK_EVIDENCE_PATH) or exit-code (legacy, never passes gate).
        #[arg(long, default_value = "strict")]
        evidence_mode: String,
        #[arg(long)]
        detector_id: Option<String>,
        /// Detector command and args, e.g. -- python3 tools/test.py
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// Compare two Trace Event v1 JSONL captures field-wise (JSON report;
    /// exit 1 when a divergence candidate exists).
    CompareTraces { expected: String, actual: String },
}

fn main() {
    let cli = Cli::parse();
    match cli.command {
        Command::ValidateTrace { input } => {
            use std::io::{self, BufReader};
            let result = if input == "-" {
                biosdevkit::traces::validate_reader(BufReader::new(io::stdin().lock()))
            } else {
                std::fs::File::open(&input)
                    .map_err(|e| format!("opening {input}: {e}"))
                    .and_then(|f| biosdevkit::traces::validate_reader(BufReader::new(f)))
            };
            match result {
                Ok(count) => println!("validated {count} trace events"),
                Err(error) => {
                    eprintln!("trace validation failed: {error}");
                    std::process::exit(1);
                }
            }
        }
        Command::VerifyManifest {
            manifest,
            root,
            expected_size,
        } => {
            use std::collections::HashMap;
            use std::fs;
            let manifest_text = match fs::read_to_string(&manifest) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!(
                        "manifest verification failed: could not read manifest {manifest}: {e}"
                    );
                    std::process::exit(1);
                }
            };
            let mut sizes: HashMap<String, u64> = HashMap::new();
            for spec in &expected_size {
                match spec.rsplit_once('=') {
                    Some((path, bytes)) => match bytes.parse::<u64>() {
                        Ok(n) => {
                            if sizes.insert(path.to_string(), n).is_some() {
                                eprintln!(
                                    "manifest verification failed: duplicate expected size for {path}"
                                );
                                std::process::exit(1);
                            }
                        }
                        Err(_) => {
                            eprintln!(
                                "manifest verification failed: invalid expected size in {spec}"
                            );
                            std::process::exit(1);
                        }
                    },
                    None => {
                        eprintln!(
                            "manifest verification failed: expected-size must be PATH=BYTES, got {spec}"
                        );
                        std::process::exit(1);
                    }
                }
            }
            let expected = if expected_size.is_empty() {
                None
            } else {
                Some(&sizes)
            };
            match biosdevkit::sha256_manifest::verify_manifest(&root, &manifest_text, expected) {
                Ok(()) => println!("manifest verified successfully"),
                Err(e) => {
                    eprintln!("manifest verification failed: {e}");
                    std::process::exit(1);
                }
            }
        }
        Command::Init { target } => match biosdevkit::bootstrap::init(&target) {
            Ok(files) if files.is_empty() => {
                println!("project already initialized at {}", target.display());
            }
            Ok(files) => {
                println!("initialized {} files in {}", files.len(), target.display());
            }
            Err(e) => {
                eprintln!("init failed: {e}");
                std::process::exit(1);
            }
        },
        Command::Doctor { target } => {
            let target = target.unwrap_or_else(|| std::path::PathBuf::from("."));
            let report = biosdevkit::bootstrap::doctor(&target);
            for m in &report.messages {
                if report.code == 0 {
                    println!("{m}");
                } else {
                    eprintln!("{m}");
                }
            }
            std::process::exit(report.code);
        }
        Command::RunMutation {
            target,
            find,
            replace,
            id,
            timeout_ms,
            detector_code,
            work_root,
            isolation,
            evidence_mode,
            detector_id,
            command,
        } => {
            let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
            let root = work_root.unwrap_or_else(|| cwd.clone());
            let mut def = biosdevkit::mutation::MutationDef::new(
                id.unwrap_or_else(|| "mutation-1".to_string()),
                target,
                find,
                replace,
            );
            def.expected_detector_codes = vec![detector_code];
            if let Some(d) = detector_id {
                def.detector_id = d;
            }
            let timeout = std::time::Duration::from_millis(timeout_ms);
            let report = match (isolation.as_str(), evidence_mode.as_str()) {
                ("isolated", "strict") => {
                    biosdevkit::mutation::run_mutations_strict(&[def], &command, &root, timeout)
                }
                ("direct", "strict") => biosdevkit::mutation::run_mutations_strict_direct(
                    &[def],
                    &command,
                    &root,
                    timeout,
                ),
                ("direct", "exit-code") => biosdevkit::mutation::run_mutations_with_baseline(
                    &[def],
                    &command,
                    &root,
                    timeout,
                ),
                ("isolated", "exit-code") => {
                    eprintln!("run-mutation: isolated+exit-code is not a supported combination (use direct+exit-code or strict)");
                    std::process::exit(2);
                }
                _ => {
                    eprintln!("run-mutation: unknown --isolation/--evidence-mode combination");
                    std::process::exit(2);
                }
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&report.to_json()).unwrap()
            );
            std::process::exit(if report.is_clean_gate() { 0 } else { 1 });
        }
        Command::CompareTraces { expected, actual } => {
            let read = |p: &str| -> String {
                if p == "-" {
                    use std::io::Read;
                    let mut s = String::new();
                    let _ = std::io::stdin().lock().read_to_string(&mut s);
                    s
                } else {
                    std::fs::read_to_string(p).unwrap_or_else(|e| {
                        eprintln!("compare-traces: cannot read {p}: {e}");
                        std::process::exit(2);
                    })
                }
            };
            let (e, a) = (read(&expected), read(&actual));
            match biosdevkit::emulator_compare::compare(
                &e,
                &a,
                &biosdevkit::emulator_compare::ComparePolicy::default(),
            ) {
                Ok(report) => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report.to_json()).unwrap()
                    );
                    std::process::exit(if report.is_success() { 0 } else { 1 });
                }
                Err(e) => {
                    eprintln!("compare-traces failed: {e}");
                    std::process::exit(2);
                }
            }
        }
        Command::About => {
            println!("BiosDevKit: early bootstrap; no BIOS compatibility claims.");
            println!("Planned platforms: PCE CD, Mega-CD, Sega Saturn.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn clap_definitions_are_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn rejects_unknown_command() {
        assert!(Cli::try_parse_from(["biosdevkit", "unknown"]).is_err());
    }

    #[test]
    fn rejects_missing_command() {
        assert!(Cli::try_parse_from(["biosdevkit"]).is_err());
    }

    #[test]
    fn validate_trace_command_parses() {
        assert!(matches!(
            Cli::try_parse_from(["biosdevkit", "validate-trace", "-"]),
            Ok(Cli {
                command: Command::ValidateTrace { .. }
            })
        ));
    }

    #[test]
    fn verify_manifest_command_parses() {
        assert!(matches!(
            Cli::try_parse_from([
                "biosdevkit",
                "verify-manifest",
                "m.txt",
                "--root",
                "/tmp/r",
                "--expected-size",
                "a.txt=5",
            ]),
            Ok(Cli {
                command: Command::VerifyManifest { .. }
            })
        ));
    }

    #[test]
    fn about_command_parses() {
        assert!(matches!(
            Cli::try_parse_from(["biosdevkit", "about"]),
            Ok(Cli {
                command: Command::About
            })
        ));
    }

    #[test]
    fn init_command_parses() {
        assert!(matches!(
            Cli::try_parse_from(["biosdevkit", "init", "target"]),
            Ok(Cli {
                command: Command::Init { .. }
            })
        ));
    }

    #[test]
    fn mutation_and_compare_commands_parse() {
        assert!(matches!(
            Cli::try_parse_from([
                "biosdevkit",
                "run-mutation",
                "--target",
                "src/start.S",
                "--find",
                "a",
                "--replace",
                "b",
                "--",
                "python3",
                "t.py"
            ]),
            Ok(Cli {
                command: Command::RunMutation { .. }
            })
        ));
        assert!(matches!(
            Cli::try_parse_from(["biosdevkit", "compare-traces", "a.jsonl", "b.jsonl"]),
            Ok(Cli {
                command: Command::CompareTraces { .. }
            })
        ));
    }

    #[test]
    fn doctor_command_parses() {
        assert!(matches!(
            Cli::try_parse_from(["biosdevkit", "doctor"]),
            Ok(Cli {
                command: Command::Doctor { .. }
            })
        ));
    }
}
