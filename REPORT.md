# A `with` under a record's field

Branch `claude/members-after-a-record`, one commit, `84fa912ff`, on `main` at `870379e66`. It needs neither of my other branches.

**Ready for round 2.** Both findings of Codex's round 1 are fixed (see below).

**Fixed.** F# accepts this, and so do we now:

```fsharp
type Rrrr = {
    Q : int }
    with member x.P = 1
```

## The cause

Our token stream is F#'s. The filter gives a line at the body's own column a separator, and the `with` then closes the
body, so the parser meets `OBLOCKSEP OBLOCKEND With`. F#'s grammar has a place for that separator, with or without a
member after it:

```text
OBLOCKBEGIN tyconDefnRhs opt_OBLOCKSEP classDefnMembers opt_classDefn oblockend opt_classDefn
```

We took one only after `class … end` and its like. We now take it after every body that the grammar lets a member
follow.

## The claim

1. A separator may stand right before the end of a type's body, in `.fs` and `.fsi` files.
2. An `open`, `exception`, `extern` or `#` on the line that closes the body may then follow the type with no separator of its own. A `let` or `use` there is
   still rejected, as on `main` (#2118). So is a `type` or `module`: F# rejects it there, as left of its `begin` or as nested in the type.
3. In a signature file, a member under `type T = A` is rejected, as F# does. We accepted it. The rule is the same one, and the
   `.fs` side had it.

The same fault hit other bodies whose last line has no separator of its own:

```fsharp
type T = (int
    * int)
with member x.P = 1
```

**Exception:** when the next token is a stray `)` or `}`, we leave the separator alone. Taking it there lost the declarations
after it, in code F# rejects.

## How I know

| set | sources | result |
|---|---|---|
| New grid: 33 bodies, then 26 kinds of follower at 9 columns, in `.fs` files | 29,832 | none newly accepted, and none that `main` reads right is now wrong. Those that still differ are in the manifest |
| The same in signature files, with 18 kinds of follower | 20,328 | every cell agrees with F# |
| Random type bodies with what may follow, not in the repository | 60,000 `.fs`, 40,000 `.fsi` | valid files: 83 more read right, none worse. Two broken ones are newly accepted |
| A wider set, not in the repository | 43,134, of which 32,210 valid | valid files misread: 703 on `main`, 207 now; nothing worse, broken files included |
| Fresh random edits and programs, not in the repository | 70,000 | no valid file changes. Broken: 12 closer to F#, 1 further |

The 207 left are other faults, all on `main` too. The random edits and programs rarely reach this shape, so the grid and the type bodies are the better evidence.

The two newly accepted have a member straight after a property's accessors, and an `and` after a `with` that hasn't ended. `main` accepts both after a body on one line, and `2242` rejects both.

**The search for a hidden check,** as you asked on `2242`. I took the valid files of both grids and of the random type bodies, and broke each in one place: a line swapped for
another kind, another body, or a token deleted.

| | broken programs | `main` accepts, we don't | newly accepted | valid, and now right |
|---|---|---|---|---|
| `.fs` | 59,110 | 8 | 1 | 168 |
| `.fsi` | 39,555 | 16 | 0 | 143 |

The one has a line left of the contents of the file's own module, which is #2293. No valid file is worse.

**The one broken file that's further:** a bare `module` in a type's body, and then an attributed `let`, which we lose.

## What the subagent found

It tried about 68,000 `.fs` sources and found no valid file worse than on `main`. It found two regressions in my first version, both
**fixed**: signature files whose type body is one token but not a name, and the stray closer above.

## What Codex found in round 1

1. **`type T = (int`, `* int)`, then an indented `extern` or `#r`: fixed.** That line closes the body and gets the body's separator, so it has none of its own. We
   took both layout tokens and didn't tell the module's loop. The type's parser now says when a definition may follow it (`open`,
   `exception`, `extern` or `#`, with or without attributes). I first let a `type` or `module` follow too, and the grid found ten broken files that we'd newly accept. The grid has every way that a declaration can start, from `begins_module_decl`, and `#`
   and an expression.
2. **The message: fixed.** It's "unexpected `member`", on that word. A test holds the place for `member`, `val`, `static` and `inherit`.

## Moved manifests

- `nested_module_scope`, which is broken code: 48 lines go. 18 change from "in A, ours in M" to "ours in O": the declaration is kept, as before, but in another
  wrong module. None is new.
- `composed_pairs` loses 29 lines and `composed_programs` two. None is new.
- `type_body` is new, with its base file, and so is its row in `tools/cst-grid-base.sh`.

## Checks

| check | result |
|---|---|
| format; clippy of `borzoi-cst` and `borzoi-oracle-harness`, and of `borzoi-cst`'s library alone; docs both ways | pass |
| `borzoi-cst`: 1,387 unit tests | pass |
| `borzoi-cst`: integration tests, without the print round trip, wire format and generator | 3,791 pass, none fail |
| recovery sweeps, `parser_corpus`, `parser_corpus_diff`, `decl_sequence_grid`'s, the corpus print round trip | pass |

**Each part is needed.** I undid five parts one at a time, and the new grid's tests failed every time: the separator in `.fs` files, in `.fsi` files, the member after a lone name
in a signature, the definition after a closed body, and the stray closer.

**The random type bodies would have caught round 1's finding.** With that fix taken out, three valid files go from read to rejected, and four more stay rejected.

## Overlaps

- **`2242`:** neither needs the other. Both take lines out of `composed_pairs`, `composed_programs` and `nested_module_scope`, so whichever lands second has to make those again.
- **`member-right`:** it too changes what `parse_type_defn` returns, to let a definition follow any type. I expect part 2 of the claim isn't needed on top of it, and that its function can go, but I haven't tried.

**Left to CI:** `sema`'s tests and sweeps, the language server's tests, and the whole-project gate. I ran none of them on this branch.

## Not checked

- macOS.
- The wider set and the random edits and programs, on the final version. They ran on an earlier one. The grids, the type bodies and the search ran on this one's code.
- The ordinary (not swept) tests of the print round trip, wire format and generator, on this branch.

## The issue for the four follow-ups

Neither #2118 nor the issue for 6040 fits them. I don't open issues, so here is the text:

> **cst: four small differences in what follows a type's body**
>
> Found while working on a `with` under a record's field. `main` has all four.
>
> 1. **Valid code, rejected.** An empty `with end` after a delegate:
>    ```fsharp
>    type D = delegate of int -> int with end
>    ```
> 2. **Broken code, a declaration lost.** After a `}` left of the type's own column, inside a module, we lose the next declaration (`y`):
>    ```fsharp
>    module M =
>        type R = {
>            Q : int
>      }
>        let y = 1
>    ```
> 3. **Broken code, accepted.** F# takes no struct tuple as a whole abbreviation: `type T = struct (int * int)`.
> 4. **Broken code, accepted.** A `with` below a `val` in a signature file, and right of it:
>    ```fsharp
>    val X : int
>        with member P : int
>    ```
>
> **Done when** we agree with F# on each. The first, second and third fit in `parser_diff_type_body_with_grid`.
