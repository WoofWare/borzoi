**Can `fsc` write a library in which round 8's finding 1 shows a wrong name? I found none.** Every access path in the signature of every build I made is scoped to the library itself (`Local`); the builds that bring in another assembly's declarations either carry no F# signature or are refused whole.

What I built (a dependency with internal module, type, union cases and an `inline` value over its own union, granting `Host`; a host using it with internal module, type and `inline` value over the dependency's types), and dumped every `TAccess` scope of each DLL's own signature:

| build | host's signature | friend view |
|---|---|---|
| plain reference | 8 access paths, all `Local`, empty path | reads |
| `--standalone` | **no F# resources at all** (fsc writes no signature) | read as the public view, as today |
| `--staticlink:Generated` | host's 8 paths all `Local`; the dependency's signature is copied in beside it | **refused whole** (foreign signature data present) |
| the dependency itself | 17 paths, all `Local` | reads |

An `inline` value over another library's types puts that library in the
value's *type*, not in its access, so it brings no foreign scope. The fix is
therefore a precaution: `friend_sees` now requires the path's scope to be
`Local`, and any other scope reads as private (a unit test; undone, it fails).

---

# 2502, part 1: round 8 fixes

Branch `claude/friends-see-internal-names-2502`, one commit **388c26673** on
`origin/main` 118bc97ea. Answers Codex round 8 (f2019c446 = my a03520710).

1. **Scope of an access path (P2):** `friend_sees` requires
   `PickledILScopeRef::Local` as well as an empty path, as
   `canAccessCompPathFrom` compares scopes. See above: no build produced
   another scope.
2. **Leak key (P2, test):** methods also by their number of type
   parameters, properties by staticness and index parameters. A test adds a
   friend-side `M<'T>` beside `M` and an indexer `P[int]` beside `P`; each is
   reported. Undone, each half fails it.

Checks: fmt, workspace clippy, featureless clippy and strict rustdoc for
borzoi-assembly, `cargo test -p borzoi-assembly --all-features` (598 + 525 +
7), the hostile table's tests.

---

# 2502, part 1: round 6 fixes, and the two facts

**1. Was round 6's finding 1 a wrong name? No.** F# lets a friend
`open Lib.M` (`module internal M`) and call `"".Test()` on its extension
`type System.String with member s.Test() = 1`, with `--realsig+` and with
`--realsig-` (both builds compile and pass; the test
`an_extension_in_an_internal_module_is_hidden` builds that app). So under
`--realsig+` the view showed something true that the claim leaves out;
under `--realsig-` it hid it. It is now hidden, unmarked, under both, as the
claim says.

**2. What the view is worth over only withholding.** From F#'s own resolved
uses (`uses-project`, told the assembly name), against the granting
libraries' signatures (WoofWare.PawPrint and .App for PawPrint.Test;
WoofWare.Expect for Expect.Test):

| | PawPrint.Test | Expect.Test |
|---|---|---|
| uses F# binds to an internal module, type, exception, abbreviation, union case or module value (answered with the view, none if withholding) | **141** (29 modules, 112 module values) | **100** (50 modules, 50 module values) |
| wrong answers that go away either way | 2 (`UnaryConstIlOp`) | 0 |
| answered today and lost to a mark (round 4's count) | 0 | 0 |

(No internal type, exception, abbreviation or union case is used in either
project; all of the 241 are modules and their values. Names normalised for
a module's `Module` suffix and generic arity; every use matched.)

---

Branch `claude/friends-see-internal-names-2502`, one commit **a03520710** on
`origin/main` 4f38c3a8b. Answers Codex round 6 (ec2959ee6 = my 9ffb7b3b8).

1. **Extension in `module internal M` (P2):** a module only friends see has
   its extension members hidden (`hide_below`), unmarked (the module lists
   extension names anyway). Test: F# accepts the friend's call under both
   flags; the view hides it under both. Undone, the test fails.
2. **`leaks` let any overload stand in (P2, test):** methods are matched by
   name, staticness and parameters. Test: with two public constructors, one
   made internal on the erased side is reported. Undone (by name only), the
   test fails.

Checks: fmt, workspace clippy, featureless clippy and strict rustdoc for
borzoi-assembly, `cargo test -p borzoi-assembly --all-features`, the hostile
table's tests. Not for review until you've spoken to the user.

---

# 2502, part 1: the friend view in the reader (round 5 fixes)

Branch `claude/friends-see-internal-names-2502`, one commit **9ffb7b3b8** on
`origin/main` f40bd010c (assembly tests re-run on that base: all pass).
Answers Codex round 5 (3cdb1031d = my 5b2d52a85). Not for review until the
user has answered you.

1. **Private literal hidden only by the `.fsi` (P1):** the rule is back and
   covers every module value: a literal or value the signature makes private
   is hidden whatever the metadata says (`Sight::Hidden` lowers a literal;
   a claim group whose private val claimed a public method is hidden, or
   marked where it holds others). The review's exact cell is a test
   (`a_literal_a_signature_makes_private_is_hidden`), and the generator's
   signature library now gives its implementation the container's access
   and its members none, with `private` and a literal among what the `.fsi`
   gives: that is what reproduces it. F# is checked on those names
   (`fsharp_agrees_on_what_a_signature_hides`). The literal rule, undone,
   fails three tests. **The private-value half is still unobservable**: no
   cell I can build makes such a value's method public. I kept it, given
   round 4 (where I removed the literal rule as unobservable and this round
   found its cell); say if you'd rather it went.
   - Why the generator missed it: the erased build keeps `private`, so the
     same public field is in its public view too, and the leak check (friend
     ⊆ erased) can't see it. Only F# can; the F# checks now cover the
     signature library.
   - The leak check now matches members by kind and name (the two builds can
     project a different number of values a signature hides); friend-only
     `skipped_members` (the public view's "IL member with no val" skips) count
     as marks.
2. **Mark order (P3):** claim groups are sorted by name and shape.

The part-2 plan, with the per-name decline for a mark on a module, is on
`claude/cloud-report/2502-part2-plan`.

---

# 2502, part 1: the friend view in the reader (round 5)

Branch `claude/friends-see-internal-names-2502`, one commit **5b2d52a85** on
`origin/main` e8f93181b (assembly tests re-run on that base: all pass).
Answers Codex round 4 (reviewed as b36be298b = my 78bc6bc39). Needs Codex
round 5.

## Round 4's findings

1. **Abbreviation markers beneath an internal module (P1):** after hiding,
   the region's `NoOwnTypeDef` entities have their made-up rows reopened
   (found through `container_rows_mut` by the marker's compiled name). The
   generator now crosses every kind with every container: namespace, public
   module `OP`, internal module `OI`, each × type access × member access.
   F#'s check now also uses `OI.AbIPP` and `OI.EAIPP`.
2. **`[<CompiledName("Same")>]` on two module values (P1):** a claim group
   whose vals have different source names is never raised: its methods are
   hidden, and only its source names and compiled name marked (`ModNII.sf`,
   `.sg`, `.SameNII` in the manifest). **Caveat:** in sema today, any mark on
   a *module* row makes `fold_container_into` treat the whole `open` as
   residue, so a mark there does silence the module's `open`. The reader
   can't mark more narrowly through `skipped_members`; a per-name decline for
   module marks would be a sema change (part 2?). Census: 1 marked module in
   442 DLLs (Fantomas.FCS), none in the friend projects' libraries.
3. **C# and libraries without an F# signature (P2):** no friend view in this
   change: `enumerate_type_defs_as_friend_with_skips` gives their public
   view, as today; `raise_metadata_access` is gone. **Issue to file:** "A
   friend of a C# library sees its internal types and members, and F# also
   lets it see the library's private and protected nested types
   (`IsILTypeInfoAccessible`, which for a friend accepts any IL nested type
   access): the friend view reads such libraries as the public view does."
4. **Case makers in the leak check (P2, test):** matched by
   `declaration_index`; one with no partner, or public against non-public, is
   a leak. A test now checks the leak check (a removed maker is reported).
5. **Shared builds (P3, test):** `generated_build` builds each generated
   library once behind a `OnceLock<Mutex<…>>`, for both tests.

Undo checks: marker reopening (fails the generator and F#'s check), the
one-source rule (the generator's manifest), maker matching (its own test).

## Fresh break-it review (before this push)

Given the code and the claim only. **No access break either way**: every
name F# refused as inaccessible was hidden, every name F# accepted was shown
or marked (abbreviations and exception abbreviations in every container,
cases in every representation access, module values of every shape, nested
modules, module suffixes, `[<AutoOpen>]`, signature files, root `private`,
realsig ±; FSharp.Core and the compiler's DLLs read). Two things it raised:
- **`inline` internal module values** are shown, and F# then fails to inline
  them (FS1118). F# resolves the name to the same declaration; the failure
  is after name resolution, so the view's answer is right for the LSP's
  purpose. Left as is; say if you'd rather mark them.
- **A dotted `[<CompiledName("Other.Place")>]` on any type** makes the join
  non-total (`Displaced`), so the library's friend view is refused whole.
  The public view of the same library is already degraded whole on main
  (`fsharp_signature_non_authoritative`, heuristic reading), so this is an
  existing whole-library condition the friend view inherits rather than one
  it adds. Proposal: file it, with the public view's degradation, as one
  issue ("one displaced row makes the whole signature non-authoritative").

---

# Round 4 (still holds)

## The number you asked for first

Counted by reading the granting libraries' signatures (WoofWare.PawPrint and
WoofWare.PawPrint.App grant WoofWare.PawPrint.Test; WoofWare.Expect grants
WoofWare.Expect.Test) against F#'s own resolved uses in each project:

| | PawPrint.Test | Expect.Test |
|---|---|---|
| uses of type members of the granting libraries | 3,085 | 22 |
| **answered today, landing on a marked name (lost)** | **0** | **0** |
| uses of members of internal types (no answer today, none after) | 12 | 12 |
| modules marked (an `open` in doubt, `fold_container_into`) | 0 | 0 |

So I went on. (Method: a dump of the marks from each DLL's signature, and
F#'s `uses-project` output with its declaring path and name per use.)

## The claim and how it's built

A friend sees internal modules, types, exceptions, abbreviations, union
cases and module values; every internal type member is marked, never shown.
- `publicise`: only module values, entities, representations and cases.
- `friend_view::apply`: hide everything beneath a friend-only type or module
  (nested rows; a type's members and case makers; rows stay), open what the
  join places, mark type members (every name, from the signature; a type of
  the region also gets every row name). Extension members: hidden, unmarked.
- Module values and literals: the module member list's one-to-one claim.
- C# / no-signature: no friend view now (see round 5).
- Gone: `friend_type_members`, `representation_members`, the `DocKey` and
  `TypeMemberTargets` additions, raising makers/delegates/fields, and the
  re-indented tests (`fsharp_pickle_merge.rs` restored from main, then ~180
  lines re-added for the module claims and the names function).
- Refused only for an F# signature that doesn't describe the whole image.

## Tests

- Leak check first: nothing public in the friend view may be less than
  public in the erased build (rows, members, getters, case makers).
- Then equality but for pinned marks, with what's hidden by design set
  aside: case makers and case classes, extension members, `member_measures`,
  and members of rows nobody can name (fsc's `@DebugTypeProxy` rows).
- Generator: container access × kind (class members and constructors,
  record/union representation and member, module value, function, literal,
  renamed function, nested type; exception; abbreviation; measure class) ×
  {public, internal, private, left out of `.fsi`} × `--realsig` ±. 277 marks
  pinned in `tests/manifests/friend_view_marks.txt`; the hand library's 68 in
  `friend_view_library_marks.txt`.
- **Against F# itself:** an app named `App` (the grant) compiles using an
  internal type, module, value, literal, nested type, union case, exception
  and abbreviation, all of which the view shows public; F# refuses it a
  private value and literal (FS1094), which the view hides unmarked.
- Undo checks: hiding, opening, marking, extension exclusion, and member vals
  kept out of `publicise` each fail a test (by a leak, a differing view, F#'s
  check or the marks). Hiding a private literal was unobservable (fsc compiles
  it `assembly` in every cell) and was removed.

## Census

442 DLLs: none refused; 22 with marked types (340 types, 6,027 names), one
marked module (Fantomas.FCS). Includes FSharp.Core (16 types), FsCheck (18),
PawPrint (4), Expect (9).

## Notes

- `MethodLike` does carry `metadata_token`; I said otherwise in round 3. The
  makers no longer depend on it.
- No fresh break-it subagent ran on this round.

## Checks run

`cargo fmt --check`; workspace clippy; featureless clippy and strict rustdoc
(both) for borzoi-assembly; `cargo test -p borzoi-assembly --all-features`;
`cargo test -p borzoi-oracle-harness hostile::`. Left to CI: the rest.
