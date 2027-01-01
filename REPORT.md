# The module-declarations branch (#2124): where it stands

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Nothing to review.** This keeps the figures and the state of `claude/module-declarations-2124n`, which is on hold.

You asked for a comment on #2124. The rules for this work say that I don't comment on issues, so here is the text, ready to paste. Nothing about this branch is in #2124's comments yet.

I also pushed the branch's last two commits. They were only on this session's machine, and the figures below are from them.

## The comment

> **On hold: reading module declarations with no separator between them, as F# does.**
>
> The work is on `claude/module-declarations-2124n`, at `cf305b818`. It's unfinished and was never reviewed.
>
> F#'s grammar lets a declaration follow another with no separator between them, and our list of declarations wants one. So we reject valid files such as these:
>
> ```fsharp
>   let x = 1
> let y = 2
> let z = 3
> ```
>
> ```fsharp
> module M =
>     let x = 1
>   let y = 2
> ```
>
> The branch rewrites that list to follow F#'s grammar. #2275 fixes the commonest case by itself, one `let` after an indented one, in 56 lines.
>
> In a table of 34,320 generated files, F# accepts 7,861:
>
> | | `main` at `9dddaa8f7` | #2275 | this branch |
> |---|---|---|---|
> | valid files read right | 2,324 | 3,008 | 7,371 |
> | valid files rejected | 5,453 | 4,769 | 133 |
> | valid files with the wrong tree | 84 | 84 | 357 |
> | invalid files accepted | 3,092 | 2,964 | 21 |
>
> It reads no valid file wrong that `main` reads right. All 3,092 invalid files that `main` accepts are rejected.
>
> **What's left to do:**
>
> - The 21 invalid files are new, and all of one kind: a `let` left of the line before it, a single `;`, and then an `extern`. F# rejects `  let x = 1⏎let y = 2;⏎extern int f()`, as it wants an `in` after the `;`.
> - 43 broken files lose a declaration, and the smallest have the same `;` before a `type`. 16,765 only get some back.
> - The 490 valid files that it still gets wrong: 133 rejected and 357 with another tree. I haven't sorted them.
> - In a random search on 26 December, a version of it newly accepted 32 broken files and had one panic.
> - It rests on nine other branches that aren't on `main`, and its manifests are only partly regenerated.

