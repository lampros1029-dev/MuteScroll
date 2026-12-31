//! DOCX: zip with `word/document.xml`. First bold paragraph is the title.
//! Zip-bomb guard: 100 MB uncompressed and 1,000 entries. Limits are enforced on the bytes that
//! really come out of inflate: an entry must inflate to exactly its declared size with a matching
//! CRC-32, and entries may not share or overlap their local data.

use msd_types::CanonicalTranscript;

use crate::markdown::plain_head;
use crate::txt::parse_txt;
use crate::untimed::parse_untimed;

const MAX_UNCOMPRESSED: usize = 100 * 1024 * 1024;
const MAX_ENTRIES: usize = 1_000;
const MAX_HEADING_CHARS: usize = 120;

/// Cheap check: a zip directory that names `word/document.xml`. Nothing is inflated here.
pub fn looks_like_docx(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK")
        && list_zip_entries(bytes).is_ok_and(|entries| {
            entries.len() <= MAX_ENTRIES
                && entries
                    .iter()
                    .any(|entry| entry.name == "word/document.xml")
        })
}

pub fn parse_docx(file_name: &str, bytes: &[u8]) -> Result<CanonicalTranscript, String> {
    let xml = extract_document_xml(bytes)?;
    let paragraphs = xml_paragraphs(&xml);
    if paragraphs.is_empty() {
        return Err("DOCX has no readable paragraphs.".to_string());
    }
    let title = paragraphs
        .iter()
        .find(|item| item.bold)
        .map(|item| item.text.clone())
        .filter(|text| !text.is_empty());
    let join = |items: &[Paragraph], between: &str| {
        let texts: Vec<&str> = items.iter().map(|item| item.text.as_str()).collect();
        texts.join(between)
    };
    let body = join(&paragraphs, "\n");
    let mut transcript = if crate::txt::looks_like_txt(&body) {
        parse_txt(file_name, &body)
    } else {
        // A short bold first paragraph is the title, not words that were said. With the facts
        // below it, the reader takes both lines off itself.
        let first = &paragraphs[0];
        let heading = first.bold
            && first.text.chars().count() <= MAX_HEADING_CHARS
            && paragraphs.len() > 1
            && plain_head(&body).is_none();
        parse_untimed(
            file_name,
            &join(&paragraphs[usize::from(heading)..], "\n\n"),
        )
    };
    if let Some(title) = title {
        transcript.title = title;
    }
    transcript.source_format = "docx".to_string();
    transcript.format_rank = 6;
    Ok(transcript)
}

struct Paragraph {
    text: String,
    bold: bool,
}

/// Walk `document.xml` tag by tag: `<w:p>` paragraphs, `<w:t>` text, `<w:tab/>` and `<w:br/>` as
/// spaces, bold from `<w:b/>` (not `<w:b w:val="0"/>`). Other markup is ignored.
fn xml_paragraphs(xml: &str) -> Vec<Paragraph> {
    let mut out = Vec::new();
    let mut in_paragraph = false;
    let mut in_text = false;
    let mut text = String::new();
    let mut bold = false;
    let mut rest = xml;
    while let Some(lt) = rest.find('<') {
        if in_text {
            text.push_str(&unescape_xml(&rest[..lt]));
        }
        let after = &rest[lt..];
        let Some(gt) = after.find('>') else {
            break;
        };
        let tag = &after[1..gt];
        rest = &after[gt + 1..];
        let closing = tag.starts_with('/');
        let body = tag.trim_start_matches('/');
        let (name, attrs) = match body.find(|ch: char| ch.is_whitespace() || ch == '/') {
            Some(i) => (&body[..i], &body[i..]),
            None => (body, ""),
        };
        match (name, closing) {
            ("w:p", false) => {
                in_paragraph = true;
                text.clear();
                bold = false;
                if tag.ends_with('/') {
                    in_paragraph = false;
                }
            }
            ("w:p", true) => {
                if in_paragraph {
                    let trimmed = text.trim().to_string();
                    if !trimmed.is_empty() {
                        out.push(Paragraph {
                            text: trimmed,
                            bold,
                        });
                    }
                }
                in_paragraph = false;
                in_text = false;
            }
            ("w:t", false) if in_paragraph => in_text = !tag.ends_with('/'),
            ("w:t", true) => in_text = false,
            ("w:tab", false) | ("w:br", false) | ("w:cr", false) if in_paragraph => text.push(' '),
            ("w:b", false) if in_paragraph => {
                let off = attrs.contains("w:val=\"0\"") || attrs.contains("w:val=\"false\"");
                if !off {
                    bold = true;
                }
            }
            _ => {}
        }
    }
    out
}

/// Files inside a `.zip` of exports: zip-slip safe names, at most `max_entries` files and
/// `max_total` uncompressed bytes. Folders and hidden files are skipped. Every entry is held in
/// memory at once; prefer [`zip_archive_each`] for large archives.
pub fn zip_archive_files(
    bytes: &[u8],
    max_entries: usize,
    max_total: usize,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut out = Vec::new();
    let mut failed = None;
    zip_archive_each(bytes, max_entries, max_total, max_total, |name, data| {
        match data {
            Ok(data) => out.push((name.to_string(), data)),
            Err(reason) => {
                failed = Some(reason);
                return false;
            }
        }
        true
    })?;
    match failed {
        Some(reason) => Err(reason),
        None => Ok(out),
    }
}

/// Like [`zip_archive_files`], but hands each file to `each` as soon as it is unpacked, so only
/// one entry is in memory at a time. An entry declared larger than `max_entry` bytes is passed as
/// `Err(reason)` without being inflated. `each` returns `false` to stop early. The whole archive
/// fails (before anything is unpacked) when it has too many entries, entries that overlap, an
/// unsafe path, or more than `max_total` declared bytes; an entry that does not inflate to its
/// declared size fails the archive at that entry.
pub fn zip_archive_each(
    bytes: &[u8],
    max_entries: usize,
    max_entry: usize,
    max_total: usize,
    mut each: impl FnMut(&str, Result<Vec<u8>, String>) -> bool,
) -> Result<(), String> {
    let entries = list_zip_entries(bytes)?;
    if entries.len() > max_entries {
        return Err(format!("The zip has more than {max_entries} files."));
    }
    check_local_ranges(bytes, &entries)?;
    let mut wanted = Vec::new();
    let mut total = 0usize;
    for entry in &entries {
        if entry.name.ends_with('/') {
            continue;
        }
        let base = entry.name.rsplit('/').next().unwrap_or(&entry.name);
        if base.starts_with('.') || entry.name.starts_with("__MACOSX/") || base.is_empty() {
            continue;
        }
        if entry.name.starts_with('/') || entry.name.contains(':') {
            return Err("The zip has an unsafe file path.".to_string());
        }
        if entry.uncompressed_size <= max_entry {
            total = total.saturating_add(entry.uncompressed_size);
        }
        if total > max_total {
            return Err(format!(
                "The zip is larger than {} MB when unpacked.",
                max_total / (1024 * 1024)
            ));
        }
        wanted.push(entry);
    }
    for entry in wanted {
        let data = if entry.uncompressed_size > max_entry {
            Err(format!(
                "File is larger than {} MB.",
                max_entry / (1024 * 1024)
            ))
        } else {
            Ok(read_zip_entry(bytes, entry)?)
        };
        if !each(&entry.name, data) {
            break;
        }
    }
    Ok(())
}

pub fn looks_like_zip(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06")
}

fn unescape_xml(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp..];
        let Some(semi) = after.find(';').filter(|i| *i <= 10) else {
            out.push('&');
            rest = &after[1..];
            continue;
        };
        let entity = &after[1..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => {
                let code = if let Some(hex) = entity
                    .strip_prefix("#x")
                    .or_else(|| entity.strip_prefix("#X"))
                {
                    u32::from_str_radix(hex, 16).ok()
                } else if let Some(dec) = entity.strip_prefix('#') {
                    dec.parse().ok()
                } else {
                    None
                };
                code.and_then(char::from_u32)
            }
        };
        match decoded {
            Some(ch) => {
                out.push(ch);
                rest = &after[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn extract_document_xml(bytes: &[u8]) -> Result<String, String> {
    let entries = list_zip_entries(bytes)?;
    if entries.len() > MAX_ENTRIES {
        return Err("DOCX has too many zip entries.".to_string());
    }
    check_local_ranges(bytes, &entries)?;
    let mut uncompressed = 0usize;
    for entry in &entries {
        uncompressed = uncompressed.saturating_add(entry.uncompressed_size);
        if uncompressed > MAX_UNCOMPRESSED {
            return Err("DOCX uncompressed size is over 100 MB.".to_string());
        }
    }
    let document = entries
        .iter()
        .find(|entry| entry.name == "word/document.xml")
        .ok_or_else(|| "DOCX is missing word/document.xml.".to_string())?;
    let data = read_zip_entry(bytes, document)?;
    String::from_utf8(data).map_err(|_| "DOCX document.xml is not UTF-8.".to_string())
}

struct ZipEntry {
    name: String,
    method: u16,
    crc32: u32,
    compressed_size: usize,
    uncompressed_size: usize,
    local_offset: usize,
}

fn list_zip_entries(bytes: &[u8]) -> Result<Vec<ZipEntry>, String> {
    let eocd = find_eocd(bytes).ok_or_else(|| "DOCX zip directory is missing.".to_string())?;
    let count = u16_le(bytes, eocd + 10)? as usize;
    let mut offset = u32_le(bytes, eocd + 16)? as usize;
    let mut entries = Vec::new();
    for _ in 0..count {
        if offset + 46 > bytes.len() || &bytes[offset..offset + 4] != b"PK\x01\x02" {
            return Err("DOCX zip directory is damaged.".to_string());
        }
        let method = u16_le(bytes, offset + 10)?;
        let crc32 = u32_le(bytes, offset + 16)?;
        let compressed_size = u32_le(bytes, offset + 20)? as usize;
        let uncompressed_size = u32_le(bytes, offset + 24)? as usize;
        let name_len = u16_le(bytes, offset + 28)? as usize;
        let extra_len = u16_le(bytes, offset + 30)? as usize;
        let comment_len = u16_le(bytes, offset + 32)? as usize;
        let local_offset = u32_le(bytes, offset + 42)? as usize;
        let name_start = offset + 46;
        let name_end = name_start + name_len;
        if name_end > bytes.len() {
            return Err("DOCX zip name is truncated.".to_string());
        }
        let name = String::from_utf8_lossy(&bytes[name_start..name_end]).replace('\\', "/");
        if name.contains("..") {
            return Err("DOCX zip path is not safe.".to_string());
        }
        entries.push(ZipEntry {
            name,
            method,
            crc32,
            compressed_size,
            uncompressed_size,
            local_offset,
        });
        offset = name_end + extra_len + comment_len;
    }
    Ok(entries)
}

/// Where an entry's local header starts and its compressed data ends.
fn local_range(bytes: &[u8], entry: &ZipEntry) -> Result<(usize, usize, usize), String> {
    let offset = entry.local_offset;
    if offset.saturating_add(30) > bytes.len() || &bytes[offset..offset + 4] != b"PK\x03\x04" {
        return Err("DOCX local zip header is damaged.".to_string());
    }
    let name_len = u16_le(bytes, offset + 26)? as usize;
    let extra_len = u16_le(bytes, offset + 28)? as usize;
    let data_start = offset + 30 + name_len + extra_len;
    let data_end = data_start.saturating_add(entry.compressed_size);
    if data_end > bytes.len() {
        return Err("DOCX zip data is truncated.".to_string());
    }
    Ok((offset, data_start, data_end))
}

/// Every entry must own its local header and data: no two central-directory entries may point at
/// the same bytes or overlap (the "overlapping files" zip bomb).
fn check_local_ranges(bytes: &[u8], entries: &[ZipEntry]) -> Result<(), String> {
    let mut ranges = Vec::with_capacity(entries.len());
    for entry in entries {
        let (start, _, end) = local_range(bytes, entry)?;
        ranges.push((start, end.max(start + 30)));
    }
    ranges.sort_unstable();
    for pair in ranges.windows(2) {
        if pair[1].0 < pair[0].1 {
            return Err("The zip has entries that overlap.".to_string());
        }
    }
    Ok(())
}

fn read_zip_entry(bytes: &[u8], entry: &ZipEntry) -> Result<Vec<u8>, String> {
    let (_, data_start, data_end) = local_range(bytes, entry)?;
    let compressed = &bytes[data_start..data_end];
    let data = match entry.method {
        0 => {
            if compressed.len() != entry.uncompressed_size {
                return Err("The zip entry size does not match its data.".to_string());
            }
            compressed.to_vec()
        }
        8 => inflate(compressed, entry.uncompressed_size)?,
        _ => return Err("DOCX uses an unsupported zip compression.".to_string()),
    };
    if crc32(&data) != entry.crc32 {
        return Err("The zip entry is damaged (checksum mismatch).".to_string());
    }
    Ok(data)
}

/// CRC-32 (IEEE, reflected, as zip uses).
fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut table = [0u32; 256];
        for (i, slot) in table.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 == 1 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            *slot = c;
        }
        table
    });
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc = table[((crc ^ u32::from(byte)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

fn find_eocd(bytes: &[u8]) -> Option<usize> {
    let start = bytes.len().saturating_sub(22 + 65_535);
    (start..bytes.len().saturating_sub(21))
        .rev()
        .find(|&i| bytes.get(i..i + 4) == Some(b"PK\x05\x06"))
}

fn u16_le(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| "DOCX zip field is truncated.".to_string())?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn u32_le(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| "DOCX zip field is truncated.".to_string())?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Raw DEFLATE inflate for zip method 8. Covers stored, fixed, and dynamic blocks. The output
/// may never grow past `expected` (the declared size, itself capped by the callers), and must
/// end at exactly `expected` bytes.
fn inflate(input: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    if expected > MAX_INFLATE {
        return Err("DOCX uncompressed size is over the limit.".to_string());
    }
    let mut reader = BitReader {
        data: input,
        bit: 0,
    };
    let mut out = Vec::with_capacity(expected.min(1_048_576));
    loop {
        let last = reader.bits(1)? == 1;
        let kind = reader.bits(2)?;
        match kind {
            0 => inflate_stored(&mut reader, &mut out, expected)?,
            1 => inflate_huffman(
                &mut reader,
                &mut out,
                expected,
                &fixed_lit()?,
                &fixed_dist()?,
            )?,
            2 => {
                let (lit, dist) = dynamic_tables(&mut reader)?;
                inflate_huffman(&mut reader, &mut out, expected, &lit, &dist)?;
            }
            _ => return Err("DOCX deflate block type is invalid.".to_string()),
        }
        if last {
            break;
        }
    }
    if out.len() != expected {
        return Err("The zip entry size does not match its data.".to_string());
    }
    Ok(out)
}

/// The largest single entry inflate will ever produce, whatever the caller allows.
const MAX_INFLATE: usize = 500 * 1024 * 1024;

fn over_budget() -> String {
    "The zip entry inflates past its declared size.".to_string()
}

struct BitReader<'a> {
    data: &'a [u8],
    bit: usize,
}

impl BitReader<'_> {
    fn bits(&mut self, count: usize) -> Result<u32, String> {
        let mut value = 0u32;
        for i in 0..count {
            let byte_index = self.bit / 8;
            if byte_index >= self.data.len() {
                return Err("DOCX deflate stream ended early.".to_string());
            }
            let bit = (self.data[byte_index] >> (self.bit % 8)) & 1;
            value |= u32::from(bit) << i;
            self.bit += 1;
        }
        Ok(value)
    }

    fn align(&mut self) {
        self.bit = (self.bit + 7) & !7;
    }
}

fn inflate_stored(
    reader: &mut BitReader<'_>,
    out: &mut Vec<u8>,
    budget: usize,
) -> Result<(), String> {
    reader.align();
    let index = reader.bit / 8;
    if index + 4 > reader.data.len() {
        return Err("DOCX stored deflate block is truncated.".to_string());
    }
    let len = u16::from_le_bytes([reader.data[index], reader.data[index + 1]]) as usize;
    let nlen = u16::from_le_bytes([reader.data[index + 2], reader.data[index + 3]]);
    if (len as u16) != !nlen {
        return Err("DOCX stored deflate length check failed.".to_string());
    }
    let start = index + 4;
    let end = start + len;
    if end > reader.data.len() {
        return Err("DOCX stored deflate data is truncated.".to_string());
    }
    if out.len() + len > budget {
        return Err(over_budget());
    }
    out.extend_from_slice(&reader.data[start..end]);
    reader.bit = end * 8;
    Ok(())
}

struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

fn huffman_from_lengths(lengths: &[u8]) -> Result<Huffman, String> {
    let mut counts = [0u16; 16];
    for &len in lengths {
        if len > 15 {
            return Err("DOCX deflate code length is invalid.".to_string());
        }
        if len > 0 {
            counts[len as usize] += 1;
        }
    }
    let mut offsets = [0u16; 16];
    for bits in 1..15 {
        offsets[bits + 1] = offsets[bits] + counts[bits];
    }
    let mut symbols = vec![0u16; lengths.len()];
    for (symbol, &len) in lengths.iter().enumerate() {
        if len > 0 {
            let slot = offsets[len as usize] as usize;
            if slot < symbols.len() {
                symbols[slot] = symbol as u16;
            }
            offsets[len as usize] += 1;
        }
    }
    Ok(Huffman { counts, symbols })
}

fn decode_symbol(reader: &mut BitReader<'_>, table: &Huffman) -> Result<u16, String> {
    let mut code = 0i32;
    let mut first = 0i32;
    let mut index = 0i32;
    for len in 1..16 {
        code |= reader.bits(1)? as i32;
        let count = table.counts[len] as i32;
        if code - first < count {
            let slot = (index + (code - first)) as usize;
            return table
                .symbols
                .get(slot)
                .copied()
                .ok_or_else(|| "DOCX deflate symbol is missing.".to_string());
        }
        index += count;
        first = (first + count) << 1;
        code <<= 1;
    }
    Err("DOCX deflate symbol could not be decoded.".to_string())
}

fn inflate_huffman(
    reader: &mut BitReader<'_>,
    out: &mut Vec<u8>,
    budget: usize,
    lit: &Huffman,
    dist: &Huffman,
) -> Result<(), String> {
    loop {
        let symbol = decode_symbol(reader, lit)?;
        if symbol < 256 {
            if out.len() >= budget {
                return Err(over_budget());
            }
            out.push(symbol as u8);
            continue;
        }
        if symbol == 256 {
            return Ok(());
        }
        let length = length_from_symbol(reader, symbol)?;
        let dist_sym = decode_symbol(reader, dist)?;
        let distance = distance_from_symbol(reader, dist_sym)?;
        if distance == 0 || distance > out.len() {
            return Err("DOCX deflate distance is invalid.".to_string());
        }
        if out.len() + length > budget {
            return Err(over_budget());
        }
        for _ in 0..length {
            let next = out[out.len() - distance];
            out.push(next);
        }
    }
}

fn length_from_symbol(reader: &mut BitReader<'_>, symbol: u16) -> Result<usize, String> {
    const BASE: [usize; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    let index = (symbol as usize).saturating_sub(257);
    if index >= BASE.len() {
        return Err("DOCX deflate length symbol is invalid.".to_string());
    }
    let extra = if EXTRA[index] == 0 {
        0
    } else {
        reader.bits(EXTRA[index] as usize)? as usize
    };
    Ok(BASE[index] + extra)
}

fn distance_from_symbol(reader: &mut BitReader<'_>, symbol: u16) -> Result<usize, String> {
    const BASE: [usize; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const EXTRA: [u8; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];
    let index = symbol as usize;
    if index >= BASE.len() {
        return Err("DOCX deflate distance symbol is invalid.".to_string());
    }
    let extra = if EXTRA[index] == 0 {
        0
    } else {
        reader.bits(EXTRA[index] as usize)? as usize
    };
    Ok(BASE[index] + extra)
}

fn fixed_lit() -> Result<Huffman, String> {
    let mut lengths = [0u8; 288];
    for (i, slot) in lengths.iter_mut().enumerate() {
        *slot = if i < 144 {
            8
        } else if i < 256 {
            9
        } else if i < 280 {
            7
        } else {
            8
        };
    }
    huffman_from_lengths(&lengths)
}

fn fixed_dist() -> Result<Huffman, String> {
    huffman_from_lengths(&[5u8; 32])
}

fn dynamic_tables(reader: &mut BitReader<'_>) -> Result<(Huffman, Huffman), String> {
    let hlit = reader.bits(5)? as usize + 257;
    let hdist = reader.bits(5)? as usize + 1;
    let hclen = reader.bits(4)? as usize + 4;
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let mut clen = [0u8; 19];
    for i in 0..hclen {
        clen[ORDER[i]] = reader.bits(3)? as u8;
    }
    let clen_table = huffman_from_lengths(&clen)?;
    let mut lengths = vec![0u8; hlit + hdist];
    let mut i = 0usize;
    while i < lengths.len() {
        let symbol = decode_symbol(reader, &clen_table)?;
        match symbol {
            0..=15 => {
                lengths[i] = symbol as u8;
                i += 1;
            }
            16 => {
                if i == 0 {
                    return Err("DOCX deflate repeat has no previous length.".to_string());
                }
                let repeat = reader.bits(2)? as usize + 3;
                let value = lengths[i - 1];
                for _ in 0..repeat {
                    if i >= lengths.len() {
                        return Err("DOCX deflate length list overflowed.".to_string());
                    }
                    lengths[i] = value;
                    i += 1;
                }
            }
            17 => {
                let repeat = reader.bits(3)? as usize + 3;
                i = i.saturating_add(repeat);
            }
            18 => {
                let repeat = reader.bits(7)? as usize + 11;
                i = i.saturating_add(repeat);
            }
            _ => return Err("DOCX deflate code-length symbol is invalid.".to_string()),
        }
    }
    if i > lengths.len() {
        return Err("DOCX deflate length list overflowed.".to_string());
    }
    let lit = huffman_from_lengths(&lengths[..hlit])?;
    let dist = huffman_from_lengths(&lengths[hlit..])?;
    Ok((lit, dist))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::io::{Cursor, Write};
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    #[test]
    fn rejects_non_zip() {
        assert!(!looks_like_docx(b"not a docx"));
    }

    fn deflated_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, bytes) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    /// Central-directory record offsets, in order.
    fn central_records(bytes: &[u8]) -> Vec<usize> {
        let eocd = find_eocd(bytes).unwrap();
        let count = u16_le(bytes, eocd + 10).unwrap() as usize;
        let mut offset = u32_le(bytes, eocd + 16).unwrap() as usize;
        let mut out = Vec::new();
        for _ in 0..count {
            out.push(offset);
            let name = u16_le(bytes, offset + 28).unwrap() as usize;
            let extra = u16_le(bytes, offset + 30).unwrap() as usize;
            let comment = u16_le(bytes, offset + 32).unwrap() as usize;
            offset += 46 + name + extra + comment;
        }
        out
    }

    fn set_u32(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn document(text: &str) -> Vec<u8> {
        format!(
            "<w:document><w:body><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Title</w:t></w:r></w:p>\
             <w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body></w:document>"
        )
        .into_bytes()
    }

    #[test]
    fn a_real_deflated_docx_still_parses() {
        let bytes = deflated_zip(&[
            ("[Content_Types].xml", b"<Types/>"),
            ("word/document.xml", &document("[00:01] Hello there.")),
        ]);
        assert!(looks_like_docx(&bytes));
        let transcript = parse_docx("a.docx", &bytes).unwrap();
        assert_eq!(transcript.title, "Title");
        assert_eq!(transcript.source_format, "docx");
    }

    #[test]
    fn crc_matches_the_reference_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn a_document_that_inflates_past_its_declared_size_is_refused_early() {
        // 8 MB of one byte compresses to a few KB; the directory then claims 1,000 bytes.
        let big = vec![b'a'; 8 * 1024 * 1024];
        let mut bytes = deflated_zip(&[("word/document.xml", &big)]);
        let record = central_records(&bytes)[0];
        set_u32(&mut bytes, record + 24, 1_000);
        assert!(bytes.len() < 100_000, "{}", bytes.len());
        let err = parse_docx("bomb.docx", &bytes).unwrap_err();
        assert!(err.contains("past its declared size"), "{err}");
        // Detection never inflates.
        assert!(looks_like_docx(&bytes));
    }

    #[test]
    fn a_document_that_inflates_short_of_its_declared_size_is_refused() {
        let mut bytes = deflated_zip(&[("word/document.xml", &document("x"))]);
        let record = central_records(&bytes)[0];
        set_u32(&mut bytes, record + 24, 5_000);
        let err = parse_docx("short.docx", &bytes).unwrap_err();
        assert!(err.contains("does not match"), "{err}");
    }

    #[test]
    fn a_wrong_checksum_is_refused() {
        let mut bytes = deflated_zip(&[("word/document.xml", &document("x"))]);
        let record = central_records(&bytes)[0];
        let crc = u32_le(&bytes, record + 16).unwrap();
        set_u32(&mut bytes, record + 16, crc ^ 1);
        let err = parse_docx("crc.docx", &bytes).unwrap_err();
        assert!(err.contains("checksum"), "{err}");
    }

    #[test]
    fn overlapping_entries_are_refused_before_anything_is_unpacked() {
        // Ten directory records that all point at the same local data: the classic overlap bomb.
        let big = vec![b'b'; 4 * 1024 * 1024];
        let bytes = deflated_zip(&[("a.txt", &big)]);
        let records = central_records(&bytes);
        let eocd = find_eocd(&bytes).unwrap();
        let cd_start = records[0];
        let record = bytes[cd_start..eocd].to_vec();
        let mut forged = bytes[..cd_start].to_vec();
        let mut directory = Vec::new();
        for i in 0..10u8 {
            let mut copy = record.clone();
            // Rename each copy (a.txt -> 0.txt .. 9.txt) so names differ.
            copy[46] = b'0' + i;
            directory.extend_from_slice(&copy);
        }
        let mut end = bytes[eocd..eocd + 22].to_vec();
        end[8..10].copy_from_slice(&10u16.to_le_bytes());
        end[10..12].copy_from_slice(&10u16.to_le_bytes());
        end[12..16].copy_from_slice(&(directory.len() as u32).to_le_bytes());
        end[16..20].copy_from_slice(&(cd_start as u32).to_le_bytes());
        forged.extend_from_slice(&directory);
        forged.extend_from_slice(&end);
        let mut seen = 0;
        let err = zip_archive_each(&forged, 5_000, 50 << 20, 500 << 20, |_, _| {
            seen += 1;
            true
        })
        .unwrap_err();
        assert!(err.contains("overlap"), "{err}");
        assert_eq!(seen, 0);
        assert!(zip_archive_files(&forged, 5_000, 1_000_000).is_err());
    }

    #[test]
    fn zip_entries_come_one_at_a_time_and_big_ones_are_skipped_uninflated() {
        let small = b"[00:01] small".to_vec();
        let big = vec![b'c'; 3 * 1024 * 1024];
        let bytes = deflated_zip(&[("one.txt", &small), ("big.txt", &big), ("two.txt", &small)]);
        let mut got = Vec::new();
        zip_archive_each(&bytes, 10, 1024 * 1024, 10 * 1024 * 1024, |name, data| {
            got.push((name.to_string(), data.map(|d| d.len())));
            true
        })
        .unwrap();
        assert_eq!(got.len(), 3);
        assert_eq!(got[0], ("one.txt".to_string(), Ok(small.len())));
        assert!(got[1].1.as_ref().unwrap_err().contains("larger than 1 MB"));
        assert_eq!(got[2].1, Ok(small.len()));
        // The declared total is still enforced on top of the per-entry cap.
        let err = zip_archive_each(&bytes, 10, 4 << 20, 2 << 20, |_, _| true).unwrap_err();
        assert!(err.contains("larger than 2 MB"), "{err}");
    }
}
