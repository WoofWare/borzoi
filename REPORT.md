# Report: #2462, constraints that end a body

## Where it stands

**Paused on 1 January, until the quota resets on the 6th.** Codex's round 1 found two things, and both are dealt with, but **the branch on GitHub doesn't have that yet**: `claude/constraints-end-a-body-2462` is still at `5003dba`, on the old version of `signature-literal`. What this report says about the test describes the new version.

To go on:

1. Rebase the branch's one commit onto `claude/a-signatures-literal-1956` (`ca2e228`, or `main` once that has merged). It had no conflicts.
2. Apply the patch at the end of this report. It changes two test files; the parser's code stays the same.
   The branch also adds two rows to `EXPRS` in `parser_diff_signature_literal_grid`, which now has base files. If those fail on the new rows, regenerate them with `tools/cst-grid-base.sh`. I haven't tried.
3. Run the full `borzoi-cst` suite and the sweep `recovery`, which I stopped before they were over. Then it's ready for Codex round 2.

It's the third of three, and replaces `claude/constraint-after-annotation-2462`, now `claude/parked-constraint-after-annotation-2462`.

**The claim:** a `when` directly after a body's annotation is read as constraints, if the clause is the last thing in that body. Anything else stays an error.

**`no-slash` (#2595) is in `main`,** and so under the new version. `let f x = x : 'T when 'T : (member M : m / s)` is an error, and the `/` is now among the tokens of `constraints_with_one_wrong_token`. Its manifest doesn't move.

## What changed after Codex round 1

**The finding on the test was right.** For `g x` and `a then g x` with a `= …` after the clause, the second control was the cell itself, so those cells couldn't fail. Each cell now has one control, the same source without its clause. The exception for an offside `then` stands by itself: it excuses only a source that we accept and F# rejects, with a `= …` after the clause, in `AFTER_THEN`'s places or after `a then`. Nothing had been hidden: the test passes, and no line of the manifest moved.

## The change

In `finish_seq_block`, the annotation's type may have constraints. After a clause, the next token must close the block or be a `)`, and otherwise there's one error there. With an offside `then` in the body, the code is `main`'s.

The two checks that stop a clause at its own `)` are kept from the parked branch: for an `and` (`get () = (x : 'T when 'T : null) and set v = …`), and for a `with` after a member constraint. Everything that the verdict says to delete is gone.

## How I know

`parser_diff_annotation_constraints_grid`, where F# decides each cell:

- **The claim:** 59 places, 7 annotated expressions and 18 clauses, with the clause on the annotation's line, further in on the next, and in the body's own column: 22,302 cells. We agree with F# in all of them, tree included. 14,063 of them fail without the change. F# must take the simplest clause in each place, so the test can't pass by rejecting everything.
- **Nothing gets worse:** the same places and 56 others, with expressions that have no annotation, broken clauses, static optimizations, and 99 texts after the clause. The test asserts that we accept nothing that F# rejects, and build no other tree, unless the source without the clause differs in the same way, or has a static optimization after an offside `then` (below).
- **Codex round 5's programs:** `x :?> string | null @ y` and the `for … ->` in a module's header are pinned with F#'s tree. An operator after `IFoo<'T>` is among the 99 texts.

`annotation_constraints.txt` has 1,707 lines, all "we reject, FCS accepts", outside the claim.

**I also compared with `main`,** on a larger version of the second test: every clause in every place, which had 6,070 such lines. `main` rejects 5,814 of them too. It accepts the other 256 and builds the wrong tree: in `let y = 1 in x : 'T when 'T : null = 1`, F# compares the annotated `x` with 1, and `main` reads a static optimization. So nothing that `main` reads rightly is lost.

## Where the verdict doesn't hold

1. **A match on one line.** Its table says that match results are read. In `match x with A -> x : 'T when 'T : null | B -> 1`, the lexer gives no token for the end of the body before the `|`. So this stays an error, as on `main`. With the `|` on a line of its own it works, and so does the last clause. I didn't add the `|` to the check, as that starts another list.
2. **The rule for "nothing worse" needed one exception.** `main` takes a static optimization after an offside `then` (`a then x when 'T : int = 1`), and F# doesn't. The source without the clause has no such mistake to compare with. So the test names that case and leaves it out.
3. **`get` and `set` bodies,** marked "(check)", are never read. The lexer gives an accessor's body no block, so nothing marks its end. F# takes constraints only in a property's last accessor. Before `and set` it rejects them, as it reads that `and` as the next constraint.

## The independent review

The verdict in `claude/cloud-notes-2462-constraint` designed this change. Nobody but me has read its code.

## Checks

**On the new version,** passed: `cargo fmt --check`; Clippy on `borzoi-cst` and the harness with all features, and on `borzoi-cst`'s library alone; its docs with warnings as errors; the harness's `hostile::` tests; the grids of all three branches; and the sweep `parser-corpus-diff`, one test at a time. The full `borzoi-cst` suite was stopped before its end, with no failure until then. `recovery` hadn't started.

**On `5003dba`,** with the same code in the parser and an older `main`, the full suite and `recovery` passed.

**The line that moves** is in `parser_corpus_diff.txt`, for the better: in `RelaxWhitespace2.fs`, 345 declarations match F#'s, not 344. It's recorded. The parked branch moved the same line.

**Left to CI:** the other sweeps, `borzoi-sema`, `borzoi` and the whole-project gate.

## Issues to file

The brief says not to open issues, so please file these. I ran each example against F# and `main`'s parser.

> **cst: `a then b : T` gives the annotation to the whole sequence**
>
> F# accepts each of these, and our tree is wrong:
>
> - `let f a b = a then b : int`
> - `let f a b = (a then b : int)`
> - `let f a b c = a then b then c : int`
> - `new (x) = T() then x : unit`, in a class
>
> What follows an offside `then` is a block with an annotation of its own (`pars.fsy`, `OTHEN OBLOCKBEGIN typedSequentialExpr oblockend`), so F#'s tree is `Sequential(a, Typed(b, int))`. Ours is `Typed(Sequential(a, b), int)`. For `(a; b : int)`, ours is right.
>
> A static optimization after a `then` has the same cause: we accept `let f x = a then x when 'T : int = 1`, and F# rejects it.
>
> `finish_seq_block` in `expr.rs` gathers the block's statements into the sequence around it. A comment in `parser_diff_raw_keyword_grid.rs` says that F# gives the annotation to the whole sequence. That's wrong.
>
> **Done when** these get F#'s tree, and `let v = (1 then 1 : int)` leaves `OFFSIDE_CONTROL_KNOWN`. Constraints can then be read there too.

> **cst: constraints after an annotation are read only at the end of a body**
>
> F# takes a `when` after any annotated expression. We read it where it ends a body or stands before a `)`, and report an error elsewhere (`expect_body_end_after_constraints`). So we reject these, which are valid:
>
> - `match x : 'T when 'T : comparison with _ -> 1`
> - `match x with A -> x : 'T when 'T : comparison | B -> 1`, on one line
> - `begin x : 'T when 'T : comparison end`
> - `<@ x : 'T when 'T : comparison @>`, and with `<@@`
> - `x.[x : 'T when 'T : comparison]`
> - `async { do! x : 'T when 'T : comparison }`
> - `member _.P with get () = x : 'T when 'T : comparison`, a property's last accessor
> - `let y = 1 in x : 'T when 'T : comparison |> g`, before an operator
>
> We haven't seen any of them in real projects. `annotation_constraints.txt` lists them, with more.
>
> Taking more isn't hard by itself. But what may follow differs from place to place, and a first attempt accepted programs that F# rejects, and rejected valid ones, five reviews in a row (`claude/parked-constraint-after-annotation-2462`).
>
> **Done when** the manifest has no line in these places.

> **cst: the type after `yield e :` can have labels and constraints**
>
> After `yield e :`, `yield! e :` and `return e :`, F# reads either a plain type or a signature's type, which may label its parameters and end in constraints. We always read a plain one. So we reject these, which are valid:
>
> - `[ yield x : 'T when 'T : comparison ]`
> - `[ yield x : a:int -> int ]`
> - `async { return x : 'T when 'T : comparison }`
>
> and accept `[ yield x : 'T *> y ]`, which F# rejects.
>
> F#'s parser can't tell which of the two it is until the type's first element is over. The hard part is where the type ends, as the rest goes back to the expression. The parked branch has a grid for it, with what follows the type in `annotation_after_yield.txt` (303 lines).
>
> **Done when** a grid of types and of what follows them agrees with F# after all three keywords.

> **cst: an operator straight after a type is read as an expression's**
>
> We accept these, and F# rejects them:
>
> - `x :> A *> y`, also with `:?>` and `:?`
> - `x :> A @ y`
> - `x :> A mod y`
> - `let y = 1 in x : A @ y`
>
> F#'s grammar takes two kinds of operator after a type, and then rejects all but one of each. After an element of a tuple type it's those like `*` (only `*` and `/` are right), and after an atomic type those like `^` and `@` (only `^` with a number). So the two belong in different places of `types.rs`.
>
> One check at the end of a type isn't enough: `x :?> string | null @ y` is valid, as the type ends in `null`.
>
> **Done when** a grid of types (with `| null`, `[]` and type arguments) and operators after them agrees with F#.

> **cst: we take more than F# after an annotated `for … ->` or `let! … in` body**
>
> We accept these, and F# rejects them:
>
> - `seq { for y in x -> y : int; z }`
> - `seq { for y in x -> y : int + 1 }`
> - `async { let! y = a in x : int <- y }`
>
> Without the annotation, `async { let! y = a in x <- y }` is valid, and we read it rightly.
>
> A fix has to leave `module [<A([ for y in x -> y ])>] M` alone, which is valid. A first attempt broke it.
>
> **Done when** a grid of both bodies and of what follows them agrees with F#, in a module's header too.

## PR text

`let f xs = List.max xs : 'T when 'T : comparison` is valid, and we reported an error, because we took the `when` for one of FSharp.Core's static optimizations. F# gives a `when` to the type annotation before it.

Now a `when` directly after the annotation of a body is read as the type's constraints, if nothing but the end of the body follows. That's so for the bodies of functions, members, lambdas, loops and branches, and for parentheses. Anything else stays an error, such as constraints in a `match`'s subject, in a property's accessor or before an operator.

`x : int when 'T : int = 1`, which F# rejects and we took for a static optimization, is now an error too.

Closes #2462.

This restarts `claude/parked-constraint-after-annotation-2462`, which took five rounds of review. That version also checked what may follow the constraints, case by case. This one only asks for the end of the body.

Tested against F# with a grid of places, types and constraints. What we still reject is listed in a manifest.

## The patch for the tests

```diff
diff --git a/crates/cst/tests/all/parser_diff_annotation_constraints_grid.rs b/crates/cst/tests/all/parser_diff_annotation_constraints_grid.rs
index 89691c46f..2c40b7dfd 100644
--- a/crates/cst/tests/all/parser_diff_annotation_constraints_grid.rs
+++ b/crates/cst/tests/all/parser_diff_annotation_constraints_grid.rs
@@ -95,12 +95,6 @@ const OTHER_PLACES: &[&str] = &[
     "let f x = <@@ EXPR @@>\n",
     "let f x = x.[EXPR]\n",
     "let f x = x.[EXPR].Y\n",
-    "let f x = a then EXPR\n",
-    "let f x =\n    a then EXPR\n",
-    "let f x = a then b; EXPR\n",
-    "let f x =\n    a then\n        b\n        EXPR\n",
-    "let f x = (a then EXPR)\n",
-    "type T =\n    new (x) = T() then EXPR\n",
     "type T =\n    new (x) = EXPR\n",
     "let f x = [ yield EXPR ]\n",
     "let f x = async { return EXPR }\n",
@@ -145,6 +139,17 @@ const OTHER_PLACES: &[&str] = &[
     "[<A(P = EXPR)>]\nlet f x = 1\n",
 ];
 
+/// Bodies with an offside `then`, whose annotation FCS gives to the `then`'s
+/// block. We read no constraints there.
+const AFTER_THEN: &[&str] = &[
+    "let f x = a then EXPR\n",
+    "let f x =\n    a then EXPR\n",
+    "let f x = a then b; EXPR\n",
+    "let f x =\n    a then\n        b\n        EXPR\n",
+    "let f x = (a then EXPR)\n",
+    "type T =\n    new (x) = T() then EXPR\n",
+];
+
 /// Annotated expressions.
 const ANNOTATED: &[&str] = &[
     "g x : 'T",
@@ -213,13 +218,12 @@ const BROKEN: &[&str] = &[
 /// clause.
 const TAILS: &[&str] = &["", " = 1", " = 1\n                    when 'U : int = 2"];
 
-/// A source, and the sources that may differ from FCS in its place.
+/// A source, the same source without its clause, and whether it has a static
+/// optimization after an offside `then`.
 struct Cell {
     source: String,
-    /// The same without the clause. And where a branch follows the clause, which
-    /// makes it a static optimization, the same without the annotation: we take
-    /// one after an offside `then`, where FCS takes none.
-    without: Vec<String>,
+    without: String,
+    optimizes_after_then: bool,
 }
 
 /// `place` around `expr`, with `clause` after it, and around `expr` alone.
@@ -231,32 +235,28 @@ fn cell(place: &str, expr: &str, clause: &str, tail: &str) -> Cell {
         "module M\n"
     };
     let with = |e: String| format!("{header}{}let after = 1\n", place.replace("EXPR", &e));
-    let mut without = vec![with(format!("{expr}{tail}"))];
-    if tail.trim_start().starts_with("= ") {
-        let bare = if expr.starts_with("a then ") {
-            "a then g x"
-        } else {
-            "g x"
-        };
-        without.push(with(format!("{bare}{clause}{tail}")));
-    }
     Cell {
         source: with(format!("{expr}{clause}{tail}")),
-        without,
+        without: with(format!("{expr}{tail}")),
+        // A branch after the clause is what makes it an optimization.
+        optimizes_after_then: (AFTER_THEN.contains(&place) || expr.starts_with("a then "))
+            && tail.trim_start().starts_with("= "),
     }
 }
 
 /// The cells where the clause makes us differ from FCS, each with how.
+///
+/// Known, and left out: we take a static optimization after an offside `then`
+/// (`a then x when 'T : int = 1`), with an annotation before it or without, where
+/// FCS takes none.
 fn differing(mut cells: Vec<Cell>) -> Vec<(String, &'static str)> {
     cells.sort_by(|a, b| (&a.source, &a.without).cmp(&(&b.source, &b.without)));
     cells.dedup_by(|a, b| a.source == b.source && a.without == b.without);
     let graded = par_map(cells.len(), |i| {
-        let how = how_we_differ_from_fcs(&cells[i].source, false).err()?;
-        let as_before = cells[i]
-            .without
-            .iter()
-            .any(|source| how_we_differ_from_fcs(source, false) == Err(how));
-        (!as_before).then_some(how)
+        let cell = &cells[i];
+        let how = how_we_differ_from_fcs(&cell.source, false).err()?;
+        let known = cell.optimizes_after_then && how == "we accept, FCS rejects";
+        (!known && how_we_differ_from_fcs(&cell.without, false) != Err(how)).then_some(how)
     });
     cells
         .into_iter()
@@ -302,7 +302,7 @@ fn constraints_that_end_a_body_are_its_annotations() {
 #[test]
 fn a_clause_makes_nothing_worse() {
     let mut cells: Vec<Cell> = Vec::new();
-    for place in PLACES.iter().chain(OTHER_PLACES) {
+    for place in PLACES.iter().chain(OTHER_PLACES).chain(AFTER_THEN) {
         for expr in ANNOTATED.iter().chain(NOT_ANNOTATED) {
             for when in SOME_WHENS.iter().chain(BROKEN) {
                 for tail in TAILS {
diff --git a/crates/cst/tests/all/parser_diff_constraint_edits_grid.rs b/crates/cst/tests/all/parser_diff_constraint_edits_grid.rs
index 24abce9da..078e1bcd7 100644
--- a/crates/cst/tests/all/parser_diff_constraint_edits_grid.rs
+++ b/crates/cst/tests/all/parser_diff_constraint_edits_grid.rs
@@ -157,6 +157,7 @@ const TOKENS: &[&str] = &[
     ",",
     ";",
     "*",
+    "/",
     "->",
     "=",
     "&",
```
