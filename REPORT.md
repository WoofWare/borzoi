# 2502, part 1: the friend view in the reader

Branch `claude/friends-see-internal-names-2502`, one commit **bdb12254d** on
`origin/main` 870379e66. **Round 1** of a restart of
`claude/names-of-a-friend-2502` (which went through one Codex round). Not yet
reviewed by Codex. Nothing uses the view yet.

## What it is

`EcmaView::enumerate_type_defs_as_friend_with_skips`: the same projection as
the public view, with everything a friend may use marked `Public`.
- Metadata-only libraries (C#, F# without signature): `assembly` and
  `famorassem` → public, `famandassem` → protected, as F# imports them.
- F# libraries: the signature decides (F# `private` and `internal` are both
  IL `assembly`). The signature is made public first (so union cases and
  abbreviations come out), then IL access is raised: types/modules through
  the join, module values through the member list, type members by slot,
  and what fsc generates from internal cases/fields/delegates by name.
- IL `private` stays private; a `private` constructor of a non-public type
  (which fsc compiles as IL public) is made internal.
- Refused (`ImportError::FriendViewUnread`), never guessed: a signature that
  doesn't describe the whole image; a slot whose values a friend sees only
  some of; a slot whose member count doesn't match; a member of a type whose
  members aren't read (unit-of-measure parameters).

## The test

Each library is compiled twice, as written (with a grant) and with each
`internal` replaced by public (same-width white space in F#); the written
one's friend view must equal the erased one's public view, and must differ
from its own public view. An F# library with every kind of declaration and
`private` beside them; an F# library with a signature file (internal member,
internal union cases, a hidden member); a C# library with `internal`,
`protected internal`, `private protected`. Plus: mixed internal/private
overloads in one slot refuse the view.

Narrowed claim (in the doc): where F# itself lets a friend see a `private`
declaration the view does too, so the equality doesn't hold there: `private`
at the assembly's root (the signature can't tell it from `internal`), and F#
built without a signature (read from IL).

Undo checks: each of publicise, entity raise, slot raise, module-value raise,
metadata raise, delegate members, case makers, keeping IL `private`, field
`val`s, the private-constructor lowering and the duplicate-`Is` merge, undone,
fails a test.

## Break-it subagent

~75 cases. One wrong answer (private constructor in an internal type, public
in the friend view): fixed, in the library. Two unnecessary refusals: a
signature file's internal union cases (two identical `Is` values) fixed; a
unit-of-measure type's members still refused. The root-`private` and
no-signature cases: the view matches F#, so the doc was narrowed, not the
code.

## Real libraries

Friend view over 442 DLLs (friend projects' packages, their builds, the
corpus's packages): 440 read; refused: FSharp.SystemTextJson (internal and
private constructors of one arity), Argu (two values behind one explicit
interface implementation). FSharp.Core, FsCheck, PawPrint, Expect all read.

## Your questions for part 2

**Which projects get no name from `assembly_name_for_project`?** Of the 40
`.fsproj` in the corpus cache and the friend corpus, 35 get their name; the 5
`None` are all `analyzers.fsproj`: `Microsoft.Build.NoTargets` projects that
only download analyzer packages and compile no F#. No project that compiles
F# gets `None`.

**Does the grant's public key matter?** Not to F#. `AddNonLocalCcu`
(`CheckDeclarations.fs:325`) compares only
`System.Reflection.AssemblyName(arg).Name = assemblyName`, ordinal (so
case-sensitive); an argument `AssemblyName` refuses names nobody (with a
warning). A `PublicKey=` in the grant is ignored by the name resolution; the
runtime's check is another matter, which name resolution doesn't model.

## Checks run

`cargo fmt --check`; workspace clippy (all targets/features) and featureless
`clippy -p borzoi-assembly --lib`; strict rustdoc for borzoi-assembly with
and without features; `cargo test -p borzoi-assembly --all-features` (595 +
507 + 7). Only borzoi-assembly changed (a defaulted trait method), and the
workspace builds. Left to CI: the rest.
