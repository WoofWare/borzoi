# The first of a `let rec` group's cases counts (#2601)

**Commit:** 8b2b91bbc on `claude/first-active-pattern-of-a-rec-group`, one commit on `main` at 42082c836.
This is the fourth version. It changes only the case's own name, and only where that can't change how an argument is read.

## What it does

In a `let rec … and …` group where two active patterns have a case of one name, we name the first binding's, as F#
does. That holds after the group and in its bodies, in a module, a function and a class.

It applies only if **every binding of the group that has the name shows the same split** of a use's arguments:

- each shows the same number of parameters;
- if that's more than none, all are partial or all are total. This goes beyond the rule you gave: with one parameter,
  the `k` in `Z k` is a parameter of a partial pattern, and the result of a total one;
- no body may be a function. The text has to show that, in any one of the body's results: a constant, a tuple, a
  record, a list, an option, or one of the pattern's own cases. A lambda, `function`, a call or an operator doesn't count.

All other groups, `rec` modules and namespaces, and the parameters of a `rec` group's own bindings stay as on `main`.

The names are now counted once per group (the P3).

## What it changes

**The grid** (`let_group_case_grid`, 2,608 uses), against `main`:

| On `main` | Now | Uses |
|---|---|---|
| wrong | right | 272 |
| wrong | no answer | 28 |
| no answer | right | 74 |
| right | wrong or no answer | **0** |
| unchanged: 611 right, 333 wrong, 1,290 no answer | | 2,234 |

The 333 are all in `rec` modules and the group's own parameters. Nothing else in this grid is wrong.

**The arguments** (new, 2,820 uses in 1,080 programs): two bindings that are partial with a result, partial without one, total,
or of several cases. Each takes none, one or two parameters, and takes the matched value in its head, a lambda, a `function` or a
call. Every argument's name is a value around the group too.

| | Case | Argument |
|---|---|---|
| wrong on `main`, right now | 20 | 0 |
| any other change | 0 | **0** |
| still wrong, as on `main` | 1,060 | 588 |

The test itself asserts that each argument is read as F# reads it, or as in a twin of the program where each binding has
its own `let`. It can't simply assert that no name is new where F# has none: `main` already has such names, where the last
binding splits differently from the first.

**So the fix is narrow:** it reaches only groups whose patterns take no parameters. A group can't have two patterns
of one name, so two with parameters are always one partial and one total.

## Checks, on the commit as pushed

- `cargo fmt --check`, workspace clippy, featureless clippy and strict rustdoc for `borzoi-sema`: pass.
- `borzoi-sema`'s tests: 1,979 + 390 + 4 passed, none failed. The harness's `hostile` tests: 90 passed.
- Six corpus sweeps pass and no manifest moved: `resolve-corpus`, `attr-resolution`, `silent-region`,
  `auto-open-member`, `infer-corpus-diff` and `infer-corpus-dump`. So this costs the corpus nothing.
- **Undone in parts**, just before the last rebase, with the same change to the resolver: a test fails without each of
  these: the same split, its partial-or-total half, the look at the bodies, the condition for `rec` modules, the one for
  parameters, the module part, the function and class part, the class part alone, and the rule that a function with an
  attribute is no literal. The two tables above are from then, too. The tests that pin them pass on the pushed commit.
- `main` has gained one commit since (#2617). This merges with it cleanly; I haven't tested the merge.

**Not done:** no fresh tester has seen this version, to save quota. Left to CI: `infer-incremental`,
`infer-extension-damage`, the other crates' tests and the whole-project gate.

`claude/our-answers-at-every-name-1113` still stands on the first version. Its manifest may move when it's rebased.

## Text for the issue

> **sema: a case that active patterns of a `rec` group share still goes to the wrong one in a `rec` module, in the group's parameters, and where the patterns split their arguments differently**
>
> Three places are wrong on `main`, in programs that F# accepts.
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
> **3. A `let rec` group whose patterns don't show the same split of their arguments.** F# takes the first binding. We take
> the last, because the case we choose also decides how its arguments are read:
>
> ```fsharp
> module First
> let k, v = 1, 2
> let rec (|Z|_|) (n: int) = fun (q: int) -> if q = n then Some q else None
> and (|Z|) (n: int) (q: int) = q + n
> let u q = match q with Z k v -> v | _ -> 0  // F#: the Z on line 3, and the k on line 2
> ```
>
> We say the `Z` on line 4, and read `k` right. The first `Z` writes one parameter less than it takes (#2156), so choosing it
> would make `k` a new name. The same goes where one of the patterns is partial and the other total, and both have
> parameters: in `Z k`, `k` is a parameter of the one and the result of the other.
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
> `let_group_case_grid` has all three. **Done when** none of its rows has a `w`, and its two tests about arguments have no
> wrong case, with the arguments no worse than now.
