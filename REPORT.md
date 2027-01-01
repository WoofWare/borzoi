# #2279: the build question, round 2: what the closed rule would cost

- Branch `claude/ask-whether-the-build-is-current-2279` is unchanged at
  `f03cd2a`.
- **Verdict: I haven't built the closed rule.** You set the limit at about a
  third declining. On everything I can reach, it would decline **every**
  build. The reason is one common package (Nerdbank.GitVersioning), not
  anything the projects do themselves. The figures are below, for the
  independent reviewer.
- **One gap in the figures:** I can't reach a single real C# project that an
  F# project references. This session's GitHub access is limited to this
  repository, there is no `../fsharp` checkout, and no corpus F# project
  references a C# one. So the count is over what the rule sees in these
  builds, not over the population you asked about.

## The rule counted

"The question answers only if everything that ran, or was skipped, in every
project of the build comes from the SDK itself, and no project hands the SDK
a command to run."

## Figures

**Measured: real questions on the corpus F# projects that build offline
here** (6 of 24; the rest lack packages). Each was built, then asked, and
every target event was logged.
- **6 of 6 run package targets.** Nerdbank.GitVersioning's
  `GetBuildVersion`, `GenerateAssemblyNBGVVersionInfo` and six more run in
  every project, before the compile.
- 0 of 6 run a target of the project's own, or a pre- or post-build event,
  or an `Exec`.
- So under the closed rule, **6 of 6 decline**.

**Static: every project in the corpus** (24 F#, 1 C#). I read each project
file and the `Directory.Build.*` files above it, and checked the package
cache for `build`/`buildTransitive` targets.
- **25 of 25 import Nerdbank.GitVersioning,** including the corpus's one C#
  project (PawPrint's `CSharpExample`).
- Leaving Nerdbank aside:
  - 3 have a `<Target>` of their own (WoofWare.LiangHyphenation: a packing
    target, `BeforeTargets="_GetPackageFiles"`, and an empty override in
    `Directory.Build.targets`).
  - 6 reference `System.Text.Json` 9 or `Microsoft.Extensions.Logging.Abstractions`
    9. These and most of the `System.*`/`Microsoft.Extensions.*` packages
    since version 8 ship `buildTransitive/net8.0/*.targets`. Their targets
    are condition-gated and run nothing on SDK 8 or 10 (measured: no
    `TargetStarted` for them in the Domain and Logging builds). They count
    only if "skipped" includes a false condition. MSBuild reports that as a
    skip without a file, so the rule would need the target's file from the
    evaluation instead.
  - 14 reference packages that aren't in the cache, so I can't say. Among
    them are `Microsoft.NET.Test.Sdk`, `NUnit3TestAdapter` and `Myriad.Sdk`,
    which I believe ship build targets (not verified here).
- The corpus is two authors' repositories, and both use Nerdbank
  everywhere. It says little about C# projects in general. Your guess
  (analyzers, Source Link, coverage) points the same way, but I haven't
  measured it.

**In our own fixtures** (plain SDK projects): 0 non-SDK targets. The rule
would cost nothing there. Every decline would come from the project's own
additions, which is the design's intent.

## If it were built anyway: what it would and wouldn't still catch

This is for the reviewer.
- The closed rule does cover findings 1, 2, 3 and 6 as you describe: each
  needs a target or command of the project's own. Clause 4 (the walk over
  folders and times) would then catch nothing that the rule misses, as far
  as I can see, with two caveats I haven't tested:
  - **Property functions at evaluation time** run without a target. Most
    that write are refused by MSBuild, but I haven't checked which, if any,
    can create a file.
  - **An analyzer or source generator** of the project's or a package's
    runs inside the SDK's `Csc` task. The rule sees only the SDK's target.
    Generators don't write the project's sources unless
    `EmitCompilerGeneratedFiles` is on, and then they write under `obj`.
- Cost against safety: the entry-only form (the current clause 2, 0 of 6
  declines) plus clause 4 (0 of 6) is what is on the branch. The closed
  rule trades it for a rule that can't be wrong for these reasons, but on
  these figures it doesn't answer.
- **A narrower option the reviewer could weigh:** an allow-list of package
  targets, by package id and version, each held to the differential.
  Nerdbank alone would turn 6 of 6 into 0 of 6 here. It's a list of special
  cases, which the brief ruled out, so I haven't proposed it as the design.

## Findings 4 and 5

Not done yet, because they depend on which rule the review chooses.
- **4** is small either way: decline when an answered item's `FullPath`
  doesn't exist.
- **5**: remove the test's byte recording during the compile, and list a
  swap around the compile as not claimed.

I'll do both with whatever rule is chosen.

## Stopping here

Waiting for the independent review's answer on the design.
