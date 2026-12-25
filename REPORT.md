# #2118: the filter fix is right, and the parser isn't ready for it

Branch `claude/only-light-lets-pop-offside-2118`, one commit, `8ab160f`, on
`a349e07`. It changes only `offside_pops.rs`. **18 tests fail on it.** I have
stopped, because you asked to hear the count before I touched the parser:

**9,501 lines in six recovery and sequence grids are worse than `main`.**

| grid | worse than `main` |
|---|---|
| `nested_module_scope` | 6,571 |
| `rhs_error_grid` | 1,953 |
| `debris_grid` | 627 |
| `module_recover_grid` | 346 |
| `decl_sequence_grid` | 3 |
| `unfinished_followers` | 1 |

## A correction: it did not break valid code

I told you in #2094's report that this change breaks valid code, giving
`[<A>] let x = 1` in a class. That was wrong, and #2118 repeats it. **FCS
rejects that source**: FS0058, as an error, on the next line. The tests I took
for valid code are `assert_asts_match_fcs_rejects_ours_accepts`: they record
that we accept what FCS rejects.

## What relies on the extra pop

Nothing in the filter. I compared every place `LexFilter.fs` pushes, pops or
reads a `let` context (the two `LET` rules, `let!`, `and!`, `=`, `in`, the
balance and end-token rules, the undentation limits, the offside rule) with
ours. All agree but the offside rule.

It is the parser. For `[<A>] let z = 3⏎let last = 0`:

- FCS: `[< id >] LET id = … OBLOCKEND LET id = … OBLOCKEND`
- `main`: `… OBLOCKEND OBLOCKSEP OLET id = … OBLOCKEND ODECLEND`

FCS keeps the context, so there is no separator and the second `let` is not
light. Its grammar needs none between definitions. Our declaration loop and our
class-body loop do.

## Evidence that the filter is right

Token stream and FS0058 against FCS, before and after, on the same sources:

| grid | sources | same as FCS before | after | got worse |
|---|---|---|---|---|
| `nested_module_scope` | 12,000 | 4,666 | 10,548 | 0 |
| `module_recover_grid` | 9,438 | 7,564 | 8,832 | 0 |
| `decl_sequence_grid` | 12,302 | 11,631 | 11,953 | 0 |

After it, no source in these three differs in FS0058 alone. So the 177 pinned
`fs0058` cells are gone. I did not regenerate that manifest.

**2,407 still differ, and it is not `let`.** 2,316 have a `type` or `module`
line in the body; the other 91 are mostly `then`, `else` or `do` straight after
`=`, a `)` after `;;`, or an indented `module N =`. That is at least one more
defect in the filter, for its own issue and branch, as you asked. I have not
found the cause.

## Real files

`parser_corpus_diff`, 6,769 files: no file changes verdict. Two that both
parsers already reject move: `E_orderingOfAccessibilityKeyword_let01.fs` from
exact to outside-damage, and `neg69.fsx` drops its `beyond-fcs:6`.

**One regression on valid code, in `decl_sequence_grid`:**
`[<Literal>] let L = 1⏎open System`. FCS accepts it (an `open` pushes no
context, so there is no FS0058) and so does `main`; with this commit we reject
it, for want of the separator. It must be fixed before this can merge.

## What the parser would need

1. The declaration loop: take a definition straight after another. That is
   `ModulePlace` on the #2094 branch. The compromise that made it seesaw there
   existed only because our filter did not report FS0058, which it now does.
2. The class-body loop: the same, for an attributed `let` in a class.
3. The tests that pin "FCS rejects, ours accepts" for this become "both reject,
   same tree".

## The choice

- **A. Do 1 to 3 on this branch.** I expect most of the 9,501 to come back, but
  I have not measured it, and round 2 of #2094 is a reason for care.
- **B. Hold this until #2 decides the declarations of broken files.** The engine
  reads this stream and needs no separator. Then only the valid-code regression
  and the class body need the parser, a much smaller change.
- **C. Merge as it is:** no. It rejects valid code.

I lean to B if #2 is close, else A.

## Checks

Run: the `borzoi-cst` unit tests (1,342 pass; `class_local_let_attr_facade`
fails), the recovery, sequence, structure, let-binding and lexfilter groups
(1,178 pass, 16 fail), `parser_corpus_diff` (fails on the two lines above), fmt.

Not run, as it is known to fail: the rest of the `borzoi-cst` suite and sweeps,
sema, lsp, clippy, docs.
