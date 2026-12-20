use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const ELF_MAGIC: [u8; 4] = [0x7F, b'E', b'L', b'F'];
pub const ELFCLASS64: u8 = 2;
pub const ELFDATA2LSB: u8 = 1;
pub const EM_AARCH64: u16 = 183;
pub const PT_LOAD: u32 = 1;
pub const PF_X: u32 = 1;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ElfError {
    #[error("buffer too small for ELF64 header ({0} bytes)")]
    TooSmall(usize),
    #[error("invalid ELF magic bytes")]
    InvalidMagic,
    #[error("unsupported ELF class {0}: expected ELF64 (2)")]
    UnsupportedClass(u8),
    #[error("unsupported ELF endianness {0}: expected little-endian (1)")]
    UnsupportedEndianness(u8),
    #[error("unsupported ELF machine {0}: expected EM_AARCH64 (183)")]
    UnsupportedMachine(u16),
    #[error("corrupt or out-of-bounds ELF table: {0}")]
    OutOfBounds(&'static str),
    #[error("no executable .text section or PT_LOAD(PF_X) segment found")]
    NoExecutableCode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Elf64ProgramHeader {
    pub p_type: u32,
    pub p_flags: u32,
    pub p_offset: u64,
    pub p_vaddr: u64,
    pub p_filesz: u64,
    pub p_memsz: u64,
    pub p_align: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Elf64SectionHeader {
    pub name: String,
    pub sh_type: u32,
    pub sh_flags: u64,
    pub sh_addr: u64,
    pub sh_offset: u64,
    pub sh_size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedElf64AArch64 {
    pub entry_va: u64,
    pub program_headers: Vec<Elf64ProgramHeader>,
    pub section_headers: Vec<Elf64SectionHeader>,
    pub code_va: u64,
    pub code_bytes: Vec<u8>,
}

fn read_u16_le(buf: &[u8], off: usize) -> Result<u16, ElfError> {
    let slice = buf
        .get(off..off + 2)
        .ok_or(ElfError::OutOfBounds("u16 read"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(buf: &[u8], off: usize) -> Result<u32, ElfError> {
    let slice = buf
        .get(off..off + 4)
        .ok_or(ElfError::OutOfBounds("u32 read"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64_le(buf: &[u8], off: usize) -> Result<u64, ElfError> {
    let slice = buf
        .get(off..off + 8)
        .ok_or(ElfError::OutOfBounds("u64 read"))?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn read_cstr(table: &[u8], offset: usize) -> String {
    if offset >= table.len() {
        return String::new();
    }
    let tail = &table[offset..];
    let end = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
    String::from_utf8_lossy(&tail[..end]).to_string()
}

/// Parse and validate an ELF64 little-endian `EM_AARCH64` binary.
pub fn parse_elf64_aarch64(bytes: &[u8]) -> Result<ParsedElf64AArch64, ElfError> {
    if bytes.len() < 64 {
        return Err(ElfError::TooSmall(bytes.len()));
    }
    if bytes[0..4] != ELF_MAGIC {
        return Err(ElfError::InvalidMagic);
    }
    if bytes[4] != ELFCLASS64 {
        return Err(ElfError::UnsupportedClass(bytes[4]));
    }
    if bytes[5] != ELFDATA2LSB {
        return Err(ElfError::UnsupportedEndianness(bytes[5]));
    }
    let e_machine = read_u16_le(bytes, 18)?;
    if e_machine != EM_AARCH64 {
        return Err(ElfError::UnsupportedMachine(e_machine));
    }

    let entry_va = read_u64_le(bytes, 24)?;
    let e_phoff = read_u64_le(bytes, 32)? as usize;
    let e_shoff = read_u64_le(bytes, 40)? as usize;
    let e_phentsize = read_u16_le(bytes, 54)? as usize;
    let e_phnum = read_u16_le(bytes, 56)? as usize;
    let e_shentsize = read_u16_le(bytes, 58)? as usize;
    let e_shnum = read_u16_le(bytes, 60)? as usize;
    let e_shstrndx = read_u16_le(bytes, 62)? as usize;

    let mut program_headers = Vec::with_capacity(e_phnum);
    if e_phnum > 0 {
        if e_phentsize < 56 {
            return Err(ElfError::OutOfBounds("e_phentsize < 56"));
        }
        let total = e_phnum
            .checked_mul(e_phentsize)
            .and_then(|v| e_phoff.checked_add(v))
            .ok_or(ElfError::OutOfBounds("program header table overflow"))?;
        if total > bytes.len() {
            return Err(ElfError::OutOfBounds("program header table"));
        }
        for i in 0..e_phnum {
            let off = e_phoff + i * e_phentsize;
            program_headers.push(Elf64ProgramHeader {
                p_type: read_u32_le(bytes, off)?,
                p_flags: read_u32_le(bytes, off + 4)?,
                p_offset: read_u64_le(bytes, off + 8)?,
                p_vaddr: read_u64_le(bytes, off + 16)?,
                p_filesz: read_u64_le(bytes, off + 32)?,
                p_memsz: read_u64_le(bytes, off + 40)?,
                p_align: read_u64_le(bytes, off + 48)?,
            });
        }
    }

    let mut raw_sections = Vec::with_capacity(e_shnum);
    if e_shnum > 0 {
        if e_shentsize < 64 {
            return Err(ElfError::OutOfBounds("e_shentsize < 64"));
        }
        let total = e_shnum
            .checked_mul(e_shentsize)
            .and_then(|v| e_shoff.checked_add(v))
            .ok_or(ElfError::OutOfBounds("section header table overflow"))?;
        if total > bytes.len() {
            return Err(ElfError::OutOfBounds("section header table"));
        }
        for i in 0..e_shnum {
            let off = e_shoff + i * e_shentsize;
            raw_sections.push((
                read_u32_le(bytes, off)? as usize,
                read_u32_le(bytes, off + 4)?,
                read_u64_le(bytes, off + 8)?,
                read_u64_le(bytes, off + 16)?,
                read_u64_le(bytes, off + 24)?,
                read_u64_le(bytes, off + 32)?,
            ));
        }
    }

    let shstrtab: &[u8] = if e_shstrndx < raw_sections.len() {
        let (_, _, _, _, off, size) = raw_sections[e_shstrndx];
        let start = off as usize;
        let end = start
            .checked_add(size as usize)
            .ok_or(ElfError::OutOfBounds("shstrtab overflow"))?;
        bytes
            .get(start..end)
            .ok_or(ElfError::OutOfBounds("shstrtab"))?
    } else {
        &[]
    };

    let mut section_headers = Vec::with_capacity(raw_sections.len());
    for (sh_name, sh_type, sh_flags, sh_addr, sh_offset, sh_size) in raw_sections {
        section_headers.push(Elf64SectionHeader {
            name: read_cstr(shstrtab, sh_name),
            sh_type,
            sh_flags,
            sh_addr,
            sh_offset,
            sh_size,
        });
    }

    // Prefer `.text` section (excluding SHT_NOBITS = 8); fallback to executable `PT_LOAD` segment.
    const SHT_NOBITS: u32 = 8;
    if let Some(text) = section_headers
        .iter()
        .find(|s| s.name == ".text" && s.sh_type != SHT_NOBITS && s.sh_size > 0)
    {
        let code_va = text.sh_addr;
        let start = text.sh_offset as usize;
        let end = start
            .checked_add(text.sh_size as usize)
            .ok_or(ElfError::OutOfBounds(".text overflow"))?;
        let code_bytes = bytes
            .get(start..end)
            .ok_or(ElfError::OutOfBounds(".text bytes"))?
            .to_vec();
        return Ok(ParsedElf64AArch64 {
            entry_va,
            program_headers,
            section_headers,
            code_va,
            code_bytes,
        });
    }

    if let Some(seg) = program_headers
        .iter()
        .find(|p| p.p_type == PT_LOAD && (p.p_flags & PF_X) != 0 && p.p_filesz > 0)
    {
        let code_va = seg.p_vaddr;
        let start = seg.p_offset as usize;
        let end = start
            .checked_add(seg.p_filesz as usize)
            .ok_or(ElfError::OutOfBounds("PT_LOAD overflow"))?;
        let code_bytes = bytes
            .get(start..end)
            .ok_or(ElfError::OutOfBounds("PT_LOAD bytes"))?
            .to_vec();
        return Ok(ParsedElf64AArch64 {
            entry_va,
            program_headers,
            section_headers,
            code_va,
            code_bytes,
        });
    }

    Err(ElfError::NoExecutableCode)
}

/// Build a minimal valid ELF64 `EM_AARCH64` binary containing `code` in a `PT_LOAD` + `.text` section.
/// Useful for tests and self-contained benchmarks without external proprietary binaries.
pub fn build_minimal_elf64_aarch64(entry_va: u64, code: &[u8]) -> Vec<u8> {
    let ehdr_size = 64usize;
    let phdr_size = 56usize;
    let code_offset = ehdr_size + phdr_size;
    let shstrtab = b"\0.text\0.shstrtab\0";
    let shstrtab_offset = code_offset + code.len();
    let shoff = shstrtab_offset + shstrtab.len();

    let mut buf = vec![0u8; shoff + 3 * 64];
    // e_ident
    buf[0..4].copy_from_slice(&ELF_MAGIC);
    buf[4] = ELFCLASS64;
    buf[5] = ELFDATA2LSB;
    buf[6] = 1; // EV_CURRENT
    // e_type = ET_EXEC (2), e_machine = EM_AARCH64 (183), e_version = 1
    buf[16..18].copy_from_slice(&2u16.to_le_bytes());
    buf[18..20].copy_from_slice(&EM_AARCH64.to_le_bytes());
    buf[20..24].copy_from_slice(&1u32.to_le_bytes());
    buf[24..32].copy_from_slice(&entry_va.to_le_bytes());
    buf[32..40].copy_from_slice(&(ehdr_size as u64).to_le_bytes());
    buf[40..48].copy_from_slice(&(shoff as u64).to_le_bytes());
    buf[52..54].copy_from_slice(&(ehdr_size as u16).to_le_bytes());
    buf[54..56].copy_from_slice(&(phdr_size as u16).to_le_bytes());
    buf[56..58].copy_from_slice(&1u16.to_le_bytes());
    buf[58..60].copy_from_slice(&64u16.to_le_bytes());
    buf[60..62].copy_from_slice(&3u16.to_le_bytes());
    buf[62..64].copy_from_slice(&2u16.to_le_bytes());

    // PT_LOAD Phdr
    let ph = ehdr_size;
    buf[ph..ph + 4].copy_from_slice(&PT_LOAD.to_le_bytes());
    buf[ph + 4..ph + 8].copy_from_slice(&(PF_X | 4).to_le_bytes());
    buf[ph + 8..ph + 16].copy_from_slice(&(code_offset as u64).to_le_bytes());
    buf[ph + 16..ph + 24].copy_from_slice(&entry_va.to_le_bytes());
    buf[ph + 24..ph + 32].copy_from_slice(&entry_va.to_le_bytes());
    buf[ph + 32..ph + 40].copy_from_slice(&(code.len() as u64).to_le_bytes());
    buf[ph + 40..ph + 48].copy_from_slice(&(code.len() as u64).to_le_bytes());
    buf[ph + 48..ph + 56].copy_from_slice(&0x1000u64.to_le_bytes());

    buf[code_offset..code_offset + code.len()].copy_from_slice(code);
    buf[shstrtab_offset..shstrtab_offset + shstrtab.len()].copy_from_slice(shstrtab);

    // Section 1: .text (name offset 1)
    let s1 = shoff + 64;
    buf[s1..s1 + 4].copy_from_slice(&1u32.to_le_bytes());
    buf[s1 + 4..s1 + 8].copy_from_slice(&1u32.to_le_bytes()); // SHT_PROGBITS
    buf[s1 + 8..s1 + 16].copy_from_slice(&6u64.to_le_bytes()); // SHF_ALLOC | SHF_EXECINSTR
    buf[s1 + 16..s1 + 24].copy_from_slice(&entry_va.to_le_bytes());
    buf[s1 + 24..s1 + 32].copy_from_slice(&(code_offset as u64).to_le_bytes());
    buf[s1 + 32..s1 + 40].copy_from_slice(&(code.len() as u64).to_le_bytes());

    // Section 2: .shstrtab (name offset 7)
    let s2 = shoff + 128;
    buf[s2..s2 + 4].copy_from_slice(&7u32.to_le_bytes());
    buf[s2 + 4..s2 + 8].copy_from_slice(&3u32.to_le_bytes()); // SHT_STRTAB
    buf[s2 + 24..s2 + 32].copy_from_slice(&(shstrtab_offset as u64).to_le_bytes());
    buf[s2 + 32..s2 + 40].copy_from_slice(&(shstrtab.len() as u64).to_le_bytes());

    buf
}
