# #2504: a library that builds somewhere else than we look

- **Branch:** `claude/outputs-in-another-folder`, one commit, `c9729b5b1`, on `origin/main` `ee4d0671a`.
- **Status:** rebased, pushed, ready for review. The one conflict was with a test that #2507 added at the same spot as one of mine. Both are kept, and the change itself is the same as before. It merges cleanly with `main` at `6688e4816`.

## What was wrong

We read a referenced F# library from `bin/<configuration>/<framework>/`. If Lib was built there once and then got a `RuntimeIdentifier` or an `OutputPath`, its old DLL stays, and no later build replaces it. We answered from it without a word. `Lib.value` was an `int` to us and a `string` to the compiler.

`docs/output-dir-verdict-plan.md` said that nobody is served a wrong answer here. That was wrong, and it's corrected.

## What we do now

If anything in Lib's project can move its output, we don't read a DLL that we find in the ordinary folder. Lib then counts as not built, and the user gets the message that we have for that: it isn't built where the analyzer looks, and a project that builds elsewhere isn't found.

- **We never work out where the build goes instead.** That was tried twice and given up, and the plan says why. This needs no value of the output path.
- **It costs nothing if the ordinary folder is empty**, as we'd have found nothing there anyway.

## Which settings count

**The rule goes by what is written, not by the value at the end.** Of the 78 properties that decide the folder, 28 can move the build. If anybody but the SDK writes one of those, in whatever place and under whatever condition, Lib is left out, unless the text is the SDK's own default:

| | Text that's allowed |
|---|---|
| `Configuration`, `Platform`, `PlatformName` | `Debug`, `AnyCPU` |
| `AppendTargetFrameworkToOutputPath`, `CopyBuildOutputToOutputDirectory` | `true` |
| `UseArtifactsOutput`, `SkipCopyBuildProduct`, `AppendPlatformToOutputPath`, `SelfContained`, `UseCurrentRuntimeIdentifier` | `false` |
| `BaseOutputPath`, `TargetExt` | `bin\` or `bin/`, `.dll` |
| `OutDir`, `OutputPath`, `RuntimeIdentifier`, `ArtifactsPath`, `TargetPath` and others | none |

- **The environment and globals** count in the same way, and so does a task's output, whatever it writes.
- **By value, too:** if `RuntimeIdentifier` or `TargetExt` ends up as something else than usual, for whatever reason of the SDK's own.
- **`SelfContained=true` counts** because in an executable it makes the SDK choose a `RuntimeIdentifier`, and that moves the build.
- **A file that we can't read** may write any of them, so it counts. It leaves those two values in doubt, which is how we notice.
- **One exception:** the SDK's WebAssembly manifest, which every project imports, writes `SelfContained=true` for its own kind of project. The check by value covers that.

**Why not by value:** my first version did that, and the subagent broke it. The SDK reads these properties at several points, so `Directory.Build.targets` can put a value back after it was used. And we evaluate with `Configuration=Debug` and `Platform=AnyCPU`, where an ordinary build starts with neither, so a condition can go the other way.

**How the list was made:** `output_folder_register` has each of the six SDKs write out a project with all its imports. It starts at the step that copies the DLL and at `TargetPath`, and follows every property that those are made from. The list in `output_folder.rs` must be exactly those. **It proves the names, not the reasons** beside the 50 that can't move the build by themselves.

## How we know

- **`outputs_elsewhere`:** 25 settings, each with two real builds of Lib. The first is ordinary. The second has the setting, and turns `Lib.value` into a string. If the second build went elsewhere, we must say that Lib isn't built. If it replaced the first, we must answer from it.
- **Unit tests:** every property with 6 to 8 texts, in the project, put back later, under conditions that don't hold, in a target, in the environment and as a global; a task's output with an escaped name; a workload's manifest; files that we can't read.
- **Undo checks:** ten, each caught. Two others showed code that no test noticed. One check now has a test. The other did nothing that the rest didn't, and is gone.

## What the subagent found

It ran 153 real cases against my first version and broke it in five ways. **Three are why the rule changed:** values put back later, MSBuild's other spellings of `true` (`yes`, `on`), and conditions that go the other way in a real build. The fourth was `Configuration` in the project, which I'd called harmless; it counts now. The fifth, `OtherFlags` with `--out:`, is listed below.

**I ran all its cases again on the new rule.** 143 could be compared:
- 3 are still wrong, all through `Directory.Build.rsp`, which is listed below.
- 2 are wrong about the DLL's **name**, not its folder. See the follow-ups.
- 1 looks wrong only to the probe. We're right.
- 32 are needless declines. 8 of those are declined for another reason than this rule.

## What it doesn't claim

- Properties from the command line or in `Directory.Build.rsp`, and which configuration was built last: we prefer `Debug`.
- A target that writes one of these under a name worked out during the build, that builds the project again with other properties, or that copies, moves or deletes the DLL itself.
- A compiler that's told in `OtherFlags` to write another file.
- What App asks for, such as another platform for its references. That's #2278's.
- The name of the DLL. See the follow-ups.

## Cost

It costs something only where a DLL is in the ordinary folder. Then these lose their answers needlessly, the likelier first:

- `OutputPath` written only for `Release`, or as `bin\Debug\`, as old templates do;
- `RuntimeIdentifier` under a condition that doesn't hold here (another system, CI, publishing);
- a target that nobody runs, such as `Deploy`, that writes `OutputPath`;
- `SelfContained=true` in a library, where it does nothing.

**You asked to allow a value that leads to where we look.** The rule does so where the text is the SDK's own default, as in `<Platform>AnyCPU</Platform>`. For `OutputPath` there's no such text: `bin\Release\` would make us read an old Debug build.

I couldn't measure how common any of these are, as this session can't fetch other repositories.

## Follow-ups

- **The DLL's name has the same weakness as its folder had.** I saw this on this branch. Nothing here changes how the name is found, so I expect the same of `main`. We take `TargetName` as it is at the end of the evaluation, with our `Configuration`. If `Directory.Build.props` says `<TargetName Condition="'$(Configuration)' != 'Debug'">Other</TargetName>`, a real build writes `Other.dll`, and we read an old `Lib.dll`. `AssemblyName` should be the same. I left it, because it's another rule with tests of its own.
- More generally, **any condition on `Configuration` or `Platform` in `Directory.Build.props`** may go the other way in a build that isn't given them. This session only looked at output folders.

## Checks

**On this commit, built from its own source:** `cargo fmt --check`, workspace clippy, `borzoi-msbuild`'s featureless clippy and strict docs, the hostile library's tests, which check `boundaries.tsv`, and all unit tests of `borzoi-msbuild` (1,692) and `borzoi` (1,266). Then `output_folder_register`, `definitions_diff` and the web-SDK tests, the 25 real cases of `outputs_elsewhere`, every comparison of references with a real build, and the web projects end to end. All passed.

**Before the rebase, on `df36a1cab`,** an almost identical version: all 824 integration tests of `borzoi`.

**Not checked:** real builds with other SDKs than 10.0.401. The list of properties comes from all six.

**Left to CI:** the other integration tests of both crates on this commit, the corpus sweeps and `project-corpus-gate.sh`.
