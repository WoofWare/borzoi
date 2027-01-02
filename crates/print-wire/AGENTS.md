# `borzoi-print-wire`

Paths that start `docs/`, `tools/`, `crates/` or `nix/` are from the repository root; the others are from this crate's directory.

A `borzoi-print` tree as bytes: `write` and `read`. It is the part of the
interface to a source generator that carries its output
(WoofWare/borzoi#1744). `docs/print-wire.md` is the format, and the reason for
its shape.

- **The reader builds through the tree's public constructors and nothing else.**
  Being outside `borzoi-print` is what proves it. The reader holds no rule about
  what F# takes: a refusal is a constructor's, passed on with its reason and the
  path of the value (`ReadError`). Don't add a check here that belongs there.
- **One wire for each tree.** What `read` takes is what `write` gives back, byte
  for byte, so a wire can be compared and hashed for its tree.
- **Any bytes are answered**: nesting is bounded (`MAX_DEPTH`, on a stack of
  `STACK_BYTES`), and nothing is allocated for a length before its elements are
  read. Both functions need that stack from their caller. What the tree's
  constructors cost is theirs (#1986 has the ones out of proportion). A `match` in a type that holds itself reads each arm in a frame of its
  own (`Reader::arm`), or an unoptimised build's stack for a level is the sum of
  the arms'.
- **The document is the authority**, and the format is part of the protocol that
  generators speak. Generators that people have already built use it, so once a
  version of the protocol is released its format can't change. The bytes don't
  say which version they are of: the message that carries them does.

## Changing the format

**First read "Changing a format" in `crates/generator/AGENTS.md`.** It says when
a change needs a new version of the protocol, and how to add one.

A new tree form needs a variant or a field in the grammar, in `src/write.rs` and
in `src/read.rs`, at the end of its union (a tag is a position). A new reason to refuse needs a row in
`print_roundtrip::wire::refusals`, and a rule in the document's "What a reader refuses", which
`print_roundtrip::refusal_rules` checks. An author who doesn't read Rust has only that to go by.

## Its tests

They are in `borzoi-cst`'s test binary, `print_roundtrip::wire`, beside the
generator over the whole tree that they need. None of them asks FCS anything, but
`print_roundtrip::refusal_rules`, which checks the document's rules, does.
This crate has none of its own, and CI's job for `cst` runs them.
`schema.rs` there reads the grammar out of the document and encodes, decodes and
draws from it with no type of this crate, so the grammar cannot drift from the
code. The table of values is prose and is written out again there, so a change to
a row fails only the digest. `meaning.rs` holds what the document says a wire
means to the tree's `Debug` output, name by name, so the writer and the reader
cannot be wrong alike: a variant or a field is named in the grammar as it is in
the tree, and a new type of the tree that the grammar leaves out, as it holds one
value and no more, is added to its `WRAPPERS`. `mod.rs` states the properties.

```sh
nix develop -c cargo test -p borzoi-cst --test all print_roundtrip::wire::
nix develop -c cargo test --release -p borzoi-cst --test all print_roundtrip::wire::bounds::
```

The second is for a change to the reader's or the writer's recursion: the stack
is stated for both builds.
