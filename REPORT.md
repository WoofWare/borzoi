# #1254 step 5: find-references over every symbol set

## The claim

Written before building. In a project go-to-definition answers over its symbol
sets (step 4's rule: refused only for undecided names, the sets tried,
`LangVersion` trusted), find-references answers:

- **a list of uses** only where every set reads the code at the cursor, every
  set names the same target, and every set finds exactly the same set of
  uses. That list is then the uses a server told the real symbols gives,
  whatever they are, since every assignment is one of the sets.
- **otherwise, where every set names the same target:** the error
  `RequestFailed`, whose `data` carries the union of the uses every set found.
  Each carried location is a use under at least one set, and no use under any
  set is left out. So a use only some sets have, or in code one set skips,
  makes the answer this error, never a silent omission.
- **otherwise, where the sets name different targets, or the cursor is on a
  directive's line or in code some set skips:** the same kind of error, with
  no uses, since there is no one target to carry uses of.
- **unchanged:** where the first set can't be read, the project isn't served
  over sets, or the file is a signature file, the single-file fallback answers
  as today; and a cursor on a possible named-argument label, or on a name some
  set can't identify, keeps today's refusal.

**Cost:** as step 4. The first set goes through the ordinary entry, every
other folds over its env (`fold_over`), and the whole project is folded at
most once per set, with at most 32 sets.

## Plan

Built on `claude/definition-over-symbol-sets-rebuilt-1254` (step 4), on the
extraction. Branch: `claude/references-over-symbol-sets-1254`.

- `UsesUnknown::Incomplete { found }`, sent as `RequestFailed` with the
  locations in `data`.
- `project_references`, where the project's own fold is refused, tries the
  sets: one `ProjectFold` per set, the first by the ordinary entry, the rest
  over its env, each with inference where the target may be a member.
- The cursor's target in each set compared as step 4 compares definitions;
  each set's uses compared as a set of locations.
- Tests: generated projects, at every position, every answer held to servers
  told each assignment. A list equals every told server's list; an error's
  uses are the union of the told servers' lists. Plus fixed cases: a use only
  under one name, and code one set skips.
