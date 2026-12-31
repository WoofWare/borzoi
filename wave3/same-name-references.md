# Two referenced DLLs with one simple name

**#1852**, branch `claude/first-reference-wins-1852`, report `1852`. F# binds a simple name to the first DLL of that name in the reference list. We keep the highest version. An older note of ours says the opposite ("fsc unifies references of one name and key to the highest version"), so find out which holds when, by running `fsc` itself and a real `dotnet build`: the order of the list, versions, public key tokens, a facade against an implementation, and references that MSBuild has already resolved to one version before `fsc` sees them (`ResolveAssemblyReferences`). What our server is given is the outcome of a build, so say which of these cases can reach it at all. Then make our reading the same as F#'s, or decline.

**#1530** (nothing grades this against the compiler) is the test that you need, so do it as part of this.

Then **#1851 is on hold**, so don't touch it; go on to **#1886**, branch `claude/overloads-by-signature-1886`, report `1886`: the whole-project comparison names an assembly member by its full name only, so a wrong overload passes. If making it stricter shows wrong answers, pin them, and list them in the report.
