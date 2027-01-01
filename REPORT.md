# #2504: a library that builds somewhere else than we look

- **Branch:** `claude/outputs-in-another-folder`, one commit, `8206299c8`, on `origin/main` `780c3559c`.
- **Status:** pushed, ready for Codex's first round. It had none before, so this isn't a restart.
- **This replaces the wide version** that earlier commits of this report describe. I cut it down in the light of the verdict on #2278.

## What was wrong

We read a referenced F# library from `bin/<configuration>/<framework>/`. If Lib was built there once and then got a `RuntimeIdentifier` or an `OutputPath`, its old DLL stays, and no later build replaces it. We answered from it without a word: `Lib.value` was an `int` to us and a `string` to the compiler.

## Why I cut it down

The wide version claimed that a list of 78 properties, worked out from the SDKs, is everything that can move a build. That had the same flaw as #2278. Three real builds showed it, each with the `RuntimeIdentifier` in a file of its own:

- `Directory.Build.props` imports the file if `'$(Configuration)' != 'Debug'`;
- it does so in an `ImportGroup` with the condition `'$(Platform)' == ''`;
- it does so by a property of its own that depends on `Configuration`.

An ordinary build starts without a configuration and imports it. We evaluate with `Debug` and `AnyCPU`, and skip it. All three still give a wrong answer, and are now written down as not claimed.

## What we do now

If Lib, or a file of its own that it imports, writes any of **seven settings**, we don't read a DLL that we find in the ordinary folder. The value and any condition don't matter. Lib then counts as not built, and the user gets the message that we already have for that.

| Setting | Why it's here |
|---|---|
| `OutputPath`, `RuntimeIdentifier`, `BaseOutputPath` | real projects write them (19, 19 and 3 of the 74 F# projects in the compiler's repository), and the issue names the first two |
| `OutDir`, `ArtifactsPath`, `UseArtifactsOutput`, `AppendTargetFrameworkToOutputPath` | the SDK documents them for this; I found none in the projects that I have |

`borzoi-msbuild` isn't touched any more. `main` already records which files write which properties, so the rule is a list and one line in `workspace.rs`. The register test, the 78 properties with their reasons, and the rules for values, the environment, globals and workloads are gone. **883 added lines are now 327.**

## What it doesn't claim

Written beside the rule, on `may_build_elsewhere`:

- other properties that can move the output, such as `Platform`, `Configuration`, `SelfContained` or `SkipCopyBuildProduct`, and names that are worked out or written with escapes;
- a file that we skip because of our own `Configuration` or `Platform`, as above;
- the environment, the command line, `Directory.Build.rsp`, and what App asks for;
- a target that copies, moves or deletes the DLL.

The wide version got the first and third of these right, other than `Directory.Build.rsp` and the command line. They're wrong again, as on `main`. None of the real projects that I searched writes one of those properties in a way that moves its build.

## How we know

- **`outputs_elsewhere`:** 15 settings, each with two real builds of Lib (SDK 10.0.401). The first is ordinary. The second has the setting, and turns `Lib.value` into a string. In 11, the build goes elsewhere, and we must say that Lib isn't built. In 4, it replaces the first, and we must answer from it.
- **Undo check:** with the list switched off, all 11 fail: we say `int`. Each of the seven settings has a row in which it's the only one, so none can be dropped unnoticed.

## Cost

It costs something only where a DLL is in the ordinary folder. Then these lose their answers needlessly:

- `OutputPath` written only for `Release`, or as `bin\Debug\`, as old templates do;
- `RuntimeIdentifier` under a condition that doesn't hold here (another system, CI, publishing);
- a setting written with the SDK's own default, such as `UseArtifactsOutput=false`. The wide version allowed those, and I've seen none in a real project.

In the F# compiler's repository, 33 of 74 projects write one of these. That repository really does build into `artifacts/bin`, so most of that is right.

## Follow-ups

- **The DLL's name has the same weakness.** If `Directory.Build.props` sets `TargetName` under a condition on `Configuration`, a real build writes `Other.dll`, and we read an old `Lib.dll`.
- **Our guess of `Debug` and `AnyCPU` is behind most of these,** here and in #2278. An evaluation that starts without them, as an ordinary build does, would settle them together. I haven't looked at what that costs.

## Checks

**On this commit, built from its own source:** `cargo fmt --check`, workspace clippy, featureless clippy and strict docs of `borzoi`, the hostile library's tests, which check `boundaries.tsv`, and all 1,274 unit tests of `borzoi`. Then 38 of its integration tests: the 15 real settings, every comparison of references with a real build, and the web projects end to end. All passed.

It merges cleanly with `main` at `b631b496e`, and with `claude/leave-out-other-builds-2278`.

**Left to CI:** the other integration tests of `borzoi`, its sweeps, and `project-corpus-gate.sh`. Other SDKs than 10.0.401 had no real builds.

**No fresh subagent saw this version,** to save quota. One broke the wide version's first draft, and what it found beyond these settings is now on the "doesn't claim" list.
