//! Reading a built ELF artifact from its own bytes.
//!
//! An ELF file says what it is in its header and, when it was not
//! stripped, which crates were linked into it in its symbol table. This
//! module reads both, within bounds, and returns values: nothing here
//! executes the artifact, unpacks it or reaches the network.
//!
//! Only the legacy Rust mangling (`_ZN…`) is read. It is the grammar
//! that names a crate as the first element of a symbol's path, which is
//! what makes the crate of a symbol a fact about the bytes rather than
//! a guess, and it closes the path with the hash Rust writes to
//! disambiguate it, which is what keeps a symbol of another language
//! out. The v0 mangling (`_R…`) names its crate too, but under another
//! grammar, and a name read from it with the wrong grammar would be a
//! claim the bytes do not make.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The bounds of one artifact read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArtifactLimits {
    /// The most bytes an artifact may have.
    pub max_bytes: usize,
    /// The most symbols read from one symbol table.
    pub max_symbols: usize,
}

impl Default for ArtifactLimits {
    fn default() -> Self {
        Self {
            max_bytes: 256 * 1024 * 1024,
            max_symbols: 2_000_000,
        }
    }
}

/// The kind of artifact an ELF file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElfKind {
    /// The file states no type.
    Unstated,
    /// A relocatable object.
    Relocatable,
    /// An executable.
    Executable,
    /// A shared object. A position-independent executable and a shared
    /// library are both this.
    SharedObject,
    /// A core dump.
    Core,
    /// A kind this reader does not name.
    Other(u16),
}

/// Why an artifact was not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactError {
    /// The bytes are not an ELF artifact.
    NotAnElf,
    /// The artifact is above the size limit.
    TooLarge {
        /// The size of the artifact.
        bytes: usize,
        /// The limit.
        limit: usize,
    },
    /// The bytes end before a structure the reader needs.
    Truncated {
        /// What was missing.
        what: &'static str,
    },
    /// The ELF class is not one this reader reads.
    UnsupportedClass {
        /// The class the artifact states.
        found: u8,
    },
    /// The byte order is not one this reader reads.
    UnsupportedByteOrder {
        /// The order the artifact states.
        found: u8,
    },
    /// The symbol table is not laid out the way this reader reads.
    UnsupportedSymbolLayout {
        /// The size of one entry, as the artifact states it.
        entsize: u64,
    },
}

impl std::fmt::Display for ArtifactError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAnElf => write!(f, "the bytes are not an ELF artifact"),
            Self::TooLarge { bytes, limit } => {
                write!(f, "{bytes} bytes exceed the {limit} byte limit")
            }
            Self::Truncated { what } => write!(f, "the artifact ends before {what}"),
            Self::UnsupportedClass { found } => {
                write!(f, "the ELF class {found} is not read; only 64-bit is")
            }
            Self::UnsupportedByteOrder { found } => {
                write!(
                    f,
                    "the ELF byte order {found} is not read; only little-endian is"
                )
            }
            Self::UnsupportedSymbolLayout { entsize } => {
                write!(
                    f,
                    "a symbol entry of {entsize} bytes is not read; 24 bytes are"
                )
            }
        }
    }
}

/// One crate the artifact's symbols name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ArtifactCrate {
    /// The crate, as the symbols spell it.
    pub crate_name: String,
    /// How many symbols name it.
    pub symbols: usize,
}

/// What an ELF artifact says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElfArtifact {
    /// The bytes the artifact was read from.
    pub bytes: usize,
    /// The machine the artifact was built for.
    pub machine: String,
    /// The kind of artifact.
    pub kind: ElfKind,
    /// Whether the artifact carries a symbol table.
    pub symbol_table: bool,
    /// How many symbols were read.
    pub symbols_read: usize,
    /// Whether the symbol table was cut at the limit, so that the
    /// crates it would have named are unknown.
    pub symbols_truncated: bool,
    /// The crates the symbols name, with how many symbols name each.
    pub crates: Vec<ArtifactCrate>,
}

const MAGIC: [u8; 4] = [0x7f, b'E', b'L', b'F'];
const CLASS_64: u8 = 2;
const DATA_LSB: u8 = 1;
const HEADER_SIZE: usize = 64;
const SECTION_SIZE: usize = 64;
const SYMBOL_SIZE: usize = 24;
const SHT_SYMTAB: u32 = 2;
const SHT_DYNSYM: u32 = 11;

/// The fields of the ELF header this reader uses.
struct Header {
    kind: u16,
    machine: u16,
    section_headers: u64,
    section_entry_size: u16,
    section_count: u16,
}

/// The fields of one section header this reader uses.
struct Section {
    kind: u32,
    offset: u64,
    size: u64,
    link: u32,
    entry_size: u64,
}

fn u16_at(bytes: &[u8], offset: usize) -> Option<u16> {
    let raw: [u8; 2] = bytes.get(offset..)?.get(..2)?.try_into().ok()?;
    Some(u16::from_le_bytes(raw))
}

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let raw: [u8; 4] = bytes.get(offset..)?.get(..4)?.try_into().ok()?;
    Some(u32::from_le_bytes(raw))
}

fn u64_at(bytes: &[u8], offset: usize) -> Option<u64> {
    let raw: [u8; 8] = bytes.get(offset..)?.get(..8)?.try_into().ok()?;
    Some(u64::from_le_bytes(raw))
}

/// The bytes of a region of the artifact, or nothing when it is outside.
fn region(bytes: &[u8], offset: u64, size: u64) -> Option<&[u8]> {
    let start = usize::try_from(offset).ok()?;
    let length = usize::try_from(size).ok()?;
    bytes.get(start..)?.get(..length)
}

/// The string a string table holds at `offset`, up to its terminator.
fn string_at(table: &[u8], offset: usize) -> Option<&str> {
    let rest = table.get(offset..)?;
    let end = rest.iter().position(|byte| *byte == 0)?;
    std::str::from_utf8(rest.get(..end)?).ok()
}

/// The machine an ELF file names.
fn machine_name(machine: u16) -> String {
    match machine {
        3 => "x86".to_string(),
        8 => "mips".to_string(),
        20 => "powerpc".to_string(),
        21 => "powerpc64".to_string(),
        40 => "arm".to_string(),
        62 => "x86-64".to_string(),
        183 => "aarch64".to_string(),
        243 => "riscv".to_string(),
        other => format!("machine {other}"),
    }
}

/// The kind an ELF file states.
fn kind_name(kind: u16) -> ElfKind {
    match kind {
        0 => ElfKind::Unstated,
        1 => ElfKind::Relocatable,
        2 => ElfKind::Executable,
        3 => ElfKind::SharedObject,
        4 => ElfKind::Core,
        other => ElfKind::Other(other),
    }
}

/// Every length-prefixed element of a legacy Rust path.
fn legacy_elements(path: &str) -> Option<Vec<&str>> {
    let mut elements = Vec::new();
    let mut rest = path;
    while !rest.is_empty() {
        let digits = rest.len()
            - rest
                .trim_start_matches(|byte: char| byte.is_ascii_digit())
                .len();
        if digits == 0 {
            return None;
        }
        let length: usize = rest.get(..digits)?.parse().ok()?;
        let element = rest.get(digits..)?.get(..length)?;
        elements.push(element);
        rest = rest.get(digits + length..)?;
    }
    Some(elements)
}

/// Whether an element is the disambiguator a Rust symbol ends with.
///
/// The legacy Rust mangling closes a path with the hash of the crate
/// path, written as `h` and sixteen hexadecimal digits. It is the part
/// of the symbol that Rust alone writes, and it is what keeps a symbol
/// of another language out of the crates the artifact is said to ship.
fn is_rust_hash(element: &str) -> bool {
    let Some(digits) = element.strip_prefix('h') else {
        return false;
    };
    digits.len() == 16
        && digits
            .chars()
            .all(|digit| digit.is_ascii_digit() || ('a'..='f').contains(&digit))
}

/// Whether a name can be a crate name.
fn is_crate_name(name: &str) -> bool {
    let mut characters = name.chars();
    match characters.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

/// The crate a mangled Rust symbol names, when it names one.
///
/// Only the legacy mangling is read. A symbol of that grammar starts
/// with `_ZN`, ends with `E` — the marker that closes the path — and
/// carries, as the last element of the path, the hash Rust writes to
/// disambiguate it. The crate is the first element of the path.
///
/// The Itanium C++ mangling starts with `_ZN` as well and can end with
/// `E` too — a function that returns a template type ends with the
/// template arguments' marker — so the marker alone does not tell the
/// two apart. The hash does: a C++ symbol does not write one, and a
/// symbol that does not write one names no crate.
pub fn crate_of_symbol(symbol: &str) -> Option<&str> {
    let rest = symbol.strip_prefix("_ZN")?;
    if !symbol.ends_with('E') {
        return None;
    }
    let path = rest.strip_suffix('E')?;
    let elements = legacy_elements(path)?;
    let name = elements.first()?;
    let hash = elements.last()?;
    if !is_rust_hash(hash) {
        return None;
    }
    if is_crate_name(name) {
        Some(name)
    } else {
        None
    }
}

/// Reads what an ELF artifact says about itself, within the limits.
///
/// The artifact is read, never run: the answer is a set of values taken
/// from the bytes. An artifact with no symbol table is not a failure —
/// it is an artifact that says nothing about the crates it ships, and
/// the answer says so.
pub fn read_elf(bytes: &[u8], limits: &ArtifactLimits) -> Result<ElfArtifact, ArtifactError> {
    if bytes.len() > limits.max_bytes {
        return Err(ArtifactError::TooLarge {
            bytes: bytes.len(),
            limit: limits.max_bytes,
        });
    }
    // The magic number is checked before the size: a file that is not an
    // ELF artifact is not an ELF artifact that happens to be short.
    if bytes.len() >= MAGIC.len() && bytes.get(..MAGIC.len()) != Some(MAGIC.as_slice()) {
        return Err(ArtifactError::NotAnElf);
    }
    if bytes.len() < HEADER_SIZE {
        return Err(ArtifactError::Truncated {
            what: "the ELF header",
        });
    }
    let class = bytes[4];
    if class != CLASS_64 {
        return Err(ArtifactError::UnsupportedClass { found: class });
    }
    let order = bytes[5];
    if order != DATA_LSB {
        return Err(ArtifactError::UnsupportedByteOrder { found: order });
    }
    let header = Header {
        kind: u16_at(bytes, 16).ok_or(ArtifactError::Truncated {
            what: "the ELF header",
        })?,
        machine: u16_at(bytes, 18).ok_or(ArtifactError::Truncated {
            what: "the ELF header",
        })?,
        section_headers: u64_at(bytes, 40).ok_or(ArtifactError::Truncated {
            what: "the ELF header",
        })?,
        section_entry_size: u16_at(bytes, 58).ok_or(ArtifactError::Truncated {
            what: "the ELF header",
        })?,
        section_count: u16_at(bytes, 60).ok_or(ArtifactError::Truncated {
            what: "the ELF header",
        })?,
    };
    let artifact = ElfArtifact {
        bytes: bytes.len(),
        machine: machine_name(header.machine),
        kind: kind_name(header.kind),
        symbol_table: false,
        symbols_read: 0,
        symbols_truncated: false,
        crates: Vec::new(),
    };
    if header.section_count == 0 {
        return Ok(artifact);
    }
    if usize::from(header.section_entry_size) < SECTION_SIZE {
        return Err(ArtifactError::Truncated {
            what: "the section header table",
        });
    }
    let mut sections = Vec::with_capacity(usize::from(header.section_count));
    for index in 0..usize::from(header.section_count) {
        let base = usize::try_from(header.section_headers)
            .ok()
            .and_then(|start| start.checked_add(index * usize::from(header.section_entry_size)))
            .ok_or(ArtifactError::Truncated {
                what: "the section header table",
            })?;
        sections.push(Section {
            kind: u32_at(bytes, base + 4).ok_or(ArtifactError::Truncated {
                what: "a section header",
            })?,
            offset: u64_at(bytes, base + 24).ok_or(ArtifactError::Truncated {
                what: "a section header",
            })?,
            size: u64_at(bytes, base + 32).ok_or(ArtifactError::Truncated {
                what: "a section header",
            })?,
            link: u32_at(bytes, base + 40).ok_or(ArtifactError::Truncated {
                what: "a section header",
            })?,
            entry_size: u64_at(bytes, base + 56).ok_or(ArtifactError::Truncated {
                what: "a section header",
            })?,
        });
    }
    let symbol_section = sections
        .iter()
        .position(|section| section.kind == SHT_SYMTAB)
        .or_else(|| {
            sections
                .iter()
                .position(|section| section.kind == SHT_DYNSYM)
        });
    let Some(index) = symbol_section else {
        return Ok(artifact);
    };
    let symbols = &sections[index];
    if symbols.entry_size != 0 && symbols.entry_size as usize != SYMBOL_SIZE {
        return Err(ArtifactError::UnsupportedSymbolLayout {
            entsize: symbols.entry_size,
        });
    }
    let names = sections
        .get(symbols.link as usize)
        .ok_or(ArtifactError::Truncated {
            what: "the symbol string table",
        })?;
    let table = region(bytes, names.offset, names.size).ok_or(ArtifactError::Truncated {
        what: "the symbol string table",
    })?;
    let available = (symbols.size / SYMBOL_SIZE as u64) as usize;
    let read = available.min(limits.max_symbols);
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for index in 0..read {
        let base = usize::try_from(symbols.offset)
            .ok()
            .and_then(|start| start.checked_add(index * SYMBOL_SIZE))
            .ok_or(ArtifactError::Truncated {
                what: "the symbol table",
            })?;
        let name_offset = u32_at(bytes, base).ok_or(ArtifactError::Truncated {
            what: "the symbol table",
        })? as usize;
        let Some(name) = string_at(table, name_offset) else {
            continue;
        };
        if let Some(crate_name) = crate_of_symbol(name) {
            *counts.entry(crate_name.to_string()).or_insert(0) += 1;
        }
    }
    Ok(ElfArtifact {
        symbol_table: true,
        symbols_read: read,
        symbols_truncated: available > read,
        crates: counts
            .into_iter()
            .map(|(crate_name, symbols)| ArtifactCrate {
                crate_name,
                symbols,
            })
            .collect(),
        ..artifact
    })
}
