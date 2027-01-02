# The first of a `let rec` group's cases counts (#2601)

**Commit:** 49d20d0d9 on `claude/first-active-pattern-of-a-rec-group`, one commit on `main` at af351f7b6.
This is the second version. It gives no answer in the two places that Codex's first round and the earlier
report left wrong.

## What it does

1. **In a `let rec … and …` group** where two active patterns have a case of one name, we name the first
   binding's, as F# does. That holds in a module, a function and a class.
2. **In a `module rec`, or a module of a `namespace rec`,** F# takes all the `let`s for one group. If more
   than one binding of the module has a case or a literal of a name, a pattern with that name gets no answer.
   If only one has, it's answered as before.
3. **A parameter of a `rec` group's own bindings** (`and h (Z k) = …`) gets no answer if the group has a case or a
   literal of that name.

Rules 2 and 3 go by name only, not by order. An `open` of the module and a path through it are as before.

## What it changes

The grid (`let_group_case_grid`) now has `module rec`, `namespace rec` and the parameter as places. It
runs each group with and without another `Z` around it. F# judges 2,608 uses:

| On `main` | Now | Uses |
|---|---|---|
| wrong | right | 272 |
| wrong | no answer | 361 |
| no answer | right | 95 |
| right | right | 567 |
| no answer | no answer | 1,269 |
| right | **no answer** | 44 |
| any | **wrong** | **0** |

The 44 are all in `rec` modules with separate `let`s, in the body of the second or third pattern. `main` has
seen only the first `Z` by then, and the first is what F# takes. Keeping them would need a rule that goes by order.

The 95 come from a small extra change: a function with parameters and an attribute no longer counts as a possible
`[<Literal>]`.

A second, small test has the program with `h (Z k)` from the last report and the one from Codex's finding.
We now give no answer for `Z` in either.

## What it costs in the corpus

Nothing. Six of sema's corpus sweeps pass and no manifest moved. They pin how many answers each file gets, so a
lost one would show. The code is rare too: of 6,400 F# files in the compiler's repository, four have a `rec`
module or namespace and the same case name twice in the file, by a rough text search. No `let rec` group there
shares a case.

## Checks, on the commit as pushed

- `cargo fmt --check`, workspace clippy, featureless clippy and strict rustdoc for `borzoi-sema`: pass.
- `borzoi-sema`'s tests: 1,975 + 382 + 4 passed, none failed. The harness's `hostile` tests: 90 passed.
- Sweeps: `resolve-corpus`, `attr-resolution`, `silent-region`, `auto-open-member`, `infer-corpus-diff` and
  `infer-corpus-dump` pass.
- **Undone in parts:** the grid fails without the `rec` module rule, without the parameter rule, without counting
  literals, and without the order in a module. I undid the order in functions and classes, and the attribute part,
  only in the first version, where the grid failed each time.

`main` has gained two commits since (#2609, #2612). This merges with them cleanly; I haven't tested the merge.

**Not done:** no fresh tester has seen the second version, to save quota. The sweeps `infer-incremental` and
`infer-extension-damage` ran only on the first version. Left to CI: those two, the other crates' tests, and the
whole-project gate.

## What it doesn't claim

- **Another kind of declaration in a `rec` module:** an `exception Z` or a union case `Z` after the pattern still
  takes the name from it, where F# takes the pattern's. That's #2147, and `main` does the same.
- **A literal first in a group:** we give no answer, where F# takes the literal.

`claude/our-answers-at-every-name-1113` still stands on the first version. Its manifest may move when it's rebased.

## Worth an issue?

Only a small one, for the missing answer. A text, if you want it:

> **sema: a parameter of a `let rec` group's binding gets no answer where it uses the group's own active pattern**
>
> ```fsharp
> let rec (|Z|_|) (q: int) = if q = 0 then Some q else None
> and h (Z k) = k
> ```
>
> F# reads the `Z` in `h (Z k)` as the group's case. We give no answer, because parameters are read before the
> group's cases are in scope. Done when it gets F#'s answer, with `k` still a new name.
