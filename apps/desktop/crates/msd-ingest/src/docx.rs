//! DOCX: zip with `word/document.xml`. First bold paragraph is the title.
//! Zip-bomb guard: 100 MB uncompressed and 1,000 entries.

use msd_types::CanonicalTranscript;

use crate::txt::parse_txt;
use crate::untimed::parse_untimed;

const MAX_UNCOMPRESSED: usize = 100 * 1024 * 1024;
const MAX_ENTRIES: usize = 1_000;

pub fn looks_like_docx(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK") && extract_document_xml(bytes).is_ok()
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
    let body = paragraphs
        .iter()
        .map(|item| item.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let mut transcript = if crate::txt::looks_like_txt(&body) {
        parse_txt(file_name, &body)
    } else {
        parse_untimed(file_name, &body)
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
/// `max_total` uncompressed bytes. Folders and hidden files are skipped.
pub fn zip_archive_files(
    bytes: &[u8],
    max_entries: usize,
    max_total: usize,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let entries = list_zip_entries(bytes)?;
    if entries.len() > max_entries {
        return Err(format!("The zip has more than {max_entries} files."));
    }
    let mut total = 0usize;
    let mut out = Vec::new();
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
        total = total.saturating_add(entry.uncompressed_size);
        if total > max_total {
            return Err("The zip is larger than 500 MB when unpacked.".to_string());
        }
        let data = read_zip_entry(bytes, entry)?;
        out.push((entry.name.clone(), data));
    }
    Ok(out)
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
            compressed_size,
            uncompressed_size,
            local_offset,
        });
        offset = name_end + extra_len + comment_len;
    }
    Ok(entries)
}

fn read_zip_entry(bytes: &[u8], entry: &ZipEntry) -> Result<Vec<u8>, String> {
    let offset = entry.local_offset;
    if offset + 30 > bytes.len() || &bytes[offset..offset + 4] != b"PK\x03\x04" {
        return Err("DOCX local zip header is damaged.".to_string());
    }
    let name_len = u16_le(bytes, offset + 26)? as usize;
    let extra_len = u16_le(bytes, offset + 28)? as usize;
    let data_start = offset + 30 + name_len + extra_len;
    let data_end = data_start + entry.compressed_size;
    if data_end > bytes.len() {
        return Err("DOCX zip data is truncated.".to_string());
    }
    let compressed = &bytes[data_start..data_end];
    match entry.method {
        0 => Ok(compressed.to_vec()),
        8 => inflate(compressed, entry.uncompressed_size),
        _ => Err("DOCX uses an unsupported zip compression.".to_string()),
    }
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

/// Raw DEFLATE inflate for zip method 8. Covers stored, fixed, and dynamic blocks.
fn inflate(input: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut reader = BitReader {
        data: input,
        bit: 0,
    };
    let mut out = Vec::with_capacity(expected.min(1_048_576));
    loop {
        let last = reader.bits(1)? == 1;
        let kind = reader.bits(2)?;
        match kind {
            0 => inflate_stored(&mut reader, &mut out)?,
            1 => inflate_huffman(&mut reader, &mut out, &fixed_lit()?, &fixed_dist()?)?,
            2 => {
                let (lit, dist) = dynamic_tables(&mut reader)?;
                inflate_huffman(&mut reader, &mut out, &lit, &dist)?;
            }
            _ => return Err("DOCX deflate block type is invalid.".to_string()),
        }
        if out.len() > MAX_UNCOMPRESSED {
            return Err("DOCX uncompressed size is over 100 MB.".to_string());
        }
        if last {
            break;
        }
    }
    Ok(out)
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

fn inflate_stored(reader: &mut BitReader<'_>, out: &mut Vec<u8>) -> Result<(), String> {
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
    lit: &Huffman,
    dist: &Huffman,
) -> Result<(), String> {
    loop {
        let symbol = decode_symbol(reader, lit)?;
        if symbol < 256 {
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

    #[test]
    fn rejects_non_zip() {
        assert!(!looks_like_docx(b"not a docx"));
    }
}
