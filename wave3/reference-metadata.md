# Project references that ask for another build

`crates/msbuild` and `crates/lsp`, one branch each:

1. **#2113**, branch `claude/whitespace-metadata-2113`, report `2113`: item metadata in a child element that holds only whitespace.
2. **#2278**, points 2 and 3 (point 1 is done), branch `claude/reference-asks-for-a-build-2278`, report `2278`. Declining is good enough. Derive the full list of what can make MSBuild build a reference differently from `Microsoft.Common.CurrentVersion.targets` and the SDK's targets, and say in the test how you know that it's complete.
3. **#2160**, branch `claude/two-references-to-one-project-2160`, report `2160`: two references to one project are added up, where NuGet goes by one of them.

Ask real MSBuild and a real `dotnet build` for every row (skills `msbuild-condition-oracle` and `msbuild-trust-audit` say how). Projects that MSBuild or NuGet rejects are out of scope.
