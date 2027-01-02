# `borzoi-print`

Paths that start `docs/`, `tools/`, `crates/` or `nix/` are from the repository root; the others are from this crate's directory.

An owned F# syntax tree a program builds
(`tree`, with validated names in `names`), and a *reference* printer that
writes it as source: every expression, pattern and type parenthesised, each
expression that breaks lines on a line of its own, verbose forms throughout. It
is the output half of source generation; `borzoi-cst`'s lossless tree comes only from parsing.
The tree's types take the F# version they target (`version`: `Expr<V8_0>`
and so on), and a construct a version lacks carries that version's
uninhabited gate, so a tree cannot hold it. Each gate is named after FCS's
`LanguageFeature` and held to `borzoi-cst`'s feature table, its only
dependency. Its correctness oracle is in `borzoi-cst`'s tests
(`tests/all/print_roundtrip/`), beside the FCS harness it needs: for a tree
`t` at version `V`, FCS at `V` must parse `print(t)` with no diagnostic at
all and its parse must lower back to `t` exactly (and our parser must agree
with FCS); generated trees and the corpus are checked in a second layout too,
which breaks the line before every expression
(`print::print_impl_file_with_every_break`), as F# reads some breaks as syntax and
an ordinary tree breaks few of the lines it could; generated trees are checked at
`preview` too, and each gated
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
A ninth is the name of the record a copy-and-update copies, `{ t with … }`:
F# binds one in parentheses to a local first, which changes only what is
compiled, so the check-level comparison below holds it, on pairs of texts and
on the corpus. A tenth, held the same way, is a lambda a `let` binds, `let
x = fun … -> …`: in parentheses, F# makes up the name of a compiled parameter
that is a pattern.
A member's parameters are grouped as a function's are not (`tree::MemberParams`),
as F# compiles `M (a, b)`, `M ((a, b))` and `M (a) (b)` to three methods with
no diagnostic. An instance member (`tree::Member::Instance`) is a static one but
for its self identifier, any name or, from F# 4.7, `_`. The tree does not hold
that name apart from the parameters': F# reports an argument of the same name
(FS0038), and a pattern that binds it inside an argument shadows the instance, in
the printing as in the text.
`print_roundtrip::members` holds both kinds to FCS: a table
of parameter lists, each spelled several ways, to the signature F# compiles it
to, and it and a list of programs whose members read their type, their instance,
each other and themselves, overloads among them, to the check-level comparison below;
every small argument, with parentheses at any position, to that comparison or
to being declined; every short operator as a member's name or argument to being declined;
every head one or two spellings away from a plain one, over a table of what F#'s
grammar admits in each slot of it, to that comparison or to being declined for
the reason the table gives the spelling;
and the names its parameters may bind to the checker on every list over a pool.
A property can have accessors, `member this.P with get (i) = … and set (i) (v) = …`
(`tree::Accessors`). `get (i, j)` has two indices, `get ((i, j))` has one that is a pair, and a
setter's value is always one pattern. The tree doesn't compare the two accessors, since F# reports
an index that only one of them has, and properties can be overloaded by the type of their index.
It doesn't hold `inline`, an access modifier or an attribute on an accessor, which F# compiles onto
the accessor's method and not the property. The printer writes the getter first. F# infers types in
the order of the accessors, so the tests' lowering declines a text that has the setter first.
`print_roundtrip::accessors` holds them to FCS: every property one or two spellings away from a
plain one, as a member's head is held; every small argument of an index and of a value; the names
that they may bind; and a list of uses, to the check-level comparison and to the checker at every
version. It also compiles and runs a printed program, which says which accessor each use calls.
A type extension (`tree::TypeExtension`) is a path, the names it gives the type's
parameters, and at least one member. Whether F# makes the members the type's own
or compiles them to functions is by where the type is defined, which neither the
text nor the tree says, and the tree checks nothing of the type, as F# reports
what it does not extend; it refuses a parameter named twice, as F# does whatever
the type is. `print_roundtrip::extensions` holds it to FCS, with types
of the same module and of others: every extension one or two spellings away from a
plain one, as a member's head is held, and a list of programs that read what one
adds, to the check-level comparison and to the checker at every version. A member
of one is held with the others above.
An interface a record or a union implements (`tree::InterfaceImpl`) stands among its
members, in the order of the text. The interface is a name applied to types or not,
and its members are an instance's; the tree knows none of its slots, so F# reports a
member that fits none. The tree does not hold one of no members that has a `with`,
which F# checks where it skips one that has none. `print_roundtrip::interfaces` holds it to FCS: every
implementation one or two spellings away from a plain one, as a member's head is held;
every small argument, with parentheses at any position, of a member of each of a list
of slots, as F# reads its grouping against the slot's; a list of programs, to the
check-level comparison and to the checker at every version; and which two interfaces
one type may implement, which F# 5.0 widened, to the checker on each side of it.
An object expression (`tree::Expr::Object`) is one interface implemented so, with each
member on a line of its own, as F# separates two by layout alone and refuses an
attribute on one that follows the `with`. One of a class, of several interfaces, or
with a binding for a member is declined. `print_roundtrip::objects` holds it to FCS as
`interfaces` holds a type's, with what may stand before and after it.
An abstract slot is a method or a property (`tree::SlotSignature`). A method's
parameters are grouped too, by the parentheses in its type. Each may have a name, and
one with a name may have attributes and be optional (`?x`); F# refuses attributes with
no name, a name twice in one slot, and an optional parameter among curried ones, and so
does the tree. A property says which accessors it has, and may have an index, which is one
group of parameters, as F# refuses more (FS0701). `abstract P : int` and
`abstract P : int with get` are one tree, printed as the first. The tree checks neither the
slot's name nor its types, as F# reports what it refuses of either, such as a setter of a
`unit` with no index (FS0252).
`print_roundtrip::slots` holds a type of slots alone to FCS: a table of slot types to
the method or property F# compiles each to; every small type, with parentheses at any
position, and a list of programs that declare, call and implement such types, to the
check-level comparison; every slot, and every parameter of one, one or two spellings
away from a plain one, as a member's head is held (`print_roundtrip::head`, which both
share); and what the tree refuses of the parameters to the checker at every version.
A file can turn warnings off (`tree::NoWarn`), for the whole file only. The printer writes a
`#nowarn "44"` for each at the top, as F# obeys a directive from its line on, and before F# 9 it
rejects a number without quotes. `#warnon`, and a `#nowarn` further down, don't mean the same at
every version, so the tree has neither. Neither F#'s syntax tree nor ours says what a directive
turns off, so the tests read the text for it (`print_roundtrip::nowarn`). They check at every version
that a warning is turned off whatever the file starts with. A file of the corpus whose directives
the tree can't hold counts as one more thing dropped.
A declaration can have a doc comment (`doc::DocComment`), which is plain text or XML. F# decides
which one a comment is from how it starts, so each type refuses text that F# would read as the
other. F# shows the one on a `let` inside an expression too, and on a field of a union case or an
exception, but not the one on a `use` in a computation expression. A comment has to start a line
(FS3879), so the printer breaks the line before it, also after the `(` of an expression.
`print_roundtrip::doc_comments` adds numbered comments to generated files and checks that F# still
parses the same file. For files that type-check, it also checks that F# gives each comment to the
right declaration, and that no comment is left without one (FS3520). The corpus round trip keeps the
doc comments of each declaration that it keeps: F# must read the same lines on the same declaration
of the printing. The manifest line of a file with comments says how many were kept, and why any
others were lost. The tree has nowhere to put a comment on a type extension, a `let!`, a `use!` or
an `and!`, as F# ignores those. The round trip compares parses, so it doesn't check which symbols of
a corpus file F# documents. The check-level comparison below does, for the files that it covers.
A record field's attributes are held by a closed list of what may stand before a
field's name (`print_roundtrip::record_fields`), at the first and the last of a
record's fields: which field each is on, and the check-level comparison below.
An indexed get's index is one expression, in parentheses inside its brackets
(`tree::Expr::Index`), as F# reads `e.[i, j]` as two indices and `e.[x = i]` as a
named argument. A slice (`tree::Expr::Slice`) is a form of its own, whose bounds are
each in parentheses or left out: F# takes no range in parentheses, and passes a bound
as one value however it is written. `print_roundtrip::index` holds both to FCS: every
get and slice one or two spellings away from a plain get, over what is indexed, the
index or range, and what stands before and after, as a member's head is held; and a
list of uses of indexers that read their argument as a call does, and of slicers, to
the check-level comparison and to the checker at every version.
Which texts name an argument, in a get, a call, a `new` or an attribute, is held there too:
a table of the spellings of an equality (`x = e`, `(=) x e`, `?x = e`, `(x) = e`),
over members that differ by whether it is read as one. The tree holds no list that
names an argument twice (`tree::NamedArgs`), which F# refuses of a method, a
constructor or an attribute, and reads as comparisons of a function.
A call given no argument, `f ()` (`tree::Args::Empty`), and one given `()`, `f (())`,
are two trees: a method with no parameters refuses the second, and one with overloads
may take each by another. `print_roundtrip::unit_argument` holds both to FCS: every
call one or two spellings away from a plain one, over what is called and the ways to
write `()`, as a member's head is held; a list of uses of members that tell the two
apart, to the check-level comparison and to the checker at every version; and what F#
refuses of `f (())`.
An argument by name may be given as an option, `?x = e` (`tree::NamedArg`), which
passes an optional parameter what `x = e` would pass inside `Some`, or nothing.
`print_roundtrip::optional_argument` holds it to FCS in a method's call and a
constructor's: every call one or two spellings away from a plain one, as a member's
head is held; and a list of uses of parameters that tell an option from the value in
it, .NET's with a default among them, to the check-level comparison and to the
checker at every version. F# accepts one in no attribute and in no function's
argument, and reports it.
An object made with `new` (`tree::Expr::New`) is of a name, applied to types or not,
and its constructor is given what an attribute's is (`tree::ConstructorArgs`): one
value, or an argument list, whose named arguments may be properties to set.
`print_roundtrip::constructed` holds it to FCS as `index` holds a get, by a grid of
spellings and a list of uses, both read apart from the classes they make objects of,
as the tree has none.
A type application (`tree::Expr::TypeApp`), and a member of one, is bare before an
argument or a member, where in parentheses it is a value: `(C<int>).S` reads no
static member of `C<int>`, and `(c.M<int>) 1` calls another thing than `c.M<int>
1`. It is bare before an annotation too, as a name is, for `nameof (f<int> : t)`.
A type variable it is given is bare, as F# refuses `nameof<('T)>`.
`print_roundtrip::type_app` holds it to FCS as `index` holds a get, by a grid of
spellings and a list of uses, and both read a use's declarations apart from it, as
the tree need not hold them.
A name that is used, and not declared, is a `names::EntityRef` if it has to be a
type, an attribute, a module or a namespace, and a `names::ValueRef` in an
expression or a pattern. Each is `A.B` or `global.A.B`. The names of a record's
fields and of `_.A.B` are plain `LongIdent`s, as F# refuses `global` there. A
`ValueRef` has at least two names after its `global.`: F# ignores the `global` in
the expression `global.C ()`, and refuses the pattern `global.C`. An identifier
called `global` is something else, and is printed in backticks.
`print_roundtrip::global_names` grades all this against FCS. Each use follows an
`open` of a namespace that hides the real one. It has to check as its printing
does, and has to be another program, or none, without its `global.`. The
declarations that are in no namespace are in an assembly there, as F# doesn't find
one in the same file (FS0039).
One spelling lowers to a tree that prints as another program in every form that
holds a type, a type application among them: a measure product (`kg m`, which
prints as `m<(kg)>`). #1562 owns it, so one met in a new form is no defect of
that form.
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
argument at every version. The model reads no type off a constant, `null`,
a type test or an annotation, whose types the checker alone grades (#1688).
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
dropped (`print_roundtrip::corpus`, pinned per file). When the oracle finds
a value F# cannot express, the fix is to the tree's types, so that value
cannot be built; CI runs the printer's tests, these among them, in a
job of their own (`test-print`), under the `cst` change filter.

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
declares an instance member that compiles as a static method and has two or
more parameters in one group, one class of member FCS cannot convert a use
of, as a union with a null case and compiler-made equality does
(`print_roundtrip::check_refusal` holds which texts; #1702, #1703 and #1713
are what the refusal leaves, the last two texts the oracle gives no answer
for); a refused file fails the sweep, and no file the lowering keeps whole is
one. It pins the differences that stand, so a printer or
lowering change that moves a file's line shows there: a line that becomes
`same` is a fix, any other movement is to be explained.

These three differences are accepted for good, so they need no fix and no issue (#1571). The program
means the same each time, and the printing only loses a warning:

- **FS3520.** A `///` comment that F# attaches to nothing, such as one between a declaration's
  attributes and its keyword, isn't printed. The tree has no place for it.
- **FS0046.** A name that F# reserves for future use, as in `let component = 10`, is printed in
  double backticks.
- **FS3886.** A list of one tuple without parentheses, `[ a, b ]`, is printed with them.

Their lines stay in the manifest as `differ`, because the comparison leaves no warning out. A file that
loses one of these warnings for another reason is still a bug.

What the tree still lacks for a source generator is pinned by a second corpus:
the files WoofWare.Myriad's generators write, at a commit `flake.nix` pins
(`myriad-src`). `print_roundtrip::corpus` holds each to the round trip
(`print_roundtrip_myriad.txt`) and counts the declarations dropped for each
reason (`print_census_myriad.txt`), each under the first reason the lowering
meets, so a count is a lower bound. A tree form that lands moves its reason's
line, and a reason that surfaces behind it needs an issue, linked from #1742.

A prefix application, `-x` (`tree::Expr::Prefix`), takes a
`names::PrefixOperator`, not an `Operator`: F# renames six operators before an
operand (`-x` applies `~-`) and refuses the names they apply there (`~-x`,
FS1208). `print_roundtrip::prefix_operators` holds the tree's alphabet to FCS
on every short name of the open families, each operator's printing to FCS's
checker against a file defining both of its names, and the printing to FCS's
parse in each context that reads a prefix spelling otherwise (a literal
operand, an argument, nested in itself), at every version.

The crate's own tests (`tests/all/`) need no F# compiler. `stack_bound` holds
the binding check to the printer's stack: each holder that checks what a
pattern binds (`LinearPat`, `Params`, `MemberParams`, `GetterIndex`, `SetterParams`, `LetBang`,
and `Binding`, which counts a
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

## The wire form

A source generator hands its tree over as bytes, which `borzoi-print-wire`
writes and reads (`docs/print-wire.md`, `crates/print-wire/AGENTS.md`). It is a
crate of its own so that its reader can build a tree only through the
constructors here. So a change to the tree is a change to the wire: a variant or
a public field with no place on it does not compile, and
`print_roundtrip::wire` fails until the document's grammar has the form, and
each reason a constructor refuses for has a wire refused for it.

Generators that people have already built go on using the wire, and must not stop
working when Doggerel is upgraded. So once a version of their protocol is
released, a change to the wire needs a new version ("Changing a format" in
`crates/generator/AGENTS.md`), and **no constructor here may start to refuse a tree
that it took before**, except one that never printed as working F#. "What stays the
same" in `docs/generator-protocol.md` is the promise.

## Working here

Iterate with `nix develop -c cargo test -p borzoi-print`, which runs only the
printer's own tests. Its FCS round-trip oracle lives in `borzoi-cst`'s tests, so
a change to what it prints needs
`nix develop -c cargo test -p borzoi-cst --test all print_roundtrip::` as well
(and `bash tools/ci/corpus-sweeps.sh print-roundtrip` for the corpus). It also
changes two files that `--test all generator::version_1::` compares with what is
printed; `crates/cst/tests/all/generator/version_1/README.md` says how to update
them. The repository's root `AGENTS.md` has the pre-push gate.
