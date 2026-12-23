# Fix what the review found in `sema-enums-and-labels`

Stack `fix-sema-enums-and-labels`. Branch: `claude/night/fix-sema-enums-and-labels`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/sema-enums-and-labels.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/sema-enums-and-labels` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/sema-enums-and-labels
    git switch -c claude/night/fix-sema-enums-and-labels FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of sema-enums-and-labels`, so the coordinator knows you have finished.

## 1. An enum name passed as an argument to a point-free partial active pattern is read as a pattern head, so a same-named project module's value is resolved to the referenced enum's field

R2: wrong on contrived input. In `5cf0714b8`, at `crates/sema/src/resolve/types.rs:4135`.

**What goes wrong.** ```
namespace N
open System
module M =
    module DayOfWeek =
        let Monday = 5
    let (|Is|_|) = fun (a: int) (b: int) -> if a = b then Some () else None
    let f x = match x with Is DayOfWeek.Monday -> 1 | _ -> 0
```
In `Is DayOfWeek.Monday` the argument is an expression to FCS. An expression path searches modules before types, so FCS names the project module N.M.DayOfWeek and its value Monday. We send the argument through the pattern walk. With this commit that walk records Entity(System.DayOfWeek) on the head and Member(DayOfWeek.Monday) over the whole path. Before the commit both ranges declined with case_pattern_head_occupied@explicit_open. This is from reading the code; I did not run it.

**Evidence.** - resolve.rs:2922: `active_pattern_param_arity` returns `None` for the bare-name head `let (|Is|_|) = …`.
- `split_active_pattern_args` (types.rs, partial single-case branch): `let Some(p) = shape.arity else { return false; };`. So `split_applied` stays false and types.rs:4135 calls `resolve_applied_arg_patterns`, then `resolve_pat_types(arg)`, then `record_qualified_case_pattern`.
- There, `type_case_path` returns None at the module-like name, `project_binds_type_simple_name` covers types only, and the new `PatternHead::EnumField` arm commits at ExplicitOpen. The grid's enum/explicitOpen/moduleWithLiteral row shows a same-file module of the name does not stop that commit.
- FCS CheckExpressions.fs:5472-5475: when `paramCount = args.Length` and the result can be unit, all args are the recognizer's parameters.
- FCS NameResolution.fs `ResolveExprLongIdentPrim`: "Otherwise modules are searched first", `moduleSearch ad () +++ tyconSearch ad +++ envSearch`. The pattern path runs `tyconSearch` first.

**Suggested fix.** Decline a multi-segment head found in the arguments of an applied active pattern whose split was refused (partial, `arity == None`). `resolve_pattern_arg_as_expr` already declines a multi-segment head when the split is known.

**Second reader.** I traced this and could not refute it; I ran nothing.

Our side:
- `let (|Is|_|) = fun ...` has a `Pat::Named` head, so `active_pattern_param_arity` gives None (bindings.rs:153).
- `split_active_pattern_args` returns false for a partial single-case shape with no arity. `resolve_applied_arg_patterns` then sends `DayOfWeek.Monday` through `resolve_pat_types`, as a two-segment case pattern.
- In `record_qualified_case_pattern`, `type_case_path` returns None at the module-like name, because the module declares `Monday` and so is not transparent. `record_type_case_path` therefore falls through.
- The same-file module classifier returns Miss for two segments. `project_binds_type_simple_name` looks only at types.
- The assembly walk then finds the BCL enum at the explicit open, and `pattern_head_at` commits it. The grid's enum/explicitOpen/moduleWithLiteral row pins that a same-file module of the name does not stop this commit.
- Nothing later removes the record.

FCS side:
- `paramCount` is 1, there is one argument, and the result is unit option. So the argument is converted by `ConvSynPatToSynExpr` and checked as an expression.
- `ResolveExprLongIdentPrim` runs `moduleSearch` before `tyconSearch`, so it names N.M.DayOfWeek and its value Monday.

This is a wrong target where the parent commit declined, and it breaks certain-implies-exact. It needs a point-free parameterised partial recognizer and a project module named like the opened enum, so it is contrived. A resolve test of this snippet, or a grid row for it, would confirm it.

## 2. An applied annotation whose type argument FCS rejects still commits the label to R's field, where FCS names another record's field

R2: wrong on contrived input. In `4cd826bb6`, at `crates/sema/src/resolve/labels.rs:334`.

**What goes wrong.** Input (one module):

type R<'a> = { F : 'a }
type S = { F : int }
let r : R<Nope> = { F = 1 }

Borzoi: the walk records Local(R) at `R` (arity 1 matches) and records nothing usable at `Nope`. `written_type_name` drops the arguments, so the post-pass records `F` in the last line as R's F.

FCS: the unresolved `Nope` raises out of the whole annotation, which recovers to a fresh error type. With no expected type constructor, ResolveFieldPrim falls back to the label table, whose head is the later record, so FCS names S's F. We commit a different field from FCS. The right answer is to decline.

The same happens for any argument FCS rejects while the head resolves:
- a violated constraint: `type R<'a when 'a : struct> = { F : 'a }` with `let r : R<string> = { F = "" }`
- a type argument given for a measure parameter
- an argument whose type carries an error-level Obsolete

The program is ill-typed, as it is mid-edit. The ticket puts ill-typed rows in scope, but the grid's only ill-typed row is a missing label.

**Evidence.** I read this from source and did not run it.

Borzoi:
- labels.rs:334 is `Type::App(t) => written_type_name(&t.type_name()?)`; `type_args()` is never looked at.
- resolve/types.rs `resolve_type`, App arm: `resolve_type_head(&head, arity)`, then each argument separately. The head's Local does not depend on the arguments.
- record_written_type_labels only checks the resolution at the head name.

FCS, CheckExpressions.fs:
- TcTypeApp calls `TcTypesOrMeasures (Some kindsForArgs) ...`, which uses the non-recovering TcTypeOrMeasure. TcLongIdentType there does `ForceRaise(ResolveTypeLongIdent ...)`.
- Constraints go through `List.iter2 (UnifyTypes cenv env m) tinst actualArgTys`, and AddCxTypeEqualsType ends in RaiseOperationResult, which raises.
- TcTypeOrMeasureAndRecover catches at the whole annotation and returns `NewErrorType ()`.

FCS, NameResolution.fs ResolveFieldPrim: `match tryTcrefOfAppTy g ty with ... | ValueNone -> Some (lookup())`, over eFieldLabels, latest first. BuildFieldMap then picks the first candidate with the same field count, S, and sinks S.F.

Inference already guards both cases:
- infer/annotations.rs, App arm: `args.push(self.annotation_ty(tys, &arg, cx)?)`.
- infer/project_types.rs:229-243: "F# rejects an application that violates one, recovering the binder".

**Suggested fix.** Delete the `Type::App` arm of `written_type_name`, so an applied annotation declines. That gives up the grid row name/genericArity/F and the `R<int>` part of the claim. Add an ill-typed grid row for `R<Nope>` with a later record sharing the label.

**Second reader.** Traced on both sides, read from source and not run.

Borzoi: resolve_type's App arm calls resolve_type_head(R, arity 1), which records Local(R) before and independently of the arguments. `Nope` then leaves no record, and nothing retracts R. written_type_name's Type::App arm keeps only the head name. record_written_type_labels checks only that head's resolution, the FieldOwner and the labels, so F is recorded as R's F. define_fields does not look at R's type parameters or constraints either, so the constraint and measure variants are not guarded.

FCS: TcTypeApp calls TcTypesOrMeasures (Some kinds), which uses the non-recovering TcTypeOrMeasure. TcLongIdentType then does ForceRaise on `Nope`. The first handler is TcTypeOrMeasureAndRecover around the whole annotation, which returns NewErrorType(), a type variable. That applies to both ApplyTypesFromArgumentPatterns and TcExprTypeAnnotated. ResolveFieldPrim's tryTcrefOfAppTy is then ValueNone, so it uses eFieldLabels, latest record first. BuildFieldMap picks the first candidate with the matching field count, which is S, and sinks S.F.

This is a commit that differs from FCS, not a decline. No ruling excludes ill-typed F# input: ruling 1 counts contrived input, and the ruling on checker-refused programs is about the printer. The commit's claim includes `R<int>`, and its own ill-typed rows are meant to stay declined. Inference already guards the same case, in annotations.rs (each argument must type) and project_types.rs (constrained parameters). A grid row for `R<Nope>` with a later record sharing the label would confirm it by running.

## 3. The grid says it covers a second open without the name both before and after, but it has only the later one

R3: a test checks less than it claims. In `2dc558ac2`, at `crates/sema/tests/all/enum_pattern_head_grid.rs:21`.

**What goes wrong.** The module doc says "a second `open` of a namespace with or without it, before or after", and the message says "a second open with and without it, before and after". The row for an earlier open whose enum lacks the name (`open EhLack` then `open EhOpen`, `Hue.Red`) does not exist, so neither FCS's answer nor ours is pinned there.

**Evidence.** `enum Rival` has `LaterOpenWith`, `LaterOpenWithout` and `EarlierOpenWith`. `Rival::ALL` has nine entries and none is an earlier open without the name. The manifest has no such row either.

**Suggested fix.** Narrow the sentence to the three rows that exist: a later open with or without it, or an earlier open with it.

**Second reader.** Confirmed. The module doc says "a second `open` of a namespace with or without it, before or after", and the message says "a second open with and without it, before and after". Both read as four combinations.

`Rival::ALL` has nine entries, of which three are second opens: LaterOpenWith, LaterOpenWithout and EarlierOpenWith. Their opens are [EhOpen, EhOther], [EhOpen, EhLack] and [EhOther, EhOpen]. No row opens EhLack before EhOpen, in the source or in the manifest, and nothing says it is left out.

I changed the label because the grid claims a row it does not check, which is R3 (a test checks less than it claims). The gap is small: the walk tries the latest open first and should resolve that row. Either add the row or narrow both sentences.

## 4. The claimed exemption for F# modules beside the enum under one prefix can never apply: that case declines earlier

R4: tidiness. In `5cf0714b8`, at `crates/sema/src/resolve/assembly.rs:980`.

**What goes wrong.** A C# assembly declares `enum Demo2.Color { Red }` and an F# assembly declares `namespace Demo2` with `module Color`. The use is `open Demo2` then `match x with Color.Red -> …`. The message claims this resolves ("E is the only public entity of that name under that open's prefix but for modules we may rely on being modules (an F# assembly's …)"). The code declines with ContestedRooting. Within one assembly the two cannot coexist either, so the `is_authoritative_module` filter on `types` never changes the enum reading.

**Evidence.** - `assembly_case_pattern_records` returns `Occupied(ContestedRooting)` when `distinct_dlls(&here) > 1`, before `types` is built, so everything left comes from one assembly.
- `enum_pattern_field` needs `node.signature_non_authoritative`. `is_authoritative_module` needs `!fsharp_signature_unreliable(handle)`, which is the same flag negated. The flag is set per assembly and inherited by every entity in it.

**Suggested fix.** Drop the filter: match `here.as_slice()` against `[enum_h]`. Narrow the message to "E is the only public entity of that name under that open's prefix". Keep the authoritative-module test in the union loop, where it does work.

**Second reader.** I could not refute this.
- `assembly_case_pattern_records` returns `Occupied(ContestedRooting)` when `distinct_dlls(&here) > 1`, before `types` is built. Every remaining entity therefore comes from one assembly.
- `enum_pattern_field` requires `signature_non_authoritative` to be true. `is_authoritative_module` requires the same flag to be false. The flag is set per assembly and inherited by its entities, and `from_entities` sets it false for all of them.
- So whenever the enum reading can succeed, the filter on `types` has removed nothing. The exemption for an F# assembly's module can never apply under one prefix.

The commit's claim says the head resolves when E is the only entity of the name under that open's prefix "but for modules we may rely on being modules (an F# assembly's ...)". For a C# enum beside an F# module under one namespace, the code declines instead. The decline is sound, but the claim is false for that input and the filter is dead code. The transparent F# module in the commit's test is under a different open, so it does not exercise this. The authoritative-module check in the later union loop does do work and should stay.

## 5. The docs on undecided pattern binders omit the new reason, a head that names a literal field

R4: tidiness. In `5cf0714b8`, at `crates/sema/src/resolve/types.rs:4187`.

**What goes wrong.** For `match x with DayOfWeek.Monday y -> …` the head now commits to a Member and its arguments are still marked undecided. The docs of the function and of the set that hold this list only two reasons: a head the walk did not resolve, and a head that resolves to a case or exception with an error-level attribute. Neither describes this input.

**Evidence.** - The new condition is `matches!(res, Resolution::Member { .. }) || self.case_attributes_of(res).may_abandon_pattern()` (types.rs:4024).
- The doc of `mark_undecided_pattern_args` still reads "the walk committed no resolution for it … or the head resolves to a case or exception that may carry an error-level attribute".
- The comment on `let mut undecided` and the doc of `Indexes::undecided_pattern_binders` (indexes.rs:325-329) give the same two reasons.

**Suggested fix.** Add "or the head names a literal field, which takes no arguments (FS3191)" to those three comments.

**Second reader.** Confirmed by reading. The condition in types.rs now also marks the arguments undecided when the committed head is a `Resolution::Member`.

Three descriptions still give only the two older reasons, an uncommitted head or a case or exception FCS may reject by its attributes:
- the doc of `mark_undecided_pattern_args`;
- the comment on `let mut undecided`;
- the doc of `Indexes::undecided_pattern_binders`.

For `DayOfWeek.Monday y` the head is committed and is neither a case nor an exception, so none of them covers it. The short comment beside the condition does explain the FS3191 reason, so a reader at that line is not misled. The other three are incomplete as descriptions of the current state.

## 6. The well-known-attribute catalogue does not list Field::obsolete as a place ObsoleteAttribute is decoded

R4: tidiness. In `5cf0714b8`, at `crates/assembly/tests/all/well_known_attributes_sync.rs:228`.

**What goes wrong.** The catalogue records which model fields each decoded attribute feeds. After this commit `[Obsolete]` also feeds `Field::obsolete`, with its own rule that an undecodable payload reads as an error. The entry still names only `Entity::obsolete` and `MethodLike::obsolete`. The test compares attribute names only, so it does not notice.

**Evidence.** - The entry reads `surface: "Entity::obsolete, MethodLike::obsolete (the message/error payload is decoded faithfully at any string length)"`.
- The file's own doc says "`surface` names the model field it feeds".
- `project_field` in ecma335_assembly.rs now sets `obsolete: self.detect_obsolete(&f.attributes).unwrap_or(Some(Obsolete { message: None, is_error: true }))`.

**Suggested fix.** Add `Field::obsolete` to that entry's `surface` text.

**Second reader.** Confirmed. `project_field` now fills `Field::obsolete` from `detect_obsolete`, and `enum_pattern_field` in sema reads it.

The ObsoleteAttribute entry in well_known_attributes_sync.rs still says `surface: "Entity::obsolete, MethodLike::obsolete ..."`. The file's own doc says `surface` names the model field the attribute feeds. Its CompilerFeatureRequiredAttribute entry does list the Field and Property surfaces, so leaving out Field here is an omission and not a convention.

No commit on the branch touches the file. The test compares only attribute names, so it cannot notice. The effect is a stale catalogue text only.

## 7. The message says only project_corpus.txt is left to regenerate, but the exact manifest xml_doc_source_projects.txt moves too

R4: tidiness. In `4cd826bb6`, at `crates/lsp/tests/manifests/xml_doc_source_projects.txt:12497`.

**What goes wrong.** Whoever lands this follows the message, regenerates crates/corpus-diff/manifests/project_corpus.txt and pushes. CI's corpus-diff job then fails at `project-corpus-gate.sh xml-doc-source`. Every record field declaration in the pinned projects, and every label now resolved, is a new graded occurrence that crates/lsp/tests/manifests/xml_doc_source_projects.txt does not list.

Example: LinkedTrie.fs in WoofWare.LiangHyphenation declares record LinkedTrieNode with Char, PatternPriorities, Left and Right, and builds it under `let create (c : char) : LinkedTrieNode`.

The message's list of moved grid rows is also wrong. It says every pos/ row moved but the argument and the lambda, yet pos/unannotated/F still declines. It also omits kind/requireQualifiedAccess/F, which did move.

**Evidence.** - The message names only `crates/corpus-diff/manifests/project_corpus.txt` as moving and not regenerated.
- xml_doc_source_diff/harness.rs:353-362 grades every entry of `resolved_file.resolutions()` that has an in-file def. project.rs uses that `grade` and pins the result in xml_doc_source_projects.txt, with every occurrence listed.
- The same grader's sibling, xml_doc_source_corpus.txt, gained 424 lines in this commit for exactly this reason.
- The projects manifest has LinkedTrieNode's Type def at line 12497 and no Field entries. The commit does not touch the file.
- ci.yml runs `project-corpus-gate.sh xml-doc-source` in the corpus-diff job.
- record_label_use_grid.txt has `pos/unannotated/F fcs S0.F | ours decline` and `kind/requireQualifiedAccess/F fcs Q8.F | ours Q8.F`.

**Suggested fix.** Name xml_doc_source_projects.txt in the message as also needing regeneration, and regenerate both manifests when landing. Correct the list of moved grid rows.

**Second reader.** The harness's grade() walks every entry of resolutions() that has an in-project def. Field declarations now resolve to Local field defs, and grab_rule gives them Declined(UnmodelledDeclaration(Field)). manifest_item writes a line for declined occurrences too, as the 424 new lines in the sibling xml_doc_source_corpus.txt show.

xml_doc_source_projects.txt is an exact manifest graded by the same function. It has no Field-kind lines, was not touched by the commit, and covers projects that declare records, such as LinkedTrieNode. ci.yml runs `project-corpus-gate.sh xml-doc-source` in the corpus-diff job, so that step will fail until the manifest is regenerated.

The message says project-corpus-gate.sh was not run, but it names only project_corpus.txt as moving. The brief asks the commit to say what moved.

The complaint about the row list is also right. pos/unannotated/F still declines, although the message excepts only the argument and the lambda. kind/requireQualifiedAccess/F moved to Q8.F and is not mentioned. This is a defect in the message and in landing the change, not in the product's answers.

## 8. DeferralShape::FieldLabel's doc still says labels are not resolved

R4: tidiness. In `4cd826bb6`, at `crates/corpus-diff/src/deferral_shape.rs:101`.

**What goes wrong.** The enum documents which model the resolver lacks for each shape. After this commit, a label in `{ F = ... }` or `{ r with F = ... }` under a written same-file record type does resolve. The doc now states the opposite of what the code does to anyone reading the census's `field_label` count.

**Evidence.** deferral_shape.rs:100-103: "A **field label**: a record field in `{ F = … }` / `{ r with F = … }` / `{ F = p }`, or a union field named in `Case (field = p)`. Labels are not resolved."

The commit changes crates/corpus-diff/src/handler_diff.rs but not this file. labels.rs `record_written_type_labels` now records those labels.

**Suggested fix.** Replace "Labels are not resolved." with: only a record expression's label under a written same-file type is resolved.

**Second reader.** The doc on DeferralShape::FieldLabel in crates/corpus-diff/src/deferral_shape.rs still says, without qualification, "Labels are not resolved." After this commit, record_written_type_labels records labels in `{ F = … }` and `{ r with F = … }` under a written same-file record type; the grid's pos/letAnnotation and form/copyAndUpdate rows now commit. The commit does not touch the file. AGENTS.md requires comments to describe the code's current state, so the sentence is now false. It affects documentation only: the shape still correctly classifies the labels that remain deferred.

