**Verdict: restart with a narrower claim, covering implementation files only.** I only read code; nothing was run. The reviewed round 5 source is identical to the branch's.

**Cause.** There are two decisions here, and only the first is #2242's:
1. *Who owns the block's end.* The fix is right, and no round faulted it: a member claims an `OBLOCKEND` only if its own `=` opened a block.
2. *Whether the `with` then ended (`declEnd`).* `main` never checks. The second member's theft used to cause an error by accident; without the theft, the missing check shows. Rounds 1, 3, 4 and 5 moved this decision around: no check, an error for everyone, then a silent `false`.

By my reading, `main` already accepts round 5's fault with one member: `type T with member M: int`, then an indented `val a: int`. The signature declaration loop has no `needs_sep`; the implementation loop does, so it rejects such followers.

Signature literals are a third matter, with a grammar of their own.

**Rule.** In an implementation file, a member leaves an end for its terminator only if its `=` opened a block. `parse_with_augmentation_members` owns the `with`'s `OBLOCKEND` and `declEnd`, and returns whether both came, which only the `and` chain reads.

**Stays (about 115 changed lines)**
- `decls_member.rs` (91), including the accessor `OEND` check. Signature files share that check, but it only adds errors, where F#'s grammar has one too.
- `decls_type.rs` (25).

**Goes**
- All of `decls_sig.rs` (215).
- The `parse_bare_seq_body` branch in `expr.rs`. Signature literals share that function, so keeping it brings back round 1's first finding.
- The signature tests.

**File as issues**
- Signature members sharing a line, where `main` still loses the next declaration in valid files.
- `; ;` after a member with no block: valid, still rejected as on `main`.
- The missing `declEnd`. One argument can say it, `WithEnd::{Required, Optional}`, with an error when a required end is missing. Types, exceptions and a class's `interface` need `Required`; object expressions and their interfaces need `Optional`. `parse_interface_member` serves both kinds, so it must forward the argument. Do this before the signature change.

**Worse than `main`, in files F# rejects**
- The five cases in `ACCEPTED` (`random_edits.rs`) probably remain: two newly accepted, three lost declarations. Rerun to confirm.
- A class's `interface … with` lacking its end, before another `interface`, may be newly accepted. Measure this; if it happens, add the `WithEnd` argument for that caller.

**Test.** Keep the implementation grid, and put every cell, including those F# rejects, through `check_sources_no_worse_than_on_main`. Require that:
- valid cells match F#, except the `; ;` cells, which are named as known;
- no cell is newly accepted, unless listed with its issue.

Add every kind of declaration as a follower, at columns level with and right of the `type`. Today `check_what_fcs_accepts` discards every "we accept, FCS rejects" result, and `SIGNATURE_FOLLOWERS` has no indented `val`, so the grid couldn't see round 5's finding.

**Could each finding still happen?**

| Round | Finding | After narrowing |
|---|---|---|
| 1 | signature `; ;` | No, that path is `main`'s |
| 1 | indented `and` | No, the return value stops it |
| 1 | panics excused as known | No, already fixed |
| 2 | signature newline then `;` | No, `main`'s path |
| 2, 3 | exemptions without issues | No, all five now name one |
| 3, 4 | object expression's second interface | No, a missing end isn't an error |
| 4 | accessors after a literal | No, `main`'s path |
| 5 | indented `val` after a signature `with` | Not newly: two literals on a line are rejected as on `main`, and the one-member form stays as an issue |

I removed the `refs/tmp-2242` refs.
