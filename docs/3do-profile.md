# 3DO platform profile

Structural validation for 3DO boot ROM images and the ARM ELF images they are
built from. The 3DO uses an **ARM60** (ARMv3, big endian) with a 1 MiB boot ROM
mapped at `0x03000000`.

This profile checks layout and encoding. It does not execute firmware, prove
hardware compatibility, or authenticate a ROM.

## Memory map

| Region | Range | Notes |
| --- | --- | --- |
| DRAM | `0x00000000`..`0x00800000` max | 1-8 MiB decoded at runtime from MADAM MSYS |
| Staging | `0x000A0000`.. | component load window; capacity is DRAM-dependent |
| Banked stacks | `DRAM_top-0x14000`..`DRAM_top` | FIQ/IRQ/ABT/UND below the top, SVC at the top |
| Boot ROM | `0x03000000`..`0x03100000` | 1 MiB, also aliased at address 0 until the first DRAM write |

Low-page layout used by the boot contract:

| Address | Meaning |
| --- | --- |
| `0x000` | exception vector table (8 ARM words) |
| `0x028`-`0x060` | boot cells shared with the disc OS |
| `0x100` | `BootData` |
| `0x120` | volume label copy |
| `0x200` | dipir service table (11 words) and resident blob |
| `0x3000` | boot log; the resident blob must stay below it |
| `0x10000` | lowest address the component loader accepts |

ROM layout:

| Offset | Meaning |
| --- | --- |
| `0x00000` | reset entry |
| `0x01000` | RomTag table (32-byte records, zero subsystem terminates) |
| `0x02000` | boot code |
| `0x1F000` | kernel placeholder header (referenced by `ROM_KERNEL_CD`) |

The dipir table has 11 words: six service branches, the literal entry count
(11), three more service branches, and the disc OS version service. Services
may be a branch into the resident blob or NULL.

## CLI

```sh
# ROM only
cargo run -- validate-3do --rom oss-3do-bios.bin

# ROM and the ELF it was linked from, with cross-checks
cargo run -- validate-3do --rom oss-3do-bios.bin --elf oss-3do-bios.elf

# Machine-readable report
cargo run -- validate-3do --rom oss-3do-bios.bin --elf oss-3do-bios.elf --json

# Reproducible-build comparison against a reference image
cargo run -- validate-3do --rom oss-3do-bios.bin --compare reference.bin
```

The process exits with status 1 when any check fails. Warnings and skips do not
fail the run: a warning records something that is valid but noteworthy (for
example exception vectors that are unhandled in the ROM image), and a skip
records a check whose input was not supplied (for example no ELF).

## Checks

ROM (always run):

| ID | Checks |
| --- | --- |
| `rom.sha256` | SHA-256 of the image |
| `rom.size` | exactly 1 MiB |
| `rom.placement` | ROM window and kernel placeholder fit the map |
| `rom.vector_table` | reset vector is installed; every vector is a branch or `LDR pc` targeting ROM/DRAM |
| `rom.romtag_table` | table terminates within `0x100` bytes |
| `rom.romtag_records` | unique `(subsystem, type)` records, ranges inside the ROM |
| `rom.dipir_tag` | one `ROM_DIPIR` record, destination `0x200`, range valid |
| `rom.dipir_table` | 11 entries, count word 11, services branch into the blob |
| `rom.kernel_tag` | one `ROM_KERNEL_CD` record at `0x1F000`, size `0x100` |
| `rom.padding` | used extent and zero-filled tail |
| `rom.reproducible` | byte equality with `--compare` (when supplied) |

ELF (when `--elf` is supplied):

| ID | Checks |
| --- | --- |
| `elf.header`, `elf.endianness`, `elf.machine`, `elf.type` | ELF32, big endian, ARM, executable |
| `elf.entry`, `elf.entry_segment` | entry is `0x03000000` in an executable segment |
| `elf.program_headers`, `elf.segment_overlaps` | `PT_LOAD` bounds, `p_filesz <= p_memsz`, ROM load addresses, low-DRAM copy targets |
| `elf.sections`, `elf.section_overlaps` | allocated sections are placed in ROM/DRAM without overlap |
| `elf.memory_map` | no section overlaps staging or the banked stack reserve (at 1 MiB, the tightest DRAM) |
| `elf.resident`, `elf.resident_load`, `elf.resident_symbols` | resident blob at `0x200`, stored in ROM, symbols agree |
| `elf.dipir_table` | service table inside `.resident` |
| `elf.exception_vectors` | eight `vec_*` entry points, ascending and in range |
| `elf.isa_armv3` | no ARMv4+ instructions in code ranges |

ARMv3 validation scans only code: ARM mapping symbols (`$a`) when the section
has them, otherwise function symbols. It rejects `BX`, `BLX`, `CLZ`, `BKPT`,
halfword/signed transfers, long multiplies, the reserved condition field
`0xF`, and `SWP`/`SWPB` (the ARM60 subset used by the reference 3DO firmware
does not use them). Undefined encodings are not rejected, because literal
pools can contain words that look like them.

Cross-checks (`cross.resident`, `cross.kernel`) compare the RomTag records with
the ELF resident and kernel-placeholder sections.

## JSON report

Every check is an object with a stable `id`, a `status` (`pass`, `fail`,
`warn` or `skip`) and a human-readable `detail`:

```json
{
  "platform": "3do",
  "status": "pass",
  "summary": { "pass": 29, "fail": 0, "warn": 1, "skip": 0 },
  "checks": [
    { "id": "rom.size", "status": "pass", "detail": "1048576 bytes (1 MiB)" }
  ]
}
```

## Limits

- Structural checks only: no emulation, execution or timing.
- DRAM size is decoded at runtime; memory-map checks use the 1 MiB minimum,
  which is the tightest case.
- The RomTag reserved bytes are not interpreted.
- ELF debug sections are ignored; only allocated sections are placed.
- A passing report is not a hardware compatibility or security claim.
