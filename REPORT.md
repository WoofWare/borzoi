# Report for #2471, part 2, step 1: the parameters and the plain bodies of members

Commit: `d0e36917c9d130c22d802cdb5ba76def9ef4762d` on `claude/infer-member-bodies-2471`, one commit on `main` at `50020165`.
It answers round 2 of its review.

## Code that F# accepts: no wrong answer found

Round 3 found three more kinds of program that F# rejects, and where it then skips members. I haven't repaired them, as you asked. For the question of terms:

| | Accepted by F# | Our answers in those | Wrong |
|---|---|---|---|
| The grid of keywords, names and types, every 11th program | 657 of 3,874 | 4,976 | **0** |
| The grid of bodies, every 11th program | 1,212 of 3,817 | 10,436 | **0** |
| The six real projects of the project gate | all six: F# reports no error in them | 26,718 names that match F# | **0** differ |

- "Accepted" means that F# reports no error on the program's own lines. I left out the line that the test adds after each type, because F# has to reject that one.
- I counted this on `d0e36917`, in the ordinary runs. I didn't count the accepted programs in the whole grids, but those have no wrong answer in any of their 84,584 programs, accepted or not.
- **In the compiler's sources** I don't know how many files F# accepts, as the comparison reads each file by itself, and many then lack what they use. In the 379 files that it compares, 1,704 types agree and none differs.
- **What this doesn't show:** the grids have short bodies and one type at a time. The random members that I ran for `4a3993ee` went deeper (7,600 members, up to four levels), but I didn't count which of those F# accepts.

## PR text

TITLE: Infer the parameters and the plain bodies of members (part of #2471)

```fsharp
type C() =
    member _.M(s: string) = s.Length     // the type of `s`, and what `Length` is
```

Inference didn't look inside a type at all. F# skips some members, such as those of an interface, so we read only what is on a closed list:
- The type is a class, a struct, a record or a union. It isn't an extension, and has no attribute that may make it an interface.
- The member is `member this.M` or `static member M`. An operator counts as a static member's name.
- Every parameter has a written type, and neither the member nor its type has type parameters.

**What it wins, beside what #2081 cost:** answers in the F# compiler's sources.

| | Before #2081 | After #2081 | Now |
|---|---|---|---|
| Read by folder | 20,275 | 20,249 (**-26**) | 21,459 (**+1,210**) |
| Each file alone | 25,404 | 25,331 (-73) | 26,734 (+1,403) |

It loses none of `main`'s answers. Nearly all of the new ones are the types of parameters. In the test projects, 6 more parameters show a type on hover, and 2 more library names resolve. The 12 names that #2081 cost there stay lost.

**Of a body it reads only a plain one:** names, literals, properties and fields, `if` with `else`, `match`, simple `let`s, operators and calls of functions. F# may know the type of a member's result before it checks the body, because an earlier member used this one. It then skips, for example, a lambda that can't have that type. If a body has anything of that kind, we give the types of the parameters alone.

We still don't know the types of what stands outside the member: `this`, the constructor's parameters, the type's `let`s and its other members.

**It also fixes a wrong answer of `main`:** in `gone.Length`, where F# rejects every use of `gone` because of an attribute, we gave types and a member. We asked about that for a name by itself, but not for one before a dot.

The tests that compare our members and receivers with F# now also check that each is at exactly the member's name or the dot, which the last review of #2081 asked for.

Part of #2471.

## Round 2's three findings

**1. `member this.M.(|A|_|)`: fixed.** As you suggested, the head may now hold nothing but the name, type parameters and arguments. The grid has two such names. Without the fix it finds 126 wrong answers.

**2. A name whose uses F# rejects: fixed, by one function for both.** `receiver_var` had its own copy of two of the three questions that `declines_use` asks, and the one that it lacked was
this. Now it calls `declines_use`, so **there is no other check that it misses.** `main` has the same fault outside members. The grid now has such a name before a dot, in members and in a function after the type, and found 19,496 wrong answers before the fix.

**At first this cost about 15 answers in each count, in valid code.** The set of rejected names also had the parameters of a function with such an attribute, and the local names in a module that may have one (`[<AutoOpen>]`, if we can't
tell which attribute that is). F# asks only about what the attribute is on. I took those out of the set, and now **nothing is lost, and 44 answers are won** in place of it, with 2 library names in the test projects. A new test has eight such programs, and it fails without either half.

**3. The missing space: fixed.** The grid now has `with get (s: string)`, `with get ()` and `with set (s: string)`. A new test asks F# for the documentation ID of what each way to go on declares, so a getter must be a property.
**Nothing new showed up about getters.** They aren't on the list, and get no answer.

## Round 1's four findings

**1 to 3. What F# doesn't check, we don't read.** The list is above, and it differs from yours in two places. I measured both:

- **A class doesn't need a constructor in its header.** That would have cost 409 of the 1,190 answers by folder, mostly in classes of static members such as `type FSharpType = static member …`.
  F#'s own rule is that a type which doesn't say what it is isn't an interface if it has a member with a body (`InferTyconKind` in `CheckDeclarations.fs`). Those are the only members we read.
- **Static operators are on it**, because F# checks `static member (+)` like any other. Without them it would have cost about 64 answers more by folder.

For the attribute I don't go by its name. It may be written under another name (`type A = InterfaceAttribute`), so I ask the resolver whether it may be that one. If it can't tell, we don't read the type.

**The list costs 11 answers with each file alone, and 5 by folder.** All of them are in type extensions or in members of an enum, which it leaves out on purpose.

**The new grid** has every keyword before a member (19), with 18 names of one, two and three parts, in 40 kinds of type and extension, and with 7 ways to go on after the name. That makes 42,604 programs that parse. What's on the list must be
published, and **what isn't must get no answer, right or wrong**. All pass. On the code of round 1 it found 10,711 wrong answers.

| Undone, in round 1 | Programs that failed in the ordinary run |
|---|---|
| An extension isn't read | 31 |
| `interface … end` isn't read | 60 |
| An attribute may make an interface | 103 |
| Other kinds of type, such as enums, aren't read | 10 |
| A static member has one part; an instance's has two | 429; 75 |
| Three parts are only an operator in parentheses | 781 |
| `_` isn't a member's name | 91 |

Two things aren't in the grid. A delegate with members doesn't parse for us. And F# crashes on `member val` in many kinds of type, so that stands only in the plainest one.

**4. The row in `boundaries.tsv`** is there.

## The other tests

- **The grid of bodies:** 17 kinds of type, 24 kinds of member, 67 bodies, and for four of the types also an earlier member that uses this one at a wrong type. 41,980 programs.
- **The repair of the comparison:** I moved each member and each receiver one byte to the left, and the tests found 2,047 and 2,137 wrong ones.
- **Two existing tests changed.** `a_member_of_a_project_type_is_a_census_reason` and `checking_order_cases_are_pinned` list why inference stopped, one entry for each binding
  that it reads. Now it reads members too, so they count those. No pinned answer moved.

## Where the other items stand

I've stopped, as you asked. All of this is pushed:

- **`own-members`:** `e7972de3` on `claude/members-of-own-types-2471`, on top of `ffb870e3`, this change's last version. Its five findings are fixed. Hover also shows the field's type, and F# agrees at all 8 places that the
  project gate looks at. The gate, the lints, the docs and its own tests passed before I moved it here. After the move I ran only its own tests and the ordinary part of the grid of bodies, and they pass. It needs a rebase, new
  manifests, the full checks and a new report. Still wrong, as #2139: in `x.Foo(r.N)` we name `N` though we don't know `x`.
- **Reading every kind of body:** `claude/infer-member-bodies-wide-2471`, unfinished, on top of `own-members`. It wins about 1,700 answers each file alone in place of 1,384, and the extra ones are mostly members and receivers inside bodies. It needs
  one rule more, because F# prefers an overload that returns the expected type. In the ordinary part of the grid of bodies, 3,589 programs, no answer was wrong. The table of what must be published isn't set yet.
- **`generalise`:** unchanged at `f9c708a6`. I haven't taken the relaxed patterns out yet, nor counted the price of that.

I used no subagent.

## Checks

| Check | On | Result |
|---|---|---|
| `project-corpus-gate.sh resolution` | `d0e36917`, the final commit | passes |
| `cargo fmt --check`; clippy for the workspace, and for `sema` without features; docs, with features and without | `9423d325` | pass |
| `cargo test -p borzoi-sema --lib`, and its tests with `infer_` in the name | `9423d325` | 382 and 448 pass |
| `cargo test -p borzoi` | `9423d325` | 1,291 in the library and 854 others pass |
| `cargo test -p borzoi-oracle-harness` | `9423d325` | passes |
| Sweeps `infer-corpus-dump`, and `infer-corpus-diff` with the whole grids | `9423d325` | pass |

`9423d325` differs from the final commit only by the manifest of the project gate, which failed there because of the two names won.

**Not run on this version**, to save quota: `sema`'s tests without `infer_` in the name (they passed for `ffb870e3`), the sweeps `infer-incremental` and `infer-extension-damage`, and the census (they passed for `4a3993ee`'s code).

`main` has three more commits by now (to `e0bbff82`), none in `sema`'s code. It merges without a conflict, and I haven't run the checks on that.
