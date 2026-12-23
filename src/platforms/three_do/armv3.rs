//! ARMv3 (ARM60) instruction-subset validation.
//!
//! The 3DO uses an ARM60, an ARMv3 core. This module recognises encodings
//! that only exist in ARMv4 or later, plus the `SWP`/`SWPB` pair that the
//! ARM60 subset used by the reference 3DO firmware rejects. Undefined
//! encodings are not flagged here: code ranges come from ELF mapping
//! symbols, but a strict "undefined" rule would still reject literal-pool
//! words that a disassembler renders as harmless data-processing aliases.

/// Why an ARM instruction word is outside the ARM60 subset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Issue {
    ReservedCondition,
    BranchExchange,
    BranchExchangeLink,
    CountLeadingZeros,
    Breakpoint,
    Swap,
    LongMultiply,
    HalfwordTransfer,
}

impl Issue {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReservedCondition => {
                "reserved condition field 0xF (NV) is not an ARMv3 instruction"
            }
            Self::BranchExchange => "BX is ARMv4+",
            Self::BranchExchangeLink => "BLX is ARMv5+",
            Self::CountLeadingZeros => "CLZ is ARMv5+",
            Self::Breakpoint => "BKPT is ARMv5+",
            Self::Swap => "SWP/SWPB is outside the ARM60 subset used by the 3DO firmware",
            Self::LongMultiply => "long multiply (UMULL/UMLAL/SMULL/SMLAL) is ARMv4+",
            Self::HalfwordTransfer => {
                "halfword/signed transfer or LDRD/STRD (LDRH/STRH/LDRSB/LDRSH) is ARMv4+"
            }
        }
    }
}

/// Decode one ARM (32-bit) instruction word. Returns `None` when the word
/// uses no ARMv4+ feature.
pub fn check(word: u32) -> Option<Issue> {
    if word >> 28 == 0xF {
        return Some(Issue::ReservedCondition);
    }
    if word & 0x0FFF_FFF0 == 0x012F_FF10 {
        return Some(Issue::BranchExchange);
    }
    if word & 0x0FFF_FFF0 == 0x012F_FF30 {
        return Some(Issue::BranchExchangeLink);
    }
    if word & 0x0FFF_0FF0 == 0x016F_0F10 {
        return Some(Issue::CountLeadingZeros);
    }
    if word & 0x0FF0_00F0 == 0x0120_0070 {
        return Some(Issue::Breakpoint);
    }
    let opcode = (word >> 26) & 0b11;
    if opcode == 0 && (word >> 25) & 1 == 0 && (word >> 4) & 1 == 1 {
        // bits 7-4 select a multiply/swap or extra-transfer group.
        if (word >> 7) & 1 == 1 {
            match (word >> 5) & 0b11 {
                0 => match (word >> 23) & 0b11 {
                    0b01 => return Some(Issue::LongMultiply),
                    0b10 => return Some(Issue::Swap),
                    _ => {}
                },
                _ => return Some(Issue::HalfwordTransfer),
            }
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Violation {
    pub address: u32,
    pub word: u32,
    pub issue: Issue,
}

impl Violation {
    pub fn describe(&self) -> String {
        format!(
            "{} at {:#010x} (word {:#010x})",
            self.issue.as_str(),
            self.address,
            self.word
        )
    }
}

/// Scan big-endian ARM code. `base` is the virtual address of the first word.
pub fn scan(code: &[u8], base: u32) -> Result<Vec<Violation>, String> {
    if code.len() % 4 != 0 {
        return Err(format!("code length {} is not a multiple of 4", code.len()));
    }
    let mut violations = Vec::new();
    for (index, chunk) in code.chunks_exact(4).enumerate() {
        let word = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        if let Some(issue) = check(word) {
            violations.push(Violation {
                address: base.wrapping_add((index as u32) * 4),
                word,
                issue,
            });
        }
    }
    Ok(violations)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Words assembled with arm-none-eabi-as for the ARM60 target.
    const ARM60_OK: &[u32] = &[
        0xE1A0_0000, // mov r0, r0
        0xE1A0_0100, // mov r0, r0, lsl #2
        0xE591_0004, // ldr r0, [r1, #4]
        0xE781_0002, // str r0, [r1, r2]
        0xE890_000F, // ldmia r0, {r0-r3}
        0xE92D_40F0, // stmdb sp!, {r4-r7, lr}
        0xE000_0291, // mul r0, r1, r2
        0xE020_3291, // mla r0, r1, r2, r3
        0xEAFF_FFFE, // b .
        0xEBFF_FFFE, // bl .
        0xEF00_0000, // swi #0
        0xE10F_0000, // mrs r0, cpsr
        0xE321_F0D3, // msr cpsr_c, #0xd3
        0xE51F_F004, // ldr pc, [pc, #-4]
    ];

    #[test]
    fn accepts_armv3_instructions() {
        for word in ARM60_OK {
            assert_eq!(check(*word), None, "rejected {word:#010x}");
        }
    }

    #[test]
    fn rejects_armv4_and_later_instructions() {
        for (word, issue) in [
            (0xE12F_FF10, Issue::BranchExchange),     // bx r0
            (0xE12F_FF30, Issue::BranchExchangeLink), // blx r0
            (0xE16F_0F10, Issue::CountLeadingZeros),  // clz r0, r0
            (0xE120_0070, Issue::Breakpoint),         // bkpt #0
            (0xE101_0092, Issue::Swap),               // swp r0, r2, [r1]
            (0xE141_0092, Issue::Swap),               // swpb r0, r2, [r1]
            (0xE081_0392, Issue::LongMultiply),       // umull r0, r1, r2, r3
            (0xE0C1_0392, Issue::LongMultiply),       // smull r0, r1, r2, r3
            (0xE1D1_00B0, Issue::HalfwordTransfer),   // ldrh r0, [r1]
            (0xE1C1_00B0, Issue::HalfwordTransfer),   // strh r0, [r1]
            (0xE1D1_00D0, Issue::HalfwordTransfer),   // ldrsb r0, [r1]
            (0xE1D1_00F0, Issue::HalfwordTransfer),   // ldrsh r0, [r1]
            (0xE1C1_00D0, Issue::HalfwordTransfer),   // ldrd r0, [r1]
            (0xE1C1_00F0, Issue::HalfwordTransfer),   // strd r0, [r1]
            (0xF000_0000, Issue::ReservedCondition),  // NV condition
        ] {
            assert_eq!(check(word), Some(issue), "accepted {word:#010x}");
        }
    }

    #[test]
    fn scans_words_with_addresses() {
        let mut code = Vec::new();
        code.extend_from_slice(&0xE1A0_0000u32.to_be_bytes());
        code.extend_from_slice(&0xE12F_FF10u32.to_be_bytes());
        code.extend_from_slice(&0xE1D1_00B0u32.to_be_bytes());
        let violations = scan(&code, 0x0300_2000).unwrap();
        assert_eq!(violations.len(), 2);
        assert_eq!(violations[0].address, 0x0300_2004);
        assert_eq!(violations[0].issue, Issue::BranchExchange);
        assert_eq!(violations[1].address, 0x0300_2008);
        assert_eq!(violations[1].issue, Issue::HalfwordTransfer);
    }

    #[test]
    fn rejects_unaligned_code() {
        assert!(scan(&[0, 0, 0], 0).is_err());
    }
}
