use crate::error::ModuleError;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

const EOCD_SIG: u32 = 0x0605_4b50;
const CD_HEADER_SIG: u32 = 0x0201_4b50;
const LOCAL_HEADER_SIG: u32 = 0x0403_4b50;
const UNIX_SYMLINK_MODE: u32 = 0o120000;
const UNIX_FILE_TYPE_MASK: u32 = 0o170000;

/// Resource limits enforced during ZIP validation and extraction (F-30).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZipLimits {
    pub max_entries: usize,
    pub max_single_file_bytes: u64,
    pub max_total_uncompressed_bytes: u64,
    pub max_compression_ratio: u64,
}

impl Default for ZipLimits {
    fn default() -> Self {
        Self {
            max_entries: 4096,
            max_single_file_bytes: 64 * 1024 * 1024,
            max_total_uncompressed_bytes: 256 * 1024 * 1024,
            max_compression_ratio: 100,
        }
    }
}

/// Metadata for a validated Central Directory entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZipEntryInfo {
    pub name: String,
    pub is_dir: bool,
    pub compression_method: u16,
    pub crc32: u32,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub local_header_offset: u64,
    pub unix_mode: u32,
}

/// Computes IEEE 802.3 CRC-32 checksum.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn read_u16_le(data: &[u8], offset: usize) -> Result<u16, ModuleError> {
    let slice = data
        .get(offset..offset + 2)
        .ok_or_else(|| ModuleError::Validation("unexpected EOF reading u16".into()))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(data: &[u8], offset: usize) -> Result<u32, ModuleError> {
    let slice = data
        .get(offset..offset + 4)
        .ok_or_else(|| ModuleError::Validation("unexpected EOF reading u32".into()))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn validate_entry_path(raw_name: &str) -> Result<PathBuf, ModuleError> {
    if raw_name.is_empty() {
        return Err(ModuleError::Validation("ZIP entry has empty filename".into()));
    }
    if raw_name.contains('\0') {
        return Err(ModuleError::PolicyViolation(
            "ZIP entry filename contains NUL byte".into(),
        ));
    }
    if raw_name.starts_with('/') {
        return Err(ModuleError::PolicyViolation(format!(
            "ZIP entry '{raw_name}' uses forbidden absolute path"
        )));
    }
    if raw_name.contains('\\') {
        return Err(ModuleError::PolicyViolation(format!(
            "ZIP entry '{raw_name}' contains forbidden backslash"
        )));
    }
    let bytes = raw_name.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(ModuleError::PolicyViolation(format!(
            "ZIP entry '{raw_name}' uses forbidden Windows drive prefix"
        )));
    }

    let trimmed = raw_name.trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(ModuleError::PolicyViolation(format!(
            "ZIP entry '{raw_name}' resolves to root"
        )));
    }

    let mut rel = PathBuf::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(ModuleError::PolicyViolation(format!(
                "ZIP entry '{raw_name}' contains forbidden path segment '{seg}'"
            )));
        }
        rel.push(seg);
    }
    Ok(rel)
}

fn find_eocd(data: &[u8]) -> Result<usize, ModuleError> {
    if data.len() < 22 {
        return Err(ModuleError::Validation(
            "file too small to be a valid ZIP archive".into(),
        ));
    }
    let min_offset = data.len().saturating_sub(22 + 65535);
    for pos in (min_offset..=data.len() - 22).rev() {
        if read_u32_le(data, pos)? == EOCD_SIG {
            let comment_len = read_u16_le(data, pos + 20)? as usize;
            if pos + 22 + comment_len == data.len() {
                return Ok(pos);
            }
        }
    }
    Err(ModuleError::Validation(
        "End of Central Directory record not found".into(),
    ))
}

/// Parses and validates all Central Directory entries without writing any files.
pub fn validate_zip_bytes(data: &[u8], limits: &ZipLimits) -> Result<Vec<ZipEntryInfo>, ModuleError> {
    let eocd = find_eocd(data)?;
    let disk_num = read_u16_le(data, eocd + 4)?;
    let cd_disk = read_u16_le(data, eocd + 6)?;
    let entries_on_disk = read_u16_le(data, eocd + 8)? as usize;
    let total_entries = read_u16_le(data, eocd + 10)? as usize;
    let cd_size = read_u32_le(data, eocd + 12)? as usize;
    let cd_offset = read_u32_le(data, eocd + 16)? as usize;

    if disk_num != 0 || cd_disk != 0 || entries_on_disk != total_entries {
        return Err(ModuleError::Validation(
            "multi-disk ZIP archives are not supported".into(),
        ));
    }
    if total_entries > limits.max_entries {
        return Err(ModuleError::PolicyViolation(format!(
            "ZIP entry count ({total_entries}) exceeds limit ({})",
            limits.max_entries
        )));
    }
    if cd_offset
        .checked_add(cd_size)
        .map(|end| end > eocd)
        .unwrap_or(true)
    {
        return Err(ModuleError::Validation(
            "Central Directory bounds exceed archive size".into(),
        ));
    }

    let mut entries = Vec::with_capacity(total_entries);
    let mut cursor = cd_offset;
    let cd_end = cd_offset + cd_size;
    let mut total_uncompressed: u64 = 0;
    let mut seen_exact = std::collections::BTreeSet::new();
    let mut seen_files = std::collections::BTreeSet::new();
    let mut seen_dirs = std::collections::BTreeSet::new();

    for _ in 0..total_entries {
        if cursor + 46 > cd_end {
            return Err(ModuleError::Validation(
                "truncated Central Directory header".into(),
            ));
        }
        if read_u32_le(data, cursor)? != CD_HEADER_SIG {
            return Err(ModuleError::Validation(
                "invalid Central Directory header signature".into(),
            ));
        }

        let flags = read_u16_le(data, cursor + 8)?;
        let method = read_u16_le(data, cursor + 10)?;
        let crc = read_u32_le(data, cursor + 16)?;
        let comp_size = read_u32_le(data, cursor + 20)? as u64;
        let uncomp_size = read_u32_le(data, cursor + 24)? as u64;
        let name_len = read_u16_le(data, cursor + 28)? as usize;
        let extra_len = read_u16_le(data, cursor + 30)? as usize;
        let comment_len = read_u16_le(data, cursor + 32)? as usize;
        let external_attr = read_u32_le(data, cursor + 38)?;
        let local_offset = read_u32_le(data, cursor + 42)? as u64;

        if (flags & 0x0001) != 0 {
            return Err(ModuleError::Validation(
                "encrypted ZIP entries are not supported".into(),
            ));
        }
        if method != 0 && method != 8 {
            return Err(ModuleError::Validation(format!(
                "unsupported ZIP compression method {method} (only Stored=0 and Deflate=8 supported)"
            )));
        }

        let name_start = cursor + 46;
        let name_end = name_start + name_len;
        let next_cursor = name_end + extra_len + comment_len;
        if next_cursor > cd_end {
            return Err(ModuleError::Validation(
                "Central Directory entry extends past Central Directory".into(),
            ));
        }

        let name_bytes = &data[name_start..name_end];
        let name = std::str::from_utf8(name_bytes)
            .map_err(|_| ModuleError::Validation("ZIP entry filename is not valid UTF-8".into()))?
            .to_string();

        let _ = validate_entry_path(&name)?;
        if !seen_exact.insert(name.clone()) {
            return Err(ModuleError::Validation(format!(
                "duplicate ZIP entry '{name}'"
            )));
        }
        let norm = name.trim_end_matches('/');
        if name.ends_with('/') {
            if seen_files.contains(norm) {
                return Err(ModuleError::Validation(format!(
                    "conflicting ZIP file and directory entry '{name}'"
                )));
            }
            seen_dirs.insert(norm.to_string());
        } else {
            if seen_dirs.contains(norm) {
                return Err(ModuleError::Validation(format!(
                    "conflicting ZIP file and directory entry '{name}'"
                )));
            }
            seen_files.insert(norm.to_string());
        }

        let unix_mode = (external_attr >> 16) & UNIX_FILE_TYPE_MASK;
        if unix_mode == UNIX_SYMLINK_MODE {
            return Err(ModuleError::PolicyViolation(format!(
                "ZIP entry '{name}' is a symlink, which is strictly forbidden"
            )));
        }

        if uncomp_size > limits.max_single_file_bytes {
            return Err(ModuleError::PolicyViolation(format!(
                "ZIP entry '{name}' uncompressed size ({uncomp_size}) exceeds single-file limit ({})",
                limits.max_single_file_bytes
            )));
        }
        total_uncompressed = total_uncompressed
            .checked_add(uncomp_size)
            .ok_or_else(|| ModuleError::PolicyViolation("ZIP total size overflow".into()))?;
        if total_uncompressed > limits.max_total_uncompressed_bytes {
            return Err(ModuleError::PolicyViolation(format!(
                "ZIP total uncompressed size ({total_uncompressed}) exceeds limit ({})",
                limits.max_total_uncompressed_bytes
            )));
        }

        if uncomp_size > 0 {
            if comp_size == 0 || (uncomp_size / comp_size) > limits.max_compression_ratio {
                return Err(ModuleError::PolicyViolation(format!(
                    "ZIP entry '{name}' exceeds max compression ratio ({}x)",
                    limits.max_compression_ratio
                )));
            }
        }

        entries.push(ZipEntryInfo {
            is_dir: name.ends_with('/'),
            name,
            compression_method: method,
            crc32: crc,
            compressed_size: comp_size,
            uncompressed_size: uncomp_size,
            local_header_offset: local_offset,
            unix_mode,
        });

        cursor = next_cursor;
    }

    Ok(entries)
}

/// Validates and extracts a ZIP archive from `zip_path` into `dest_dir`.
/// All Central Directory entries are validated BEFORE any file is written.
pub fn extract_zip_safe(
    zip_path: &Path,
    dest_dir: &Path,
    limits: &ZipLimits,
) -> Result<Vec<ZipEntryInfo>, ModuleError> {
    let data = fs::read(zip_path)?;
    extract_zip_bytes_safe(&data, dest_dir, limits)
}

/// Validates and extracts in-memory ZIP bytes into `dest_dir`.
pub fn extract_zip_bytes_safe(
    data: &[u8],
    dest_dir: &Path,
    limits: &ZipLimits,
) -> Result<Vec<ZipEntryInfo>, ModuleError> {
    let entries = validate_zip_bytes(data, limits)?;
    fs::create_dir_all(dest_dir)?;

    let mut extracted_total: u64 = 0;

    for entry in &entries {
        let local_off = entry.local_header_offset as usize;
        if local_off + 30 > data.len() {
            return Err(ModuleError::Validation(format!(
                "truncated Local File Header for '{}'",
                entry.name
            )));
        }
        if read_u32_le(data, local_off)? != LOCAL_HEADER_SIG {
            return Err(ModuleError::Validation(format!(
                "invalid Local File Header signature for '{}'",
                entry.name
            )));
        }

        let local_name_len = read_u16_le(data, local_off + 26)? as usize;
        let local_extra_len = read_u16_le(data, local_off + 28)? as usize;
        let payload_start = local_off + 30 + local_name_len + local_extra_len;
        let payload_end = payload_start
            .checked_add(entry.compressed_size as usize)
            .ok_or_else(|| ModuleError::Validation("ZIP payload offset overflow".into()))?;
        if payload_end > data.len() {
            return Err(ModuleError::Validation(format!(
                "truncated compressed payload for '{}'",
                entry.name
            )));
        }
        let payload = &data[payload_start..payload_end];

        let rel_path = validate_entry_path(&entry.name)?;
        let target_path = dest_dir.join(&rel_path);

        if entry.is_dir {
            fs::create_dir_all(&target_path)?;
            continue;
        }

        let max_entry_bytes = entry
            .uncompressed_size
            .min(limits.max_single_file_bytes) as usize;
        let decompressed = match entry.compression_method {
            0 => {
                if payload.len() as u64 != entry.uncompressed_size {
                    return Err(ModuleError::Validation(format!(
                        "stored entry '{}' size mismatch (compressed={} vs uncompressed={})",
                        entry.name,
                        payload.len(),
                        entry.uncompressed_size
                    )));
                }
                payload.to_vec()
            }
            8 => inflate_raw(payload, max_entry_bytes)?,
            other => {
                return Err(ModuleError::Validation(format!(
                    "unsupported compression method {other}"
                )));
            }
        };

        if decompressed.len() as u64 != entry.uncompressed_size {
            return Err(ModuleError::Validation(format!(
                "entry '{}' uncompressed size mismatch: expected {}, got {}",
                entry.name,
                entry.uncompressed_size,
                decompressed.len()
            )));
        }

        extracted_total += decompressed.len() as u64;
        if extracted_total > limits.max_total_uncompressed_bytes {
            return Err(ModuleError::PolicyViolation(
                "total extracted bytes exceeded ZIP limit".into(),
            ));
        }

        let actual_crc = crc32(&decompressed);
        if actual_crc != entry.crc32 {
            return Err(ModuleError::Validation(format!(
                "CRC-32 mismatch for '{}': expected {:#010x}, got {:#010x}",
                entry.name, entry.crc32, actual_crc
            )));
        }

        if let Some(parent) = target_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&target_path)?;
        file.write_all(&decompressed)?;
    }

    Ok(entries)
}

// ---------------------------------------------------------------------------
// Pure-Rust RFC 1951 Deflate (Inflate) Decoder
// ---------------------------------------------------------------------------

struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_buf: u32,
    bit_count: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_pos: 0,
            bit_buf: 0,
            bit_count: 0,
        }
    }

    fn ensure_bits(&mut self, n: u8) -> Result<(), ModuleError> {
        while self.bit_count < n {
            if self.byte_pos >= self.data.len() {
                return Err(ModuleError::Validation(
                    "unexpected EOF in deflate bit stream".into(),
                ));
            }
            self.bit_buf |= (self.data[self.byte_pos] as u32) << self.bit_count;
            self.byte_pos += 1;
            self.bit_count += 8;
        }
        Ok(())
    }

    fn read_bits(&mut self, n: u8) -> Result<u32, ModuleError> {
        if n == 0 {
            return Ok(0);
        }
        self.ensure_bits(n)?;
        let val = self.bit_buf & ((1u32 << n) - 1);
        self.bit_buf >>= n;
        self.bit_count -= n;
        Ok(val)
    }

    fn align_to_byte(&mut self) {
        let discard = self.bit_count % 8;
        self.bit_buf >>= discard;
        self.bit_count -= discard;
    }

    fn read_aligned_u16(&mut self) -> Result<u16, ModuleError> {
        self.align_to_byte();
        let lo = self.read_bits(8)? as u16;
        let hi = self.read_bits(8)? as u16;
        Ok(lo | (hi << 8))
    }

    fn read_aligned_bytes(&mut self, len: usize, out: &mut Vec<u8>) -> Result<(), ModuleError> {
        self.align_to_byte();
        let mut remaining = len;
        while remaining > 0 && self.bit_count >= 8 {
            let b = (self.bit_buf & 0xff) as u8;
            self.bit_buf >>= 8;
            self.bit_count -= 8;
            out.push(b);
            remaining -= 1;
        }
        if remaining == 0 {
            return Ok(());
        }

        let end = self
            .byte_pos
            .checked_add(remaining)
            .ok_or_else(|| ModuleError::Validation("stored block length overflow".into()))?;
        if end > self.data.len() {
            return Err(ModuleError::Validation(
                "truncated deflate stored block".into(),
            ));
        }
        out.extend_from_slice(&self.data[self.byte_pos..end]);
        self.byte_pos = end;
        Ok(())
    }
}

const MAX_BITS: usize = 15;

struct HuffmanTable {
    counts: [u16; MAX_BITS + 1],
    symbols: Vec<u16>,
}

impl HuffmanTable {
    fn from_lengths(lengths: &[u8]) -> Result<Self, ModuleError> {
        let mut counts = [0u16; MAX_BITS + 1];
        for &len in lengths {
            if (len as usize) > MAX_BITS {
                return Err(ModuleError::Validation(
                    "Huffman code length exceeds 15 bits".into(),
                ));
            }
            counts[len as usize] += 1;
        }

        let mut offsets = [0u16; MAX_BITS + 1];
        let mut total = 0u16;
        for bits in 1..=MAX_BITS {
            offsets[bits] = total;
            total += counts[bits];
        }

        let mut symbols = vec![0u16; total as usize];
        for (sym, &len) in lengths.iter().enumerate() {
            if len != 0 {
                let idx = offsets[len as usize] as usize;
                offsets[len as usize] += 1;
                symbols[idx] = sym as u16;
            }
        }

        Ok(Self { counts, symbols })
    }

    fn decode(&self, reader: &mut BitReader<'_>) -> Result<u16, ModuleError> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;

        for len in 1..=MAX_BITS {
            code |= reader.read_bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                let sym_idx = (index + (code - first)) as usize;
                return self.symbols.get(sym_idx).copied().ok_or_else(|| {
                    ModuleError::Validation("invalid Huffman symbol index".into())
                });
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }

        Err(ModuleError::Validation(
            "invalid Huffman code in deflate stream".into(),
        ))
    }
}

fn fixed_tables() -> Result<(HuffmanTable, HuffmanTable), ModuleError> {
    let mut lit_lengths = [0u8; 288];
    lit_lengths[..144].fill(8);
    lit_lengths[144..256].fill(9);
    lit_lengths[256..280].fill(7);
    lit_lengths[280..288].fill(8);

    let dist_lengths = [5u8; 32];
    Ok((
        HuffmanTable::from_lengths(&lit_lengths)?,
        HuffmanTable::from_lengths(&dist_lengths)?,
    ))
}

fn dynamic_tables(reader: &mut BitReader<'_>) -> Result<(HuffmanTable, HuffmanTable), ModuleError> {
    const CL_ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];

    let hlit = reader.read_bits(5)? as usize + 257;
    let hdist = reader.read_bits(5)? as usize + 1;
    let hclen = reader.read_bits(4)? as usize + 4;

    if hlit > 286 || hdist > 32 {
        return Err(ModuleError::Validation(
            "invalid dynamic Huffman table header".into(),
        ));
    }

    let mut cl_lengths = [0u8; 19];
    for i in 0..hclen {
        cl_lengths[CL_ORDER[i]] = reader.read_bits(3)? as u8;
    }
    let cl_table = HuffmanTable::from_lengths(&cl_lengths)?;

    let total = hlit + hdist;
    let mut lengths = Vec::with_capacity(total);
    while lengths.len() < total {
        let sym = cl_table.decode(reader)?;
        match sym {
            0..=15 => lengths.push(sym as u8),
            16 => {
                let prev = *lengths.last().ok_or_else(|| {
                    ModuleError::Validation("RLE code 16 with no previous length".into())
                })?;
                let repeat = reader.read_bits(2)? as usize + 3;
                if lengths.len() + repeat > total {
                    return Err(ModuleError::Validation(
                        "dynamic Huffman code lengths overflow".into(),
                    ));
                }
                lengths.resize(lengths.len() + repeat, prev);
            }
            17 => {
                let repeat = reader.read_bits(3)? as usize + 3;
                if lengths.len() + repeat > total {
                    return Err(ModuleError::Validation(
                        "dynamic Huffman code lengths overflow".into(),
                    ));
                }
                lengths.resize(lengths.len() + repeat, 0);
            }
            18 => {
                let repeat = reader.read_bits(7)? as usize + 11;
                if lengths.len() + repeat > total {
                    return Err(ModuleError::Validation(
                        "dynamic Huffman code lengths overflow".into(),
                    ));
                }
                lengths.resize(lengths.len() + repeat, 0);
            }
            _ => {
                return Err(ModuleError::Validation(
                    "invalid code-length symbol in dynamic Huffman header".into(),
                ));
            }
        }
    }

    let lit_table = HuffmanTable::from_lengths(&lengths[..hlit])?;
    let dist_table = HuffmanTable::from_lengths(&lengths[hlit..])?;
    Ok((lit_table, dist_table))
}

fn inflate_codes(
    reader: &mut BitReader<'_>,
    lit_table: &HuffmanTable,
    dist_table: &HuffmanTable,
    out: &mut Vec<u8>,
    max_output_bytes: usize,
) -> Result<(), ModuleError> {
    const LEN_BASE: [usize; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LEN_EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DIST_BASE: [usize; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u8; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];

    loop {
        let sym = lit_table.decode(reader)?;
        match sym {
            0..=255 => {
                if out.len() >= max_output_bytes {
                    return Err(ModuleError::PolicyViolation(
                        "deflate output exceeded allowed limit".into(),
                    ));
                }
                out.push(sym as u8);
            }
            256 => return Ok(()),
            257..=285 => {
                let idx = (sym - 257) as usize;
                let length = LEN_BASE[idx] + reader.read_bits(LEN_EXTRA[idx])? as usize;

                let dist_sym = dist_table.decode(reader)? as usize;
                if dist_sym >= 30 {
                    return Err(ModuleError::Validation(
                        "invalid distance symbol in deflate stream".into(),
                    ));
                }
                let distance =
                    DIST_BASE[dist_sym] + reader.read_bits(DIST_EXTRA[dist_sym])? as usize;

                if distance == 0 || distance > out.len() {
                    return Err(ModuleError::Validation(
                        "invalid LZ77 back-reference distance".into(),
                    ));
                }
                if out.len() + length > max_output_bytes {
                    return Err(ModuleError::PolicyViolation(
                        "deflate output exceeded allowed limit".into(),
                    ));
                }

                for _ in 0..length {
                    let b = out[out.len() - distance];
                    out.push(b);
                }
            }
            _ => {
                return Err(ModuleError::Validation(
                    "invalid literal/length symbol in deflate stream".into(),
                ));
            }
        }
    }
}

/// Pure-Rust RFC 1951 raw Deflate decompressor with hard output cap.
pub fn inflate_raw(compressed: &[u8], max_output_bytes: usize) -> Result<Vec<u8>, ModuleError> {
    let mut reader = BitReader::new(compressed);
    let mut out = Vec::new();

    loop {
        let bfinal = reader.read_bits(1)?;
        let btype = reader.read_bits(2)?;

        match btype {
            0 => {
                let len = reader.read_aligned_u16()? as usize;
                let nlen = reader.read_aligned_u16()?;
                if (len as u16) != !nlen {
                    return Err(ModuleError::Validation(
                        "deflate stored block LEN/NLEN mismatch".into(),
                    ));
                }
                if out.len() + len > max_output_bytes {
                    return Err(ModuleError::PolicyViolation(
                        "deflate stored block exceeded allowed limit".into(),
                    ));
                }
                reader.read_aligned_bytes(len, &mut out)?;
            }
            1 => {
                let (lit, dist) = fixed_tables()?;
                inflate_codes(&mut reader, &lit, &dist, &mut out, max_output_bytes)?;
            }
            2 => {
                let (lit, dist) = dynamic_tables(&mut reader)?;
                inflate_codes(&mut reader, &lit, &dist, &mut out, max_output_bytes)?;
            }
            _ => {
                return Err(ModuleError::Validation(
                    "reserved deflate block type BTYPE=11".into(),
                ));
            }
        }

        if bfinal == 1 {
            break;
        }
    }

    Ok(out)
}
