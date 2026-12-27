# Name environment, phase A: report

27 December 2026. Spike: `claude/name-environment-spike` at `8177ea115d88419b39b0f7ca13691feea3104707`, one commit on `origin/main` 73ae41f. Closed early at the coordinator's request, so some things are missing: see "What's missing". Phase B isn't started.

## In short

1. **On real code the replay is right, and gets many more names than `main`.** Over 244,172 uses in 24 projects it was wrong on none that I could confirm. 178,280 of those are in 13 projects that I had never run it on.
2. **On programs written to break it, it was wrong often.** Two testers who hadn't seen my reasoning found 21 and then 18 kinds of wrong answer. The second search found nearly as many as the first, so there are more. One known case is still wrong.
3. **It needs more facts from our reader.** With the reader as it is, it loses 5,946 of `main`'s 24,719 right answers in the six gate projects (24%), far over the 0.5% line. With six facts more from each F# library's signature, it loses none there.
4. **It costs about half of today's walk over the six together**, but more than today on the two smallest.
5. **`main` gives wrong answers today** that this turned up: 9 in borzoi's own F# code and 79 in the unseen projects.

My view: go on, with conditions. They are at the end.

## Right, wrong and declined

"Right" for `main` leaves out what only type inference answers. "Lost" is right by `main` and declined by the replay.

| | Uses | `main` right | `main` wrong | Replay right | Replay wrong | Gained | Lost |
|---|---|---|---|---|---|---|---|
| Six gate projects | 39,067 | 26,653 | 0 | 30,474 | 0 | 5,755 | 0 |
| borzoi's own five | 26,825 | 19,293 | 9 | 21,431 | 0 | 2,193 | 55 (0.28%) |
| 13 unseen projects | 178,280 | 130,853 | 79 | 155,733 | 0 | 25,202 | 11 (0.01%) |

- **The unseen projects were a first try.** The replay as it then stood gave 2 wrong and 6 lost. Both wrong ones were my grader's: F# calls the module `ArrayModule.Parallel` and I compared it with `Array.Parallel`. `main`'s count had the same 2, so I took them off its 81. The row above is from after the second tester's fixes.
- They're the other projects of the same corpus, so mostly the same author's style as the six. PawPrint alone is 91,891 uses: 17,745 gained, none lost.
- In fcs-dump the loss is 51 of 13,638 (0.37%), nearly all paths ending in `FSharpValue.GetUnionFields` or its like, where inference picks between a method and an extension.
- `fcs-dump` and `workload-oracle` were measured as scratch copies: two comments got a full stop, because fcs-dump refuses a file that seems to hold a line directive, and the other targets net10.0 without an app host.

### The six add up (coordinator's points 1 and 2)

| Replay | Uses | `main` |
|---|---|---|
| Right | 24,719 | right |
| Right | 5,755 | declines |
| Right type, and inference picks the overload | 117 / 3 | declines / right by inference |
| Past a value or member: its type decides | 3,372 / 75 | declines / right by inference |
| No path of the walk ends there: type parameters | 1,934 / 1,566 | right / declines |
| No path: members after an expression, in object expressions, operators (502 / 2); a file's own `namespace` line (274); fields (33); `::` (27); other (8) | 844 / 2 | declines / right by inference |
| Declined: a record label standing alone | 638 | declines |
| Declined: an abbreviation that the reader can't decode (`TimeNs`, `Alarm`, `Span`) | 42 | declines |
| **Total** | **39,067** | |

`main`'s right answers are 24,719 + 1,934 + 80 = 26,733, which is the gate's 18,489 + 8,244. F# records 47,844 uses. The gate sets 8,777 aside, and so do I: 8,202 definitions, 35 made by the compiler, 129 with ambiguous ranges, 411 shadowed constructors.

### By position (the six; right today / gained / declined by both)

| | One name | Two | Three or more | A qualifier |
|---|---|---|---|---|
| Expression | 9,746 / 278 / 0 | 2,293 / 225 / 0 | 19 / 5 / 5 | 3,889 / 1,803 / 10 |
| Pattern | 551 / 13 / 0 | 1,309 / 388 / 0 | 22 / 6 / 0 | 571 / 1,209 / 0 |
| Type | 6,058 / 984 / 0 | 7 / 22 / 15 | 8 / 82 / 0 | 0 / 130 / 12 |
| Attribute | 246 / 154 / 0 | | | |
| `open` | 0 / 37 / 0 | 0 / 53 / 0 | 0 / 95 / 0 | 0 / 249 / 0 |
| Label | 0 / 0 / 638 | 0 / 9 / 0 | 0 / 4 / 0 | 0 / 9 / 0 |

### The gains (point 7)

The largest kinds: a project module in an expression (986), a project type in a pattern (806), an expression (693) or an annotation (688), a library namespace in an `open` (407), a library type in an annotation (400), a library enum's case in a pattern, with its type (348 each), a library member (276).

I drew ten at random and read the use and the declaration in the source: **all ten are right**. Two of them test the order. `Node` (Skeleton.fsi:28) has two candidates, and F# takes the one without type parameters. `Stack` (State.fs:1427) is the project's module and not the BCL's class.

## An unread reference (point 3)

Each package, one framework assembly, and then all packages at once, replaced by a file of rubbish. F#'s answers are still those with everything read.

Within one project every variant gave the same numbers, because both sides take one unread DLL to mean that anything may be declared. Neither side was wrong on any use.

| | `main` right | Replay right, `main`'s type parameters aside | Lost | Gained |
|---|---|---|---|---|
| Everything read | 26,733 | 30,474 | 0 | 5,755 |
| One or more unread | 15,090 | 12,385 | 2,221 | 1,450 |

**Most of the 2,221 look like luck in `main`.** 1,897 are in PawPrint.Domain. The shapes are a type of an earlier file used after an `open` of a framework namespace, a path such as `Mode.On`, and a name bound under a pattern that can't be placed. For the last two I have programs where `main` is **wrong** with the library unread (`wrong-today/App3`, `App4` and `App.fs`). I didn't check the 2,221 one by one.

One mark of mine was too wide and is narrower now, with F#'s reason: what an `open` finds is folded back with the newest last (`NameResolution.fs:1714`), so an unread part is older than all that was found.

These runs are from before the testers' fixes.

## What the testers found

| Kind | First | Second |
|---|---|---|
| Order, scope or a reader's rule that I hadn't copied | 9 | 3 |
| What a declaration is (opaque, struct, arity with units, private in a pattern) | 1 | 7 |
| Members of a type (bases, extensions, overloads, accessors) | 4 | 6 |
| Facts of a library that our reader lacks | 3 | 1 |
| Computation expressions, or type inference | 4 | 1 |

- Each is now copied or marked, with F#'s line in the source. All of the programs are in `programs/`.
- **Still wrong:** `let rec (f: int -> int) = ... f (x - 1)` with an older `f`. A parenthesised head isn't in scope in its own body.
- The real projects hardly use any of these. The exception is extension methods that join a type's own overloads (`NameResolution.fs:3158`): it made both `main` and the replay wrong in fcs-dump. That is `main`'s 9.
- F#'s source has far more such rules about what a type *has* than about the order of names. The study's claim, that order needs no rule for each pair, held up.

## F#'s tables at uses

At 795 uses in the six, 1,101,036 keys are equal. The others:

| Keys | Cause |
|---|---|
| 3,582 | `<Module>`, which the compiler puts in each IL assembly |
| 795 | the key ``` ``lazy`` ```, which no use finds (`TypedTree.fs:798`, `NameResolution.fs:1569`) |
| 63 | names that the compiler makes up for parameters (`SyntaxTreeOps.fs:330`) |
| 29 | not copied: an annotation in a recursive binding or member is read before its parameters exist (`CheckDeclarations.fs:1869`). I read about half of these and take the rest to be the same |

The order of import equals F#'s in every project measured. It needed one rule that the study lacks: everything in the primary assembly's folder is framework.

## Can the comparisons fail? (point 4)

148 faults, one at a time, over the six projects, the study's random projects (with signatures and compiled libraries too), and the small programs. `faults.txt` has them all.

- **129 make a wrong name** somewhere: 44 in the real projects, 128 in the random and small ones. **12 more show only in the tables** or as lost answers. The order of import is one of these.
- The four that the brief names are all caught, as is passing the marks.
- **Seven were caught by nothing.** One has a program of its own since, which catches it (statics of a generic `[<AutoOpen>]` type). One is dead code once the signature is read (FSharp.Core's intrinsic types). As far as I can see the other five can't change an answer: F# refuses the program that would show it, or the reader has already dropped the thing.
- 31 were uncaught at first. In the real projects alone, 104 make no wrong name, so those projects can't vouch for a change.
- This run is from before the second tester's fixes, so the code added since has no fault in the table.

## Cost (point 6)

Millions of instructions (callgrind, release build), the six together:

| | Today | Replay |
|---|---|---|
| Cold | 999 | **494**: library trees 102, base 4, custom operations 9, walk 378 |
| Again, references unchanged | 977 | 353 |
| After a line of comment in the middle file | 47 | 14 for that file alone; 305 with all the files after it |
| After a new module at that file's foot | 792 | 305 |

- **Allocations, cold:** 978,307 today and 342,524 for the replay; 69.5 MB and 57.9 MB. I counted them with an allocator of my own, and not with dhat.
- Lookups are about three quarters of the replay's walk.
- **The two smallest projects cost more:** 7.6 against 16.9 (TypeEquality) and 11.1 against 17.2 (WeakHashTable), because the library trees cost 13 whatever the project's size. By the letter, that breaks the 10% rule for those two.
- **After a small edit** the library trees and the base stay. The spike doesn't work out whether later files are affected, as `main` does. Without that it would be 6.5 times dearer than today for a comment.
- The comparison flatters the replay: today's walk also records definitions and more. Reading the extra facts from the signatures isn't counted, nor is `AssemblyEnv`, which both need.
- Measured before the second tester's fixes.

## The three falsifiers

| | Result |
|---|---|
| A table differs for neither a mark nor an uncopied line | Not met, if the 29 keys are what I take them for |
| More than 0.5% of today's right answers lost, everything read | **Met with the reader as it is (24%).** Not met with the signature's facts (0%, 0.28%, 0.01%) |
| More than 10% more instructions | Not met over the six together. Met cold by the two smallest |

## What real code uses and the study left out

| | Needed for names? | What the spike does |
|---|---|---|
| Extension members | Yes: they join a type's own methods | The project's are found; a library's decline where they may apply |
| C# accessibility, nesting | Yes | Public only; nested types through the bases |
| Friends' internals | Yes: 77 of `main`'s wrong answers | Seen where `InternalsVisibleTo` names the project |
| Units of measure | Yes: they're types, and don't count in a type's arity | Copied; undecoded unit abbreviations decline |
| Computation expressions | Yes: operations and `join` variables hide names | Declines |
| Record labels | A lone label needs the expected type (`NameResolution.fs:4244`) | Lone ones decline, paths are read |
| Members after a value | No, that's inference | Not graded |
| Local scopes | Yes | Copied |

## What the reader must learn from the signature

1. The private cases of a union: they take their names all the same.
2. Whether the signature hides what a type is. Today that looks the same as 1.
3. `[<AutoOpen>]` and `[<RequireQualifiedAccess>]`, which come from the IL now. **`main` gives a wrong answer for this: see `autoopen/`.**
4. Types that it drops without a word: `kg` and the other unit abbreviations, `float<'u>`, `byref`, and 46 types of Fantomas.FCS.
5. Static extension properties, and the type that each static extension member extends.
6. How many parameters an active pattern takes.

## What's wrong in `main` today

- **An internal module of a library that names the project as a friend:** `State.create` is answered with the type `State` (77).
- **An extension method beside the type's own:** `FSharpValue.GetUnionFields` (9, in this repository).
- **An active pattern's parameter taken for a new name** (2, PawPrint `Intrinsics.fs:2371`).
- **A library's module against a project's type of the same name:** `Mode.On` in `wrong-today/App4`, with everything read. F# asks modules first.
- **`[<AutoOpen>]`** (`autoopen/`).
- **With a reference unread:** `App3`, `App4` and `App.fs` again.

I haven't searched the tracker for these or filed any.

## What I'd change in the study's design

1. **Make it two parts.** The log and the readers are small and held up. The larger part is what a declaration *is* and what a type *has*, and that's where the errors were.
2. **Facts first.** Without the six facts above, honest marks sink a quarter of today's answers.
3. **A mark must say what it may hide:** types, values, cases, private cases or extensions, and by name where that's known. One mark for a whole container was hopeless.
4. **Answer each name of a path.** A decline on the last name now takes certain qualifiers with it, such as the `FSharpValue` of `FSharpValue.GetUnionFields`.
5. **Plan for edits.** Keep `main`'s test of whether a file's contribution changed.
6. **Use small written programs as the main test**, beside the random ones. The random ones showed none of the 39 kinds.

## My view

Go on, in this order: the reader's facts, which are worth having whatever comes next; then the oracle for the tables and the module, as tests only; then a comparison over far more code than six projects. I'd not switch any answer over while a fresh tester still finds a new kind in half an hour. Certain answers have to be exact, and on odd programs these aren't yet.

What would change my mind: wrong answers in real code by other authors, or the rules about members growing without end.

## What's missing

- A project with project references hidden, one at a time and all at once. The six have none.
- The reader as it is, on borzoi's own and the unseen projects.
- Unread references, cost and faults on the final code.
- After the last two small edits I reran only the six, the unseen projects and the small programs. borzoi's own five, the random projects and the compiled libraries were last run just before.
- `WoofWare.LiangHyphenation.Test` (needs .NET 11), and code by other authors.
- dhat. Lookups apart from the walk for today's resolver.
- Type providers, C#-style extension members and a C# library of our own were never tested. Eight of the second tester's programs use syntax that our parser refuses.

## Commands

All through the devshell; the first two need a restored project.

```
cargo build --profile gate -p borzoi-name-env
borzoi-name-env projects A.fsproj      # both sides, with the tables
borzoi-name-env hidden A.fsproj        # references unread, one at a time
borzoi-name-env faults A.fsproj        # every fault; without a project, random ones from stdin
borzoi-name-env random < requests      # NAME_ENV_REFS and NAME_ENV_TMP set; programs/try.py makes requests
valgrind --tool=callgrind --toggle-collect='phase_*' borzoi-name-env perf A.fsproj   # release build
```

`NAME_ENV_READER=as-is` leaves out the signature's facts, `NAME_ENV_FAULT` puts one fault in, and `NAME_ENV_OUT` writes everything as JSON. No codex review was run, as `BRIEF.md` says.

**Where to look first:** `grade.rs` (is anything called right too easily?), `Ctx::hidden` in `tree.rs` (the marks), and `no_function` in `walk.rs`, a guess from syntax at what F# decides by type.
