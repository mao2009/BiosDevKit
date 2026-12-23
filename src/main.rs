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
    /// Check a 3DO XBUS/CLIO trace for DIPIR, MEI, FIFO and warm-reset regressions.
    ValidateXbusTrace { input: String },
}

fn read_input(input: &str) -> Result<String, String> {
    use std::io::Read;
    if input == "-" {
        let mut text = String::new();
        std::io::stdin()
            .lock()
            .read_to_string(&mut text)
            .map_err(|e| format!("reading standard input: {e}"))?;
        Ok(text)
    } else {
        std::fs::read_to_string(input).map_err(|e| format!("opening {input}: {e}"))
    }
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
        Command::ValidateXbusTrace { input } => {
            let result =
                read_input(&input).and_then(|text| biosdevkit::xbus_trace::validate_str(&text));
            match result {
                Ok(report) if report.passed() => println!(
                    "3DO XBUS trace: PASS ({} events, 0 violations)",
                    report.events
                ),
                Ok(report) => {
                    eprintln!(
                        "3DO XBUS trace: FAIL ({} events, {} violations)",
                        report.events,
                        report.violations.len()
                    );
                    for violation in &report.violations {
                        eprintln!(
                            "  line {}: {}: {}",
                            violation.line,
                            violation.rule.id(),
                            violation.message
                        );
                    }
                    std::process::exit(1);
                }
                Err(error) => {
                    eprintln!("XBUS trace validation failed: {error}");
                    std::process::exit(1);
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
    fn validate_xbus_trace_command_parses() {
        assert!(matches!(
            Cli::try_parse_from(["biosdevkit", "validate-xbus-trace", "-"]),
            Ok(Cli {
                command: Command::ValidateXbusTrace { .. }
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
}
