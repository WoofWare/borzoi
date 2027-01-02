# The first of a `let rec` group's cases counts (#2601)

**Commit:** 1afef02fa on `claude/first-active-pattern-of-a-rec-group`, one commit on `main` at 500201656.
This is the third version. It leaves `rec` modules and the parameters of a `rec` group's bindings exactly as on `main`.

## What it does

In a `let rec … and …` group where two active patterns have a case of one name, we now name the first binding's,
as F# does. That holds after the group and in its bodies, in a module, a function and a class.

The scope keeps `main`'s entries in `main`'s order. On top of them it gets a second, marked entry for each name that
two bindings of the group share, with the first binding's last. The lookup of a pattern passes over the marked
entries in a `rec` module or namespace, and while it reads the heads of a `rec` group's bindings. So those places
see what `main` sees, and read arguments as `main` does.

## What it changes

F# judges 2,608 uses in the grid (`let_group_case_grid`):

| On `main` | Now | Uses |
|---|---|---|
| wrong | right | 272 |
| wrong | no answer | 28 |
| no answer | right | 74 |
| right | wrong or no answer | **0** |
| unchanged: 611 right, 333 wrong, 1,290 no answer | | 2,234 |

- **In the places we don't touch** (1,378 uses), every answer is the same as on `main`, compared target by target. 333 of
  them are wrong, as on `main`. The issue below is about those.
- **Everywhere else** (1,230 uses), none is wrong.
- The 28 are groups whose first binding is the literal `Z`. F# takes the literal, and we give no answer.

The manifest pins each use. A wrong one is allowed only in the untouched places.

A second test has four programs about arguments: the one from the first report, one for each of the two findings of
round 2, and the `module rec` one from round 1. It pins the line that we and F# name for the case and its
arguments. It passes on `main` too, unchanged. I wrote the two for round 2 from the findings' text, so they may not
be Codex's own programs.

## Checks, on the commit as pushed

- `cargo fmt --check`, workspace clippy, featureless clippy and strict rustdoc for `borzoi-sema`: pass.
- `borzoi-sema`'s tests: 1,975 + 382 + 4 passed, none failed. The harness's `hostile` tests: 90 passed.
- Six corpus sweeps pass and no manifest moved: `resolve-corpus`, `attr-resolution`, `silent-region`,
  `auto-open-member`, `infer-corpus-diff` and `infer-corpus-dump`.
- `main` has gained one commit since (#2618). This merges with it cleanly; I haven't tested the merge.

- **Undone in parts:** without the module, function or class part, without either of the two conditions that leave
  places alone, or if a function with an attribute counts as a literal, a test fails each time.

**Not done:** no fresh tester has seen this version, to save quota. Left to CI: `infer-incremental`,
`infer-extension-damage`, the other crates' tests and the whole-project gate.

`claude/our-answers-at-every-name-1113` still stands on the first version. Its manifest may move when it's rebased.

## Text for the issue

> **sema: in a `rec` module, and in the parameters of a `let rec` group, a shared active-pattern case goes to the wrong pattern**
>
> Two places are wrong on `main`, in programs that F# accepts.
>
> **1. A `module rec`, or a module of a `namespace rec`.** F# takes all of the module's `let`s for one group, so the
> first declaration in the module counts. We take the last one before the use:
>
> ```fsharp
> module rec First
> let (|Z|W|) (q: int) = if q = 0 then Z else W
> let rec (|Z|X|) (q: int) = if q = 0 then Z else X
> and (|Z|Y|) (q: int) = if q = 0 then Z else Y
> let u q = match q with Z -> 0 | _ -> 1      // F#: line 2. We say line 4.
> ```
>
> A literal counts as well. Here F# takes the first `Z`, and we give no answer:
>
> ```fsharp
> module rec First
> let (|Z|A|) (q: int) = if q = 0 then Z else A
> let rec (|Z|B|) (q: int) = if q = 0 then Z else B
> and [<Literal>] Z = 1
> let u q = match q with Z -> 0 | _ -> 1
> ```
>
> **2. A parameter of a `rec` group's binding.** It sees the group's own cases. We read it before they're in scope, and
> take an outer one:
>
> ```fsharp
> module First
> let k = 1
> let rec (|Z|_|) (k: int) (q: int) = if q = k then Some q else None
> and (|Z|X|) (q: int) = if q = 0 then Z q else X
> let f () =
>     let rec (|Z|_|) (q: int) = if q = 0 then Some q else None
>     and h (Z k) = k                         // F#: the Z one line up. We say line 4.
>     0
> ```
>
> **Giving no answer isn't a fix.** The case also says how its arguments are read, so a fix has to keep their shape.
> Two attempts that took only the name away made right answers wrong:
>
> - If `Z` takes a parameter, then in `and h (Z k) = k`, `k` is the value `k` around the group. Without `Z`'s shape, `k` became
>   a new name.
> - In `match q with Z (K 1) v -> …` in a `module rec`, `K` is a function. Without `Z`'s shape, it was read as a
>   pattern's constructor.
>
> In a `rec` module, kinds matter too (#2147): an exception or union case of the name loses to the pattern.
>
> `let_group_case_grid` has both places. **Done when** none of its rows has a `w`, and `the_arguments_of_a_shared_case`
> gives F#'s line, or none, for every case, with the arguments no worse than now.
