# #2197, question: should a type with a renamed member count as one that we couldn't read?

**Yes, for types, with three changes to the rule as you put it.** `main` has no mark to reuse, so it
needs a small one. Modules should stay out of it. And finding the type must be done by both of its names.

All of this is from reading, and from counting in dumps that I already had. I ran and changed
nothing. The branch is where round 5 read it (`ac238c88e`), and I have pushed nothing to it since. The report on that
version is the commit before this one on this branch.

I have no objection to any of the three findings. The first is a fault that I made while fixing
what the subagent found: one name can be of a static and an instance property, and I noted one.

## 1. Does `main` have such a mark, and who respects it?

**No, not for a type.** A dropped member is handled *by its name* (`has_skipped_member`): other names on
the type are answered, and `open type` marks that name alone. Only a **module** with a dropped
member is doubted as a whole, and only after an `open` of it (`OpenFoldSurface::residue`).

**The nearest thing is a base chain that can't be completed** (`BaseChain::Incomplete`), which does mean
that every lookup declines. If a marked type made its own chain incomplete, and that of its heirs,
these would decline without further change:

- methods by instance and by type, in classes and in interfaces;
- inherited properties and fields;
- static members by path, and whether a name that isn't there may be;
- what a pattern can find in a type.

**These go around it,** and each needs a line or so:

| where | why | what it needs |
|---|---|---|
| `data_member_at_level` | the type's own members are read before its chain | decline if the type is marked |
| `own_static_is_the_whole_group` | returns early for a field, and for an interface without parents | the same, first |
| a path, `T.Prop` (`resolve/assembly.rs`) | the member declines, and `T` keeps its answer, where F# may mean an older `T` | decline the whole path |
| `open type T` | uses only the type's own statics | pass `certain = false`, and set `unlisted`, which already makes every earlier name doubtful |
| completion (`public_instance_member_names`) | lists the members as they are | list none |

**These don't need it,** as nothing is taken out any more: extension containers (round 5's second
finding), custom operations, constructors, union cases, and all of the LSP's documentation. They read
what they read on `main`. That is the best argument for the rule: the whole class of fault that
rounds 3 to 5 found can't occur.

**Heirs.** The mark must reach every type that may inherit from a marked one, also through a base type
that is generic or in a module, which `base_chain` can't follow. I'd spread it once, when the
environment is built, and only if a library has a marked type at all, going by the parent's bare
name. That can only mark too much. The index of references and `may_have_renamed` could then go.

## 2. What would it cost?

**Nothing, in what I have:**

| 191 DLLs, 99 of them F# libraries | |
|---|---|
| types and modules | 105,060 |
| types with a renamed property or event | **0** |
| so types that inherit from one, and names that lose an answer | **0** |
| modules with a renamed literal | 2 |

The subagent scanned about 365 DLLs, which include many of these, and found no renamed property either.
It is a sample, and a library of somebody's own can have one. Then that type and its heirs lose
every member, where the list of names loses two.

**Leave modules out.** The two are ExtCore's `String` module (`empty`) and one of Suave's (`setCookie`).
Marking them would cost 49 functions, `String.xxx` by path, for nothing: a literal shares its
metadata with no other, `main` already doubts the module after an `open`, and has the F# names of the rest.
All that `main` lacks is the literal's F# name in the record of what was dropped.

## 3. Is it enough for the 1981 fix?

**I think so,** but I have only read the index of names (round 11 of `library-names-index-1981`), and not
the rule that will use it, which isn't on `main`.

- That index takes F#'s names from the signature. It doesn't read our members, so nothing that
  we leave in or take out there changes it.
- What can go wrong is an answer that we give by the .NET name. With the mark, no name on such a type
  is answered, nor the type in front of one.
- Its grid lists what the reader leaves out. With the mark that line would stay as on `main`, but for
  the F# names of the renamed literals.

Whoever wrote the rule should confirm the second point.

## What the rule doesn't solve

1. **Finding the type is still the hard part,** and most of the reader's half of the change stays: the
   walk of the signature, the accessors for where it can't be read, and the search for the declaring type.
2. **That search has a fault on the branch now, I think.** I look the type up by its F# name alone. Round 11
   of the 1981 index found that the signature can have the compiled one there: with `T` compiled as
   `U` beside a type `U`, the wrong type is found. Under a list of names that is a wrong answer, and
   under the mark too, as the wrong type gets it. So look it up by both names, and if that finds no
   type or two, mark all of them. **The index needs the same search, so the two should share one.**
3. **The third finding** becomes a flag for the library: if the type can't be found, all of its types are
   marked. As no library renames a property, that costs nothing either.
4. **#2510 stays,** and for the same reason: nothing says that the hidden property is there.
5. **A parent in a library that we didn't read.** The branch declines `T` there too. `main` doesn't, and it
   has little to do with renaming. I'd leave it out, as an issue of its own.

## What I'd suggest to the user

The coarser rule, as a new change from `main`, for types alone:

- **Claim:** if a type may have a property or event that `[<CompiledName>]` renames, or may inherit from one
  that has, no name on it is answered, nor the type in front of such a name. A renamed literal has no
  answer by either name. Everything else is as on `main`.
- **It deletes** the list of names, what is taken out, static or instance, events as a case of their own,
  the index of references, and the walk of parents at each lookup. By a rough count, those are
  nearly half of the 680 lines that the branch adds to the crates' sources, unit tests included. It adds the mark, its spreading, and the five places above.
- **The tests stay.** The grid needs one change: on a marked type every name must be refused, which is
  simpler to check than what it checks now.

**Two alternatives,** if the user wants to choose:

- **Coarser still:** mark every type of a library that renames any property. It needs no search for the type,
  so points 1 to 3 go, and costs as little in these packages. But one renamed property would silence
  all of the types in somebody's library.
- **Leave #2197 open,** as with #108. No package here has the case. The reason not to is that the 1981 fix
  needs a guarantee and not a likelihood, and that the issue's program does get a wrong name today.

**How sure I am:** of the counts, and that `main` has no such mark, very. Of the table of readers,
fairly: I went through all 22 functions of `assembly_env.rs` that read a type's members, and their
callers outside it, once. Each round has found a reader that I had missed, so a test should find them and
not a person. One that swaps the members of every marked type for nonsense, and checks that no answer
changes, would.
