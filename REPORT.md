# 2502, part 1: the friend view in the reader (round 2)

Branch `claude/friends-see-internal-names-2502`, one commit **94b2594e0** on
`origin/main` 814728031. Round 2 of the restart of
`claude/names-of-a-friend-2502`; answers Codex round 1 (reviewed as
cd8192e94 = my bdb12254d rebased). Nothing uses the view yet.

## What changed: the view starts from the signature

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

442 DLLs (friend projects' packages and builds, the corpus's packages):
none refused; **2 have a marked type**, one name each: Argu, Fantomas.FCS.
FSharp.Core, FsCheck, PawPrint, Expect, FSharp.SystemTextJson: no marks.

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
