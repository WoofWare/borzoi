# Fix what the review found in `sema-declared-names`

Stack `fix-sema-declared-names`. Branch: `claude/night/fix-sema-declared-names`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/sema-declared-names.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/sema-declared-names-sq4m2i` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/sema-declared-names-sq4m2i
    git switch -c claude/night/fix-sema-declared-names FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of sema-declared-names`, so the coordinator knows you have finished.

## 1. A prototype that failed to parse is now defined and committed to, where it used to decline; the "dotted name still declines" claim is false

R2: wrong on contrived input. In `4d72837fe`, at `crates/sema/src/resolve/decls.rs:1003`.

**What goes wrong.** A file whose `extern` is half-typed or malformed after its name:

module M
let f x = x + 1
extern int f
let g = f 1

(or `extern int f.g(int y)` on the third line). Our parser reports an error but still builds an EXTERN_DECL whose LONG_IDENT holds the one identifier `f`. The new code takes the `single` branch, calls `define_extern`, and commits the `f` in `g` to the broken prototype.

FCS has no error production inside `cPrototype`. The parse error discards the whole declaration (`moduleDefns: | error topSeparators moduleDefnsOrExpr { $3 }`), so no extern `f` exists and `f 1` binds the earlier `let f`. I read FCS's answer off the grammar; I did not run it. The same goes for an `f` brought in by an earlier `open`, and for later files that open M.

Before this commit the arm pushed a declining mark for the name, so the use declined. The commit message says a dotted prototype is "unchanged, and still declining". The parser never builds a dotted name, so `extern int A.B()` arrives as the single name `A` and is defined.

**Evidence.** decls.rs:1003-1009: `let single = ext.name().and_then(|name| { let mut idents = name.idents(); let first = idents.next()?; idents.next().is_none().then_some(first) }); if let Some(name) = single { self.define_extern(ext, &name); }`. Nothing checks that the prototype is complete.

crates/cst/src/parser/decls_binding.rs, `parse_extern_decl_at`: the name is "a *single* identifier ... *not* a dotted path (`extern int A.B()`)". It bumps at most one IDENT_TOK into the LONG_IDENT, then on a missing `(` pushes "expected `(` after extern declaration name" and still finishes the EXTERN_DECL.

crates/cst/tests/all/parser_diff_extern.rs, `extern_non_ident_name_rejects`: `extern int A.B()` is an FCS parse error.

pars.fsy:3254 `cPrototype: | EXTERN cRetType opt_access ident opt_HIGH_PRECEDENCE_APP LPAREN externArgs rparen` is the only production.

The false claim ("no name or a dotted one, which parser recovery alone builds") is repeated at decls.rs:1011-1012, model.rs:3009 and docs/unmodelled-contributors.md row 9.

**Suggested fix.** Take the `define_extern` branch only when the EXTERN_DECL has its own LPAREN_TOK and RPAREN_TOK children, and send every other prototype to the existing declining arm. Reword the three comments and the message from "no name or a dotted one" to "no name, or no complete argument list". Add the two sources above as a test that `f` in `g` does not commit to the prototype.

**Second reader.** The code does what the report says, but its same-file example is wrong about FCS. The defect survives in the later-file case the report also names.

Our side: `parse_extern_decl_at` puts exactly one IDENT_TOK in the LONG_IDENT. On a missing `(` it only pushes an error and still finishes the EXTERN_DECL. decls.rs then takes the `single` branch and calls `define_extern`, with no check on the recovery or on the parentheses. The parent commit pushed a declining mark and marked the module as hiding names.

FCS side: I replayed the token streams, written out by hand from LexFilter, through the LALR tables in the F# checkout's generated pars.fs. That file is from January 2026; the productions involved are the same in the current pars.fsy. In both of the report's sources the parser shifts `error` at `opt_attributes error`, not at `error topSeparators ...`. It then discards everything after the broken extern, including `let g = f 1`. So FCS has no `f` use there to disagree with, and the claim that `f 1` binds the earlier `let f` is false for those two files.

What survives: FCS keeps `let f` and drops the extern. A later file that does `open M` and uses `f` therefore binds `let f`, while we now export the extern as the later item of that name and commit to it. The same happens in one file when the broken extern is last in a nested module: `module N = (let f x = x + 1; extern int f)` followed by `let g = N.f 1`. In the replay FCS keeps `g` and has only `let f` in N. Both declined before this commit.

No ruling puts F# files with parse errors out of scope, and ruling 1 counts contrived input. The statement that a dotted prototype is unchanged and still declines is also false, because the parser never builds a dotted name: `extern int A.B()` is defined as `A`.

R2 is right. The regression test should use the later-file or nested-module shape, not the report's two sources. An fcs-dump run on those shapes would confirm it.

## 2. Inference's list of binders whose use F# rejects doesn't include externs, so an error-level `[<Obsolete>]` extern now yields a wrong type

R2: wrong on contrived input. In `4d72837fe`, at `crates/sema/src/infer/facts.rs:233`.

**What goes wrong.** module M
[<System.Runtime.InteropServices.DllImport("x"); System.Obsolete("gone", true)>]
extern int f(int x)
let h y =
    ignore (f (if y then 1 else 2))
    3

FCS raises at the use of `f` (`TcVal` runs `CheckValAttributes ... |> CommitOperationResult`). The enclosing `TcExpr` recovers, and the argument is never checked. `y` stays unconstrained and `h` generalises to `'a -> int`.

We now resolve `f` to an in-file def that `declines_use` does not know is rejected. The binding therefore stays complete and the argument is walked. `if y` decides `y : bool`, and we publish `h : bool -> int` and `y : bool`.

Before this commit `f` was unresolved, which ended the prefix before the argument was walked, so nothing was published. The same shape with a `let f` declines through `RejectedUse`. I traced this by reading; I did not run it.

**Evidence.** facts.rs, `rejected_use_defs`, is documented as "The defining ranges of every binder in `file` whose binding carries an attribute that may make F# **reject a use** of it". Its loop handles only `LetDecl::cast(node)` and `LetOrUseExpr::cast(node)`, and otherwise does `continue`, so an EXTERN_DECL is never collected.

values.rs:60 `declines_use` consults only that set (`use_may_be_rejected`) and `is_withheld`.

application.rs `infer_callee_spine`: for an Ident with a def, `if self.declines_use(scope, def) { return None }`, else `Some(self.value_use(scope, def))`. `apply` then calls `infer_arg` on every argument even when the callee is tainted.

expr.rs `constrain_bool`: with `scope.complete` and an untainted parameter it decides `bool` and equates the parameter's slot. finish.rs publishes the function's ground type and its parameters' slots.

CheckExpressions.fs:2793 `CheckValAttributes g vref m |> CommitOperationResult`, and 5585-5593, the recovery in `TcExpr`.

**Suggested fix.** In `rejected_use_defs`, also match `ExternDecl::cast(node)`, and insert the name token's range when the declaration's own attributes may reject a use or it sits in a rejecting module. Add the source above beside `inference_types_nothing_through_an_extern`. Declining every use of an extern in `declines_use` would also work and is narrower.

**Second reader.** I traced it and could not refute it.

Our side: `rejected_use_defs` collects binders only from `LetDecl` and `LetOrUseExpr`, so an attributed EXTERN_DECL is never in the set and `declines_use` returns false for it. `def_at` now finds the extern's own item, so `infer_callee_spine` returns `value_use`. That taints the extern's variable but does not mark the scope incomplete. In `apply`, the tainted-variable branch only taints the domain and result. `relate` goes through `decide` to `decline`, which also only taints. The argument is then walked with `scope.complete` still true. `constrain_bool` finds `y` an untainted parameter with a slot, so it decides `bool` and equates the slot. The statement `ignore (...)` is ground `unit` and the body is `int`, so `finish` publishes `h : bool -> int` and `y : bool`.

FCS side: `TcVal` runs `CheckValAttributes g vref m |> CommitOperationResult`, which raises for an error-level Obsolete before the delayed argument is checked. `TcExpr` recovers with an error type, so `y` is never constrained and `h` generalises to `'a -> int`.

Before this commit the unresolved callee made `infer_app` mark the prefix incomplete. The same shape with a `let f` declines through `RejectedUse`, which exists for exactly this case. The existing guard test uses only a plain DllImport extern, so it does not cover this.

The program is one F# rejects, so the input is contrived and R2 is right. Running the infer differential on the source would confirm FCS's answer, which I read from its source.

## 3. A qualified use of a declined exception abbreviation now commits to an earlier file's exception (valid code, was right before)

R2: wrong on contrived input. In `189bd9603`, at `crates/sema/src/resolve/lookup.rs:4150 (reached because crates/sema/src/resolve/decls.rs:2278 exports no item)`.

**What goes wrong.** Valid F#, two files. A.fs: `module Errors` / `exception NotFound of string`. B.fs: `module Client` / `module Errors =` / `    exception NotFound = Errors.NotFound` / `let v = Errors.NotFound "x"`. (`exception NotFound = System.Exception` with `let v = Errors.NotFound` does the same.) FCS searches the latest module named `Errors` first, finds the abbreviation there, and binds `Client.Errors.NotFound` in B.fs. We commit the whole path to A.fs's `NotFound`. Before this commit the abbreviation was exported at [Client, Errors, NotFound], so we bound B.fs's, correctly. The claim says no use of a declined `E` falls through to an outer `E`; the new grid probes only bare, pattern and opened `E`, never `Module.E`.

**Evidence.** Traced by reading, not run. `decline_exception_abbreviation` pushes only a mark and an `OpaqueCase` decl, no `ExportedItem`. In `resolve_long_ident`, `resolved_project_module(["Errors"])` gives [Client, Errors]. `qualified_value_in` (lookup.rs:3211) then calls `contested_qualified_expression`, which returns None when `decls.count <= 1` (the OpaqueCase counts as one), finds nothing in `out.items` or in `preceding` at that path, and returns `Absent`. Control falls to line 4150, `self.earlier_file_qualified_member(&written_path)`, documented as having 'no head-guard', which looks up [Errors, NotFound] as written from the root and gets `Bound` to A.fs's item. FCS: `ResolveLongIdentAsModuleOrNamespaceThen` takes the first success over the modrefs, latest first.

**Suggested fix.** In `contested_qualified_expression`, return `Some(QualifiedMember::Declined)` when the container's only declaration of the name is one we count but cannot bind (count 1, no item at the path). Its doc already promises that for 'a declaration we count but cannot bind', but only above count 1. Add a `Module.E` probe to `abbreviation_targets_agree_with_fcs` with an earlier root module of the same name.

**Second reader.** I could not refute this; read, not run. `exception NotFound = Errors.NotFound` has a dotted target, so `relative_single` fails and `decline_exception_abbreviation` pushes only a mark and an `OpaqueCase` decl, with no item. For `Errors.NotFound "x"` none of the earlier branches stops the path: `classify_same_file_module_qualified_case` returns `Miss` for two segments, there is no open, and `Errors` has no scope entry. `qualified_value_in([Client, Errors], NotFound)` counts one declaration, so `contested_qualified_expression` returns None, no item is found, and the answer is `Absent`. `earlier_file_qualified_member([Errors, NotFound])` then binds A.fs's exception. FCS takes the first success over the modules named `Errors`, latest first, and `ExceptionDefinitionsByDemangledName` of `Client.Errors` has the abbreviation. This breaks the commit's claim that no use falls through to an outer `E`. The grid has no `Module.E` probe. Label changed from R1 to R2: the code is valid F# and this is a regression, but it needs an exception abbreviation with a dotted or .NET target, in a nested module that shares its name with an earlier file's root-level module, where both declare the same exception name. An earlier module inside a namespace is not reached by the as-written lookup. A two-file row in the grid with a `Module.E` probe would confirm it.

## 4. A declined abbreviation that carries an error-level attribute no longer declines the binders in its pattern

R2: wrong on contrived input. In `189bd9603`, at `crates/sema/src/resolve/decls.rs:2278 (consumer: crates/sema/src/resolve/types.rs:4017)`.

**What goes wrong.** `module M` / `module Inner =` / `    exception X of string` / `[<System.Obsolete("no", true)>]` / `exception E = Inner.X` / `let f (e : exn) = match e with E x -> x | _ -> ""`. FCS defines `E`, then at the head `E x` raises on E's own error-level attribute before it checks the arguments, so `x` is never bound. We now intern `x` and commit the use `x` to it. Before this commit both declined. A later file that opens M has the same regression.

**Evidence.** The old arm always defined an abbreviation with `on_type: exn.abbrev_path().is_some() || ...`, so the head resolved to a case whose `may_abandon_pattern()` was true and the arguments were marked undecided. Now the head meets a contributor mark, `applied_active_pattern_case` returns None, and the only guard left is types.rs:4017, `case_named_may_reject_use(name)`. That reads `index.case_attributes` (keyed by DefId), `under_attributed_module`, the assemblies, and the earlier files' `rejecting_case_names`, which model.rs derives from `exports.items`. A declined `E` has no def and no item, so all are false. FCS: `ApplyUnionCaseOrExn`, `Item.ExnCase ecref -> CheckEntityAttributes g ecref mItemIdent |> CommitOperationResult`. `decline_head_cases` in 13b3d122f drops the attributes of the cases it declines in the same way.

**Suggested fix.** Treat an applied pattern head that stops at an opaque-case decline as undecided, so its arguments decline, in place of recording attributes for binders that have no def.

**Second reader.** The trace holds. The mark that `push_contribution` leaves for `E` makes `case_reference_scan` return `Err(UnmodelledContributor)`, so `applied_active_pattern_case` is None and `undecided` stays false. The last guard, `case_named_may_reject_use("E")`, reads `case_attributes`, `under_attributed_module`, the assemblies and the earlier files' `rejecting_case_names`. A declined `E` has no def and no exported item, so none of them names it, and `x` is interned and its use committed. Before the commit, `on_type` was true for every abbreviation, so the arguments were marked undecided. In FCS, `CheckPatterns.ApplyUnionCaseOrExn` runs `CheckEntityAttributes ... |> CommitOperationResult` on the abbreviation's own entity before it looks at the arguments. An error-level Obsolete raises there and `x` is never bound, which is the rule `CaseAttributes`' doc states. The code is code FCS rejects, so R2 is right. `decline_head_cases` also records no attributes for the cases it declines. An FCS-graded probe of `x` would confirm it.

## 5. FCS names the type of `type A.B = ...` `A`, so later uses of `A` and of its record labels still commit to the wrong declaration

R2: wrong on contrived input. In `13b3d122f`, at `crates/sema/src/resolve/decls.rs:659`.

**What goes wrong.** (1) `module M` / `type A = { Y : int }` / `module N =` / `    type A.B = { X : int }` / `    let f (v : A) = v`. FCS binds the annotation to the type declared at `A` in `A.B`; we commit it to M's `A`. (2) `module M` / `type R = { X : int }` / `type A.B = { X : int }` / `let f r = r.X`. FCS's label table is headed by the dotted record's `X`; we answer R's `X` and infer `r : R`. The commit claims that after a dotted head 'every later answer agrees with FCS or declines', and says FCS defines the labels 'but not the type'.

**Evidence.** FCS `ComputeTyconName`: `if longPath.Length <> 1 then errorR(...)` (not `error`), then `let id = longPath.Head`, so the type exists and is called `A`. Issue 1416 says so too. Ours: the non-genuine branch only calls `decline_head_cases`, which returns at once for anything but a union. `define_type` and `define_record_labels` run only under `single_ident`, so `in_file_type_at("A")` (types.rs:3733) finds M's `A` with `at_arity == 1` and returns Ok, and `field_label` (labels.rs) finds R's entry with `certain` true. The test `dotted_heads_agree_with_fcs` (resolve_types.rs:713) probes `B`, which FCS never defines, and `{ X = 1 }`, which we never resolve. It has no probe of `A` or `r.X`, and its Outer module declares no `A`.

**Suggested fix.** Narrow the claim, the commit message and the test's doc to union cases, and record `A` and the labels as known wrong answers. Or, in the non-genuine branch, decline the head's first segment as a type name and push the record's labels as entries with `certain: false`.

**Second reader.** Confirmed from source. `ComputeTyconName` reports with `errorR` and goes on with `longPath.Head`, so the type exists and is called `A`. `ComputeTyconDeclKind` ignores a failed resolution of the dotted path, so the group is not abandoned, which is also why the commit's own test sees the cases bind. Ours: a dotted head goes only through `decline_head_cases`, which returns at once unless the body is a union, plus a name shadow and a `Type` decl with no info. Neither is read before `in_file_type_at("A")`, which finds M's `A` with `at_arity == 1` and returns Ok, so the annotation inside `N` commits to the wrong type. For labels, `define_record_labels` runs only for a single identifier, so `field_label` still answers R's `X` as certain where FCS's table is headed by the dotted record's. The wrong answers are older than the commit, but its claim says every later answer agrees or declines, and its message says FCS does not define the type. Issue 1416 already says FCS names it `A`. The test probes only `B` and `{ X = 1 }`. The input is contrived, so R2.

## 6. FCS drops the whole type group that holds a `global`-headed type from scope, but only that type's own union cases decline

R2: wrong on contrived input. In `13b3d122f`, at `crates/sema/src/resolve/decls.rs:807`.

**What goes wrong.** (1) Outer.fs has `type U = | Case`. Then `module M` / `open Outer` / `type global = { X : int }` / `and T = | Case` / `let v = Case`. FCS binds `Case` to Outer's; we commit T's. An annotation `(v : T)` likewise commits to T, which FCS does not have in scope. (2) `module M` / `type R = { X : int }` / `type global = { X : int }` / `let f r = r.X`. FCS answers R's `X`; we answer the `global` record's `X`. The claim is that every later answer agrees with FCS or declines, for union, record, enum and class bodies.

**Evidence.** FCS `ComputeTyconDeclKind` calls `ResolveTypeLongIdent` on the definition's own path. For a lone marker `ResolveTypeLongIdentPrim` does `error (Error(FSComp.SR.nrGlobalUsedOnlyAsFirstName(), ...))`, which raises out of `TcMutRecDefinitions`. The handler in `TcModuleOrNamespaceElementNonMutRec` returns the environment from before the group, after the group's types were already published to the module. That is why the new test sees the cases missing in the module but exported, and it applies to every type and label in the group. Ours: line 807 special-cases only the marker type's own union cases. Line 717 still calls `define_record_labels` for it with a certain entry, and sibling definitions go through `define_type` and `define_union_cases` as usual. The test has one marker row, a lone union.

**Suggested fix.** Narrow the claim to a lone `global`-headed union. Or, when any definition in the group is headed by the marker, decline every name the group contributes to the module's bare scope. The comment at line 803 should give the cause: FCS abandons the group.

**Second reader.** Confirmed from source. For a lone marker `ResolveTypeLongIdentPrim` calls `error`, which raises. `ComputeTyconDeclKind`'s `|> ignore` does not catch it, so it leaves `TcMutRecDefinitions`. The handler in the module-element checker recovers, and the environment from before the group is what later declarations see, although Phase 1 has already published the types. The commit's own observation (cases missing in the module but exported) fits this. Ours: only the marker type's own union cases go to `decline_head_cases`. A sibling `and T = | Case` takes `define_type` and `define_union_cases` as usual, so `Case` and `(v : T)` commit to T. `define_record_labels` runs for the marker type itself with a certain entry, so `r.X` answers the `global` record's `X` where FCS answers R's. The record case is squarely inside the claim, which names record bodies and says every later answer agrees or declines. The only marker row in the test is a lone union. FCS rejects the file, so R2. Adding a record row and an `and` row to `dotted_heads_agree_with_fcs` would confirm it.

## 7. Comments in the resolver still say an extern is never interned and hides its module

R4: tidiness. In `4d72837fe`, at `crates/sema/src/resolve/contributors.rs:764`.

**What goes wrong.** No wrong answer. After this commit a named extern is interned, found by `lookup`, listed in the export index, and does not mark its module hidden. These comments state the opposite as the reason for the guards beside them, so a reader checking those guards is misled. The commit corrected the same statement in several tests and in the docs table, but not here.

**Evidence.** contributors.rs:764-766: "in a file with a real root, an `extern` or an `[<AutoOpen>]` type marks a module hidden and is recorded by name for its `open`s".

contributors.rs:100-103 (`module_opens`): what the open's fold "does not model: its `extern`s and constructible types".

prescan.rs:91-93: "each `extern` prototype's name (... which the decl arm deliberately never interns)".

prescan.rs:355-360: "the decl arm deliberately does not intern it as a usable value. Both halves of the fallback's \"not a value\" evidence therefore miss it".

exprs.rs:1176-1178: "an `extern` prototype (`extern int Thing(int x)`, which is never interned) — each of which FCS binds but `lookup` misses". exprs.rs:1206-1207: "`lookup` misses them exactly as it misses an `extern`".

lookup.rs:1495-1501 and 3074-3076 list an `extern` among the "value-space names we cannot enumerate". lookup.rs:3315-3316 calls it "a declaration we count but cannot bind".

tests/all/assembly_union_case_table.rs:1898: "a value binder the walk never interns".

**Suggested fix.** Delete `extern` from these lists. In prescan.rs, say only that the name has no pattern for the binder walk to reach.

**Second reader.** The quoted comments are at the cited places at the head, and they are out of date. After this commit a prototype named by one identifier is interned by `define_extern`, pushed into the module frame, exported as an `Item`, and does not call `note_hidden_value_module`.

The following are now false for every well-formed extern:
- prescan.rs:91-93 and 355-360: the decl arm 'deliberately never interns' it, and both halves of the evidence miss it.
- exprs.rs:1176-1178 and 1206-1207: 'never interned', and `lookup` misses it.
- contributors.rs:764-766: an extern 'marks a module hidden'.
- contributors.rs:100-103: the open's fold does not model the module's externs.
- lookup.rs:1495-1501, 3074-3076 and 3315-3316: an extern is a name we cannot enumerate or cannot bind.
- assembly_union_case_table.rs:1898: 'a value binder the walk never interns', in a file this commit edited.

The best defence is that a nameless recovered prototype still takes the old arm and still hides its module. But the comments speak of externs in general, and prescan.rs and exprs.rs give a well-formed `extern int Thing(int x)` as their example. The commit corrected the same statement in docs/unmodelled-contributors.md rows 4 and 9 and in model.rs, so these were missed. The brief requires comments to describe the code as it is now. No answer changes, so R4 is right.

## 8. Six comments still say the raw keyword is named `global`, and the declines of issues 1397 and 1398 changed though the message says they were not attempted

R4: tidiness. In `13b3d122f`, at `crates/sema/src/resolve.rs:2872; crates/sema/src/resolve/decls.rs:2342; crates/sema/src/resolve/types.rs:4503; crates/sema/src/resolve/lookup.rs:3992 and 4387; crates/sema/tests/all/global_root_grid.rs:776`.

**What goes wrong.** With ``type ``global`` () = static member Zero (x : int) = x`` in scope, `type global with` / `    static member Extra = 1` used to make a later ``` ``global``.Zero ``` decline. The comment at types.rs:4503 still says it does. The code now files the suppression under `` `global` ``, so that use emits. By issue 1398's account of FCS the new answer is right, but no row holds it.

**Evidence.** `id_text` of the raw keyword now returns `MARKER_NAME`. Yet `single_ident`'s doc says its name 'is the escaped global's, where FCS names the type `global` (#1416)'. `decline_abbreviation_case`'s doc says 'its mark is published under `global`' while the code calls `mark_decl(&id_text(&case))`. `index_augmentation_members`'s doc says a bare `global` 'withholds the members' of an escaped type while the code inserts `id_text(last)`. lookup.rs says the two 'share the normalised text'. The grid's `BarePosition` doc says 'the walk interns that type as' the escaped name. The message says 'issues 1397 and 1398 are not attempted'.

**Suggested fix.** Correct or delete the six comments. Say in the message that the declines of 1397 and 1398 are gone, and add the one grid row each issue asks for.

**Second reader.** All six comments are at the places named and are false at the head. `ident_name` now returns MARKER_NAME (`global` with backticks) for the raw keyword. `single_ident`'s doc still says its name is the escaped identifier's. `decline_abbreviation_case`'s doc says the mark is published under `global`, but it is filed under `id_text(&case)`. `index_augmentation_members`' doc says a bare `global` withholds an escaped type's members, but it inserts `id_text(last)`, and the reader at lookup.rs:7568 looks up the escaped type's own name. The two lookup.rs comments say the marker and an escaped binder share the text `global`. The `BarePosition` doc says the walk interns the type under the escaped name. One correction to the report: the message does say the rename may settle 1397 and that no row was added, so that half is partly disclosed. It says nothing of the changed suppression for 1398. No wrong answer is shown, so R4.

## 9. The rewritten comment on `seal_assembly_readings` says the walk reads back no assembly-rooted resolution, but it does in several places

R4: tidiness. In `189bd9603`, at `crates/sema/src/resolve.rs:2475`.

**What goes wrong.** No wrong answer shown. The comment uses this claim to argue that sealing at the end equals demoting at every insert 'by construction', and names the exception abbreviation as the only reader. A reader who trusts that would miss the sites that do branch on an unsealed assembly resolution.

**Evidence.** `decline_abbreviation_case` (decls.rs:2358) reads `self.out.resolutions.get(...)` and matches `Some(Resolution::Entity(_)) => true`. exprs.rs:1402 matches `Some(Resolution::Member { parent, .. }) if self.assemblies.is_module(*parent)`. custom_operations.rs reads back `Resolution::Member` (line 722 on) and `Resolution::Entity(h)` (line 909 on). The commit message says this comment was 'stale' and is 'now corrected'.

**Suggested fix.** Delete the sentence and the 'equivalent by construction' argument that rests on it. Say only that the maps are swept once at the end.

**Second reader.** The rewritten sentence is false. `decline_abbreviation_case` reads the recorded resolution and branches on `Some(Resolution::Entity(_)) => true`. The callee classifier at exprs.rs:1402 branches on `Resolution::Member { parent, .. }` of an assembly module. custom_operations.rs reads recorded resolutions back and matches `Resolution::Member` (line 735) and `Resolution::Entity(h)` (line 914). These are assembly-rooted and are read before the seal, so sealing at the end is not equivalent by construction to demoting at each insert: with a demoted Entity, `decline_abbreviation_case` would push its mark instead of returning. The earlier wording was wrong too, but this commit rewrote the sentence and says it is now corrected. No wrong answer is shown, so R4.

## 10. The message says every other `Unretained` beside a clean parse was switched, but one in sema and one in corpus-diff remain

R4: tidiness. In `aa24a4735`, at `crates/sema/src/resolve/custom_operations.rs:1126; crates/corpus-diff/tests/project_resolution.rs:235`.

**What goes wrong.** Both sites assert `p.errors.is_empty()`, drop the parse, and hand the fold `SyntaxRecovery::Unretained`. That is the pattern the commit says it removed everywhere except resolve_incremental_diff.rs and resolve_project.rs.

**Evidence.** Message: 'Every other site that hard-coded `Unretained` beside a clean parse now takes the parse's recovery', then 'resolve_incremental_diff.rs and resolve_project.rs keep `Unretained`'. custom_operations.rs:1126: `.map(|(f, q)| ProjectFile::new(f, q, SyntaxRecovery::Unretained))`, after `assert!(p.errors.is_empty(), ...)` for each file. project_resolution.rs:235 has the same line after the same asserts.

**Suggested fix.** Narrow the sentence to the files under crates/sema/tests/all that the commit lists.

**Second reader.** Both sites exist at `aa24a4735` and are unchanged from the base commit. custom_operations.rs:1126, in a unit test, and corpus-diff's project_resolution.rs:235 each assert `errors.is_empty()`, keep only the tree, and pass `SyntaxRecovery::Unretained`. The message says every other site that hard-coded `Unretained` beside a clean parse now takes the parse's recovery, and names only resolve_incremental_diff.rs and resolve_project.rs as keeping it. The list after the colon shows the author meant the files under crates/sema/tests/all, and the ticket's own list did not name these two, so only the sentence is too wide. The commit's claim about `resolve_signatures::project` is unaffected. R4 is right.

