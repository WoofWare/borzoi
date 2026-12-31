# A member or a nested `module` further right than the one before

Branch `claude/member-further-right`, one commit, `50a0ae08f`. **It sits on #2242's commit** (`a37325744`) and needs it first:
without that, some valid files with two members on a line are read worse.

- **A member further right** is fixed by #2242 already. That branch has the test: 2,746 valid sources of this shape, of which
  `main` misreads 330 and we now misread none.
- **A `module` further right** is this commit.

```fsharp
module B =
    let y = 1
 module C =        // rejected before
    let z = 1
```

## The cause

Our token stream is F#'s here. A line gets a separator only at its block's own column, so this one has none. F#'s grammar
lets a definition follow another without one, and needs one on each side of an expression. Our declaration loop had one flag
for both, and now knows which came before.

## The claim

1. A `module`, `type`, `open`, `exception` or `#` line may follow any definition directly, in a module of any kind.
2. **A `let` or an `extern` there is still rejected.** F# takes them, but then rejects most of what may come after, and our
   lex filter doesn't report that (#2118). We do keep what follows such a `let`, as F# does.
3. After an expression a definition still needs a separator, as in F#.

To agree with F# on every cell of the new grid, these came along:
- In a `begin … end` module, a `type` or `module` left of the `begin` is rejected, and so is an `end` after one.
- `module N = M` is read where the filter passes the `module` keyword through and opens no block.
- Separators at the end of a module abbreviation's body are taken.
- A `#` line's arguments stop before a `type` or `module`. A `#` line may follow `let x = 1 in`, and may not stand in a union's body.

## How I know

| set | sources | result |
|---|---|---|
| New grid: one definition after another, at every column round it | 36,920, and three smaller sets | every cell agrees with F#. Shapes that #2118, #2124 and #2293 cover are left out, and the test's header lists them. |
| A wider set, not in the repository | 38,367, of which 18,618 valid | valid files misread: 11,000 on `main`, 2,265 now. Valid files that lose a declaration: 10,823, now 238. Nothing worse. |
| Fresh random edits, not in the repository | 40,000 | valid: 1,221 closer to F#, none further. Broken: 3,888 closer, 6 further, 9 mixed |
| Fresh random programs, not in the repository | 30,000 | valid: 236 closer, none further. Broken: 2,084 closer, 52 further, 37 mixed |
| F#'s own repository | 6,769 files | four that `main` rejects now parse: `RecordTypes.fs`, `members/basics-hw/test.fsx`, `recordResolution/test.fsx`, `typecheck/sigs/neg25.fs` |

One of the four has a range that differs from F#'s. A near-copy that `main` can read has the same difference, so it isn't new.

All these compare the final code with `main`, and so include #2242's share.

**The random search found one more fault, which I fixed.** `[<A>] let f x = 1;; let g x = 1`, then `type T = int`, is valid. `main` rejects
it, and this branch accepted it with the attribute taken off `f`. The lookahead for an `in` ran on past the `;;`. The fix also
corrects `[<A>] let f x = 1;; let y = 1 in f y`, which `main` accepts with a wrong tree. A new test holds 48 such sources.

**Still wrong, as on `main`:** `[<A>]`, then `let f x = 1 in type T = int`. It's valid, and we reject it. A test pins that. Keeping it from being
accepted with a wrong tree costs two broken sources of the recovery sweeps, 3061 and 7732, which are listed there with their reasons.

**Of the 104 broken sources that are worse in some way,** most (57 of the lost items) lose an "expression" that F# makes out of the end of an attribute list
or a record: in `[<A; B>]` it reads `B>]` as one. We keep the real declaration there.

**Broken files that `main` rejects and we now accept: 14 in the 70,000,** and 212 the other way. Five are #2242's, and are in its report. The other
nine each have an attributed `let`, and `main` accepts too much after one (#2118).

The smallest that loses a real declaration:

```fsharp
module A = begin
    end
    type B =
       open          // F# keeps this `open`
        struct
```

## What the subagent found

It read an earlier version. It hasn't seen the changes made since: the `;;` fix, the three `#` fixes, and the fixes below.

Four faults in an earlier version, all **fixed**: an attribute's column used in place of the keyword's in a `begin … end` body (a
regression), an error hidden on `module N = P ;`, an `end` left of its `begin`, and attributes after a type with no body.

I then ran about 53,000 of its sources on the fixed version. No valid file is worse than on `main`. **About 160 broken files that `main`
rejects are now accepted.** Most come from #2118 and #2293. 51 are an `end` further right than its block, inside an inner
module, which I haven't fixed. Two of its smaller sets I did not run again.

## Moved manifests

About 13,000 lines go, nearly all in broken code: a declaration that we used to drop after an error is now kept.
- `record_field_grid.accepted` loses 996 entries, which is part of #1493.
- `parser_diff_offside_utf16_grid.rs` loses one known failure (#558).
- `nested_module_scope`: compared with #2242, lost declarations go from 934 to 794, and declarations in the wrong module from 7,802 to 6,416. **110 lines are new: there we
  had F#'s module and now don't.** In all of them we follow the indentation, and F# closes the module early after the error.
- **Newly accepted losses:** some keys in `composed.rs` and `random_edits.rs`, each with its reason there, and 14 in
  `rhs_error_grid`, all a `type` with no name right before a `module`.
- The corpus manifests, `sema`'s three among them, move for the four files above. `infer_corpus_dump` also moves for
  `XmlDocumentationValidation.fs`, which is inferred along with `RecordTypes.fs`: 13 of its types are now worked out there, not 7.

## Checks

| check | result |
|---|---|
| `borzoi-cst`'s integration tests, without the print round trip, wire format and generator | 3,778 pass, none fail |
| recovery sweeps, `parser_corpus`, `parser_corpus_diff`, `decl_sequence_grid`'s, the corpus print round trip | pass |
| `sema`'s `attr-resolution`, `silent-region` and `infer-corpus-dump` | pass |
| format, clippy (with and without all features), docs both ways | pass |
| feature gates, version dependence, flat tree, facade properties, wire format, panic sweep | pass, on an earlier version. Left to CI |
| layout perturbation, UTF-16 width, identifier classes | **not run**. Left to CI |

All but the last two rows ran on the final commit.

**Undoing each part:** I undid the 17 parts one at a time, and each time at least one test failed. For 16 it's a test of the new grid. Keeping a definition
after an error is held by four recovery tests instead; I ran those just before the `#` fixes.

**Left to CI:** `sema`'s tests and its other sweeps, the language server's tests, and the whole-project gate. I ran none of them on this branch.

## What #2118 would still take

You asked for this. `claude/declarations-mid-line-2255` has #2118's filter rule and a declaration loop that takes a `let` after a definition. I ran its
suite. It's on an older #2242 and lacks this branch's later fixes, so treat the figures as a rough upper limit.

**Valid code is ready.** Of 25,653 valid sources, 11,946 were misread on `main` and 249 are now, none of them newly. 19 tests and 2 sweeps fail:
- **Ten only need updating.** Eight class `let` tests assert that we wrongly accept what F# rejects, and now we reject it too. Two grids list known
  failures that now agree.
- **One is a small gap:** two cells with a `let` below `( # "int32" # )`, which we accept.
- **The other eight tests and both sweeps are broken code.** Most lines go, but some come:

| grid | lines gone | lines new |
|---|---|---|
| `decl_sequence_grid`, `operator_field_grid` | 2,366 | 0 |
| `rhs_error_grid` | 3,320 | 946 |
| `nested_module_scope` | 5,774 | 4,279 |
| `unfinished_followers` | 315 | 11 |
| `module_recover_grid` | 329 | 332 |
| `debris_grid` | 26 | 547 |
| the two random sweeps | not counted | 78 newly lost or accepted |

(`record_field_grid` fails too; I didn't count its lines.)

**The work left is that last group.** In the lines I looked at, a `let` further right than a broken declaration stays open, and we lose declarations after
it that F# keeps. I haven't found the cause. If one rule covers it, #2118 is one more branch on top of this one. If not, it would have to wait for #2, as the
issue says. I'd look at `debris_grid` first, since it's the clearest loss.

## Overlaps

- **#2118:** `ModulePlace::AfterOpenLet` stands in for its missing error. When #2118 lands, a `let` can follow a definition too.
- **#2124:** a `type` or `module` on another type's line is that issue's, and unchanged here.
- **#2293:** lines left of the file's own module are that issue's, and unchanged here.
- **#2255:** parked on `claude/declarations-mid-line-2255`. This commit is the part of it that doesn't need #2118.

## Not checked

- macOS.
- `borzoi-cst`'s unit tests on this branch.

## Follow-ups worth an issue

- An `end` further right than its block, inside an inner module, is accepted.
