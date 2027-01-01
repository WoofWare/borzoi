**Verdict:** don't patch this version again. Restart with a narrower claim. I only read code; I ran nothing.

**One cause.** The change replaces `main`'s reading instead of subtracting from it.
- When it trusts the type's count, it makes new commitments. Every doubt about the count (name, attributes, compiled name) is then a possible wrong answer.
- When it declines, it drops `main`'s split and re-walks every argument as a pattern. "Undecided" only masks binder names, so constructor heads and or-pattern pairing get new answers.

**Recommended rule.** Keep `main`'s split and walk exactly. For a partial, single-case library pattern that writes `p` parameters and whose type takes `P > p`, also call `mark_undecided_pattern` on arguments `p..min(P, k)`, where `k` is the number written.

A wrong count can then only remove answers or leave `main`'s. Total, multi-case and point-free patterns stay as on `main`.

**Goes**
- `library_pattern.rs` (155 lines)
- the attribute, `Obsolete`, FSharp.Core-identity and shared-name checks
- `converts_to_expression`
- the `fcs-dump` count oracle and the package sweep
- most of the 1,109-line test
- the "hidden by a later `open`" rule: also subtractive, but a second claim, so file it separately

**Stays**
- a loop counting `FSharpFunc` arrows in the return type, by name only
- one field on the shape
- the marking in `split_active_pattern_args`

I estimate 50 product lines and 300–400 test lines.

**What users lose against this version**
- In `Above limit x`, `limit` gets no answer instead of the outer value. `x` keeps its answer.
- Names under point-free patterns (`let (|Above|_|) = …`) stay declined.
- Against `main`, a nullary case such as `None` in a marked position loses a right answer.
- In real code I found no measured loss: the report says the project gate's `resolution` manifest doesn't move even with the full version. So the real-code gain is also unproven, and parking #108 is defensible.

**Test**
1. *Subset.* Resolve each program with the extra count on and forced to zero, through a test-support switch. Compare by source range, not `DefId`. Every answer must be equal or absent, including exports, or-pattern aliases and typed answers. Run it over generated programs and the corpus, plus one comparison against a real `main` build, since the switch can't see other edits. The generator needs the round 2 and 3 shapes: constructors hidden by functions, or-patterns, shared compiled names, `|A-B|_|`.
2. *Complete.* Against FCS, for plain-name arguments of every definition with `P > p`: no parameter in `p..P` is answered as a new name, and the result after them still is. Pin the removed names, so the test can't pass by removing nothing.

**Findings: can each still happen?**

| Finding | Under this rule |
|---|---|
| 2.1 shared compiled name | No wrong answer. `a` loses `main`'s right one. |
| 2.2 `Obsolete` error, point-free | No. Declined, as on `main`. |
| 2.3 surplus arguments, point-free | No. Declined, as on `main`. |
| 2.4 sweep hides reader failures | Gone with the sweep. |
| 3.1 `Sharing (Foo a) y` | No. It returns no function, so nothing changes. With one, `Foo` is still walked as an expression. |
| 3.2 `Unmade x` in an or-pattern | No. Nothing changes, and marking doesn't affect pairing. |
| 3.3 `\|A-B\|_\|` | No wrong answer. `x` loses `main`'s right one. |

**Still wrong, as on `main`**
- #2168: constructor heads inside a possible parameter.
- An or-pattern whose marked parameter repeats a binder's name. `main` pairs the parameter, and the real binder stays separate.

Claim "no new wrong answers", not "none".

**Check in the code:** marking looks purely subtractive in all three binder loops (`pattern_binders`, `prepare_binding`, `resolve_local_let`). I didn't trace its effect on type inference, so the subset test must include typed answers.

I removed my `refs/tmp-108` refs. The worktree is now on `claude/shared-compiled-names-2171`; it began on `claude/token-usage-strategy-683d7d`, and I didn't switch it.
