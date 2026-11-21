#!/usr/bin/env python3
"""Builds the built-artifact fixtures of the dependency inventory.

The fixture is a minimal ELF64 executable whose symbol table carries the
legacy-mangled Rust symbols a real `cargo build` leaves behind. It is
written byte by byte here, so that the fixture is the same on every
machine and rebuilding it needs no toolchain and no network:

    python3 -I artifact_fixtures.py            # rewrite the fixtures
    python3 -I artifact_fixtures.py --check    # fail if they are stale

Two artifacts are produced:

* `artifact/elf-app`: the executable, with its symbol table.
* `artifact/elf-app-stripped`: the same executable with the symbol
  table removed, which is what a release pipeline that strips its
  binaries ships.

The symbols are the ones a reader has to tell apart:

* `core`, `serde`, `serde_json`, `aho_corasick`, `smallvec`, `memchr`
  and the local crate `app`: the legacy Rust mangling, where the crate
  is the first path element.
* `_ZN3foo3barEv`: the Itanium C++ mangling, which starts the same way
  and names no crate.
* `_ZN3foo3barSt6vectorIiSaIiEE`: the same mangling on a function that
  returns a template type, so it ends with the marker a Rust path ends
  with. It names no crate either: the hash Rust writes is what tells the
  two apart.
* `memcpy`: a C symbol, which is not Rust at all.
"""

from __future__ import annotations

import argparse
import struct
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ARTIFACTS = HERE / "artifact"

ELF_MAGIC = b"\x7fELF"
ELFCLASS64 = 2
ELFDATA2LSB = 1
EV_CURRENT = 1
ET_DYN = 3
EM_X86_64 = 62

SHT_PROGBITS = 1
SHT_SYMTAB = 2
SHT_STRTAB = 3

STB_LOCAL = 0
STB_GLOBAL = 1
STT_FUNC = 2

ELF_HEADER_SIZE = 64
SECTION_HEADER_SIZE = 64
SYMBOL_SIZE = 24

# The Rust symbols of the fixture: the crate, the path inside it and the
# hash Rust writes to disambiguate the symbol. The crate of a legacy
# Rust symbol is its first path element, and the path closes with the
# hash, which is what tells it from a symbol of another language.
RUST_SYMBOLS: list[tuple[str, list[str], str, int]] = [
    ("core", ["fmt", "write"], "9d3c8a2f5e3b1c7d", STB_GLOBAL),
    ("core", ["ptr", "drop_in_place"], "8899aabbccddeeff", STB_GLOBAL),
    ("serde", ["de", "deserialize"], "1122334455667788", STB_GLOBAL),
    ("serde", ["ser", "serialize"], "2233445566778899", STB_GLOBAL),
    ("serde_json", ["value", "parse"], "3344556677889900", STB_GLOBAL),
    ("aho_corasick", ["AhoCorasick", "find"], "4455667788990011", STB_GLOBAL),
    ("smallvec", ["SmallVec", "push_one"], "5566778899001122", STB_GLOBAL),
    ("memchr", ["memchr"], "6677889900112233", STB_GLOBAL),
    ("app", ["main"], "7788990011223344", STB_GLOBAL),
]

# The symbols that are not Rust: two C++ ones and a C one. They name no
# crate, and the reader has to say so.
OTHER_SYMBOLS: list[tuple[str, int]] = [
    ("_ZN3foo3barEv", STB_GLOBAL),
    ("_ZN3foo3barSt6vectorIiSaIiEE", STB_GLOBAL),
    ("memcpy", STB_GLOBAL),
]

HASH_DIGITS = 16


def legacy_symbol(crate: str, path: list[str], digest: str) -> str:
    """The legacy Rust mangling of one symbol.

    The path is written as its length-prefixed elements, and the path
    closes with the hash Rust writes to disambiguate the symbol: the
    letter `h` and sixteen hexadecimal digits.
    """
    elements = [crate, *path]
    body = "".join(f"{len(element)}{element}" for element in elements)
    return f"_ZN{body}{HASH_DIGITS + 1}h{digest}E"


def align(offset: int, to: int) -> int:
    """The first offset at or after `offset` that is a multiple of `to`."""
    return (offset + to - 1) // to * to


class Section:
    """One section header of the fixture."""

    def __init__(self, name: str, kind: int, offset: int, size: int, align_to: int):
        self.name = name
        self.kind = kind
        self.offset = offset
        self.size = size
        self.link = 0
        self.info = 0
        self.align_to = align_to
        self.entsize = 0


def build(with_symbols: bool) -> bytes:
    """The bytes of the fixture artifact."""
    body = bytearray(ELF_HEADER_SIZE)
    sections: list[Section] = []

    text = b"\x90" * 16
    text_section = Section(".text", SHT_PROGBITS, len(body), len(text), 16)
    body += text
    sections.append(text_section)

    if with_symbols:
        strtab = bytearray(b"\x00")
        entries = [b"\x00" * SYMBOL_SIZE]
        symbols = [
            (legacy_symbol(crate, path, digest), bind)
            for crate, path, digest, bind in RUST_SYMBOLS
        ] + OTHER_SYMBOLS
        for name, bind in symbols:
            offset = len(strtab)
            strtab += name.encode("ascii") + b"\x00"
            info = (bind << 4) | STT_FUNC
            entries.append(struct.pack("<IBBHQQ", offset, info, 0, 1, 0, 0))
        symtab = b"".join(entries)

        strtab_section = Section(".strtab", SHT_STRTAB, 0, len(strtab), 1)
        strtab_section.offset = align(len(body), 8)
        body += b"\x00" * (strtab_section.offset - len(body))
        body += strtab
        sections.append(strtab_section)

        symtab_section = Section(".symtab", SHT_SYMTAB, 0, len(symtab), 8)
        symtab_section.entsize = SYMBOL_SIZE
        symtab_section.info = 1
        symtab_section.offset = align(len(body), 8)
        body += b"\x00" * (symtab_section.offset - len(body))
        body += symtab
        sections.append(symtab_section)

        # The symbol table names the string table it reads its names from.
        symtab_section.link = sections.index(strtab_section) + 1

    shstrtab = bytearray(b"\x00")
    shstr_offsets: dict[str, int] = {}
    for section in sections:
        shstr_offsets[section.name] = len(shstrtab)
        shstrtab += section.name.encode("ascii") + b"\x00"
    shstr_offsets[".shstrtab"] = len(shstrtab)
    shstrtab += b".shstrtab\x00"

    shstrtab_section = Section(".shstrtab", SHT_STRTAB, 0, len(shstrtab), 1)
    shstrtab_section.offset = align(len(body), 8)
    body += b"\x00" * (shstrtab_section.offset - len(body))
    body += shstrtab
    sections.append(shstrtab_section)

    section_header_offset = align(len(body), 8)
    body += b"\x00" * (section_header_offset - len(body))

    headers = bytearray()
    headers += struct.pack("<IIQQQQIIQQ", 0, 0, 0, 0, 0, 0, 0, 0, 0, 0)
    for section in sections:
        headers += struct.pack(
            "<IIQQQQIIQQ",
            shstr_offsets[section.name],
            section.kind,
            0,
            0,
            section.offset,
            section.size,
            section.link,
            section.info,
            section.align_to,
            section.entsize,
        )
    body += headers

    section_count = len(sections) + 1
    header = struct.pack(
        "<16sHHIQQQIHHHHHH",
        ELF_MAGIC + bytes([ELFCLASS64, ELFDATA2LSB, EV_CURRENT, 0, 0]) + b"\x00" * 7,
        ET_DYN,
        EM_X86_64,
        EV_CURRENT,
        0,
        0,
        section_header_offset,
        0,
        ELF_HEADER_SIZE,
        0,
        0,
        SECTION_HEADER_SIZE,
        section_count,
        section_count - 1,
    )
    assert len(header) == ELF_HEADER_SIZE, len(header)
    return header + bytes(body[ELF_HEADER_SIZE:])


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true")
    arguments = parser.parse_args()

    produced = {
        ARTIFACTS / "elf-app": build(with_symbols=True),
        ARTIFACTS / "elf-app-stripped": build(with_symbols=False),
    }
    stale = [
        path.name
        for path, data in produced.items()
        if not path.exists() or path.read_bytes() != data
    ]
    if arguments.check:
        if stale:
            sys.exit(f"stale artifact fixtures: {', '.join(stale)}")
        return 0
    ARTIFACTS.mkdir(parents=True, exist_ok=True)
    for path, data in produced.items():
        path.write_bytes(data)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
