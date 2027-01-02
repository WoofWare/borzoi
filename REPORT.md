# Give no answer where an extension may decide between two types (#2498)

**The commit:** `70ca634` on `claude/older-type-with-the-path-2498`, on top of `main` at a86d0df.

**The 5 wrong `HtmlDocument`s go, and no right answer goes with them:** over the 26 projects there are 289,287 right ones with and without the change, and 145 wrong ones where there were 150. I measured that on `main` at 71dcd6d, by names, with the study's harness. One thing has changed in the product code since, and it only gives more answers: a library that opens a path which doesn't exist no longer counts as one that we couldn't read.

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

**It doesn't cover**

- a type of the project against a library's type,
- a path in a type or a pattern,
- two types that each have the next name by a member of their own. We get some of those wrong, as before, and the grid's manifest lists them.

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

`two_library_types_grid`, 2,844 paths against F#. Every answer has to be F#'s exact declaration at the exact place.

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
| all tests of `borzoi-sema` | 2,363 pass, none fails |
| all tests of `borzoi-assembly`, `borzoi-oracle-harness` and `borzoi-syntax-wire` | pass |
| the tests of `borzoi-cst` that read `fcs-dump`'s source | pass |
| all tests of `borzoi` | 2,154 pass, none fails |
| the eight sweeps of `sema` and the five of `lsp` | pass |
| undoing 20 parts, one at a time | a test fails each time |

All of that is on `main` at 0bd00bc.

**After the last rebase, on a86d0df,** I ran again, all passing: formatting, Clippy, all the docs, the groups of tests that this change adds, moves or touches, and the gate's steps `corpus-diff-tests`, `resolution`, `xml-doc-source` and `existence-index`.

**Manifests that move,** apart from the new one:

- `companion_head_diff`: 24 lines lose our answer in code that F# rejects. The last version lost 48 right ones there, and this one loses none.
- `library_type_and_module_rooting_grid`: 4 lines lose a right answer. The other type has the extension and isn't in scope, and we don't ask about scope.
- `assembly_container_precedence_grid_unread`: 1 line loses a right answer. That library's signature can't be read, so it may have any extension.

**Not run:** the sweeps of the other crates, and codex.
