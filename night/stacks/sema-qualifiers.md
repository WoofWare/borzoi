# Qualifiers get an answer

Stack `sema-qualifiers`. Branch: `claude/night/sema-qualifiers`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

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

- Another session is changing the order names are looked up in, in the same file, crates/sema/src/resolve/lookup.rs (`claude/night/sema-name-order`). Push Q1 as soon as it is done: it will land before that work.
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

## 1. Grader: every qualifier segment of an answered path

Stage Q0 of the plan for issue [1783](https://github.com/WoofWare/borzoi/issues/1783). Size M; tests only, pinning what we answer today.

**Claim.** For a closed table of dotted paths whose last segment we answer today, FCS's answer at every earlier segment is pinned beside ours. Shapes: Type.Case, Mod.value, Mod.Case, Mod.Type.Case, Ns.Mod.value, nested modules, a module abbreviation, a module lent by AutoOpen, a module beside a type of its name with both a case and a function reached. Placements: same file, earlier file, earlier signature and implementation pair, a file between the two, sibling namespace opened. Positions: expression and pattern. Contended heads: an open, an AutoOpen module and FSharp.Core each supplying the head's name. Each module header is a row too: top-level, dotted, nested, `rec`, AutoOpen, and in a signature.

**First test.** New group qualifier_segment_grid. A.fs: `namespace N` / `type Kind = Const | Var`. B.fs: `namespace N` / `module Use =` / `let x = Kind.Const`. Today `Kind.Const` commits and `Kind` is Deferred(QualifiedAccess). FCS names the type Kind in A.fs at `Kind`: SendEntityPathToSink reports the winning path's entities.

**Done when.** Both columns are pinned for every segment, namespaces included. The manifest says for each signature row whether FCS's declaration is in the .fsi or the .fs, because Q5 and Q6 depend on it. A pure Rust test holds us to the FCS column, except on the FSharp.Core rows, which read a real DLL. boundaries.tsv has its row and the `hostile::` test passes. No product change.

**Files.** `crates/sema/tests/all/qualifier_segment_grid.rs`, `crates/sema/tests/all/main.rs`, `crates/sema/tests/manifests/qualifier_segment_grid.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Suites.** borzoi-sema, borzoi-oracle-harness

## 2. One function records an answered dotted path

Stage Q1 of the plan for issue [1783](https://github.com/WoofWare/borzoi/issues/1783). Size S; no change in behaviour: manifests stay byte-identical.

**Claim.** Every place that commits a dotted path to a project item records it through one function, which defers each qualifier exactly as today.

**First test.** No input changes answer. Run qualifier_segment_grid's pure Rust test before and after: `Shared.foo` keeps Item over the path and Deferred at `Shared`. FCS names the module there, which Q3 and Q4b answer.

**Done when.** All manifests are byte-identical and lookup.rs has one loop over qualifier segments. If 1778 is implemented tonight too, this stage goes in before its stages, so that they record through it.

**Files.** `crates/sema/src/resolve/lookup.rs`

**Deletes.**

- The three copies in resolve_long_ident of the loop that records qualifiers as Deferred(QualifiedAccess)
- The copy in record_qualified_case_pattern
- The copy in record_same_file_module_qualified_case
- record_qualified_item, renamed and generalised into the one function

**Suites.** borzoi-sema

## 3. The type in an earlier file's Type.Case resolves

Stage Q2 of the plan for issue [1783](https://github.com/WoofWare/borzoi/issues/1783). Size S; changes behaviour.

**Claim.** Where a path commits to a union or enum case an earlier unsigned file declares, read through its type, the type segment resolves to the type that declares the case (the existing Resolution::EarlierFileType). It declines when the case comes from a signature or that file places two types at the path. Expression and pattern positions. At least 820 corpus records, and more where a module shares the type's name.

**First test.** resolve_type_qualified_cases, pure Rust, with the two files of Q0's first row: assert that `Kind` resolves to the type in A.fs. Today it is Deferred(QualifiedAccess). FCS names that type.

**Done when.** The type is found from the case's own declaring file and full path, never by a second lookup of the head. The type rows of the grid, contended heads included, agree with FCS. infer_corpus_dump.txt is byte-identical. `project-corpus-gate.sh resolution` reports no divergence. Two comments that stop being true are rewritten: deferral_shape's 'never a receiver', and the one on behind_attributed_entity in resolve.rs. If a project in resolve_project_diff changes its expected_cross_file, the new count is explained.

**Files.** `crates/sema/src/resolve/lookup.rs`, `crates/sema/src/resolve/model.rs`, `crates/sema/src/resolve/state.rs`, `crates/sema/tests/all/resolve_type_qualified_cases.rs`, `crates/sema/tests/all/resolve_project_diff.rs`, `crates/sema/tests/manifests/qualifier_segment_grid.txt`, `crates/sema/tests/manifests/case_head_grid.txt`, `crates/corpus-diff/src/deferral_shape.rs`, `crates/corpus-diff/manifests/project_corpus.txt`

**Suites.** borzoi-sema, borzoi, borzoi-corpus-diff

## 4. One answer names any declaration an earlier file places

Stage Q4a of the plan for issue [1783](https://github.com/WoofWare/borzoi/issues/1783). Size M; no change in behaviour: manifests stay byte-identical.

**Claim.** `Resolution::EarlierFileType { file, index }` becomes `Resolution::EarlierFileDecl { file, index }`, and the list it indexes becomes the file's placed declarations, each with a kind. Type is the only kind so far, so nothing is answered differently.

**First test.** No input changes answer. In sema's resolve_incremental_diff group, an annotation naming an earlier file's type keeps its file and index. FCS takes no part.

**Done when.** The old name is gone, so the compiler has visited every reader, including the `matches!` ones in corpus-diff that a new variant would have slipped past. ProjectItems::earlier_types, unplaced_types and inference read the entries of kind type. FileSurface has no new field, so the fold census keeps its rows and its directed script, with one row renamed. Every other manifest is byte-identical.

**Files.** `crates/sema/src/resolve/model.rs`, `crates/sema/src/resolve/output.rs`, `crates/sema/src/resolve/decls.rs`, `crates/sema/src/resolve/lookup.rs`, `crates/sema/src/resolve/types.rs`, `crates/sema/src/resolve/surface_reference.rs`, `crates/sema/src/resolve.rs`, `crates/sema/src/infer/annotations.rs`, `crates/sema/src/infer/mod.rs`, `crates/sema/src/infer_project.rs`, `crates/sema/src/test_support.rs`, `crates/lsp/src/handlers/definition.rs`, `crates/lsp/src/handlers/hover.rs`, `crates/lsp/src/handlers/references.rs`, `crates/lsp/src/handlers/mod.rs`, `crates/lsp/src/handlers/definition_availability.rs`, `crates/lsp/src/xml_doc/source.rs`, `crates/corpus-diff/src/lib.rs`, `crates/corpus-diff/src/deferral_shape.rs`, `crates/sema/tests/all/common/use_grade.rs`, `crates/sema/tests/all/common/directed_script.rs`, `crates/sema/tests/manifests/fold_field_census.txt`, `Every other test under crates/ that names EarlierFileType`

**Deletes.**

- The names EarlierFileType, placed_types, placed_type_index and FoldField::PlacedTypes

**Suites.** borzoi-sema, borzoi, borzoi-corpus-diff

## 5. A module is a definition in its own file

Stage Q3 of the plan for issue [1783](https://github.com/WoofWare/borzoi/issues/1783). Size M; changes behaviour.

**Claim.** A named module, top-level or nested, is a definition ranged over the last identifier of its header. That name resolves to itself, and so does each segment naming the module in a path of the same file that already commits. A segment naming a namespace, or a headerless file's implicit module, declines.

**First test.** resolve_nested_modules, pure Rust: `module Top` / `module Inner =` / `let v = 1` / `let q = Inner.v`. Today `Inner` in the last line is Deferred. FCS names the module declared on line 2.

**Done when.** DefKind::Module exists and every match on DefKind handles it; its doc comment is declined, not reported as absent. FileFacts::def_at returns None for a module, so inference never takes one for a receiver. A pure Rust test holds that with `type R = { v : string }` above `let q = Inner.v`, and infer_corpus_dump.txt is byte-identical. handler_diff's project_label_kinds reads the hover word for a module. The pinned tests move only as expected: each `module M` fixture in references_served_target_exhaustive gains a target, handlers_references_diff loses its two header lines, and classify_diff accepts a module where FCS's entity is one. In deferral_shape the `module Fixture` row goes, and the Qualifier row becomes the namespace head of `Demo.Widget.Missing`. The same-file module rows of the grid agree with FCS.

**Files.** `crates/sema/src/def.rs`, `crates/sema/src/resolve.rs`, `crates/sema/src/resolve/decls.rs`, `crates/sema/src/resolve/indexes.rs`, `crates/sema/src/resolve/lookup.rs`, `crates/sema/src/infer/facts.rs`, `crates/lsp/src/handlers/hover.rs`, `crates/lsp/src/handlers/mod.rs`, `crates/lsp/src/xml_doc/pairing.rs`, `crates/lsp/src/xml_doc/source.rs`, `crates/lsp/tests/all/hover_served_exhaustive.rs`, `crates/lsp/tests/all/references_served_target_exhaustive.rs`, `crates/lsp/tests/all/handlers_references_diff.rs`, `crates/lsp/tests/all/handlers_qualifier_cursors.rs`, `crates/sema/tests/all/classify_diff.rs`, `crates/sema/tests/all/resolve_diff.rs`, `crates/sema/tests/all/resolve_nested_modules.rs`, `crates/sema/tests/manifests/qualifier_segment_grid.txt`, `crates/sema/tests/manifests/case_head_grid.txt`, `crates/sema/tests/manifests/resolve_corpus_diff.txt`, `crates/corpus-diff/src/deferral_shape.rs`, `crates/corpus-diff/src/handler_diff.rs`, `crates/corpus-diff/manifests/project_corpus.txt`

**Deletes.**

- The same-file halves of the comments that say there is no module-as-definition model

**Suites.** borzoi-sema, borzoi, borzoi-corpus-diff

## 6. An earlier file's module resolves as a qualifier

Stage Q4b of the plan for issue [1783](https://github.com/WoofWare/borzoi/issues/1783). Size M; changes behaviour.

**Claim.** In a path that already commits, each segment naming a module of an earlier unsigned file resolves to that module's declaration, through a module abbreviation too. It declines where two files declare the module's path, or where the written segments don't line up with the path of the item that committed.

**First test.** resolve_qualified_values, pure Rust. A.fs: `module Shared` / `let foo = 1`. B.fs: `module Use` / `let x = Shared.foo`. Today `Shared` is Deferred(QualifiedAccess). FCS names the module in A.fs.

**Done when.** Modules are entries of the placed list, and an edit script in resolve_incremental_diff moves one and refolds later files. unplaced_types still counts types alone. references.rs keys a module's own-file and later-file occurrences to one identity through the existing occurrence_key. Four pinned tests change to the new answer: expected_cross_file in resolve_project_diff, a_cursor_on_a_qualifier_is_not_sent_to_the_leaf, a_qualifier_is_graded_at_the_answer_served_there, and EXPECTED_DECLINED in handlers_references_diff. The earlier-file module rows agree with FCS, and infer_corpus_dump.txt is byte-identical.

**Files.** `crates/sema/src/resolve/model.rs`, `crates/sema/src/resolve/output.rs`, `crates/sema/src/resolve/decls.rs`, `crates/sema/src/resolve/lookup.rs`, `crates/sema/src/resolve.rs`, `crates/sema/tests/all/resolve_qualified_values.rs`, `crates/sema/tests/all/resolve_project_diff.rs`, `crates/sema/tests/all/resolve_incremental_diff.rs`, `crates/sema/tests/manifests/qualifier_segment_grid.txt`, `crates/sema/tests/manifests/case_head_grid.txt`, `crates/lsp/tests/all/handlers_definition.rs`, `crates/lsp/tests/all/handlers_references_diff.rs`, `crates/lsp/tests/all/handlers_qualifier_cursors.rs`, `crates/lsp/tests/all/hover_served_exhaustive.rs`, `crates/lsp/tests/all/references_served_target_exhaustive.rs`, `crates/corpus-diff/tests/project_resolution.rs`, `crates/corpus-diff/manifests/project_corpus.txt`

**Deletes.**

- The remaining comments that say there is no module-as-definition model

**Suites.** borzoi-sema, borzoi, borzoi-corpus-diff

## 7. A signature's types are placed for later files

Stage Q5 of the plan for issue [1783](https://github.com/WoofWare/borzoi/issues/1783). Size M; changes behaviour.

**Claim.** The types a paired .fsi declares, with no access modifier, are placed for files after the implementation. A later type name, or the type in a later Type.Case, that reaches one resolves to its declaration in the .fsi. Files between the .fsi and the .fs still see nothing. With Q6, about 490 qualifiers, plus type names that now decline because a signature's types are unplaced.

**First test.** resolve_signature_exports, pure Rust. K.fsi and K.fs both `namespace N` / `type Kind = Const | Var`; U.fs: `namespace N` / `module U =` / `let x = Kind.Const`. Today the whole path commits to the .fsi's case and `Kind` is Deferred. FCS should name `Kind` in K.fsi: the plan document's probes have the signature as the declaration for values and cases, and Q0 pins it for types.

**Done when.** The signature's types are interned once, as declaration-space definitions in the arena its exported names already use, and listed as its placed declarations under the signature's file index. S3 and F2b use those same definitions. At the signature's own slot ProjectItems::earlier_types still gets a None for each. FoldState::advance, at the implementation's slot, replaces that None and the screened implementation's None with the one placement. A type only the implementation declares keeps its None. The signature type rows of Q0's grid agree with FCS, including the file in between. signature_matrix_agrees_with_fcs_per_reference stays green.

**Files.** `crates/sema/src/resolve.rs`, `crates/sema/src/resolve/model.rs`, `crates/sema/src/resolve/lookup.rs`, `crates/sema/tests/all/resolve_signature_exports.rs`, `crates/sema/tests/all/resolve_signatures.rs`, `crates/sema/tests/all/resolve_incremental_diff.rs`, `crates/sema/tests/manifests/fold_field_census.txt`, `crates/sema/tests/manifests/qualifier_segment_grid.txt`, `crates/sema/tests/manifests/case_head_grid.txt`, `crates/corpus-diff/manifests/project_corpus.txt`, `docs/fsi-signature-restriction-plan.md`

**Suites.** borzoi-sema, borzoi, borzoi-corpus-diff

## 8. A signature's modules are placed for later files

Stage Q6 of the plan for issue [1783](https://github.com/WoofWare/borzoi/issues/1783). Size S; changes behaviour.

**Claim.** The modules a paired .fsi declares, with no access modifier, are placed at the implementation's slot as Q5 places its types. A qualifier in a later file's committed path that names one resolves to its header in the .fsi.

**First test.** resolve_signature_exports, pure Rust. K.fsi: `module K` / `val v : int`; K.fs: `module K` / `let v = 1`; U.fs: `module U` / `let x = K.v`. Today `K.v` commits to the val in K.fsi and `K` is Deferred. FCS should name `K` in K.fsi, which Q0 pins.

**Done when.** The signature module rows of Q0's grid agree with FCS, including the file in between. An edit script renames a signature's nested module and refolds later files.

**Files.** `crates/sema/src/resolve.rs`, `crates/sema/src/resolve/model.rs`, `crates/sema/src/resolve/lookup.rs`, `crates/sema/tests/all/resolve_signature_exports.rs`, `crates/sema/tests/all/resolve_incremental_diff.rs`, `crates/sema/tests/manifests/qualifier_segment_grid.txt`, `crates/sema/tests/manifests/case_head_grid.txt`, `crates/corpus-diff/manifests/project_corpus.txt`, `docs/fsi-signature-restriction-plan.md`

**Suites.** borzoi-sema, borzoi, borzoi-corpus-diff
