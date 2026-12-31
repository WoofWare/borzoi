# 2502-cost: what the verdict's rule costs, measured

There's no branch. I measured with my parked `2502` work, which implements the rule, with the project's name forced to unknown. So every library that has any `InternalsVisibleTo` counts, whoever it names, as the verdict asks.

**What was measured:**
- Any *use* (a resolver answer, an attribute, a member inference names) whose written name is one such a library declares where only friends see it gets no answer. Each part of a dotted name counts, and an operator counts by its compiled names.
- Only two answers stay: a binder's own occurrence, and a variable bound inside an expression, which no `open` can hide.
- Which names are friend-only is read per library, from the F# signature (or IL for a C# library). The rules:
  - Values, union cases and fields count by their *effective* accessibility, so public ones inside an internal module or type count.
  - Members count by their *own* accessibility only, so an internal type's generated `Equals` doesn't count.
  - `private` doesn't count, since a friend can't see it.
  - A library whose names can't be read, or whose grant we can't parse, makes every name contested.

## The cost

**The six corpus projects:** `project-corpus-gate.sh resolution`, with the manifest regenerated and diffed against `main`'s.

| Project | Graded records | Answers lost | |
|---|---|---|---|
| WoofWare.Expect | 4,501 | 510 | 11.3% |
| WoofWare.Incremental | 20,051 | 321 | 1.6% |
| PawPrint.Domain, LiangHyphenation, WeakHashTable, TypeEquality | 23,292 | 0 | |
| **All six** | **47,844** | **831** | **1.7%** |

- The handler probes (definition, hover, references) lose correspondingly: about 2,100 more manifest lines, all "declined expected".
- There are 0 divergences, before and after. None of these projects is a friend of any library it references, so every one of the 831 is a right answer lost and none is a wrong answer caught.
- The names lost most often: `(+)` 181, `None` 93, `(-)` 68, `invariant` 55, `create` 39, `text` 31, `isValid` 26, `List` 23, `Array` 20, `map` 19, `length` 19, `isEmpty` 14, `iter` 13. They are common names, because big libraries with grants (Fantomas.FCS for Expect, by the verdict's census) declare internal namesakes of FSharp.Core's.

**The two friend projects that build**, with `resolve_real_project_diff` (matches, in the project and in assemblies):

| Project | Before (name given, no rule) | With the rule | Lost |
|---|---|---|---|
| WoofWare.Expect.Test | 169 + 324 = 493 | 119 + 317 = 436 | 57 (11.6%), including all 50 cross-file matches |
| WoofWare.PawPrint.Test | 20,576 + 30,600 = 51,176 | 20,117 + 25,728 = 45,845 | 5,331 (10.4%) |

- Divergences: Expect.Test 0 → 0. PawPrint.Test 270 → 218.
- Nearly all of PawPrint's 270 are the harness misfiling the library's `Assembly.fs` (report `pawprint-268`). The rule declines 52 of them along the way, so I can't say from these numbers how many real wrong answers it removes. I'd expect at most the 2 that appear only with the name.
- `WoofWare.Incremental.Test` doesn't build under this SDK (FS0842 in its library), so it isn't measured.

**So the cost is not "a few answers".** It's about 1.7% over the corpus, 11% on its worst project, and 10–12% on the friend projects, to remove a handful of wrong answers. That is the user's decision, as you said.

## Levers that would cut it (not built)

1. **Check where the use is (sound).** Most of these names are internal in namespaces or modules the project never opens (`None` is FCS's internal union case, not one in scope).
   - An unqualified name can only reach a friend-only declaration through an `open`, an `[<AutoOpen>]` or the declaration's own namespace being in scope.
   - A qualified name can only reach it through its path.
   - Declining only where such a route exists is the "at that place" of the issue. It needs the reader to keep each friend-only name's container. Today it keeps only the name.
2. **Trust the evaluated name to rule out non-friends** (the verdict's fallback, unsound for builds that rename their output). On the corpus this gives 0 loss, since no package grants to these projects. On the friend projects it changes nothing: they are friends.
3. Both together would be cheapest. Lever 1 alone is what keeps "sound whatever the build does".

## The kinds of names the rule needs, and what the reader gives today

The `existence` index reads types and F# entities only. The `friends` reader in my parked work adds a fact per library: its grants, and its friend-only names.

| Kind | Read by the parked reader? |
|---|---|
| Types, modules, exceptions, abbreviations (F# and IL, nested ones included) | yes |
| **Namespace segments** (a namespace holding only internal things, so that `open B` works only for a friend) | **no** |
| Union cases, record fields, exception fields, case fields | yes, effective accessibility |
| Values and functions of modules (public ones inside internal modules included) | yes |
| Active pattern cases (`\|Even\|_\|`) | yes |
| Members and properties (`get_`/`set_` spellings), events, IL methods and fields | yes, own accessibility |
| Extension members | yes, as members (by name, not by the type they extend) |
| **Operators** | read as compiled names (`op_Addition`); the use side maps `+` to them |
| **Names the source doesn't spell**: indexers (`Item`, used as `x.[i]`), constructors (`new`, `T(...)`), computation-expression builder methods (`Bind`, `Return`, ...) | **no**: the rule keys on written tokens, so these aren't declined even where read |
| Overload sets | partly: the member name declines. The whole-project comparison can't tell overloads apart (it matches full names), so the grid checks this through inference's own answers |
| A library whose signature or grants can't be read | every name contested |

Two kinds can't be told today:
- namespace segments;
- names the source doesn't spell.

Supporting the second means declining by the construct (an indexer access, a constructor call, a CE desugaring) rather than by the token.

## The restart (Part 1)

`claude/evaluated-assembly-name-2502` is cut from `main` and will hold the simplified oracle commit as the verdict says. I'll push it and its report once its checks finish.

I'm stopping on `2502` here and waiting for your decision.
