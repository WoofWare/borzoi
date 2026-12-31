# Report for #2471, part 1, step 1: which record field `r.N` names

Commit: `627dd200c335687c4a4fc76e152f4d8fa50ac701` on `claude/members-of-own-types-2471`, one commit on `main` at `26fa99d0`.

```fsharp
type R = { N: int }
let a (r: R) = r.N      // go to `N`, and hover on it, now work
```

## What it wins

| | Before | Now |
|---|---|---|
| Names answered in the project corpus | – | **44 more**, all right, none lost |
| Answers in the F# compiler's sources, each file alone | 24,915 | 25,106 (+191) |
| The same, by directory | 20,275 | 20,397 (+122) |

Before this, inference answered no name of the project's own members in that corpus. The 44 are the first.

**This is the small half.** The record has to be in the same file. In a real project most records come from an earlier
file, and that is step 2.

**Meeting the other branches:** it merges with today's `main`. With #2081 and #2470 only generated manifests
conflict. After #2081 lands, one thing in its tests needs an edit: `common/infer_answers.rs` assumes that a member is
always from a library. I'll do that with the rebase.

## The change

Inference already knew the type of `r.N`, and so which field it is. Only an identity was missing.

- The resolver gives each field of a record a definition, as it does for the cases of an enum.
- Inference records that definition for each access where it finds the field. It only does so where it already gave the
  type, so it makes no new decisions.
- Hover says `N — record field`. It doesn't show the field's type yet.

**Find-references refuses on a field, and says why.** It doesn't find the uses in braces (`{ N = 1 }`, or in a
pattern), so a list would silently miss some. It refused before too, with a vaguer reason.

**Hover shows no doc comment on a field**, because we haven't checked which comment F# attaches there.

## Tests

- `infer_project_record_diff` already combined 28 kinds of record with 5 places for the declaration and all the ways
  to give a receiver its type. It now also compares which field we name with F#'s own record of uses. Wherever the
  record is in the same file and we give the access a type, we must name the field.
- 17 files in which a field's name could mean several things: two records with the same field, a record that hides
  another, records that differ only in their type parameters, extensions, abbreviations, a class, an anonymous record.
  Each says how many names we must answer. None is wrong.
- One test of the server covers definition, hover, and the refusal.

**Undone one by one:** naming a field of an earlier file as if it were this file's, not asking whether a member has the
field's name, and listing the references of a field. A test catches each one. I also made it name the record's first
field every time: 304 failures.

I used no subagent for this step, to save quota. The change only names a field where the type was already checked.

## What the manifests say

- `project_corpus.txt`: 44 names go from "declined" to "match". 8 new lines say that find-references refuses there, and
  4 that hover shows no type.
- `infer_corpus_dump.txt`: 42 files gain answers. None loses any.
- `generator_metrics.txt`: the names of the metrics for the new label "record field".

## The next steps that I'd take

1. **Records from an earlier file.** That needs a new kind of answer that names a definition in another file, which
   about forty places in the code have to handle.
2. Fields whose type we can't read (`N: Foo.Bar`). We know which field it is, but say nothing.
3. The type of the field in hover.
4. Properties and methods of the project's own classes and records.

## Checks

| Check | Result |
|---|---|
| `cargo fmt --check`; clippy for the workspace, and for `sema` without features; docs for `sema`, `lsp` and `corpus-diff` | pass |
| `cargo test -p borzoi-sema --lib --test all` | 377, and 1,510 and 430 passed |
| `cargo test -p borzoi`; `-p borzoi-corpus-diff --lib` | 2,105 and 105 passed |
| `corpus-sweeps.sh infer-corpus-dump` | passes |
| `project-corpus-gate.sh resolution` | passes, with 0 divergences |

I didn't run the other sweeps of `sema` and `lsp`.
