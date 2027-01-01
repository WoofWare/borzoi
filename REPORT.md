# 2502: no answer for a name a friend library declares where the use can reach it

Branch `claude/names-of-a-friend-2502`, one commit **5302a2547** on top of
the oracle commit d20ac3d4c (`claude/evaluated-assembly-name-2502`), so it
lands after that. Not reviewed by Codex.

## The rule

A library with any `InternalsVisibleTo`, whoever it names, contests the names
it declares where only a friend sees them (internal, not private). A use
declines (`friend_only_name`) where it can reach one:

- a dotted name is read from its identifier tokens and declines as a whole
  if any part can (F# takes `M` in `M.v` to be `B.M` where only `B.M` has the
  friend-only `v`);
- a part reaches a declaration whose holder path ends with the parts before
  it (generic types without their arity); for inference's member answers,
  any member or field;
- an unqualified name reaches what an `open` in the file, an enclosing
  namespace/module or an assembly-level `[<AutoOpen>]` brings in, plus an
  `open type`'s statics and cases; otherwise no member or field;
- no module is reached by the last name of a type annotation.

Not claimed (named in the commit): a namespace holding only friend-only
declarations; `Item`, constructors, CE builder methods.

## What it costs

| Project | answers | lost | wrong answers before → after |
|---|---|---|---|
| project corpus (6 projects) | 47,844 | 7 (all WoofWare.Expect, of 4,501) | 0 → 0 |
| WoofWare.Expect.Test | 493 | 4 | 0 → 0 |
| WoofWare.PawPrint.Test | 51,381 | 758 (1.5%) | 2 → 0 |

PawPrint.Test measured with pawprint-268's harness fix applied locally.

## The PawPrint.Test breakdown

You asked for the 1,994. By reach reason, from a trace of every decline:

| reason | count at 1,994 |
|---|---|
| dotted, "through any value" member of an unrelated library | ~1,100 |
| unqualified, `open WoofWare.PawPrint` | 831 |
| unqualified, `open FsCheck` | 284 |

Your three suspects:

1. **Members through any value, type known and from another library — yes,
   this was half.** `CliNumericType.Int32` and `System.Exception` declined
   because FsCheck.Internals and Microsoft.CodeAnalysis have internal members
   named `Int32`/`Exception`. But the resolver's dotted answers are always path
   readings (namespace/module/type then contents); member access on a value is
   inference's. So "any member through a value" now applies only to
   inference's answers, and the resolver's dotted uses need the qualifier path
   to match. Certain, a few lines. 1,994 → 1,118.
2. **Same declaration / unique public one — not certain; left.** The big
   remaining names are internal *modules* with a public *type* of the same name
   (`ImmutableArray` module vs BCL `ImmutableArray<T>`, `UnaryConstIlOp` module
   vs Domain's union). In expression position F# may merge or pick either, and
   I found no short rule I could show exact. One piece was certain: a module is
   never what a type annotation ends with, so those uses keep their answers.
   1,118 → 759.
3. **An `open` after the use — not the cause here**: every PawPrint.Test
   `open` sits at the top of its file. Not implemented.

What remains (758), by name:

| name | route | count |
|---|---|---|
| ImmutableArray (internal module, WoofWare.PawPrint) | open WoofWare.PawPrint | 352 |
| ArbMap (internal module, FsCheck) | open FsCheck | 284 |
| UnaryConstIlOp (internal module) | open WoofWare.PawPrint | 118 |
| UnaryStringTokenIlOp | open WoofWare.PawPrint | 4 |

So ~all of what's left is "the library (or FsCheck) has an internal module
named like a public type, and the file opens its namespace". FsCheck's grant
is to its own test assembly, not ours: the rule ignores the project's name by
design, so that's the price of not trusting the build's output name.

## The break-it subagent

Found 9 wrong answers in 5 groups, all fixed and now grid cells:

- whitespace/comment inside a dotted name (`M .v`, `M(* c *).v`) — now read
  from tokens;
- the qualifier of a friend-only member answered as the public namesake
  (`M.v`, `T.S`, `U.C1`) — now the whole chain declines;
- generic types (`U<'a>`, path `` U`1 ``) — arity stripped;
- `open type B.T` bringing in internal statics/cases — now reached;
- a generic type's internal overload — follows from the arity fix.

Also: the grid's decline check counted census causes instead of the use, and
the fixture didn't check the decline was at `C1`. The fixture now checks the
range; the grid cells now each have a reaching and (where one exists) an
unreaching app, with 20 kinds. Held up: patterns, abbreviations, inference
through typed values, attributes, exceptions, operators, extension members.
The grid still judges "declined" per app by census count, each app being
one use.

## Undo checks

Each undone, the grid/fixture fails:

| undone | result |
|---|---|
| resolver post-pass | 24 wrong answers, fixture fails |
| whole-chain reading | 8 wrong |
| arity strip | 2 wrong |
| `open type` route | 4 wrong |
| inference post-pass | 3 inference answers |
| type-annotation module rule | 3 cells decline that shouldn't |

## Checks run

`cargo fmt --check`; workspace clippy (all targets/features) and featureless
clippy for cst, assembly, msbuild, sema; strict rustdoc for assembly, sema,
borzoi, corpus-diff (assembly, sema featureless too); tests of assembly,
sema, corpus-diff, borzoi; `corpus-sweeps.sh sema`; the corpus gate's
`resolution` step (manifest regenerated: +7/−2, 0 divergences, 0 skipped);
`generator_metrics.txt` gains the 14 paths of the new cause.
Left to CI: the rest.
