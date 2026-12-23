//! Minimal ELF32 reader used by platform profiles.
//!
//! Only the structures a firmware-placement check needs are decoded: the
//! header, program headers, section headers and the symbol table. Every
//! offset and size is bounds-checked against the input; malformed files
//! return an error instead of panicking.

use crate::platforms::Endianness;

pub const ET_EXEC: u16 = 2;
pub const EM_ARM: u16 = 40;

pub const PT_LOAD: u32 = 1;

pub const SHT_SYMTAB: u32 = 2;
pub const SHT_STRTAB: u32 = 3;
pub const SHT_NOBITS: u32 = 8;

pub const SHF_WRITE: u32 = 0x1;
pub const SHF_ALLOC: u32 = 0x2;
pub const SHF_EXECINSTR: u32 = 0x4;

pub const STT_NOTYPE: u8 = 0;
pub const STT_FUNC: u8 = 2;

pub const PF_X: u32 = 0x1;

const ELF_HEADER_SIZE: usize = 52;
const PROGRAM_HEADER_SIZE: usize = 32;
const SECTION_HEADER_SIZE: usize = 40;
const SYMBOL_SIZE: usize = 16;

fn u16_at(data: &[u8], offset: usize, endian: Endianness) -> Result<u16, String> {
    let bytes: [u8; 2] = data
        .get(offset..offset + 2)
        .ok_or_else(|| format!("truncated u16 at file offset {offset:#x}"))?
        .try_into()
        .map_err(|_| format!("truncated u16 at file offset {offset:#x}"))?;
    Ok(match endian {
        Endianness::Little => u16::from_le_bytes(bytes),
        Endianness::Big => u16::from_be_bytes(bytes),
    })
}

fn u32_at(data: &[u8], offset: usize, endian: Endianness) -> Result<u32, String> {
    let bytes: [u8; 4] = data
        .get(offset..offset + 4)
        .ok_or_else(|| format!("truncated u32 at file offset {offset:#x}"))?
        .try_into()
        .map_err(|_| format!("truncated u32 at file offset {offset:#x}"))?;
    Ok(match endian {
        Endianness::Little => u32::from_le_bytes(bytes),
        Endianness::Big => u32::from_be_bytes(bytes),
    })
}

/// Read a NUL-terminated string from `table`, tolerating non-UTF-8 bytes.
fn c_string(table: &[u8], offset: usize) -> Result<String, String> {
    let rest = table
        .get(offset..)
        .ok_or_else(|| format!("string offset {offset:#x} outside table"))?;
    let end = rest
        .iter()
        .position(|&byte| byte == 0)
        .ok_or_else(|| format!("unterminated string at table offset {offset:#x}"))?;
    Ok(String::from_utf8_lossy(&rest[..end]).into_owned())
}

#[derive(Debug, Clone, Copy)]
pub struct ProgramHeader {
    pub p_type: u32,
    pub offset: u32,
    pub vaddr: u32,
    pub paddr: u32,
    pub filesz: u32,
    pub memsz: u32,
    pub flags: u32,
    pub align: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct SectionHeader {
    pub name_offset: u32,
    pub sh_type: u32,
    pub flags: u32,
    pub addr: u32,
    pub offset: u32,
    pub size: u32,
    pub link: u32,
    pub info: u32,
    pub addralign: u32,
    pub entsize: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    pub value: u32,
    pub size: u32,
    pub info: u8,
    pub shndx: u16,
}

impl Symbol {
    pub fn kind(&self) -> u8 {
        self.info & 0xf
    }

    pub fn is_function(&self) -> bool {
        self.kind() == STT_FUNC && self.size > 0
    }

    pub fn is_mapping(&self) -> bool {
        self.kind() == STT_NOTYPE && matches!(self.name.as_str(), "$a" | "$d" | "$t")
    }
}

pub struct Elf32<'a> {
    data: &'a [u8],
    endian: Endianness,
    pub entry: u32,
    pub elf_type: u16,
    pub machine: u16,
    pub program_headers: Vec<ProgramHeader>,
    pub section_headers: Vec<SectionHeader>,
    shstrndx: u16,
}

impl<'a> Elf32<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, String> {
        if data.len() < ELF_HEADER_SIZE {
            return Err(format!(
                "truncated ELF header: {} bytes, need {ELF_HEADER_SIZE}",
                data.len()
            ));
        }
        if &data[..4] != b"\x7fELF" {
            return Err("not an ELF file (bad magic)".into());
        }
        if data[4] != 1 {
            return Err(format!("unsupported ELF class {} (need 32-bit)", data[4]));
        }
        let endian = match data[5] {
            1 => Endianness::Little,
            2 => Endianness::Big,
            other => return Err(format!("unsupported ELF data encoding {other}")),
        };
        if data[6] != 1 {
            return Err(format!("unsupported ELF version {}", data[6]));
        }

        let elf_type = u16_at(data, 16, endian)?;
        let machine = u16_at(data, 18, endian)?;
        if u32_at(data, 20, endian)? != 1 {
            return Err("unsupported ELF header version".into());
        }
        let entry = u32_at(data, 24, endian)?;
        let phoff = u32_at(data, 28, endian)? as usize;
        let shoff = u32_at(data, 32, endian)? as usize;
        let ehsize = u16_at(data, 40, endian)? as usize;
        let phentsize = u16_at(data, 42, endian)? as usize;
        let phnum = u16_at(data, 44, endian)? as usize;
        let shentsize = u16_at(data, 46, endian)? as usize;
        let shnum = u16_at(data, 48, endian)? as usize;
        let shstrndx = u16_at(data, 50, endian)?;

        if ehsize < ELF_HEADER_SIZE {
            return Err(format!("ELF header size {ehsize} is too small"));
        }
        if phnum == 0xffff || shnum == 0xffff || shstrndx == 0xffff {
            return Err("extended ELF numbering is not supported".into());
        }

        let mut program_headers = Vec::new();
        if phnum > 0 {
            if phentsize < PROGRAM_HEADER_SIZE {
                return Err(format!(
                    "program header entry size {phentsize} is too small"
                ));
            }
            let end = phoff
                .checked_add(
                    phnum
                        .checked_mul(phentsize)
                        .ok_or("program header table size overflow")?,
                )
                .ok_or("program header table offset overflow")?;
            if end > data.len() {
                return Err(format!(
                    "program header table [{phoff:#x}, {end:#x}) is outside the file"
                ));
            }
            for index in 0..phnum {
                let base = phoff + index * phentsize;
                program_headers.push(ProgramHeader {
                    p_type: u32_at(data, base, endian)?,
                    offset: u32_at(data, base + 4, endian)?,
                    vaddr: u32_at(data, base + 8, endian)?,
                    paddr: u32_at(data, base + 12, endian)?,
                    filesz: u32_at(data, base + 16, endian)?,
                    memsz: u32_at(data, base + 20, endian)?,
                    flags: u32_at(data, base + 24, endian)?,
                    align: u32_at(data, base + 28, endian)?,
                });
            }
        }

        let mut section_headers = Vec::new();
        if shnum > 0 {
            if shentsize < SECTION_HEADER_SIZE {
                return Err(format!(
                    "section header entry size {shentsize} is too small"
                ));
            }
            let end = shoff
                .checked_add(
                    shnum
                        .checked_mul(shentsize)
                        .ok_or("section header table size overflow")?,
                )
                .ok_or("section header table offset overflow")?;
            if end > data.len() {
                return Err(format!(
                    "section header table [{shoff:#x}, {end:#x}) is outside the file"
                ));
            }
            for index in 0..shnum {
                let base = shoff + index * shentsize;
                section_headers.push(SectionHeader {
                    name_offset: u32_at(data, base, endian)?,
                    sh_type: u32_at(data, base + 4, endian)?,
                    flags: u32_at(data, base + 8, endian)?,
                    addr: u32_at(data, base + 12, endian)?,
                    offset: u32_at(data, base + 16, endian)?,
                    size: u32_at(data, base + 20, endian)?,
                    link: u32_at(data, base + 24, endian)?,
                    info: u32_at(data, base + 28, endian)?,
                    addralign: u32_at(data, base + 32, endian)?,
                    entsize: u32_at(data, base + 36, endian)?,
                });
            }
            if shstrndx as usize >= shnum {
                return Err(format!(
                    "section name table index {shstrndx} is outside {shnum} sections"
                ));
            }
        } else if shstrndx != 0 {
            return Err("section name table index set without sections".into());
        }

        Ok(Self {
            data,
            endian,
            entry,
            elf_type,
            machine,
            program_headers,
            section_headers,
            shstrndx,
        })
    }

    pub fn endianness(&self) -> Endianness {
        self.endian
    }

    pub fn section_data(&self, index: usize) -> Result<&'a [u8], String> {
        let section = self
            .section_headers
            .get(index)
            .ok_or_else(|| format!("section index {index} out of range"))?;
        if section.sh_type == SHT_NOBITS {
            return Ok(&[]);
        }
        let start = section.offset as usize;
        let end = start
            .checked_add(section.size as usize)
            .ok_or_else(|| format!("section {index} data size overflow"))?;
        self.data.get(start..end).ok_or_else(|| {
            format!("section {index} data [{start:#x}, {end:#x}) is outside the file")
        })
    }

    pub fn section_name(&self, index: usize) -> Result<String, String> {
        let section = self
            .section_headers
            .get(index)
            .ok_or_else(|| format!("section index {index} out of range"))?;
        if self.shstrndx == 0 {
            return Err("ELF has no section name table".into());
        }
        let names = self.section_data(self.shstrndx as usize)?;
        c_string(names, section.name_offset as usize)
    }

    pub fn find_section(&self, name: &str) -> Result<Option<usize>, String> {
        for index in 0..self.section_headers.len() {
            if self.section_name(index)? == name {
                return Ok(Some(index));
            }
        }
        Ok(None)
    }

    pub fn symbols(&self) -> Result<Vec<Symbol>, String> {
        let mut symbols = Vec::new();
        for (index, section) in self.section_headers.iter().enumerate() {
            if section.sh_type != SHT_SYMTAB {
                continue;
            }
            let table = self.section_data(index)?;
            let strings = self.section_data(section.link as usize)?;
            let entry_size = if section.entsize == 0 {
                SYMBOL_SIZE
            } else {
                section.entsize as usize
            };
            if entry_size < SYMBOL_SIZE {
                return Err(format!("symbol entry size {entry_size} is too small"));
            }
            if table.len() % entry_size != 0 {
                return Err(format!(
                    "symbol table size {} is not a multiple of {entry_size}",
                    table.len()
                ));
            }
            for entry in table.chunks_exact(entry_size) {
                symbols.push(Symbol {
                    name: c_string(strings, u32_at(entry, 0, self.endian)? as usize)?,
                    value: u32_at(entry, 4, self.endian)?,
                    size: u32_at(entry, 8, self.endian)?,
                    info: entry[12],
                    shndx: u16_at(entry, 14, self.endian)?,
                });
            }
        }
        Ok(symbols)
    }
}

/// Small ELF32 image builder shared with platform-profile tests.
#[cfg(test)]
pub(crate) mod fixture {
    use super::*;

    /// One file-backed `PT_LOAD` segment and no sections.
    pub fn single_load(
        entry: u32,
        machine: u16,
        vaddr: u32,
        paddr: u32,
        flags: u32,
        payload: &[u8],
    ) -> Vec<u8> {
        single_load_endian(
            Endianness::Big,
            entry,
            machine,
            vaddr,
            paddr,
            flags,
            payload,
        )
    }

    pub fn single_load_endian(
        endian: Endianness,
        entry: u32,
        machine: u16,
        vaddr: u32,
        paddr: u32,
        flags: u32,
        payload: &[u8],
    ) -> Vec<u8> {
        let payload_offset = (ELF_HEADER_SIZE + PROGRAM_HEADER_SIZE) as u32;
        let mut image = vec![0u8; payload_offset as usize + payload.len()];
        image[..4].copy_from_slice(b"\x7fELF");
        image[4] = 1;
        image[5] = match endian {
            Endianness::Little => 1,
            Endianness::Big => 2,
        };
        image[6] = 1;
        put_u16(&mut image, 16, ET_EXEC, endian);
        put_u16(&mut image, 18, machine, endian);
        put_u32(&mut image, 20, 1, endian);
        put_u32(&mut image, 24, entry, endian);
        put_u32(&mut image, 28, ELF_HEADER_SIZE as u32, endian);
        put_u16(&mut image, 40, ELF_HEADER_SIZE as u16, endian);
        put_u16(&mut image, 42, PROGRAM_HEADER_SIZE as u16, endian);
        put_u16(&mut image, 44, 1, endian);
        put_u32(&mut image, 52, PT_LOAD, endian);
        put_u32(&mut image, 56, payload_offset, endian);
        put_u32(&mut image, 60, vaddr, endian);
        put_u32(&mut image, 64, paddr, endian);
        put_u32(&mut image, 68, payload.len() as u32, endian);
        put_u32(&mut image, 72, payload.len() as u32, endian);
        put_u32(&mut image, 76, flags, endian);
        put_u32(&mut image, 80, 4, endian);
        image[payload_offset as usize..].copy_from_slice(payload);
        image
    }

    pub fn put_u16(image: &mut [u8], offset: usize, value: u16, endian: Endianness) {
        let bytes = match endian {
            Endianness::Little => value.to_le_bytes(),
            Endianness::Big => value.to_be_bytes(),
        };
        image[offset..offset + 2].copy_from_slice(&bytes);
    }

    pub fn put_u32(image: &mut [u8], offset: usize, value: u32, endian: Endianness) {
        let bytes = match endian {
            Endianness::Little => value.to_le_bytes(),
            Endianness::Big => value.to_be_bytes(),
        };
        image[offset..offset + 4].copy_from_slice(&bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::fixture::{put_u16, put_u32, single_load, single_load_endian};
    use super::*;

    fn sample_with_symbols() -> Vec<u8> {
        let endian = Endianness::Big;
        let mut image = vec![0u8; 0x200];
        image[..4].copy_from_slice(b"\x7fELF");
        image[4] = 1;
        image[5] = match endian {
            Endianness::Little => 1,
            Endianness::Big => 2,
        };
        image[6] = 1;
        put_u16(&mut image, 16, ET_EXEC, endian);
        put_u16(&mut image, 18, EM_ARM, endian);
        put_u32(&mut image, 20, 1, endian);
        put_u32(&mut image, 24, 0x0300_0000, endian);
        put_u32(&mut image, 32, 0x100, endian);
        put_u16(&mut image, 40, 52, endian);
        put_u16(&mut image, 46, 40, endian);
        put_u16(&mut image, 48, 4, endian);
        put_u16(&mut image, 50, 3, endian);
        // Section names at 0x40: "\0.symtab\0.strtab\0.shstrtab\0"
        let names = b"\0.symtab\0.strtab\0.shstrtab\0";
        image[0x40..0x40 + names.len()].copy_from_slice(names);
        // String table at 0x60: "\0main\0"
        let strings = b"\0main\0";
        image[0x60..0x60 + strings.len()].copy_from_slice(strings);
        // Symbol table at 0x80: null symbol then `main`.
        put_u32(&mut image, 0x80 + 16, 1, endian);
        put_u32(&mut image, 0x80 + 20, 0x0300_0010, endian);
        put_u32(&mut image, 0x80 + 24, 12, endian);
        image[0x80 + 28] = 0x12;
        put_u16(&mut image, 0x80 + 30, 1, endian);
        // Section headers at 0x100: null, .symtab, .strtab, .shstrtab
        let sh = |image: &mut [u8], index: usize, fields: [u32; 10]| {
            for (field, value) in fields.iter().enumerate() {
                put_u32(image, 0x100 + index * 40 + field * 4, *value, endian);
            }
        };
        sh(&mut image, 0, [0; 10]);
        sh(&mut image, 1, [1, SHT_SYMTAB, 0, 0, 0x80, 32, 2, 1, 4, 16]);
        sh(&mut image, 2, [9, SHT_STRTAB, 0, 0, 0x60, 6, 0, 0, 1, 0]);
        sh(&mut image, 3, [17, SHT_STRTAB, 0, 0, 0x40, 27, 0, 0, 1, 0]);
        image
    }

    #[test]
    fn parses_big_and_little_endian_headers() {
        let big = single_load(
            0x0300_0000,
            EM_ARM,
            0x0300_0000,
            0x0300_0000,
            PF_X,
            &[0; 16],
        );
        let elf = Elf32::parse(&big).unwrap();
        assert_eq!(elf.entry, 0x0300_0000);
        assert_eq!(elf.machine, EM_ARM);
        assert_eq!(elf.elf_type, ET_EXEC);
        assert_eq!(elf.endianness(), Endianness::Big);
        assert_eq!(elf.program_headers.len(), 1);
        assert_eq!(elf.program_headers[0].p_type, PT_LOAD);

        let little = single_load_endian(
            Endianness::Little,
            0x0300_0000,
            EM_ARM,
            0x0300_0000,
            0x0300_0000,
            PF_X,
            &[0; 16],
        );
        let elf = Elf32::parse(&little).unwrap();
        assert_eq!(elf.entry, 0x0300_0000);
        assert_eq!(elf.endianness(), Endianness::Little);
    }

    #[test]
    fn rejects_malformed_headers() {
        assert!(Elf32::parse(&[]).is_err());
        assert!(Elf32::parse(&[0; 52]).is_err());
        let mut bad = single_load(0, EM_ARM, 0, 0, 0, &[]);
        bad[4] = 2;
        assert!(Elf32::parse(&bad).err().unwrap().contains("class"));
        bad[4] = 1;
        bad[5] = 3;
        assert!(Elf32::parse(&bad).err().unwrap().contains("encoding"));
        let mut truncated = single_load(0, EM_ARM, 0, 0, 0, &[0; 8]);
        truncated.truncate(80);
        assert!(Elf32::parse(&truncated).is_err());
        let mut outside = single_load(0, EM_ARM, 0, 0, 0, &[0; 8]);
        put_u32(&mut outside, 28, 0xFFFF_FFF0, Endianness::Big);
        assert!(Elf32::parse(&outside).is_err());
    }

    #[test]
    fn parses_symbols_and_section_names() {
        let image = sample_with_symbols();
        let elf = Elf32::parse(&image).unwrap();
        assert_eq!(elf.section_name(1).unwrap(), ".symtab");
        assert_eq!(elf.section_name(3).unwrap(), ".shstrtab");
        assert_eq!(elf.find_section(".strtab").unwrap(), Some(2));
        assert_eq!(elf.find_section(".missing").unwrap(), None);
        let symbols = elf.symbols().unwrap();
        assert_eq!(symbols.len(), 2);
        assert_eq!(symbols[1].name, "main");
        assert_eq!(symbols[1].value, 0x0300_0010);
        assert_eq!(symbols[1].size, 12);
        assert!(symbols[1].is_function());
        assert!(!symbols[0].is_function());
    }

    #[test]
    fn rejects_out_of_bounds_section_data_and_symbols() {
        let mut image = sample_with_symbols();
        put_u32(&mut image, 0x100 + 40 + 16, 0xFFFF_FFF0, Endianness::Big);
        let elf = Elf32::parse(&image).unwrap();
        assert!(elf.section_data(1).is_err());
        assert!(elf.symbols().is_err());

        let mut image = sample_with_symbols();
        put_u32(&mut image, 0x100 + 40 + 24, 99, Endianness::Big); // symtab -> bad strtab
        let elf = Elf32::parse(&image).unwrap();
        assert!(elf.symbols().is_err());

        let mut image = sample_with_symbols();
        put_u16(&mut image, 50, 9, Endianness::Big);
        assert!(Elf32::parse(&image).is_err());
    }

    #[test]
    fn nobits_section_has_no_file_data() {
        let endian = Endianness::Big;
        let mut image = vec![0u8; 0x100];
        image[..4].copy_from_slice(b"\x7fELF");
        image[4] = 1;
        image[5] = 2;
        image[6] = 1;
        put_u32(&mut image, 20, 1, endian);
        put_u32(&mut image, 32, 0x40, endian);
        put_u16(&mut image, 40, 52, endian);
        put_u16(&mut image, 46, 40, endian);
        put_u16(&mut image, 48, 1, endian);
        put_u32(&mut image, 0x40 + 4, SHT_NOBITS, endian);
        put_u32(&mut image, 0x40 + 16, 0xFFFF, endian);
        put_u32(&mut image, 0x40 + 20, 0x1000, endian);
        let elf = Elf32::parse(&image).unwrap();
        assert!(elf.section_data(0).unwrap().is_empty());
    }
}
