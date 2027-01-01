# `borzoi-sema`

Paths that start `docs/`, `tools/`, `crates/` or `nix/` are from the repository root; the others are from this crate's directory.

Semantic analysis (name resolution and type
inference) over the `borzoi-cst` AST. `resolve_file`
builds a position-ordered scope tree and resolves each name use to its
defining binder; `resolve_project` folds that over the Compile order,
threading each file's exports forward; `AssemblyEnv` resolves
fully-qualified paths into referenced assemblies via the
`borzoi-assembly` entity model. `infer_file` infers a resolved file's
types and `infer_project` folds it over the Compile order; each records
only the types and member resolutions it is certain of and defers the
rest. Depends on `borzoi-cst`, `borzoi-assembly` and
`borzoi-verdict`. Differentially tested against FCS; consumed by the
LSP at runtime (`crates/lsp/src/semantic.rs`).
What a file contributes to later files is its `FileSurface`, and
`surface_file` computes it with a walk that skips every expression. Under
the `surface-reference` feature (on in sema's tests, and in the
whole-project gate through `borzoi-corpus-diff`'s feature of that name)
every `resolve_file` also runs that walk and panics unless the two
surfaces are equal, so a surface field that a body decides fails wherever
a file is resolved.
The use differentials only see a binder the walk missed when some graded
use sits in its scope with an outer target to commit to, so **binder
completeness** checks the binders themselves
(`test_support::binder_completeness`): every binder FCS declares — a
definition record, or the declaration a use names — must be one the walk
interns (a `Def`) or knows it declines (`ResolvedFile::opaque_binders`,
`ResolvedFile::opaque_regions`). `tests/all/binder_site_grid.rs` is the
closed table of F#'s binding constructs, each FCS-graded under an empty
and a BCL environment with each row's status pinned; the FCS-graded grids,
`resolve_corpus_diff` and the whole-project gate run the same check on
every cell and file. A binding construct the walk does not know about
starts as a row in that table, not a review finding.
An `open` of one of the project's own modules can hide any library name, because
the module may declare that name too. Past one, a library's name is answered only
where no file of the project declares it, where the references have just one thing
that it can be in all that the file's `open`s can reach, and where F# is certain to
have that in scope (`resolve/opened_modules.rs`, `assembly_env/sole.rs`). Of a type
in an F# library, only a union's cases are answered there. Our index of a library
doesn't list the members of its types, so a static member such as `Async.Sleep` gets
no answer. That is a known limit and not a review finding. Four groups in
`tests/all/` hold all this to FCS: `own_module_names_grid` for what the project may
declare, `own_module_contest_grid` and `own_module_cases` for what the libraries may
hold, and `own_module_damage_grid` for files with a syntax error.
Every range sema records or looks up is FCS's, so a token's range is read
through `borzoi_sema::FcsRange::fcs_range`, and `clippy.toml` bans
`SyntaxToken::text_range` in sema and the LSP. They differ only for the
glued `(*)`, which the tree spells as `(`, `*`, `)` (what every frozen
facade's name accessors return) and FCS names over all three characters
(`borzoi_cst::syntax::fcs_ident_range`).
Inferred types are not bounded by the tree (each line of `let gK x =
g(K-1) (g(K-1) x)` doubles one), so every walk of the unification table
counts against a type budget (`MAX_TYPE_NODES`, `MAX_TYPE_DEPTH`), and a
file whose inference reaches it publishes no inferred type at all
(`InferredFile::type_budget_exceeded`). `tests/all/infer_type_budget.rs`
runs the growth families under a memory, time and stack limit
(`borzoi_oracle_harness::alloc_limit`, `stack_probe::run_case_limited`);
`infer_corpus_diff` fails if real code comes within a factor of 8 of it.
Resolution and inference recurse once per level of the tree, so what
bounds their stack is the parser's `MAX_TREE_HEIGHT`: `WALK_STACK_BYTES`
is the stack they need for any tree it returns, the LSP's request thread
is spawned with it, and `tests/all/walk_stack_bound.rs` (and the LSP
crate's twin, over the whole request loop) holds every repetition form of
the grammar to half of it, each case in a child process. A change that
fattens a frame on a walk's recursion fails there, naming the shape. A walk
that declines at the top of a tree survives any stack, so how deep each
walk reached into each case is pinned in
`tests/manifests/walk_stack_bound.txt`.
What a dependant reads of an F# project handed to FCS from source is
`fcs-dump`'s `referenced` op, read through `tests/all/common/referenced.rs`:
the signature streams that cross the `FSharpReference` boundary, decoded
into `borzoi_assembly::existence` rows, which the reader holds to FCS's own
view of the imported assembly and to the DLL FCS compiles from the same
arguments (D1), or why no reading is known: a refusal
(`borzoi_oracle_harness::project_graph::RefusalCause`), or a signature the
decoder cannot read. FCS's view never stands in for an undecodable
signature. A producer is described once, as a
`borzoi_oracle_harness::project_graph::GraphCell`, and the oracle's
requests and the subject's input (`common::referenced::parse_cell`, the
reference list) are all built from it. `tests/all/referenced_oracle.rs`
tests the oracle itself: an inventory of producers with each verdict
pinned, a trigger and a near miss for each way a producer goes ungraded,
a probe that a cache planted across requests is caught, and one that a
compile refused a file leaves the earlier DLL alone.
In an expression F# looks for a module of a path's head before a type of
it, so where a file's own type would answer `A.B`, sema declines if a
referenced F# assembly whose signature data it read declares a module that
source could call `A` and seems to mention `B`
(`ExistenceSet::a_module_may_take_the_path`, #1996). It looks only at
assemblies it read. An assembly it didn't read at all, or whose index or
signature data it couldn't read, may declare such a module too, and sema
still answers with the file's own type there, as it did before the check.
That is #2460, a known limit and not a review finding: declining there
cost 835 right answers in the project corpus with one reference unread.

## Working here

Iterate with `nix develop -c cargo test -p borzoi-sema`; the repository's root `AGENTS.md` has the pre-push gate.

This crate's CI job also runs ignored sweeps, which `cargo test` skips. Run them before pushing:

```sh
bash tools/ci/corpus-sweeps.sh sema            # all of them
bash tools/ci/corpus-sweeps.sh --list sema     # their names, to run one
```

Workspace builds always turn this crate's `test-support` feature on, so an item gated on `any(test, feature = "test-support")` can hide a use or an intra-doc link from them. After a change here run CI's featureless pair as well:

```sh
nix develop -c cargo clippy -p borzoi-sema --lib -- -D warnings
RUSTDOCFLAGS="-D warnings" nix develop -c cargo doc -p borzoi-sema --no-deps --document-private-items
```

Read first:

- skills: `member-resolution-soundness` (before any member-access or inheritance change), `resolution-explain`, `fsharp-fcs-differential-gotchas`
- `tests/all/resolve_divergence.rs` (its module docs) for the per-construct worklists behind `resolve_corpus_diff`
