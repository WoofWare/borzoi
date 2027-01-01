**Verdict:** the barrier is right; the list of names isn't. All three rounds have one cause: the list names the places where a declaration may sit, so each forgotten place gives a wrong answer. Invert it: everything spelled counts, with two proven exclusions.

I only read code and ran a rough text script (deleted). The temporary refs are removed.

**Rule:** an earlier name is hidden if it's any identifier token in the signature, backticks removed, except inside a `ValSig`'s type or a type-parameter list. F# takes names from neither. Every name starting with `|` is hidden. An operator alone in parentheses counts by its compiled name.

Use the full barrier for:
- a quoted identifier containing `|`
- any other punctuation used as a name, including `([])` and `(::)`
- a syntax error

**What F# adds that isn't spelled** (`NameResolution.fs` unless named)
- **`[<AutoOpen>]` type (1371, called from 1583):** statics of an abbreviation's target, extension statics from other files, inherited nested types, and by reading `get_X` accessors. The full barrier must stay, also when attribute names can't be trusted.
- **Operators (`pars.fsy` 7016):** compiled names; the rule covers them.
- **Active patterns (`pars.fsy` 7035, `PrettyNaming.fs` 984):** the function's name is joined from tokens; cases are split at bars. Covered.

**No barrier needed**
- Abbreviation of a union or record: brings no cases (`TypedTree.fs` 1113).
- Exception abbreviation: only its own name (1612).
- Module abbreviations and `open`s: local to the signature (`CheckDeclarations.fs` 5335, 5384).
- `[<AutoOpen>]` modules inside: same file, so spelled (1675).
- Members and extension members: not unqualified names (966), but their active-pattern cases are added (994). Those are spelled.

**Cost (estimate)**

I counted 23,762 uses of common FSharp.Core names in `src/Compiler`, after such `open`s and not declared by them.

| Rule | Uses kept |
|---|---|
| Everything spelled | 69% |
| Without `ValSig` types | 82% |
| Without type-parameter lists too | about 89% |

- Without exclusions, `List`, `not` (from `not struct`), `id`, `string` and `int` lose most. They matter, as they're also functions or dotted heads.
- `|>` is unaffected. Hiding all operators whenever a signature declares one would lose 81% of pipes, so don't.
- **To measure:** rerun the author's on/off folder count (16,791) for the typed list and the three rows above, listing lost answers by name. Drop an exclusion that gains little.

**Storage**
- Keep one set of interned names per signature, and the list of barriers.
- Cap the list at 64 distinct signatures, then raise the full barrier. The most I saw in one file was 29.
- Remember, per name, the newest barrier that hides it. Key that by a counter that's never reused, because generations repeat after a nested module.
- `signature_of_module` scans every signature at each `open`. Use a map from root path instead.

**Goes (about 155 lines):** `sig_opened_names`, `plain_active_pattern_cases`, `sig_case_names`; `openedNames` and `activePatternCasesOf` in `fcs-dump`.

**Stays:** the barrier and its property test, the certain/renamed `[<AutoOpen>]` split, `is_clean`, the grid. **Added:** about 35 lines for the token walk, 30 for storage.

**Test:** the oracle must read F#'s environment, not its syntax tree. `names-in-scope` already does, through completion (5298). Extend it to projects and to report the declaring file. After `open Lib`, every name declared in `Lib` must be hidden by our rule. Run it over the grid plus generated signatures crossing each name form with each place, members included. I didn't check whether completion omits operators, so keep grid rows for them. Extend the scaling test with many distinct signatures and many uses.

**Could each finding recur?**
- **1.1 `(Hello)`, 1.3 `op_count`, 3.1 member pattern:** no, spelled.
- **1.2 `op_Nil`, 1.4 `Foo Bar`, 2.1 `|A||B|`:** no, full barrier.
- **2.2 reopened namespace:** yes, but it only declines. Leave it for the namespace change.
- **2.3 symbols:** yes, if the new test parses with other symbols than F#.
- **3.2 oracle:** no, if it reads the environment.
- **3.3 quadratic lookup:** no, with the cap.
