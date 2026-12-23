//! 3DO XBUS/CLIO trace regression checks over the Trace Event v1 envelope.
//!
//! There is no separate 3DO binary or ROM heuristic here: the input is the
//! same JSONL envelope accepted by `validate-trace`, with 3DO observations
//! carried in the `details` object. The envelope is validated first by the
//! shared [`crate::traces::validate_jsonl`] path, then these rules inspect the
//! ordered CLIO/XBUS events.
//!
//! Two regressions from the oss-3do-bios comparison are checked:
//!
//! * rule-a: a CLIO FIFO command/data access while a DIPIR CURRENT latch is
//!   set for the selected device.
//! * rule-b: a MEI READ packet whose 24-bit sector count is not encoded
//!   big-endian in command bytes 4..6.
//!
//! No ROM image, BIOS, game media or emulator code is required or embedded.

use crate::traces::validate_jsonl;
use serde_json::{Map, Value};

/// CLIO MMIO base used by the 3DO.
pub const CLIO_BASE: u64 = 0x0340_0000;
/// CLIO status register offset (`CSTAT`).
pub const CLIO_CSTAT_OFFSET: u64 = 0x28;
/// CLIO XBUS FIFO command port offset.
pub const CLIO_FIFO_COMMAND_OFFSET: u64 = 0x580;
/// CLIO XBUS FIFO data port offset.
pub const CLIO_FIFO_DATA_OFFSET: u64 = 0x5C0;
/// DIPIR bit that marks a media-access CURRENT latch.
pub const DIPIR_CURRENT: u64 = 0x8000;
/// CSTAT bit that clears the DIPIR latches (0x30 is soft reset + clear).
pub const CSTAT_CLEAR_DIPIR: u64 = 0x10;

const READ_OPCODE: u8 = 0x10;
const COMMAND_LEN: usize = 7;

/// XBUS regression rule identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum XbusRule {
    /// FIFO access while DIPIR CURRENT is set.
    DipirCurrentBlocksFifo,
    /// READ sector count is not big-endian in command bytes 4..6.
    ReadSectorCountByteOrder,
}

impl XbusRule {
    pub fn id(self) -> &'static str {
        match self {
            Self::DipirCurrentBlocksFifo => "rule-a",
            Self::ReadSectorCountByteOrder => "rule-b",
        }
    }
}

/// One rule violation, with the JSONL line that produced it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub line: usize,
    pub rule: XbusRule,
    pub message: String,
}

/// Result of validating one XBUS trace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub events: usize,
    pub violations: Vec<Violation>,
}

impl Report {
    pub fn passed(&self) -> bool {
        self.violations.is_empty()
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct Dipir {
    one: u64,
    two: u64,
}

impl Dipir {
    fn current(&self) -> bool {
        (self.one | self.two) & DIPIR_CURRENT != 0
    }

    fn clear_current(&mut self) {
        self.one &= !DIPIR_CURRENT;
        self.two &= !DIPIR_CURRENT;
    }
}

fn parse_hex_u64(text: &str) -> Option<u64> {
    let text = text.trim();
    let digits = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    if digits.is_empty() {
        return None;
    }
    u64::from_str_radix(digits, 16).ok()
}

fn parse_u64(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => parse_hex_u64(text),
        _ => None,
    }
}

fn field<'a>(
    details: &'a Map<String, Value>,
    name: &str,
    line: usize,
) -> Result<&'a Value, String> {
    details
        .get(name)
        .ok_or_else(|| format!("line {line}: missing details.{name}"))
}

fn u64_field(details: &Map<String, Value>, name: &str, line: usize) -> Result<u64, String> {
    parse_u64(field(details, name, line)?).ok_or_else(|| {
        format!("line {line}: details.{name} must be an integer or hexadecimal string")
    })
}

fn address(event: &Value, line: usize) -> Result<u64, String> {
    event
        .get("address")
        .and_then(Value::as_str)
        .and_then(parse_hex_u64)
        .ok_or_else(|| format!("line {line}: address must be a hexadecimal string"))
}

/// Accept a full CLIO address or a bare CLIO offset. Anything outside the
/// CLIO page is not a CLIO register, which avoids matching unrelated 0x580
/// or 0x5C0 MMIO in a mixed trace.
fn clio_offset(address: u64) -> Option<u64> {
    if (CLIO_BASE..CLIO_BASE + 0x1000).contains(&address) {
        Some(address - CLIO_BASE)
    } else if address < 0x1000 {
        Some(address)
    } else {
        None
    }
}

fn parse_byte_string(text: &str) -> Option<Vec<u8>> {
    text.split_whitespace()
        .map(|part| {
            let digits = part
                .strip_prefix("0x")
                .or_else(|| part.strip_prefix("0X"))
                .unwrap_or(part);
            if digits.len() != 2 {
                return None;
            }
            u8::from_str_radix(digits, 16).ok()
        })
        .collect()
}

fn command_bytes(details: &Map<String, Value>, line: usize) -> Result<[u8; COMMAND_LEN], String> {
    let bytes: Vec<u8> = match field(details, "bytes", line)? {
        Value::Array(items) => items
            .iter()
            .map(|item| {
                let value = item.as_u64().ok_or_else(|| {
                    format!("line {line}: details.bytes entries must be integers")
                })?;
                u8::try_from(value)
                    .map_err(|_| format!("line {line}: details.bytes entries must be in 0..=255"))
            })
            .collect::<Result<_, _>>()?,
        Value::String(text) => parse_byte_string(text).ok_or_else(|| {
            format!("line {line}: details.bytes must contain hexadecimal byte pairs")
        })?,
        _ => {
            return Err(format!(
                "line {line}: details.bytes must be a string or an array"
            ))
        }
    };
    bytes
        .try_into()
        .map_err(|_| format!("line {line}: details.bytes must contain exactly {COMMAND_LEN} bytes"))
}

fn fifo_violation(line: usize, address: u64, dipir: &Dipir) -> Violation {
    Violation {
        line,
        rule: XbusRule::DipirCurrentBlocksFifo,
        message: format!(
            "XBUS FIFO access at 0x{address:08X} while DIPIR CURRENT is set \
             (dipir1=0x{:04X}, dipir2=0x{:04X})",
            dipir.one, dipir.two
        ),
    }
}

fn read_count_violation(line: usize, count: u64, expected: u64) -> Violation {
    Violation {
        line,
        rule: XbusRule::ReadSectorCountByteOrder,
        message: format!(
            "XBUS READ sector count in bytes 4..6 is 0x{count:06X} ({count}), \
             expected big-endian 0x{expected:06X} ({expected})"
        ),
    }
}

fn read_count_structural_violation(line: usize, count: u64, byte_four: u8) -> Violation {
    Violation {
        line,
        rule: XbusRule::ReadSectorCountByteOrder,
        message: format!(
            "XBUS READ sector count 0x{count:06X} has non-zero byte 4 \
             (0x{byte_four:02X}); the count must be big-endian in bytes 4..6"
        ),
    }
}

/// Validate XBUS traces as a string.
///
/// The shared Trace Event v1 validator runs first, so unknown envelope fields,
/// bad register types and non-monotonic per-stream sequences fail closed.
pub fn validate_str(input: &str) -> Result<Report, String> {
    let events = validate_jsonl(input)?;
    let mut report = Report {
        events,
        violations: Vec::new(),
    };
    let mut dipir = Dipir::default();

    for (index, line) in input.lines().enumerate() {
        let line_number = index + 1;
        let event: Value =
            serde_json::from_str(line).map_err(|error| format!("line {line_number}: {error}"))?;
        let details = event
            .get("details")
            .and_then(Value::as_object)
            .ok_or_else(|| format!("line {line_number}: XBUS event requires a details object"))?;
        let kind = details
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("line {line_number}: XBUS event requires details.kind"))?;

        match kind {
            "dipir" => {
                dipir.one = u64_field(details, "dipir1", line_number)?;
                dipir.two = u64_field(details, "dipir2", line_number)?;
            }
            "cstat" => {
                let value = u64_field(details, "value", line_number)?;
                if value & CSTAT_CLEAR_DIPIR != 0 {
                    dipir.clear_current();
                }
            }
            "mmio" => {
                let address = address(&event, line_number)?;
                let access = details
                    .get("access")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        format!("line {line_number}: mmio event requires details.access")
                    })?;
                if !matches!(access, "read" | "write") {
                    return Err(format!(
                        "line {line_number}: details.access must be read or write"
                    ));
                }
                for name in ["value", "pc"] {
                    if let Some(value) = details.get(name) {
                        if parse_u64(value).is_none() {
                            return Err(format!(
                                "line {line_number}: details.{name} must be an integer or hexadecimal string"
                            ));
                        }
                    }
                }
                if let Some(offset) = clio_offset(address) {
                    if matches!(offset, CLIO_FIFO_COMMAND_OFFSET | CLIO_FIFO_DATA_OFFSET)
                        && dipir.current()
                    {
                        report
                            .violations
                            .push(fifo_violation(line_number, address, &dipir));
                    }
                    if offset == CLIO_CSTAT_OFFSET && access == "write" {
                        if let Some(value) = details.get("value").and_then(parse_u64) {
                            if value & CSTAT_CLEAR_DIPIR != 0 {
                                dipir.clear_current();
                            }
                        }
                    }
                }
            }
            "xbus_command" => {
                let bytes = command_bytes(details, line_number)?;
                if dipir.current() {
                    report.violations.push(fifo_violation(
                        line_number,
                        CLIO_BASE + CLIO_FIFO_COMMAND_OFFSET,
                        &dipir,
                    ));
                }
                if bytes[0] == READ_OPCODE {
                    let count = u32::from_be_bytes([0, bytes[4], bytes[5], bytes[6]]) as u64;
                    let expected = details
                        .get("sectors")
                        .map(|value| {
                            parse_u64(value).ok_or_else(|| {
                                format!(
                                    "line {line_number}: details.sectors must be an integer or hexadecimal string"
                                )
                            })
                        })
                        .transpose()?;
                    match expected {
                        Some(expected) if count != expected => report
                            .violations
                            .push(read_count_violation(line_number, count, expected)),
                        None if bytes[4] != 0 => report.violations.push(
                            read_count_structural_violation(line_number, count, bytes[4]),
                        ),
                        _ => {}
                    }
                }
            }
            other => {
                return Err(format!(
                    "line {line_number}: unknown XBUS event kind {other}"
                ))
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXED: &str = include_str!("../examples/xbus-trace.fixed.synthetic.jsonl");
    const DEFECTIVE: &str = include_str!("../examples/xbus-trace.defective.synthetic.jsonl");

    fn rules(report: &Report) -> Vec<XbusRule> {
        report
            .violations
            .iter()
            .map(|violation| violation.rule)
            .collect()
    }

    fn line(details: Value) -> String {
        line_with(0, None, details)
    }

    fn line_with(sequence: u64, address: Option<&str>, details: Value) -> String {
        let mut event = serde_json::json!({
            "schema_version": 1,
            "sequence": sequence,
            "cpu": "arm60",
            "event": "device_event",
            "registers": {},
            "details": details,
            "run_id": "unit",
            "stream_id": "unit",
        });
        if let Some(address) = address {
            event["address"] = Value::String(address.to_string());
        }
        event.to_string()
    }

    #[test]
    fn fixed_fixture_passes() {
        let report = validate_str(FIXED).unwrap();
        assert!(report.passed(), "{:?}", report.violations);
        assert!(report.events >= 5);
    }

    #[test]
    fn defective_fixture_fails_both_rules() {
        let report = validate_str(DEFECTIVE).unwrap();
        assert!(!report.passed());
        let rules = rules(&report);
        assert!(rules.contains(&XbusRule::DipirCurrentBlocksFifo));
        assert!(rules.contains(&XbusRule::ReadSectorCountByteOrder));
    }

    #[test]
    fn fifo_access_is_rejected_while_either_dipir_latch_is_current() {
        for details in [
            serde_json::json!({"kind":"dipir","dipir1":"0x8000","dipir2":"0x0"}),
            serde_json::json!({"kind":"dipir","dipir1":"0x0","dipir2":"0x8000"}),
        ] {
            let trace = format!(
                "{}\n{}",
                line(details),
                line_with(
                    1,
                    Some("0x03400580"),
                    serde_json::json!({
                        "kind":"mmio","access":"write","value":"0x0","pc":"0x03004B1C"
                    })
                )
            );
            let report = validate_str(&trace).unwrap();
            assert_eq!(rules(&report), vec![XbusRule::DipirCurrentBlocksFifo]);
        }
    }

    #[test]
    fn cstat_clear_releases_current_before_fifo_access() {
        let trace = [
            line(serde_json::json!({"kind":"dipir","dipir1":"0x8000","dipir2":"0x0"})),
            line_with(1, None, serde_json::json!({"kind":"cstat","value":"0x30"})),
            line_with(
                2,
                None,
                serde_json::json!({
                    "kind":"xbus_command","bytes":"10 00 02 00 00 00 01","sectors":1
                }),
            ),
        ]
        .join("\n");
        assert!(validate_str(&trace).unwrap().passed());
    }

    #[test]
    fn cstat_mmio_write_with_clear_bit_releases_current() {
        let trace = [
            line(serde_json::json!({"kind":"dipir","dipir1":"0x8000","dipir2":"0x0"})),
            line_with(
                1,
                Some("0x03400028"),
                serde_json::json!({"kind":"mmio","access":"write","value":"0x30","pc":"0x0"}),
            ),
            line_with(
                2,
                Some("0x034005C0"),
                serde_json::json!({"kind":"mmio","access":"read","pc":"0x0"}),
            ),
        ]
        .join("\n");
        assert!(validate_str(&trace).unwrap().passed());
    }

    #[test]
    fn read_sector_count_must_be_big_endian_in_bytes_four_to_six() {
        let defective = validate_str(&line(serde_json::json!({
            "kind":"xbus_command","bytes":"10 00 02 00 01 00 00","sectors":1
        })))
        .unwrap();
        assert_eq!(rules(&defective), vec![XbusRule::ReadSectorCountByteOrder]);
        assert!(defective.violations[0].message.contains("0x010000"));

        let fixed = validate_str(&line(serde_json::json!({
            "kind":"xbus_command","bytes":"10 00 02 00 00 00 01","sectors":1
        })))
        .unwrap();
        assert!(fixed.passed());
    }

    #[test]
    fn read_without_expected_count_still_rejects_count_in_byte_four() {
        let defective = validate_str(&line(serde_json::json!({
            "kind":"xbus_command","bytes":"10 00 02 00 01 00 00"
        })))
        .unwrap();
        assert_eq!(rules(&defective), vec![XbusRule::ReadSectorCountByteOrder]);

        let fixed = validate_str(&line(serde_json::json!({
            "kind":"xbus_command","bytes":"10 00 02 00 00 00 01"
        })))
        .unwrap();
        assert!(fixed.passed());
    }

    #[test]
    fn non_read_commands_are_not_sector_checked() {
        let report = validate_str(&line(serde_json::json!({
            "kind":"xbus_command","bytes":"01 00 00 00 01 00 00"
        })))
        .unwrap();
        assert!(report.passed());
    }

    #[test]
    fn command_must_have_exactly_seven_bytes() {
        let error = validate_str(&line(serde_json::json!({
            "kind":"xbus_command","bytes":"10 00 02 00 00 00"
        })))
        .unwrap_err();
        assert!(error.contains("exactly 7 bytes"), "{error}");
        assert!(validate_str(&line(serde_json::json!({
            "kind":"xbus_command","bytes":"1 00 02 00 00 00 01"
        })))
        .is_err());
    }

    #[test]
    fn malformed_xbus_events_fail_closed() {
        assert!(validate_str(&line(serde_json::json!({"kind":"other"}))).is_err());
        assert!(validate_str(&line(serde_json::json!({"dipir1":"0x0"}))).is_err());
        let mut unknown: Value = serde_json::from_str(&line(serde_json::json!({
            "kind":"dipir","dipir1":"0x0","dipir2":"0x0"
        })))
        .unwrap();
        unknown["unexpected"] = true.into();
        assert!(validate_str(&unknown.to_string()).is_err());
    }

    #[test]
    fn schema_fixture_is_valid_json() {
        let schema: Value =
            serde_json::from_str(include_str!("../schemas/xbus-trace-v1.schema.json")).unwrap();
        assert_eq!(schema["title"], "3DO XBUS trace event v1 (one JSONL line)");
    }
}
