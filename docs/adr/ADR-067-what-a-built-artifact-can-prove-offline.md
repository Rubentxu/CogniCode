# ADR-067: What a built artifact can prove offline

**Status**: ACCEPTED
**Date**: 2026-11-21
**Deciders**: CogniCode maintainer

## Context

The dependency inventory of a Cargo workspace keeps four layers apart:
what a manifest asks for (**declared**), what the lockfile pins
(**resolved**), what the source code imports (**observed**) and what a
built artifact ships (**distributed**).

The distributed layer was, at best, half done. An SBOM is a **claim by
its producer**: the document says what an artifact contains, and the
artifact itself is never looked at. The comparison that already exists
(`domain/dependency_inventory/sbom/`) is therefore a comparison between
two claims about the same thing — the lockfile and the document — and
the third party, the artifact, is absent from the conversation. A
producer that ships an SBOM describing something other than what it
built is not contradicted by anything the product holds.

This record answers two questions: **which artifact formats can be
inspected offline, and what does each one actually prove**; and it
fixes the first cut of the distributed layer, with the format chosen
and the coverage declared.

## The criteria

A format was a candidate for the first cut only when all four held.

1. **It can be read from bytes that are already on disk.** No network,
   no registry, no `docker pull`, no execution of the artifact and no
   unpacking into the filesystem. The read is bounded and does not run
   what it reads.
2. **It is deterministic.** The same bytes give the same answer.
3. **It proves something the SBOM cannot.** If everything it yields
   also comes out of the SBOM, it adds nothing. This is the criterion
   that rules out most candidates.
4. **It is boundable.** A huge artifact cannot make the read unlimited:
   the limit is fixed and declared, and a read that was cut says so.

Criterion 3 is the one that decides. An SBOM already states the
components of an artifact, their versions and their hashes. A format
that only republishes those states nothing new.

## What each format can be inspected for

| Format | Read offline | What it proves | What it does not prove |
|---|---|---|---|
| **ELF binary** (the built executable or library) | yes: the bytes of the file | **Which crates were linked into the artifact.** The legacy Rust mangling (`_ZN…`) names the crate as the first element of a symbol's path and closes the path with the hash Rust writes to disambiguate it, so a crate the symbol table names is a crate that is in the bytes. Also the machine, the kind of artifact and whether it was stripped | The **version** of a crate (symbols carry no version); that a crate the symbols do not name is **absent** (inlining, a procedural macro and a stripped binary all leave no symbols) |
| **Cargo auditable section** (`.dep-v0`) | yes, but it needs a zlib inflate and a MessagePack reader | The **exact dependency tree that was compiled in**, with versions and checksums — the strongest statement any format gives | That the artifact was not tampered with; the section is only there if the build used `cargo auditable` |
| **OCI image layout on disk** (`oci-layout`, `index.json`, `blobs/`) | yes: files in a directory | The **content digests the image actually holds**, each recomputed from the bytes, the layer chain, and the build steps the image config records | Which **crates** are inside: a layer is an opaque tarball, and the crates live in the binary that is inside it |
| **Container image tarball** (a `docker save` archive) | yes, but it needs a tar reader and a gzip inflate | The same as the layout, plus the file names of the layers | The crates, for the same reason |
| **`.tar.gz` / `.zip` / `.jar` source or binary archives** | yes | The **file inventory** of the archive, with the digest of each member | Anything about the crates unless the archive carries an SBOM or a lockfile of its own |
| **WASM module** | yes | The **imports** of the module, which name the host interfaces it needs | The crates: a WASM build has no Rust symbols to read |
| **A lockfile inside the artifact** (`Cargo.lock` shipped in the image) | yes | What the **producer believes** it built with — a claim again, like an SBOM | That the binary was built from that lockfile |

Two consequences follow from the table and are worth stating plainly.

* The formats that reach **crate identities** (ELF, the auditable
  section) are the ones that prove something about the artifact
  itself. The formats that reach **content** (the OCI layout, the
  archives) prove the artifact's integrity and its contents, but not
  which crates those contents are.
* An SBOM is the only format in the table whose contents are a
  **claim**, and the only one that can be checked against the others.

## Decision

**The first cut inspects an ELF binary and reads its symbol table.**

The reasons, in the order of the criteria:

1. It is bytes on disk. Nothing is fetched, nothing is executed and
   nothing is unpacked: the reader opens the file, reads it within a
   declared limit and looks at the structures inside.
2. It is deterministic. The same artifact gives the same set of crates.
3. It proves something the SBOM cannot. The SBOM states that a crate
   is in the artifact; the symbol table shows that it is. The two
   disagree in the only way that matters — an SBOM that lists a crate
   the artifact does not carry is **uncorroborated**, and the product
   can say so about the bytes it holds rather than about a document it
   was handed.
4. It is boundable. The read has a byte limit and a symbol limit, and
   a symbol table cut at the limit is reported as cut: the crates it
   would have named are unknown, not absent.

The auditable section would prove more — it carries versions and
checksums — but it costs a zlib inflate and a MessagePack reader, it
is only there when the build used `cargo auditable`, and a crate tree
read from it is a claim by the build about itself. The OCI layout is
the natural next format: its blobs are content-addressed, so the
digests can be recomputed and compared with the hashes an SBOM states
for the files inside the image. It is not the first cut because it
cannot reach crate identities without reading the binary inside the
layer, which is a second cut, not a first one.

**The auditable section and the ELF binary are not rivals.** The ELF
symbol table says which crates are in the artifact; the auditable
section says which versions of them were compiled in. The first cut
takes the one that needs no new dependency and no new decompression
grammar.

## Alternatives considered

### (a) The Cargo auditable section (`.dep-v0`)

It proves more than the symbol table does: the exact tree that was compiled
in, with versions and checksums. It was not chosen because it needs a zlib
inflate and a MessagePack reader — two grammars the product does not have —
and because it is only there when the build used `cargo auditable`. Its
absence is a fact about the build, not a fact about the artifact.

### (b) The layout of an OCI image on disk

It is the natural next format: its blobs are content-addressed, so their
digests can be recomputed and compared with the hashes an SBOM states for the
files inside the image. It was not chosen first because a layer is an opaque
tarball: the crates live in the binary that is inside it, so the layout
cannot reach a crate identity without the same ELF read this cut makes.

### (c) The symbol table of a binary, without the rest of the ELF

The mangling could have been read out of the raw bytes of the file, without
the header and the section table. That would have found crates in files that
are not ELF at all, and every name it found would have been a guess about a
structure it never located. The header says where the symbol table is; the
table says which names it holds.

### (d) Reading the v0 mangling (`_R…`) as well

The v0 mangling names its crate too, under another grammar. Reading it with
the legacy grammar would have produced names the bytes do not spell that
way, so it was left out of this cut rather than read with a grammar that
does not fit it.

### (e) Publishing a version with the crate

The symbol table carries no version, and a version read from anywhere else
would be a second claim about the artifact rather than a fact about its
bytes. The layer names crates and says that it names no versions.

## What the first cut fills, and what it does not

The distributed layer is filled from the artifact's own bytes, and its
coverage is declared rather than assumed:

* an artifact **with** a symbol table fills the layer as `partial`:
  the crates it names are corroborated, and the layer says in words
  that the names carry no versions and that a crate whose symbols were
  inlined leaves none behind;
* an artifact **without** a symbol table (a stripped binary) leaves the
  layer `not collected`, with the reason named. A layer that was not
  read is never published as a zero;
* the SBOM, when one is supplied, is compared with the inventory the
  way every SBOM is compared, and then checked against the artifact:
  the digest the document states for its subject is compared with the
  digest of the bytes that were read, and every component the document
  lists is looked for in the artifact's symbols.

The states are deliberately three-valued. `Corroborated` means the
artifact's symbols name the crate. `Uncorroborated` means they do not,
which is **not** proof of absence: a crate that only contributed a
procedural macro, or whose symbols were inlined, leaves none behind.
`Unknown` means the artifact had no symbol table, so nothing could be
said at all.

## Consequences

* The reader lives in the domain (`domain/dependency_inventory/artifact`)
  and is pure: it takes bytes and returns values. The filesystem read
  is a thin adapter (`infrastructure/artifact`) that returns bytes and
  walks no directory.
* The crate of a component is read with the **same rule** the SBOM
  comparison uses to match a component with a resolved package
  (`sbom::compare::cargo_crate_of`), so a component is not read one way
  in the comparison and another way in the corroboration.
* Only the **legacy** Rust mangling is read. The v0 mangling (`_R…`)
  names its crate too, under another grammar, and a name read from it
  with the wrong grammar would be a claim the bytes do not make. The
  cost of that choice is measured on the `cognicode-core` test binary of
  this revision: its 209,014 legacy symbols name 107 crates, while its
  2,227 v0 symbols name none. The counts depend on the build; the rule
  does not.
* The **hash** is what tells the Rust mangling from the C++ one. The
  Itanium C++ mangling starts with `_ZN` as well, and it can end with
  `E` too: a C++ function that returns a template type ends with the
  template arguments' marker. A symbol is read as a Rust symbol only
  when its path closes with the hash Rust writes (`h` and sixteen
  hexadecimal digits), and every one of the 209,014 legacy symbols of
  that binary carries it. Without the hash, a C++ namespace would be
  read as a crate the artifact ships.
* The next format is the OCI image layout, whose blobs are
  content-addressed: their digests can be recomputed and compared with
  the hashes an SBOM states.
* The cut is reachable through the library
  (`application::artifact_inspection::inspect_artifact`), which fills the
  layer of one unit and checks a supplied SBOM against the bytes it
  read. No surface exposes it yet: the goal `dependencies` still reads
  the distributed layer from an SBOM alone, and its published limits
  still say that the artifact is not inspected. Wiring the goal is the
  next cut, and it has to change that published text with it.

## What is not proved

* That a crate the symbols do not name is absent from the artifact.
* That the crate a symbol names is the **library target** of a package:
  the first element of the path is read as a crate name, and a package
  whose library target has a name of its own is not spelled by its
  package name.
* The version of a crate that is in the artifact.
* That the artifact was built from the revision the inventory
  describes.
* That an SBOM is authentic. A signature is still never verified.

## References

* `crates/cognicode-core/src/domain/dependency_inventory/artifact/` — the
  pure reader and the layer it fills.
* `crates/cognicode-core/src/domain/dependency_inventory/sbom/` — the
  comparison an SBOM is read with.
* `crates/cognicode-core/src/infrastructure/artifact.rs` — the adapter that
  reads the bytes.
* `sandbox/fixtures/dependency-inventory/artifact_fixtures.py` — the
  fixtures, written offline and byte by byte.
