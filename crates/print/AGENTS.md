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
other, and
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
refusal in `tree` (each `DeclRefusal` variant, a name bound twice and an
or-pattern's sides at each site, each arm of a `let` group's and a
recursive group's rules, each form of `needs_parentheses`, each pattern F#
does not read as an expression, each
reason `AliasPat::new`, `ArrayRank::new` and `ListComp::new` refuse) and per
witness of an issue about one, each at every version: whether FCS parses it
and what its checker reports, whether the lowering builds it or why it
declines, and for a tree it builds what FCS's checker reports of the
printing, whether that reads back, and at F# 11.0 the check-level
comparison. A text and its printing must be both refused or both accepted.
Its `ours_match_the_manifest` reads only the lowering's column, without FCS,
for iterating on a constructor.

A declaration list (`ModuleDecls`) takes any declarations but a value whose
name starts `op_`, through which F# reads an operator, so that a program can
mean another without an error (`print_roundtrip::left_to_fcs` pins the
pair). Two declarations that claim one name are the compiler's to report
(FS0037). Four shapes of a recursive group its checker accepts all the same,
each pinned there: a module and an exception of one name in a recursive
module; `type XException` before `exception X`; `module XModule` beside a
`ModuleSuffix` `module X`; and, below F# 8.0, two modules of one name. The
compiler's assembly writer may refuse some of them later (a duplicate type,
FS2014); no test here writes an assembly. A type definition, a union case
and an exception (`TypeDefn`, `UnionCase`, `ExceptionDefn`) hold any type
parameters, fields, cases and types: FS0023, FS0035, FS0037, FS0039,
FS0438, FS0715, FS1219 and FS3176 are the compiler's to report. A `let`
group, a recursive group and a namespace section (`ModuleBindings`,
`LocalBindings`, `RecDecls`, `Namespace`) hold any bindings or
declarations: FS0037, FS0201, FS0646, FS0824, FS0829, FS0832, FS0873,
FS0874, FS3200, FS3201 and FS3521 are the compiler's to report. A local
group takes attributes too: a `let` with attributes inside an attribute's
argument reads back at each place an attribute list prints, at every
version (`print_roundtrip::statements`' attribute table), the printer
writing a module's attributes on a line of their own, where FCS's offside
rule misreads it after the `module` keyword. A
statement
(`StmtExpr`) takes any expression but two where the context refuses the
parentheses the printer writes around them, `a = b` in a builder and
`e : t`: F# takes both bare after a binding, and refuses them in
parentheses (#1023), so a program F# accepts would have no spelling. Every
other expression that needs parentheses as a statement is printed in them,
and F# refuses them there (FS0792 in a builder, but from F# 5.0 between a
`let!` and a last `return` of a builder with `BindReturn`; FS0793 in a list
before F# 4.7), which is the compiler's to report; so is an `if` that yields nothing
among a list's elements before F# 4.7 (FS0035): `ListComp` refuses only a
body that would read back as a literal's elements. A pattern after `as` (`AliasPat`)
takes any pattern but a single name a variable takes (`VarName::new`), which
reads back as a variable (`AsAlias::Var`); it does not look inside a
pattern, so an active pattern's spelling there is, from F# 8.0, FCS's to
refuse (FS1209). A constructor pattern
(`Pat::Ctor`) takes any pattern as any argument: whether F# reads one as a
pattern or as an expression is name resolution's business, and an argument
with no reading as an expression is FCS's to refuse (FS0723 for an active
pattern). A binding (`Binding`) takes any
attributes on any head: `CompiledName` on a pattern of several values is
FS0755 to a recent compiler's checker (the oracle of F# 8.0 and later), and
an older one accepts it and fails writing the assembly when two of the
values have one type (FS2014, #1554).

A site's patterns (`LinearPat`, `LetBang`) hold any patterns: a name bound
twice (FS0038) or an or-pattern whose sides bind different names (FS0018)
is the compiler's to report. A function's or a lambda's parameters
(`Params`) refuse one thing: a name F# gives a parameter it makes, `_arg`
and a number from 1 or `unitVar` and a number, neither with a leading zero,
or `unitVar` alone (a builder's `Delay`), through which F# can read the
program's own use as its parameter's (`print_roundtrip::left_to_fcs` pins a
pair of each). F# reads a use the same way whatever binds the name, and
where nothing does, which the tree does not refuse.

The crate's own tests (`tests/all/`) need no F# compiler. `stack_bound` holds
each holder that reads a pattern's names to the printer's stack (`Params`,
for a generated name, and `ModuleDecls`, for one starting `op_`): each must
take, on one stack, every position of a pattern nested in itself one level
deeper than the printer survives there. A holder that refuses hands its
parts back, so that a deep pattern is dropped where its caller chooses. The
reading keeps its own stack of what is left to do, so the stack a holder
needs does not grow with the pattern's depth. A walk's frames and the
printer's shrink differently under optimisation, so after a change to a walk
over a pattern run the group in both builds:
`nix develop -c cargo test -p borzoi-print --test all stack_bound::` and the
same with `--release`. A file's namespace sections (`Sections::new`) are any
list of them: whether two clash (FS0247 to FS0250, FS3889, FS0037) is the
compiler's to report, and `print_roundtrip::left_to_fcs` pins that it does.

## Working here

Iterate with `nix develop -c cargo test -p borzoi-print`, which runs only the
printer's own tests. Its FCS round-trip oracle lives in `borzoi-cst`'s tests, so
a change to what it prints needs
`nix develop -c cargo test -p borzoi-cst --test all print_roundtrip::` as well
(and `bash tools/ci/corpus-sweeps.sh print-roundtrip` for the corpus). The
repository's root `AGENTS.md` has the pre-push gate.
