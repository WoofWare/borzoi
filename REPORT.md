# #2197: a property or literal renamed by `[<CompiledName>]`

Branch `claude/renamed-members-2197`, one commit on `d722e38`: `e7bceb8a7a78dbc961eef703f89f17491a4a516a`.

## What it claims

- A renamed property of a class, struct, record, union or exception, and a
  renamed literal of a module, is known by its F# name. The compiled name no
  longer finds it. The program in the issue and the swapped pair in its comment
  now go where F# goes.
- **No member that `main` answers rightly loses its answer, but for the
  `static member val` below.** I dumped every member that `main`'s reader and this
  one give for every DLL in the packages, 191 of them, on this very commit, and
  compared the two. They
  differ in two modules, and each gains one literal: `String.empty` in ExtCore and
  `setCookie` in Suave.
- A renamed property's computed documentation ID has the F# name, as the
  compiler writes it.

A property's accessors keep its F# name (`get_Prop`), and the F# signature has a
literal's. An event keeps its F# name when it is renamed, so it needed nothing.

## The findings of round 4

1. **No single names are marked any more.** `Entity` has a new flag, `members_withheld`.
   It is set for a type in which an accessor belongs to no property, a property's two
   accessors have different names, a property hasn't the type of its accessors, or, in a
   reference assembly, a property is renamed. The reader then gives none of the type's
   members but its **constructors**. They stay because three places in `sema` read "no
   constructor" as a fact, and nothing about a shared property puts them in doubt.
   Every lookup by name asks one method, `Entity::may_have_skipped`. An `open type` of
   such a type, or of one that inherits from it, hides every earlier name: F# brings in
   inherited statics too. The code for "which property lost its getter" is gone.
   `type_static_entries` also keeps the name that a skip records, beside the one without
   `get_`, since two literals can still be skipped by name.
2. **`SyntheticOwner::add_entity`** adds a literal's F# name, and a property's.
3. **The tools.** `struct (1, 2)` and tuples of more than seven are written as F# writes
   them, and `System.Tuple<int>` isn't a tuple. `library-members` goes by the `Literal`
   attribute, so it sees a literal `null`. Its paths keep the number of type parameters,
   and so does the key. The fixture has a case of each.

## What the subagent found

It attacked point 1 alone, with about forty libraries of its own. It found two things that
mattered, both fixed and in the fixture. I replayed its libraries on the fix.

- **A regression.** `New.T` is withheld and an older `Old.T` has a static `X`. In `T.X`, F#
  goes to `Old.T`. borzoi gave no answer for `X` but took `T` for `New.T`. Now the whole
  path gets no answer. The test grades the type's name in each use too.
- **Types withheld for nothing.** A property of `nativeptr<byte>` compiles to a native
  integer and its getter returns a pointer, so my comparison of types took every such type
  for a shared one. Real code has those, though none of the 191 DLLs does.

What it found that I left alone:

- **In a reference assembly, a property that isn't renamed can show a hidden one's
  `[<Obsolete>]`,** if both have the same type. Hover prints it. It's the case I named last
  time. The code for it is as on `main`, and nothing in the DLL shows it.
- Older problems, with no rename in sight. The code is as on `main`, though I ran them only
  on this branch. Each is worth an issue:
  - `Dup.Beside`, where `Old.Dup` isn't generic and `New.Dup<'a>` is: F# takes the old one,
    and borzoi the new one, with the wrong type.
  - `T.X`, where `New.T` inherits `List<int>` or is an interface, and `Old.T` has `X`:
    borzoi takes `T` for `New.T`.
  - An `open type` of a type with a static operator hides the file's own operator, and F#
    keeps the file's.
  - A property of `nativeptr<byte>` has the type `nativeint`.

**A mistake of mine, caught before the push:** a script that undoes one line and runs the
tests was killed halfway, and left that line out: the one that makes an `open type` hide
older names. The tests passed without it, since another module in the fixture has the same
effect. A test without that module covers it now.

## What it doesn't claim

- **One answer is still lost.** `[<CompiledName("X")>] static member val P = … with
  get, set` compiles to two properties, one to read and one to set. borzoi used to
  answer `P` with the second, which has the right name and type. It now sees two
  and gives none. A rule for it takes more than one line, so I left it.
- An inherited static (`Derived.Prop`) gets no answer, renamed or not, as before.
- Two literals of one compiled name get no answer, and neither does any member of a type
  that shares a property. No type in the 191 DLLs does.
- **A property that isn't renamed can still have a wrong `[<Obsolete>]` in a reference
  assembly,** if a private property of the same type was renamed to its name. `main` has
  that too, and nothing in such a DLL shows it.

## How I know

`renamed_members_diff` builds a library with the real compiler.

- Every public property and literal has F#'s type under F#'s name, and the names
  that the reader says it couldn't read are listed exactly.
- 120 uses, by F# and compiled names, some where an older or an inherited member has
  the same names, and 30 more after an `open type`. In the library borzoi answers 44 of the
  120 as F# does, with the same type, and gives no answer for the 40 listed in the test, 31
  of them because a type is withheld. In its reference assembly it answers 15. None is
  wrong.

**This is rare in practice.** Of the 99 F# libraries that F# reads alone, one has a
renamed property or literal (`String.empty` in ExtCore), and it agrees.

Undoing each part fails a test: the accessor left over, two names, the comparison of types,
`unit`, the `SpecialName` flag, the rule for reference assemblies, `may_have_skipped`, and
the `open type` of a withheld type, of its heir, and of the heir of a generic one.

## Checks

All on this commit:

- `borzoi-assembly`: all pass (596 library, 501 others, 7 doctests).
- `cargo fmt --check`, Clippy (workspace, and `assembly` and `sema` without features) and
  strict rustdoc: clean.
- The new tests, `fsharp_member_diff`, the sweep over packages and the dump of 191 DLLs:
  pass, as described above.
- **Not finished:** the whole `borzoi-sema` suite and the project gate's first step. I run
  them next and update this report. The suite passed on an early version but for two tests,
  since fixed.
- **Left to CI:** the tests of `borzoi`, `borzoi-corpus-diff` and
  `borzoi-oracle-harness`, the `sema` and `lsp` sweeps, and the gate's other steps.

## Not checked

- The subagent reviewed point 1 before its two fixes, and nobody has since.
- Libraries built by VB, or edited by hand.
- `cst`, `msbuild`, `nuget` and `print` tests: nothing they use changed.

## For whoever merges

This branch, #108's and #2171's each add the same `library-members` request to
`tools/fcs-dump/Program.fs` and its reader in `common/mod.rs`, word for word. #2171
conflicts with this one in `fsharp_pickle_merge.rs`, in one place. I'll rebase it
once this lands.
