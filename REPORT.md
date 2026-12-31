# #175: a design for find-references across projects

**Commit:** `6be0bca6b` on `claude/cross-project-references-design-175`, on top of `9dddaa8f2` (the newest `origin/main`). It adds one document, `docs/cross-project-references-plan.md`, and no code. The evidence is on `claude/cloud-report/175-measured`.

## The recommendation

- **Give a list only when it's complete** across every F# project under the opened folders. Otherwise answer with an error that names the projects we couldn't settle and carries the uses we did find. Today we leave other projects out and say nothing.
- **Know a symbol by the place that declares it, and its name.** F# joins projects this way itself, and gave the same answers with the library as source and as a DLL. So we needn't wait for references from source.
- **Rule projects out by text first,** then search the rest one at a time.
- **Seven steps.** The first only stops the silence: it adds no new uses, but a list then means what it says.

**The gain is limited at first.** The resolver is the limit, and not the keys: for about one symbol in four could we list every outside use and know it.

## The main figures

**Accuracy** (`WoofWare.PawPrint.Domain`, whose symbols other projects use 16,844 times):

| | Symbols |
|---|---|
| Used from other projects | 762 |
| Every outside use found, and we'd know it | 211 (28%) |
| Every outside use found, but we'd still give an error | 48 |
| Some use missed, and the rule catches it | 499 |
| Some use missed, and nothing would say so | 0 |
| Found, but our assembly reader has no place for the key | 4 |

- All 7,112 places that we resolved to a type, module or function had F#'s declaring place. The 2,494 union cases had F#'s name.
- In the small libraries, the key gave F#'s exact list for 145 of 158 symbols. The other 13 fall into three kinds, each with a rule in the document.
- The 0 is weaker than it looks: every use in PawPrint writes the symbol's own name.

**Cost:**

| | PawPrint (9 F# projects) | The F# compiler (18) |
|---|---|---|
| Projects that depend on the library | 5 | 14 |
| First question | about 6 s | about 47 s |
| Same question again | 0.06 s | 0.04 s |
| Memory, everything kept | 2.5 GB | 11.7 GB |
| Peak, each project dropped after its search | 1.1 GB | 4.0 GB |

About 29 of the 47 seconds go on reading the same 24 MB DLL once for each project. That share is worked out from one timed read, not measured.

**The F# compiler's column uses project files that I made** from MSBuild's own compiler arguments, plus the repository's six samples. The server can't load the real ones: it's unsure of the references of 38 of the repository's 74 projects.

## Questions for the owner

1. **Is an error that carries the uses right for an incomplete list?** I'd say yes.
2. **Should step 1 go in before we can search other projects?** It turns about four in five of the lists for PawPrint.Domain's outward functions, types and union cases into errors, and gives one for its fields and members too. 93% of those four in five really are incomplete today. I'd put it in at once.
3. **Should a C# project or a script that only mentions the name block the list?** I'd start with yes.
4. **May we leave out files that a package's targets add during a build?** I'd say yes, and document it.
5. **How long may the first question take, and how much memory may it use?**

## What the reviewer found

A fresh subagent attacked the draft and ran its cases through F#. It found ten ways to give a false list. I reran three of them against F# (other spellings, the stale DLL and the linked file), and four project files through our evaluator. All of those held. The rest I took from its report.

- **The cause:** the draft listed what to refuse. The document now lists what has to be proved, and everything else is an error.
- **Uses that don't write the name:** `5Q` for a `NumericLiteralQ` module, `-."x"` for `(~-.)`, a constructor through an alias.
- **Projects taken as unable to reach the library:** a `<Reference>` with a `HintPath`, or a package.
- **Stale DLLs:** one that isn't the library's can hide a use of the library.
- **Linked files:** I had written that F# sees two symbols. It sees one, so a `private` symbol can be used from another project.

It checked the document's other figures against the logs, apart from the time and memory for reading one DLL, and found no mistake. I haven't had the rewritten version attacked again.

## Checks

- `cargo fmt --check` and `git diff --check`: pass.
- Clippy, the tests, the sweeps and the whole-project gate: not run, since only a document changes.

## What I didn't check

- **Accuracy on a second solution.** F# reported errors in most of the F# compiler's projects under our oracle, and refused its two largest test projects. It also reported 124 errors in PawPrint's test project.
- **A real project with several frameworks,** `#line`, type providers, rewritten paths, unsaved buffers, or two projects with one assembly name.
- **The size of the index** that the design keeps, and the cost of proving DLLs current.
- **What clients show** for an error.
- macOS and Windows.

## Follow-ups worth an issue

1. **A `<Reference>` with a `HintPath` is ignored, and the server is certain that the project has no references.** I found no open issue for it. It may give wrong answers in one project today, but I only checked the evaluation, not an answer.
2. **Each project reads its references' DLLs for itself.** Sharing them (step 2) would help hover and go-to-definition too.
3. **A project whose own target adds a `Compile` file is taken as certain of its files.** The code's comments say that targets are out of its scope, so this may be known.

The brief named `FSharpCheckProjectResults.GetUsesOfSymbolInFile`. That method is on `FSharpCheckFileResults`; the one for a whole project is `GetUsesOfSymbol`, which the test uses.
