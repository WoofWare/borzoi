**Verdict:** don't land this change. Restart with a much narrower one.

**Cause.** There is one. The change claims "nothing else steers MSBuild's reference build", and infers that from a partial evaluation. MSBuild reads properties, targets, items, environment, restore and path identity there, so each round finds another input.

**Rule.** If the entry project has a kept reference carrying one of `main`'s ten names (`SetTargetFramework`, `Properties`, …), leave that project out however it's reached, including through Mid. Keep `main`'s exemption for references that contribute nothing.

**Why this part.** I scanned the text of about 440 F# project files with references (local clones and a survey of public repositories). By reading, not building:
- It happens for real: `FSharp.Compiler.Service.Tests` sets `SetTargetFramework=netstandard2.0` on the compiler project, and also reaches it plainly through `FSharp.Test.Utilities`. `main` drops the first edge and follows the second. `FSharp.Core.UnitTests` has the same shape.
- No project listed a reference twice. No F# project file used a metadata name that matters beyond the ten.
- The harmless-names list would cost five WoofWare.Whippet consumer projects their plugin reference (`WhippetPlugin="true"`). The report says it found no custom metadata.
- `AssetTargetFallback` and `ShouldUnsetParentConfigurationAndPlatform` cause 5 of the report's 10 losing projects. Both look needless to me.

**Goes (roughly 2,000 of 2,377 added lines)**
- `reference_build.rs` (731) and its register test (499)
- the evaluator, `item_pass.rs` and oracle changes, including newly accepting `Private` defaults
- `named_differently`, `any_case_key`, dropped-reference tracking, and most real-build rows

**Stays (my estimate: 100 lines of code, 250 of tests)**
- `EdgeKind::OtherBuild`, using the existing `path_dedup_key`
- its merge across target frameworks
- a small change in `contributions`

**What users lose.** Beyond `main`, I found two projects, each losing one or two references that are probably wrong today. The five Whippet projects and the report's five property cases keep theirs. The `VisualStudioVersion` question disappears.

**Not claimed; write down or file:**
- point 3's properties, and targets or items that steer the build
- references we couldn't read
- differing asset lists
- unlisted metadata, such as `ResolveableAssembly`

Point 3 then closes as "not claimed", which differs from the issue's "done when", so the user should know.

**Test**
- In memory, cross all ten names with: flagged alone, plain twin before or after, through Mid, both, and one framework only. The target must be absent and the entry incomplete. If only Mid is flagged, it stays.
- Keep the graph property test.
- Really build each name through Mid, with Lib's ordinary DLL on disk, plus the `FSharp.Compiler.Service.Tests` shape. Every DLL we list must be MSBuild's.
- Removing the rule must fail these.

**Findings: all could still happen unless noted**

| Round | Finding | Matters for an ordinary project? |
|---|---|---|
| 1.1 | dropped second reference | Closest to ordinary, but none found; list is already marked incomplete |
| 1.2 | restore and build differ | No |
| 1.3 | `SkipResolvePackageAssets` | No |
| 1.4 | target adds the first reference | No; only in large build systems such as dotnet/runtime |
| 2.1 | which duplicate NuGet keeps | No; separate issue, about which projects flow |
| 2.2 | `ProjectAssetsFile` redirected | No |
| 2.3, 3.4 | non-ASCII case aliases | No; existing path-identity limit |
| 2.4 | quadratic scan | Gone |
| 3.1 | import skipped by guessed `Configuration` | No; needs the SDK's private items |
| 3.2 | metadata gated on guessed `Platform` | Rarely; the `Private` regression goes, the guess is already on `main`, file it |
| 3.3 | Mid's dropped duplicate | No |

**Limits.** My scan was textual: it misses computed imports and counts some projects twice across clones. I built nothing. The `refs/tmp-2278` refs are removed. My two survey scripts are in the session scratchpad.
