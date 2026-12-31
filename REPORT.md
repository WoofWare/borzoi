# #2466: names inside the members of a type extension

Branch `claude/names-in-type-extensions-2466`, commit `a9fc530646430417a763916b6e68bd280689eac9`, on `main` at `ee4d0671a`.

## What it does

In `type System.Text.StringBuilder with member b.Twice (s: string) = ...`, no name in the member's body had an answer, not
even its own parameters. Now we look inside an extension if its header certainly names a type.

- **A header is certain** if it has no constraint, and the project and its references together have exactly one type that it
  can name. We don't work out which of two F# takes. An `open` that shows a type of this file isn't enough, as F# may
  reject that `open`.
- An extension of a type from elsewhere sees nothing of that type by bare name. Its members see what is around it, their
  own parameters and their local values.
- If the type may be from the same module, its own name and its cases get no answer there.
- **Only a lone extension of a plain form is looked into:** no `and` in its group, no `rec` block around it, no attribute,
  and each member `member x.Name`, `member _.Name` or `static member Name`, with or without accessors. F# stops at some of
  the others, and then has nothing for any member.

Still without answers: any other extension; one of a generic type or an exception of the same module; one of a type in an
earlier file's `[<AutoOpen>]` module, behind a signature file, or in a file with no module line; and one in a file that
didn't parse cleanly. What `b.` finds is up to inference, as before.

## How I know

`type_extension_body_grid` (new) crosses the kind of type extended, where it is, how the header names it, the kind of
member and the name used. It compares every name that F# reports in the members, and any other that we answer: 39,837 names,
21,105 answered, 0 wrong. F# has an answer for 14,123 others, which the manifest pins. Most are in types that we don't look
into.

A second test in that file has 53 forms of extension. It first checks the table's word on whether F# looks inside, by F#'s
own uses, and then that we look inside exactly where the table says we do.

I undid 27 parts one at a time, most of them on earlier versions, and each makes a test fail. The larger ones:
"the header must name a type" (7,500 wrong), its number of type parameters (1,960), modules of the same name (1,005), accessibility (980), "in scope at that point"
(515). The guard for exceptions fails only the manifest, with nothing wrong: it is caution.

Three manifests over real code moved:

- `resolve-corpus` (F#'s own source, file by file): 484 names that F# resolves and we didn't now have an answer. No line
  was added.
- `silent-region` (the same files): 757 of the 7,169 names in members of augmentations that we never looked at are now
  looked at.
- The gate's `resolution` step (real projects): all in WoofWare.Incremental, where 141 unanswered names become 49. Those 49
  had no answer before either, and only their recorded reason changed. 0 differ from F#.

I didn't re-measure the figures in the issue (21,000 of 156,000 names over 18 projects, 14,000 of them in DiffSharp), as
DiffSharp isn't in the gate's projects.

## What the subagent found

It ran 128 programs of its own and 960 random ones, on the first version of this branch and its parent. 810 of the random
ones had their error lines removed first: those gained 9,575 right answers and lost none, and the 13 new wrong ones were all
in a `module rec`, which we no longer look into. It also found extensions that F# stops at, which we don't either now, and
needless losses that I left: exceptions from another module or file, and headers like `global.System.String` and
`float<[<Measure>] 'u>`. It thinks that types behind a signature file are the most costly.

## Review round 1

1. **F# checks a group together: right.** We now look inside only if the extension stands alone. It costs very little on
   real code: the gate's projects lose no answer, and of the 524 names in F#'s own source that the first version answered, 5
   go back to none, all in one test file.
2. **The member's head: right.** We only take the plain forms. The grid shows them right with one or both accessors.
3. **The `rec` part is out.** It's on `claude/rec-values-hide-cases-2466`, on top of the previous version, and looks up a
   declaration's few names in the block's sets. Its grid has 0 wrong. I haven't measured how fast it is now.
4. **The table's own claim: right.** It now checks what F# does first, by F#'s own uses. That showed three rows where I had
   written that F# doesn't look inside and it does (a member without a self name, and an active pattern as a member). We
   still have no answer there.

## Review round 2

All right, and one rule replaces three, as you asked. It's described at the top.

- **What it costs:** 35 of the 519 answers, all in one extension in F#'s own source, `Map<'Key, 'Value when 'Key :
  comparison>` in `illib.fs`. Its constraint rules it out. The gate's projects lose none.
- `silent-region` also counts names that F# can't be asked about, and there 336 fewer are looked at than before. 301 of them
  are in FSharp.Core's own `quotations.fs` and `async.fs`: the sweep checks those files against the finished FSharp.Core, so
  each of their types exists twice. The other 35 are in small test files.
- **In the grid:** types of another module in the same file lose their answers, as only an `open` shows them.
- An extension in an earlier file doesn't count as a type. Without that, two files that both extend `StringBuilder` would
  have lost the second one's answers.
- **The grid's names (4)** come from F#'s own list, `+` and `'own` among them. 0 wrong.
- The three programs that you sent are rows of the table now. It corrected me twice: F# does look inside with a constraint
  that the type doesn't have, and with one parameter twice. We don't.
- I ran the earlier subagent's 960 random programs again. In the 810 without errors nothing is wrong that `main` hasn't. In
  three of the others, F# rejects the program for another reason (an `open N0.Q` inside `module N0`, or two files that
  clash), and our older reading of that shows inside an extension.

## Checks

On the final commit: formatting, and the sema tests closest to the change (type extensions, augmentations, member bodies):
all passed. On the commit before the last rebase, with the same product code:

- Clippy for the workspace, Clippy without features for cst, assembly, msbuild and sema, and strict rustdoc: all pass.
- `borzoi-sema`: the library's 377 tests, and 717 others that I selected by name. Two failed, both because of the new rule
  and neither with a wrong answer: a type of the same file that only an `open` shows has no answers. One manifest went back
  to `main`'s four lines, and one test now extends a type that is certain. Both pass.
- The sweeps `resolve-corpus`, `silent-region`, `attr-resolution`, `infer-corpus-diff`, `infer-corpus-dump` and
  `infer-incremental`, and the gate's `resolution` step: all pass, with 0 answers that differ from F#.

Left to CI: the rest of the sema suite and its other sweeps, the LSP's tests, `borzoi-corpus-diff`, and the rest of the gate.

## Follow-ups worth an issue

- The extensions that still have no answers, above. Types behind a signature file and generic
  types of the same module come first.
- The header after an `[<AutoOpen>]` module that declares a type of the same name: we say the outer type, F# the inner one.
- `open M.Q` inside `module M`, which F# rejects and we follow.
