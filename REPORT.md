# `hint-path`, finding 2: what the closure reaches

You asked me to tell you before I leave any property out. I can't message your session, so here it is.

The closure of the 36 properties, over both installed SDKs, has 166 names. The 36 themselves stay as they were: anything outside the SDK that defines one makes a project's references incomplete.

Of the other 130, I'd doubt 111 and leave out 19. They count only for a project that has a `<Reference>` of its own, so the long list costs nobody else anything.

**The 19 that I'd leave out,** because ordinary projects, test packages or a machine's environment set them:

- **What to build:** `TargetFramework`, `TargetFrameworks`, `OutputType`, `Configuration`, `Platform`, `PlatformTarget`
- **Where to put it:** `OutDir`, `OutputPath`, `BaseOutputPath`, `IntermediateOutputPath`, `BaseIntermediateOutputPath`, `ArtifactsPath`, `UseArtifactsOutput`, `AppendTargetFrameworkToOutputPath`
- **Set by test packages:** `IsTestProject`, `IsTestingPlatformApplication`, `AutoGenerateBindingRedirects`
- **Environment variables on Windows:** `PROCESSOR_ARCHITECTURE`, `TEMP`

`GenerateBindingRedirectsOutputType` was left out of the 36 already.

**Why I think it's safe.** For each of these 20, a test builds a project that sets it to an unusual value and has a hinted DLL. The compiler's list must be the one that we give. The same test works the closure out from the SDK's files, and fails if a name is in neither list, or in both.

**What they decide.** They reach the 36 through paths (`AssemblySearchPaths` can hold `OutDir`, but only if `AssemblySearchPath_UseOutDir` is on, and that one is doubted), the name of a cache file, the processor architecture, and whether to unify versions.

Among the 111 are a few that real projects do set, such as `RuntimeIdentifier`, `SelfContained` and `PublishTrimmed`. None of the projects that I could reach sets one and has a `<Reference>` that we'd answer for. I kept them doubted because I can't build them offline.

I'm going on with this unless you say otherwise.
