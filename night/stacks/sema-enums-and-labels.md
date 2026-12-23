# Referenced enums as pattern heads, and record field labels

Stack `sema-enums-and-labels`. Branch: `claude/night/sema-enums-and-labels`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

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

- Stop after F1. The next stage needs Q4a, from `claude/night/sema-qualifiers`.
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

## 1. Grader: a referenced enum as a pattern head

Stage E0 of the plan for issue [1783](https://github.com/WoofWare/borzoi/issues/1783). Size S; tests only, pinning what we answer today.

**Claim.** A closed table of `Type.Name` patterns over referenced types has FCS's answer and ours pinned: enum, class with a literal field, F# union; nullary and applied; reached by an explicit open, the enclosing namespace, an implicit open and the root; with a module, a project type or a second open supplying the same head; with an obsolete-as-error enum and field.

**First test.** New group enum_pattern_head_grid. Row: `open System` then `let f d = match d with DayOfWeek.Monday -> 1 | _ -> 0`. Today both segments decline with case_pattern_head_occupied at the explicit-open tier. FCS names System.DayOfWeek at the head and the field System.DayOfWeek.Monday over the whole path (ResolvePatternLongIdentPrim, tyconSearch).

**Done when.** Both columns are pinned. An assembly answer is graded from `Graded::record_use` and `Graded::resolution` with `unmodelled_contributor_grid::agrees`, as case_head_grid does: use_grade's own verdict reads every referenced target as a decline. The rows read real DLLs, so this grid has no pure Rust test, and E1's hand-built environment is the check on a machine without .NET. boundaries.tsv has its row and the `hostile::` test passes. No product change.

**Files.** `crates/sema/tests/all/enum_pattern_head_grid.rs`, `crates/sema/tests/all/main.rs`, `crates/sema/tests/manifests/enum_pattern_head_grid.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Suites.** borzoi-sema, borzoi-oracle-harness

## 2. A pattern headed by a referenced enum resolves

Stage E1 of the plan for issue [1783](https://github.com/WoofWare/borzoi/issues/1783). Size S; changes behaviour.

**Claim.** A two-segment pattern `E.Name` with no arguments resolves its head to the enum and the whole path to the field. This holds when an explicit `open` supplies E, E is the only non-module entity of that name there, it is a non-generic enum with a public literal field Name, and neither carries an attribute that may be an error. At any other tier it declines, so none of 1778's three wrong orderings can decide it. About 700 corpus records: 348 qualifiers and their 348 last segments.

**First test.** resolve_assembly, pure Rust over a hand-built environment holding one enum: `open Demo` then `match x with Color.Red -> 1 | _ -> 0`. Today both ranges are declined by assembly_case_pattern_records. FCS answers the enum and its field.

**Done when.** The explicit-open rows of the grid agree with FCS and every other row is unchanged. An applied enum head still binds nothing certain. resolve_case_pattern_gen_diff stays green, and `project-corpus-gate.sh resolution` reports no divergence.

**Files.** `crates/sema/src/resolve/assembly.rs`, `crates/sema/src/resolve/lookup.rs`, `crates/sema/src/resolve/types.rs`, `crates/sema/tests/all/resolve_assembly.rs`, `crates/sema/tests/manifests/enum_pattern_head_grid.txt`, `crates/sema/tests/manifests/resolve_corpus_diff.txt`, `crates/corpus-diff/manifests/project_corpus.txt`

**Suites.** borzoi-sema, borzoi, borzoi-corpus-diff

## 3. Grader: field labels in record expressions and patterns

Stage F0 of the plan for issue [1783](https://github.com/WoofWare/borzoi/issues/1783). Size M; tests only, pinning what we answer today.

**Claim.** A closed table of label uses has FCS's answer and ours pinned. Forms: construction, copy-and-update, record pattern, `R.F =`, `M.F =`, a nested path, and `Case (field = p)`. Position: under a return annotation, under `(e : R)`, in an explicit constructor, in an unannotated let, as an argument, in each branch of if and match. Records that share none, some or all labels; same file, earlier file in the same namespace, opened, not opened, signatured; RequireQualifiedAccess; private; a spread. Ill-typed rows where the annotated type lacks a label.

**First test.** New group record_label_use_grid. Row: `type R = { F : int }` / `let r : R = { F = 1 }`. Today `F` in the last line is unrecorded. FCS names the field F declared in R (ResolveFieldPrim takes the expected type's field first).

**Done when.** Both columns are pinned, and the ill-typed rows show FCS silent where the known type lacks the label. A pure Rust test holds us to the FCS column. boundaries.tsv has its row and the `hostile::` test passes. It is separate from record_label_gen_diff, which grades `p.F` on an unknown receiver.

**Files.** `crates/sema/tests/all/record_label_use_grid.rs`, `crates/sema/tests/all/main.rs`, `crates/sema/tests/manifests/record_label_use_grid.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Suites.** borzoi-sema, borzoi-oracle-harness

## 4. Labels resolve where the record type is written, same file

Stage F1 of the plan for issue [1783](https://github.com/WoofWare/borzoi/issues/1783). Size M; changes behaviour.

**Claim.** A single-segment label in a record expression resolves to the field when the expected type is written and is a record or class of the same file that declares the label. The type is written by the return annotation of a let or member, by `(e : R)`, or by being inside R's own `new (...) = { ... }`. The expression must be the result of that binding, through parentheses, let bodies, sequences and the branches of if and match. It declines for an abbreviation, a record declared with a spread, an inaccessible representation, `inherit` in the braces, a computation expression, or a dotted label. About 300 corpus records.

**First test.** resolve_types, pure Rust: `type R = { F : int }` / `type S = { F : int }` / `let r : R = { F = 1 }`. Today `F` in the last line is unrecorded. FCS names R's F, though S's is the later declaration.

**Done when.** DefKind::Field exists, every match on DefKind handles it, and a field's own name resolves to itself. grab_rule in xml_doc/source.rs declines a field's doc comment. FileFacts::def_at returns None for a field. classify_diff has a row for the new class, and handler_diff's project_label_kinds reads the hover word. The expected type is read from the resolution already recorded at the annotation, in one function that lists the result positions. The same-file annotated rows agree with FCS, and the ill-typed rows stay declined. infer_corpus_dump.txt is byte-identical.

**Files.** `crates/sema/src/def.rs`, `crates/sema/src/resolve/labels.rs`, `crates/sema/src/resolve/exprs.rs`, `crates/sema/src/resolve/bindings.rs`, `crates/sema/src/resolve/types.rs`, `crates/sema/src/resolve/indexes.rs`, `crates/sema/src/infer/facts.rs`, `crates/lsp/src/handlers/hover.rs`, `crates/lsp/src/handlers/mod.rs`, `crates/lsp/src/handlers/semantic_tokens.rs`, `crates/lsp/src/xml_doc/pairing.rs`, `crates/lsp/src/xml_doc/source.rs`, `crates/lsp/tests/all/hover_served_exhaustive.rs`, `crates/sema/tests/all/classify_diff.rs`, `crates/sema/tests/all/resolve_types.rs`, `crates/sema/tests/manifests/record_label_use_grid.txt`, `crates/sema/tests/manifests/resolve_corpus_diff.txt`, `crates/corpus-diff/src/handler_diff.rs`, `crates/corpus-diff/manifests/project_corpus.txt`

**Suites.** borzoi-sema, borzoi, borzoi-corpus-diff
