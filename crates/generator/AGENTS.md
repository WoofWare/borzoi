# `borzoi-generator`

Paths that start `docs/`, `tools/`, `crates/` or `nix/` are from the repository root; the others are from this crate's directory.

What a source generator and its host say to each other (WoofWare/borzoi#1744): the
`Input` a generator is called with and the `Output` it gives, as types and as bytes.
`docs/generator-protocol.md` is the format, and says what a run of a generator is.

- **It depends on nothing**, so a generator that links it links no parser. The two
  things a message carries, a syntax tree and the file generated, are bytes here:
  `crates/syntax-wire` and `crates/print-wire` read them.
- **A variant is written by its name.** Requests and results are what grows, and what a
  reader has no name for it refuses by that name (`Malformed::Unknown`). It never skips.
- **Any bytes are answered**, and a message is read only where the document's grammar
  has one.
- **The answers have no order.** `Input` holds them by request, so a generator cannot
  see how its host listed them.
- **The document is the authority, and it is not promised.** `SCHEMA` is a digest of its
  table of values and its grammar, so every change to either is another schema and no
  older one is read.

## Changing the format

A new kind of request needs a line in the grammar, a variant in `src/lib.rs`, its two
places in `src/wire.rs`, a place in the tests' `request_of`, and `SCHEMA` set to what
the failing test names.

## Its tests

They are in `borzoi-cst`'s test binary, `generator`, beside those of the two wires.
This crate has none of its own, and CI's job for `cst` runs them. `schema.rs` there
reads the grammar out of the document and encodes, decodes and draws from it with no
type of this crate.

```sh
nix develop -c cargo test -p borzoi-cst --test all generator::
```
