# #2465, first half: the web SDK's `<Compile Remove="wwwroot\**" />`

- **Branch:** `claude/web-sdk-compile-remove-2465`, one commit, `6c3ab8cd5`, on `origin/main` `066dfe007`.
- **Status:** pushed, ready for Codex's third round.
- This replaces the version that Codex reviewed. It does only what you asked for after round 1.
- The second half (library names) is `claude/item-definition-defaults-2465`, report `web-references`. It sits on top of this branch.

## What we do now

**A `Remove` of `Compile`, `CompileBefore` or `CompileAfter` that comes before the first item of all three types does nothing**, whatever it names and whatever its condition. In every other case the list is uncertain, as on `main`.

It's one short function (`removes_from_no_compile_items`) and two calls to it. Everything that worked out *what* a `Remove` takes away is gone, so all six of Codex's findings go with it. The first one shows why that's right: MSBuild lets a later `Remove` change how an earlier wildcard is expanded, so nobody can match it up afterwards.

**One thing is stricter than you wrote:** I ask that there be no item of *any* of the three types, not just of the one that's removed. It needs no new state that way.

## How the evaluator knows that the list is empty

It looks at whether it has captured any Compile item so far, in document order through all imports. If it has captured none, there are two possibilities:

1. **There is none.** Then the `Remove` does nothing in MSBuild either.
2. **It missed one. Then the list is already uncertain, or will be, and stays so.** `items_uncertain` is only ever set, never cleared. It's set by an `Include` or a condition on it that we can't decide, a group's condition, an undecided `<Choose>`, an import that we skip, can't read or can't decide, and an SDK that we can't find. Passing over a `Remove` can't make such a list certain.

An `Update` adds no item, so it doesn't matter here. A `Remove` with anything beside its `Condition`, such as `MatchOnMetadata`, isn't covered.

I had a check for `items_uncertain` in the function first. Point 2 makes it redundant, and no test could tell whether it was there, so I took it out.

## How the tests show it

- **`fsproj_web_sdk_compile_diff`:** the same 25 projects on six SDKs, evaluated by each SDK's own MSBuild. **6 are exact, 19 uncertain, none wrong, the same on every SDK.** Each one's outcome is pinned both ways. (It was 22 and 3 before, and 2 and 23 on `main`.) The 6 are every case with no `Remove` after an item: two web projects, one Razor, one Blazor and two plain ones, most of them listing a file under `wwwroot`. The 19 add a file in `Directory.Build.props`, or have a `Remove` of their own.
- **The same file checks** that `wwwroot\**` and `@(_WebToolingArtifacts)` are the only `Remove`s of Compile items in any of the SDKs outside a target. **Codex's second round found that it skipped two F# files per SDK**, whose names end in `.Targets` with a capital. It reads them now, and the answer is the same: `Microsoft.FSharp.Targets` does have such a `Remove`, but in a target. The test now fails if a file can't be read or parsed, if one of four files that matter isn't among them, or if the number of files changes. The numbers (251, 252, 255, 252, 232 and 244) agree with a separate count by `find`. A new SDK in the devshell needs a new number.
- **`compile_remove_diff`:** 13 things that can come before a `Remove`, 26 things it can name (Codex's `%2a`, `%2573`, `sub:a.fs` and `a.fs...` among them) and three conditions, 1,053 cases on each of four SDKs. With nothing before it, we give MSBuild's list each time. With an item or a possible item before it, we're unsure, unless we can see that the `Remove` doesn't run.
- **Unit tests** for what may hide an item: undecided conditions, groups and `<Choose>`, wildcards, lists that we can't read, and missing or undecided imports.
- Both new files have a row in `boundaries.tsv`, "not applicable": what a `Remove` names can't reach another answer.
- **Undo checks:** seven, each caught.

## Real projects that this loses

**I know of none by name, but one pattern is plausible:** a repository whose `Directory.Build.props` adds a shared file to every project (`<Compile Include="…/SharedAssemblyInfo.fs" />`). Its web projects stay uncertain, as on `main`. Its console projects are fine, as the plain SDK has no `Remove`. I couldn't measure how common that is: no web project in F# is within this session's reach apart from the templates, and those are plain.

Packages don't seem to do it. Of the 73 build files in the devshell's packages, only `Microsoft.NET.Test.Sdk` adds a Compile item, and that's in its targets, after the web SDK's `Remove`.

If it turns up, the cheap next step is a list of literal files only, and `Remove="wwwroot\**"` only.

## Checks

**On `9d5c3fcde`, which differs only in that test file:** `cargo fmt --check`, workspace clippy, `borzoi-msbuild`'s featureless clippy, **every test of `borzoi-msbuild`** (1,685 unit, 466 integration, 15 documentation), all 1,263 unit tests of `borzoi`, and the 90 tests of the hostile library, which check `boundaries.tsv`. All passed. No manifest moves.

**On this commit:** `cargo fmt --check`, clippy on all of `borzoi-msbuild`, and both tests of the file that changed. All passed.

**Left to CI:** `borzoi`'s integration tests, the ignored corpus sweeps, `project-corpus-gate.sh` and strict docs. `main` has three commits since `066dfe007`, about the parser and name resolution; I haven't rebased onto them.
