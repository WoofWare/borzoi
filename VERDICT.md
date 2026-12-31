**Verdict: narrow it.** Don't read `open FSharp.X`; decline only the names it could change. I prototyped this, and it removes every wrong answer my probes found on `main` without adding any answers.

**1. Common cause**
The change turns declines into answers, so it must prove that nothing competes with FSharp.Core's declaration. Six of the seven wrong-answer or over-decline findings are gaps in that proof, or in the handling of long-spelling opens it now relies on. The other three findings are its cost or its contest check firing too widely.

Round 3, run on both spellings:

| Finding | `main`, long spelling | `main`, short | Branch, short |
|---|---|---|---|
| `FSharpType.IsUnion(t, true)`, also `GetUnionCases`, `GetUnionFields`, `GetRecordFields` | wrong | declines | wrong |
| earlier `module FSharpType` | wrong | right | wrong |
| friend's internal `GenericEquality` | right | declines | wrong |

The first two are existing bugs on `main` and need their own issues. The first is a plausible real call. I only read rounds 1 and 2; their wrong answers belong to the short spelling's new reading.

**2. Recommended rule**
`open FSharp.X` supplies no answer. If FSharp.Core's `Microsoft.FSharp.X` has the name, keep today's answer only when it is the same declaration; otherwise decline.

Main and prototype, short spelling:

| Case | Result |
|---|---|
| `open FSharp.Collections`: `List.map`, `Map.empty`, `List<int>`, `Set`, `Seq` | all kept |
| the same after `System.Collections.Generic` | `List<int>`: wrong → declines; `Dictionary`, `HashSet` kept |
| `open FSharp.Control`: `Async`, `MailboxProcessor`, a library's `AsyncSeq.map` | all kept |
| `open FSharp.Reflection`: `FSharpType.IsUnion` | declines, as on `main` |
| `open FSharp.Core.LanguagePrimitives` | `GenericEquality` declines, as on `main`; `List.map` and `int` kept (**the branch loses these**) |
| `open FSharp.Core` | all kept |

Over 21 short-spelling programs:
- 7 wrong answers became declines.
- No decline became an answer.
- 3 right answers were lost: two in the contrived `Earlier.FSharpType` case, and the type `String` after `open System` then `open FSharp.Core`.

`main` has more wrong answers than the issue lists, and the rule fixes these too:
- `sprintf` after `open FSharp.Core.Printf` (an open the compiler's sources use 7 times)
- `List.map` after a library's own `List` module
- a `Lambda` pattern after `open FSharp.Quotations.Patterns`

**Against the branch,** users give up `FSharpType`, `UnionCaseInfo`, `Expr`, `NativePtr` and `GenericEquality` after short opens. By the author's figures, the branch gained 2 corpus answers and lost 100 single-file and 13 directory inference commits. Add the answers later, once the two long-spelling bugs are fixed. The issue's "done when" asks for `FSharp.Reflection` to answer, so keep it open or split it.

**3. What goes and stays**
- **Goes:** about 420 lines of product code: the namespace table, off-root and internals scans, project flags, lookup cache and counter, and their unit tests.
- **Comes in:** about 140 lines: a "withheld" mark on an open's reading, a comparison in `resolve_assembly_path_over`, and declined entries for differing values and pattern names.
- **Stays:** the grid and its libraries, with `must_answer` replaced by the test below.

**Test for completeness:** for every grid cell, resolve with and without the rule.
1. Each answer with the rule equals `main`'s answer or is a decline.
2. Each answer agrees with FCS.
3. Pin every lost right answer in the manifest.

Add an axis where an earlier open supplies the same name as a type, module, value, union case or active pattern. Property 1 needs no list of competitors.

**Could the findings recur?**
- **Round 1:** competing auto-open, no. Scan cost: that scan goes, but measure the new per-open fold. Contested `FSharp.Tools`: no, FSharp.Core has nothing there.
- **Round 2:** internals, unreadable signatures and root `module FSharp`, no. Quadratic spelling, no; that code goes.
- **Round 3:** none as a new wrong answer; the second becomes a lost right answer.

The rule inherits any wrong answer `main` already gives.

**Open points**
- When the open names a module (`Printf`), the prototype doesn't compare that module's nested types in type position.
- I ran no corpus sweep, so real-code cost is unmeasured. Run `resolve-corpus`, `infer-corpus-dump` and the project gate first.

**Ran:** the branch's grid (4 tests pass), and my probes against FCS on `main` and the prototype; the branch ran 16 of the 21 programs. **Only read:** rounds 1 and 2, the corpus figures.

The two diffs are `dr2212-prototype.diff` (against main) and `dr2212-probe.diff` (needs a `mod dr_probe;` line in `main.rs`).
