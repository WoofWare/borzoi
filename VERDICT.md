**Verdict: narrow it before another codex round.** F# processes all member heads before any body (`CheckDeclarations.fs`, Phase2A). One thrown error there loses the whole extension. The change lists known stops, so the list stays open. All of this comes from reading; I ran nothing.

By my reading, three more stops still get through:
- An optional parameter before a required one: `member _.M(?a, b)` (`ValidateOptArgOrder`).
- `[<CLIEvent>]` on a method (`BadEventTransformation`).
- Probably an argument annotated twice: `((x: int): string)`.

**Recommended criterion.** Walk a lone, non-`rec` extension only if every child node of its header and member heads is on a short allowed list, and any unlisted node declines. The type must also be either a project type declared in a container enclosing the extension, or a library type sitting directly in a namespace.

Allowed syntax:
- **Header:** a dotted name, plus optional distinct plain `'a` parameters.
- **Member:** `member x.Name`, `member _.Name` or `static member Name`, optionally `inline` or with one access modifier. No attributes, type parameters or accessors.
- **Arguments:** `()`, or names and `_`, each annotated at most once; optional ones last.
- **Return type:** any.

**Goes**
- `may_see`, with its prescan tables (about 66 lines) and use in `types.rs` (about 40). If the extension's own module declares the name, decline; main's intrinsic path stays.
- `open`s as evidence for project types.
- Accessors.

**Stays**
- The "exactly one type" rule, `only_extended_types` and the byref check.
- The parse-error, group and `rec` guards.
- For libraries, also require any opened prefix to be a namespace (`has_namespace`).

I'd guess 200 added source lines instead of 370.

**What users lose**
- Of the 484 answers gained in F#'s own source, I estimate 320 go and 160 stay. All the losses I found are in FSharp.Core's `tasks.fs`, from constrained member type parameters. Any fix for round 3's second finding that doesn't check constraints loses most of them.
- None of the 484 is in an accessor.
- WoofWare.Incremental's `InternalObserverInvariant.fs`, the bulk of the gate's gain, fits the rule.
- Project types reached only by `open`, and generic types of the same module, get nothing. That cost is unknown: **measure DiffSharp first**, since it's most of the issue.

**Other signals**
- Declining on any error of ours already happens for parse errors. These stops are type errors, which we don't detect.
- The resolver's own answer for the header isn't enough: the report says it follows `open`s that F# rejects.

**Test.** Generate headers and heads from the CST's child slots: each optional slot empty or filled, each argument shape, as first and second member. Assert that wherever we look, F# has uses for the first member. A new slot must fail the test until it's classified. Add rows for the three stops above. Keep the existing target grid.

**Could each finding still happen?**

| Finding | Still possible? |
|---|---|
| R2 header constraint | No |
| R2 unreachable `open` | No: project types no longer use `open`s |
| R2 byref hiding a type | No: exactly one candidate |
| R2 ungraded names (test) | Already fixed: names come from F#'s uses |
| R3 trailing constraint | No: unlisted node |
| R3 member constraint | No: no member type parameters |
| R3 implicit assembly opens | No: enclosing containers only |
| R3 implicit constructor | No: unlisted node |

**Limits**
- This covers stops before the bodies. Errors inside a body are a separate matter, as for ordinary types.
- Ordinary classes use the same F# routine, and we always walk them. So a badly constrained second member probably gives wrong answers on `main` too. That deserves its own issue, not a fix here.

I removed the temporary refs.
