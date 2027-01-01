# 2502, part 1: the friend view in the reader (round 3)

Branch `claude/friends-see-internal-names-2502`, one commit **73dc2765d** on
`origin/main` 814728031. Answers Codex round 2 (reviewed as 15d6ef26b = my
94b2594e0 rebased). Nothing uses the view yet.

## Round 3: marks under the right names, nothing refuses for one declaration

- **One function of names** (`lookup_names`): source name, compiled name,
  `[<CompiledName>]`, and for each accessor name (`get_X`) the property's.
  Every mark goes under all of them (findings 3, 4). Module groups, member
  slots and unplaced values all mark through `friend_view::mark`.
- **Every friend claim ends shown or marked** (`friend_view::Claim`): a slot
  with no member left for a friend's value is marked (finding 5), except for
  values fsc made (`ValFlags.IsCompilerGenerated`, the record/union
  `CompareTo`/`Equals`/`GetHashCode`), whose members the public view omits
  too. Marking those cost a mark on every internal record and union.
- **Case makers by identity** (finding P1): a member is raised as a maker
  only if it equals one of the methods the metadata names a maker
  (`union_case_makers`), never by name. `MethodLike` carries no token, so
  equality of the projected method stands in for it.
- **No row, no refusal** (P2): an exception abbreviation (no TypeDef) is
  skipped by the member overlay and the entity raise; every other per-item
  `FriendViewUnread` is gone. The one left: an F# assembly whose signature
  doesn't describe all of it (e.g. `--standalone`). That's the whole
  signature unreadable, not one declaration; the consumer (part 2) should
  treat the library as incomplete for a friend. Say if you want it otherwise.
- Generator: `[<CompiledName>]`s colliding with an accessor's name
  (`get_P`), an overload's (`M`) and a non-nullary case's `get_` name. (A
  real maker's name, `NewB`, is FS0023 in fsc.)
- New hand cases: a member named like a case maker, an internal exception
  abbreviation, renamed overloads (marks `M` and `Other`), a property renamed
  behind its signature (marks `P` and `get_P`; asserted on the marks, as the
  renamed IL property `Another` stays internal where the erased build makes
  it public, and F# never looks it up by that name).

Undo checks (each fails a test): marks by slot name only, empty slots
unmarked, generated values marked, makers by name, module marks without
names.

Census of the 442 DLLs: none refused; **4 have a marked type**: Argu (1
type, 2 names), FSharp.SystemTextJson (1, 3), FsCheck (2, 6), Fantomas.FCS
(7, 29). (Round 2: 2; more now because marks carry every name and empty
friend slots are marked.)

---

## Round 2 (still holds)


For an F# library with a signature, a member is a friend's only where one
entry of the signature (val, field, case) claims it one for one with the
physical methods of its slot, filtered ones included. Then:
- **Public type/module:** fsc compiles public vals public and internal or
  private ones `assembly`, so the metadata separates public from the rest;
  a slot's `assembly` members are raised if its non-public vals are all
  internal.
- **Internal type:** the metadata doesn't separate anything (members all
  read as internal in the signature and compile `assembly`; constructors,
  overrides and abstract slots compile public), so a slot is settled only
  whole (all internal: raised; all private: hidden). A member of such a type
  that nothing claims is hidden (finding 1).
- **Not one for one, or internal mixed with private:** members hidden, name
  recorded in `skipped_members` (reason "a friend's view ..."), no refusal
  (findings 2, 4, and the Argu/SystemTextJson refusals).
- Record fields: instance only (finding 3). Measure-parameterised types:
  each value a friend sees is marked, and a raised one's public members
  hidden and marked (finding 5).
- Public view does no friend work (finding 6): friend facts are `None`.

Refused (`FriendViewUnread`) only for an F# signature that doesn't describe
the whole image, or a friend-visible declaration with no row.

**Does main's marking make a lookup give no answer?** From reading sema:
a module with a skipped member is open-fold residue; an opened type's
skipped names are declined entries (`lookup.rs` ~7963); member lookup on a
type with skipped members defers (`assembly_env.rs` ~5437, ~7406). I believe
it's enough, but it's only checked end to end once part 2 uses the view.

## Tests

Compile twice (as written; `internal` → `public  `, same width), friend
view = erased public view but for the names it marks, which are pinned:
- **Generator** (`generated_library`): public and internal class, record,
  union, module × every pair of public/internal/private on `M(int)`/`M(string)`
  (the first also on a property and a second constructor, the second on a
  static member), `static let`, and unit-of-measure classes with every access
  on constructor and member. 34 marks, all pinned: slots mixing private with
  a friend's overload where both compile `assembly`, and the measure classes.
- **Signature generator:** classes and modules whose `.fsi` gives each
  overload public, internal or leaves it out. 6 marks (internal beside
  left-out: one val, two methods).
- Hand cases: every kind of declaration (0 marks), C# (0), each Codex finding.

Undo checks (each fails a test, all but the "tests nothing" guard by a
differing view or the pinned marks): publicise, entity raise, metadata
raise, delegates, case makers, module raise, slot raise, hiding unclaimed
members of raised types, record statics, physical counting, module
internal/private mix, untargeted measure types, internal-type mixes,
internal-type hiding. Two rules I first wrote were unobservable and were
removed (a constructor guard and an IL-access split inside internal types).

Hostile-input table: a `not-applicable` row for `friend_view.rs` — no kind
there covers F# identifiers (the table's `name` is file names). Odd case or
field names (backticked) aren't generated.

## Real libraries

(Round 2 census superseded above.)

## Earlier answers for part 2 (unchanged)

No project that compiles F# gets `None` from `assembly_name_for_project`
(the 5 of 40 that do are `analyzers.fsproj` NoTargets projects). F#'s grant
check compares only the parsed simple name, case-sensitively; a public key
plays no part.

## Checks run

`cargo fmt --check`; workspace clippy (all targets/features); featureless
`clippy -p borzoi-assembly --lib`; strict rustdoc for borzoi-assembly with
and without features; `cargo test -p borzoi-assembly --all-features`;
`cargo test -p borzoi-oracle-harness hostile::`. Left to CI: the rest. No
fresh break-it subagent ran on round 2 (the round-1 one did).
