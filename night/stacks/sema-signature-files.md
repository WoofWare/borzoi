# Type parameters, and names inside signature files

Stack `sema-signature-files`. Branch: `claude/night/sema-signature-files`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** All four rows can start before 1778. Only two things must wait for it: about 430 of the 3,137 qualifiers, and the type names in a .fsi that the tier ladder declines.

I matched declined records in `crates/corpus-diff/manifests/project_corpus.txt` against the corpus sources with text patterns, so every count here is an estimate.

**Qualifiers (3,137).**
- About 2,360 sit on a path whose last segment we already answer. Six loops in `crates/sema/src/resolve/lookup.rs` still record the earlier segments as deferred. No new head lookup is needed.
- Another 348 are one missing case, a referenced enum heading a pattern (`ILOpCode.Nop`). It also costs the 348 last segments.
- About 430 wait for 1778.

**Signature files (1,803).** Nothing inside a .fsi is resolved. About 940 are type parameters, 824 of them declared in an explicit `<'a>` list, and 780 are type names.

**Field labels (686).** No label is resolved. FCS looks a label up in the expected type first, so it is certain where a return annotation names the record (about 380).

**Type parameters (618).** About 460 are implicit parameters in the head of a module-level `let`. About 70 are constraint subjects on explicit lists.

**What changes.** Each row first gets a grid that pins FCS's answer beside ours. Modules and fields become definitions. A signature file gets a walk of its own.

**What changed after review.**
- T2's domain is now stated by argument position, because FCS reads a nested or typed tuple later than the first plan assumed.
- Q4 is split. Instead of a second cross-file answer, the existing `Resolution::EarlierFileType` is renamed and widened to any placed declaration. That needs no new match arms and no new fold field.
- Q5 is split into types and modules. The .fsi walk and field labels then wait only for the types half.
- The stage for labels with no written type (about 180 records) is cut. It needed an index of every referenced record's labels, and 802 will build the label table that answers it.
- 1783 closes in a last stage, not in the label chain.

FCS's answers below are read from the compiler source at 9cfa00a31, not run. Where a grid disagrees, the grid wins and the stage's claim narrows. Paths are relative to the repository root.

**Watch out for:**

- Stop after S2. The next stage needs Q5, from `claude/night/sema-qualifiers`.
- In flight: Nothing in flight owns this code: the queued and moving pull requests are in msbuild, print, the LSP's caches and the oracle sandbox. Q4a renames a variant that hover.rs, definition.rs and references.rs name, so the LSP cache stream may see small mechanical conflicts there.
- In flight: 1778, if it is implemented tonight too: both edit crates/sema/src/resolve/lookup.rs. Put Q1 in before its stages. E1 adds one arm to assembly_case_pattern_records, which 1778 rewrites.
- In flight: The five graders each add a row to crates/oracle-harness/src/hostile/boundaries.tsv. Merges between them are one-line conflicts in a sorted file.
- In flight: Pull requests 461 and 462 (folds, stopped in review) touch the fold in the same files. Nothing here needs them.
- Risk: The FCS answers in the change stages are read from the compiler's source, not run. Every grader runs FCS first. If a grid disagrees, narrow the claim to the rows that agree rather than adding exceptions.
- Risk: The record counts come from matching the manifest against the corpus with text patterns. The split between stages could be off by some tens, more for labels. I did not split the 490 between Q5 and Q6, or the 100 between F2 and F2b.
- Risk: The graders need .NET and FCS, and so does regenerating project_corpus.txt and resolve_corpus_diff.txt. On a machine without .NET, regenerate once per row somewhere that has it. In the resolution lines of the corpus manifest, a record may only go from a deferral to a match. Handler and hover-type lines may appear or go only for those same records, or, after S3, for a name in a .fsi that the single-file analysis used to answer.
- Risk: 1778's 22 pinned wrong answers commit whole paths, and a qualifier beside one would be wrong too. tier_order_diff cannot catch that: it resolves one file against referenced assemblies and probes only type positions. The checks are Q0's contended rows and `project-corpus-gate.sh resolution`, in every E and Q stage.
- Risk: case_head_grid already has a site at each segment of a qualified path, some under attributed modules. Its manifest will move in the Q stages. Read those lines rather than regenerating blind: a module with an error-level attribute must still give no answer.
- Risk: T2 and S4 depend on the order in which FCS checks annotations. A type name FCS cannot resolve makes it drop the whole annotation and declare the variable at a later one. The rule that every name in the annotation must have committed keeps this sound, so don't relax it to gain records.
- Risk: Review point narrowed (Q3 and inference): `Inner.v` would not have been typed as string. receiver_var taints a receiver that is not a parameter, and `decide` declines a tainted one. The fix in FileFacts::def_at is still taken, because a module is not a receiver and the recorded reasons would move. custom_operations.rs needs no change: each reader there checks the definition's kind.
- Risk: Review point answered another way (Q4): readers that skip a new variant silently are a risk only if there is a new variant. Q4a renames the existing one, so every reader fails to compile until it is visited, and FileSurface gains no field. The cost is that index-based readers must filter by kind. The ones I found are earlier_types, unplaced_types and what inference publishes.
- Risk: Review point narrowed (E0 and S0): use_grade needs no extension. It already returns FCS's full record and our raw resolution, and case_head_grid already grades referenced answers from them.
- Risk: Review point narrowed (S3 and item ids): rather than making a signature's cases local definitions, the walk defines no cases or vals at all, since the claim covers only type names. The single-file fallback stays for those names, and goes only where the folds recorded a decline.
- Risk: Cutting the stage for labels with no written type leaves about 180 records declined. They are pinned in F0's grid.
- Risk: Find-references on a field will list its labels and declaration but not `r.F` accesses, which need the receiver's type. That fits the handler's contract, which lists only places where we serve that answer, but users may notice.
- Risk: 26 label records stay declined: `Case (field = p)` on a referenced union, all from Fantomas's syntax tree. They need a new kind of answer for a referenced union's field. Copy-and-update of a value whose type is only inferred, and labels in function arguments, need inference.

**Order.** The stages are in the order they must be done. You may not reach the end; every stage leaves its crates' tests passing, so stopping early is fine.

## 1. Grader: a closed table of type-parameter sites

Stage T0 of the plan for issue [1783](https://github.com/WoofWare/borzoi/issues/1783). Size M; tests only, pinning what we answer today.

**Claim.** Every binding form and use position of a type parameter in the table has FCS's declaration and ours pinned side by side. Explicit lists: on a type, a module let, a local let, a member, an abstract slot, and an intrinsic augmentation with the same and with a renamed parameter, each with every constraint form. Implicit parameters in a let head: curried, tupled and typed arguments; a tuple inside a tuple; a typed tuple; a doubly parenthesised tuple; a typed pattern inside a typed pattern; a return type; a complex pattern before a simple one; an attribute argument spelling the variable; an unresolved or wrong-arity type name before, around and after it; a trailing `when`; `let rec` and `and` groups; `module rec` and `namespace rec`; a class let; a member; a local let that reuses a name.

**First test.** New group typar_site_grid, built on common/use_grade.rs. Smallest row: `let f (x: 'a) (y: 'a) = x`. Today we record nothing at either `'a` and mark both as opaque binders. FCS declares both at the first `'a`, range including the apostrophe (TcTypeOrMeasureParameter in CheckExpressions.fs).

**Done when.** Every row has both columns in the manifest and the FCS test is green. A second, pure Rust test reads the FCS column back and fails if we commit anything else. The table has a `not-applicable` row in boundaries.tsv, in sorted position, and `cargo test -p borzoi-oracle-harness --lib hostile::` passes. No product file changed.

**Files.** `crates/sema/tests/all/typar_site_grid.rs`, `crates/sema/tests/all/main.rs`, `crates/sema/tests/manifests/typar_site_grid.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Suites.** borzoi-sema, borzoi-oracle-harness

## 2. Constraint clauses on explicit type-parameter lists resolve

Stage T1 of the plan for issue [1783](https://github.com/WoofWare/borzoi/issues/1783). Size S; changes behaviour.

**Claim.** In the `when` clause inside an explicit list on a type, an intrinsic augmentation, a module let, a local let or a member, each constraint's subject resolves to the parameter that same list declares, and each type the clause names resolves as an annotation does. Declines: the inside of an SRTP member signature, and a name declared twice in one list or in two open scopes. About 70 corpus records.

**First test.** resolve_type_parameters, pure Rust: `let f<'k when 'k : comparison> (x: 'k) = x`, second `'k`. Today nothing is recorded, because resolve_typar_constraints is called only from resolve_member_signature. FCS declares it at the first `'k`.

**Done when.** enter_typars, enter_type_typars, prepare_binding and prepare_local_bindings all resolve the clause with the list's own frame open. For an augmentation, enter_type_typars pushes the header's frame for the clause, pops it, then pushes the original type's frame for the body, since FCS checks the clause against the header's parameters. The constraint rows of typar_site_grid agree with FCS. infer_corpus_dump.txt is byte-identical. The `'c : equality` row in deferral_shape's ROWS is dropped or replaced by one that still defers.

**Files.** `crates/sema/src/resolve/types.rs`, `crates/sema/src/resolve/bindings.rs`, `crates/sema/tests/all/resolve_type_parameters.rs`, `crates/sema/tests/manifests/typar_site_grid.txt`, `crates/sema/tests/manifests/resolve_corpus_diff.txt`, `crates/corpus-diff/src/deferral_shape.rs`, `crates/corpus-diff/manifests/project_corpus.txt`, `docs/type-parameter-binding-plan.md`

**Suites.** borzoi-sema, borzoi, borzoi-corpus-diff

## 3. Implicit type parameters in the head of a module-level let resolve

Stage T2 of the plan for issue [1783](https://github.com/WoofWare/borzoi/issues/1783). Size M; changes behaviour.

**Claim.** Covers a module-level `let` that is not `rec`, has one binding, no explicit list, a plain name as its head (with or without arguments), and no enclosing `module rec` or `namespace rec`. An undeclared type variable is declared at its first occurrence, taking arguments left to right and then the return type, and every other occurrence in the head or body resolves there. This holds only when every occurrence in the head is in the return type or in a simple argument. An argument is simple if it is one simple pattern, or a tuple written directly as the argument (bare or in one pair of parentheses) whose elements are all simple. A simple pattern is a name or wildcard, perhaps in parentheses, with at most one type annotation. A name declines if it occurs anywhere else in the head, in an attribute, in a trailing `when`, or in an annotation where some type name did not commit. About 460 corpus records.

**First test.** resolve_type_parameters, pure Rust: `let id (x: 'a) : 'a = x`. Today both `'a` are unrecorded. FCS declares both at the first. Must decline: `let f ((x: 'a, y: int), z: 'a) = z`, where FCS declares `'a` at `z: 'a`, because SimplePatOfPat (SyntaxTreeOps.fs) turns a tuple inside a tuple into a later match.

**Done when.** The frame is computed after the head's types resolve, so an annotation counts only if all its names committed, and it is pushed again around the body. It declines whenever scope.recursive_module_active is set. The surface walk and the full walk still agree. binder_site_grid's type_parameter_implicit moves from Opaque to Interned. The LSP fixture `a union beside its module` counts the new local. infer_corpus_dump.txt is byte-identical, since inference reads variables by name.

**Files.** `crates/sema/src/resolve/bindings.rs`, `crates/sema/src/resolve/types.rs`, `crates/sema/tests/all/resolve_type_parameters.rs`, `crates/sema/tests/all/binder_site_grid.rs`, `crates/sema/tests/manifests/typar_site_grid.txt`, `crates/sema/tests/manifests/resolve_corpus_diff.txt`, `crates/lsp/tests/all/references_served_target_exhaustive.rs`, `crates/corpus-diff/src/deferral_shape.rs`, `crates/corpus-diff/manifests/project_corpus.txt`, `docs/type-parameter-binding-plan.md`

**Deletes.**

- resolve_type_parameters::implicitly_generalized_typar_is_unrecorded, replaced by must-commit and must-decline cases

**Suites.** borzoi-sema, borzoi, borzoi-corpus-diff

## 4. Grader: a closed table of names inside a signature file

Stage S0 of the plan for issue [1783](https://github.com/WoofWare/borzoi/issues/1783). Size M; tests only, pinning what we answer today.

**Claim.** Every construct a .fsi can hold, crossed with every place in it that names a type or a type parameter, has FCS's answer and ours pinned. Constructs: val, abstract slot, member, type header, record, union, enum, abbreviation, class with val fields, delegate, exception, inherit and interface, attribute, open, nested module, namespace and module headers. Names: a type of the same signature before and after the use, an earlier file's, a referenced one, explicit and implicit type parameters, a trailing `when`. Two rows hold a union and an enum in the .fsi and are followed by an .fs that exports items of its own.

**First test.** New group signature_use_grid, each row a .fsi with its .fs. Smallest: M.fsi `module M` / `val id<'a> : 'a -> 'a`. Today we record nothing in the file. FCS declares all three `'a` at the one in the list.

**Done when.** Both columns are pinned. A referenced target is graded from `record_use` and `resolution` with `unmodelled_contributor_grid::agrees`, as in E0. A pure Rust test holds us to the FCS column on the rows that name nothing referenced. The rows for implicit parameters in several abstract slots say whether FCS shares the parameter between slots. boundaries.tsv has its row and the `hostile::` test passes. No product change.

**Files.** `crates/sema/tests/all/signature_use_grid.rs`, `crates/sema/tests/all/main.rs`, `crates/sema/tests/manifests/signature_use_grid.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Suites.** borzoi-sema, borzoi-oracle-harness

## 5. Block entry and exit become functions of the header

Stage S1 of the plan for issue [1783](https://github.com/WoofWare/borzoi/issues/1783). Size M; no change in behaviour: manifests stay byte-identical.

**Claim.** What walk_file does to enter and leave a top-level block (open scope, container path, namespace depth, value frame, implicit opens, own-namespace open) is two functions that take the ModuleOrNamespace header, which implementation and signature files share.

**First test.** No input changes answer. resolve_nested_modules and reopened_namespace_grid cover blocks of one namespace and must give the same results before and after: a second `namespace N` block still sees the first one's cases and none of its opens, as FCS does.

**Done when.** All manifests are byte-identical, and the loop in walk_file is enter, walk declarations, leave.

**Files.** `crates/sema/src/resolve.rs`, `crates/sema/src/resolve/contributors.rs`

**Suites.** borzoi-sema

## 6. Hover asks the project's folds about a signature file first

Stage H1 of the plan for issue [1783](https://github.com/WoofWare/borzoi/issues/1783). Size S; no change in behaviour: manifests stay byte-identical.

**Claim.** For a signature file of a project, hover serves what the project's folds recorded at the cursor and falls back to the single-file analysis only when they recorded nothing, which is the order go-to-definition already uses. The folds record nothing in a .fsi today, so no answer changes.

**First test.** No input changes answer: handlers_hover and project_file_answers::a_projects_signature_item_is_answered_single_file pass unchanged. Without this stage, S2 would let go-to-definition find `'a` in a .fsi while hover there says there is no definition.

**Done when.** project_hover serves a resolver answer without needing an implementation tree or an inferred file. No manifest moves.

**Files.** `crates/lsp/src/handlers/hover.rs`

**Deletes.**

- FilePrefix::serves_implementation, once hover's dispatch no longer asks it

**Suites.** borzoi

## 7. Explicit type parameters in a signature file resolve

Stage S2 of the plan for issue [1783](https://github.com/WoofWare/borzoi/issues/1783). Size M; changes behaviour.

**Claim.** In a .fsi, a type parameter declared in the explicit list of a val, a type header, an abstract slot or a member resolves to itself there. So does every use of it in that declaration, constraint subjects included. A name two open scopes declare declines. Nothing else in the file is answered. About 820 corpus records.

**First test.** resolve_signatures, pure Rust: the pair M.fsi `module M` / `val id<'a> : 'a -> 'a` and M.fs. Assert the second and third `'a` resolve to the first. Today resolution_at gives nothing. FCS declares all three at the first.

**Done when.** The walk runs only when a full ResolvedFile is built, not in the surface fold. Its definitions go in the local arena, so FileSurface, the exports and every fold manifest are byte-identical; signature_slot's assertion that the arena is empty goes. OpaqueRegion::WholeFile stays, with its doc saying it covers binders only. Hover and go-to-definition give the same target at a use. Nested signature modules have a row in walk_stack_bound.

**Files.** `crates/sema/src/resolve/signature_walk.rs`, `crates/sema/src/resolve.rs`, `crates/sema/src/resolve/model.rs`, `crates/sema/src/resolve/prescan.rs`, `crates/sema/src/resolve/types.rs`, `crates/sema/tests/all/resolve_signatures.rs`, `crates/sema/tests/all/walk_stack_bound.rs`, `crates/sema/tests/manifests/walk_stack_bound.txt`, `crates/sema/tests/manifests/signature_use_grid.txt`, `crates/lsp/tests/all/handlers_hover.rs`, `crates/corpus-diff/manifests/project_corpus.txt`

**Suites.** borzoi-sema, borzoi, borzoi-corpus-diff
