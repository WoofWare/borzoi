# Give no answer where an extension may decide between two types (#2498)

**The commit:** `b28df69` on `claude/older-type-with-the-path-2498`, on top of `main` at 3bdc51a.

**The 5 wrong `HtmlDocument`s go, and no right answer goes with them:** over the 26 projects there are 289,283 right ones with and without the change, and 145 wrong ones where there were 150. Measured on `main` at e0bbff8, by names, with the study's harness.

## PR text

TITLE: Give no answer where an extension may decide between two types (#2498)

```fsharp
open Older                  // has type D, and an extension member D.Parse
open Newer                  // has another type D
let a = D.Parse "x"         // F#: Older.D. We said Newer.D.
```

If libraries have two types of one name, F# tries them in turn, and takes the first that has the next name of the path. It may have that by an extension member.

An F# library's signature says which type each extension extends, and we read that now. We give no answer for a type in a path if an extension of the next name extends **another type of that name**, or a type above it, or if we can't tell. There's no order in this: it doesn't ask which type F# tries first, or which ones are in scope.

**Over 26 projects, 5 wrong answers go and no right one does.** The 5 are `HtmlDocument`s in FSharp.Data's tests.

Abbreviations that aren't public aren't in the projection that we resolve names with, but F# can take one if the library lets the project see it. So the index of what a library declares now says which names have a type that the projection lacks, and those get no answer there either.

Also, working out whether F# rejects the use of a type for an attribute on something around it was quadratic in the length of a path of nested types. That's done once per environment now.

**It doesn't cover**

- a type of the project against a library's type,
- a path in a type or a pattern,
- two types that each have the next name by a member of their own. We get some of those wrong, as before, and the grid's manifest lists them.

## After Codex's round 2

1. **Types that the projection lacks (P1).** We looked for other types of the name among the projected ones only.
   - **What's missing:** I compared the projection of 7,844 library files with the index of what each declares. Of F#'s types it lacks abbreviations that aren't public, and nothing else. Of .NET's it lacks `<Module>`, and 6 types in WebSharper's `<StartupCode$…>` namespaces, which source doesn't use.
   - **Now** the index compares the two for each library and keeps the names that the projection lacks. If the path's name is one of them, and there's an extension of the next name, there's no answer. That also covers a type that the reader drops because it can't read it.
   - **Type providers** may have types that no index lists. `ExistenceIndex::may_have_unlisted_types` says so (#2603), and then every name counts as missing. None of the 26 projects references one, so I measured an upper bound, as if all did: 66 right answers would go in the 25 projects other than FSharp.Data's own tests, out of about 270,000, and 356 in those tests. A provider's type could only matter here if it has the name of a library's type and inherits from an extended one, which is rare. If you find the price too high for that, it's one `||` in `a_type_may_be_unprojected`.
   - **Past a library whose index we couldn't read,** we still go by its projection, as elsewhere (#2460).
2. **Long paths (P2).** The check goes through the path's records once.
   - **`walk_cost_scaling` has three new shapes** with a library: one path through N nested types, N types with an extension each, and N extensions of different names.
   - **The first one found an older quadratic cost,** outside this change. Recording an answer asks whether F# rejects the use for an attribute, and that went through all types around it each time. I fixed that as well: the new shape would fail on it.
   - **How I ran them:** these tests count instructions, which works on macOS only. Here I used the time that the threads ran, in a copy that I didn't commit. For 8 times the length, the three grow 7-fold, 8-fold and 8-fold. Without the older cost's fix, the path grew 20-fold. Please let them run once on a Mac.
3. **Rivals first (P2).** It asks first whether there's another type of the name, or one that the projection lacks. What the extensions of a name extend is worked out once per environment, and so is the answer for each pair of names.
4. **The grid excuses only what the manifest has (P2):** the answers for `H` and for `Leaf`. That showed two others that it had let through, where F# rejects the line and says nothing, and we name the module that the path names. The test now checks that it's that very module.

**72 new lines in the grid** have an internal abbreviation in a library that lets the probe's project see its internals. None of them has a wrong answer, and no old line moved.

## After Codex's round 1

All four findings were about which type F# tries first. I've dropped the order, as you said, but with a more exact question than "any extension of that name", because that one costs too much. Over the 26 projects, on the study's older `main`, each of these takes away the same 5 wrong answers:

| no answer if more than one type has the name, and… | right answers lost |
|---|---|
| a library has any static extension of the next name (your rule) | 430 |
| another type may have the next name, by a member or by an extension | 258 |
| **an extension of the next name is of another type of that name** (this one) | 12 |

- **Those 12 are all in B2R2,** and come from a signature that we couldn't read before #2540.
- **How we know the type:** F# stores it in the signature for every extension, and our reader decoded it and dropped it. The test that compares our index with F#'s own reading of a signature compares this as well now.
- **It asks once,** on the common result of both ways to an answer, and for every name in the path and not only the first.
- **I didn't need #1981's lookup.** It would say which types are in scope, and this rule is cheap enough without that.

**The four programs are in the grid,** as new dimensions: the global namespace, a namespace and a module that the library opens by itself, an empty interface, an extension of a base class, an abbreviation, and a file with an unrelated `open type`. Paths with a namespace and with type arguments are new too.

## The grid

`two_library_types_grid`, 2,916 paths against F#. Every answer has to be F#'s exact declaration at the exact place.

**No answer is wrong where an extension decides.** 67 lines are pinned as wrong. In each, F# takes a type for a member of its own, and no extension matters. They were wrong before, and are three defects that deserve an issue:

1. **A module that a library opens by itself** (`[<assembly: AutoOpen("A.Box")>]`): we don't see its types in a path, and take another type of the name.
2. **The order:** of two types that both have the member, F# takes the one with fewer type parameters. We take the newer one. And types that a library opens by itself come before those of the file's own namespace for us, and after them for F#.
3. **An interface keeps the name,** whether it has the next name or not.

The second rule of the table would settle all three. With #1981's lookup of what a file has in scope, I expect it to cost about 12 right answers and not 258, as most of those are types that the file doesn't have open. No wrong answer in the 26 projects comes from them.

## Checks

| check | result |
|---|---|
| formatting, Clippy for the workspace, and for `borzoi-sema` and `borzoi-assembly` without features | pass |
| strict docs of those two crates, with and without features, and of the workspace | pass |
| all eight steps of `project-corpus-gate.sh` | pass, and no manifest moves |
| all tests of `borzoi-sema` | 2,376 pass, none fails |
| all tests of `borzoi-assembly`, `borzoi-oracle-harness` and `borzoi-syntax-wire` | pass |
| the tests of `borzoi-cst` that read `fcs-dump`'s source | pass |
| all tests of `borzoi` | 2,155 pass, none fails |
| the eight sweeps of `sema` and the five of `lsp` | pass |
| undoing 20 parts, one at a time | a test fails each time. I undid them before the last two rebases |

All of that is on `main` at 50fa1d7. The price over the 26 projects was measured a little earlier, before the lookup of a type by its path became exact, which changes no answer in any grid.

**After the last rebase, on 3bdc51a,** I ran again, all passing: formatting, Clippy, all the docs, the groups of tests that this change adds, moves or touches, and the gate's steps `corpus-diff-tests`, `resolution`, `xml-doc-source` and `existence-index`.

**Manifests that move,** apart from the new one:

- `companion_head_diff`: 24 lines lose our answer in code that F# rejects. The last version lost 48 right ones there, and this one loses none.
- `library_type_and_module_rooting_grid`: 4 lines lose a right answer. The other type has the extension and isn't in scope, and we don't ask about scope.
- `assembly_container_precedence_grid_unread`: 1 line loses a right answer. That library's signature can't be read, so it may have any extension.

**Not run:** the sweeps of the other crates, and codex.
