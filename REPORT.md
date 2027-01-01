# 2502, part 1: the friend view in the reader (round 4, narrower claim)

Branch `claude/friends-see-internal-names-2502`, one commit **78bc6bc39** on
`origin/main` 042684387. Rebuilt on the verdict's narrower claim
(`claude/cloud-notes-2502-friend-view:VERDICT.md`). Nothing uses the view
yet. Needs Codex round 4.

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
- C# / no-signature: metadata raise, unchanged (no findings so far). Can be
  split out if you prefer; it's ~15 lines.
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
