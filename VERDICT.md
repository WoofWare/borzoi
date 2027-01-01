**Verdict: a narrower claim exists. Park the branch and restart from `origin/main` at round 1, once `no-slash-in-a-top-type` is in.** I read the code, the review rounds and `pars.fsy`. I built and ran nothing, so items marked (check) need the grid.

**1. What the findings share**

None disputes the core switch, `parse_type` → `parse_type_with_constraints` in `finish_seq_block` (expr.rs). They fall into three groups:

- **What follows the clause** (most of them). On main the unread `when` was an error that hid every leniency after it. Reading it exposes them: `comparison < y`, `A *> y`, `IFoo<'T> @ y`, `|> g` in a `then` block. The branch patches each token.
- **Leniencies inside shared parsers:** attributes on a constraint's subject, `/` in a member signature, annotations on signature literals.
- **Scope added beyond the issue:** the `yield` grammar (rounds 1–2, already removed).

All three round 5 findings come from code added after round 4, and two of them chain to fixes:

- `report_operator_after_type` extends round 2's operator finding.
- The `then_blocks` checkpoints answer round 4.
- The `parse_for_arrow_body` check answers no recorded finding.

The first and third make valid code worse than main.

**2. The narrower claim**

"A `when` directly after a body's annotation is read as constraints, if the clause is the last thing in that body. Anything else stays an error."

In `finish_seq_block`:

- If `then_blocks > 0`, call `parse_type`, as main does.
- Otherwise call `parse_type_with_constraints`, and have it return whether it read a `when`.
- If it did, the next filtered token must be `Virtual::BlockEnd` or `Virtual::RightBlockEnd`, or the next raw token must be `)`. If not, push one error.

That single positive check replaces all the token lists.

Keep the two raw-stream gates from round 1 (`and` in `parse_typar_constraints`, `with` in decls_sig.rs). They stop a clause at its own `)` and never drew a finding.

Delete:

- `report_operator_after_type` (types.rs)
- the `parse_for_arrow_body` change (expr_control.rs)
- the `then_blocks` vector and its annotation code (expr.rs)
- the `at_decl_expr_construct_head` change (expr.rs)
- the `<` check after `comparison`/`equality`/`unmanaged` (decls_type.rs)

Land two independent changes first, each as its own PR, because the switch would otherwise newly accept invalid code:

- **PR A:** no attributes on a constraint's subject (`parse_typar_decl`, `is_declared`).
- **PR B:** `RhsGrammar::DeclExpr` for signature literals, which closes #1956. Without it, `val X : int = 1 : int when 'T : struct` is newly accepted.

| Place | Narrow version |
|---|---|
| Bodies of `let`, `use`, `let!`, members, `do`; the body after a local `let`; lambdas; match results; `if` branches; `try` and loop bodies; `for … ->`; parentheses | reads |
| `match` subject, `begin … end`, quotations, `x.[…]`, a body ending directly at `]`, `}`, `;` or an operator | error |
| Offside `then`, `yield`/`return` | untouched code path |
| `get`/`set` accessor bodies | reads only if a block close follows (check) |

Outside the claim the verdict is main's. The error may move from the `when` to the token after the clause, and the tree then holds the clause. One verdict changes deliberately: main accepts `x : T when 'U : int = e` as a static optimization, F# rejects it, and now so do we.

**3. Would round 5's defects recur?**

No:

- `x :?> string | null @ y` and the attribute-context `for … ->` go through unchanged code.
- `IFoo<'T> @ y` fails the closing check.
- `then` never reads a clause.

**Valid code worse than main:** I found none, and the structure argues against it. The new branch runs only when `when` directly follows an annotation's type. F# always shifts that `when` into the type, so main has no correct reading there to lose. The `and`/`with` gates act only when a swallowed `)` is pending.

**Invalid code newly accepted:** only where an unrelated leniency follows a properly closed body. The known candidate is `with get () = x : T when … do y` (six manifest cells). Main already accepts it with a plain `x : int`.

**4. Tests**

Assert outright:

- In-claim places × every constraint form × same line, deeper line, and a `when` aligned with the body (new): verdict and tree equal F#'s.
- Every cell, including all `AFTERS`: never "we accept, FCS rejects" or "trees differ", unless the same source without the clause differs in the same way. This rule catches the whole class.
- Real static optimizations, and `x :> 'T when …`.
- The three round 5 programs, and a `module [<A(EXPR)>] M` place.

Manifest: only "we reject, FCS accepts" cells outside the claim.

Shrink or move:

- Drop `YIELD_PLACES` and the 303-cell `annotation_after_yield.txt`; keep one or two cases.
- Drop the labelled, `/` and `*` rows of `EXPRS`, which served `yield`.
- Cross `AFTERS` with about eight places, not all of them, and drop its plain-`int` rows except as the comparison above.
- Move `constraints_with_one_wrong_token` to PR A, body form only, asserting no false acceptance.
- Move `a_signatures_literal_is_one_expression` to PR B.
- Restore the `then` row in `OFFSIDE_CONTROL_KNOWN`.

**5. Size and leftovers**

Parser code now adds 217 lines and removes 70, excluding parser tests. I estimate 40 added for the narrow change, 20 for PR A and 50–60 for PR B.

File issues for:

1. `a then b : T` annotates the whole sequence. This is a wrong tree on main today, so it matters most.
2. Constraints in the declined places: `match` subject, `begin … end`, quotations, `x.[…]`, and before an operator.
3. `yield`/`return` annotations: constraints and labels.
4. Operators after a type (`x :> A *> y`), to be fixed at the atomic and tuple type layers separately.
5. Tokens after an annotated `for … ->` body in braces, and `<-` after an annotated `let! … in` body.
6. `do` after an accessor body.
7. The valid constraints we reject: attributes, `val` or `default` on a member, and `_ :> A`.

The PR description must say that it restarts this branch, and that this branch took five rounds.
