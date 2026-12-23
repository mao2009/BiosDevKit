//! 3DO platform profile: ARM60 (ARMv3, big endian) boot ROM validation.
//!
//! The profile encodes the public 3DO boot contract used by the OSS 3DO boot
//! ROM: a 1 MiB boot ROM mapped at `0x03000000` (also aliased at address zero
//! until the first DRAM write), 1-8 MiB of DRAM, a staging window at
//! `0xA0000`, a resident dipir blob copied to `0x200`, and banked exception
//! stacks at the top of DRAM.
//!
//! These checks are structural. They do not execute the ROM, prove hardware
//! compatibility, or authenticate firmware.

use self::elf32::{
    Elf32, SectionHeader, Symbol, EM_ARM, ET_EXEC, PF_X, PT_LOAD, SHF_ALLOC, SHF_EXECINSTR,
    SHT_NOBITS,
};
use super::{Endianness, PlatformProfile, Report, Status};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::ops::Range;

pub mod armv3;
pub mod elf32;

/// The 3DO machine profile.
pub struct Profile;

impl PlatformProfile for Profile {
    const ID: &'static str = "3do";
    const ARCHITECTURE: &'static str = "armv3";
    const ENDIANNESS: Endianness = Endianness::Big;
}

impl Profile {
    pub const ROM_BASE: u32 = 0x0300_0000;
    pub const ROM_SIZE: u32 = 1 << 20;
    pub const ROM_END: u32 = Self::ROM_BASE + Self::ROM_SIZE;

    pub const DRAM_BASE: u32 = 0;
    /// `start.S` accepts 1-8 MiB decoded from MADAM MSYS.
    pub const DRAM_MIN_SIZE: u32 = 1 << 20;
    pub const DRAM_MAX_SIZE: u32 = 8 << 20;

    /// Component staging window. The loader rejects destinations inside the
    /// banked-stack reserve, so staging capacity is DRAM-relative.
    pub const STAGING_BASE: u32 = 0xA0000;
    /// Lowest destination the loader accepts for a component.
    pub const LOAD_MIN_ADDRESS: u32 = 0x1_0000;

    /// Banked exception stacks: FIQ, IRQ, ABT and UND below the top, SVC at
    /// the top. Everything in this reserve is off limits to loaded data.
    pub const STACK_RESERVE_SIZE: u32 = 0x14_000;

    pub const RESIDENT_BASE: u32 = 0x200;
    /// Boot log starts at `0x3000`; the resident blob must stay below it.
    pub const RESIDENT_WINDOW_END: u32 = 0x3000;
    pub const BOOT_LOG_BASE: u32 = 0x3000;
    pub const BOOT_LOG_LIMIT: u32 = 0x4000;

    pub const ROMTAG_BLOCK: u32 = 0x1000;
    pub const ROMTAG_ENTRY_SIZE: u32 = 32;
    pub const ROMTAG_TABLE_MAX: u32 = 0x100;

    pub const KERNEL_PLACEHOLDER: u32 = 0x0301_F000;
    pub const KERNEL_HEADER_SIZE: u32 = 0x100;

    pub const DIPIR_ENTRY_COUNT: u32 = 11;
    pub const DIPIR_TABLE_SIZE: u32 = Self::DIPIR_ENTRY_COUNT * 4;

    pub const VECTOR_COUNT: usize = 8;
    pub const VECTOR_TABLE_SIZE: u32 = Self::VECTOR_COUNT as u32 * 4;

    /// Boot cells shared with the disc OS (see `docs/3do-profile.md`).
    pub const BOOT_CELLS: &'static [(u32, &'static str)] = &[
        (0x28, "kernel AIF address"),
        (0x2C, "RomTag table pointer"),
        (0x30, "warm reset entry"),
        (0x34, "boot sentinel 0xB00710AD"),
        (0x38, "timing family"),
        (0x3C, "overlay release scratch"),
        (0x40, "pending resident reset continuation"),
        (0x60, "decoded DRAM size"),
        (0x100, "BootData"),
        (0x120, "volume label copy"),
        (0x200, "dipir service table"),
        (0x3000, "boot log"),
    ];

    /// Address range reserved for the banked exception stacks.
    pub fn stack_reserve(dram_size: u32) -> Range<u32> {
        let top = Self::DRAM_BASE.saturating_add(dram_size);
        top.saturating_sub(Self::STACK_RESERVE_SIZE)..top
    }

    /// Bytes available to component staging below the stack reserve.
    pub fn staging_capacity(dram_size: u32) -> u32 {
        Self::stack_reserve(dram_size)
            .start
            .saturating_sub(Self::STAGING_BASE)
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn be32(data: &[u8], offset: usize) -> Result<u32, String> {
    let bytes: [u8; 4] = data
        .get(offset..offset + 4)
        .ok_or_else(|| format!("truncated big-endian u32 at offset {offset:#x}"))?
        .try_into()
        .map_err(|_| format!("truncated big-endian u32 at offset {offset:#x}"))?;
    Ok(u32::from_be_bytes(bytes))
}

fn in_rom(start: u32, length: u32) -> bool {
    start
        .checked_add(length)
        .is_some_and(|end| start >= Profile::ROM_BASE && end <= Profile::ROM_END)
}

fn in_dram(start: u32, length: u32) -> bool {
    start
        .checked_add(length)
        .is_some_and(|end| end <= Profile::DRAM_MAX_SIZE)
}

fn in_low_dram(start: u32, length: u32) -> bool {
    start
        .checked_add(length)
        .is_some_and(|end| end <= Profile::STAGING_BASE)
}

/// A vector or service-table target may live in the ROM image or in DRAM.
fn is_executable_address(address: u32) -> bool {
    (Profile::ROM_BASE..Profile::ROM_END).contains(&address)
        || (Profile::DRAM_BASE..Profile::DRAM_MAX_SIZE).contains(&address)
}

/// Target of an ARM branch (`B`/`BL`) at `address`.
fn branch_target(word: u32, address: u32) -> Option<u32> {
    if (word >> 25) & 0b111 == 0b101 {
        let immediate = ((word & 0x00FF_FFFF) << 8) as i32 >> 6;
        Some(address.wrapping_add(8).wrapping_add(immediate as u32))
    } else {
        None
    }
}

/// Build a branch word from `address` to `target` (test and doc helper).
pub fn branch_word(address: u32, target: u32) -> u32 {
    let immediate = (target as i32 - (address as i32 + 8)) / 4;
    0xEA00_0000 | (immediate as u32 & 0x00FF_FFFF)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VectorSummary {
    pub installed: usize,
    pub unhandled: usize,
    /// Slots occupied by the literal of a preceding `LDR pc` vector.
    pub literal_slots: usize,
    pub targets: Vec<u32>,
}

/// Validate an 8-entry ARM exception vector table stored at `table_address`
/// inside `image` (whose first byte has address `image_base`).
///
/// A zero word means "unhandled"; that is an error for the reset vector and a
/// warning-level result otherwise. Non-zero entries must be an ARM branch or
/// `LDR pc, [pc, #±offset]` whose target lies in ROM or DRAM.
pub fn validate_vector_table(
    image: &[u8],
    image_base: u32,
    table_address: u32,
) -> Result<VectorSummary, String> {
    let table_offset = table_address
        .checked_sub(image_base)
        .ok_or("vector table is below the image base")? as usize;
    let mut summary = VectorSummary {
        installed: 0,
        unhandled: 0,
        literal_slots: 0,
        targets: Vec::new(),
    };
    // Slots that hold the literal of a preceding `LDR pc` vector. The
    // literal may be anywhere later in the table, not only the next word.
    let mut literal_slots = [false; Profile::VECTOR_COUNT];
    for index in 0..Profile::VECTOR_COUNT {
        let address = table_address.wrapping_add(index as u32 * 4);
        let word = be32(image, table_offset + index * 4)
            .map_err(|_| format!("vector {index} is outside the image"))?;
        if literal_slots[index] {
            summary.literal_slots += 1;
            continue;
        }
        if word == 0 {
            if index == 0 {
                return Err("reset vector is zero".into());
            }
            summary.unhandled += 1;
            continue;
        }
        let target = if let Some(target) = branch_target(word, address) {
            target
        } else if word & 0x0F7F_F000 == 0x051F_F000 {
            let offset = (word & 0xFFF) as i32;
            let literal = if word & (1 << 23) != 0 {
                address.wrapping_add(8).wrapping_add(offset as u32)
            } else {
                address.wrapping_add(8).wrapping_sub(offset as u32)
            };
            let literal_offset = literal
                .checked_sub(image_base)
                .ok_or_else(|| format!("vector {index} literal is below the image base"))?
                as usize;
            if let Some(delta) = literal.checked_sub(table_address) {
                if delta % 4 == 0 {
                    let slot = (delta / 4) as usize;
                    if slot < Profile::VECTOR_COUNT && slot > index {
                        literal_slots[slot] = true;
                    }
                }
            }
            be32(image, literal_offset)
                .map_err(|_| format!("vector {index} literal is outside the image"))?
        } else {
            return Err(format!(
                "vector {index} is neither an ARM branch nor LDR pc: {word:#010x}"
            ));
        };
        if !is_executable_address(target) {
            return Err(format!(
                "vector {index} targets {target:#010x}, outside ROM and DRAM"
            ));
        }
        summary.installed += 1;
        summary.targets.push(target);
    }
    Ok(summary)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RomTag {
    pub subsystem: u8,
    pub kind: u8,
    /// Offset relative to the RomTag block.
    pub offset: u32,
    pub size: u32,
    pub extra: u32,
}

fn parse_romtags(image: &[u8]) -> Result<Vec<RomTag>, String> {
    let block = Profile::ROMTAG_BLOCK as usize;
    let limit = block + Profile::ROMTAG_TABLE_MAX as usize;
    let mut tags = Vec::new();
    let mut offset = block;
    while offset + Profile::ROMTAG_ENTRY_SIZE as usize <= limit {
        let entry = image
            .get(offset..offset + Profile::ROMTAG_ENTRY_SIZE as usize)
            .ok_or_else(|| format!("RomTag entry at {offset:#x} is outside the image"))?;
        if entry[0] == 0 {
            if tags.is_empty() {
                return Err("RomTag table is empty".into());
            }
            return Ok(tags);
        }
        tags.push(RomTag {
            subsystem: entry[0],
            kind: entry[1],
            offset: be32(entry, 8)?,
            size: be32(entry, 12)?,
            extra: be32(entry, 16)?,
        });
        offset += Profile::ROMTAG_ENTRY_SIZE as usize;
    }
    Err(format!(
        "RomTag table does not terminate within {:#x} bytes",
        Profile::ROMTAG_TABLE_MAX
    ))
}

/// Validate the 11-word dipir service table that starts at `base`.
///
/// `blob` is the resident code image; `resident_size` is its full extent.
/// Every non-NULL service word must be an ARM branch into the blob, and the
/// entry-count word must be 11. A zero word is a NULL service and is allowed.
pub fn validate_dipir_table(blob: &[u8], base: u32, resident_size: u32) -> Result<(), String> {
    if base != Profile::RESIDENT_BASE {
        return Err(format!(
            "dipir table is at {base:#x}, expected {:#x}",
            Profile::RESIDENT_BASE
        ));
    }
    if resident_size > Profile::RESIDENT_WINDOW_END - Profile::RESIDENT_BASE {
        return Err(format!(
            "resident blob {resident_size:#x} overlaps the boot log at {:#x}",
            Profile::BOOT_LOG_BASE
        ));
    }
    if blob.len() < Profile::DIPIR_TABLE_SIZE as usize {
        return Err(format!(
            "resident blob is {} bytes, shorter than the dipir table",
            blob.len()
        ));
    }
    let count = be32(blob, 0x18)?;
    if count != Profile::DIPIR_ENTRY_COUNT {
        return Err(format!(
            "dipir entry count {count} != {}",
            Profile::DIPIR_ENTRY_COUNT
        ));
    }
    for index in 0..Profile::DIPIR_ENTRY_COUNT {
        if index == 6 {
            continue;
        }
        let word = be32(blob, index as usize * 4)?;
        if word == 0 {
            continue;
        }
        let address = base + index * 4;
        let target = branch_target(word, address).ok_or_else(|| {
            format!(
                "dipir entry {index} (+{:#04x}) is not an ARM branch: {word:#010x}",
                index * 4
            )
        })?;
        if target < base || target >= base + resident_size {
            return Err(format!(
                "dipir entry {index} branches to {target:#010x}, outside the resident blob"
            ));
        }
    }
    Ok(())
}

/// Compare two ROM images for a reproducible build.
pub fn compare_roms(reference: &[u8], candidate: &[u8]) -> super::Check {
    let reference_sha = sha256_hex(reference);
    let candidate_sha = sha256_hex(candidate);
    let id = "rom.reproducible";
    if reference == candidate {
        return super::Check {
            id,
            status: Status::Pass,
            detail: format!("identical images, SHA-256 {reference_sha}"),
        };
    }
    let first_difference = reference
        .iter()
        .zip(candidate)
        .position(|(a, b)| a != b)
        .unwrap_or_else(|| reference.len().min(candidate.len()));
    super::Check {
        id,
        status: Status::Fail,
        detail: format!(
            "images differ at offset {first_difference:#x}: reference {reference_sha}, candidate {candidate_sha} (lengths {} and {})",
            reference.len(),
            candidate.len()
        ),
    }
}

/// Validate a 1 MiB 3DO boot ROM image.
pub fn validate_rom(image: &[u8]) -> Report {
    let mut report = Report::new(Profile::ID);

    report.pass("rom.sha256", sha256_hex(image));
    if image.len() == Profile::ROM_SIZE as usize {
        report.pass("rom.size", format!("{} bytes (1 MiB)", image.len()));
    } else {
        report.fail(
            "rom.size",
            format!(
                "{} bytes, expected {} (1 MiB)",
                image.len(),
                Profile::ROM_SIZE
            ),
        );
    }
    if Profile::KERNEL_PLACEHOLDER + Profile::KERNEL_HEADER_SIZE <= Profile::ROM_END {
        report.pass(
            "rom.placement",
            format!(
                "ROM {:#010x}..{:#010x}; kernel placeholder {:#010x}",
                Profile::ROM_BASE,
                Profile::ROM_END,
                Profile::KERNEL_PLACEHOLDER
            ),
        );
    } else {
        report.fail(
            "rom.placement",
            "kernel placeholder is outside the ROM window",
        );
    }

    match validate_vector_table(image, Profile::ROM_BASE, Profile::ROM_BASE) {
        Ok(summary) => {
            let detail = format!(
                "{} installed, {} unhandled, {} literal slots; targets {:08X?}",
                summary.installed, summary.unhandled, summary.literal_slots, summary.targets
            );
            if summary.unhandled > 0 {
                report.warn("rom.vector_table", detail);
            } else {
                report.pass("rom.vector_table", detail);
            }
        }
        Err(error) => report.fail("rom.vector_table", error),
    }

    let tags = match parse_romtags(image) {
        Ok(tags) => {
            report.pass(
                "rom.romtag_table",
                format!("{} records, terminated", tags.len()),
            );
            Some(tags)
        }
        Err(error) => {
            report.fail("rom.romtag_table", error);
            None
        }
    };

    if let Some(tags) = tags {
        let mut seen = HashSet::new();
        let mut ranges_ok = true;
        for tag in &tags {
            if !seen.insert((tag.subsystem, tag.kind)) {
                report.fail(
                    "rom.romtag_records",
                    format!(
                        "duplicate RomTag subsystem {:#04x} type {:#04x}",
                        tag.subsystem, tag.kind
                    ),
                );
                ranges_ok = false;
            }
            // RomTag offsets are relative to the table block, so the ROM
            // range is [block + offset, block + offset + size).
            match Profile::ROMTAG_BLOCK
                .checked_add(tag.offset)
                .and_then(|start| start.checked_add(tag.size))
            {
                Some(end) if end <= Profile::ROM_SIZE => {}
                _ => {
                    report.fail(
                        "rom.romtag_records",
                        format!(
                            "RomTag {:#04x}/{:#04x} range {:#x}+{:#x} from block {:#x} is outside the ROM",
                            tag.subsystem,
                            tag.kind,
                            tag.offset,
                            tag.size,
                            Profile::ROMTAG_BLOCK
                        ),
                    );
                    ranges_ok = false;
                }
            }
        }
        if ranges_ok {
            report.pass("rom.romtag_records", "unique records within the ROM");
        }

        let dipir: Vec<&RomTag> = tags
            .iter()
            .filter(|tag| tag.subsystem == 0x10 && tag.kind == 0x20)
            .collect();
        match dipir.as_slice() {
            [] => report.fail("rom.dipir_tag", "no ROM_DIPIR (0x10/0x20) record"),
            [tag] => {
                let absolute = Profile::ROMTAG_BLOCK.checked_add(tag.offset);
                let end = absolute.and_then(|absolute| absolute.checked_add(tag.size));
                if tag.extra != Profile::RESIDENT_BASE {
                    report.fail(
                        "rom.dipir_tag",
                        format!(
                            "dipir destination {:#x} != {:#x}",
                            tag.extra,
                            Profile::RESIDENT_BASE
                        ),
                    );
                } else if !matches!(end, Some(end) if end <= Profile::ROM_SIZE) {
                    report.fail("rom.dipir_tag", "dipir record is outside the ROM");
                } else if tag.size < Profile::DIPIR_TABLE_SIZE {
                    report.fail(
                        "rom.dipir_tag",
                        format!(
                            "dipir record is {:#x} bytes, shorter than the service table",
                            tag.size
                        ),
                    );
                } else if end
                    .is_some_and(|end| end > Profile::KERNEL_PLACEHOLDER - Profile::ROM_BASE)
                {
                    report.fail(
                        "rom.dipir_tag",
                        "dipir record overlaps the kernel placeholder",
                    );
                } else if let Some(absolute) = absolute {
                    report.pass(
                        "rom.dipir_tag",
                        format!(
                            "resident {:#x} bytes at ROM offset {absolute:#x} ({:#010x}), loaded to {:#x}",
                            tag.size,
                            Profile::ROM_BASE + absolute,
                            tag.extra
                        ),
                    );
                    let start = absolute as usize;
                    let end = start + tag.size as usize;
                    match image
                        .get(start..end)
                        .ok_or_else(|| "resident record is outside the image".to_string())
                        .and_then(|blob| validate_dipir_table(blob, tag.extra, tag.size))
                    {
                        Ok(()) => report.pass(
                            "rom.dipir_table",
                            "11 entries, all services branch into the resident blob",
                        ),
                        Err(error) => report.fail("rom.dipir_table", error),
                    }
                } else {
                    report.fail("rom.dipir_tag", "dipir record address overflows the ROM");
                }
            }
            _ => report.fail("rom.dipir_tag", "multiple ROM_DIPIR records"),
        }

        let kernel: Vec<&RomTag> = tags
            .iter()
            .filter(|tag| tag.subsystem == 0x10 && tag.kind == 0x31)
            .collect();
        match kernel.as_slice() {
            [] => report.fail("rom.kernel_tag", "no ROM_KERNEL_CD (0x10/0x31) record"),
            [tag] => {
                let absolute = Profile::ROMTAG_BLOCK.checked_add(tag.offset);
                if absolute == Some(Profile::KERNEL_PLACEHOLDER - Profile::ROM_BASE)
                    && tag.size == Profile::KERNEL_HEADER_SIZE
                {
                    report.pass(
                        "rom.kernel_tag",
                        format!(
                            "placeholder header {:#x} bytes at {:#x}",
                            tag.size,
                            Profile::KERNEL_PLACEHOLDER - Profile::ROM_BASE
                        ),
                    );
                } else {
                    report.fail(
                        "rom.kernel_tag",
                        format!(
                            "kernel record block+{:#x}+{:#x}, expected {:#x}+{:#x}",
                            tag.offset,
                            tag.size,
                            Profile::KERNEL_PLACEHOLDER - Profile::ROM_BASE,
                            Profile::KERNEL_HEADER_SIZE
                        ),
                    );
                }
            }
            _ => report.fail("rom.kernel_tag", "multiple ROM_KERNEL_CD records"),
        }
    }

    let used = image
        .iter()
        .rposition(|&byte| byte != 0)
        .map_or(0, |offset| offset + 1);
    report.pass(
        "rom.padding",
        format!(
            "{used:#x} bytes used, {:#x} bytes zero padding",
            image.len().saturating_sub(used)
        ),
    );

    report
}

fn find_overlaps(ranges: &[(u32, u32, String)]) -> Vec<(String, String)> {
    let mut ranges: Vec<(u32, u32, String)> = ranges
        .iter()
        .filter(|(start, end, _)| end > start)
        .cloned()
        .collect();
    ranges.sort_by_key(|(start, _, _)| *start);
    let mut overlaps = Vec::new();
    for (index, first) in ranges.iter().enumerate() {
        for second in &ranges[index + 1..] {
            if second.0 >= first.1 {
                break;
            }
            overlaps.push((first.2.clone(), second.2.clone()));
        }
    }
    overlaps
}

/// Code ranges of an executable section, using ARM mapping symbols (`$a`)
/// when present and function symbols otherwise.
fn code_ranges(
    section: &SectionHeader,
    section_index: usize,
    section_length: u32,
    symbols: &[Symbol],
) -> Vec<(u32, u32)> {
    let section_end = section.addr.saturating_add(section_length);
    let mut markers: Vec<(u32, &str)> = symbols
        .iter()
        .filter(|symbol| symbol.is_mapping() && symbol.shndx as usize == section_index)
        .map(|symbol| (symbol.value, symbol.name.as_str()))
        .collect();
    if !markers.is_empty() {
        markers.sort_by_key(|(address, name)| (*address, *name));
        let mut ranges = Vec::new();
        for (index, (address, name)) in markers.iter().enumerate() {
            if *name != "$a" {
                continue;
            }
            let end = markers
                .get(index + 1)
                .map_or(section_end, |(next, _)| (*next).min(section_end));
            let start = (*address).max(section.addr);
            if start < end {
                ranges.push((start, end));
            }
        }
        return ranges;
    }
    symbols
        .iter()
        .filter(|symbol| symbol.is_function() && symbol.shndx as usize == section_index)
        .map(|symbol| {
            (
                symbol.value.max(section.addr),
                symbol.value.saturating_add(symbol.size).min(section_end),
            )
        })
        .filter(|(start, end)| start < end)
        .collect()
}

fn section_load_address(elf: &Elf32, section: &SectionHeader) -> Option<u32> {
    let end = section.addr.checked_add(section.size)?;
    elf.program_headers
        .iter()
        .find(|header| {
            header.p_type == PT_LOAD
                && section.addr >= header.vaddr
                && end <= header.vaddr.checked_add(header.filesz).unwrap_or(0)
        })
        .and_then(|header| {
            header
                .paddr
                .checked_add(section.addr.checked_sub(header.vaddr)?)
        })
}

/// Validate an ARM ELF32 firmware image for the 3DO memory map.
pub fn validate_elf(data: &[u8]) -> Report {
    let mut report = Report::new(Profile::ID);
    let elf = match Elf32::parse(data) {
        Ok(elf) => elf,
        Err(error) => {
            report.fail("elf.header", error);
            return report;
        }
    };

    report.pass(
        "elf.header",
        format!(
            "ELF32 {} endian, {} segments, {} sections",
            elf.endianness().as_str(),
            elf.program_headers.len(),
            elf.section_headers.len()
        ),
    );
    if elf.endianness() == <Profile as PlatformProfile>::ENDIANNESS {
        report.pass("elf.endianness", "big endian (ARM60)");
    } else {
        report.fail("elf.endianness", "3DO firmware must be big endian");
    }
    if elf.machine == EM_ARM {
        report.pass("elf.machine", "ARM");
    } else {
        report.fail("elf.machine", format!("machine {} is not ARM", elf.machine));
    }
    if elf.elf_type == ET_EXEC {
        report.pass("elf.type", "executable");
    } else {
        report.fail(
            "elf.type",
            format!("type {} is not executable", elf.elf_type),
        );
    }
    if elf.entry == Profile::ROM_BASE {
        report.pass("elf.entry", format!("{:#010x}", elf.entry));
    } else {
        report.fail(
            "elf.entry",
            format!(
                "entry {:#010x} != ROM base {:#010x}",
                elf.entry,
                Profile::ROM_BASE
            ),
        );
    }
    let entry_segment = elf.program_headers.iter().find(|header| {
        header.p_type == PT_LOAD
            && header.flags & PF_X != 0
            && elf.entry >= header.vaddr
            && elf.entry < header.vaddr.saturating_add(header.memsz)
    });
    if entry_segment.is_some() {
        report.pass("elf.entry_segment", "entry is inside an executable segment");
    } else {
        report.fail(
            "elf.entry_segment",
            "entry is not inside an executable PT_LOAD segment",
        );
    }

    let mut segment_ranges = Vec::new();
    let mut segment_errors = Vec::new();
    for (index, header) in elf.program_headers.iter().enumerate() {
        if header.p_type != PT_LOAD {
            continue;
        }
        let label = format!("segment {index}");
        if header.filesz > header.memsz {
            segment_errors.push(format!(
                "{label}: file size {:#x} exceeds memory size {:#x}",
                header.filesz, header.memsz
            ));
            continue;
        }
        if header.align != 0 && !header.align.is_power_of_two() {
            segment_errors.push(format!(
                "{label}: alignment {:#x} is not a power of two",
                header.align
            ));
        }
        match header.offset.checked_add(header.filesz) {
            Some(end) if end as usize <= data.len() => {}
            _ => segment_errors.push(format!("{label}: file range is outside the ELF")),
        }
        let memory_end = match header.vaddr.checked_add(header.memsz) {
            Some(end) => end,
            None => {
                segment_errors.push(format!("{label}: virtual range overflows"));
                continue;
            }
        };
        if header.memsz == 0 {
            continue;
        }
        if header.filesz > 0 {
            if !in_rom(header.paddr, header.filesz) {
                segment_errors.push(format!(
                    "{label}: load address {:#x}+{:#x} is outside the boot ROM",
                    header.paddr, header.filesz
                ));
            }
            if header.vaddr == header.paddr {
                // Identity-mapped ROM code or data.
            } else if in_low_dram(header.vaddr, header.memsz) {
                // Position-dependent blob copied to low DRAM.
            } else {
                segment_errors.push(format!(
                    "{label}: virtual address {:#x} is neither identity-mapped nor in the low DRAM copy window",
                    header.vaddr
                ));
            }
        } else if !in_dram(header.vaddr, header.memsz) {
            segment_errors.push(format!(
                "{label}: file-less memory range {:#x}+{:#x} is outside DRAM",
                header.vaddr, header.memsz
            ));
        }
        segment_ranges.push((header.vaddr, memory_end, label));
    }
    if segment_errors.is_empty() {
        report.pass("elf.program_headers", "PT_LOAD ranges are valid");
    } else {
        report.fail("elf.program_headers", segment_errors.join("; "));
    }
    let overlaps = find_overlaps(&segment_ranges);
    if overlaps.is_empty() {
        report.pass("elf.segment_overlaps", "no overlapping PT_LOAD segments");
    } else {
        report.fail(
            "elf.segment_overlaps",
            overlaps
                .iter()
                .map(|(a, b)| format!("{a} overlaps {b}"))
                .collect::<Vec<_>>()
                .join("; "),
        );
    }

    let mut section_ranges = Vec::new();
    let mut section_errors = Vec::new();
    for (index, section) in elf.section_headers.iter().enumerate() {
        if section.flags & SHF_ALLOC == 0 || section.size == 0 {
            continue;
        }
        let name = elf
            .section_name(index)
            .unwrap_or_else(|_| format!("section {index}"));
        let label = format!("{name} ({index})");
        let Some(end) = section.addr.checked_add(section.size) else {
            section_errors.push(format!("{label}: address range overflows"));
            continue;
        };
        if section.sh_type == SHT_NOBITS {
            if !in_dram(section.addr, section.size) {
                section_errors.push(format!(
                    "{label}: NOBITS range {:#x}+{:#x} is outside DRAM",
                    section.addr, section.size
                ));
            }
        } else {
            match section_load_address(&elf, section) {
                None => section_errors.push(format!(
                    "{label}: file-backed range {:#x}+{:#x} is not inside a PT_LOAD segment",
                    section.addr, section.size
                )),
                Some(load) => {
                    if !in_rom(load, section.size) {
                        section_errors.push(format!(
                            "{label}: load address {load:#x}+{:#x} is outside the boot ROM",
                            section.size
                        ));
                    }
                    if section.addr != load && !in_low_dram(section.addr, section.size) {
                        section_errors.push(format!(
                            "{label}: virtual address {:#x} is neither identity-mapped nor in the low DRAM copy window",
                            section.addr
                        ));
                    }
                }
            }
        }
        if in_rom(section.addr, section.size) || in_dram(section.addr, section.size) {
            section_ranges.push((section.addr, end, label));
        } else {
            section_errors.push(format!(
                "{label}: address {:#x}+{:#x} is outside ROM and DRAM",
                section.addr, section.size
            ));
        }
    }
    if section_errors.is_empty() {
        report.pass(
            "elf.sections",
            format!(
                "{} allocated sections are placed in ROM or DRAM",
                section_ranges.len()
            ),
        );
    } else {
        report.fail("elf.sections", section_errors.join("; "));
    }
    let overlaps = find_overlaps(&section_ranges);
    if overlaps.is_empty() {
        report.pass("elf.section_overlaps", "no overlapping allocated sections");
    } else {
        report.fail(
            "elf.section_overlaps",
            overlaps
                .iter()
                .map(|(a, b)| format!("{a} overlaps {b}"))
                .collect::<Vec<_>>()
                .join("; "),
        );
    }

    // Memory-map checks: staging window and banked stack reserve at the
    // smallest supported DRAM size, which is the tightest case.
    let reserve = Profile::stack_reserve(Profile::DRAM_MIN_SIZE);
    let capacity = Profile::staging_capacity(Profile::DRAM_MIN_SIZE);
    let map_errors: Vec<String> = section_ranges
        .iter()
        .filter_map(|(start, end, label)| {
            if *end > reserve.start && *start < reserve.end {
                Some(format!("{label} overlaps the banked stack reserve"))
            } else if *end > Profile::STAGING_BASE && *start < reserve.start {
                Some(format!("{label} overlaps the component staging window"))
            } else {
                None
            }
        })
        .collect();
    if map_errors.is_empty() && capacity > 0 && Profile::STAGING_BASE >= Profile::LOAD_MIN_ADDRESS {
        report.pass(
            "elf.memory_map",
            format!(
                "staging {:#x}..{:#x} ({capacity:#x} bytes), stack reserve {:#x}..{:#x} at 1 MiB DRAM",
                Profile::STAGING_BASE, reserve.start, reserve.start, reserve.end
            ),
        );
    } else {
        report.fail(
            "elf.memory_map",
            if map_errors.is_empty() {
                "staging window does not fit the memory map".to_string()
            } else {
                map_errors.join("; ")
            },
        );
    }

    let symbols = match elf.symbols() {
        Ok(symbols) => symbols,
        Err(error) => {
            report.fail("elf.symbols", error);
            Vec::new()
        }
    };

    match elf.find_section(".resident") {
        Ok(Some(index)) => {
            let section = elf.section_headers[index];
            let size = section.size;
            let section_end = section.addr.checked_add(size);
            let placement_ok = section.addr == Profile::RESIDENT_BASE
                && size >= Profile::DIPIR_TABLE_SIZE
                && section_end.is_some_and(|end| end <= Profile::RESIDENT_WINDOW_END);
            if placement_ok {
                report.pass(
                    "elf.resident",
                    format!(
                        ".resident {:#x} bytes at {:#x}, below the boot log",
                        size, section.addr
                    ),
                );
            } else {
                report.fail(
                    "elf.resident",
                    format!(
                        ".resident at {:#x}+{size:#x}, expected {:#x}..{:#x}",
                        section.addr,
                        Profile::RESIDENT_BASE,
                        Profile::RESIDENT_WINDOW_END
                    ),
                );
            }
            let load = section_load_address(&elf, &section);
            if let Some(load) = load {
                report.pass(
                    "elf.resident_load",
                    format!("stored at ROM {load:#010x}, copied to {:#x}", section.addr),
                );
            } else {
                report.fail("elf.resident_load", "no PT_LOAD segment maps .resident");
            }
            match elf.section_data(index) {
                Ok(blob) => match validate_dipir_table(blob, section.addr, size) {
                    Ok(()) => report.pass(
                        "elf.dipir_table",
                        "11 entries, all services branch into the resident blob",
                    ),
                    Err(error) => report.fail("elf.dipir_table", error),
                },
                Err(error) => report.fail("elf.dipir_table", error),
            }
            let named = |symbols: &[Symbol], name: &str| {
                symbols.iter().find(|symbol| symbol.name == name).cloned()
            };
            let start = named(&symbols, "__resident_start");
            let end = named(&symbols, "__resident_end");
            let declared_size = named(&symbols, "__resident_size");
            let declared_load = named(&symbols, "__resident_load");
            if let (Some(start), Some(end), Some(declared_size), Some(declared_load)) =
                (start, end, declared_size, declared_load)
            {
                let consistent = start.value == section.addr
                    && section_end == Some(end.value)
                    && declared_size.value == size
                    && load == Some(declared_load.value);
                if consistent {
                    report.pass(
                        "elf.resident_symbols",
                        format!(
                            "start {:#x}, size {:#x}, load {:#010x}",
                            start.value, size, declared_load.value
                        ),
                    );
                } else {
                    report.fail(
                        "elf.resident_symbols",
                        "resident start/end/size/load symbols disagree with .resident",
                    );
                }
            } else {
                report.warn(
                    "elf.resident_symbols",
                    "resident placement symbols are missing",
                );
            }
            let vector_names = [
                "vec_reset",
                "vec_undef",
                "vec_swi",
                "vec_pabt",
                "vec_dabt",
                "vec_addr",
                "vec_irq",
                "vec_fiq",
            ];
            let mut vector_errors = Vec::new();
            let mut previous = None;
            for name in vector_names {
                match named(&symbols, name) {
                    None => vector_errors.push(format!("{name} is missing")),
                    Some(symbol) => {
                        if symbol.value < section.addr
                            || section_end.is_none_or(|end| symbol.value >= end)
                            || symbol.value % 4 != 0
                        {
                            vector_errors.push(format!(
                                "{name} at {:#x} is outside the resident blob or unaligned",
                                symbol.value
                            ));
                        }
                        if previous.is_some_and(|previous| symbol.value <= previous) {
                            vector_errors.push(format!("{name} is not strictly ascending"));
                        }
                        previous = Some(symbol.value);
                    }
                }
            }
            if vector_errors.is_empty() {
                report.pass(
                    "elf.exception_vectors",
                    "8 resident vector entry points, ascending and in range",
                );
            } else {
                report.fail("elf.exception_vectors", vector_errors.join("; "));
            }
        }
        Ok(None) => report.skip("elf.resident", "no .resident section"),
        Err(error) => report.fail("elf.resident", error),
    }

    validate_isa(&elf, &symbols, &mut report);
    report
}

fn validate_isa(elf: &Elf32, symbols: &[Symbol], report: &mut Report) {
    let mut scanned = 0usize;
    let mut violations = Vec::new();
    let mut unscanned = Vec::new();
    for (index, section) in elf.section_headers.iter().enumerate() {
        if section.flags & (SHF_ALLOC | SHF_EXECINSTR) != (SHF_ALLOC | SHF_EXECINSTR)
            || section.sh_type == SHT_NOBITS
            || section.size == 0
        {
            continue;
        }
        let name = elf
            .section_name(index)
            .unwrap_or_else(|_| format!("section {index}"));
        let data = match elf.section_data(index) {
            Ok(data) => data,
            Err(error) => {
                report.fail("elf.isa_armv3", format!("{name}: {error}"));
                continue;
            }
        };
        let ranges = code_ranges(section, index, section.size, symbols);
        if ranges.is_empty() {
            unscanned.push(name);
            continue;
        }
        for (start, end) in ranges {
            let offset = start.saturating_sub(section.addr) as usize;
            let length = (end - start) as usize;
            let Some(code) = data.get(offset..offset + length) else {
                report.fail(
                    "elf.isa_armv3",
                    format!("{name}: code range {start:#x}..{end:#x} is outside the section"),
                );
                continue;
            };
            match armv3::scan(code, start) {
                Ok(found) => {
                    scanned += length / 4;
                    violations.extend(found);
                }
                Err(error) => report.fail("elf.isa_armv3", format!("{name}: {error}")),
            }
        }
    }
    if !violations.is_empty() {
        report.fail(
            "elf.isa_armv3",
            violations
                .iter()
                .take(8)
                .map(armv3::Violation::describe)
                .collect::<Vec<_>>()
                .join("; "),
        );
    } else if scanned == 0 {
        report.skip(
            "elf.isa_armv3",
            "no code ranges (mapping or function symbols) were available",
        );
    } else {
        report.pass(
            "elf.isa_armv3",
            format!("{scanned} ARM60 instruction words"),
        );
    }
    if !unscanned.is_empty() {
        report.warn(
            "elf.isa_coverage",
            format!("no code markers in {}", unscanned.join(", ")),
        );
    }
}

/// Cross-check a ROM image against the ELF image it was built from.
pub fn cross_check_rom_elf(rom: &[u8], elf_data: &[u8]) -> Report {
    let mut report = Report::new(Profile::ID);
    let tags = match parse_romtags(rom) {
        Ok(tags) => tags,
        Err(error) => {
            report.fail("cross.romtag", error);
            return report;
        }
    };
    let elf = match Elf32::parse(elf_data) {
        Ok(elf) => elf,
        Err(error) => {
            report.fail("cross.elf", error);
            return report;
        }
    };
    let dipir = tags
        .iter()
        .find(|tag| tag.subsystem == 0x10 && tag.kind == 0x20);
    let kernel = tags
        .iter()
        .find(|tag| tag.subsystem == 0x10 && tag.kind == 0x31);
    let resident = match elf.find_section(".resident") {
        Ok(Some(index)) => Some(elf.section_headers[index]),
        Ok(None) => None,
        Err(error) => {
            report.fail("cross.resident", error);
            None
        }
    };
    match (dipir, resident) {
        (Some(tag), Some(section)) => {
            let tag_load = Profile::ROMTAG_BLOCK.checked_add(tag.offset);
            let tag_address = tag_load.and_then(|load| Profile::ROM_BASE.checked_add(load));
            let section_load = section_load_address(&elf, &section);
            if section_load == tag_address && tag.size == section.size && tag.extra == section.addr
            {
                report.pass(
                    "cross.resident",
                    format!(
                        "RomTag {:#x}+{:#x} -> {:#x} matches .resident",
                        tag_load.unwrap_or_default(),
                        tag.size,
                        section.addr
                    ),
                );
            } else {
                report.fail(
                    "cross.resident",
                    format!(
                        "RomTag {:#x}+{:#x} -> {:#x} disagrees with .resident {}+{:#x} -> {:#x}",
                        tag_load.unwrap_or_default(),
                        tag.size,
                        tag.extra,
                        section_load.map_or("unmapped".to_string(), |load| format!("{load:#010x}")),
                        section.size,
                        section.addr
                    ),
                );
            }
        }
        _ => report.fail("cross.resident", "missing RomTag or .resident section"),
    }
    match (kernel, elf.find_section(".kernel_placeholder")) {
        (Some(tag), Ok(Some(index))) => {
            let tag_address = Profile::ROMTAG_BLOCK.checked_add(tag.offset);
            let tag_vma = tag_address.and_then(|address| Profile::ROM_BASE.checked_add(address));
            let section = elf.section_headers[index];
            if tag_vma == Some(section.addr) && tag.size == Profile::KERNEL_HEADER_SIZE {
                report.pass(
                    "cross.kernel",
                    format!(
                        "kernel placeholder {:#x} matches the ELF section",
                        tag_address.unwrap_or_default()
                    ),
                );
            } else {
                report.fail(
                    "cross.kernel",
                    format!(
                        "RomTag kernel {:#x}+{:#x} disagrees with ELF section {:#x}",
                        tag_address.unwrap_or_default(),
                        tag.size,
                        section.addr
                    ),
                );
            }
        }
        _ => report.fail(
            "cross.kernel",
            "missing RomTag or .kernel_placeholder section",
        ),
    }
    report
}

/// Validate a ROM alone, or a ROM and its ELF together with cross-checks.
pub fn validate(rom: &[u8], elf: Option<&[u8]>) -> Report {
    let mut report = validate_rom(rom);
    if let Some(elf) = elf {
        report.extend(validate_elf(elf));
        report.extend(cross_check_rom_elf(rom, elf));
    } else {
        report.skip("elf", "no ELF image supplied");
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platforms::three_do::elf32::fixture::{
        put_u16, put_u32, single_load, single_load_endian,
    };

    const RESIDENT_LOAD: u32 = 0x3000;
    const RESIDENT_SIZE: u32 = 0x154;

    fn write32(image: &mut [u8], offset: u32, value: u32) {
        let offset = offset as usize;
        image[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }

    fn write_tag(
        rom: &mut [u8],
        index: u32,
        subsystem: u8,
        kind: u8,
        offset: u32,
        size: u32,
        extra: u32,
    ) {
        let base = Profile::ROMTAG_BLOCK + index * Profile::ROMTAG_ENTRY_SIZE;
        rom[base as usize] = subsystem;
        rom[base as usize + 1] = kind;
        write32(rom, base + 8, offset);
        write32(rom, base + 12, size);
        write32(rom, base + 16, extra);
    }

    fn sample_rom() -> Vec<u8> {
        let mut rom = vec![0u8; Profile::ROM_SIZE as usize];
        // Reset: LDR pc, [pc, #-4] with a ROM literal.
        write32(&mut rom, 0, 0xE51F_F004);
        write32(&mut rom, 4, Profile::ROM_BASE + 0x2000);
        write_tag(
            &mut rom,
            0,
            0x10,
            0x20,
            RESIDENT_LOAD - Profile::ROMTAG_BLOCK,
            RESIDENT_SIZE,
            Profile::RESIDENT_BASE,
        );
        write_tag(
            &mut rom,
            1,
            0x10,
            0x31,
            (Profile::KERNEL_PLACEHOLDER - Profile::ROM_BASE) - Profile::ROMTAG_BLOCK,
            Profile::KERNEL_HEADER_SIZE,
            0,
        );
        for index in 0..Profile::DIPIR_ENTRY_COUNT {
            let address = Profile::RESIDENT_BASE + index * 4;
            let word = if index == 6 {
                Profile::DIPIR_ENTRY_COUNT
            } else {
                branch_word(address, 0x320)
            };
            write32(&mut rom, RESIDENT_LOAD + index * 4, word);
        }
        rom[(Profile::KERNEL_PLACEHOLDER - Profile::ROM_BASE) as usize] = 0xAA;
        rom
    }

    fn has(report: &Report, id: &str, status: Status) -> bool {
        report
            .checks
            .iter()
            .any(|check| check.id == id && check.status == status)
    }

    fn expect_fail(rom: &[u8], id: &str) {
        let report = validate_rom(rom);
        assert!(!report.passed(), "expected a failure for {id}");
        assert!(
            has(&report, id, Status::Fail),
            "missing {id} failure in {:?}",
            report.checks
        );
    }

    #[test]
    fn accepts_a_well_formed_rom() {
        let report = validate_rom(&sample_rom());
        assert!(report.passed(), "{:?}", report.checks);
        for id in [
            "rom.sha256",
            "rom.size",
            "rom.placement",
            "rom.romtag_table",
            "rom.romtag_records",
            "rom.dipir_tag",
            "rom.dipir_table",
            "rom.kernel_tag",
            "rom.padding",
        ] {
            assert!(has(&report, id, Status::Pass), "missing {id} pass");
        }
        // Only the reset vector is installed in the ROM image.
        assert!(has(&report, "rom.vector_table", Status::Warn));
    }

    #[test]
    fn rejects_wrong_size_and_bad_vectors() {
        expect_fail(&sample_rom()[..0x800], "rom.size");
        let mut rom = sample_rom();
        write32(&mut rom, 0, 0xFFFF_FFFF);
        expect_fail(&rom, "rom.vector_table");
        let mut rom = sample_rom();
        write32(&mut rom, 4, 0x0200_0000);
        expect_fail(&rom, "rom.vector_table");
        let mut rom = sample_rom();
        write32(&mut rom, 0, 0);
        write32(&mut rom, 4, 0);
        expect_fail(&rom, "rom.vector_table");
        let mut rom = sample_rom();
        write32(&mut rom, 4, 0x1234_5678);
        expect_fail(&rom, "rom.vector_table");
        let mut rom = sample_rom();
        write32(&mut rom, 4, branch_word(Profile::ROM_BASE + 4, 0x0200_0000));
        expect_fail(&rom, "rom.vector_table");
    }

    #[test]
    fn rejects_bad_romtag_tables() {
        let mut rom = sample_rom();
        for index in 0..8 {
            write_tag(&mut rom, index, 0x20, index as u8, 0, 0, 0);
        }
        expect_fail(&rom, "rom.romtag_table");

        let mut rom = sample_rom();
        write_tag(
            &mut rom,
            2,
            0x10,
            0x20,
            0x2000,
            RESIDENT_SIZE,
            Profile::RESIDENT_BASE,
        );
        expect_fail(&rom, "rom.dipir_tag");

        let mut rom = sample_rom();
        write_tag(&mut rom, 0, 0x10, 0x20, 0x2000, RESIDENT_SIZE, 0x100);
        expect_fail(&rom, "rom.dipir_tag");

        let mut rom = sample_rom();
        write_tag(
            &mut rom,
            0,
            0x10,
            0x20,
            0xFFFF0,
            RESIDENT_SIZE,
            Profile::RESIDENT_BASE,
        );
        expect_fail(&rom, "rom.romtag_records");

        let mut rom = sample_rom();
        write_tag(&mut rom, 1, 0x10, 0x31, 0, Profile::KERNEL_HEADER_SIZE, 0);
        expect_fail(&rom, "rom.kernel_tag");

        // offset + size fits in the ROM, but the range is relative to the
        // 0x1000 RomTag block, so it actually ends past the image.
        let mut rom = sample_rom();
        write_tag(&mut rom, 2, 0x20, 0x01, 0xFF000, 0x1000, 0);
        expect_fail(&rom, "rom.romtag_records");
    }

    #[test]
    fn malformed_romtag_offsets_fail_without_panicking() {
        let mut rom = sample_rom();
        write_tag(
            &mut rom,
            0,
            0x10,
            0x20,
            0xFFFF_FFF0,
            RESIDENT_SIZE,
            Profile::RESIDENT_BASE,
        );
        let report = validate_rom(&rom);
        assert!(!report.passed());
        assert!(has(&report, "rom.romtag_records", Status::Fail));
        assert!(has(&report, "rom.dipir_tag", Status::Fail));
        assert!(cross_check_rom_elf(&rom, &sample_elf())
            .checks
            .iter()
            .any(|check| { check.status == Status::Fail }));
    }

    #[test]
    fn rejects_bad_dipir_tables() {
        let mut rom = sample_rom();
        write32(&mut rom, RESIDENT_LOAD + 0x18, 10);
        expect_fail(&rom, "rom.dipir_table");

        let mut rom = sample_rom();
        write32(&mut rom, RESIDENT_LOAD, 0x1234_5678);
        expect_fail(&rom, "rom.dipir_table");

        let mut rom = sample_rom();
        write32(
            &mut rom,
            RESIDENT_LOAD,
            branch_word(Profile::RESIDENT_BASE, 0x100),
        );
        expect_fail(&rom, "rom.dipir_table");
    }

    #[test]
    fn dipir_table_helper_enforces_range_and_count() {
        let mut blob = vec![0u8; Profile::DIPIR_TABLE_SIZE as usize];
        write32(&mut blob, 0x18, Profile::DIPIR_ENTRY_COUNT);
        assert!(validate_dipir_table(&blob, Profile::RESIDENT_BASE, 0x300).is_ok());
        assert!(validate_dipir_table(&blob, 0x100, 0x300).is_err());
        assert!(validate_dipir_table(&blob, Profile::RESIDENT_BASE, 0x2F00).is_err());
        assert!(validate_dipir_table(&blob[..8], Profile::RESIDENT_BASE, 0x300).is_err());
        write32(&mut blob, 0x18, 12);
        assert!(validate_dipir_table(&blob, Profile::RESIDENT_BASE, 0x300).is_err());
    }

    #[test]
    fn vector_helper_accepts_dram_targets() {
        let mut image = vec![0u8; 0x100];
        write32(&mut image, 0, branch_word(0, 0x1000));
        let summary = validate_vector_table(&image, 0, 0).unwrap();
        assert_eq!(summary.installed, 1);
        assert_eq!(summary.unhandled, 7);
        assert_eq!(summary.literal_slots, 0);
        assert_eq!(summary.targets, vec![0x1000]);
    }

    #[test]
    fn vector_helper_accepts_non_adjacent_literals() {
        let mut image = vec![0u8; 0x100];
        // ldr pc, [pc, #4] at index 0: the literal is at index 3, not 1.
        write32(&mut image, 0, 0xE59F_F004);
        write32(&mut image, 4, branch_word(4, 0x1000));
        write32(&mut image, 8, branch_word(8, 0x1004));
        write32(&mut image, 12, 0x1008);
        let summary = validate_vector_table(&image, 0, 0).unwrap();
        assert_eq!(summary.installed, 3);
        assert_eq!(summary.literal_slots, 1);
        assert_eq!(summary.targets, vec![0x1008, 0x1000, 0x1004]);
    }

    #[test]
    fn memory_map_sizes_follow_dram() {
        assert_eq!(Profile::stack_reserve(1 << 20).start, 0xEC000);
        assert_eq!(Profile::staging_capacity(1 << 20), 0x4C000);
        assert_eq!(Profile::staging_capacity(2 << 20), 0x14C000);
        assert_eq!(Profile::staging_capacity(8 << 20), 0x74C000);
        assert!(Profile::stack_reserve(1 << 20).end == 1 << 20);
    }

    #[test]
    fn overlap_detection_ignores_empty_ranges() {
        let ranges = vec![
            (0x1000, 0x2000, "a".to_string()),
            (0x1800, 0x1900, "b".to_string()),
            (0x2000, 0x2000, "empty".to_string()),
            (0x3000, 0x3100, "c".to_string()),
        ];
        let overlaps = find_overlaps(&ranges);
        assert_eq!(overlaps, vec![("a".to_string(), "b".to_string())]);
    }

    #[test]
    fn reproducible_comparison_reports_first_difference() {
        let first = sample_rom();
        let check = compare_roms(&first, &first);
        assert_eq!(check.status, Status::Pass);
        let mut second = first.clone();
        second[4] ^= 1;
        let check = compare_roms(&first, &second);
        assert_eq!(check.status, Status::Fail);
        assert!(check.detail.contains("offset 0x4"));
        let check = compare_roms(&first, &first[..0x10]);
        assert_eq!(check.status, Status::Fail);
        assert!(check.detail.contains("lengths"));
    }

    #[test]
    fn sha256_matches_known_empty_digest() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    fn sample_elf() -> Vec<u8> {
        let code = 0xE1A0_0000u32.to_be_bytes();
        single_load(
            Profile::ROM_BASE,
            EM_ARM,
            Profile::ROM_BASE,
            Profile::ROM_BASE,
            PF_X,
            &code,
        )
    }

    /// ELF with a `.resident` section of `size` bytes and the matching
    /// placement symbols, so resident checks run against arbitrary sizes.
    fn resident_elf(size: u32) -> Vec<u8> {
        let endian = Endianness::Big;
        let mut image = vec![0u8; 0x300];
        image[..4].copy_from_slice(b"\x7fELF");
        image[4] = 1;
        image[5] = 2;
        image[6] = 1;
        put_u16(&mut image, 16, ET_EXEC, endian);
        put_u16(&mut image, 18, EM_ARM, endian);
        put_u32(&mut image, 20, 1, endian);
        put_u32(&mut image, 24, Profile::ROM_BASE, endian);
        put_u32(&mut image, 32, 0x200, endian);
        put_u16(&mut image, 40, 52, endian);
        put_u16(&mut image, 46, 40, endian);
        put_u16(&mut image, 48, 5, endian);
        put_u16(&mut image, 50, 4, endian);
        let shstr = b"\0.resident\0.symtab\0.strtab\0.shstrtab\0";
        image[0x100..0x100 + shstr.len()].copy_from_slice(shstr);
        let strtab =
            b"\0__resident_start\0__resident_end\0__resident_size\0__resident_load\0vec_reset\0";
        image[0x128..0x128 + strtab.len()].copy_from_slice(strtab);
        for (index, (name, value)) in [
            (1u32, 0x200u32),
            (18, 0x354),
            (33, 0x154),
            (49, 0x0300_7988),
            (65, 0x200),
        ]
        .iter()
        .enumerate()
        {
            let base = 0x180 + (index + 1) * 16;
            put_u32(&mut image, base, *name, endian);
            put_u32(&mut image, base + 4, *value, endian);
            put_u16(&mut image, base + 14, 1, endian);
        }
        let sections: [[u32; 10]; 5] = [
            [0; 10],
            [1, 1, 6, 0x200, 0x1000, size, 0, 0, 4, 0],
            [11, 2, 0, 0, 0x180, 96, 3, 6, 4, 16],
            [19, 3, 0, 0, 0x128, 75, 0, 0, 1, 0],
            [27, 3, 0, 0, 0x100, 37, 0, 0, 1, 0],
        ];
        for (index, fields) in sections.iter().enumerate() {
            for (field, value) in fields.iter().enumerate() {
                put_u32(&mut image, 0x200 + index * 40 + field * 4, *value, endian);
            }
        }
        image
    }

    #[test]
    fn oversized_resident_section_fails_without_panicking() {
        let report = validate_elf(&resident_elf(0xFFFF_FEFF));
        assert!(!report.passed());
        assert!(has(&report, "elf.resident", Status::Fail));
        assert!(has(&report, "elf.resident_symbols", Status::Fail));
        assert!(has(&report, "elf.exception_vectors", Status::Fail));
    }

    /// Executable ELF whose only function symbol starts before its section
    /// and ends past it, so the ISA scan offset used to underflow.
    fn early_symbol_elf() -> Vec<u8> {
        let endian = Endianness::Big;
        let mut image = vec![0u8; 0x2C8];
        image[..4].copy_from_slice(b"\x7fELF");
        image[4] = 1;
        image[5] = 2;
        image[6] = 1;
        put_u16(&mut image, 16, ET_EXEC, endian);
        put_u16(&mut image, 18, EM_ARM, endian);
        put_u32(&mut image, 20, 1, endian);
        put_u32(&mut image, 24, Profile::ROM_BASE, endian);
        put_u32(&mut image, 32, 0x200, endian);
        put_u16(&mut image, 40, 52, endian);
        put_u16(&mut image, 46, 40, endian);
        put_u16(&mut image, 48, 5, endian);
        put_u16(&mut image, 50, 4, endian);
        let shstr = b"\0.text\0.symtab\0.strtab\0.shstrtab\0";
        image[0x40..0x40 + shstr.len()].copy_from_slice(shstr);
        image[0x70..0x77].copy_from_slice(b"\0early\0");
        put_u32(&mut image, 0x80 + 16, 1, endian);
        // The symbol starts 0x100 bytes before .text and is 0x200 bytes long.
        put_u32(&mut image, 0x80 + 20, Profile::ROM_BASE - 0x100, endian);
        put_u32(&mut image, 0x80 + 24, 0x200, endian);
        image[0x80 + 28] = 0x12; // STT_FUNC, global
        put_u16(&mut image, 0x80 + 30, 1, endian);
        for word in image[0x100..0x200].chunks_exact_mut(4) {
            word.copy_from_slice(&0xE1A0_0000u32.to_be_bytes());
        }
        let sections: [[u32; 10]; 5] = [
            [0; 10],
            [1, 1, 6, Profile::ROM_BASE, 0x100, 0x100, 0, 0, 4, 0],
            [7, 2, 0, 0, 0x80, 32, 3, 1, 4, 16],
            [15, 3, 0, 0, 0x70, 7, 0, 0, 1, 0],
            [23, 3, 0, 0, 0x40, 35, 0, 0, 1, 0],
        ];
        for (index, fields) in sections.iter().enumerate() {
            for (field, value) in fields.iter().enumerate() {
                put_u32(&mut image, 0x200 + index * 40 + field * 4, *value, endian);
            }
        }
        image
    }

    #[test]
    fn clamps_symbol_ranges_before_isa_scan() {
        let report = validate_elf(&early_symbol_elf());
        assert!(
            has(&report, "elf.isa_armv3", Status::Pass),
            "{:?}",
            report.checks
        );
    }

    #[test]
    fn accepts_a_minimal_rom_elf() {
        let report = validate_elf(&sample_elf());
        assert!(report.passed(), "{:?}", report.checks);
        for id in [
            "elf.header",
            "elf.endianness",
            "elf.machine",
            "elf.type",
            "elf.entry",
            "elf.entry_segment",
            "elf.program_headers",
            "elf.segment_overlaps",
        ] {
            assert!(has(&report, id, Status::Pass), "missing {id} pass");
        }
        assert!(has(&report, "elf.resident", Status::Skip));
        assert!(has(&report, "elf.isa_armv3", Status::Skip));
    }

    #[test]
    fn rejects_bad_elf_headers_and_segments() {
        let mut elf = sample_elf();
        elf[18..20].copy_from_slice(&3u16.to_be_bytes());
        assert!(has(&validate_elf(&elf), "elf.machine", Status::Fail));

        let elf = single_load(
            Profile::ROM_BASE + 0x10,
            EM_ARM,
            Profile::ROM_BASE,
            Profile::ROM_BASE,
            PF_X,
            &[0; 4],
        );
        assert!(has(&validate_elf(&elf), "elf.entry", Status::Fail));

        let elf = single_load(
            Profile::ROM_BASE,
            EM_ARM,
            Profile::ROM_BASE,
            Profile::ROM_BASE,
            0,
            &[0; 4],
        );
        assert!(has(&validate_elf(&elf), "elf.entry_segment", Status::Fail));

        let elf = single_load(
            Profile::ROM_BASE,
            EM_ARM,
            Profile::ROM_BASE,
            0x0200_0000,
            PF_X,
            &[0; 4],
        );
        assert!(has(
            &validate_elf(&elf),
            "elf.program_headers",
            Status::Fail
        ));

        let elf = single_load(
            Profile::ROM_BASE,
            EM_ARM,
            0x0200_0000,
            Profile::ROM_BASE,
            PF_X,
            &[0; 4],
        );
        assert!(has(
            &validate_elf(&elf),
            "elf.program_headers",
            Status::Fail
        ));

        let elf = single_load_endian(
            Endianness::Little,
            Profile::ROM_BASE,
            EM_ARM,
            Profile::ROM_BASE,
            Profile::ROM_BASE,
            PF_X,
            &[0; 4],
        );
        assert!(has(&validate_elf(&elf), "elf.endianness", Status::Fail));

        assert!(has(&validate_elf(&[0; 8]), "elf.header", Status::Fail));
    }

    #[test]
    fn cross_check_reports_missing_resident() {
        let report = cross_check_rom_elf(&sample_rom(), &sample_elf());
        assert!(has(&report, "cross.resident", Status::Fail));
        assert!(has(&report, "cross.kernel", Status::Fail));

        let mut bad = sample_rom();
        bad[Profile::ROMTAG_BLOCK as usize] = 0;
        let report = cross_check_rom_elf(&bad, &sample_elf());
        assert!(has(&report, "cross.romtag", Status::Fail));
    }

    #[test]
    fn combined_validation_reports_skipped_elf() {
        let report = validate(&sample_rom(), None);
        assert!(report.passed());
        assert!(has(&report, "elf", Status::Skip));
    }
}
