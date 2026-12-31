# Find-references across projects: a design

**#175.** At present find-references searches one project. For somebody who changes a public function in a solution of several projects, that's the most useful answer that we don't give. Write a design that the owner can decide on. No product code.

Branch `claude/cross-project-references-design-175` (one document, `docs/cross-project-references-plan.md`), report `175` (a page: the recommendation, the main figures, and the questions for the owner).

Work out, with evidence:
1. **What answer is honest.** We must never leave a use out silently. When can we say that a list is complete, and what do we say when we can't (a project that isn't restored, not built, not loaded, C# projects, scripts, several frameworks, `InternalsVisibleTo`)? Issues #1474, #2208 and #2225 have the same question within one project: read them.
2. **How a symbol is known in another project.** The other project sees the DLL, or its source once references are read from source (#1001 and what follows it). Which key names the same symbol in both: values, members with overloads, types by arity, union cases, fields, active patterns, `[<CompiledName>]`, signature files? Where is no key safe, so that we decline?
3. **Which projects to search,** and how we find them: `docs/` and issues #103 and #104 on which project owns a file.
4. **What it costs.** Measure on a real solution with at least ten F# projects: how long it takes to load, resolve and search every project that references one, cold and warm, and the memory. A small throwaway prototype is fine for this.
5. **The steps,** each small enough to review alone and each useful by itself, with the test that would hold it to F# (F#'s own cross-project uses, `FSharpCheckProjectResults.GetUsesOfSymbolInFile` over several projects).

Have one fresh subagent attack the design before you hand it in. Say what you don't know.
