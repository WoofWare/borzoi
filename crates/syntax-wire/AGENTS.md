# `borzoi-syntax-wire`

Paths that start `docs/`, `tools/`, `crates/` or `nix/` are from the repository root; the others are from this crate's directory.

The syntax tree of an F# file as bytes: what a host answers a source generator
that asks for one (WoofWare/borzoi#1744). `docs/syntax-wire.md` is the format, and
the reason for its shape. A generator links the reader, which depends on nothing;
the host turns on the `write` feature, which brings `borzoi-cst`.

- **Generated from the locks.** `tools/astgen/src/wire.rs` writes, for each
  distinct published facade, `schemas/<facade>.txt`, the reader's types and table
  (`src/generated/<facade>.rs`), and what the writer asks of each node
  (`src/generated/write/<facade>.rs`). By hand are the one reader over any
  facade's table (`src/read.rs`), what such a table is (`src/schema.rs`), what an
  accessor answers from (`src/tree.rs`), and the walk that writes
  (`src/write.rs`). Nothing by hand is about one node type: a rule that needs one
  belongs in the lock.
- **`Unsupported` is the one node that no lock has.** It stands for syntax that the
  facade can't express (`docs/syntax-wire.md`), and `wire.rs` adds it to each schema and
  reader. `MARKABLE` there lists the dispatch enums that can have one, and a dispatch enum that is
  neither there nor in `NOT_MARKABLE` fails astgen. Before you add one to `MARKABLE`, check that no
  accessor filters the same nodes down to some of them, as a record's `fields` does: a marker would
  silently be missing from it. Nothing writes an `Unsupported` today, and the corpus sweep holds
  the writer to that.
- **A node is written once**, though several accessors may answer with it, after
  every node it refers to. So neither side recurses over the tree.
- **The writer writes what the facade answers**, through its public accessors, of
  a parse with no error. It holds no opinion of its own about the tree.
- **A schema's comments are for an author who doesn't read Rust.** Each node has the doc comment of
  its first syntax kind in `crates/cst/src/syntax/kinds.rs`, and each field that of its accessor in
  `union.rs` there. So write those in F#'s terms, and say when an optional field is missing. `tools/astgen/src/comments.rs` turns Rust's links into plain names, and
  leaves out a sentence with a link to what the schema doesn't have. It also leaves out a paragraph
  that starts with "If the file has an error,", since such a file has no wire. Comments aren't in the
  digest.
- **`always-seen.txt` is measured.** It lists the optional fields that no file lacks, of the corpus and
  the fixtures of `syntax_wire::written`, and the schemas say so. The sweep of the corpus fails if the list is wrong, and prints the
  difference.
- **Any bytes are answered**: what is no wire of the facade is refused, and what is
  read is of the schema, so an accessor cannot fail. The memory a read holds is in
  proportion to the bytes.
- **The schemas are part of the protocol that generators speak.** A wire names
  its schema by a digest of `docs/syntax-wire.md`'s table of values and the
  facade's schema, and a reader takes no other. An accessor a lock gains is
  another schema, unless it answers with a range alone. Generators that people
  have already built can only read the schemas of their version of the protocol,
  so another schema needs a new version. Read "Changing a format" in
  `crates/generator/AGENTS.md` before you change a lock or the table.

## Its tests

They are in `borzoi-cst`'s test binary, `syntax_wire`, beside the corpus and the
facades. This crate has none of its own, and CI's job for `cst` runs them.
`table.rs` there is generated from the locks too, and asks every accessor of both
sides; `schema.rs` reads the schemas and encodes, decodes and draws files with no
type of this crate. `mod.rs` states the properties.

**A wire says everything that F#'s tree does**, but for what `ACCEPTED` in `collisions.rs` lists.
This is tested and not proven. `collisions.rs` searches for two texts with the same wire that F#'s
parser gives different trees. If it finds a pair, give the facades an accessor for what differs
(`docs/ast-versioning-plan.md`, "Opting into union growth"). Add to `ACCEPTED` only what no program can
show, or what a generator can see is missing.

```sh
nix develop -c cargo run -p borzoi-astgen --example generate      # after a change to wire.rs or a lock
nix develop -c cargo test -p borzoi-cst --test all syntax_wire::
bash tools/ci/corpus-sweeps.sh syntax-wire                        # every corpus file, at every version
bash tools/ci/corpus-sweeps.sh wire-collisions                    # the search, near a quarter of the corpus's constructs
BORZOI_COLLISION_STRIDE=1 bash tools/ci/corpus-sweeps.sh wire-collisions  # near all of them, before you change a format
nix develop -c cargo clippy -p borzoi-syntax-wire -- -D warnings  # the reader alone, as a generator builds it
```
