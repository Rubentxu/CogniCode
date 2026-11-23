//! A minimal, bounded reader for the OSV per-ecosystem archive: a ZIP of one
//! JSON record per file. Only stored and deflated entries are read; ZIP64,
//! encryption and any other method are refused rather than guessed at.

use flate2::Crc;
use flate2::read::DeflateDecoder;
use std::io::Read;

use crate::domain::advisory_matching::FeedLimits;

/// The most bytes one record may have once inflated.
const MAX_ENTRY_BYTES: usize = 8 * 1024 * 1024;

const EOCD_SIG: u32 = 0x0605_4b50;
const CENTRAL_SIG: u32 = 0x0201_4b50;
const LOCAL_SIG: u32 = 0x0403_4b50;

/// The records of an archive joined into one JSON array.
pub(super) struct AssembledFeed {
    pub bytes: Vec<u8>,
}

fn u16_at(data: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?) as usize)
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn truncated<T>(_: T) -> String {
    "the archive is truncated or malformed".to_string()
}

struct Entry {
    name: String,
    method: usize,
    crc: u32,
    compressed: usize,
    uncompressed: usize,
    local_offset: usize,
}

fn end_of_directory(data: &[u8]) -> Result<(usize, usize), String> {
    let lowest = data.len().saturating_sub(22 + 65_535);
    let at = (lowest..=data.len().saturating_sub(22))
        .rev()
        .find(|&at| u32_at(data, at) == Some(EOCD_SIG))
        .ok_or("no end-of-directory record: not a ZIP archive")?;
    let count = u16_at(data, at + 10).ok_or("malformed end-of-directory record")?;
    let offset = u32_at(data, at + 16).ok_or("malformed end-of-directory record")?;
    if count == 0xFFFF || offset == u32::MAX {
        return Err("ZIP64 archives are not supported".to_string());
    }
    Ok((count, offset as usize))
}

fn entries(data: &[u8], limits: &FeedLimits) -> Result<Vec<Entry>, String> {
    let (count, mut at) = end_of_directory(data)?;
    if count > limits.max_records {
        return Err(format!("more than {} entries", limits.max_records));
    }
    let mut found = Vec::with_capacity(count);
    for _ in 0..count {
        if u32_at(data, at) != Some(CENTRAL_SIG) {
            return Err("malformed central directory".to_string());
        }
        let flags = u16_at(data, at + 8).ok_or_else(|| truncated(()))?;
        let method = u16_at(data, at + 10).ok_or_else(|| truncated(()))?;
        let crc = u32_at(data, at + 16).ok_or_else(|| truncated(()))?;
        let compressed = u32_at(data, at + 20).ok_or_else(|| truncated(()))?;
        let uncompressed = u32_at(data, at + 24).ok_or_else(|| truncated(()))?;
        let name_len = u16_at(data, at + 28).ok_or_else(|| truncated(()))?;
        let extra_len = u16_at(data, at + 30).ok_or_else(|| truncated(()))?;
        let comment_len = u16_at(data, at + 32).ok_or_else(|| truncated(()))?;
        let local = u32_at(data, at + 42).ok_or_else(|| truncated(()))?;
        let name = data
            .get(at + 46..at + 46 + name_len)
            .ok_or_else(|| truncated(()))?;
        if flags & 1 != 0 {
            return Err("encrypted entries are not supported".to_string());
        }
        if compressed == u32::MAX || uncompressed == u32::MAX || local == u32::MAX {
            return Err("ZIP64 entries are not supported".to_string());
        }
        found.push(Entry {
            name: String::from_utf8_lossy(name).into_owned(),
            method,
            crc,
            compressed: compressed as usize,
            uncompressed: uncompressed as usize,
            local_offset: local as usize,
        });
        at += 46 + name_len + extra_len + comment_len;
    }
    Ok(found)
}

fn read_entry(data: &[u8], entry: &Entry) -> Result<Vec<u8>, String> {
    if entry.uncompressed > MAX_ENTRY_BYTES {
        return Err(format!(
            "`{}` is above the size limit of one record",
            entry.name
        ));
    }
    let at = entry.local_offset;
    if u32_at(data, at) != Some(LOCAL_SIG) {
        return Err(format!("malformed local header of `{}`", entry.name));
    }
    let name_len = u16_at(data, at + 26).ok_or_else(|| truncated(()))?;
    let extra_len = u16_at(data, at + 28).ok_or_else(|| truncated(()))?;
    let start = at + 30 + name_len + extra_len;
    let raw = data
        .get(start..start + entry.compressed)
        .ok_or_else(|| truncated(()))?;
    let mut out = Vec::new();
    match entry.method {
        0 => out.extend_from_slice(raw),
        8 => {
            DeflateDecoder::new(raw)
                .take(MAX_ENTRY_BYTES as u64 + 1)
                .read_to_end(&mut out)
                .map_err(|e| format!("cannot inflate `{}`: {e}", entry.name))?;
        }
        other => return Err(format!("unsupported compression method {other}")),
    }
    let mut crc = Crc::new();
    crc.update(&out);
    if out.len() != entry.uncompressed || crc.sum() != entry.crc {
        return Err(format!(
            "`{}` does not match its recorded size or checksum",
            entry.name
        ));
    }
    Ok(out)
}

/// Joins the `.json` entries of the archive, in name order, into a JSON array
/// no larger than `limits.max_bytes`. Entries that are not `.json` are
/// ignored; any entry that cannot be read fails the whole archive.
pub(super) fn assemble_feed(data: &[u8], limits: &FeedLimits) -> Result<AssembledFeed, String> {
    let mut json: Vec<Entry> = entries(data, limits)?
        .into_iter()
        .filter(|entry| entry.name.ends_with(".json"))
        .collect();
    json.sort_by(|a, b| a.name.cmp(&b.name));
    let mut bytes = vec![b'['];
    for (index, entry) in json.iter().enumerate() {
        let record = read_entry(data, entry)?;
        if bytes.len() + record.len() + 2 > limits.max_bytes {
            return Err(format!("the records exceed {} bytes", limits.max_bytes));
        }
        if index > 0 {
            bytes.push(b',');
        }
        bytes.extend_from_slice(&record);
    }
    bytes.push(b']');
    Ok(AssembledFeed { bytes })
}
