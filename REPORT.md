# Filter streams: ours is FCS's on all three grids

Seven branches, one commit each, stacked in this order on `a349e07`. None is
for merging alone: **18 tests fail and one kind of source panics** on the top
one (below). The filter is ready for the engine; the parser isn't ready for it.

Stream and FS0058 together, exact, positions included:

| step | branch | commit | nested scope (12,000) | module recover (9,438) | decl sequence (12,302) | corpus (6,397) |
|---|---|---|---|---|---|---|
| 0 | `main` | `a349e07` | 4,666 | 7,564 | 11,631 | 5,030 |
| #2118 | `only-light-lets-pop-offside-2118` | `8ab160f` | 10,548 | 8,832 | 11,953 | 5,033 |
| 1 | `filter-type-and-module-lines` | `09b7b98` | 11,752 | 9,432 | **12,302** | 5,064 |
| 2 | `filter-relabelled-token-end` | `6387ce8` | **12,000** | 9,432 | 12,302 | 5,078 |
| 3 | `filter-swallowed-closer` | `784def7` | 12,000 | **9,438** | 12,302 | 5,079 |
| 4 | `filter-attribute-close` | `08cc8aa` | 12,000 | 9,438 | 12,302 | 5,081 |
| 5 | `filter-arrow-blocks` | `32b7a2c` | 12,000 | 9,438 | 12,302 | 5,082 |
| 6 | `filter-end-of-file-position` | `4f7fc48` | 12,000 | 9,438 | 12,302 | 5,591 |

(All branches are `claude/…`.) No source got worse at any step.

The corpus column was counted on 6,397 files, 41 of which can't be graded (30
gave no comparable stream, 11 couldn't be read). Counting layout tokens alone,
the corpus goes 6,301 → 6,345 of 6,356.

## The defects, for filing

Line numbers are `LexFilter.fs`'s.

**1. `type` and `module` don't unwind.** 2,153 grid sources, 31 corpus.
- FCS: `insertComingSoonTokens` (1579-1640) pops the parens, blocks and vanilla
  contexts open around a `type` or `module` line.
- Ours: modelled no unwind.
- Example: `[<A>] type T = int⏎ let q = 9`

**2. A relabelled keyword wasn't the last token.** 248 grid, 14 corpus.
- FCS: a separator starts one past `LastTokenPos`, the last source token.
- Ours: didn't count a keyword the filter had renamed (`do`, `let`, `fun`,
  `then`, `else`), so the separator started before it. Position only.
- Example: `module A =⏎    let w = do⏎    let x = 1`

**3. A hidden token didn't end the fetch.** 6 grid, 1 corpus.
- FCS: returns `)` and `}` like any token, and its outer wrapper (2834) hides
  them; the next fetch has the block rule back on. One that closes nothing also
  opens a `CtxtVanilla`.
- Ours: dropped them inside the fetch. When one was a block's first token, the
  next token lost its separator.
- Example: `module A =⏎    let a = 0;;⏎    )⏎    let x = 1`

**4. `>]` on its own line started a statement.** 0 grid, 2 corpus (3 by layout).
- FCS: 1880 applies the block rule neither to `>]` nor to the token after it.
- Ours: had no such rule and sent two extra separators. This is **valid code**,
  and our parser accepts it either way.
- Example: `[<A⏎>]⏎let x = 1`

**5. `->` opened too few blocks.** 0 grid, 1 corpus.
- FCS: 2308-2320 also opens one right inside a bracket, and in the block of a
  `do`, `while`, `for`, `try`, `then` or `else`.
- Ours: opened one for lambdas, loops and match arms only, telling a lambda's
  arrow by counting brackets. The count is gone.
- Example: `seq { -> 10 }`

**6. End of file wasn't at column -1.** 0 grid, 509 corpus.
- FCS: 653-658 reads the end of file as column -1 of its line.
- Ours: took one column off the end of the text. The same only when the file
  ends in a line break. Otherwise layout tokens had the wrong start, and an
  FS0058 was lost, so we accepted a file FCS rejects.
- Example: `type C =⏎  | A⏎  with` and no final line break

## What still differs: 765 corpus files, none of it context rules

I sorted these by the **first** difference in each file. For anything after the
first, only the layout-token count above speaks.

| first difference | files | whose |
|---|---|---|
| `ADJACENT_PREFIX_OP` (`-x`, `&v`, `%x`) sent as a plain operator | 316 | names |
| the sign of `-40` not folded into the number | 260 + 2 seen as a block-end range | names |
| `BAR_JUST_BEFORE_NULL` sent as `\|` | 167 | names |
| `"abc"B` sent as a string | 12 | names |
| `#indent "off"` read as tokens (`absil.fs`, `console2.fs`) | 2 | lexer |
| `~x` not `RESERVED` | 2 | names |
| stray `#endif` read as tokens | 1 | lexer |
| FS0058 raised by FCS's *parser* (`pars.fsy:1865`; `Interface 02`, `06`) | 2 | parser |
| `neg69.fsx`: same 29 FS0058s, off by the 3-byte BOM | 1 | my measurement |

**The engine needs the "names" rows**, either from our filter or from an adapter
in front of the tables. Our filter leaves them to the parser today. I haven't
changed any of them; tell me which side you want them on.

## What the parser must accept

**Newly broken by a right stream**

| source | FCS | from |
|---|---|---|
| `[<Literal>] let L = 1⏎open System` | accepts; we now reject | #2118 |
| `(# "conv" type (int) x : int #)` | rejects outside FSharp.Core; **we now panic** | 1 |
| `[<A>] let z = 3⏎let last = 0` | rejects (FS0058), keeps both | #2118 |
| `type C() =⏎    [<A>] let z = 3⏎    let y = 0` | rejects (FS0058), keeps both | #2118 |

The panic is in `bump_into`: step 1 puts a block end before the `(`, and the
inline-IL reader takes the raw token. It hits six corpus files:
`array2.fs`, `array3.fs`, `local.fs`, `nativeptr.fs` and `prim-types.fs` in
FSharp.Core, and `Inline IL With Type 01.fs`.
FCS rejects all six as we parse them, but FSharp.Core's own build accepts its
five, so treat them as valid.

**Valid, and rejected on `main` too.** The streams are now FCS's, so these are
purely the parser's. FCS accepts 5,589 of the 24,302 sources in the scope and
sequence grids, and we reject 2,342 of those, before and after this work alike:

| sources | after what | smallest |
|---|---|---|
| 867 | a `module` with its body on its own line | `module N = let y = 2⏎ let x = 1` |
| 444 | `open` | `open System let x = 1`, or `let` on the next line, indented |
| 229 | `type` | `type T = int type U = int` |
| 216 | `exception` | `exception E let x = 1` |
| 216 | `extern` | `extern int f(int x) let x = 1` |
| 104 | an attributed `let` | ` [<Literal>]⏎let L = 1⏎let x = 1` |
| 90 | `let … in` | `let x = 1 in type T = int` |
| 54 | `[<assembly: …>] ()` | `module M =⏎    [<assembly: A>] ()⏎   let x = 1` |
| 72 | `let`, `do`, expression, less indented | `module M =⏎    let x = 1⏎   let x = 1` |
| 50 | `type`/`exception … with` | `type T with⏎    member x.M = 1⏎    extern int f(int x)` |

## Effect on today's parser

- **Real files:** no file FCS accepts changed verdict or tree, in 6,769. 16
  files moved, all rejected by FCS: the six panics, `du_with01.fs` (now rightly
  rejected), and nine whose recovery changed.
- **Tests, top of the stack:** 4,149 pass, 18 fail, the same number as on #2118.
  One of the 18, `bare_members_after_every_representation`, fails because cells
  recorded as known differences (#647) now agree with FCS.
- **Grid lines worse than `main`, at step 5:** 9,029, against #2118's 9,501
  (nested scope 6,045; rhs error 2,003; debris 631; module recover 346;
  decl sequence 3; unfinished 1).

I regenerated no manifest and changed no test.

## Not checked

- `sema`, `lsp`, the other ignored sweeps and the whole-project gate.
- Test runs, clippy and docs on the branches below the top one. The top passes
  fmt, clippy (featureless and all targets) and docs.
- `module_recover_grid`'s valid sources aren't in the 2,342.
- Language versions other than the default: the measurement ran one only.
