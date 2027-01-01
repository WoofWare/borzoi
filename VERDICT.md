**Verdict: don't patch this again. Narrow it and restart.** There is one cause: every `open` copies the signature's names into the scope as marks. To limit the copies, the change added a tree of modules, lists of paths and a wider `contested` set. Both stack/memory findings in round 3, round 2's memory finding and the lost `M.foo` are in those parts.

**Recommendation**
- **Representation:** keep `main`'s barrier (`open_generation`), but let it record which signature file raised it. An earlier entry is hidden if that file writes its name outside a type annotation.
- **Claim:** "After an `open` of a module with a signature, an earlier name keeps its answer unless the signature writes it."

I prototyped this on `main`, with about 175 added source lines against the change's 560. The diff is `dr2467-prototype.diff`; it's a sketch, with a debug switch and probes in it.

**Goes:** `SignatureOpenNames`/`OpenedContainer`, `names_of_opened_modules`, `of_modules`, the `contested` change, `project_ns_listed`, `hide_names_of_open`.

**Stays or is added**
- One flat name set per signature. An operator counts only straight after `(`, otherwise `type T =` hides `=`.
- Any active-pattern function name (`|A|_|`) counts as hidden.
- The split between spelled and possibly renamed `[<AutoOpen>]`. If attribute names can't be trusted, use the full barrier.
- `is_clean`. **The prototype lacks it, and it's needed**, because a broken type could swallow a declaration.
- Collect names by skipping type subtrees. The prototype's ancestor check costs depth × tokens.

**Measured**

| | `main` | prototype | the change |
|---|---|---|---|
| Fantomas.Core answers (FSharp.Core reference only, not compared with F#) | 20,225 | 20,768 | the same 20,768 |
| 1,500 exceptions, 1,500 opens | 7.4 MB | 7.4 MB | 300 MB |
| same with 3,000 | 14.7 MB | 14.6 MB | 1,187 MB |
| 800-segment header, 800 auto-open modules | 75.5 MB | 75.5 MB | 127 MB |

- Neither version lost a `main` answer in Fantomas.
- On the change's grid, plus three uses I added (`string`, `=`, `*`), names lost after opening a module directly fell from 6,822 to 0.
- `main` is already quadratic in time for repeated opens (4, 14, 60 s) and in memory for the long header. Those need their own issues.

**What users lose against the change**
- Opening a *namespace* that holds a signatured `[<AutoOpen>]` module, or being in that namespace, still hides everything, as on `main`. That is all 4,734 remaining lost grid uses. The same barrier could cover it in a second PR.
- I didn't reproduce the 4,500 figure or measure Paket.

**Existing wrong answers stay.** The prototype gives 230 wrong grid uses, and `main` gives exactly the same 230; none are new. Those I looked at involve an `[<AutoOpen>]` module nested in the signatured one. The change fixes them, but they are a separate claim. File them with these grid rows, or land that fix first.

**Could each finding still happen?**
- **1.1 reopened namespace:** no. A replay raises the full barrier (by reading).
- **1.2 pattern function:** no. That test gave no wrong answer. It fails only because we decline `|Other|_|`, so its expectation must change.
- **1.3 error at the end of the file:** no, once `is_clean` is in.
- **2.1 renamed attribute:** no (by reading). The renamed-attribute grid gave only `main`'s 36 wrong.
- **2.2 sibling modules:** no. 1,000 modules take 6.8 MB, as on `main`. Opening one module still hides names its siblings write.
- **2.3 weak assertion:** keep the corrected test.
- **3.1 stack overflow:** no, as nothing is nested (by reading). My 50,000-segment probe gave no result for any version, so it needs a real test.
- **3.2 `M.foo`:** no, `contested` is untouched (by reading).
- **3.3 repeated opens:** no (measured).
- **3.4 container paths:** no growth beyond `main`'s (measured).

**Tests**
- The existing grid, with the namespace routes and the 230 uses pinned as known, plus `string`, `=`, `<` and `*`.
- A property test: the barrier agrees with a simple model that replays the opens and asks each signature.
- Each signature-declared name in the grid must be in the flat set.
- Memory for repeated opens, sibling modules and the long header, and dropping the 50,000-segment namespace.
- One remaining cost to state: a lookup of an older name asks each distinct signature opened since. Repeated opens of one file count once.

**Ran:** the grid in three modes, Fantomas.Core, the cost probes and the change's own scaling test (passes on the prototype). **Only read:** the three rounds, the diff, both `AGENTS.md` files and parts of the report. I didn't consult the F# compiler source or run the wider sema suite. The worktree, build folder and temporary refs are removed.
