# Valid code, on top of the exact filter (2124)

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Status: work in progress.** The code is written and measured. The crate's tests are running on the
result; their outcome, and what each moved line means, comes in the next update.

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
