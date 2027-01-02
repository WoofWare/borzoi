# #2242: dropped after round 6. What a later attempt should know

`claude/members-in-fs-files-2242` stays at `1c088fec2`, and I won't push to it again. My last report said that no valid file gets worse. **That was wrong:** I ran Codex's example, and `main` gives an error
where that branch accepts the file and puts `y` in the class.

## 1. What a later attempt should know

**The block ends that F#'s lex filter leaves out,** and ours too. The token streams agree; the fault is in our parser.

- After the `=` of a member that follows another on its line, or stands below it and further right, it opens no block. So there's one `OBLOCKEND` fewer.
- After a property's accessors, it gives no `OEND` before something else on that line.
- After a `with`'s members, it gives no `ODECLEND` before something else on the last member's line, or before an `and` further right than the `type`.
- Members no further right than their `interface` get no block at all. In a class they get a separator instead. In an object expression, the token after the last one is already past the `}`.

**Where our count goes wrong.** `main` takes one `OBLOCKEND` for every member with an `=`. That's one too many when a member with no block is the last in its list: it takes the end of the list, the list takes the
type's, and the type runs on over the file. In the middle of a list nothing goes wrong.

**Real code has it.** `ProvidedTypes.fs`, which type providers are built with (`tests/service/data/TestTP/ProvidedTypes.fs` in the compiler's repository), has the second form: `ILAssemblyRef`, from line 2074, ends with an
`override` four columns too far right. F# accepts it, and we lose the next type. Of 2,117 files there with a member, as they are, the fix changed no answer: that file is over the 60 kB that I took.

**Why a small fix wasn't enough.** Taking one end fewer is a few lines. But the wrong count also hides two things, and both come out when it's right:

1. Broken files that we reject only since the type swallowed something. Each needs an error of its own (#2495, #2538).
2. Valid files with a `let` right of the type (#2118), such as `type T() = …` and then `  let y = 1`. F# puts it in the module, and we have no reading for it. `main` gives an error, or takes it into the class with none,
   depending on which ends were taken. To be no worse than `main`, I had to copy that choice, and round 6 found where I didn't.

**So do #2118 first.** With that `let` read rightly, there's nothing to copy: round 6's finding goes, and so does most of what my own look found. Then the members, and
object expressions on their own. Rounds 4 and 5 stay as they are: a class's members level with their `interface` need the language version.

**The layouts that the six rounds found, and my own look before the last:**

| round | layout |
|---|---|
| 1 | a `default` in an interface, as the second member on a line |
| 2 | valid files that go from a wrong tree to an error, such as an attributed `let` right before the `end` of a `begin … end` module |
| 3 | an object expression's interface with members in no block, and then another `interface` |
| 4 | `[<A>] interface K` after such members; and members level with a class's `interface I with` |
| 5 | the same at F# 7, where that's only a warning; and `interface I with` with a `;` alone under it |
| my look | a class's `let` further right than the line above (F# 7); attributes right of the type and the `let` on the next line; two nested lists that each leave an end |
| 6 | `interface I with member _.M = 1; member _.N = 2 end`, and then a `let` right of the type |

**Why my checks missed the last one.** The grid had an explicit `end`, and it had a `let` right of the type, but never both in one file. The edited real code rarely has an `end`. A later grid should cross every way to close a list (nothing, `end`, `}`, `;`) with every
follower at every column, and run at F# 7 too.

## 2. Worth having by itself

- **The grid, with its manifest made by `main`'s parser:** 84,372 sources in `parser_diff_members_on_one_line_grid.rs`. Only tests, so it can't change an answer. It needs the crossing above, and without the tests of what the branch reads
  anew (`members_that_share_a_line_hide_no_error`, the half-typed members, the attributed `let`). It records what we reject or misread today: 8,589 of its 26,528 valid sources.
- **`layouts_that_later_versions_reject`:** files that are valid at F# 7 alone. All but the last, which needs the fix, should pass on `main`; I haven't run the test there.
- **Not in the branch, but it found the most:** real type definitions cut out of the compiler's repository, with members joined, moved right or left, asked at each F# version whether `main` reads them better. My script isn't on origin, so it goes with
  this session.

The new errors aren't on this list, as they can reject files. They rejected none of the valid real files that I tried, if somebody takes up #2495.

**For an issue of its own,** valid code that `main` rejects or misreads, and that the branch leaves so:

```fsharp
let a = { new I
          interface J with member _.M = 1 }   // rejected: the interface is level with `new`

let b = { new I
            interface J with
            member _.B = 2
            interface K }                     // accepted, with K inside J
```

## The other two branches

`claude/members-after-a-record` (`d423cdd2e`) and `claude/member-further-right` (`205fa559a`) both rest on a version of this one, and use its code. Whoever takes them up has to put them on `main` first. The first is rebased and has lost the part that you
asked me to take out, but its final checks never ran. I'm not working on either.
