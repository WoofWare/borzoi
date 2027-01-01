# `borzoi-cst`

Paths that start `docs/`, `tools/`, `crates/` or `nix/` are from the repository root; the others are from this crate's directory.

The lexer, lex-filter (offside rewriter),
recursive-descent parser, and the CST/AST: a flat preorder table per file
(`docs/flat-syntax-tree-plan.md`) behind rowan's red-tree API, written
directly by the parser. Its tests turn on the `rowan-reference` feature,
under which every parse also builds rowan's green tree and asserts the two
trees are the same, and `token-reference`, under which every lex asserts
that the raw token table rebuilds the full-trivia driver iterator's stream
(`docs/token-pipeline-soa-plan.md`), and `walk-reference`, under which every
parse asserts that the diagnostics' partial scans (the warn directives off the
raw table, the feature gates' kind-filtered walk) find what a walk over every
element of the tree finds, and `view-reference`, under which every parse
asserts that the exhaustive child views agree with the tree (below), and
`fsyacc-reference`, which compiles in FCS's own parser tables
(`parser::fsyacc`, FsYacc's output for pars.fsy) to grade our parser's
recovery by. Those tables are checked in from the FSharp.Compiler.Service
that `tools/fcs-dump` pins, and `tests/all/fsyacc_tables.rs` holds them to
it (`fcs-dump parser-tables`) and to pars.fsy; after bumping that package,
regenerate them with `BORZOI_REGENERATE_FSYACC_TABLES=1 nix develop -c cargo
test -p borzoi-cst --test all fsyacc_tables::`. On top of the tables,
`fsyacc-engine` runs FsYacc's engine (`parser::fsyacc::engine`) over the
terminals FCS's own lex filter returns (`common::fcs_terminals_at`), running no
grammar action; `tests/all/fsyacc_engine.rs` holds it to where F# reports
FS0010 and to how F#'s parse ends, and `fsyacc-units` reads FCS's
module-level declarations off the engine's reductions (`parser::fsyacc::units`).
Self-contained: depends only on `logos` and
`text-size` (and, behind that test-only feature, `rowan`). Intended to be
reusable outside this repo, through its *substrate*: the untyped tree
(`SyntaxNode`, `SyntaxKind`, `AstNode`) and the version gate
(`syntax::projection`), and through one typed facade per language version,
`syntax::{v4_6, v4_7, v5 … v11, preview}`, each behind the cargo feature of
its name (`unstable-preview` for `preview`) and read through
`Parse::view::<syntax::vN::ParsedInput>()`. A facade owns every node type
and enum of its version's surface; `tools/astgen` generates each from its
lock (`crates/cst/facades/vN.lock`), and a version whose surface equals an
earlier one's is an alias of it. The unpublished `preview` facade's lock is
derived from the union's and regenerated freely. The facades up to `v11`
are **published**: frozen, their locks astgen's input rather
than its output, changing only by the additions
`tools/ci/facade-lock-check.sh` allows, each distinct one with a frozen
consumer fixture (`tests/all/facade_consumers/`) that must keep compiling.
A union accessor or derive added later is opt-in for a frozen facade, and
an enum it never declared (with what names it) is simply not offered, but
a union change that would break one or open a hole in it fails astgen until
the lock takes it or `ACCEPTED_DIVERGENCES` records why not; see "Publishing a
facade" in `docs/ast-versioning-plan.md`, which is also the runbook for
publishing a new language version's facade. The
typed AST the facades re-cast — the *union* of every language version's
surface (`ImplFile`, `Expr`, `Pat`, `Type`, `ModuleDecl`, …, in
`syntax/union.rs` and `syntax/generated/`) — gains a variant whenever a
construct is modelled, so it is exported, at unchanged `syntax::` paths, only
under the `unstable-union` feature. `borzoi-sema`, the LSP,
`borzoi-corpus-diff` and cst's own tests turn it on, and sema and the LSP
turn on no facade; workspace builds therefore always have the union, so CI's
lint job also builds, lints and documents the crate without it.
Publishing a facade publishes its wire form too (`crates/syntax-wire`,
`docs/syntax-wire.md`): astgen generates a schema, a reader and a writer from
each published lock, so an accessor a lock gains (but for one that answers with
a range alone) makes another schema, which refuses the wires of the one before.
Source generators that people have already built read those wires, so another
schema needs a new version of their protocol: read "Changing a format" in
`crates/generator/AGENTS.md` first.
`tests/all/syntax_wire` holds the wire to the facade.
`tests/all/facade_properties` holds every facade's node types, enums and
accessors to the union's (P2–P4 of `docs/ast-versioning-plan.md`) over a
table astgen generates from the locks.

A typed accessor filters a node's children by kind and skips the rest, so a
walk that must decline on a child it does not account for reads that node
through its **exhaustive child view** instead: `view()` yields every
non-trivia child as a variant of a closed enum (`LongIdentPatChild`, …), or
an `UnexpectedChild` for one the view does not declare. astgen generates the
views from `tools/astgen/src/views.rs` into `syntax/generated/union_views.rs`,
outside the union's lock and every facade, for exactly the node types some
walk reads that way. The walk matches the variants without a wildcard, so a
child kind the table comes to declare is a compile error there until it is
handled; and `view-reference` fails this crate's tests when a parse that
recovered from nothing holds a child under a viewed node that its view does
not declare, so the table follows the parser. Nothing stops a walk calling a
filtering accessor on a node it never viewed, so its tests run it under
`accessor_trace::audit` (the `accessor-trace` feature) and assert that
`Audit::unaccounted` is empty: every node whose child list is read while the
audit runs (by an accessor, by a children iterator as it advances, or by the
walk itself) must be one whose view classified every child. No accessor calls
a view, so every view is the walk's; a subtree walk or positional search
panics during an audit, so a walk makes whole-file scans outside it. Every
navigation method and iterator of the tree's handles has its role pinned and
exercised in `tests/all/accessor_audit.rs`, so a new one cannot bypass it.
Walk audits live in `borzoi-corpus-diff` (`tests/project_resolution/walk_audit_grid.rs`),
since the feature reaches a crate's examples through its dev-dependencies and
`borzoi-sema`'s instruction-count examples must build as the server does.

`doc_comment` says which `///` comment F# attaches to a declaration. The `doc` accessors use
it. The LSP's hover text doesn't: it has its own rules, in `crates/lsp/src/xml_doc/source.rs`.
`tests/all/parser_diff_doc_comments.rs` holds `doc_comment` to FCS, and the corpus sweep
(`parser_corpus_diff`) compares every doc comment in the corpus.

## Working here

Iterate with `nix develop -c cargo test -p borzoi-cst`; the repository's root `AGENTS.md` has the pre-push gate.

This crate's CI job also runs ignored sweeps, which `cargo test` skips. Run them before pushing:

```sh
bash tools/ci/corpus-sweeps.sh cst            # all of them
bash tools/ci/corpus-sweeps.sh --list cst     # their names, to run one
```

Workspace builds always turn `unstable-union` on, so after a change here run CI's featureless pair as well:

```sh
nix develop -c cargo clippy -p borzoi-cst --lib -- -D warnings
RUSTDOCFLAGS="-D warnings" nix develop -c cargo doc -p borzoi-cst --no-deps --document-private-items
```

Read first:

- `docs/fcs-differential-testing.md` before touching the lexer, lex-filter or parser: the FCS differentials, the corpus gate, and the workflow for adding a construct
- `docs/ast-versioning-plan.md` ("Publishing a facade") before changing a facade or its lock
- `docs/parser-recovery-oracle.md` before changing error recovery
- `tests/all/fcs_divergence.rs` (its module docs) for the full parser-vs-FCS worklists behind `parser_corpus_diff`
- skill: `fsharp-fcs-differential-gotchas`
