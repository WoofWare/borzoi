# #2197, question: should a type with a renamed member count as one that we couldn't read?

**Short answers.** To the first question: yes, for types. To the second, whether the whole library can count as
unread: with a mark of its own, yes, and that is now my choice. With today's "unread", no.

**On the first, three changes to the rule as you put it.** `main` has no mark to reuse, so it
needs a small one. Modules should stay out of it. And finding the type must be done by both of its names.

All of this is from reading, and from counting in dumps that I already had. I ran and changed
nothing. The branch is where round 5 read it (`ac238c88e`), and I have pushed nothing to it since. The report on that
version is the commit before this one on this branch.

I have no objection to any of the three findings. The first is a fault that I made while fixing
what the subagent found: one name can be of a static and an instance property, and I noted one.

## Second question: what if the whole library counts as unread?

**Not in today's sense of "unread", which silences every library and not just that one.** None of
today's smaller marks fits either. But a mark of its own for the library would be small, and with it your
"coarser still" is the version that I'd now choose. It needs no search for a type.

| mark on `main` | what it does | right here? |
|---|---|---|
| **Unread library** (`mark_referenced_assemblies_incomplete`) | No name from *any* library is answered in the project, FSharp.Core and .NET included. Nor is a name of the file's own that a later `open` could hide. Types from libraries aren't inferred. Hover says that "a referenced DLL or project couldn't be read" and points to the log | **No.** It is safe, but one property would cost the project nearly everything, and hover's reason would be untrue |
| **Signature that can't be read** (`signature_non_authoritative`, per library) | Distrusts what F# alone knows: modules, union cases, extensions. The members of a class are still answered, by their .NET names | **No.** That is this issue's wrong answer |
| **Type left out** (`mark_namespace_dropped_type`, for all of the library's namespaces) | Doubts each of these namespaces for *every* library that shares it. A single one anywhere also makes every `open type` doubtful, and stops all `cref`s | **No.** It is too wide, and the types themselves would go. #2511 also says that no test holds it to F# past an `open` |

**What I'd add instead:** a flag for each library, "its types' members are unread", kept and passed on as
`signature_non_authoritative` is.

- **In that library:** types, modules, functions and union cases are answered as now. No member of a
  type is, nor the type in front of one. Hover then gives its usual reasons for a name that can't be told.
- **Libraries beside it:** nothing changes, except for types that inherit from it. `base_chain` stops at a
  flagged library, so their members decline.
- **The type in front, for such an heir:** the chain can't follow a generic or nested parent, and says so, but
  `T` keeps its answer. The parent's reference names its *library*, though, which is enough: flag each
  library that has a type inheriting from a flagged one, and repeat. It marks too much, and needs no search.
  A parent that has been forwarded to another library needs the forwarder followed.
- **The five places** in the table below still each need their line.

**How to tell that a library renames one:** ask each member in the signature, as a flat list, whether it is a
property with a compiled name. The .NET accessors alone aren't enough, as a reference assembly can
leave out the one that shows it. If the signature can't be read, only the accessors are left, and a
reference assembly could still hide it. So there I'd flag the library as well. I haven't counted how many
libraries that is, and it should be counted first.

**What I haven't checked:** a type of the user's *own* project that inherits from a flagged library.

What follows is the answer to the first question. Where it says to spread the mark by the parent's bare name,
the above replaces it.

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

If it isn't the whole library, then the rule for each type, as a new change from `main`:

- **Claim:** if a type may have a property or event that `[<CompiledName>]` renames, or may inherit from one
  that has, no name on it is answered, nor the type in front of such a name. A renamed literal has no
  answer by either name. Everything else is as on `main`.
- **It deletes** the list of names, what is taken out, static or instance, events as a case of their own,
  the index of references, and the walk of parents at each lookup. By a rough count, those are
  nearly half of the 680 lines that the branch adds to the crates' sources, unit tests included. It adds the mark, its spreading, and the five places above.
- **The tests stay.** The grid needs one change: on a marked type every name must be refused, which is
  simpler to check than what it checks now.

**Two alternatives,** if the user wants to choose:

- **Coarser still, which I'd now choose:** flag every type of a library that renames any property (see the
  second question). It needs no search for the type, so points 1 to 3 go, and costs as little in these
  packages. But one renamed property would silence the members of all types in somebody's library.
- **Leave #2197 open,** as with #108. No package here has the case. The reason not to is that the 1981 fix
  needs a guarantee and not a likelihood, and that the issue's program does get a wrong name today.

**How sure I am:** of the counts, and that `main` has no such mark, very. Of the table of readers,
fairly: I went through all 22 functions of `assembly_env.rs` that read a type's members, and their
callers outside it, once. Each round has found a reader that I had missed, so a test should find them and
not a person. One that swaps the members of every marked type for nonsense, and checks that no answer
changes, would.
