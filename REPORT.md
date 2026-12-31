# `target-compile`: a `Compile` item that a project's own target adds

**This is a known limit, so I left it alone.** There's no code branch: `claude/compile-items-from-targets` was not made.

## Where the repository already says so

- `crates/msbuild/src/lib.rs`, on `ParsedProject::items_uncertain`, the flag that says whether the file list can be trusted: "Two limits matter even when this flag is false. … targets can change the list at build time. In particular, the list can omit generated files such as `AssemblyInfo.fs`."
- The same file, on `project_references_uncertain`: "Deliberately out of contract: `<Target>`-time item mutation. … whether a target runs is a build-graph question no static evaluator can settle, and the same boundary already applies to Compile items from targets."
- `docs/completed/fsproj-parser-plan.md`: "generated target-time additions remain intentionally out of scope."
- `docs/source-generation-manifest-plan.md`: "**borzoi's language server evaluates a project without running its targets.** So it does not see a `Compile` item that a target adds during the build."

So being certain of the list means being certain of what MSBuild's evaluation gives, not of what a build hands the compiler.

## Why a small fix wouldn't do

We can't simply refuse a project whose build has a target that adds to `Compile`, because every project has one: the SDK writes `AssemblyInfo.fs` and the target framework's attribute file that way. A rule would have to tell those apart from a target that matters, and so read the target's conditions and what makes it run. That's the thing the comment above rules out.

## How often it comes up

None of the 37 `.fsproj`, `.props` and `.targets` files in the checkouts I had (the project corpus and the Myriad example) writes a target of its own. I didn't look at targets which come from packages.

## Issues that already cover the ground

- #1785: whether an opt-in mode should read a project's compile inputs from the real `Fsc` invocation. That would remove this limit, and #1785 is waiting for #1482.
- #1003: a `Compile` file that a target writes and the project lists. That one is refused today, not answered wrongly.

I don't suggest a new issue. If anything is worth adding, it's a line on #1785 saying that this limit is one of the things it would remove.

## Not checked

I didn't build a project to show a wrong answer. The documents above say that it can happen, and I took them at their word.
