# `borzoi-print`

Paths that start `docs/`, `tools/`, `crates/` or `nix/` are from the repository root; the others are from this crate's directory.

An owned F# syntax tree a program builds
(`tree`, with validated names in `names`), and a *reference* printer that
writes it as source: every expression, pattern and type parenthesised, every
expression on one line, verbose forms throughout. It is the output half of
source generation; `borzoi-cst`'s lossless tree comes only from parsing.
The tree's types take the F# version they target (`version`: `Expr<V8_0>`
and so on), and a construct a version lacks carries that version's
uninhabited gate, so a tree cannot hold it. Each gate is named after FCS's
`LanguageFeature` and held to `borzoi-cst`'s feature table, its only
dependency. Its correctness oracle is in `borzoi-cst`'s tests
(`tests/all/print_roundtrip/`), beside the FCS harness it needs: for a tree
`t` at version `V`, FCS at `V` must parse `print(t)` with no diagnostic at
all and its parse must lower back to `t` exactly (and our parser must agree
with FCS); generated trees are checked at `preview` too, and each gated
construct must type-check at its version and be rejected one version below
it, by FCS's parser's FS3350 or, for a gate only the checker enforces, by
its checker (`print_roundtrip::gates`). The checker cannot grade a tree with
unbound names, so it grades the trees written over `print_roundtrip::check`'s
typed prelude: the gates, the exhaustive table of computation-expression
statements nested in each other, and random trees drawn for a type out of
the prelude's names (`print_roundtrip::typed`), at every version, where it
must report no error. That generator keeps out only what the checker refuses
for name resolution's or inference's reasons, so an error it finds is a hole
in the types or a printer bug, and each draw is capped in filter
rejections, so a filter that cannot pass fails naming itself rather than
spinning. A computation expression's body takes the context it sits in (a
builder's braces or a list's brackets, `tree::Context`), as a tree takes its
version, because the checker reads the two differently. The trees come from a generator over the
whole tree at every version, from exhaustive tables of keywords, short
operator spellings, computation-expression statements nested in each
other, and pairs of declarations in one list (`print_roundtrip::duplicates`,
which holds the tree to the checker's FS0037 refusals, with lists drawn over
names that are each other's derived spellings), patterns that bind one name
twice or hold an or-pattern whose sides bind different names
(`print_roundtrip::binds_once`, which holds the tree's refusals to a
transcription of FCS's rules on every pattern up to a size, and the
transcription to the checker's FS0038 and FS0018 at every site of one
pattern and a `let!`'s, on a domain of patterns whose names it reads as FCS
does, at every version; and likewise, soundly, a function's or a lambda's
parameters), constructor patterns with an argument before the last that F#
does not read as an expression (`print_roundtrip::expr_args`, which holds a
transcription of FCS's conversion of a pattern to an expression to the
checker's FS0723 on a domain of well-typed arguments of an active pattern,
at every version, and pins how many shapes the transcription refuses that
the tree builds, #1454), `CompiledName`
on a binding of several values (`print_roundtrip::compiled_name`, which
holds the tree's refusals to the checker's FS0755 over that domain's
patterns and a table of attributes, each way the tree reads one beside how
FCS does, at every place a `let` sits and every version, pinning the cells
it refuses soundly but not exactly, among them every one below F# 8.0,
whose oracle predates the rule), and
from every corpus file lowered with the unmodelled declarations
dropped (`print_roundtrip::corpus`, pinned per file). When the oracle finds
a value F# cannot express, the fix is to the tree's types, so that value
cannot be built; CI runs the printer's tests under the `cst` change filter.

The crate's own tests (`tests/all/`) need no F# compiler. `stack_bound` holds
the binding check to the printer's stack: each holder that checks what a
pattern binds (`LinearPat`, `Params`, `LetBang`, and `Binding`, which counts a
pattern's names for `CompiledName`) must take, on one stack, every position of
a pattern nested in itself one level deeper than the printer survives there.
A holder that refuses hands its parts back, so that a deep pattern is dropped
where its caller chooses. The check, and the reading of a parameter's names
beside it, keep their own stacks of what is left to do, so the stack a holder
needs does not grow with the pattern's depth. A walk's frames and the
printer's shrink differently under optimisation, so after a change to a walk
over a pattern run the group in both builds:
`nix develop -c cargo test -p borzoi-print --test all stack_bound::` and the
same with `--release`.

## Working here

Iterate with `nix develop -c cargo test -p borzoi-print`, which runs only the
printer's own tests. Its FCS round-trip oracle lives in `borzoi-cst`'s tests, so
a change to what it prints needs
`nix develop -c cargo test -p borzoi-cst --test all print_roundtrip::` as well
(and `bash tools/ci/corpus-sweeps.sh print-roundtrip` for the corpus). The
repository's root `AGENTS.md` has the pre-push gate.
