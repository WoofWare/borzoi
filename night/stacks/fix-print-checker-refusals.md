# Fix what the review found in `print-checker-refusals`

Stack `fix-print-checker-refusals`. Branch: `claude/night/fix-print-checker-refusals`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/print-checker-refusals.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/print-checker-refusals` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/print-checker-refusals
    git switch -c claude/night/fix-print-checker-refusals FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of print-checker-refusals`, so the coordinator knows you have finished.

## 1. Params now builds a parameter `p as x` beside another parameter binding `x`, which F# accepts and silently matches against the wrong value

R2: wrong on contrived input. In `c0e6ecd4d`, at `crates/print/src/tree.rs:1507`.

**What goes wrong.** I read this from FCS source and did not run it. Input: `let g (Some x, (Some y as x)) = y`, i.e. Params[Tuple[Ctor Some x, As{Ctor Some y, Var x}]]. The curried form `let f a (Some x) (Some y as x) = y` behaves the same.

FCS desugars the tuple form to `fun (_arg1, x) -> match _arg1 with Some x -> match x with (Some y as x) -> y`. The second element's match names its scrutinee `x`, and by then `x` is the first element's payload. The real second argument is never looked at: `g (Some (Some 1), (None : int option))` returns 1 instead of failing the match. No FS0038 is reported, because the shared set of names holds only `_arg1` and `x`.

Before this commit the tree refused the list as BoundTwice. Now Params::new returns Ok and the printer writes the text. That is the crate's own refusal reason 2 ("a program F# reads as another without an error"), and the same capture that `_argN` is still refused for. The commit message says FCS reports a name bound twice as FS0038. The Params documentation says such a parameter is checked "in a match of its own" and accepted, but not that the match can be on another parameter's value.

**Evidence.** - fsharp SyntaxTreeOps.fs, SimplePatOfPat: `SynPat.As(_, SynPat.Named(SynIdent(ident, _), ...))` gives `let item = mkSynIdGet m ident.idText`, and `fn` builds `SynExpr.Match(..., item, [clause p], ...)`.
- SimplePatsOfPat (tuple) and PushCurriedPatternsToExpr compose the matches with the earlier pattern outermost (`composeFunOpt rhsf rhsf'`, `List.foldBack`).
- CheckPatterns.fs, TcSimplePats: a group's own simple names are checked against each other. Names inside deferred patterns are added only afterwards, and only from the first parsed pattern (`augmentTakenNamesFromFirstGroup`, `pat :: _`).
- tree.rs, Params::new: the only check left is `spelled.into_iter().find(|n| is_generated_param_name(n.as_str()))`.
- print.rs prints `AsAlias::Var` bare, so the text is `... as x`.
- left_to_fcs.rs has only the order that is loud, `let g (x, (Some y as (x))) = x`. No row puts the deferred binder of `x` before the alias.

**Suggested fix.** Keep declining this one shape: Params::new refuses a parameter or tuple element `p as x` (through annotations) when another parameter or element also spells `x`. Add `let g (Some x, (Some y as x)) = y` to print_left_to_fcs.txt as a row, with a fresh-name twin, and give it as a second reason in the documentation.

**Second reader.** I could not refute this from source.

The tree now takes the list. Params::new (tree.rs) checks only is_generated_param_name, so Tuple[Some x, As{Some y, Var x}] is Ok. print.rs writes AsAlias::Var bare, as `as x`.

F# reads it as the report says:
- SimplePatOfPat strips the Paren. For `SynPat.As(_, SynPat.Named x)` it uses `x` itself as both the parameter and the match scrutinee, while `Some x` gets `_arg1`.
- composeFunOpt puts the earlier element's match outermost, giving `fun (_arg1, x) -> match _arg1 with Some x -> match x with (Some y as x) -> y`. The inner scrutinee is the first element's payload.
- No FS0038 arises. TcSimplePats' taken names for the group are only `_arg1` and `x`, and augmentTakenNamesFromFirstGroup runs after the group is bound.
- In the curried form with a leading `a`, only `a`'s names are added, so that is silent too.

This is the same capture that `_argN` is refused for. AGENTS.md reason 2 and ruling 3 require the tree to refuse a program F# silently reads as another. Before the commit it was refused as bound twice. The Params documentation says F# accepts a name bound twice across parameters, but not that it can match the wrong value.

It is slightly worse than reported. The lowering reads the source `(Some y as (x))` as Var x too. F# matches that source against its own `_argN`, so there the printing would silently mean something different from the file it was read from.

Running FCS on `let g (Some x, (Some y as x)) = y`, with annotations that make the types differ, would confirm it.

## 2. A bare alias name that VarName refuses is now lowered to `p as (name)`, which F# reads differently in a parameter: a text refused with FS0038 prints as an accepted program

R2: wrong on contrived input. In `ddfb2e469`, at `crates/cst/tests/all/print_roundtrip/lower.rs:1509`.

**What goes wrong.** At F# 6 or later, lower `let g (ō, (Some y as ō)) = ō` (ō is U+014D, an ordinary lower-case letter outside Latin-1).

F# reads the bare alias as a variable among the parameters and refuses the second `ō` with FS0038.

Our lowering: `VarName::new("ō")` fails, because its lists stop at `ÿ`. `AliasPat::new` now takes the name, so we print `let g ((ō), ((Some (y)) as (ō))) = (ō)`. F# reads the parenthesised alias as a pattern of its own, matched after the parameters. It accepts the program, and the result is the second `ō`.

Before this commit the lowering declined with `pat: an alias the tree refuses`. It should still decline. The same change makes a lone `let g (Some y as ō) = ō` print with a compiler-made parameter name in place of `ō`.

I read this from source and from the pinned mirror row. I did not run it.

**Evidence.** - lower.rs `as_alias`: it returns `AsAlias::Var` only if `VarName::new` succeeds, and otherwise calls `AliasPat::new(gate, p)`. It does not look at whether the source had parentheses.
- names.rs `VarName::new` accepts only ASCII non-capitals and `'ß'..='ÿ' | 'α'..='ω' | 'а'..='џ'`.
- The removed check in tree.rs, `[only] => !leads_stably_uppercase(only)`, refused `ō`. The new one is `VarName::new(only.clone()).is_ok()`.
- print.rs `Pat::As` prints `AsAlias::Var` bare and `AsAlias::Pat` through `self.pat`, in parentheses.
- FCS SyntaxTreeOps.fs `SimplePatOfPat` has an arm for `SynPat.As(_, SynPat.Named(SynIdent(ident, _), _, _, _), _)` that names the parameter after the alias. `As(_, Paren(Named))` falls to the last arm, which makes up a name.
- The repo already pins the mirror case. The row `issue 1445: an alias in a tuple parameter` (`let g (x, (Some y as (x))) = x`) has text=accepted and printing=FS0038, and the comment on `ALIAS_IN_A_PARAMETER` explains it.
- crates/print/AGENTS.md says a file printed from a refused program "fails to compile with that error, as the text it was read from does".

**Suggested fix.** In `as_alias`, decline a name written without parentheses (`NormalisedPat::Named`) that `VarName::new` refuses, as before. `_ as (Ā)` and the nested rows can stay built. The second half of `an_alias_of_a_variable_name_reads_as_a_variable`, which uses a bare ``_ as ``|x+y|`` ``, goes back to expecting a decline or uses the parenthesised spelling.

**Second reader.** I traced this by reading; nothing was run. `as_alias` drops the source's parentheses, and VarName::new refuses `ō` because its lists cover ASCII, 'ß'..='ÿ', basic Greek and basic Cyrillic only. AliasPat::new now refuses only what VarName::new takes, so it accepts `ō`. Before ddfb2e469, `!leads_stably_uppercase("ō")` made it refuse, and the lowering declined. The printer writes AsAlias::Pat through `self.pat`, giving `as (ō)`.

In FCS, pars.fsy makes a bare lower-case `ō` a SynPat.Named, and SimplePatOfPat has an arm for `As(_, Named)` that names the parameter after the alias. The text therefore binds `ō` twice among the parameters, which is FS0038. `As(_, Paren(Named))` falls to the last arm, which generates a name and matches the pattern apart, so the printing is accepted. The pinned row `issue 1445: an alias in a tuple parameter` shows the same split the other way round: `as (x)` is accepted and `as x` is FS0038.

No guard stops it: Params::new refuses only generated names. The REFUSED_APART exceptions cover only the `(x)` row. This breaks the rule in crates/print/AGENTS.md and left_to_fcs that a text and its printing are both refused or both accepted. The fault is in the test-side lowering, not in how the printer prints a given tree, and the input is contrived, so R2 fits. A left_to_fcs row for this text would confirm it.

## 3. refusals.rs silently misses refusing functions in an impl whose header wraps, and after a `Fn(..)` generic bound

R3: a test checks less than it claims. In `fec52189a`, at `crates/print/tests/all/refusals.rs:195`.

**What goes wrong.** Neither shape is in tree.rs today, but the test exists to catch future additions. (1) Add this to tree.rs, laid out as rustfmt writes a `where` clause or a long `for`: `impl<V: Version> TryFrom<Vec<ModuleDecl<V>>> for RecDecls<V>` / `where` / `    V: Version,` / `{` / `    type Error = OpPrefixedName;` / `    fn try_from(d: Vec<ModuleDecl<V>>) -> Result<Self, OpPrefixedName> {`. The header line has no `{`, so the impl is pushed at depth+1 and popped at the end of the same line. `try_from` is then seen outside any impl, is not `pub`, and is skipped. `the_tree_refuses_only_what_it_names` stays green with an unlisted refusal in the tree. A `pub fn new(..) -> Option<RecDecls<V>>` in such an impl is missed too, because the impl's own type is unknown. (2) `pub fn keep<F: Fn(&Ident)>(self, f: F) -> Result<Self, Ident>`: `find('(')` takes the bound's parenthesis as the parameter list, the text after it is `>(self, ...`, `strip_prefix("->")` gives None, and the function counts as returning nothing. In both cases the test should fail or panic.

**Evidence.** Lines 194-195: `if let Some((ty, is_trait)) = impl_header(line) { impls.push((ty, is_trait, depth + 1));`. Lines 230-233: `depth += opens - closes; while impls.last().is_some_and(|(_, _, d)| depth < *d) { impls.pop(); }`, which runs on the header line itself. `callable = public || in_impl.is_some_and(|(_, is_trait, _)| *is_trait)`. Line 129: `signature[f..].find('(')`. Line 148: `after.strip_prefix("->")?` returns None rather than panicking. The module doc says "A refusal added without a reason here fails it" (lines 11-12). The commit message says the reader collects "every function callable from outside it (... or a trait impl's method)" and "panics on a signature it cannot read". The sample in `the_reader_finds_each_kind_of_refusal` has only one-line impl headers and no `Fn` bound in a function's generics.

**Suggested fix.** Refuse loudly instead of parsing more: assert that a line `impl_header` accepts contains `{`, and panic in `returned` when the text after the parameter list starts with anything but `->`, `{`, `where` or `;`.

**Second reader.** Both traces are right. (1) `impl_header` accepts a header line with no `{` and pushes the impl at depth+1. The same iteration then runs `depth += 0` and pops it, because depth < d. `try_from` is then seen with `in_impl` None and `public` false, so it is skipped without a panic. A `pub fn new(..) -> Option<RecDecls<V>>` in such an impl is missed as well, because its own type is unknown. (2) For `pub fn keep<F: Fn(&Ident)>(self, f: F) -> Result<Self, Ident>`, `find('(')` lands on the bound's parenthesis. The text after the matching `)` is `>(self, ...`, so `strip_prefix("->")?` returns None, which counts as returning nothing. No other guard catches either shape: the sample test has only one-line headers and no `Fn` bound in a function's generics. Neither shape is in tree.rs today, where every impl header is on one line, so nothing is missed now. But the module doc says a refusal added without a reason fails the test, and `returned`'s doc and the commit message say it panics on a signature it cannot read. AGENTS.md calls a harness wrong if it can pass while the property it names fails, and this is ordinary rustfmt-laid-out Rust, not hostile input.

## 4. stack_bound's Decls site proves nothing at the two or-pattern positions: the sibling already holds `op_Addition` at the outermost level

R3: a test checks less than it claims. In `6e910d797`, at `crates/print/tests/all/stack_bound.rs:161`.

**What goes wrong.** Site::Decls with Shape::OrLeft or Shape::OrRight builds `((… | op_Addition) | op_Addition)`: every level's other side, the outermost included, is a bare `op_Addition`. `ModuleDecls::push` therefore answers OP_PREFIXED after reading one level. Suppose the walk for `op_` names dropped an or-pattern's left side, or returned at the first `op_` name found without descending. Both cells would still report the expected verdict and survive the probe stack. The module header says the opposite: a check that stopped near the top is caught because the nest binds `op_Addition` innermost, and the list 'must refuse it at every position'. For these 2 of 14 positions, neither the verdict nor the stack use shows that the walk reached the bottom.

**Evidence.** stack_bound.rs:155-162: `let side = || match beside { Beside::Named => leaf("y"), Beside::Op => var(OP) }`. Lines 206-207: `Shape::OrLeft => Pat::Or(boxed(inner), boxed(side()))` and `Shape::OrRight => Pat::Or(boxed(side()), boxed(inner))`. `nest` folds `around` over every level. Header lines 24-30 make the claim. At this commit the doc of `Beside::Named` states the property `Op` lacks: 'The side beside `(x, x)` binds no name twice, so a holder's refusal of that nest is of its innermost pattern'. The sibling was needed at this commit because `LinearPat::new` refused sides that bind different names. At the head of the branch `LinearPat::new` takes any pattern (tree.rs:1444), so that reason is gone.

**Suggested fix.** At the head, make `Beside::Op`'s other side `Pat::Wildcard` and drop 'so that the two sides bind the same' from its doc. If 6e910d797 lands alone, where the wildcard would be refused, narrow the header instead: say that the or-pattern positions do not show the walk reaches the bottom for this site.

**Second reader.** `Site::Decls` uses `Beside::Op`, so `Shape::OrLeft` and `Shape::OrRight` put a bare `op_Addition` beside the nest at every level, the outermost included. `op_prefixed_value` only asks whether any collected name starts `op_`, so the outermost sibling alone gives OP_PREFIXED. A walk that skipped the nested side, or stopped at the first `op_` name, would give the expected verdict and use no deep stack. No other assertion in the Decls cells checks the depth reached. The module header claims the innermost name is what catches a check that stops near the top, 'at every position', which is untrue for these 2 of 14 cells. The code at the head of the branch is the same. At 6e910d797 no other site covers this: the parameter sites' `(x, x)` nest is refused by the separate `bound` walk. At the head the gap is smaller, because `Params::new` uses the same `Pat::names` walk with `_arg1` innermost and an `(x, y)` sibling. That would catch a dropped or-side in `names`, but not an early stop in the list's own check. The product code is correct today: `names` pushes both sides of an or-pattern. The proposed fix works at the head, where `LinearPat::new` accepts any pattern. At 6e910d797 the wildcard side would be refused, as the report says.

## 5. At F# 4.6 the typed generator still relies on ListComp::new's checker-only refusal (FS0035), contrary to the claim

R3: a test checks less than it claims. In `ebd92949b`, at `crates/cst/tests/all/print_roundtrip/typed.rs:2416`.

**What goes wrong.** Version 4.6, a list body with no `yield`, such as `[ if (c) then (u) ]` or `[ (u); if (c) then (u) ]`. At 4.6 `comp` always has `implicit = false`. `stmt` then draws unit expression statements, and `if` statements whose branches may be only those. F# 4.6 refuses such a body with FS0035. No rule in typed.rs keeps it out: at this commit the draw is silently dropped by `ListComp::new(c).ok()`. The commit says no constructor's refusal filters a draw except `ListComp::new` on a literal's elements, and that a draw relying on any other refusal panics naming itself. This draw does neither.

It matters at the head of the branch. 6c3fa2402 deletes the `if` half of `is_literal_shaped` and adds the missing rule to statements.rs only (`refused_before_implicit_yields`). So at head the 4.6 generator can hand these files to FCS as programs that must check. `every_typed_file_checks` and its freshly seeded deep twin at 4.6 can then fail with FS0035 on a file the generator should not draw.

**Evidence.** typed.rs at ebd92949b, list_body: `.prop_filter_map("a literal's elements, or refused", |c| { ListComp::new(c).ok() })`. The module doc says: "Two refusals it still asks of the tree, as they keep out text that would read back as another tree: a body of a literal's elements ([`ListComp::new`]) and a single name after `as`".

tree.rs at the same commit, is_literal_shaped: `Stmt::IfThenElse { .. } => deprecated_if && yield_free_stmt(s)`, with `deprecated_if = V::ImplicitYield::WITNESS.is_none()`. ListComp's doc says F#'s checker "refuses it (FS0035)". That is a checker refusal, not text that reads back as another tree.

The stack's own table pins the refusal: `is_literal_shaped: an if before implicit yields @ 4.6 text=FS0035`.

At head, `is_literal_shaped` has only the `Stmt::Expr` arm, typed.rs:2416 is unchanged, and typed.rs has no mention of FS0035 or a yield-free rule. statements.rs:448 has one, and its `refused_lists` holds FCS to refusing each such body.

**Suggested fix.** In `list_body`, before `ListComp::new`, filter with the rule statements.rs already has (`refused_before_implicit_yields`), made visible to typed.rs. Then the `.ok()` drops only a literal's elements, as the doc claims.

**Second reader.** Confirmed by reading. At 4.6 `comp` fixes `implicit = false`. `stmt` still draws unit expression statements (weight 4) and `IfThenElse` statements whose branches are again such bodies (weight 2). `list_body` filters only with `ListComp::new(c).ok()`, under the label "a literal's elements, or refused". At ebd92949b, `is_literal_shaped` also refuses a yield-free `if` when `ImplicitYield` is absent, so that draw is dropped silently.

The module doc justifies the `ListComp` exception as text that would read back as another tree. That is false for the `if` half: it is a checker refusal, and the stack's own table shows it as FS0035 at 4.6. At head the same row says `ours=built; printing=FS0035, reads back`.

At head the `if` half is gone from `is_literal_shaped`. The replacement rule, `refused_before_implicit_yields`, is private to statements.rs, and 6c3fa2402 changed only a doc comment in typed.rs. No other guard exists: `statement_fits` looks only at expression statements, and `failures()` counts every error. The 4.6 typed run can therefore draw a file FCS refuses, which would fail the freshly seeded deep twin.

The commit says the 4.6 deep run passed. That shows the draw is rare for a seed, not that it is excluded. A deep 4.6 run with a larger BORZOI_PRINT_CASES, or a census of drawn list bodies through `refused_before_implicit_yields`, would show how often it happens.

## 6. The new rules count an or-pattern's name twice, so valid or-patterns that bind a name are no longer drawn

R3: a test checks less than it claims. In `ebd92949b`, at `crates/cst/tests/all/print_roundtrip/typed.rs:3742`.

**What goes wrong.** 1. A module whose only declaration is `let ((x | x) : int) = (1 : int)`. `values_named` returns [x, x], so `declares_apart` is false for that single declaration. `decls` therefore never draws a module-level pattern `let` holding an or-pattern that binds a name.

2. `((x | x) | x)` anywhere, for example in a match clause. `sides_alike` sees the left side spell [x, x], finds `ls.len() != ln.len()`, and refuses it. No nested or-pattern that binds a name is drawn at any site.

3. `[<CompiledName "Cn">]` on `let (x | x)`. `compiled_name_fits` counts two names where one is bound.

F# binds `x` once in each. Before this commit the tree's constructors admitted 1 and 2, and the generator drew them. The typed check has silently lost these shapes, although the message says an or-pattern is counted once and the module doc says the syntax is drawn as freely as the tree allows.

**Evidence.** `spelled_binders`: `Pat::Or(l, r) => { spelled_binders(l, out); spelled_binders(r, out); }`. `values_named` calls it for `BindingHead::Pattern`, and `declares_apart` requires `distinct(&values)`. `sides_alike` requires `ls.len() == ln.len() && rs.len() == rn.len()` over the same function. `compiled_name_fits` tests `names.len() < 2` over it. Only `binds_apart` uses the `once_per_or` walk.

The generator does produce these shapes. `pat_raw` has an alternative `Pat::Or(Box::new(l), Box::new(r))` whose sides bind the same names. Module pattern `let`s draw `param::<V>(&t, &s, 2)`, and the pattern under `|` is itself drawn by `pat`, which may be another or-pattern.

Previously `decls` filtered with `list.push(decl.clone()).is_ok()`. tree.rs's `Binding::claims` deduplicated a pattern's names (`filter(|n| seen.insert(n.clone()))`), and `bound_apart` took the union of an or-pattern's sides.

**Suggested fix.** Use `once_per_or` instead of `spelled_binders` in `values_named` and `compiled_name_fits`. In `sides_alike`, compare the two sides' name sets and drop the length checks, since `binds_apart` already finds a name bound twice within a side if each side is walked with `once_per_or`.

**Second reader.** Confirmed by reading. `spelled_binders` pushes both sides of `Pat::Or`, and three rules use it.

1. `values_named` gives [x, x] for a module-level `let ((x | x) : int) = ...`. `declares_apart` then finds the single declaration not distinct, and `decls` filters it out.
2. `sides_alike` compares `ls.len() == ln.len()`, so an or-pattern with a name-binding or-pattern as a side is refused. `pat` applies `binds_apart`, so this holds at every site.
3. `compiled_name_fits` counts two names for `let (x | x)`.

The generator does produce these shapes: `pat_raw` has an alternative whose two sides bind the same names, with `p` itself drawn by `pat`, and module pattern lets use `param(.., 2)`.

The parent commit admitted 1 and 2. `Binding::claims` deduplicated a pattern's names with `seen.insert`, and `bound_apart` took the union of an or-pattern's sides. F# binds one `x` in each.

Nothing records the narrowing. The commit says an or-pattern is counted once, and the module doc says the syntax is drawn as freely as the tree allows. The or-pattern census test looks at `pat` directly and needs only some binding or-patterns, so it does not notice. The effect is lost checker coverage in a test generator, not a wrong product answer. Local lets, parameters and match clauses still draw un-nested binding or-patterns.

## 7. stack_bound's declaration-list site passes on or-patterns without reading the depth, using a workaround this commit made unnecessary

R3: a test checks less than it claims. In `c0e6ecd4d`, at `crates/print/tests/all/stack_bound.rs:149`.

**What goes wrong.** For Site::Decls with Shape::OrLeft or Shape::OrRight, the nest puts `op_Addition` on the other side of the or-pattern at every level, not only innermost. If the list's check stopped after a few levels, it would still find `op_Addition` near the top, answer OP_PREFIXED and pass. The module documentation says the innermost name exists because "a check that stopped near the top would survive any stack", and that the list "must refuse it at every position". For these two positions that shows nothing.

The parameter sites do cover the same `Pat::names` walk with a clean other side, so the gap matters only if the two checks stop sharing it.

**Evidence.** - stack_bound.rs: `Beside::Op => var(OP)` is the `side()` used in `Shape::OrLeft => Pat::Or(boxed(inner), boxed(side()))` and in OrRight.
- The comment gives the reason "so that the two sides bind the same". That was needed only while `LinearPat::new` refused or-pattern sides binding different names.
- In this commit `LinearPat::new(pat)` takes any pattern (`LinearPat(pat)`), and the commit edits the neighbouring `Beside::Named` comment but keeps `Beside::Op`.

**Suggested fix.** Delete `Beside`. Nest every site with the `Named` surroundings (`(x, y)` and `a{level}`, none of which starts with `op_`), so the sites differ only in the innermost pattern, `(x, _arg1)` or `(x, op_Addition)`.

**Second reader.** Confirmed in stack_bound.rs. Site::Decls uses Beside::Op, whose `side()` is `var(OP)`, so for OrLeft and OrRight every level has `op_Addition` beside the nest. A check that stopped after the first level would still answer OP_PREFIXED.

That contradicts the module documentation, which says the innermost name is there because a check that stopped near the top would survive any stack, and that the list must refuse it at every position.

The stated reason, that the two sides bind the same, no longer matters because LinearPat::new takes any pattern. The Named surroundings hold no `op_` name, so they would work here.

Today nothing is hidden. op_prefixed_value collects every name through the same iterative Pat::names that the parameter sites cover with clean surroundings. It is a small gap in what the test shows, not a product bug.

## 8. `every_admitted_alias_checks` skips the bare names this commit newly admits, though its doc says it grades every name AliasPat admits but an active pattern's

R3: a test checks less than it claims. In `ddfb2e469`, at `crates/cst/tests/all/print_roundtrip/typed.rs:4163`.

**What goes wrong.** `AliasPat::new` now takes a bare single name such as `ʕ` or U+A7CF, both of which are in `CANDIDATES`. Before this commit it refused them.

`reads_alike` is false for them, so the test drops both the bare and the annotated form. If `_ as (ʕ)` failed to round-trip or to check, this test would still pass.

The doc comment says each name `AliasPat::new` admits is graded except an active pattern's spelling, and that only "an annotated name" with an uncertain initial is left out. The inline comment says `left_to_fcs` holds a row of each. Its only uncertain initial is `Ā`, and that row is pinned as reading back, so it is not one the two parsers disagree on.

**Evidence.** - typed.rs doc comment: "each name [`AliasPat::new`] admits as a pattern, at preview, but one spelled as an active pattern's … An annotated name whose initial our parser and FCS read differently (#1053) is left out."
- Code below it: `if reads_alike(n) { vec![bare, typed] } else { vec![] }`.
- `CANDIDATES` includes "ʕ" and "\u{A7CF}". Neither is in `VarName::new`'s character list or `leads_stably_uppercase`'s.
- left_to_fcs.rs has only `_ as (Ā)` and `_ as (y, Ā)` for uncertain initials.
- The commit message does say "bare or annotated", so only the comments are wrong.

**Suggested fix.** Narrow the doc comment to say that a name with an uncertain initial is left out both bare and annotated (#1053). Change the inline comment to say `left_to_fcs` holds a row for `Ā` only.

**Second reader.** `reads_alike` is false for `ʕ` and U+A7CF: neither is ASCII, neither is in VarName::new's lists, and neither is a stable capital. The closure then returns an empty vector, which drops the bare form as well as the annotated one. AliasPat::new now admits both bare forms, where the old capital rule refused them. The doc comment says every name AliasPat::new admits is graded except an active pattern's spelling, and that only "an annotated name" with an uncertain initial is left out. So the test grades less than its doc says. left_to_fcs has only `Ā` rows for an uncertain initial after `as`, so these two candidates are graded nowhere as aliases. The commit message does say "bare or annotated", so correcting the comments is enough.

## 9. The statement table's module doc still says a parenthesised `if` in a builder fails there, but the table now filters it out

R3: a test checks less than it claims. In `6c3fa2402`, at `crates/cst/tests/all/print_roundtrip/statements.rs:17`.

**What goes wrong.** After this commit `StmtExpr::<InBuilder>::new` takes an `if`, so the types do allow a parenthesised `if` in a builder, and F# refuses it with FS0792.

The module doc names exactly that case as one the table catches: "a statement the types allow somewhere F#'s checker refuses it (`return` in a list, a parenthesised `if` in a builder) fails here".

It no longer does. `simple()` leaves the statement out in a builder, and in a list before F# 4.7. `refused_before_implicit_yields` also leaves out list bodies the types take.

**Evidence.** - statements.rs lines 16-18 hold the quoted sentence, unchanged by the commit.
- `simple()` now pushes the parenthesised `if` and `( * )` only under `if !needs_parentheses::<V, K>(&e) || K::ParenExpr::<V>::WITNESS.is_some()`.
- `InBuilder::ParenExpr` is `Unavailable`, so neither reaches the table in a builder.
- `table()` and `collections_before_a_sign()` add `.filter(|c| !refused_before_implicit_yields(c))`.

**Suggested fix.** Reword the module doc: drop the parenthesised `if` example, and say the table leaves out, by its own rules, the parenthesised statements and F# 4.6 list bodies the tree takes and F# refuses.

**Second reader.** The module doc (statements.rs lines 16-18) still says a parenthesised `if` in a builder, if the types allow it, "fails here". Since 6c3fa2402, StmtExpr::<InBuilder>::new takes an `if`, so the types do allow it. `simple()` now pushes it only if `!needs_parentheses(&e) || K::ParenExpr::WITNESS.is_some()`. InBuilder::ParenExpr is Unavailable, so the table never holds it in a builder and cannot fail on it. Before the commit the table took whatever StmtExpr::new accepted, so the sentence was true then. The local comment in `simple()` states the exclusion, but the module doc contradicts it. The exclusion itself is right; only the doc's claim about what the table catches is wrong.

## 10. left_to_fcs.rs's new module doc says the lowering pre-empts two causes, but it still pre-empts two more that the commit says it no longer checks

R4: tidiness. In `fec52189a`, at `crates/cst/tests/all/print_roundtrip/left_to_fcs.rs:28`.

**What goes wrong.** The rows `admitted_anywhere: a recursive (_)` (`let rec (_) = 1`), `ValueInNamespace: (())`, `ValueInNamespace: do (())` and `ValueInNamespace: (do ())` are declined by the lowering's own checks at every version, and no constructor sees them. The doc says the lowering reads only two causes first (a list of plain elements, an alias of one name). The old text named the parenthesised `_` and the namespace check; this commit deleted both. A reader of these four `declined` rows would look for a refusal in tree.rs that isn't there.

**Evidence.** New doc: "the lowering reads two causes before the tree's constructor sees them: it reads a list of plain elements as ... and an alias of one name as a variable". lower.rs `let_bindings` still has `if (is_rec || in_rec_module) && bindings.iter().any(|b| is_parenthesised_wildcard(&b.pat)) { ... return decline("pat: a parenthesised `_` binding in a recursive group"); }`. lower.rs `file` still partitions on `namespace_takes` and drops with `Decline("namespace: a unit in parentheses")` (line 175). The manifest pins `admitted_anywhere: a recursive (_) @ 11.0 text=FS3521; ours=declined(pat: a parenthesised `_` binding in a recursive group)` and `ValueInNamespace: (()) @ 11.0 text=FS0201; ours=declined(namespace: a unit in parentheses)`. The commit message says the doc drops "the namespace and recursive-group checks it no longer makes".

**Suggested fix.** Add to the paragraph that the lowering itself declines a parenthesised `_` in a recursive group and a parenthesised `()` or `do ()` in a namespace, because the printer writes them bare and F# would accept that.

**Second reader.** At this commit lower.rs still declines a parenthesised `_` in a recursive group (`let_bindings`, line 440) and a parenthesised `()` or `do ()` in a namespace (`namespace_takes`, lines 170-176 and 271). The manifest pins all four rows as `declined(...)` with those reasons, although FCS's checker is what refuses the texts (FS3521, FS0201). The new module doc says the lowering reads two causes first, and names only the list of plain elements and the alias of one name. The commit message says the lowering no longer makes the namespace and recursive-group checks, which is untrue for these remaining parts. The old doc did name the parenthesised `_`, so the commit removed a statement that was still true. The best defence is that no constructor would refuse these four, so they are not strictly pre-empted. That does not rescue the paragraph, whose purpose is to say which `ours` entries come from the lowering and not from the tree. The decline strings in the manifest limit the harm, so this is a small documentation error.

## 11. The contract says the tree holds everything else F#'s checker refuses, but the name types it is built from refuse checker-only errors, and names F# accepts

R4: tidiness. In `fec52189a`, at `crates/print/AGENTS.md:153`.

**What goes wrong.** `type T = | foo` is FS0053 from F#'s checker only, and `type ``a.b`` = int` is FS0883 from the checker only. Neither can be built: `UnionCase::new` takes a `UnionCaseName`, whose constructor refuses `foo`, and `TypeDefn::new` takes an `EntityName`, which refuses `a.b`. `type T = 零 | 一`, which F# accepts, can't be built either. None of these refusals has one of the three stated reasons. AGENTS.md says "Everything else F#'s checker refuses, the tree holds" and lists a union case's cases among what it holds. lib.rs's crate doc says "the tree refuses a value only where" one of the three reasons applies and that AGENTS.md "lists each refusal". The exception is recorded only in the commit message.

**Evidence.** names.rs `EntityName::new`: `if ident.as_str().contains(ENTITY_NAME_REFUSED) { Err(ident) }`, documented as "the characters F#'s checker refuses there (FS0883)". `UnionCaseName::new` admits only `leads_uppercase(&name)` or `op_Nil`/`op_ColonColon` (FS0053), and its doc says F# 7 also admits a lower-case case under `RequireQualifiedAccess` but "the name refuses it". left_to_fcs.rs uses `type T = 零 | 一` as a prelude under rows whose text FCS accepts. The commit message says "Left out: names.rs still refuses some names F#'s checker alone refuses (FS0883 ..., FS0053 ...)". A search of crates/print/AGENTS.md finds neither code.

**Suggested fix.** Narrow the claim with one sentence in "What the tree refuses": the name types in `names` also refuse some names only F#'s checker refuses (FS0883, FS0053) and some capitals or caseless initials it accepts. Say "a constructor in `tree`" rather than "the tree" in lib.rs.

**Second reader.** AGENTS.md says without qualification "Everything else F#'s checker refuses, the tree holds", and lists a union case's cases among what it holds. `UnionCase::new` takes a `UnionCaseName`, and `TypeDefn` is built from an `EntityName`. `UnionCaseName::new` refuses `foo` (FS0053) and `EntityName::new` refuses `a.b` (FS0883), and both docs give F#'s checker as the reason. So neither program can be held, and neither refusal is on the list or has one of the three reasons. `leads_stably_uppercase` also refuses `零`, while the manifest pins texts checked after the prelude `type T = 零 | 一` as accepted. lib.rs says "the tree refuses a value only where ..." and that AGENTS.md lists each refusal. Leaving names.rs's behaviour alone was a deliberate scope choice, recorded in the plan and the commit message. But crates/print/AGENTS.md mentions neither code, so the contract as written is false. Only the wording is at fault, not the refusals. The earlier sentence "a constructor in `tree` refuses" is correctly scoped; the "Everything else" sentence and lib.rs are not.

## 12. AGENTS.md says the typed generator expects every constructor to accept its draws, but it still filters on two constructors' refusals

R4: tidiness. In `fec52189a`, at `crates/print/AGENTS.md:28`.

**What goes wrong.** When the generator draws a list comprehension whose body is all plain expressions, or a single name after `as`, `ListComp::new` or `AliasPat::new` refuses it and `.ok()` discards the draw silently. The new sentence says the generator "expects every constructor it calls to take what they admit", so a reader would believe that a widened refusal in either constructor makes the generator panic. It would only thin out the draws.

**Evidence.** typed.rs line 2416, inside `prop_filter_map("a literal's elements, or refused", ...)`: `ListComp::new(c).ok()`. typed.rs line 961: `AliasPat::new(gate, q).ok()?`, under the comment "the refusal the generator still asks the tree for". typed.rs's own module doc states the exception: "Two refusals it still asks of the tree ... ([`ListComp::new`]) and a single name after `as` ([`AliasPat::new`])".

**Suggested fix.** Add "but `ListComp::new` and `AliasPat::new`, whose refusals it filters by" to the sentence.

**Second reader.** The sentence says the generator "expects every constructor it calls to take what they admit". In typed.rs, `list_body` filters with `ListComp::new(c).ok()`, and the alias branch uses `AliasPat::new(gate, q).ok()?` for a single name. Other calls, such as `Params::new`, `StmtExpr::new` and `AliasPat::new` on any other pattern, use `.expect(OWN_RULE)`. So for these two a refusal discards the draw and does not panic. typed.rs's own module doc makes the same claim and then states exactly these two exceptions, which AGENTS.md leaves out. One qualification: a widened `AliasPat::new` refusal of a pattern other than a single name would still panic, so the silent thinning applies to `ListComp::new` and to single names after `as`. The sentence is still inaccurate as written, though minor.

## 13. AGENTS.md describes the table by what the tree "used to refuse"

R4: tidiness. In `fec52189a`, at `crates/print/AGENTS.md:194`.

**What goes wrong.** The new paragraph opens "What F# says of each program the tree used to refuse, and of each it still does, is pinned ...". That defines the table's contents by the previous version of tree.rs, which a reader of the current code can't see. The repo's rule is that comments describe the current state and not the history.

**Evidence.** crates/print/AGENTS.md line 194: "What F# says of each program the tree used to refuse, and of each it still". Root AGENTS.md, "Comments": "Comments describe the code's *current* state, not the history of how it got there. Avoid phrasing framed as a delta from a previous version". The same commit words it without history in left_to_fcs.rs: "one row per cause F#'s checker or the tree refuses".

**Suggested fix.** Reuse the wording from left_to_fcs.rs: "What F# says of each program its checker or the tree refuses is pinned beside what the lowering builds".

**Second reader.** Line 194 of crates/print/AGENTS.md, added by this commit, reads "What F# says of each program the tree used to refuse, and of each it still does, is pinned". That defines the table by an earlier version of tree.rs, which a reader of the current tree cannot see. The root AGENTS.md says to describe the current state and to avoid "phrasing framed as a delta from a previous version". The best defence is that the rule sits under "Comments" and this is a Markdown document. But its stated reason, that such text goes stale and the diff already records the change, applies equally here, and a search for similar phrasing found no other such sentence in the crates' AGENTS.md files. The same commit describes the same table without history in left_to_fcs.rs ("one row per cause F#'s checker or the tree refuses"). It is a wording nit with no effect on behaviour.

## 14. The claim that FCS reports every name clash as FS0037 except in four recursive shapes is false: a type's CompiledName after an entity of that name is accepted in any list

R4: tidiness. In `6e910d797`, at `crates/print/AGENTS.md:137`.

**What goes wrong.** `type X = | A` then `[<CompiledName("X")>] type Z = | B`, in an ordinary non-recursive list. Both types compile to `X`. The list now holds them, and FCS's checker reports nothing at any version. AGENTS.md and the commit message say two declarations that claim one name are reported as FS0037 'but for four shapes of a recursive group'. This shape is neither recursive nor listed. The same goes for a CompiledName type before a ModuleSuffix module of its name. It is the same kind of clash as the listed `type XException` before `exception X`, where a compiled name meets another entity's name. A reader relying on the list would expect a checker error here and get none; at best the assembly writer fails.

**Evidence.** The commit's own manifest, crates/cst/tests/manifests/print_left_to_fcs.txt, has `MayDuplicateEntity @ <every version>  text=accepted; ours=built; printing=accepted`, and the same for `issue 1434 4: a CompiledName type after an entity` and `issue 1434 4: a CompiledName type before a ModuleSuffix module`. The deleted duplicates.rs `over_refused` listed it apart from the four: 'a type whose attribute may rename it after an entity of that name'. In F# source, CheckDeclarations.fs:4404 checks a type by `tycon.LogicalName` only, while `AllEntitiesByCompiledAndLogicalMangledNames` (TypedTree.fs:2233) indexes earlier entities by both names. So the clash is seen in one order only.

**Suggested fix.** In AGENTS.md, add this shape to the accepted ones (a type whose `CompiledName` is the name of an entity before it, or of one after it in a recursive group), or drop the count and say 'but for the shapes print_left_to_fcs.txt pins as accepted'. Correct the same sentence in the commit message.

**Second reader.** The commit's own manifest contradicts the sentence. `type X = | A` then `[<CompiledName("X")>] type Z = | B` (rows `MayDuplicateEntity` and `issue 1434 4: a CompiledName type after an entity`) is `text=accepted; printing=accepted` at every version, in an ordinary non-recursive list. `issue 1434 4: a CompiledName type before a ModuleSuffix module` is also accepted. F# does apply the attribute to types (`tycon.SetCompiledName`, CheckDeclarations.fs:3009), so both types really compile to `X`. The duplicate check uses only the new type's `LogicalName`, so it misses this order. The deleted `over_refused` listed this shape separately from the four recursive ones, and issue 1434 item 4 records it. It cannot be excused as 'not claiming one name', because two of the four listed shapes (`type XException` before `exception X`, and `XModule` beside a ModuleSuffix `X`) are also compiled-name clashes. The commit message says FCS reports 'each clash as FS0037, except four shapes in a recursive group'. AGENTS.md says the same, and at the head it reads 'but for four shapes'. The wrong count was copied from the ticket's claim. Building the tree is right under the ruling on issue 1780, so only the documentation is wrong.

## 15. Comments in typed.rs and lower.rs still describe the duplicate-name refusal this commit deletes

R4: tidiness. In `6e910d797`, at `crates/cst/tests/all/print_roundtrip/typed.rs:3231`.

**What goes wrong.** The doc of the typed generator's `decls` says each declaration is 'one the tree admits after them ([`ModuleDecls::push`]): the names they declare are drawn freely, so it is the tree that refuses two of one.' After this commit `ModuleDecls::push` takes two declarations of one name. What keeps them apart is the generator's own `declares_apart` filter, a few lines below. A reader who believed the comment could remove that filter as redundant, and the generator would then draw files FCS refuses with FS0037. Similarly, lower.rs:1740 keeps the test `a_list_keeps_whole_what_lowers_beside_what_does_not` with the reason 'whole, though a prefix of it clashes'. The whole-list attempt it guarded is deleted and no prefix can be refused for a clash, so its input no longer exercises anything particular.

**Evidence.** typed.rs:3230-3233 is unchanged at the head of the branch, while the filter in the same function is `list.push(decl.clone()); declares_apart(&list)` on a plain Vec. tree.rs `ModuleDecls::push` refuses only `decl.op_prefixed_value()`. The commit deletes the `ModuleDecls::new(all)` whole-list attempt from `decls_lossy` but leaves the test and its comment at lower.rs:1740-1751.

**Suggested fix.** Reword the `decls` doc to 'each one [`declares_apart`] admits after them: the names are drawn freely, and FCS refuses two of one (FS0037)'. Delete the lower.rs test, or drop its comment about the clashing prefix.

**Second reader.** The main half is confirmed. The doc on `decls` in typed.rs says each declaration is one 'the tree admits after them ([`ModuleDecls::push`])' and 'it is the tree that refuses two of one'. After 6e910d797 `ModuleDecls::push` refuses only an `op_`-prefixed value, so that is false. The generator's own `declares_apart` filter, on a plain Vec, is what keeps duplicates out. This commit removed the behaviour the comment describes, edited the same file, and left the comment, which is unchanged at the head. AGENTS.md requires comments to describe the code's current state. The lower.rs half is weaker. Its comment, that the F#-accepted list is taken whole 'though a prefix of it clashes', is still true of F#'s checker, and the test still passes and checks that three declarations are kept. But the whole-list attempt it guarded in `decls_lossy` was deleted, and no prefix can now be refused for a clash, so the stated reason no longer relates to anything in the lowering. No wrong answer results from either.

## 16. The doc of `decls` still says the tree refuses two declarations of one name

R4: tidiness. In `ebd92949b`, at `crates/cst/tests/all/print_roundtrip/typed.rs:3230`.

**What goes wrong.** A reader of `decls` is told that each declaration is "one the tree admits after them ([`ModuleDecls::push`])" and that "it is the tree that refuses two of one". This commit replaced that `push` filter with `declares_apart`, so the generator's own rule does it. At the head of the branch the tree admits two declarations of one name, so the comment is wrong about the tree as well.

**Evidence.** typed.rs:3230-3233: "each one the tree admits after them ([`ModuleDecls::push`]): the names they declare are drawn freely, so it is the tree that refuses two of one." The body below it, changed by this commit, is `list.push(decl.clone()); declares_apart(&list)` on a plain `Vec`.

**Suggested fix.** Reword the sentence: each declaration is one `declares_apart` takes after the ones before it, as the names are drawn freely.

**Second reader.** Confirmed. The doc of `decls` still says each declaration is "one the tree admits after them ([`ModuleDecls::push`])" and that "it is the tree that refuses two of one". The body pushes onto a plain `Vec` and calls the generator's own `declares_apart(&list)`. That was the change this commit made. A later commit in the stack (6e910d797, "leave names declared twice in a list to the compiler") makes the statement wrong about the tree too. It is a stale comment only, against the repository's rule that comments describe the current state.

## 17. The verdict table's test claims every spelling of Verdict is one FCS grades, which the new `printing-unanswered` breaks

R4: tidiness. In `d17ce77c7`, at `crates/cst/tests/all/print_roundtrip/check_level.rs:1186`.

**What goes wrong.** The commit adds `Verdict::PrintingUnanswered`, spelled `printing-unanswered`. `every_part_of_a_verdict_is_in_some_pair` says each spelling of `Verdict` is one FCS grades in some pair. Its hand-written `wanted` list does not include the new spelling and no pair in PAIRS has it, so the test passes while its stated property is false. The only test of the new spelling builds the `Check::Unanswered` by hand, not from an oracle answer.

**Evidence.** The doc: "Every part of a verdict is one some pair's verdict has, so each currency tells some pair apart and each spelling of [`Verdict`] is one FCS grades." The code: `let wanted = ["same", "printing-errors", "differ", "warnings"]` chained with the currencies' names. `a_printing_the_oracle_refuses_compares_as_unanswered` uses `Check::Unanswered(format!("{UNANSWERED}M:Checked.U.Equals"))`. A search for `printing-unanswered` finds only the Display arm, that test and the docs.

**Suggested fix.** Narrow the doc sentence to exclude `printing-unanswered`, naming the test that holds it.

**Second reader.** Confirmed. The doc of `every_part_of_a_verdict_is_in_some_pair` says "each spelling of [`Verdict`] is one FCS grades". d17ce77c7 added `Verdict::PrintingUnanswered`, spelled `printing-unanswered`. The hand-written `wanted` list is still `same`, `printing-errors`, `differ`, `warnings` plus the currency names, and no pair has the new spelling, so the test passes while its stated property is false.

The spelling's only test, `a_printing_the_oracle_refuses_compares_as_unanswered`, builds `Check::Unanswered` by hand. The gap is small: a separate test holds that a real oracle refusal becomes `Check::Unanswered`, and the hand-built one holds `compare`'s arm, so both halves are covered. What is wrong is the doc sentence, so R4 is right.

## 18. Params' documentation says it refuses a generated name spelled "anywhere", but the check sees only single-segment names

R4: tidiness. In `c0e6ecd4d`, at `crates/print/src/tree.rs:1483`.

**What goes wrong.** With `let _arg1 = Some 3` in scope and the active pattern `Keep` taking an expression, take `let f (Keep _arg1.Value (y : int)) (Some (q : int)) = y`. The parameters spell `_arg1`, and F# numbers parameters from the last, so `_arg1.Value` reads the second parameter rather than the module's value. Params::new accepts the list. `Keep (_arg1 3) y` is also accepted, because a constructor pattern's head is not collected.

The code did the same before this commit, and the paragraph "That is all it keeps out" does leave uses of such names out. But the sentence "a parameter that spells, anywhere, a name FCS gives a parameter it makes itself", and the same claim in the commit message, are not what the code does.

**Evidence.** - tree.rs, Pat::names: `Pat::Name(path) => { if let [only] = path.segments() { out.push(only.clone()); } }`.
- Same function: `Pat::Ctor { exprs, last, .. }` drops the constructor's name.
- Params::new tests only what `names` collected.

**Suggested fix.** Narrow the sentence to "a parameter holding, as a single name, a name FCS gives...".

**Second reader.** The code does what the report says. Pat::names pushes a Pat::Name only when it has one segment, and drops a Ctor's name. So `_arg1.Value` as an active pattern's argument, or `_arg1` as a constructor's head, passes Params::new.

The documentation and the commit message both say it refuses a parameter that spells such a name "anywhere", which is wider than the check.

The next paragraph, "That is all it keeps out", does disclaim uses of a generated name bound elsewhere, so the behaviour is a stated non-claim. Only the wording is wrong. The two paragraphs also sit badly together, since a single-segment use such as `Keep _arg1 y` is refused. This is a wording fix only.

## 19. The commit message says every moved row goes from declined to built, but the ten `issue 1463: unitVar` rows go from built to declined

R4: tidiness. In `c0e6ecd4d`, at `crates/cst/tests/manifests/print_left_to_fcs.txt (rows `issue 1463: unitVar @ *`)`.

**What goes wrong.** `let h (unitVar) () = 1` is accepted by FCS at every version. Before the commit it was built, with printing accepted and `level=same` at 11.0. After it, the row reads `declined(pat: a parameter spelling a name F# generates)` at all ten versions. The decline is sound, and the message's Params paragraph does say that bare `unitVar` used to be taken. But its manifest paragraph says "only pattern rows move, each from declined to built" and "The generated spellings stay declined". It also says "One new row" where the diff adds three: the alias row and the two `silent unitVar` rows. A reader checking the manifest against the message is told that nothing was lost.

**Evidence.** - Manifest at c0e6ecd4d~1: `issue 1463: unitVar @ 11.0  text=accepted; ours=built; printing=accepted, reads back; level=same`.
- Manifest at c0e6ecd4d: `text=accepted; ours=declined(pat: a parameter spelling a name F# generates)`.
- Comparing the two manifests gives 30 added keys, which is 3 rows at 10 versions.

**Suggested fix.** In the message, say that the `issue 1463: unitVar` rows move from built to declined, and that three rows are added.

**Second reader.** I compared the manifest at c0e6ecd4d~1 and at c0e6ecd4d. Of the changed keys, 248 go from declined to built, 80 stay declined with a new reason text, and 10 go from built to declined. Those 10 are exactly `issue 1463: unitVar` at every version.

Three rows are added, at 10 versions each: the alias row, `silent unitVar: captured` and `silent unitVar: fresh`.

So "only pattern rows move, each from declined to built" is false, and "One new row" undercounts. The message does say elsewhere that bare `unitVar` used to be taken and is now refused, and it names the `silent unitVar` rows. The change itself is therefore disclosed and sound, and only the manifest paragraph is wrong.

## 20. Test comments still describe the tree's deleted refusal of names bound twice and of or-pattern sides

R4: tidiness. In `c0e6ecd4d`, at `crates/cst/tests/all/print_roundtrip/typed.rs:4898`.

**What goes wrong.** After this commit the tree admits every pattern at a site, so these comments are untrue at the head of the branch:

- `every_drawn_or_pattern_has_sides_binding_alike` says it grades "every pattern the generator draws that the tree admits" and that "the tree refuses no draw for its sides". The test now filters with the generator's own `binds_apart` and `sides_alike`.
- `reshaped` (typed.rs:1094) says an or-pattern whose sides bind the same names is one "which the tree admits", as if others were not.
- `Site` in stack_bound.rs:293 is "a holder whose constructor runs the binding check". There is no binding check any more.

**Evidence.** - typed.rs:4898-4902: "Every pattern the generator draws that the tree admits binds what the generator says it binds ... The tree refuses no draw for its sides". The body has `if !sides_alike(&p) { failures.push(...) }` and `if !binds_apart([&p]) { continue; }`.
- stack_bound.rs:293: "A holder whose constructor runs the binding check".
- tree.rs: `LinearPat::new(pat) -> Self { LinearPat(pat) }`.

**Suggested fix.** Say "that binds apart ([`binds_apart`])" and drop the sentence about the tree refusing draws. Drop "which the tree admits" from `reshaped`. Describe `Site` as a holder whose constructor reads a pattern's names.

**Second reader.** All three comments are still there at the head of the branch, though the last commit (D1) corrected two others in typed.rs.

- stack_bound.rs calls Site "A holder whose constructor runs the binding check". That check was deleted. Params and ModuleDecls now only read names.
- typed.rs, on every_drawn_or_pattern_has_sides_binding_alike, says it covers every drawn pattern "that the tree admits". The tree admits every pattern, and the test skips those failing the generator's own binds_apart, so the stated scope is wrong. "The tree refuses no draw for its sides" is true only because it refuses none at all.
- `reshaped` says sides binding the same names is what "the tree admits". That is literally true but implies a refusal that no longer exists. It is the weakest of the three.

Comments only; no test result is affected.

## 21. The printer's module doc still says only a list takes a parenthesised statement, which this commit's own rows disprove

R4: tidiness. In `6c3fa2402`, at `crates/print/src/print.rs:10`.

**What goes wrong.** Take `builder { let! k = e`, then `(if c then e else z)`, then `return e }`, at F# 5.0 or later with a builder that has `BindReturn`. F# accepts the parenthesised `if`, and we now build and print it.

The module doc says an expression statement that needs parentheses is one "which only a list takes in parentheses".

The commit message lists `Context::ParenExpr`, `StmtExpr`, `statement_fits` and AGENTS.md as corrected for this. The printer's own doc was missed.

**Evidence.** - print.rs lines 10-13: "An expression statement is bare too, unless bare F# would read it otherwise (an `if` as the statement, `a = b` in a builder's braces as a record's field), which only a list takes in parentheses".
- Manifest: `needs_parentheses: if between a let! and a return in a builder @ 5.0 text=accepted; ours=built; printing=accepted, reads back`, and `level=same` at 11.0.

**Suggested fix.** End the sentence at "in which case it keeps its parentheses ([`crate::tree::needs_parentheses`])" and leave which contexts accept them to `Context::ParenExpr`'s doc.

**Second reader.** print.rs lines 10-13 at the branch head still say an expression statement that needs parentheses is one "which only a list takes in parentheses". The manifest rows `needs_parentheses: if between a let! and a return in a builder` are text=accepted, ours=built, printing=accepted from 5.0 to preview, with level=same at 11.0. A builder therefore does take one there. The docs of Context::ParenExpr and StmtExpr and crates/print/AGENTS.md all state that exception; the printer's module doc does not. No behaviour is affected.

## 22. Comments in left_to_fcs.rs describe rows by functions this stack deleted

R4: tidiness. In `db1ba32be`, at `crates/cst/tests/all/print_roundtrip/left_to_fcs.rs:304`.

**What goes wrong.** A reader who follows `// LetBindings::admitted_anywhere, each arm, in a module.` or `// rec_group_admits, each arm.` finds no such function. This commit deleted both, so the comments and the rows' names describe earlier code, not the code as it is.

`// is_literal_shaped, each half.` has the same problem from 6c3fa2402, which removed that function's `if` half.

**Evidence.** - left_to_fcs.rs line 304: `// LetBindings::admitted_anywhere, each arm, in a module.`
- left_to_fcs.rs line 362: `// rec_group_admits, each arm.`
- Further down: `// is_literal_shaped, each half.`
- A grep of crates/print and print_roundtrip at the branch head finds `admitted_anywhere` and `rec_group_admits` only in this file's comments and row names.
- tree.rs `is_literal_shaped` now has only the `Stmt::Expr` arm.

**Suggested fix.** Reword the three comments to say what F# refuses, for example "What F# refuses of a `let` group in a module", "… of a recursive module's declarations" and "A list body of a literal's elements, and one with an `if`". The row names can stay, since they are manifest keys.

**Second reader.** At the head, left_to_fcs.rs line 304 reads `// LetBindings::admitted_anywhere, each arm, in a module.` and line 362 reads `// rec_group_admits, each arm.` Both functions exist in tree.rs at 6c3fa2402 and are gone at db1ba32be. A grep of crates/ outside the manifests finds the names only in this file. Line 419, `// is_literal_shaped, each half.`, is stale too: that function now has only the `Stmt::Expr` arm, and its former `if` half lives in the tests as `refused_before_implicit_yields`. AGENTS.md says comments describe the code's current state, so these three break that rule. The row names are manifest keys and can stay. It is tidiness only.

