# Fix what the review found in `sema-signature-files`

Stack `fix-sema-signature-files`. Branch: `claude/night/fix-sema-signature-files`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/sema-signature-files.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/sema-signature-files` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/sema-signature-files
    git switch -c claude/night/fix-sema-signature-files FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of sema-signature-files`, so the coordinator knows you have finished.

## 1. An annotated lambda checked against a known function type moves FCS's declaration of 'a, and we still answer the first head occurrence

R1: wrong on realistic code. In `85866a10a`, at `crates/sema/src/resolve/bindings.rs:688`.

**What goes wrong.** Smallest input: `let f (x: 'a) : 'a -> 'a = fun (y: 'a) -> y`. It compiles cleanly. The occurrences are #0 `x: 'a`, #1 and #2 in the return type, #3 in the lambda. No occurrence is barred and every one is type-kinded, so the walk records all four at #0. FCS declares all four at #3, the lambda's `'a`.

`let id : 'a -> 'a = fun (x: 'a) -> x` is wrong the same way: #0 and #1 are recorded at #0, and FCS names #2.

The shape is ordinary memoize, compose or curry code. The compiler's own tests/fsharp/typecheck/sigs/neg_issue_3752.fs has `let memoizeBy (getKey : 'a -> string) (f: 'a -> 'b) : 'a -> 'b = ... fun (x: 'a) -> ...`.

The lambda's variable need not have the same name. `let f (x: 'a) : 'a -> 'a = fun (y: 'b) -> y` moves `'a`'s declaration to the `'b`.

**Evidence.** This is from reading FCS's source; I did not run it.

- CheckPatterns.fs, TcSimplePat, under the comment "Ensure the untyped typar name sticks": `match cty, ty with | SynType.Var(typar = SynTypar(ident = untypedIdent)), TType_var(typar = typedTp) -> typedTp.SetIdent(untypedIdent)`. When the expected type `ty` is `'a` itself, this overwrites the parameter's identifier and range.
- SyntaxTreeOps.fs, mkSynBindingRhs wraps the body as `SynExpr.Typed(rhsExpr, ty, ...)`.
- CheckExpressions.fs, TcExprTypeAnnotated checks the lambda with `MustConvertTo (false, tgtTy)`. TcIteratedLambdas takes `domainTy` from UnifyFunctionType, whose tryDestFunTy returns the annotation's own `'a`, and passes it to TcSimplePats.
- SymbolHelpers.fs: `Item.TypeVar (_, tp) -> Some tp.Range`, so every use reports the moved range.

The commit's own grid shows the same mutation: implicit/bodyObjectExpression/3 and /4 (a head occurrence and `J<'a>`) are `fcs resolved implicit/bodyObjectExpression/5`. TcObjectExprBinding checks the member against the slot's type through the same TcSimplePat. The code bars only that symptom (`SyntaxKind::OBJ_EXPR`, bindings.rs:693).

The one lambda row, bodyLambda (`let f (x: 'a) = fun (y: 'a) -> (x, y)`), has no expected type, so the domain is a fresh variable and the grid cannot see this.

**Suggested fix.** Declare no implicit parameters for a binding whose body has a `fun` parameter annotated with a bare type variable of any name. A guard on the same name is not enough. Add grid rows for `let f (x: 'a) : 'a -> 'a = fun (y: 'a) -> y`, `let id : 'a -> 'a = fun (x: 'a) -> x`, and the `'b` variant.

**Second reader.** I found no guard and could not refute it. In implicit_head_typars, `let f (x: 'a) : 'a -> 'a = fun (y: 'a) -> y` has parents TYPED_PAT, FUN_TYPE, FUN_TYPE and TYPED_PAT, all kind type. `barred` covers only ATTRIBUTE_LIST, TYPAR_CONSTRAINTS, OBJ_EXPR and INLINE_IL_EXPR, so a lambda is not barred. All four occurrences are recorded at #0. In FCS, mkSynBindingRhs wraps the body in SynExpr.Typed. TcExprTypeAnnotated then checks the lambda against the annotation's own type. TcIteratedLambdas gets domainTy from tryDestFunTy, which returns the raw TType_var of 'a. TcSimplePat then runs typedTp.SetIdent(untypedIdent), and Item.TypeVar's location is tp.Range (typar_id.idRange), read afterwards, so every use reports the lambda's 'a. The pinned grid shows the same mutation in the FCS build the oracle uses: bodyObjectExpression/3 and /4 resolve to /5, through the same TcSimplePat. The bodyLambda row has no expected type, so it cannot see this. The corpus sweep samples every 13th file, and its manifest does not list neg_issue_3752.fs, so it is no counter-evidence. The code is clean and ordinary, and the commit claims the first occurrence is the declaration. A grid row for this input, run against FCS, would confirm it.

## 2. A constraint subject on a let's explicit list is recorded at the list, but FCS moves the declaration to an annotated lambda in the body

R1: wrong on realistic code. In `c1d399db4`, at `crates/sema/src/resolve/bindings.rs:145`.

**What goes wrong.** `let f<'k when 'k : comparison> (x: 'k) : 'k -> 'k = fun (y: 'k) -> y`. It compiles cleanly. This commit newly records the constraint subject (the second `'k`) at the list's `'k`. FCS reports the lambda's `'k` as the declaration of every occurrence, the subject included.

The list's own `'k` and the annotations were already answered this way before this stack, so that part is not new. The commit adds the subject, and any `'k` inside a type the clause names, to the wrong answers.

**Evidence.** This is from reading FCS's source; I did not run it.

- TcBindingTyparDecls (CheckExpressions.fs) puts `declaredTypars` themselves in the environment and checks the `when` clause against them. For a non-recursive let `alwaysRigid` is true, so no copy is made.
- The return annotation `'k -> 'k` therefore holds that same parameter. TcIteratedLambdas passes it as `domainTy`, and TcSimplePat (CheckPatterns.fs) runs `typedTp.SetIdent(untypedIdent)` on it.
- The subject was sunk as `Item.TypeVar(id, tp)`, whose location is `tp.Range`, read after the mutation.

On our side, prepare_binding calls `self.resolve_typar_constraints(d)`, which records `Resolution::Local(id)` with the list's definition. The commit message says "FCS declares every `'k` at the first". No row of EXPLICIT_FORMS has a function-typed return with an annotated lambda body.

**Suggested fix.** In prepare_binding, skip resolve_typar_constraints when the binding's body has a `fun` parameter annotated with a bare type variable. Add that form to the grid. File the list and annotation answers that predate the stack as their own issue.

**Second reader.** It holds, by the same mechanism as index 0. TcNonrecBindingTyparDecls calls TcBindingTyparDecls with alwaysRigid=true, which returns declaredTypars themselves rather than a copy. The `when` clause is checked with those same typars in the environment, and so is the return annotation. TcIteratedLambdas passes the annotation's 'k as domainTy, and TcSimplePat's SetIdent moves its range to the lambda's 'k. The constraint subject was sunk as Item.TypeVar over the same Typar object, so its declaration moves too. On our side prepare_binding calls resolve_typar_constraints unconditionally, which records the subject as Local(the list's definition). Before this commit the subject was unrecorded, so this is a new wrong commit on clean code, and it contradicts the claim that each subject resolves to the list's parameter as FCS does. No EXPLICIT_FORMS row has a function-typed return with an annotated lambda body. The list and annotation answers predate the commit, as the report says. A grid row against FCS would confirm it.

## 3. A method's own list inside an augmentation answers with the wrong parameter, because the walk doesn't model the augmented type's names

R2: wrong on contrived input. In `f69f4b88b`, at `crates/sema/src/resolve/signature_walk.rs:81`.

**What goes wrong.** M.fsi:
```
module M
type T<'a> =
    { F: 'a }
type T<'b> with
    member G<'a> : 'a -> 'a
```
We resolve both uses in `'a -> 'a` to the `'a` in `G<'a>`. The open frames are the augmentation header `['b -> None]` and the member list `['a -> id]`, so exactly one list declares `'a`. From its source, FCS resolves both uses to the `'a` of `type T<'a>` on line 2. Members of an intrinsic augmentation see the original type's parameters, and the enclosing type's parameter beats the member's own. The walk should decline.

Same root, second input: `type Missing with` / `    member M<'c> : 'c -> 'c`. We commit all three `'c`. FCS raises on the unresolved type before it checks any member, so it records none of them.

**Evidence.** - signature_walk.rs:79-83 permits any MEMBER_SIG method list. Only the header's own list is refused for lacking `=` (lines 91-101), and `lookup` (277-287) counts only the names written in open lists.
- The implementation walk knows the rule. crates/sema/src/resolve/types.rs:1214-1219 says an intrinsic augmentation's "members see the augmented type's parameters under the type's own names (FCS accepts a renamed or reordered header, and its members still mean the original `'a` by `'a`)".
- FCS CheckDeclarations.fs, ComputeTyconDeclKind: "Note we return 'reqTypars' for intrinsic extensions", giving `IntrinsicExtensionBinding, tcref, reqTypars`. An unresolved name goes to `ForceRaise (Exception exn)`.
- FCS CheckExpressions.fs, TcValSpec: `allDeclaredTypars = enclosingDeclaredTypars @ declaredTypars`, added with a foldBack, so the enclosing one wins.
- The new manifest rows agree: `memberListCollision/3 fcs resolved memberListCollision/0`, and `augmentation/3 fcs errors [39]` (the header's `'b` is not in scope in the member).
- No row or test has a member with its own list inside an augmentation.

**Suggested fix.** In `declaring_list`, don't permit a member's list when its enclosing TYPE_DEFN has no `=`. That settles both inputs. Add the first input as a grid row.

**Second reader.** No guard stops it. The augmentation's TYPE_DEFN pushes the frame ['b -> None], and G<'a> is a function-typed MEMBER_SIG, so its list answers. `lookup` finds exactly one open 'a and commits it. In FCS, ComputeTyconDeclKind returns the original type's `reqTypars` for an intrinsic extension. TcValSpec then opens `enclosingDeclaredTypars @ declaredTypars`, and the enclosing one wins, as manifest row memberListCollision/3 shows. So both uses mean T's 'a on line 2, and we give a wrong target. The second input also holds: `type Missing with` has no list and pushes no frame, so M<'c> commits. FCS raises on the unresolved type (ForceRaise) before it checks any member. No test or grid row has a member with its own list inside an augmentation.

## 4. Members after a sibling that FCS abandons still answer, though FCS never checks them

R2: wrong on contrived input. In `f69f4b88b`, at `crates/sema/src/resolve/signature_walk.rs:111`.

**What goes wrong.** M.fsi:
```
module M
type T =
    member A<'b when 'z : equality> : 'b -> 'b
    member B<'c> : 'c -> 'c
```
We decline A's list and commit all three `'c` of B. FCS raises FS0039 on `'z` while checking A. Nothing catches it until the whole `type` declaration is abandoned, so B is never checked and its three `'c` are unrecorded.

The same happens after other errors that FCS throws in an earlier member, for example `[<CLIEvent>] member E : Misspelt`. It also reaches later types of an `and` group, and later declarations of a `module rec` or `namespace rec`.

**Evidence.** - `clause_is_checked` is applied to each list on its own (line 111). Nothing carries a failure to the next member.
- The module doc claims a use answers only where "FCS certainly checks" it (lines 5-6).
- FCS CheckDeclarations.fs:721, TcTyconMemberSpecs is a plain `List.mapFold (TcAndPublishMemberSpec ...)`. Its callers TcMutRecSignatureDecls_Phase2 and MutRecShapes.mapWithEnv have no `try`. The first handler is `with RecoverableException exn -> errorRecovery exn endm` in TcSignatureElementNonMutRec.
- The manifest shows the throw for a `val`: `clauseUndeclared/2 fcs unrecorded`.
- The grid test fails any commit where FCS has no record (signature_use_grid.rs, `if g.record != Some((*f, *r))`), so this input would fail it as a row. No row has two members where the first fails.
- FCS's answer here is read from its source, not run.

**Suggested fix.** Narrow the claim. Say in the module doc and the commit that a declaration FCS never reaches, because an earlier one in the same type, `and` group or `rec` scope failed, is outside it. If that isn't acceptable, answer no member list in a TYPE_DEFNS group that holds a list `clause_is_checked` refuses, and state the remaining causes as a non-claim.

**Second reader.** `clause_is_checked` looks at one list only, and nothing carries a failure to later siblings, so B<'c> commits. In FCS, 'z is undeclared under NoNewTypars, so TcTypeOrMeasureParameter calls `error`. TcTyconMemberSpecs is a plain List.mapFold, and neither TcMutRecSignatureDecls_Phase2 nor mapWithEnv has a handler. The exception reaches the per-declaration recovery, and B's member spec is never checked. The commit declines the same situation within one val (clauseUndeclared/2 is unrecorded). Its module doc claims only uses 'FCS certainly checks', and the grid test fails any commit at an unrecorded site. No ruling or line in sema's AGENTS.md excludes files with errors. This is read from FCS's source; a two-member grid row would settle it by running.

## 5. Intersection constraints on a parameter slip past the clause check

R2: wrong on contrived input. In `f69f4b88b`, at `crates/sema/src/resolve/signature_walk.rs:84`.

**What goes wrong.** M.fsi:
```
module M
val f<'t & #seq<int> & #seq<string>> : 't -> 't
```
We commit the declaration and both uses. FCS turns the two `&` types into two subtype constraints on `'t`. They conflict (`int` against `string`), and the error is raised before the val's type is checked, so both uses are unrecorded. The walk should decline, as it does for `'a : struct and 'a : not struct`.

Even without a conflict (`'t & #System.IDisposable`) the list breaks the stated rule that a val's constraints "name no type".

**Evidence.** - Lines 84-87 collect constraints only from `decls.constraint_clause()`, the `when` clause. With no `when` the list is empty, so `clause_is_checked` returns true.
- The CST puts the `& #...` types inside the TYPAR_DECL (crates/cst/src/parser/decls_type.rs, parse_typar_decl: `(AMP_TOK <type>)*`), where nothing here looks.
- FCS SyntaxTree.fs:405-422, `SynTyparDecls.Constraints` synthesises a `WhereTyparSubtypeOfType` for each one and puts them before the `when` constraints.
- FCS ConstraintSolver.fs:2617-2631 forbids two instantiations of one head type, and `AddCxTypeMustSubsumeType` ends in `RaiseOperationResult`.
- FCS TcValSpec runs TcTyparConstraints without recovery, before TcTypeAndRecover on the type.
- No test or grid row has an `&` constraint.

**Suggested fix.** Treat a list as not answering when a `typars()` declaration has a Type child, beside the existing check for an ATTRIBUTE_LIST child.

**Second reader.** For a val, constraints come only from `decls.constraint_clause()`. The parser puts the `& #...` operands inside TYPAR_DECL, and the only check on that node's children is for ATTRIBUTE_LIST. So the constraint list is empty, `clause_is_checked` passes, and the declaration and both uses commit. In FCS, SynTyparDecls.Constraints turns each operand into a WhereTyparSubtypeOfType. EnforceConstraintConsistency then has to unify int with string for the two seq instantiations, and AddCxTypeMustSubsumeType ends in RaiseOperationResult. TcValSpec runs that before TcTypeAndRecover on the type, so the uses are unrecorded, as in the clauseConflict row. It also breaks the commit's stated rule that a val's constraints name no type. This is read from source; a grid row would confirm it.

## 6. A type variable in a val's or member's `= literal` expression resolves to the list, which is not in scope there

R2: wrong on contrived input. In `f69f4b88b`, at `crates/sema/src/resolve/signature_walk.rs:226`.

**What goes wrong.** M.fsi:
```
module M
[<Literal>]
val x<'a> : int = sizeof<'a>
```
We resolve the `'a` in `sizeof<'a>` to the `'a` in the list. FCS checks the literal in the environment outside the val's list, so that `'a` is a new implicit variable declared at its own position. Without `[<Literal>]`, FCS doesn't check the expression at all and records nothing. The walk should decline in both cases.

**Evidence.** - The parser puts the right-hand side inside VAL_SIG (crates/cst/src/parser/decls_sig.rs, `parse_let_equals_rhs` before `finish_node(); // VAL_SIG`), so the list's frame is still open there.
- `use_target` takes any VAR_TYPE. `top_type` stops at the type-application expression, so the scope is the lone variable and passes both checks. Only ATTRIBUTE_LIST ancestors are excluded (lines 238-243).
- FCS CheckExpressions.fs, TcAndPublishValSpec calls `TcLiteral cenv ty env tpenv (attrs, e)` with `env`, not TcValSpec's `envinner`. `TcLiteral` calls TcExpr only when the Literal attribute is present.
- No test has a type variable in a literal value.

**Suggested fix.** Decline a use that has an expression ancestor, in the same place as the attribute check.

**Second reader.** parse_val_sig_decl_at calls parse_let_equals_rhs before it finishes VAL_SIG, so the list's frame is still open over the literal. The 'a in `sizeof<'a>` is a VAR_TYPE under TYPE_APP_EXPR. `top_type` stops there, both scope checks pass, and only ATTRIBUTE_LIST ancestors are excluded, so we commit it to the list. FCS's TcAndPublishValSpec calls TcLiteral with the outer `env`, not TcValSpec's `envinner`, so 'a there is a new implicit variable declared at its own position. Without the Literal attribute, TcLiteral never checks the expression and nothing is recorded. We are wrong in both cases, and no test covers it.

## 7. type_kinded looks only at the immediate parent, so parentheses or a product inside a measure argument count as kind type

R2: wrong on contrived input. In `85866a10a`, at `crates/sema/src/resolve/bindings.rs:961`.

**What goes wrong.** `let f (x: 'u) = (1.0 : float<('u)>)`. The body's `'u` has a PAREN_TYPE parent, so type_kinded answers true, the name is accepted, and the body occurrence is recorded at `x: 'u`. FCS rejects that occurrence with FS0702 and records nothing there, so the only correct answer is to decline.

`float<'u * 'u>` (TUPLE_TYPE parent) and `LanguagePrimitives.FloatWithMeasure<('u)> 1.0` do the same. Without the parentheses all of these decline, as the commit intends.

**Evidence.** type_kinded matches `parent.kind()` and returns true for `TUPLE_TYPE | FUN_TYPE | ARRAY_TYPE | PAREN_TYPE | ...` without looking at what encloses that node.

In FCS, TcTypeOrMeasure passes the expected kind through: `SynType.Paren(innerType, _) ... -> TcTypeOrMeasure kindOpt ... innerType`. TcTupleType treats a tuple as a measure product when `kindOpt` is `Some TyparKind.Measure`. TcTypeOrMeasureParameter's checkRes then raises tcExpectedUnitOfMeasureMarkWithAttribute (702) before it calls CallNameResolutionSink.

The pinned row referenced/floatWithMeasure/1 shows the outcome at such a site: `fcs errors [702]` with no record. use_grade::is_wrong counts a commit there as wrong. The commit message and doc comment say every occurrence must be "certainly of kind type".

**Suggested fix.** Climb through PAREN_TYPE and TUPLE_TYPE parents and decide on the first other ancestor, so that an APP_TYPE or an expression's type argument above them still has to be measure-free. Or drop PAREN_TYPE and TUPLE_TYPE from the accepted parents.

**Second reader.** type_kinded returns true for a PAREN_TYPE or TUPLE_TYPE parent without looking further up. In `let f (x: 'u) = (1.0 : float<('u)>)` both occurrences are therefore ok, the name goes into the body's frame because an argument mentions it, and resolve_type goes App -> Paren -> Var and records the body 'u at the head. In FCS, TcTypeOrMeasure passes kindOpt through SynType.Paren, and TcTupleType treats a tuple as a measure product when the kind is Measure. TcTypeOrMeasureParameter's checkRes then raises FS0702 before it calls the name-resolution sink. FCS has no record there, as the pinned floatWithMeasure/1 row shows, and use_grade::is_wrong counts a commit at a Rejected site as wrong. The unparenthesised forms decline, so this is a hole in the stated guard that every occurrence is certainly of kind type. The program is ill-typed, but the commit explicitly covers this class, and no ruling excludes it.

## 8. An annotation with a unit of measure as a type argument counts as committed, though FCS drops it and declares 'a later

R2: wrong on contrived input. In `85866a10a`, at `crates/sema/src/resolve/bindings.rs:763`.

**What goes wrong.** With FSharp.Core referenced:

```
[<Measure>] type kg
let f (x: Result<'a, kg>) (y: 'a) = y
```

`kg` resolves to the in-file type, and `Result` is a referenced type with unconstrained, measure-free parameters. annotation_committed therefore says yes, and the second `'a` is recorded at the first. FCS raises FS0704 ("Expected type, not unit-of-measure") at `kg`, drops the whole annotation, and declares `'a` afresh at `y: 'a`. The second site has no error of its own, so the grader would report a wrong commit there.

**Evidence.** annotation_committed's `Type::LongIdent` arm asks only `self.committed_at(...)`, which is true for any `Resolution::Local`. in_file_type_at does not look at `[<Measure>]`. The doc comment above it says "no argument can then fail a constraint or a kind", which this input breaks.

In FCS:
- TcTypesOrMeasures checks each argument with TcTypeOrMeasure, which has no recovery of its own.
- TcLongIdentType with `Some TyparKind.Type` and a measure tycon calls `error(... tcExpectedTypeNotUnitOfMeasure ...)`.
- The exception unwinds to TcTypeOrMeasureAndRecover around the whole annotation, which returns the original `tpenv` without `'a`.

The existing row referenced/mapFunctionKey/1 pins the same drop-and-redeclare behaviour when a constraint fails.

**Suggested fix.** Inside an application's arguments, accept a type name only if it resolved to a referenced entity whose kind is not `EntityKind::Measure`. Decline the annotation for an in-file or earlier-file type there. Correct the doc comment and add this row.

**Second reader.** `kg` is interned as an ordinary DefKind::Type, and in_file_type_at has no check for a measure, so it records Resolution::Local. committed_at accepts any Local. Result is measure-free and unconstrained at arity 2 (the pinned resultArgument row commits), so annotation_committed says yes and both 'a are recorded at the first. In FCS, TcTypesOrMeasures checks the arguments left to right with no recovery per argument. 'a is sunk first, then TcLongIdentType raises FS0704 at `kg`. The exception unwinds to TcTypeAndRecover around the whole annotation, which returns the original tpenv without 'a. `y: 'a` then declares a fresh parameter at its own range with no error there, so our answer at the second 'a is a wrong target. mapFunctionKey/1 pins the same drop-and-redeclare outcome. This breaks the doc comment's statement that no argument can fail a kind. The input does not compile, but the commit explicitly claims soundness for dropped annotations.

## 9. The whole-file sites pin only FCS's errors, not "every diagnostic"

R3: a test checks less than it claims. In `c89e27045`, at `crates/sema/tests/all/signature_use_grid.rs:384`.

**What goes wrong.** FCS reports a warning in a row's .fsi or .fs, for example FS0064 when an implementation is less generic than its signature. The `file/...` line still reads `fcs unrecorded`, the same as for a file with no diagnostics. A row that starts or stops warning therefore moves nothing, although the comment says "FCS's every diagnostic in the file, pinned whether or not it touches a probe" and the message says the site "pins every diagnostic FCS reports in it".

**Evidence.** The site's errors come from `use_grade::error_diagnostics`, which skips everything that is not an error (use_grade.rs:96): `if d["Severity"] != "Error" { continue; }`. `Graded::errors` is documented as "The number of every error diagnostic overlapping the site", and `fcs_column` prints only that field.

**Suggested fix.** Say "every error" instead of "every diagnostic" in the comment at line 384 and in the message.

**Second reader.** `Graded::errors` is filled only from `use_grade::error_diagnostics`, which skips any diagnostic whose Severity is not "Error". `fcs_column` prints only that field. A file with only warnings therefore reads `fcs unrecorded`, the same as a clean file, and no other check in the group looks at warnings. The comment ("FCS's every diagnostic in the file") and the commit message ("pins every diagnostic FCS reports in it") claim more than is pinned.

## 10. The `graded > 0` guard in the FCS-free test can never fail

R3: a test checks less than it claims. In `c89e27045`, at `crates/sema/tests/all/signature_use_grid.rs:580`.

**What goes wrong.** Suppose every probe in the table named something referenced, or every `‹…›` mark were removed. `we_commit_only_what_the_manifest_says_fcs_does` would then compare no name at all. `assert!(graded > 0, "every site names something referenced")` would still pass, although that is exactly the case it is there to catch.

**Evidence.** `project()` pushes a `file/<name>` site for every file, E.fs included, before any probe (lines 386-390). The manifest gives those sites `fcs unrecorded` or `fcs errors [..]`, never `ref `. They pass the `fcs.contains("ref ")` skip at line 569 and reach `graded += 1` at line 572, so `graded` is at least the number of files.

**Suggested fix.** Skip labels starting with `file/` before counting, or delete the counter and its assertion.

**Second reader.** `project()` pushes a `file/<name>` site for every file, including E.fs, whether or not the file has probes. Their manifest columns are `unrecorded` or `errors [..]`, never `ref `, so each one passes the skip and reaches `graded += 1`. The structure is the same at c89e27045. `graded` is therefore at least the number of files, and `assert!(graded > 0, "every site names something referenced")` cannot fail in the case it describes. The FCS test's manifest check would notice removed probes, but this assertion guards nothing.

## 11. The table claims "every construct a .fsi can hold", but several constructs and type positions have no row

R3: a test checks less than it claims. In `c89e27045`, at `crates/sema/tests/all/signature_use_grid.rs:1`.

**What goes wrong.** No row covers these signature forms that name a type or a module: a constraint naming a type (`val f<'a when 'a :> System.IDisposable> : 'a -> unit`), a property with accessors (`member P : Before with get, set`), and a module abbreviation (`module L = E`). A later stage that answered one of them wrongly would move no line of this manifest, while the module doc and the message both say "every construct a `.fsi` can hold, crossed with the places in it that name a type or a type parameter". Augmentations and bodyless types were missing too, until the next commit (f69f4b88b) added rows for them.

**Evidence.** I read all of ROWS and HEADER_ROWS at the head. No template contains `:>`, `with get` or a module abbreviation. At c89e27045 the only constraints are `comparison` and `equality`, which name no type. `SigDecl` in crates/cst/src/syntax/generated/union_decls.rs:896 has a `ModuleAbbrev` variant, and FCS checks `SynModuleSigDecl.ModuleAbbrev` (CheckDeclarations.fs:5384), so the abbreviation is a legal signature declaration.

**Suggested fix.** Narrow the first sentence of the module doc and the message's claim to "the constructs listed in ROWS". No new rows are needed.

**Second reader.** At the head no template contains `:>`, `with get` or a module abbreviation. `SigDecl::ModuleAbbrev` exists in our tree, and FCS checks `SynModuleSigDecl.ModuleAbbrev` by resolving its path, so the abbreviation is a legal signature construct. The module doc says "every construct a `.fsi` can hold" with no narrowing list. The commit message does list its constructs after the same sentence, which softens it there, but the universal claim is still false. The table checks less than it says.

## 12. The accessor half of `is_method` has no test, and the constructor half can't be reached

R3: a test checks less than it claims. In `f69f4b88b`, at `crates/sema/tests/all/resolve_signatures.rs:1767`.

**What goes wrong.** Delete `&& !accessors` from `is_method` and every test still passes. The only `with get, set` case is `abstract P<'a> : 'a with get, set`, which declines anyway because its type is not a function.

The input the guard exists for is `abstract Item<'a> : 'a -> 'a with get, set`. FCS reads it as a property and reports FS0671 at the list, so we must decline.

Deleting `&& !constructor` changes nothing either, because the parser never gives a `new` signature a type-parameter list.

**Evidence.** - signature_walk.rs:195 is `matches!(sig.ty(), Some(Type::Fun(_))) && !accessors && !constructor`.
- `with get` appears in resolve_signatures.rs only at lines 1767-1768, and not at all in signature_use_grid.rs. The grid's `propertyList` row is `member P<'a> : 'a`, also not a function.
- parse_member_sig_at parses a list only under `if !is_new_ctor && ...` (decls_sig.rs), so `sig.typar_decls()?` has already returned None for `new`.
- FCS pars.fsy, classMemberSpfn keeps PropertyGet when the type has arguments and `with get` is written. CheckDeclaredTyparsPermitted then reports the error.
- The commit message says the method guard "fails a test when removed". That holds for the guard as a whole, not for these two parts.

**Suggested fix.** Change the test's signature to `abstract P<'a> : 'a -> 'a with get, set`. Delete the `constructor` check and the words about a constructor's list in the module doc.

**Second reader.** The only signature test with accessors on a type-parameter list is `abstract P<'a> : 'a with get, set`. Its type is not Type::Fun, so `is_method` is false without `!accessors`. The propertyList grid row is not a function type either, so deleting `!accessors` fails no test. The guard does matter: FCS reads `abstract Item<'a> : 'a -> 'a with get, set` as PropertyGetSet and reports FS0671 through CheckDeclaredTyparsPermitted. `!constructor` is unreachable, because parse_member_sig_at parses a list only under `!is_new_ctor`, so `sig.typar_decls()?` has already returned None. The brief asks for a mutation check on any new guard, and these two parts would not pass one.

## 13. The commit message says we commit the enum type in the later file, but the manifest pins a decline

R4: tidiness. In `c89e27045`, at `crates/sema/tests/manifests/signature_use_grid.txt:43`.

**What goes wrong.** Row `enum`, later file S13Use.fs: `let a = S13.En.One`. The message says: "in the later file we commit the signature's union and enum cases and the enum type, as FCS does, and decline the union type in an annotation." The manifest the same commit adds pins that we decline the enum type `En` there. Only the case `One` commits. Anyone planning the next stage from the message, or from the pull request description made from it, would think that site is already answered.

**Evidence.** The template (signature_use_grid.rs:133) is `let a = ‹{M}.‹En›.One›`. Probes are sorted by start, so enum/0 is the whole path and enum/1 is `En`. In S13.fsi (`module S13\ntype En =\n    | One = 1`), 16..18 is `En` and 27..30 is `One`. The manifest at c89e27045, unchanged at the head, reads `enum/0 fcs resolved S13.fsi@27..30 | ours commit S13.fsi@27..30` and `enum/1 fcs resolved S13.fsi@16..18 | ours decline`.

**Suggested fix.** Correct the message: in the later file we commit the union and enum cases, and decline the enum type as a qualifier and the union type in an annotation.

**Second reader.** The later-file template is `let a = ‹{M}.‹En›.One›`, and probes are sorted by start, so enum/0 is the whole path and enum/1 is `En`. At c89e27045 and at the head the manifest pins enum/1 as `fcs resolved S13.fsi@16..18 | ours decline`. Only enum/0 commits, and it commits to the case at 27..30. No other later-file site names the enum type. The message's sentence that we commit "the enum type, as FCS does" is therefore false. The code only declines, so this is a wording error.

## 14. `unmark`'s doc gives the wrong range for FCS's record of a qualifier

R4: tidiness. In `c89e27045`, at `crates/sema/tests/all/signature_use_grid.rs:316`.

**What goes wrong.** The doc says "FCS records a qualified name over its whole path, and each prefix naming an entity over that prefix". Someone following it to add a row would mark `‹‹{M}.En›.One›`. FCS's record for the type is at the segment `En` alone, and sites match on an exact range, so that probe would not find it.

**Evidence.** The one nested row marks the segment (`‹{M}.‹En›.One›`, line 133), and the manifest shows FCS resolving exactly that range (enum/1). `use_grade` requires `u.start == start && u.end == end`. In FCS, `ResolutionInfo.AddEntity` is given `id.idRange` (NameResolution.fs:3435; :3360 through the `idRange` argument its callers pass as `id.idRange`), and `SendEntityPathToSink` reports at that range.

**Suggested fix.** Reword to: "FCS records a qualified name over its whole path, and each qualifier naming an entity over its own segment."

**Second reader.** FCS records each qualifier at its own identifier: every `AddEntity` call on these paths passes `id.idRange`, or an `idRange` argument that callers fill with `id.idRange`, and `SendEntityPathToSink` reports at that range. The manifest agrees: enum/1 is marked on `En` alone and FCS resolves it there. `use_grade` matches on exact start and end, so a mark over the prefix `S13.En`, which is what the doc describes, would find no such record. The doc is right only for a one-segment prefix.

## 15. `enter_block` is described as working from a header that signature files share, but it reads implementation declarations and only `walk_file` calls it

R4: tidiness. In `1b0533365`, at `crates/sema/src/resolve.rs:255`.

**What goes wrong.** The title says entry and exit are "functions of the header", and the doc says "Enter a top-level block from its header, which implementation and signature files share". A reader would conclude that a signature's block can be passed in. For a `rec` block, a `namespace global` block or an `[<AutoOpen>]` module, the function also walks `module.decls()`, the implementation-side declarations. A signature's declarations are read with `sig_decls()`, and what a signature puts in later files' root scope is already computed by `signature_contributions`.

**Evidence.** resolve.rs:294 is `collect_nested_module_names(module.decls(), &mut rec_module_names)`. `block_start_contributions(module)` calls `decls_contribution(module.decls())` and `enter_rec_block(module.decls(), pos)` (contributors.rs:1031, 1035, 1064). The only call to `enter_block` is in `walk_file(file: &ImplFile, …)` at resolve.rs:229. The signature walk added by the next commit (signature_walk.rs) goes over the file in preorder and calls neither function.

**Suggested fix.** Drop "which implementation and signature files share" from the doc and the message, and say the function enters an implementation file's top-level block from its header and declarations.

**Second reader.** In its favour, the `ModuleOrNamespace` node type really is shared: `SigFile::modules` returns it, and kind, long_id, is_rec and attributes read the same way. But `enter_block` is not a function of the header alone. It calls `collect_nested_module_names(module.decls(), ..)` for a `rec` block. Through `block_start_contributions` it also calls `decls_contribution(module.decls())` for a `namespace global` or possibly AutoOpen module, and `enter_rec_block(module.decls(), ..)`. `decls()` casts to the implementation-side `ModuleDecl`, while signature declarations need `sig_decls()`. The only caller is `walk_file`, and the signature walk uses neither function. The title and doc therefore misdescribe what it reads. Behaviour is unaffected.

## 16. All three messages point to suite results "in the section below once run", and there is no such section

R4: tidiness. In `c89e27045,`, at `crates/sema/src/resolve.rs:263`.

**What goes wrong.** Someone reading a message to learn whether the full suite passed finds a pointer to nothing. It matters most for 1b0533365. Its claim is that nothing changed, and it names the full borzoi-sema suite as the check that every manifest is byte-identical, but it never says whether that suite ran.

**Evidence.** c89e27045: "The hostile:: test and the full suites are in the section below once run." 1b0533365: "The full borzoi-sema suite, which checks every manifest byte-identical, is in the section below once run." dc40bdc49: "The full borzoi suite is in the section below once run." In each message only the trailers follow, and the repository has no git notes. The brief asks each message to "Say plainly if something wasn't run".

**Suggested fix.** When each commit lands, replace the sentence with the suite's result, or with "not run".

**Second reader.** All three messages say the full suite is "in the section below once run", and in each only the Co-Authored-By and Claude-Session trailers follow. The repository has no git notes, and I found no such section in the stack's files. "Once run" hints that the suite had not finished, but the result is never given. The brief asks for the test groups run with their results, and for a plain statement when something wasn't run. For 1b0533365 the missing result is the evidence for its byte-identical claim. A pull request description on GitHub could hold the section, but I could not check one from here.

## 17. Five comments still say that nothing in a signature file is resolved

R4: tidiness. In `f69f4b88b`, at `crates/sema/src/resolve.rs:1619`.

**What goes wrong.** A reader of `FoldOutput::build` is told that a signature file "records nothing at its own slot", three lines above the call that now records into it. The public doc of `resolve_project_files` says the same, and so do comments in the LSP and corpus-diff.

**Evidence.** - crates/sema/src/resolve.rs:1619: "A signature file owns no `ItemId` range and records nothing at its own slot", directly above `signature_walk::walk(...)`.
- crates/sema/src/resolve.rs:1539-1540: "an inert [`ResolvedFile`] (empty resolutions and exports ...)".
- crates/sema/src/resolve.rs:1978-1980: "The [`ResolvedFile`] a signature file's Compile slot holds ... records nothing at its own slot".
- crates/lsp/src/handlers/definition_availability.rs:329-330: "nothing in a signature file has a resolution".
- crates/corpus-diff/src/deferral_shape.rs:67-69 and 616: "records no resolution of its own inside it" and "sema records nothing inside one".

**Suggested fix.** In each, say that only explicit type parameters and their uses are recorded, or delete the sentence.

**Second reader.** All the quoted comments are still in the branch head and are now false. resolve.rs says a signature 'records nothing at its own slot' directly above the call to `signature_walk::walk`. The doc of `resolve_project_files` still says 'empty resolutions'. The classify_signature doc in definition_availability.rs says 'nothing in a signature file has a resolution'. deferral_shape.rs says twice that sema records nothing inside one. The `signature_slot` doc is the weakest case: that function itself still records nothing, but the doc describes the ResolvedFile the slot holds, which now has resolutions. The commit updated only the comments in model.rs. AGENTS.md requires comments to describe the code's current state.

## 18. The commit message points to full-suite results that it doesn't contain

R4: tidiness. In `f69f4b88b`, at `crates/sema/src/resolve/signature_walk.rs:1`.

**What goes wrong.** The message says "The full suites at this commit are in the section below once run." There is no such section. The message ends two lines later, so nothing records whether the full borzoi-sema and borzoi suites passed on this commit.

**Evidence.** The last paragraph of `git log -1 --format=%B f69f4b88b` lists four filtered test groups, then that sentence, then "Not run: the corpus gate, so crates/corpus-diff/manifests/project_corpus.txt is not regenerated." Nothing follows. The ticket lists borzoi-sema, borzoi and borzoi-corpus-diff as its suites.

**Suggested fix.** Run the suites and state the results, or replace the sentence with "Not run: the full suites".

**Second reader.** The commit message says 'The full suites at this commit are in the section below once run.' It then ends with the sentence that the corpus gate was not run. There is no later section, no git note, and no later commit in this checkout that supplies results. The brief requires the commit to state which test groups ran and their results, and to say plainly if something wasn't run. The message names filtered groups only, and leaves a placeholder where the full-suite results should be.

