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
    /// Validate a 3DO 1 MiB boot ROM and, optionally, its ARM ELF image.
    #[command(name = "validate-3do")]
    Validate3do {
        /// 1 MiB 3DO boot ROM image.
        #[arg(long)]
        rom: std::path::PathBuf,
        /// ARM ELF image the ROM was built from.
        #[arg(long)]
        elf: Option<std::path::PathBuf>,
        /// Second ROM image for a reproducible-build comparison.
        #[arg(long)]
        compare: Option<std::path::PathBuf>,
        /// Emit the machine-readable JSON report.
        #[arg(long)]
        json: bool,
    },
}

fn read_file(path: &std::path::Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|error| {
        eprintln!("reading {}: {error}", path.display());
        std::process::exit(1);
    })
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
        Command::Validate3do {
            rom,
            elf,
            compare,
            json,
        } => {
            let rom_bytes = read_file(&rom);
            let elf_bytes = elf.as_deref().map(read_file);
            let mut report =
                biosdevkit::platforms::three_do::validate(&rom_bytes, elf_bytes.as_deref());
            if let Some(compare) = compare {
                let other = read_file(&compare);
                report
                    .checks
                    .push(biosdevkit::platforms::three_do::compare_roms(
                        &other, &rom_bytes,
                    ));
            }
            if json {
                match serde_json::to_string_pretty(&report.to_json()) {
                    Ok(text) => println!("{text}"),
                    Err(error) => {
                        eprintln!("serializing report: {error}");
                        std::process::exit(1);
                    }
                }
            } else {
                for check in &report.checks {
                    println!(
                        "{:<4} {}: {}",
                        check.status.as_str().to_uppercase(),
                        check.id,
                        check.detail
                    );
                }
                println!(
                    "3DO: {} ({} pass, {} fail, {} warn, {} skip)",
                    if report.passed() { "PASS" } else { "FAIL" },
                    report.count(biosdevkit::platforms::Status::Pass),
                    report.count(biosdevkit::platforms::Status::Fail),
                    report.count(biosdevkit::platforms::Status::Warn),
                    report.count(biosdevkit::platforms::Status::Skip),
                );
            }
            if !report.passed() {
                std::process::exit(1);
            }
        }
        Command::About => {
            println!("BiosDevKit: early bootstrap; no BIOS compatibility claims.");
            println!("Planned platforms: PCE CD, Mega-CD, Sega Saturn.");
            println!("Implemented profile: 3DO (ARM60).");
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
    fn validate_3do_command_parses() {
        assert!(matches!(
            Cli::try_parse_from(["biosdevkit", "validate-3do", "--rom", "rom.bin"]),
            Ok(Cli {
                command: Command::Validate3do { .. }
            })
        ));
        assert!(Cli::try_parse_from(["biosdevkit", "validate-3do"]).is_err());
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
}
