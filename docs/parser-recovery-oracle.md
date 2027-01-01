# Grading recovered trees

An LSP spends most of its time on broken code: a buffer is mid-edit far more
often than it is clean. The clean-file parser differential cannot see that
time at all. It compares trees only where both parsers accept the file, and the
pinned corpus is the F# compiler's own sources, well-formed by construction.
This document describes how recovered trees are graded instead, and what that
grading has not yet closed.

## What is compared

`crates/cst/tests/all/common/recovery.rs` holds the relation. A file is cut into
**units**, the pieces that can be damaged independently:

- each top-level module or namespace *header* (its body elided);
- each module-level declaration, recursively through nested modules. A nested
  module is a unit for its header, and each declaration in its body is a unit
  of its own.

A unit is keyed by where it sits: the chain of enclosing modules, its start
offset, and its FCS case name. Both sides use the FCS-faithful ranges that the
range audit already proves on clean files.

**Damage** is the union of both parsers' error spans. Each span is widened back
to the end of the last significant token before it, and spans are closed
intervals. Both parsers habitually report an error at the token *after* the
damage (FCS's "unexpected keyword `let`" sits on the next declaration's
`let`), so a unit that ends where an error begins counts as damaged.

A unit is **damaged** if its range touches the damage on *either* side. The
two parsers often disagree about where a broken declaration ends (FCS stops a
broken type's range short of the error that broke it), and the relation must
not read that as one side keeping the unit clean.

The verdict, strongest first:

- **`exact`**: the whole normalised trees are equal, recovery placeholders
  included.
- **`outside-damage`**: every undamaged unit is on both sides, under the same
  key and with the same normalised shape, *and* every unit whose start offset
  is undamaged starts on both sides. The second clause is the boundary check.
  The remains of a construct that our recovery abandoned, parsed as
  declarations of their own, each sit next to one of our errors, so the unit is
  damaged; but where the unit begins is not damaged, and FCS begins nothing
  there.
- **`divergent`**: anything else. A unit is missing, misplaced or different.

The relation is symmetric, apart from one exemption. FCS's implementation-file
`recover` arm drops the rest of a module after an error it cannot resynchronise
from. Past that point FCS's tree has nothing to compare against. One of our
units that starts beyond FCS's reach is therefore not graded, but only if it
sits on its module's offside column. The manifest counts these units as
`beyond-fcs:<n>`. A misaligned unit is debris, and stays a divergence whether
or not FCS kept anything there. The offside column is the one our lex filter
gives the block that separates the module's declarations
(`borzoi_cst::parser::context_pushes`): the `SeqBlock` it opens for the
module's body, or, for a nested module wrapped in `begin … end`, the block
inside the `begin`. The lex filter is differentially tested against FCS's, so
the column does not depend on what either parser made of the body. Anchoring on
our own first declaration instead would let that declaration, when it is
itself debris, align with itself. A unit's own column is its first significant
token's, not its XML doc comment's: a comment is trivia to the offside rule.
Columns are on the lex filter's scale, where a file-start BOM is not
indentation.

FCS reports a diagnostic with the file's `#line` directives applied, but its
tree without. Before a diagnostic becomes damage, its lines are mapped back to
physical ones by inverting FCS's `range.ApplyLineDirectives`; a mapped line
that more than one directive's segment produces in the file damages each.

`layout_grid` (in `common/recovery.rs`) generates module bodies on a known
column, under each host (anonymous, top level, `=`, `= begin … end`), after a
BOM, a line directive or neither, with and without a doc comment, on and off
the column, and an attribute. It checks the column and
each unit's alignment against the generator (FCS-free), and, against FCS, that
the trees diverge exactly when a stray `member` spills an expression.

A unit that one normaliser does not model is not compared, but it is counted.
Every verdict carries `<compared>/<undamaged>/<total>`, and the manifests pin
all three numbers. So a change that hides a declaration still moves a pinned
line, even when the relation still holds. That includes hiding it by growing
the damage, or by making it unmodelled.

A corpus manifest pins a whole file on one line, so a `divergent` verdict there
also lists each offending unit's key (`divergent 6/6/7
at:module[0]/Let@812,module[0]/Types@1460`): the first eight, then the
rest's count and a hash of their keys.
A second divergence in a file that already diverges then moves its line too,
instead of hiding behind the first.

## FCS's recovery nodes

The normalised AST (`crates/cst/tests/all/common/normalised_ast/model.rs`)
models all four of FCS's recovery nodes. The table gives each one's
counterpart in our CST:

| FCS | our CST | projected |
|---|---|---|
| `SynExpr.ArbitraryAfterError` | a missing `Expr` child (a zero-width `ERROR`) | `Error` |
| `SynExpr.DiscardAfterMissingQualificationAfterDot` (`foo.`) | a `LONG_IDENT_EXPR` whose `LONG_IDENT` ends in the dot (`foo.`, `A.B.`), or a `DOT_MISSING_EXPR` wrapping any other receiver (`(f x).`, `foo.Bar(1).`) | `DiscardAfterMissingQualificationAfterDot(receiver)` |
| `SynType.FromParseError` | a required type child left out (`x :`, a field `of int *`) | `FromParseError`, at the slots where FCS's grammar fills the hole |
| `SynExpr.FromParseError` | an unclosed `(` or `begin` (no closer token) | `Paren(FromParseError e)`, or a bare `FromParseError e` for `begin`, whose range is `e`'s alone, so a declaration that starts with it starts at `e` |
| `SynExpr.FromParseError`, the other productions (a binding right-hand side followed by junk, a `_.` dot-lambda) | none | never built from our side |
| `SynPat.FromParseError` | none | never built from our side |

The two "none" rows are honest gaps. A tree that holds one of them is never
`exact` against ours. The unit that contains it is damaged on both sides,
because FCS reports the error that made the node, so `outside-damage` is
unaffected.

`DOT_MISSING_EXPR` is a CST change. It replaces a `DOT_TOK` that previously
dangled loose in the enclosing node. An identifier-path receiver keeps its old
shape, because that shape is what the member-completion handler anchors on.

## What recovery must match

FCS's recovery is a yardstick, not a specification. It falls out of FsYacc's
error states (default reductions, three-shift error suppression, flat
panic-mode discard), and it often puts a declaration somewhere its
indentation says it does not belong. What an agent needs from a broken buffer
is that the declarations the damage did not touch survive, so names around
the edit still resolve. Two grades of fidelity follow, and they are gated
differently:

- **Clean input is exact.** Where FCS accepts a file, any disagreement (a
  verdict, a tree, a stream) is a hard gate, and regenerating a manifest
  cannot bless it. A recovery heuristic that reaches valid input fails there,
  whatever the recovery manifests say.
- **On broken input, losing a declaration FCS keeps is a cost, recorded and
  weighed.** FCS is the reference, and `main` is not: nobody depends on the
  trees `main`'s parser gives. So a change may lose a declaration that `main`
  keeps, or keep it as another kind, if it brings us closer to FCS on the
  whole. That is shown by a random search, which edits real sources and the
  grids' and compares FCS, `main` and the change: more of its cases must come
  closer to FCS than move away. The pull request gives the counts, the
  smallest source of each class that moves away, and the issue it is filed
  under. In an FCS-graded recovery grid, each cell worse than its base file is
  named in the grid's accepted list, with the reason and the issue
  (`corpus_manifest::check_no_worse_than_base`), so that a loss nobody has
  looked at still fails. A review finding of that shape is answered by
  recording the class, not by blocking. One that shows a source FCS accepts
  read worse is under the first rule, and blocks.
- **On broken input, placement is pinned, not gated.** A declaration both
  parsers keep, but in different modules (FCS's error state closes a nested
  module body early, or doesn't), is a line in the grid's manifest and nothing
  more. A change that moves one shows up in the manifest diff, and the pull
  request says why. A review finding of that shape is answered by putting the
  case in a grid, not by blocking.

Every divergence stays pinned, accepted ones included, so a later change
still moves a line. The risk that an accepted divergence hides a new one grows
with how coarse a pinned item is: a grid pins one line per declaration, a
corpus manifest one line per file.

## The gates

- **`parser_corpus_diff`** (`crates/cst/tests/manifests/parser_corpus_diff.txt`)
  pins a verdict for every file that either parser rejects, after the file's
  bucket. For example: `… both-reject outside-damage 3/4/5`. A grading
  failure is a hard assertion.
- **`recovery_sweep::deletion_keeps_undamaged_declarations`** (no FCS).
  Delete one token from each clean corpus file and reparse. Every declaration
  wholly before the damage must be in the damaged tree with the same range and
  the same green subtree. For the **member** family, deletion of the member name
  after a `.` where it ends an access (`xs.Length` → `xs.`), every declaration
  wholly *after* the damage must survive too, shifted. Two token deletions and
  two member deletions are drawn per file; `BORZOI_RECOVERY_SOAK=all` runs
  every token of every file instead (a long soak, not a gate).
- **`recovery_sweep::recovered_trees_match_fcs_under_deletion`** samples one
  file in twelve whose clean trees already agree with FCS. It grades one token
  deletion and one member deletion per file against FCS, and pins each case in
  `crates/cst/tests/manifests/recovery_sweep.txt`.
- **`recovery_sweep::composed` and `recovery_sweep::random_edits`** hold sources
  that nobody chose one by one to FCS, and to what the parser at the base file's
  revision reads: a table of every kind of declaration after every other, random
  programs made of declarations, members and expressions, and random damage to
  valid files. Each difference from FCS is pinned in `composed_pairs.txt`,
  `composed_programs.txt` and `random_edits_recovery.txt`, and those that make a
  source worse must be in the base file beside it. We may panic on none of them.
  - In code that FCS accepts, they grade the verdict and the tree. A source that
    the base parser reads right must stay right, and one that it rejects may not
    come to be accepted with the wrong tree.
  - Outside the table, in any code, they grade which module-level declarations and
    file headers FCS keeps that we lose or keep as another kind. One that we keep in
    another module is recorded only. They do not look inside a declaration, and do
    not report one that only we have.
  - In code that FCS rejects, they grade a new accept.
  - They do not see every change to code that FCS accepts and the base parser
    misreads. One wrong tree that we accept can become another with no line moved,
    and a program of the table that we reject can lose everything.

## Unfinished constructs

FCS's grammar recovers several unfinished constructs in place, with a rule
that reduces them rather than an error state, so nothing after them is
discarded: an abstract slot that stops after its keywords, modifiers, name or
`:` (an `AbstractSlot` named `""` or typed `FromParseError`); a `when` with no
guard (no guard, and an `ArbitraryAfterError` result when no `->` follows); an
infix operator with no right operand (`mkSynInfix op lhs ArbitraryAfterError`);
an `if` with no `then`; and a pattern path that stops after a dot (`e.`, `_.`
and `this.` are `Named`, `E.` a one-segment `LongIdent`).
`parser_diff_unfinished` grades each as a generated grid against FCS: where
the construct simply stops, the whole recovered trees must be `exact`. This
parser does not follow FCS in four places, each listed in its grid with the
reason:

- **A stray token after an unfinished slot** (`abstract 1`). FCS's error
  recovery discards tokens as FsYacc's error states dictate, which can take
  the type body's closing block end with it: on the body's last line that
  loses the file's module, or makes the next declaration one of the type's
  members. Ours discards the rest of the member (up to a member keyword on
  the same line, unless the rest opened a bracket or a `with`) and closes
  the type.
- **A guardless `when` before `->`, then more clauses.** FCS's arm for it ends
  the clause list, so it discards the clauses after it. Ours keeps them.
- **An operator that is also a prefix operator** (`+`, `-`, `%`, `&&`) before
  a `)` or `,`. FCS takes its parenthesis's error arm instead, which discards
  the parenthesis's contents. Ours keeps `a op ?`.
- **An operator before a token that ends nothing and starts no operand** (a
  `?` with no name, a stray keyword). Ours leaves the operator for enclosing
  recovery, as it does before an offside block (the `=` of a binding head).

A construct recovered in place leaves its binding as clean as FCS's
parser sees it, so what follows the binding is recovered as after a clean
one. In particular a raw `let` on a line indented past a module-level
binding is FCS's next declaration: the binding's missing terminator is an
error, but FCS's error recovery shifts the `let` rather than discarding it
(`recover_raw_let_after_a_binding_grid`), and so is any other declaration
keyword there.

`recover_followers_of_unfinished_constructs_grid` puts each construct
before each member or declaration a buffer may hold next, and pins every
cell where a unit FCS keeps is lost (or a type keeps fewer members than
FCS's) in `tests/manifests/unfinished_followers.txt`. Each must be a cell
where `main`'s parser fails too (`unfinished_followers.base.txt`); most
predate the ports. The grid itself accepts a cell worse than `main`, with no
entry in an accepted list, only when the
construct's finished twin (`abstract P: int` for a slot, `a * b` for `a *`,
`when c ->` for a guardless `when`), before the same follower, loses a unit
too: `main` then kept the declaration only because its recovery failed
earlier, and the faithful recovery parses on into a gap the finished shape
has on `main` as well (a `type` after a member at the member column, the
"`module` or `open` inside a type body" class below; a declaration after a
stray `then`).

Two placement families in the recovery grids stay pinned, since FCS's
placement follows from its error states rather than from the layout:

- **A stray `->` in a nested module** (`debris_grid`'s `in A: -> foo … ⏎module
  N` cells, `foo =` among them). FCS reads `->` at module level as a
  `YieldOrReturn` whose sequential body runs on over the following lines, and
  a declaration that cannot start an expression (`module`, `type`, `open`,
  `exception`, an attribute) then closes the nested module, so `N` lands in
  the outer module. Ours keeps `N` where its indentation puts it.
- **A raw `let` indented past a type definition** (`nested_module_scope`'s
  `+indented` cells, whatever the broken representation). The lex filter ends
  the representation's block at the `let` but leaves it raw, and FCS then
  keeps every later declaration, a column-0 one included, in the innermost
  module.

## FCS's own engine as a grader

`borzoi_cst::parser::fsyacc` holds FCS's parser tables (the test-only
`fsyacc-reference` feature), runs FsYacc's engine over the terminals FCS's own
lex filter returns for a file, running no grammar action (`engine`, graded
on where it reports syntax errors and how it ends), and reads FCS's
module-level declarations off its reductions by a table of the module
family's productions (`units`, the `fsyacc-units` feature: each declaration's kind, enclosing module and
start; not abbreviations, nor where a declaration ends). Each step is graded
against FCS: `tests/all/fsyacc_tables.rs`, `fsyacc_oracle_terminals.rs`,
`fsyacc_engine.rs` and `fsyacc_units.rs`, with the corpus halves in
`parser_corpus_diff.rs`. A source whose units differ is pinned with why
(`fsyacc_units.txt`, `fsyacc_units_corpus.txt`,
`fsyacc_units_hostile.txt`).

## What remains

These were measured on 2026-10-30, after the fixes in this change. Of the 731
files that one parser or both reject, 279 are `exact`, 394 are
`outside-damage`, and 58 are `divergent`. Of the 584 deletion cases against
FCS, 46 are `divergent`, all in the token family. Every member-name deletion
is `exact`.

The divergent files, by cause (each file counted once, by its first divergence):

| count | class |
|---|---|
| 13 | **A `module` or `open` inside a type body.** These are the `Module After …`, `Module Between …` and `Module Inside …` fixtures under `tests/service/data/SyntaxTree/Type/`, plus `E_openInTypeDecl.fs`. FCS closes the type and recovers the nested module, with its body. Our parser ends the enclosing module there instead. |
| 10 | **`we-reject-fcs-accepts` files.** Our parser rejects valid code (an acceptance gap, not a recovery defect), and the recovery from that rejection then drops or misplaces a later declaration. Most are the large `tests/fsharp/core/*/test.fsx` scripts. |
| 7 | **A second module head with no `=`.** Examples are `module A` after the file's own `module` header, and a `module` head after `#indent "off"`. FCS recovers a `NestedModule`. Our parser drops the keyword as an error and makes an expression declaration of the name. |
| 6 | **The file's module header normalises differently** (the first divergence the grader reports; later units may differ too). Not yet investigated. |
| 4 | **FSharp.Core sources** (`Query.fs`, `prim-types.fs`, `array2.fs`, `nativeptr.fs`). Not yet investigated. |
| 18 | A tail of single cases. |

The recovery fixes in this change:

- **Remains of an abandoned construct no longer become module-level
  declarations.** When a declaration parser gives up part-way through a type,
  the rest of the type's body sits in offside blocks that no declaration owns.
  The module loop now treats an expression start inside such a block
  (block depth > 0) as debris. Before the fix, this was the largest class of
  divergence: member bodies spilled out as `Expr` declarations. Such a block's
  `OBLOCKEND` still closes a nested module's body: whether FCS closes the
  module after an error is decided by its parser's error recovery (an error
  inside a type body recovers there, one in a `let`'s right-hand side closes
  the module), and following it construct by construct is not worth its
  cost.
- **A stray token's debris is one region.** `member this.P = 1` outside a
  type no longer makes `this.P = 1` an expression declaration. The region runs
  to the end of the stray's line (past the end of a comment or string that
  crosses it), on over each following line indented past the stray's line (a
  continuation of what it began: `_ x =⏎    let inner = 1`; columns in FCS's
  UTF-16 units), and on through
  any bracket it leaves open, so a `let` inside it
  (`member f (let x = 1 in x)`) is never handed back to the module loop as a
  module-level binding. Outside a bracket the region stops early at a `;` or
  `;;` (FCS starts afresh after either), at a closer, and at an `OBLOCKEND`
  closing a block the region did not open. After a stray that begins nothing
  FCS can parse on from (an access modifier, `->`; not `_`, a member keyword,
  or an infix operator, which continues the expression before it), a `;` or
  `;;` stops it inside a bracket too: FCS is then discarding tokens, brackets
  uncounted, to the next separator. A declaration keyword stops it only
  straight after a stray access modifier (FCS keeps the `let` in
  `private let x = 1`, but not in `private foo let y = 1` or
  `member foo let y = 1`), or on a line that began with a `type` or `module`
  declaration (`type A = A type B = A module C = …`, valid F# this parser does
  not yet read). A closer closes only a bracket of its own kind. `end` closes a
  `begin`, or a `class`, `sig`, or `struct`/`interface` block opened straight
  after a type definition's `=`, as FCS's LexFilter opens them. The region
  also takes the closers LexFilter swallows at its end (`)`), so the
  declaration loop resumes at the next declaration's own keyword.

  `recover_debris_grid_matches_fcs` grades every stray (`_`, `private`,
  `member`, `override`, `->`) followed by two of 25 debris items (atoms, open,
  closed and balanced brackets, keyword blocks, a `struct` tuple, comments and
  strings on one line or across lines, separators, a declaration), then
  nothing, an indented `let`, or an indented expression, then two
  declarations or (after one item) a nested module, against FCS. The stray
  also sits in a nested module and in a doubly nested one, after one item,
  with each later declaration's module graded. It pins in
  `tests/manifests/debris_grid.txt` each divergent cell, and each unit FCS
  keeps after the stray's lines that our tree lacks (which an error span of
  ours covering it would otherwise hide).

  `recover_nested_module_scope_after_a_broken_declaration_matches_fcs` grades
  the module each declaration lands in after a broken first declaration of a
  nested module (`type T =` or `let w =` followed by each of 73 token classes,
  attributes before and after the `=`, single or double nesting, a
  `begin … end` body, a line indented past the broken declaration, a type
  before `let x`): 9,344 cells, pinned in
  `tests/manifests/nested_module_scope.txt`.

  Neither grid may diverge where the parser on `main` agrees with FCS: each
  divergent key must be in the grid's `.base.txt`, which
  `tools/cst-grid-base.sh` regenerates by running the grid over `main`'s
  parser. That is a hard assertion: an update run puts no key in it.
  A key that no longer diverges fails too, as it would excuse a later change for
  diverging there again. Regenerating the manifest takes it out of the base, so
  a parser change shrinks the bases of the grids it improves. The
  exceptions are listed, each with its reason, in `DEBRIS_GRID_ACCEPTED`:
  six after an unclosed `begin` (`_ foo begin )`, `;`, `=`, each with and
  without an indented `let` after it), where the `begin` stays open, LexFilter
  leaves the next line's `let` raw, and the module loop cannot begin a
  declaration with it; four with `private` or `->` before
  `foo type T = struct end` followed by `;` or a stray `end` and an indented
  expression; and five doubly nested cells with an indented continuation,
  where FCS's error recovery keeps the outer module's `let y` in it and ours
  closes the outer module with the inner one.
  Against `main`, the debris grid's divergent lines go from 7,819 to
  1,164 and the scope grid's from 7,254 to 7,210.

A dotted indexer's body is FCS's `typedSequentialExpr`, so
`Array.[⏎ yield 1⏎ yield 2⏎ ]` (with any spacing around the `.`) is one
`DotIndexedGet` whose index is a `Sequential`.
`parser_diff_dot_index_spacing` grades that construct under every spacing of
its `.`, in four contexts, against FCS: verdicts and accepted trees must agree
outright, and the recovered trees that diverge are pinned cell by cell in
`crates/cst/tests/manifests/dot_index_spacing.txt`. The member family of
`recovery_sweep` still leaves out a deletion that leaves `recv. [` or
`recv. (`: adding either moves the per-file sample onto suffix instabilities
the family already has and does not reach today (`System.DayOfWeek.` at a line
end, before a dedent), and `recv. (` loses declarations after it besides. The
recovered trees that diverge fall into three classes, none of them fixed:

- **`recv.()` in an argument.** `.()` lexes as one operator-name token in both
  lexers. FCS reports it and keeps the enclosing parenthesis
  (`f(arg = xs.())` is `Paren(FromParseError …)`); our parser loses the
  parenthesis and swallows the next module.
- **The rest of a `try` body after a broken statement.** When a statement in a
  `try` body fails to parse (`let y = xs⏎ .[i]` there, or `recv.()`), the
  body's remaining statements become module-level declarations. FCS drops
  them with the `try`.
- **Contents of a bracket the parser abandoned.** In `let y = xs.⏎ [⏎ yield
  1⏎ yield 2⏎ ]`, with the bracket's body offside, the stray `[` opens no
  offside block, and `yield 2` becomes an expression declaration (the
  largest class above).

One other live defect is outside recovery proper:
`ENUM_CASE must contain a value expression`, `TYPAR_DECL must contain an
IDENT_TOK child`, and about twenty other normaliser assertions panic on
recovered trees. They cost nothing in the relation, because the units are
damaged, but they keep those files from being `exact`.

`g f(x)`, an argument that ends in an adjacent application (and anything
built on one: `g f(x).Foo`, `g f(x).[i]`, `g -f(x)`), is FS0597 in FCS's
grammar: `argExpr` reports it on an `atomicExpr` whose high-precedence flag
is set, and keeps the tree. Our parser reports it too, at FCS's span, and
`parser_diff_successive_args` grades the rule as a generated matrix.

## The whole-project gate

`corpus-diff` skips a project outright when FCS reports any error in it
(`fcs_error_skip_reason`). Grading resolution through broken files is a
different problem from grading parse trees. FCS type-checks a file with a
parse error unreliably: one malformed line silences FCS's diagnostics for
every other line of the file, so FCS's *diagnostics* there are no
type-checking oracle. Its *symbol uses* may still be usable. Changing the skip
would take three things:

1. An oracle request that reports parse and check diagnostics separately per
   file.
2. A per-file split, so that a project whose only errors are parse errors in
   some files grades the other files as usual.
3. A use-level analogue of this document's relation for the damaged files
   themselves, comparing only uses outside the damage, with the same widening.

None of that is attempted here.
