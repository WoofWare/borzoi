# Fix what the review found in `cst-offside-patterns`

Stack `fix-cst-offside-patterns`. Branch: `claude/night/fix-cst-offside-patterns`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/cst-offside-patterns.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/cst-offside-patterns` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/cst-offside-patterns
    git switch -c claude/night/fix-cst-offside-patterns FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of cst-offside-patterns`, so the coordinator knows you have finished.

## 1. A property name glued to a list pattern before `with get`/`with set` now parses clean; FCS rejects it

R1: wrong on realistic code. In `42781f7ac`, at `crates/cst/src/parser/decls_member.rs:1229`.

**What goes wrong.** Input: `type T() =\n    member this.Item[i] with get() = 1\n`, the C#-indexer habit; `static member P[i] with set v = ()` is the same.

Before this commit, the sweep stopped at the bracket marker, the next token was not `with`, and the member fell into the "expected `=`" error. We rejected it, as FCS does.

Now the sweep takes `[i]` as an argument of the property name. The cursor lands on `Virtual::With`, and a GET_SET_MEMBER is built with no error.

FCS rejects it. mkSynMemberDefnGetSet needs the property-name pattern to have no arguments and otherwise raises parsInvalidDeclarationSyntax.

The spaced and parenthesised forms (`this.Item [i] with get()`, `this.Item(i) with get()`) already had this hole. The commit extends it to a spelling we used to reject. I read this from the code on both sides and did not run it.

**Evidence.** decls_member.rs:1221-1240: after `parse_member_head_pat`, the only guard on a following `Virtual::With` is `!paren_value_head`. `parse_member_head_pat` ends with `self.sweep_curried_arg_pats(); ... false`, so a head with arguments still counts as a property name. `parse_get_set_clause` never looks at the head.

pat.rs:485-497: the sweep now consumes `HighPrecedenceBrackApp`. With the old `HighPrecedenceParenApp`-only match, `try_emit_atomic_pat` saw the virtual and the loop broke.

FCS ParseHelpers.fs:515-520: `match bindingPatOuter with | SynPat.LongIdent(lid, _, None, SynArgPats.Pats [], lidVisOuter, _m) -> ... | _ -> raiseParseErrorAt mWholeBindLhs (FSComp.SR.parsInvalidDeclarationSyntax ())`. pars.fsy's `opt_inline bindingPattern opt_topReturnTypeWithTypeConstraints classDefnMemberGetSet` calls it for every such member.

**Suggested fix.** Decline the `with` when the member head took any argument (or explicit typars), through the path `paren_value_head` already uses: have `parse_member_head_pat` also report that case, so the `with` falls into the "expected `=`" recovery. That closes the spaced and parenthesised spellings too. Add `member this.P@ with get() = 1` to the grid's HEADS as the failing test.

**Second reader.** I found no guard that prevents this. After the name, parse_member_head_pat calls sweep_curried_arg_pats. That now consumes HighPrecedenceBrackApp, parses `[i]`, and returns false. parse_member_defn_at only checks `!paren_value_head`, so with the cursor on Virtual::With it builds a GET_SET_MEMBER with no error. The lex filter emits that virtual because `get`/`set` is an identifier after `with` in a member head. Before the commit, the sweep stopped at the bracket marker and the member fell to the "expected `=`" error. FCS does reject it. pars.fsy:1954 calls mkSynMemberDefnGetSet, whose match on the outer pattern accepts only a LongIdent with no typars and `Pats []`, or a Named. A LongIdent with a list argument therefore reaches raiseParseErrorAt parsInvalidDeclarationSyntax. The spaced and parenthesised forms were already wrong, but this spelling goes from correctly rejected to wrongly accepted. No ruling or documented divergence covers it. This is from reading both sides; I did not run it.

## 2. The `in` column grid says it covers block and non-block lets, but every `let` it generates is a block let

R3: a test checks less than it claims. In `d7f660f92`, at `crates/cst/tests/all/lexfilter_diff/let_if.rs:142`.

**What goes wrong.** Change the new guard to `if block_let && tt.start.col < pos.col`. For a non-block let such as `(1 + let x = 1\n in x)` the head context at `let` is the Vanilla pushed at `1`, so block_let is false. FCS's IN arm warns there whatever blockLet is, and the mutated filter would not. Every test added by this commit still passes with that mutation, although the grid's doc comment says it checks `block and non-block lets`.

**Evidence.** The doc comment reads: "The `in` grid: the `let` at columns 1 to 3 inside a paren, the `in` from column 0 to one right of the `let`, block and non-block lets." The only template is `let y =\n{}(let x = 1\n{}in x)\n`. The outer `let` starts the file's SeqBlock. The inner one directly follows `(`, which pushes CtxtParen and then CtxtSeqBlock. lexfilter/pushes.rs sets `block_let = matches!(self.head(), Some(Context::SeqBlock { .. } | Context::MatchClauses { .. }))`, so it is true for both. The other new sources (`(let x = 1\nin x)`, `let x = 1\nin x`, `(let x = 1\n  in x)`) are block lets too. FCS LexFilter.fs:1683-1685 matches `CtxtLetDecl (blockLet, offsidePos)` and warns before it looks at blockLet.

**Suggested fix.** Delete `, block and non-block lets` from the doc comment, or add a second template with the let after an operand (`(1 + let x = 1\n{}in x)`).

**Second reader.** The only template is `let y =\n{}(let x = 1\n{}in x)`. The `let` follows `(`, whose SeqBlock is on top of the stack, so pushes.rs:375 sets block_let to true in every cell. The other three added sources are block lets too: two are paren-led and one is at file level. None has a `let` in operand position, so guarding the warning with `block_let &&` would pass every test the commit adds. FCS LexFilter.fs:1683-1685 warns before it looks at blockLet. The product code is right, but the grid's doc comment claims non-block coverage it does not have. I read this and did not run the mutation.

## 3. The sema change that resolves a default constraint's type has no test

R3: a test checks less than it claims. In `56226917b`, at `crates/sema/src/resolve/types.rs:1486`.

**What goes wrong.** Take `.chain(c.default_constraint())` out of resolve_typar_constraints and no test fails. The input it affects is a member signature such as `type Foo = class end\ntype I =\n    abstract M<'U when default 'U : Foo> : 'U -> 'U`, where sema now records a resolution for `Foo` that it did not record before. Nothing compares that new answer with FCS.

**Evidence.** The commit changes no file under crates/sema/tests. A search of crates/ for `when default`, `default 'a` and `default ^` finds sources only in crates/cst tests. resolve_typar_constraints has one caller, resolve_member_signature (types.rs:1456), which handles abstract slots and member signatures; none of the new cst fixtures has either with a default constraint, and those fixtures only exercise the parser. The commit's Tests paragraph lists cst tests only, while its body says sema's walk `now resolves the default type with the others`.

**Suggested fix.** Drop the sema hunk and its sentence in the message, which leaves the type unrecorded (a decline). Otherwise add one resolution differential on the abstract-slot source above.

**Second reader.** `.chain(c.default_constraint())` in resolve_typar_constraints is new committing behaviour, and the message states it. Its only caller is resolve_member_signature (abstract slots and member signatures). No source under crates/sema, crates/lsp or crates/corpus-diff contains a default constraint. In the F# corpus the .fs uses are all on Query.fs member bindings, not slots. The harness that grades this function, resolve_member_signatures_diff.rs, draws only equality, `:>` and similar constraints, and asserts that our parse has no errors (line 498). A default constraint always carries the library-only error, so that harness cannot draw one as it stands. The ticket asked for the hunk and I found no sign that its answer is wrong, so this is a coverage gap and not a wrong answer. Running the sema suite with the chain removed would confirm it.

## 4. The glued-bracket grid says it covers every binding head that reaches the sweep, but leaves some out, including one that is wrong

R3: a test checks less than it claims. In `42781f7ac`, at `crates/cst/tests/all/parser_diff_glued_brack_pat_grid.rs:2`.

**What goes wrong.** The module header says the grid runs "over every binding head that reaches the pattern parser's function-form promotion and curried-argument sweep". The boundaries.tsv row makes the same claim ("a closed table of the binding heads that reach ...").

Heads that reach the sweep but are not in HEADS:
- a property name before an accessor clause (`member this.P[b] with get() = 1`), whose cell would fail today (see the finding on decls_member.rs:1229);
- a `_` self-identifier (`member _.M[b] = 1`);
- a `global.` path (`let global.M.f[b] = 1`).

So the grid passes while its stated property is false. The commit message also says it crosses "12 binding heads"; the table has 14.

**Evidence.** HEADS (lines 19-34) has 14 rows. The members are `this.M@`, `static member M@`, `with get@` and `with set@ v`. No row puts `@` on a property name followed by `with`, and none has a `_.` or `global.` root.

pat.rs routes `global.` and `_.` heads into the same long-ident branch and sweep through `rooted_keyword_head`. decls_member.rs calls `sweep_curried_arg_pats` for every member head before it looks for `with`.

**Suggested fix.** Change "every binding head" to "a table of binding heads" in the header and the boundaries.tsv row, and correct the count in the message. Add the `member this.P@ with get() = 1` row with the parser fix.

**Second reader.** HEADS has 14 rows, and the commit message says 12. No row has an argument on a property name before `with`, and none has a `_.` or `global.` root. All three reach the sweep: pat.rs's rooted_keyword_head sends `global.`/`_.` heads to the long-ident branch, and parse_member_head_pat sweeps every member head before the caller looks for `with`. So the header's "every binding head that reaches ..." and the boundaries.tsv row's "closed table of the binding heads that reach" are false. The missing `member this.P[b] with get() = 1` cell would fail today, because we accept it and FCS rejects it (index 0). The grid therefore passes while the property it names is false, which AGENTS.md counts as a wrong harness.

## 5. The claim of exactly one diagnostic, with the following text unaffected, fails for a `let` return annotation inside an expression

R4: tidiness. In `56226917b`, at `crates/cst/src/parser/decls_type.rs:1297`.

**What goes wrong.** `let g () =\n    let inline f (x: ^a) : ^a when default ^a : int = x\n    f 1\n`. Outside `<...>` the lex filter opens a member context at `default`, so the inner binding closes with two DeclEnds. The let expression consumes one, finds the second where its body should start, and reports "expected expression after `let` binding" on top of the library-only error. `f 1` is then not the let's body. With `when ^a : comparison` in the same place the source parses cleanly with `f 1` as the body. The message claims, for `any when clause that reaches parse_typar_constraint`, exactly one diagnostic and that `the text after it parses as after any other constraint`. FCS's filter has the same arms, so FCS should also report more than the library-only error here (read from source, not run).

**Evidence.** pushes.rs pushes Context::MemberHead for TokenKind::Default when the head is not already a MemberHead; here the head is the inner LetDecl. The EQUALS + MemberHead arm replaces it with MemberBody and pushes a SeqBlock. At `f` (column 4) offside_pops.rs pops MemberBody with Virtual::DeclEnd and then LetDecl with another Virtual::DeclEnd. In expr_atom.rs, close_binder_binding eats one BlockEnd and one DeclEnd, and parse_let_or_use_expr then calls parse_bare_seq_body("expected expression after `let` binding"), which pushes that error because a DeclEnd is not an expression start. FCS: LexFilter.fs:2207 (DEFAULT pushes CtxtMemberHead), the `EQUALS, CtxtMemberHead` arm, and the CtxtMemberBody and CtxtLetDecl pops, which each insert ODECLEND. The one test of this position, diff_default_constraint_in_return_annotation, ends the file at the body. At EOF the MemberBody closes with no token (endTokenForACtxt gives None), so the second DeclEnd never appears.

**Suggested fix.** Narrow the claim in the message: the one-diagnostic and following-text statements hold inside `<...>` and in member and val signatures. In a `let`'s return annotation, `default` opens a member context in the lex filter, as in FCS, and what follows may carry further errors.

**Second reader.** The trace checks out. At `default` the head is the inner LetDecl, so pushes.rs:488-500 pushes MemberHead. The `=` then turns it into MemberBody plus a SeqBlock (pushes.rs:647-653). At `f` in column 4 the pops emit BlockEnd, then DeclEnd for MemberBody (offside_pops.rs:870-880), then a second DeclEnd for LetDecl (685-694). close_binder_binding eats one BlockEnd and one DeclEnd. parse_let_or_use_expr then finds no BlockSep, and parse_bare_seq_body meets the second DeclEnd and pushes `expected expression after let binding`. That contradicts the message's `exactly one diagnostic` and `the text after it parses as after any other constraint`, which it claims for any when clause reaching parse_typar_constraint. The only test of this position ends the file at the body. The label should be R4, not R2. FCS has the same arms (LexFilter.fs:2207, 2275, 2006, 1943), and its let grammar has no production that takes a second ODECLEND, so it should report an extra error too. The overclaim is in the commit message, not in a wrong answer. Running assert_asts_match_allow_errors on this source would settle whether the recovered trees also agree. If they differ, it is R2.

## 6. The TYPAR_CONSTRAINT docs still say `default 'a : t` has no parser surface

R4: tidiness. In `56226917b`, at `crates/cst/src/syntax/kinds.rs:1006`.

**What goes wrong.** A reader of SyntaxKind::TYPAR_CONSTRAINT is told the form is deferred, while the same file now defines DEFAULT_CONSTRAINT for it and the parser builds it. parse_typar_constraint's new doc comment sends readers to this entry for the supported forms, and the entry's list of shapes omits the new one.

**Evidence.** kinds.rs:1006 reads "Deferred (no parser surface yet): `default 'a : t` (library-only) and the self-constrained bare type." The commit edits kinds.rs only near line 3119. parse_typar_constraint's doc says "The supported forms (see [`SyntaxKind::TYPAR_CONSTRAINT`]) ... and the library-only default constraint `default 'a : t`". crates/cst/tests/all/parser_diff_module_structure.rs:1184 has the same stale line: "Deferred: `default 'a : t` (library-only error)".

**Suggested fix.** Delete the `Deferred` paragraph in kinds.rs (self-constraints are parsed too) and add the shape `[DEFAULT_TOK, TYPAR_DECL, COLON_TOK, DEFAULT_CONSTRAINT]` to the list. Drop `default 'a : t` from the comment in parser_diff_module_structure.rs.

**Second reader.** kinds.rs:1006 still says `Deferred (no parser surface yet): default 'a : t (library-only) and the self-constrained bare type`. The same file now defines DEFAULT_CONSTRAINT and the parser builds it. The new doc comment on parse_typar_constraint sends readers to this entry for the supported forms, and the entry's shape list omits this one. parser_diff_module_structure.rs:1184 has the same stale `Deferred: default 'a : t`. The commit made both false for `default`. The self-constraint half was already stale. This is documentation only.

## 7. The divergence ledger still lists our recovery from Query.fs's `default` constraint as a live divergence

R4: tidiness. In `56226917b`, at `docs/fcs-divergences.md:498`.

**What goes wrong.** The ledger introduces its list with "These remain divergent" and gives, as one cause, our parse of Query.fs losing members FCS keeps because of our recovery from the `default` constraint. This commit parses that constraint, so there is no recovery from it, and the commit's own manifest line has Query.fs exact.

**Evidence.** docs/fcs-divergences.md:497-499: "two more diverge the other way, our parse losing members FCS keeps (a depth limit in one, and our recovery from the `default` constraint `Query.fs` uses)." The commit moves `src/FSharp.Core/Query.fs` in parser_corpus_diff.txt from `both-reject divergent 206/206/207` to `both-reject exact 206/206/207`. The only docs file it edits is docs/parser-plan.md.

**Suggested fix.** Change the sentence to name only the depth-limit file and delete the Query.fs clause.

**Second reader.** docs/fcs-divergences.md:497-499, under `These remain divergent`, still names `our recovery from the default constraint Query.fs uses` as a cause of our parse losing members. This commit parses that constraint, and its own manifest line has Query.fs as `both-reject exact 206/206/207`, so the cause no longer exists. The commit did not touch this file. The paragraph's counts were already out of date: they describe a 4.6 sweep, while feature_gate_corpus.txt is now graded at 8.0 and no longer lists Query.fs. The sentence about the `default` recovery became false with this commit. This is documentation only.

## 8. Sema's inference-dump manifest pins a file whose parse this commit changes, and the sema and LSP suites were not reported as run

R4: tidiness. In `42781f7ac`, at `crates/sema/tests/manifests/infer_corpus_dump.txt:1636`.

**What goes wrong.** File: tests/FSharp.Compiler.ComponentTests/Conformance/LexicalFiltering/OffsideExceptions/RelaxWhitespace2.fs. Its `static member F[` and `G[` (lines 1499 and 1504) and `member _.F'[` and `G'[` (1529 and 1534) used to be recovery errors and now parse.

Inference types a `let` declaration only if no recovery error comes before its end. If those were the file's first errors, the module-level `let`s from line 2364 on start being walked, the file's digest changes, and CI's `sema infer-corpus-dump` step fails.

I could not tell from reading whether the file's one remaining error comes before line 1499. If it does, the line stays put. So this is an unchecked manifest, not a proven stale one.

**Evidence.** infer_corpus_dump.txt:1636 pins `RelaxWhitespace2.fs alone b0b8d0dedd72748e/42 dir bf99394497492193/42`. infer_corpus_dump.rs says "Files our parser recovers from are dumped too" and "Any byte of a file's dump that changes moves its line".

sema/src/infer/bindings.rs `let_binding` calls `type_let_decl` only when `recovery().clean_through(let_decl.syntax())`. recovery.rs `clean_through` requires every error span to start at or after the declaration's end.

This commit moves the same file in parser_corpus_diff.txt from 344/344/346 to 345/345/346.

The ticket lists the suites as borzoi-cst, borzoi-sema and borzoi. The message's "Run here" lists only borzoi-cst and the cst sweep steps, and does not say the other two were skipped, which the brief asks for.

**Suggested fix.** Before merging, run `bash tools/ci/corpus-sweeps.sh infer-corpus-dump` and the sema and lsp suites. Commit the line if it moves, or say in the message that they were not run.

**Second reader.** The reporting gap is certain. The ticket lists borzoi-cst, borzoi-sema and borzoi as suites. The message's "Run here" names only borzoi-cst and the cst sweeps, and does not say the other two were skipped, which the brief requires. The commit does change this file's parse (344 to 345 of 346), and infer_corpus_dump.txt:1636 is unchanged. Whether that line is stale can't be settled by reading. let_binding types a module-level `let` only if no recovery error comes before its end, so it depends on whether the file's one remaining error comes before line 1499. That looks unlikely: most shapes in the earlier modules recur in the function bodies from line 2364 on, so an unsupported one would probably damage more than one item. If the remaining error is later, `let`s from line 2364 on start being typed and the digest moves. Running `bash tools/ci/corpus-sweeps.sh infer-corpus-dump` on this commit would settle it.

## 9. Comments beside the changed conditions still describe only the paren marker, and two of the four changed sites can never see the bracket one

R4: tidiness. In `42781f7ac`, at `crates/cst/src/parser/pat.rs:382`.

**What goes wrong.** The code at these places now accepts either adjacency marker, but the comment on each still states the old condition:
- line 382: "An atomic-pat-start *or* the `HighPrecedenceParenApp` virtual";
- lines 461-474, the `sweep_curried_arg_pats` doc: only an adjacent paren is preceded by a marker, and only an adjacent paren after an atomic argument reports "Successive patterns", though `let f x[b] = 1` now does too;
- line 545: "an adjacent-paren `HighPrecedenceParenApp` virtual";
- line 1794: "or be the adjacent-paren `HighPrecedenceParenApp` virtual".

At the last two sites (`try_emit_active_pat_head` and `op_head_args_follow`) the head always ends in `)`. The lex filter emits the bracket marker only after an identifier, so the widened match there is unreachable.

**Evidence.** pat.rs:390, 486, 551 and 1807 all call `is_adjacent_app_marker`, which matches both markers. That helper's own doc (lines 42-50) says "The bracket marker only ever follows an identifier".

lexfilter/predispatch.rs emits `HighPrecedenceBrackApp` only under `if let TokenContent::Real(TokenKind::Ident | TokenKind::QuotedIdent) = &tt.token`.

**Suggested fix.** Put the plain `HighPrecedenceParenApp` match back at lines 551 and 1807, where the existing comments are then correct. Name both markers in the comment at 382 and in the `sweep_curried_arg_pats` doc.

**Second reader.** The comments are as reported. The one at pat.rs:382 names only the HighPrecedenceParenApp virtual. The sweep_curried_arg_pats doc describes only adjacent parens, both for the marker and for the "Successive patterns" error, though `let f x[b]` now reports it too. The comments in try_emit_active_pat_head and on op_head_args_follow also name only the paren marker, while the code beside each calls is_adjacent_app_marker. The brief asks for comments that describe the code as it is now. The unreachability claim is also right. predispatch.rs emits HighPrecedenceBrackApp only directly after an Ident or QuotedIdent. An active-pattern name ends in `)`, and an operator head ends in `)` or the glued `(*)` token, so the bracket marker can never follow either. The ticket did ask for the helper at all four sites, so widening those two was instructed and is harmless. The stale comments remain, and this is hygiene only, with no wrong answer.

