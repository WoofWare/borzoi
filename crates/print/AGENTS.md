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
spinning. Seven of the spellings the printer writes bare are ones whose
parentheses only the checker reads, so only that generator's files hold
them to FCS (`print_roundtrip::reach`): a closed list of shapes of each, in
which the spelling's own text makes the checker tell the two apart, is held
to the checker's two readings on a file of its own at every version, and a
test per spelling holds the default run to drawing a file holding one at
every version where the checker tells the two apart. The list is a lower
bound on what the checker tells apart (#1626). What it makes of a type
test's alias is by the type of the test's subject, which a tree does not
say, so each file of the default run holding one is held to the checker
with the test in parentheses as well. An eighth such spelling is a unit
parameter, `let f () = …` and `fun () -> …`: in parentheses it is a
parameter F# generates and matches against `()`, which checks as well and
compiles otherwise, so no error can show it. A closed table holds it to
FCS's typed tree, at every version by how FCS reads the printing and at
F# 11.0 by the values its typed tree binds (`print_roundtrip::unit_parameter`).
The generator's patterns apply the
prelude's three active patterns to arguments F# reads as expressions, each
drawn for its parameter's type out of the scope around the whole pattern,
where a name is a use: a model of that typing, written apart from the
generator's productions and from its table of the three patterns, grades
every drawn pattern, and the generator's walks for the names a pattern
binds and the names its arguments read against it; its own transcription
of the patterns' signatures is held to the checker at every version; a
table holds the scope to the checker at every site of one pattern, in an
expression, a builder and a list, at every version; and
`print_roundtrip::reach` holds the default run to a file of each class of
argument at every version. The model reads a constant's, `null`'s, a type
test's and an annotation's type as F# does, and a table holds that to the
checker for each such leaf the generator draws, and an annotation at each of
fifteen types, against a value of each of those types, at every version.
Among a function's or a lambda's parameters it
draws no argument naming what the parameters bind (#1680), and nowhere a
last argument that F# reads as an expression and the tree as a binder
(#1449). A computation expression's body takes the context it sits in (a
builder's braces or a list's brackets, `tree::Context`), as a tree takes its
version, because the checker reads the two differently. The trees come from a generator over the
whole tree at every version, from exhaustive tables of keywords, short
operator spellings, computation-expression statements nested in each
other, and pairs of declarations in one list (`print_roundtrip::duplicates`,
which holds the tree to the checker's FS0037 refusals, with lists drawn over
names that are each other's derived spellings), namespace sections of one
file that clash with each other (`print_roundtrip::sections`, which holds a
transcription of how FCS folds a file's sections together to the checker's
FS0247 to FS0250, FS3889 and FS0037 over a table of two and three sections,
at every version, and the tree's refusals to FCS's beside it: the tree
builds no file of the table FCS refuses, and the ones it refuses that FCS
accepts, each for an attribute it cannot resolve, are pinned), patterns that
bind one name
twice or hold an or-pattern whose sides bind different names
(`print_roundtrip::binds_once`, which holds the tree's refusals to a
transcription of FCS's rules on every pattern up to a size, and the
transcription to the checker's FS0038 and FS0018 at every site of one
pattern and a `let!`'s, on a domain of patterns whose names it reads as FCS
does, at every version; and likewise, soundly, a function's or a lambda's
parameters), constructor patterns with an argument before the last that F#
does not read as an expression (`print_roundtrip::expr_args`, which holds
the tree's refusals to a transcription of FCS's conversion of a pattern to
an expression on every shape up to a size, and the transcription to the
checker's FS0723 on a domain of well-typed arguments of an active pattern,
at every version), `CompiledName`
on a binding of several values (`print_roundtrip::compiled_name`, which
holds the tree's refusals to the checker's FS0755 over that domain's
patterns and a table of attributes, each way the tree reads one beside how
FCS does, at every place a `let` sits and every version, pinning the cells
it refuses soundly but not exactly, among them every one below F# 8.0,
whose oracle predates the rule), a recursive `_` binding marked
`CompiledName` beside another declaration
(`print_roundtrip::compiled_name_wildcard`, which holds the checker to one rule
on every cell of a product of marks, declarations, arrangements and scopes,
at every version: FS0037 exactly where the binding is recursive, so that F#
gives it a value, the mark renames it to the name of a value in its own
list; and holds the tree to refusing every cell the checker does, for the
reason `ModuleDecls` gives, pinning per scope the cells it refuses that the
checker accepts, where the binding is not recursive or the mark not
`CompiledName`, #1658), and
from every corpus file lowered with the unmodelled declarations
dropped (`print_roundtrip::corpus`, pinned per file; a `.fs` or `.fsx` file
with a conditional-compilation directive is lowered twice, at preview with
no symbol defined and at F# 11.0 under the symbols FCS's check defines, each
with its own line: 359 files, of which 16 lower to another tree the second
time; of the symbols the corpus reads, only `INTERACTIVE` is defined there, so
a file can differ by the version alone). When the oracle finds
a value F# cannot express, the fix is to the tree's types, so that value
cannot be built; CI runs the printer's tests under the `cst` change filter.

A printing that parses back to its tree can still mean something else (the
lowering strips parentheses, and FCS's checker reads some of them), so the
corpus has a second manifest, `print_check_level_corpus.txt`: for each file
the lowering keeps whole and FCS checks with no error at F# 11.0, how FCS's
check of the printing compares with its check of the file
(`print_roundtrip::check_level`, whose table of text pairs holds the
comparison to FCS). A file with a conditional-compilation directive is
lowered under the symbols FCS checks it under, each asked of FCS
(`print_roundtrip::symbols`), so its line is of the branch FCS checks. The comparison is one-sided: a difference is one FCS's checker sees, and
`same` says only that no record the comparison holds differs (#1609 and
#1594 list what the records leave out). The oracle refuses a text that
declares a member of either of two classes FCS cannot convert a use of: an
instance member that compiles as a static method and has two or more
parameters in one group, as a union with a null case and compiler-made
equality declares, and a static member or a constructor (no extension or
dispatch slot's) stated `CompilationRepresentation(Instance)`, each with a
refusal of its own wording (`print_roundtrip::check_refusal` holds which
texts; #1702 and #1703 are what the refusal leaves, #1703's texts getting
no answer from the oracle, and neither does a text in which FCS translates a
use of a static member of the second class to a quotation, in a quotation or
a `[<ReflectedDefinition>]` body). `print_roundtrip::check_level::check`
answers the first class's refusal, and no other oracle failure, as
`Check::Unanswered`, and the sweep gives a file it refuses a line of its own
(`unanswered: …`) where a verdict would be. It pins the differences that stand, so a printer or
lowering change that moves a file's line shows there: a line that becomes
`same` is a fix, any other movement is to be explained. Two differences
stand for good, since the printer writes correct code, not pretty code, and
neither changes what a program computes: a misplaced `///` the lowering
drops, which takes FCS's FS3520 with it (`differ warnings(-FS3520)`), and a
reserved identifier the printer quotes, which takes FS0046 with it
(`differ warnings(-FS0046)`). `check_level`'s table holds a pair of each. A
type declared with a postfix parameter (`type 'a node`) and printed in angle
brackets compares `same` wherever the lowering keeps the text: the
oracle's records of the types it keeps do not hold how a declaration wrote
its parameters. An anonymous record type that holds such a type and a type
parameter, which the lowering declines, is still written in the
declaration's style (`differ uses definitions binders exprs`, a pair of
`check_level`'s table).

A prefix application, `-x` (`tree::Expr::Prefix`), takes a
`names::PrefixOperator`, not an `Operator`: F# renames six operators before an
operand (`-x` applies `~-`) and refuses the names they apply there (`~-x`,
FS1208). `print_roundtrip::prefix_operators` holds the tree's alphabet to FCS
on every short name of the open families, each operator's printing to FCS's
checker against a file defining both of its names, and the printing to FCS's
parse in each context that reads a prefix spelling otherwise (a literal
operand, an argument, nested in itself), at every version.

What F# says of each program the tree refuses is pinned beside what the
tree says (`print_roundtrip::left_to_fcs`, manifest
`print_left_to_fcs.txt`): a closed table of F# texts, one per cause of a
refusal in `tree` (each `DeclRefusal` variant, each `PatRefusal` at each
site, each arm of a `let` group's and a recursive group's rules, each form
of `needs_parentheses`, each pattern `reads_as_expression` refuses, each
reason `AliasPat::new`, `ArrayRank::new` and `ListComp::new` refuse) and per
witness of an issue about one, each at every version: whether FCS parses it
and what its checker reports, whether the lowering builds it or why it
declines, and for a tree it builds what FCS's checker reports of the
printing, whether that reads back, and at F# 11.0 the check-level
comparison. A text and its printing must be both refused or both accepted.
Its `ours_match_the_manifest` reads only the lowering's column, without FCS,
for iterating on a constructor.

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
same with `--release`. `section_depth` holds the check across a file's
namespace sections (`Sections::new`) to a stack that a byte a segment of a
namespace's path would overflow: a path is a list, which the printer writes
in a loop, so the check keeps the namespaces it has seen in a list too.

## Working here

Iterate with `nix develop -c cargo test -p borzoi-print`, which runs only the
printer's own tests. Its FCS round-trip oracle lives in `borzoi-cst`'s tests, so
a change to what it prints needs
`nix develop -c cargo test -p borzoi-cst --test all print_roundtrip::` as well
(and `bash tools/ci/corpus-sweeps.sh print-roundtrip` for the corpus). The
repository's root `AGENTS.md` has the pre-push gate.
