# Valid code, on top of the exact filter (2124)

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Status.** The parts that can land now have their own branches and reports: `claude/cloud-report/2124a` is out, and
2124b to 2124h follow. This report is about the rest. Below the next section is my earlier report as it was; its
counts leave out type members and modules.

## For the decision: does the rest of the stack land before the engine?

This is about `only-light-lets`, `type-and-module-lines`, `module-decls` and `inline-il`. The numbers are the whole
stack against `main`, counted again on 26 December, with type members and with the module each declaration is in.
They replace the "3,456 lost, 11,513 kept" further down.

| set | right on `main`, now lost | right on `main`, now in another module | wrong module on `main`, now lost | right now, and not on `main` |
|---|---|---|---|---|
| half-typed files (8,897) | **193** | 122 | 21 | **2,202** |
| the tests' own sources (205,753) | **1,144** | 1,198 | 2,312 | **15,554** |
| class members (27,000) | 1 | 0 | 0 | 180 |
| corpus (6,761 files) | 1 | 1 | 0 | 41 |

So two thirds of the 3,456 were declarations that `main` also has wrong: it keeps them, in a module that isn't
theirs. On files that somebody is part way through typing, the stack gets seven declarations right for each one it
gets wrong. It also reads about 2,550 valid sources in the tests that `main` rejects.

### What somebody typing would meet

I cut three ordinary files at every column of every line, and also put 35 unfinished lines before each line, at its
column and one level deeper. In 128 of the 8,897 files something is worse; in 830 something is better. "Better" here
counts the files with the same line being typed.

| lost | moved | better | when | short source | what goes |
|---|---|---|---|---|---|
| 135 | 9 | 183 | a `let` typed deeper than the line after it, between the lines of a record, a union or a `match` | `type Item =⏎    { Name: string⏎          let w⏎      Price: decimal }⏎type Kind = \| A` | `Kind` |
| 16 | 0 | 14 | `module` with no name yet, over a body that is there already, in a file that has a `module` line | `module Shop⏎module⏎    let empty = []⏎    let total = 1` | `empty`, `total` |
| 0 | 87 | 209 | a `{`, `[` or `(` alone on a line, among a class's `let`s | `type T() =⏎    let a = 1⏎    {⏎module Store =⏎    let get id =⏎        try⏎    module Inner =` | `Inner` moves out of `Store` |
| 42 | 26 | 1,796 | everything else, 1 to 8 for each kind of line | | mostly one each |

- **The first isn't ordinary.** Nobody means to write a `let` inside a record. It happens when a line is typed or
  pasted at the wrong depth, and goes when the line is moved.
- **The second is ordinary, but short.** It happens while a module that has a body is being renamed, and goes when
  the name's first letter is typed.
- **The third is ordinary, and mild.** The names are all there, one module too far out.

### What the tests' own sources lose

Most of these put a stray symbol on a right-hand side, and then more code.

| lost | moved | wrong on `main`, now lost | better | shape | short source | what goes | would typing ordinary code meet it? |
|---|---|---|---|---|---|---|---|
| 272 | 125 | 126 | 41 | an unfinished expression, then a deeper `let` | `module A =⏎    foo⏎        let inner = 1⏎    let after = 2⏎let z = 2` | `after`, `z` | **yes**, sometimes: a word typed above an indented block |
| 188 | 363 | 1,134 | 3,484 | a broken type, then a deeper line | `module M⏎module A =⏎    type T = *⏎        let q = 9⏎    let x = 1` | `x` | hardly |
| 183 | 20 | 140 | 2,295 | a broken bracket, then a declaration on its line | `let a = (0 )⏎    ; let w = 1⏎let x = 1⏎let z = 3` | `x`, `z` | no |
| 156 | 0 | 585 | 2,311 | a broken lambda or `match` arm, then the same | `let a = fun x -> ) let w = 1⏎let x = 1⏎let z = 3` | `x`, `z` | no |
| 66 | 351 | 42 | 2,037 | other broken types, or a `type` after a broken line | `module M⏎module A =⏎    let w = module⏎    type V = int⏎    let x = 1` | `V` and `x` move | no |
| 17 | 125 | 108 | 703 | an attributed `let` on one line, then a deeper `let` | `module M⏎module A =⏎    [<A>] let w =⏎        let q = 9⏎    let x = 1` | `x` moves | **yes**, but not with the attribute on its own line, where nothing is lost |
| 11 | 2 | 8 | 0 | a definition after an expression, on its line | `module A =⏎    a let b = 1⏎    let x = 1⏎let z = 3` | `x`, `z` | no |
| 251 | 212 | 169 | 4,683 | the rest | `module M⏎let a = if 0 then type⏎w⏎let x = 1` | `w` | no |

**The first row is the only shape where the stack is worse on balance.** Everywhere else it gains more than it
loses. Each of these is what F#'s parser does with an error, not its grammar, so I have written no rule for them.

**What I'd do:** land it before the engine. The half-typed files are the closest I have to real use, and there it is
better by seven to one. The case for waiting is that the engine would bring back these losses too, and until then
the first row stays.

### What the crate's own tests say of it

The library tests all pass (1,343). In the integration tests, what fails is eight manifests that need
regenerating. I have regenerated them in a worktree and not committed them, since they wait for this decision. The
counts are lines of the diff, so an item that changes counts in both columns.

| manifest | lines removed | lines added |
|---|---|---|
| `nested_module_scope` | 6,535 | 3,446 |
| `rhs_error_grid` | 6,358 | 1,085 |
| `decl_sequence_grid` | 2,336 | 0 |
| `module_recover_grid` | 813 | 356 |
| `unfinished_followers` | 395 | 17 |
| `debris_grid` | 54 | 431 |
| `directive_run_grid` | 1 | 1 |
| `seq_separators` | 1 | 1 |

`debris_grid` is the one that gets worse on balance: 418 of its new lines are lost declarations. `directive_run_grid`
newly accepts one source, `cr-after-1`, where we don't report FS1171. All this was measured on `a6b183f`.

## What could land before the engine

**Eight branches stand on today's `main` together and lose nothing.** Measured on `a6b183f`:

| set, on `main` | valid sources fixed | wrong accepts gone | new wrong rejects or accepts | declarations lost / kept more |
|---|---|---|---|---|
| **A.** five filter branches and three parser ones | 27 suite, 1 corpus | 25 suite, 1 corpus | none | **0 / 266** suite, **0 / 6** corpus |
| A, and `filter-type-and-module-lines` | the same | 25 suite, 5 corpus | none | 182 / 3,101 suite, 6 / 6 corpus |
| A, and `valid-code-module-decls` | 2,527 suite, 6 corpus | 57 suite, 1 corpus | **609 in the suite** | 40 / 8,421 suite, 0 / 8 corpus |

- Set A: `filter-relabelled-token-end`, `filter-swallowed-closer`, `filter-attribute-close`,
  `filter-arrow-blocks`, `filter-end-of-file-position`, `valid-code-panics`, `valid-code-member-rhs`,
  `valid-code-class-body`. Each also stands alone, with nothing lost. The first four move no verdict,
  tree or declaration in my sets.
- `valid-code-module-decls` must wait for `only-light-lets-pop-offside-2118`: on today's filter it
  accepts 604 suite sources FCS rejects, because the filter doesn't report their FS0058.
- `only-light-lets-pop-offside-2118` alone loses 9,891 declarations in the suite, 2 in the corpus.

This is measured with my grader, not yet with the crate's own tests.

## The whole stack against `main`

*Suite*: every source our `borzoi-cst` tests send to FCS (205,753, captured once; it includes the grids).
*Members*: 27,000 pairs of class members, made for this. *Corpus*: 6,761 files.

| | valid, rejected | valid, another tree | rejected by FCS, accepted by us |
|---|---|---|---|
| three grids | 2,424 → **20** | 5 → **0** | 189 → **0** |
| suite | 2,582 → **24** | 18 → **1** | 369 → **29** |
| members | 20 → **0** | 270 → **0** | 1,340 → **0** |
| corpus | 17 → **10** | 0 → 0 | 20 → **19** |

No source is newly rejected, given another tree or accepted, in any set, but for four: `extern` after a
union's cases had a wrong tree on `main` and is now rejected.

Declarations FCS keeps in files it rejects, by kind and place:

| | lost that `main` keeps | kept that `main` loses |
|---|---|---|
| corpus | **1 in 1 file** | **26 in 25 files** |
| suite | 3,456 in 1,835 sources | 11,513 in 8,919 |

The file is `tests/service/data/SyntaxTree/Type/Module Inside Nested Type 01.fs`.

**FSharp.Core** (67 files, against FCS parsing as `--compiling-fslib` does): the same as `main`, 57 equal.

## The broken attributed `let`: not a recovery question

It isn't the attribute. `let w = )` without one recovers as FCS does. With one, the `let` is raw, so no
`ODECLEND` follows it; `open System; let w = )` lost the same declarations. The stream is right. After an
error in the right-hand side we left that side's own `OBLOCKEND` to the loop, which took it for the
module's end. A binding owns the `OBLOCKEND` that balances its `OBLOCKBEGIN`; with that rule 2,850 more
declarations are kept and none lost. It is in `valid-code-module-decls`.

## #2137: a member with no `=`

Its grid, with the review's source added, on the whole stack:

| | `main` | stack |
|---|---|---|
| declarations lost | 840 | **0** |
| placed in another module | 90 | **0** |
| sources with fewer members than FCS | 58 | 148 |

The 90 more are one shape: in `type T with`, a broken member and then an indented `let after = 2`. FCS
makes that `let` a member of `T`; we keep it as a declaration. `main` did as FCS does there. The review's
own source recovers as FCS does. The fix is `valid-code-member-rhs`, which is in set A.

## What is still wrong, one line each

**Suite, valid and rejected (24):**
- 20: `extern` in a class body. Left, as you decided.
- 2: `a * do ()`, a `do` as an infix operand (#1394).
- 1: `exception E of` at the end of the file, where FCS's `recover` reports nothing.
- 1: `( .. (* c *) .. )`, a comment inside the range-step operator's name.

**Suite, another tree (1):** `(1 then 1 : int)`.

**Suite, wrongly accepted (29):** all accepted by `main` too.
- 19: `seq { { a } = b }`, FS0609: only a name may stand left of `=` in braces.
- 6: `let a = 0 type`, then the name on the next line at the same column.
- 4: `try try 1 finally 1 finally 1`: FCS gives the inner `try` one handler and then fails.

**Corpus, valid and rejected (10):**
- 7: our nesting limit (`LargeLets-500.fs` and the like).
- 2: a list pattern glued to a name (`RelaxWhitespace2.fs`, `core/quotes/test.fsx`). That is #1323.
- 1: `member val P1` with no `=` (`Auto property 04.fs`).

**Corpus, wrongly accepted (19):**
- 4: FSharp.Core's inline IL (`array2.fs`, `array3.fs`, `nativeptr.fs`, `Inline IL With Type 01.fs`). Valid when
  FSharp.Core is compiled.
- 6: FS1208, an operator that can't be defined as a prefix one (`~!!`).
- 4: `type T()` with no `=` (`Primary ctor 03`, `05`, `As 05`, `07`).
- 2: an indented `namespace` (`neg39.fs`, `neg40.fs`).
- 2: FS0058 raised by FCS's parser (`Interface 02`, `06`).
- 1: a `#!` line that isn't the first.

## Branches

On the rebased filter stack (`…-r2`, seven branches; no conflicts, `git range-diff` shows no change):

| branch | commit | what |
|---|---|---|
| `claude/valid-code-panics` | `8d2be8e` | every filtered token is consumed once; the panics |
| `claude/valid-code-member-rhs` | `1b5fb1c` | a member's right-hand side may have no block of its own |
| `claude/valid-code-class-body` | `ff75829` | what ends a member, and what an implementation holds |
| `claude/valid-code-module-decls` | `c122f21` | the declaration loop (`ModulePlace`) |
| `claude/valid-code-inline-il` | `01b98c4` | FSharp.Core's inline IL keeps its brackets open |

The class body is below the loop on purpose: the loop alone would wrongly accept 24 sources that `main`
rejects only by accident.

**The panics.** `bump_into` now refuses a token whose text the tree already holds, which found three cases
nobody had reported. Two of your five witnesses panicked before; the other three and `neg47.fs` consumed a token
twice in silence. The sweep missed them because its phrase lists had no `exception`, attribute list,
inline IL or split closer; it has them now. About 20 million generated sources and mutated corpus
fragments give no panic.

**Look hardest at `valid-code-inline-il`.** It departs from FCS's stream on purpose for `(# "…" type`, since
a source doesn't say that it is FSharp.Core's.
