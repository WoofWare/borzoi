**Verdict:** keep the plumbing and drop the proof of the name. "The name the build gives" depends on arbitrary build code, and each round found another route. `borzoi_msbuild::fsc` needs 3,167 lines and allow-lists for that question. More guards won't converge.

**Change 1 (tooling).** Give FCS the evaluated `$(TargetName)`, or the project's file stem if unset. Skip only where `parsed.target_name` is `Unknown`. State that builds which rename their output later aren't claimed.
- **Why that's enough:** the pinned corpus has six projects. Only LiangHyphenation's `.fsproj` matched my search for `AssemblyName`, `TargetName`, `TargetExt`, `OtherFlags` and `IntermediateAssembly`; the match is a rename or flag I didn't identify. There are no `.rsp` files. No package grants its internals to a pinned project, so the corpus can't show #2502 under any name; only the fixture can.
- **Goes:**
  - most of the 143 lines in `workspace.rs` (a roughly 10-line accessor over `evaluated_output_name` can stay);
  - the two "renamed and skipped" tests (about 75 lines).
- **Stays:**
  - the `fcs-dump` field and its tests;
  - `friend_assembly.rs`;
  - the name comparison with real builds in `served_compilation`.
- **Add:** one renaming build in that table as a pinned, expected difference. Print the name used in the hand-run test's output.
- **Lost:** a false agreement remains possible for a hand-named project whose build renames its assembly, if a library also grants the new name and the names collide.
- **Test:** `friend_assembly.rs`, plus the table against real fsc arguments.

**Change 2 (product).** It doesn't need the project's name. If a library has any `InternalsVisibleTo`, whoever it names, give no answer for a name which that library also declares non-publicly. If its F# signature or its grants can't be read, treat every name as contested.
- "Non-publicly" must include public things inside internal modules, and cover:
  - types, modules, namespace segments and abbreviations;
  - union cases, fields, values, active patterns and exceptions;
  - members and extensions.
- Names the source doesn't spell need care: constructors, indexers, operators, builder methods and overload sets.
- C# libraries count too: F# applies the grant to IL internals.
- `ExistenceIndex` lists types and F# entities, not values or union cases, so it misses the issue's `C1`. Its string table has such names, but without accessibility. The reader needs a new fact.

**Cost of change 2** (counted over `lib/` and `ref/` DLLs in `~/.nuget/packages`):
- F#: 321 of 954 DLLs have a grant (48 of 123 assembly names).
- Others: 16,066 of 75,562 (492 of 1,271 names).
- No FSharp.Core there has one. In the .NET 10 reference pack, only `System.Runtime.CompilerServices.VisualC` does.
- Crude per-library ceiling, over files opening one of its namespaces: Fantomas.FCS in WoofWare.Expect 708 of 5,216 identifiers; TimingWheel in WoofWare.Incremental 314 of 14,191; Logging.Abstractions in PawPrint.Domain 117 of 21,554. This counts keywords, locals and private declarations, so the real loss should be much smaller. The corpus manifest will give the true figure.
- If that's too high, trusting the evaluated name to rule out friendship would recover most of it, but would be unsound for renaming builds. That is the user's decision.

**Completeness test for change 2:** a generated table of declaration kind × use position (bare, qualified, type, pattern, through `AutoOpen`), F# and C#. Check each program with FCS twice, under a granted name and an ungranted one. Our single answer must agree with both or be absent. This also makes the grader independent of any name derivation. Include controls that must still answer.

**Could the findings still happen under change 1?**
- **Round 1:** `IntermediateAssembly` replaced, and quoted `--out`: yes, both outside the claim. `-O` mistaken for `-o`: no, that code goes.
- **Round 2:** `IntermediateAssembly`: yes, outside the claim. Discarded inner build: the accessor could still return the outer name; the round says the corpus loader already skips its example. Keep the one-line `inner_build_discarded` check. XML-doc name untested: already fixed by the friend test in `project_check_records.rs`.
- **Round 3:** entry-project override, `OtherFlags` changed by a target, and `Directory.Build.rsp`: yes, all outside the claim.

Under change 2's rule, none of these can cause a wrong product answer, because the product never reads the name.

**Ran:** two metadata-counting scripts and text searches over the cached corpus. **Only read:** the diff, the issue, the three records, the AGENTS files, and parts of the product and F# compiler source. I built nothing and ran no repository tests, so the simplified change 1 is untested. I made no worktree or build folder; my scripts and the `refs/tmp-2502` refs are removed.
