//! 3DO XBUS/CLIO trace regression checks over the Trace Event v1 envelope.
//!
//! There is no separate 3DO binary or ROM heuristic here: the input is the
//! same JSONL envelope accepted by `validate-trace`, with 3DO observations
//! carried in the `details` object. The envelope is validated first by the
//! shared [`crate::traces::validate_jsonl`] path, then these rules inspect the
//! ordered CLIO/XBUS events.
//!
//! The rules are platform-generic 3DO checks, not checks for one BIOS build:
//!
//! * rule-a: a CLIO FIFO command/data access while a DIPIR CURRENT latch is
//!   set. A POLL snapshot latches CURRENT until an explicit CSTAT clear.
//! * rule-b: a MEI READ packet whose 24-bit sector count is not encoded
//!   big-endian in command bytes 4..6.
//! * rule-c: a DIPIR snapshot that still reports CURRENT after a CSTAT reset
//!   cleared the latch.
//! * rule-d: a MEI READ whose sector count or binary MSF is out of range or
//!   disagrees with the packet.
//! * rule-e: FIFO request/reply framing (data read or reply without a
//!   command, command while one is still outstanding).
//! * rule-f: the warm-reset handshake (boot sentinel, continuation range and
//!   alignment, CSTAT marker, one-shot).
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
/// Width mask for each of the two 16-bit DIPIR fields.
pub const DIPIR_FIELD_MASK: u64 = 0xFFFF;
/// CSTAT bit that clears the DIPIR latches (0x30 is soft reset + clear).
pub const CSTAT_CLEAR_DIPIR: u64 = 0x10;
/// CSTAT marker recorded on the warm-reset path.
pub const CSTAT_WARM_RESET: u64 = 0x40;
/// 3DO boot ROM window.
pub const ROM_BASE: u64 = 0x0300_0000;
/// End (exclusive) of the 1 MiB boot ROM window.
pub const ROM_END: u64 = 0x0310_0000;
/// Boot sentinel stored in boot cell `0x34`.
pub const BOOT_SENTINEL: u64 = 0xB007_10AD;
/// Boot cell holding the sentinel.
pub const BOOT_SENTINEL_CELL: u64 = 0x34;
/// Boot cell holding the pending resident reset continuation.
pub const BOOT_CONTINUATION_CELL: u64 = 0x40;

const READ_OPCODE: u8 = 0x10;
const COMMAND_LEN: usize = 7;
/// Largest sector count that fits in the 24-bit MEI field.
const MAX_READ_SECTORS: u64 = 0x00FF_FFFF;
const FRAMES_PER_SECOND: u64 = 75;
const SECONDS_PER_MINUTE: u64 = 60;
/// ARM instructions and the warm-reset continuation are word aligned.
const ARM_ALIGNMENT: u64 = 4;

/// XBUS regression rule identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum XbusRule {
    /// FIFO access while DIPIR CURRENT is set.
    DipirCurrentBlocksFifo,
    /// READ sector count is not big-endian in command bytes 4..6.
    ReadSectorCountByteOrder,
    /// DIPIR still reports CURRENT after a CSTAT reset.
    DipirCurrentAfterReset,
    /// MEI READ sector count or binary MSF is out of range or inconsistent.
    MeiReadDecode,
    /// FIFO command/reply framing is out of order.
    FifoFraming,
    /// Warm-reset boot handshake is incomplete or repeated.
    WarmResetContract,
}

impl XbusRule {
    pub fn id(self) -> &'static str {
        match self {
            Self::DipirCurrentBlocksFifo => "rule-a",
            Self::ReadSectorCountByteOrder => "rule-b",
            Self::DipirCurrentAfterReset => "rule-c",
            Self::MeiReadDecode => "rule-d",
            Self::FifoFraming => "rule-e",
            Self::WarmResetContract => "rule-f",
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

/// DIPIR latch state for both devices.
#[derive(Debug, Default, Clone, Copy)]
struct Dipir {
    one: u64,
    two: u64,
    /// CURRENT was latched by a POLL snapshot and survives plain snapshots.
    polled: bool,
    /// A reset cleared the latch; the next snapshot must agree.
    recheck: bool,
}

impl Dipir {
    fn current(&self) -> bool {
        self.polled || (self.one | self.two) & DIPIR_CURRENT != 0
    }

    fn snapshot(&mut self, one: u64, two: u64, poll: bool) {
        self.one = one;
        self.two = two;
        if poll && (one | two) & DIPIR_CURRENT != 0 {
            self.polled = true;
        }
    }

    /// A reset drops every latch and arms the post-reset re-check.
    fn reset(&mut self) {
        self.one = 0;
        self.two = 0;
        self.polled = false;
        self.recheck = true;
    }
}

/// Validation state carried across the ordered events of one trace.
#[derive(Debug, Default)]
struct Validator {
    dipir: Dipir,
    /// Opcode of the command waiting for its reply.
    outstanding: Option<u8>,
    sentinel: Option<u64>,
    continuation: Option<u64>,
    warm_resets: usize,
    violations: Vec<Violation>,
}

impl Validator {
    fn violation(&mut self, line: usize, rule: XbusRule, message: String) {
        self.violations.push(Violation {
            line,
            rule,
            message,
        });
    }

    fn finish(self, events: usize) -> Report {
        Report {
            events,
            violations: self.violations,
        }
    }

    fn dipir(&mut self, details: &Map<String, Value>, line: usize) -> Result<(), String> {
        let one = u64_field(details, "dipir1", line)?;
        let two = u64_field(details, "dipir2", line)?;
        if one > DIPIR_FIELD_MASK || two > DIPIR_FIELD_MASK {
            return Err(format!(
                "line {line}: DIPIR fields are 16-bit (maximum 0xFFFF)"
            ));
        }
        let poll = optional_bool(details, "poll", line)?;
        self.dipir.snapshot(one, two, poll);
        if self.dipir.recheck && self.dipir.current() {
            self.violation(
                line,
                XbusRule::DipirCurrentAfterReset,
                format!(
                    "DIPIR CURRENT is still set after a CSTAT reset \
                     (dipir1=0x{one:04X}, dipir2=0x{two:04X})"
                ),
            );
        }
        self.dipir.recheck = false;
        Ok(())
    }

    fn cstat(&mut self, value: u64) {
        if value & CSTAT_CLEAR_DIPIR != 0 {
            self.dipir.reset();
        }
    }

    fn mmio(
        &mut self,
        event: &Value,
        details: &Map<String, Value>,
        line: usize,
    ) -> Result<(), String> {
        let address = address(event, line)?;
        let access = details
            .get("access")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("line {line}: mmio event requires details.access"))?;
        if !matches!(access, "read" | "write") {
            return Err(format!("line {line}: details.access must be read or write"));
        }
        for name in ["value", "pc"] {
            if let Some(value) = details.get(name) {
                if parse_u64(value).is_none() {
                    return Err(format!(
                        "line {line}: details.{name} must be an integer or hexadecimal string"
                    ));
                }
            }
        }
        let Some(offset) = clio_offset(address) else {
            return Ok(());
        };
        if matches!(offset, CLIO_FIFO_COMMAND_OFFSET | CLIO_FIFO_DATA_OFFSET)
            && self.dipir.current()
        {
            self.violation(
                line,
                XbusRule::DipirCurrentBlocksFifo,
                fifo_message(address, &self.dipir),
            );
        }
        if offset == CLIO_FIFO_DATA_OFFSET && access == "read" && self.outstanding.is_none() {
            self.violation(
                line,
                XbusRule::FifoFraming,
                format!("FIFO data read at 0x{address:08X} without an outstanding command"),
            );
        }
        if offset == CLIO_CSTAT_OFFSET && access == "write" {
            if let Some(value) = details.get("value").and_then(parse_u64) {
                self.cstat(value);
            }
        }
        Ok(())
    }

    fn command(&mut self, details: &Map<String, Value>, line: usize) -> Result<(), String> {
        let bytes = command_bytes(details, line)?;
        if let Some(opcode) = details.get("opcode") {
            let opcode = parse_u64(opcode)
                .ok_or_else(|| format!("line {line}: details.opcode must be an integer"))?;
            if opcode != u64::from(bytes[0]) {
                return Err(format!(
                    "line {line}: details.opcode 0x{opcode:02X} does not match bytes[0] 0x{:02X}",
                    bytes[0]
                ));
            }
        }
        if self.dipir.current() {
            self.violation(
                line,
                XbusRule::DipirCurrentBlocksFifo,
                fifo_message(CLIO_BASE + CLIO_FIFO_COMMAND_OFFSET, &self.dipir),
            );
        }
        if self.outstanding.replace(bytes[0]).is_some() {
            self.violation(
                line,
                XbusRule::FifoFraming,
                "FIFO command written while the previous command is still outstanding".into(),
            );
        }
        if bytes[0] == READ_OPCODE {
            self.read_command(details, &bytes, line)?;
        }
        Ok(())
    }

    fn read_command(
        &mut self,
        details: &Map<String, Value>,
        bytes: &[u8; COMMAND_LEN],
        line: usize,
    ) -> Result<(), String> {
        let count = u32::from_be_bytes([0, bytes[4], bytes[5], bytes[6]]) as u64;
        let sectors = details
            .get("sectors")
            .map(|value| {
                parse_u64(value).ok_or_else(|| {
                    format!("line {line}: details.sectors must be an integer or hexadecimal string")
                })
            })
            .transpose()?;
        let expected = sectors.unwrap_or(count);
        if count == 0 || expected == 0 {
            self.violation(
                line,
                XbusRule::MeiReadDecode,
                "MEI READ requests zero sectors".into(),
            );
        }
        if expected > MAX_READ_SECTORS {
            self.violation(
                line,
                XbusRule::MeiReadDecode,
                format!(
                    "MEI READ sector count {expected} exceeds the 24-bit maximum \
                     {MAX_READ_SECTORS}"
                ),
            );
        } else if let Some(sectors) = sectors {
            if count != sectors {
                self.violation(
                    line,
                    XbusRule::ReadSectorCountByteOrder,
                    format!(
                        "XBUS READ sector count in bytes 4..6 is 0x{count:06X} ({count}), \
                         expected big-endian 0x{sectors:06X} ({sectors})"
                    ),
                );
            }
        } else if bytes[4] != 0 {
            self.violation(
                line,
                XbusRule::ReadSectorCountByteOrder,
                format!(
                    "XBUS READ sector count 0x{count:06X} has non-zero byte 4 \
                     (0x{:02X}); the count must be big-endian in bytes 4..6",
                    bytes[4]
                ),
            );
        }
        if let Some(msf) = details.get("msf") {
            let msf = msf
                .as_str()
                .ok_or_else(|| format!("line {line}: details.msf must be a string"))?;
            let (minute, second, frame) = parse_msf(msf, line)?;
            if second >= SECONDS_PER_MINUTE || frame >= FRAMES_PER_SECOND {
                self.violation(
                    line,
                    XbusRule::MeiReadDecode,
                    format!(
                        "binary MSF {msf} is out of range \
                         (second < {SECONDS_PER_MINUTE}, frame < {FRAMES_PER_SECOND})"
                    ),
                );
            } else {
                match msf_to_sectors(minute, second, frame) {
                    Some(sectors_from_msf) if sectors_from_msf == expected => {}
                    Some(sectors_from_msf) => self.violation(
                        line,
                        XbusRule::MeiReadDecode,
                        format!(
                            "binary MSF {msf} is {sectors_from_msf} sectors but the \
                             packet expects {expected}"
                        ),
                    ),
                    None => self.violation(
                        line,
                        XbusRule::MeiReadDecode,
                        format!("binary MSF {msf} overflows a 64-bit sector count"),
                    ),
                }
            }
        }
        Ok(())
    }

    fn reply(&mut self, details: &Map<String, Value>, line: usize) -> Result<(), String> {
        let status = u64_field(details, "status", line)?;
        if status > u64::from(u8::MAX) {
            return Err(format!(
                "line {line}: details.status must be a single byte (0..=255)"
            ));
        }
        if details.contains_key("bytes") {
            let bytes = byte_vec(details, "bytes", line)?;
            if bytes.is_empty() {
                return Err(format!("line {line}: details.bytes must not be empty"));
            }
        }
        if self.dipir.current() {
            self.violation(
                line,
                XbusRule::DipirCurrentBlocksFifo,
                fifo_message(CLIO_BASE + CLIO_FIFO_DATA_OFFSET, &self.dipir),
            );
        }
        if self.outstanding.take().is_none() {
            self.violation(
                line,
                XbusRule::FifoFraming,
                format!("FIFO reply with status 0x{status:02X} without an outstanding command"),
            );
        }
        Ok(())
    }

    fn boot_cell(&mut self, details: &Map<String, Value>, line: usize) -> Result<(), String> {
        let cell = u64_field(details, "cell", line)?;
        let value = u64_field(details, "value", line)?;
        match cell {
            BOOT_SENTINEL_CELL => self.sentinel = Some(value),
            BOOT_CONTINUATION_CELL => self.continuation = Some(value),
            _ => {}
        }
        Ok(())
    }

    fn warm_reset(&mut self, details: &Map<String, Value>, line: usize) -> Result<(), String> {
        let cstat = u64_field(details, "cstat", line)?;
        if self.warm_resets > 0 {
            self.violation(
                line,
                XbusRule::WarmResetContract,
                "warm reset is one-shot but was recorded more than once".into(),
            );
        }
        match self.sentinel {
            Some(BOOT_SENTINEL) => {}
            Some(value) => self.violation(
                line,
                XbusRule::WarmResetContract,
                format!(
                    "boot cell 0x{BOOT_SENTINEL_CELL:02X} is 0x{value:08X}, \
                     expected sentinel 0x{BOOT_SENTINEL:08X}"
                ),
            ),
            None => self.violation(
                line,
                XbusRule::WarmResetContract,
                format!("warm reset without boot cell 0x{BOOT_SENTINEL_CELL:02X} sentinel"),
            ),
        }
        match self.continuation {
            Some(address) if (ROM_BASE..ROM_END).contains(&address) => {
                if address % ARM_ALIGNMENT != 0 {
                    self.violation(
                        line,
                        XbusRule::WarmResetContract,
                        format!(
                            "boot cell 0x{BOOT_CONTINUATION_CELL:02X} continuation \
                             0x{address:08X} is not {ARM_ALIGNMENT}-byte aligned"
                        ),
                    );
                }
            }
            Some(address) => self.violation(
                line,
                XbusRule::WarmResetContract,
                format!(
                    "boot cell 0x{BOOT_CONTINUATION_CELL:02X} continuation \
                     0x{address:08X} is outside the boot ROM 0x{ROM_BASE:08X}..0x{ROM_END:08X}"
                ),
            ),
            None => self.violation(
                line,
                XbusRule::WarmResetContract,
                format!("warm reset without boot cell 0x{BOOT_CONTINUATION_CELL:02X} continuation"),
            ),
        }
        if cstat & CSTAT_WARM_RESET == 0 {
            self.violation(
                line,
                XbusRule::WarmResetContract,
                format!(
                    "warm reset CSTAT 0x{cstat:X} does not carry the 0x{CSTAT_WARM_RESET:X} marker"
                ),
            );
        }
        self.warm_resets += 1;
        self.dipir.reset();
        Ok(())
    }
}

fn fifo_message(address: u64, dipir: &Dipir) -> String {
    format!(
        "XBUS FIFO access at 0x{address:08X} while DIPIR CURRENT is set \
         (dipir1=0x{:04X}, dipir2=0x{:04X})",
        dipir.one, dipir.two
    )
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

fn optional_bool(details: &Map<String, Value>, name: &str, line: usize) -> Result<bool, String> {
    match details.get(name) {
        None => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!("line {line}: details.{name} must be a boolean")),
    }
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

fn byte_vec(details: &Map<String, Value>, name: &str, line: usize) -> Result<Vec<u8>, String> {
    match field(details, name, line)? {
        Value::Array(items) => items
            .iter()
            .map(|item| {
                let value = item.as_u64().ok_or_else(|| {
                    format!("line {line}: details.{name} entries must be integers")
                })?;
                u8::try_from(value)
                    .map_err(|_| format!("line {line}: details.{name} entries must be in 0..=255"))
            })
            .collect(),
        Value::String(text) => parse_byte_string(text).ok_or_else(|| {
            format!("line {line}: details.{name} must contain hexadecimal byte pairs")
        }),
        _ => Err(format!(
            "line {line}: details.{name} must be a string or an array"
        )),
    }
}

fn command_bytes(details: &Map<String, Value>, line: usize) -> Result<[u8; COMMAND_LEN], String> {
    byte_vec(details, "bytes", line)?
        .try_into()
        .map_err(|_| format!("line {line}: details.bytes must contain exactly {COMMAND_LEN} bytes"))
}

/// Parse a binary MSF string (`minute:second:frame`) as decimal components.
fn parse_msf(text: &str, line: usize) -> Result<(u64, u64, u64), String> {
    let parts: Vec<&str> = text.split(':').collect();
    let [minute, second, frame] = parts.as_slice() else {
        return Err(format!(
            "line {line}: details.msf must be minute:second:frame"
        ));
    };
    let component = |name: &str, text: &str| -> Result<u64, String> {
        if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(format!(
                "line {line}: details.msf {name} must be a binary decimal integer"
            ));
        }
        text.parse::<u64>()
            .map_err(|_| format!("line {line}: details.msf {name} is too large"))
    };
    Ok((
        component("minute", minute)?,
        component("second", second)?,
        component("frame", frame)?,
    ))
}

fn msf_to_sectors(minute: u64, second: u64, frame: u64) -> Option<u64> {
    minute
        .checked_mul(SECONDS_PER_MINUTE)?
        .checked_add(second)?
        .checked_mul(FRAMES_PER_SECOND)?
        .checked_add(frame)
}

/// Validate XBUS traces as a string.
///
/// The shared Trace Event v1 validator runs first, so unknown envelope fields,
/// bad register types and non-monotonic per-stream sequences fail closed.
pub fn validate_str(input: &str) -> Result<Report, String> {
    let events = validate_jsonl(input)?;
    let mut validator = Validator::default();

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
            "dipir" => validator.dipir(details, line_number)?,
            "cstat" => {
                let value = u64_field(details, "value", line_number)?;
                validator.cstat(value);
            }
            "mmio" => validator.mmio(&event, details, line_number)?,
            "xbus_command" => validator.command(details, line_number)?,
            "xbus_reply" => validator.reply(details, line_number)?,
            "boot_cell" => validator.boot_cell(details, line_number)?,
            "warm_reset" => validator.warm_reset(details, line_number)?,
            other => {
                return Err(format!(
                    "line {line_number}: unknown XBUS event kind {other}"
                ))
            }
        }
    }
    Ok(validator.finish(events))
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

    fn trace(events: &[String]) -> String {
        events
            .iter()
            .enumerate()
            .map(|(index, event)| {
                let mut value: Value = serde_json::from_str(event).unwrap();
                value["sequence"] = Value::from(index as u64);
                value.to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn command(bytes: &str) -> String {
        line(serde_json::json!({"kind":"xbus_command","bytes":bytes}))
    }

    fn dipir(one: &str, two: &str) -> String {
        line(serde_json::json!({"kind":"dipir","dipir1":one,"dipir2":two}))
    }

    fn cstat(value: &str) -> String {
        line(serde_json::json!({"kind":"cstat","value":value}))
    }

    fn data_read() -> String {
        line_with(
            0,
            Some("0x034005C0"),
            serde_json::json!({"kind":"mmio","access":"read","pc":"0x0"}),
        )
    }

    fn fifo_write() -> String {
        line_with(
            0,
            Some("0x03400580"),
            serde_json::json!({"kind":"mmio","access":"write","value":"0x0"}),
        )
    }

    fn reply() -> String {
        line(serde_json::json!({"kind":"xbus_reply","status":"0x0"}))
    }

    #[test]
    fn fixed_fixture_passes() {
        let report = validate_str(FIXED).unwrap();
        assert!(report.passed(), "{:?}", report.violations);
        assert!(report.events >= 10);
    }

    #[test]
    fn defective_fixture_fails_every_rule() {
        let report = validate_str(DEFECTIVE).unwrap();
        assert!(!report.passed());
        let seen = rules(&report);
        for rule in [
            XbusRule::DipirCurrentBlocksFifo,
            XbusRule::ReadSectorCountByteOrder,
            XbusRule::DipirCurrentAfterReset,
            XbusRule::MeiReadDecode,
            XbusRule::FifoFraming,
            XbusRule::WarmResetContract,
        ] {
            assert!(seen.contains(&rule), "missing {}: {seen:?}", rule.id());
        }
    }

    #[test]
    fn fifo_access_is_rejected_while_either_dipir_latch_is_current() {
        for (one, two) in [("0x8000", "0x0"), ("0x0", "0x8000")] {
            let input = trace(&[
                dipir(one, two),
                line_with(
                    1,
                    Some("0x03400580"),
                    serde_json::json!({"kind":"mmio","access":"write","value":"0x0"}),
                ),
            ]);
            let report = validate_str(&input).unwrap();
            assert_eq!(rules(&report), vec![XbusRule::DipirCurrentBlocksFifo]);
        }
    }

    #[test]
    fn cstat_clear_releases_current_before_fifo_access() {
        let input = trace(&[
            dipir("0x8000", "0x0"),
            line_with(1, None, serde_json::json!({"kind":"cstat","value":"0x30"})),
            command("10 00 02 00 00 00 01"),
        ]);
        assert!(validate_str(&input).unwrap().passed());
    }

    #[test]
    fn cstat_mmio_write_with_clear_bit_releases_current() {
        let input = trace(&[
            dipir("0x8000", "0x0"),
            line_with(
                1,
                Some("0x03400028"),
                serde_json::json!({"kind":"mmio","access":"write","value":"0x30"}),
            ),
            fifo_write(),
        ]);
        assert!(validate_str(&input).unwrap().passed());
    }

    #[test]
    fn current_before_reset_is_allowed_but_current_after_reset_is_rejected() {
        let before = trace(&[dipir("0x8000", "0x0"), cstat("0x30")]);
        assert!(validate_str(&before).unwrap().passed());

        let after = trace(&[
            cstat("0x30"),
            line_with(
                1,
                None,
                serde_json::json!({"kind":"dipir","dipir1":"0x8000","dipir2":"0x0"}),
            ),
        ]);
        let report = validate_str(&after).unwrap();
        assert_eq!(rules(&report), vec![XbusRule::DipirCurrentAfterReset]);
    }

    #[test]
    fn poll_latches_current_until_an_explicit_reset() {
        let polled =
            line(serde_json::json!({"kind":"dipir","dipir1":"0x8000","dipir2":"0x0","poll":true}));
        let plain = line_with(
            1,
            None,
            serde_json::json!({"kind":"dipir","dipir1":"0x0","dipir2":"0x0"}),
        );
        let input = trace(&[polled.clone(), plain.clone(), fifo_write()]);
        let report = validate_str(&input).unwrap();
        assert_eq!(rules(&report), vec![XbusRule::DipirCurrentBlocksFifo]);

        let reset = trace(&[polled, cstat("0x30"), plain, fifo_write()]);
        assert!(validate_str(&reset).unwrap().passed());
    }

    #[test]
    fn dipir_fields_are_16_bit() {
        let error = validate_str(&dipir("0x10000", "0x0")).unwrap_err();
        assert!(error.contains("16-bit"), "{error}");
        assert!(validate_str(&dipir("0xFFFF", "0xFFFF")).unwrap().passed());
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
        let defective = validate_str(&command("10 00 02 00 01 00 00")).unwrap();
        assert_eq!(rules(&defective), vec![XbusRule::ReadSectorCountByteOrder]);
        assert!(validate_str(&command("10 00 02 00 00 00 01"))
            .unwrap()
            .passed());
    }

    #[test]
    fn non_read_commands_are_not_sector_checked() {
        let report = validate_str(&command("01 00 00 00 01 00 00")).unwrap();
        assert!(report.passed());
    }

    #[test]
    fn command_must_have_exactly_seven_bytes() {
        let error = validate_str(&command("10 00 02 00 00 00")).unwrap_err();
        assert!(error.contains("exactly 7 bytes"), "{error}");
        assert!(validate_str(&command("1 00 02 00 00 00 01")).is_err());
    }

    #[test]
    fn opcode_field_must_match_the_first_byte() {
        let error = validate_str(&line(serde_json::json!({
            "kind":"xbus_command","bytes":"10 00 02 00 00 00 01","opcode":"0x11"
        })))
        .unwrap_err();
        assert!(error.contains("does not match bytes[0]"), "{error}");
        assert!(validate_str(&line(serde_json::json!({
            "kind":"xbus_command","bytes":"10 00 02 00 00 00 01","opcode":"0x10"
        })))
        .unwrap()
        .passed());
    }

    #[test]
    fn mei_read_sector_count_is_bounded() {
        assert_eq!(
            rules(&validate_str(&command("10 00 02 00 00 00 00")).unwrap()),
            vec![XbusRule::MeiReadDecode]
        );
        assert!(validate_str(&line(serde_json::json!({
            "kind":"xbus_command","bytes":"10 00 02 00 FF FF FF","sectors":"0xFFFFFF"
        })))
        .unwrap()
        .passed());
        assert!(validate_str(&line(serde_json::json!({
            "kind":"xbus_command","bytes":"10 00 02 00 00 00 04","sectors":4
        })))
        .unwrap()
        .passed());
        let overflow = validate_str(&line(serde_json::json!({
            "kind":"xbus_command","bytes":"10 00 02 00 00 00 01","sectors":"0x1000000"
        })))
        .unwrap();
        assert_eq!(rules(&overflow), vec![XbusRule::MeiReadDecode]);
        assert!(overflow.violations[0].message.contains("24-bit maximum"));
    }

    #[test]
    fn mei_binary_msf_must_agree_with_the_sector_count() {
        let valid = line(serde_json::json!({
            "kind":"xbus_command","bytes":"10 00 02 00 00 00 4B","msf":"0:01:00"
        }));
        assert!(validate_str(&valid).unwrap().passed());

        let mismatch = line(serde_json::json!({
            "kind":"xbus_command","bytes":"10 00 02 00 00 00 01","sectors":1,"msf":"0:01:00"
        }));
        let report = validate_str(&mismatch).unwrap();
        assert_eq!(rules(&report), vec![XbusRule::MeiReadDecode]);
        assert!(report.violations[0].message.contains("75 sectors"));

        for msf in ["0:00:75", "0:60:00"] {
            let out_of_range = line(serde_json::json!({
                "kind":"xbus_command","bytes":"10 00 02 00 00 00 01","msf":msf
            }));
            assert_eq!(
                rules(&validate_str(&out_of_range).unwrap()),
                vec![XbusRule::MeiReadDecode],
                "{msf}"
            );
        }

        let overflow = line(serde_json::json!({
            "kind":"xbus_command","bytes":"10 00 02 00 00 00 01","msf":"18446744073709551615:0:0"
        }));
        assert_eq!(
            rules(&validate_str(&overflow).unwrap()),
            vec![XbusRule::MeiReadDecode]
        );
    }

    #[test]
    fn msf_components_are_binary_not_bcd_or_hex() {
        for msf in ["0:00", "0x0:00:01", "00:0A:01"] {
            let input = line(serde_json::json!({
                "kind":"xbus_command","bytes":"10 00 02 00 00 00 01","msf":msf
            }));
            assert!(validate_str(&input).is_err(), "accepted {msf}");
        }
    }

    #[test]
    fn fifo_framing_pairs_one_command_with_one_reply() {
        let ordered = trace(&[command("10 00 02 00 00 00 01"), data_read(), reply()]);
        assert!(validate_str(&ordered).unwrap().passed());

        assert_eq!(
            rules(&validate_str(&reply()).unwrap()),
            vec![XbusRule::FifoFraming]
        );
        assert_eq!(
            rules(&validate_str(&data_read()).unwrap()),
            vec![XbusRule::FifoFraming]
        );
        let twice = trace(&[
            command("10 00 02 00 00 00 01"),
            command("10 00 02 00 00 00 01"),
        ]);
        assert_eq!(
            rules(&validate_str(&twice).unwrap()),
            vec![XbusRule::FifoFraming]
        );
        let late_read = trace(&[command("10 00 02 00 00 00 01"), reply(), data_read()]);
        assert_eq!(
            rules(&validate_str(&late_read).unwrap()),
            vec![XbusRule::FifoFraming]
        );
    }

    #[test]
    fn reply_status_is_one_byte() {
        let error = validate_str(&line(
            serde_json::json!({"kind":"xbus_reply","status":"0x100"}),
        ))
        .unwrap_err();
        assert!(error.contains("single byte"), "{error}");
        assert!(validate_str(&line(
            serde_json::json!({"kind":"xbus_reply","status":"0x0","bytes":"00 01"}),
        ))
        .is_ok());
    }

    fn warm_trace(sentinel: &str, continuation: &str, cstat_value: &str) -> String {
        trace(&[
            line(serde_json::json!({"kind":"boot_cell","cell":"0x34","value":sentinel})),
            line_with(
                1,
                None,
                serde_json::json!({"kind":"boot_cell","cell":"0x40","value":continuation}),
            ),
            line_with(
                2,
                None,
                serde_json::json!({"kind":"warm_reset","cstat":cstat_value}),
            ),
        ])
    }

    #[test]
    fn warm_reset_handshake_is_checked() {
        assert!(
            validate_str(&warm_trace("0xB00710AD", "0x03000100", "0x40"))
                .unwrap()
                .passed()
        );
        assert!(
            validate_str(&warm_trace("0xB00710AD", "0x03000000", "0x40"))
                .unwrap()
                .passed()
        );

        for (sentinel, continuation, cstat_value) in [
            ("0x0", "0x03000100", "0x40"),
            ("0xB00710AD", "0x03100000", "0x40"),
            ("0xB00710AD", "0x03000102", "0x40"),
            ("0xB00710AD", "0x03000100", "0x0"),
        ] {
            let report = validate_str(&warm_trace(sentinel, continuation, cstat_value)).unwrap();
            assert!(
                rules(&report).contains(&XbusRule::WarmResetContract),
                "{sentinel} {continuation} {cstat_value}"
            );
        }
    }

    #[test]
    fn warm_reset_requires_boot_cells_and_is_one_shot() {
        let missing = line(serde_json::json!({"kind":"warm_reset","cstat":"0x40"}));
        let report = validate_str(&missing).unwrap();
        assert_eq!(
            rules(&report),
            vec![XbusRule::WarmResetContract, XbusRule::WarmResetContract]
        );

        let once = warm_trace("0xB00710AD", "0x03000100", "0x40");
        let mut twice = once.clone();
        twice.push('\n');
        twice.push_str(&line_with(
            3,
            None,
            serde_json::json!({"kind":"warm_reset","cstat":"0x40"}),
        ));
        let report = validate_str(&twice).unwrap();
        assert!(report
            .violations
            .iter()
            .any(|violation| violation.message.contains("one-shot")));
    }

    #[test]
    fn warm_reset_clears_the_dipir_latch() {
        let input = trace(&[
            dipir("0x8000", "0x0"),
            line_with(
                1,
                None,
                serde_json::json!({"kind":"boot_cell","cell":"0x34","value":"0xB00710AD"}),
            ),
            line_with(
                2,
                None,
                serde_json::json!({"kind":"boot_cell","cell":"0x40","value":"0x03000100"}),
            ),
            line_with(
                3,
                None,
                serde_json::json!({"kind":"warm_reset","cstat":"0x40"}),
            ),
            line_with(
                4,
                Some("0x03400580"),
                serde_json::json!({"kind":"mmio","access":"write"}),
            ),
        ]);
        assert!(validate_str(&input).unwrap().passed());
    }

    #[test]
    fn other_boot_cells_are_ignored() {
        let input = line(serde_json::json!({"kind":"boot_cell","cell":"0x60","value":"0x80000"}));
        assert!(validate_str(&input).unwrap().passed());
    }

    #[test]
    fn malformed_xbus_events_fail_closed() {
        assert!(validate_str(&line(serde_json::json!({"kind":"other"}))).is_err());
        assert!(validate_str(&line(serde_json::json!({"dipir1":"0x0"}))).is_err());
        assert!(validate_str(&line(serde_json::json!({"kind":"dipir","dipir1":"0x0"}))).is_err());
        assert!(validate_str(&line(
            serde_json::json!({"kind":"dipir","dipir1":"0x0","dipir2":"0x0","poll":"yes"})
        ))
        .is_err());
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
