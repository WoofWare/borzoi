# The shared assembly comparator stops accepting the wrong sort of declaration

Stack `sema-comparator`. Branch: `claude/night/sema-comparator`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** All of these edit the same few functions in crates/sema/src/test_support.rs (`kind_admits`, `assembly_full_name_agrees`, `assembly_full_name_agrees_for`, `AssemblyDecl`) and the two LSP tests that compare by hand. Read together they also settle most of 1422 without the unmerged work for 1002.

**Watch out for:**

- Issue 1002 rewrites `assembly_resolution_decl`, `certified_expected` and `assembly_full_name_agrees_for`, as this stack does. Tooling's draft gives it a stack of its own, tooling-comparator-modules. Don't launch that one tonight: 1002 should start from this stack once it lands. The code it would lift, commit 320c81778, is only on the maintainer's machine, so a cloud session can't fetch it anyway. This stack is written to stand without it.
- sema-qualifiers (issue 1783, running tonight): its stage Q4a renames `Resolution::EarlierFileType` to `EarlierFileDecl` in test_support.rs and corpus-diff's lib.rs. Every match in this stack that names the old variant, new ones included, fails to compile after the merge until it is renamed. No new arm is needed.
- sema-companion-rows (issue 1778, running tonight) gives companion_head_diff a comparison that carries the symbol's kind. If this stack lands first, it should use `kind_admits` as changed here.
- Tooling's draft stack tooling-corpusdiff-grading (33 and 1523) edits other functions of crates/corpus-diff/src/lib.rs. 1523 adds a field to `ProjectUse`, which is built literally in many tests: a textual merge.
- sema-unread-references (issue 1782, running tonight) adds a submodule to test_support.rs and edits other parts of assembly_union_case_table.rs and unmodelled_contributor_grid.rs.
- Stack assembly-projection-and-readers (1406, 52) turns some `Augmentation::No` into `Possible`, which 1367 refuses. Name resolution declines those members, so no committed answer should be affected.
- The constructor stages of 1782 are left for a later session. They rename `AssemblyEnv::default()` and `AssemblyEnv::from_entities`. If a test here calls either, land those stages after this stack. In the other order git reports no conflict and the test doesn't compile.

## 1. An answer agrees only with a record of its own sort

Issue: [1337](https://github.com/WoofWare/borzoi/issues/1337). Size M. Value: test gap.

**Claim.** An assembly answer agrees with an oracle record only if their sorts match, on both the rendered and structural routes. A module entity needs kind `module`. A non-module entity needs kind `type`, or a constructor's record. A member needs kind `member` or `field`, and the record must not be a constructor's. A union case needs `unioncase`. Any other kind, or none, is refused.

**First test.** Pure Rust, in the `tests` module of crates/corpus-diff/src/lib.rs, beside the existing union-case kind test. Use `marker_fixture_env()`, which holds a module `Demo.Holder` and a non-generic class `Demo.Holder`. Take `Resolution::Entity(module Holder)` against AssemblyDecl { full_name: "Demo.Holder", kind: Some("type"), structural: None }. `assembly_answer_agrees` returns true today and must return false; the class against kind `module` is the mirror case. Add a module value `Twin` beside a nested module `Twin`, in both directions. Best written as a table over every (our sort, kind) pair. The reference side is read from fcs-dump source: `if e.IsFSharpModule then "module" else "type"`.

**Files.** `crates/sema/src/test_support.rs`, `crates/corpus-diff/src/lib.rs`, `crates/sema/tests/all/common/mod.rs`, `crates/lsp/tests/all/common/mod.rs`, `crates/lsp/tests/all/resolve_real_project_diff.rs`, `crates/lsp/tests/all/alias_resolve_through_diff.rs`, `crates/sema/tests/manifests/resolve_corpus_diff.txt`

**Suites.** borzoi-sema, borzoi-corpus-diff, borzoi

**Note.** Traps. (1) corpus-diff's `assembly_resolution_confirms_decl` deliberately lets an Entity answer confirm a member record below it by prefix, and it calls `kind_admits` first: apply the sort check to the exact-name match and not to the prefix match. (2) A constructor record has kind `member` but names its type. `is_constructor` is only inside `StructuralName`, which can be absent, so AssemblyDecl probably needs its own flag. (3) The unit-test helper `oracle_decl` and several tests use `kind: None`, so they need real kinds. (4) The two LSP tests compare by hand and never call `kind_admits`.

The comparator also grades the ignored corpus sweep, which the suites don't run: `bash tools/ci/corpus-sweeps.sh resolve-corpus`, outside `nix develop`. The whole-project gate uses it too and isn't run tonight, so say so in the commit. A corpus line that turns red may be issue 1336's wrong answer (the companion type recorded where FCS binds the module), which the comparator hid: check each new line against it before touching a manifest. `module_suffix_name_grid`, named in the issue, is not on main.

**What the first reader found on 1337.** `kind_admits` checks the oracle's SymbolKind only for a UnionCase answer. Every Entity and Member answer is admitted whatever the kind, and the rendered names of a type and its companion module are equal. So all the assembly differentials can pass on the wrong sort of declaration. Root cause: crates/sema/src/test_support.rs::kind_admits returns true for Entity and Member without reading `expected.kind`. crates/lsp/tests/all/resolve_real_project_diff.rs hand-rolls the comparison and skips the kind altogether. Traps:
(1) corpus-diff's reverse check `assembly_resolution_confirms_decl` deliberately lets an Entity answer confirm a member record *below* it by prefix (lib.rs:4833-4839). A blanket refusal in `kind_admits` would break that, so apply the sort check to the exact-name match and not to the prefix match.
(2) A constructor record has kind `member` but names its type. `is_constructor` is only inside `StructuralName`, which can be absent, so AssemblyDecl probably needs its own flag.
(3) The unit-test helper `oracle_decl` and several tests use `kind: None`, so they need real kinds.
(4) `module_suffix_name_grid`, named in the issue, is not on main. It exists only on the two #1002 branches, so its done-when lines don't apply until #1002 lands.
The issue advises landing #1336 first, because its wrong answers then show up as divergences. That is a landing order, not a coding dependency: if a corpus gate goes red, check each new line against #1336 before touching a manifest.
#1337, #1344, #1367 and #1002 all edit the same functions, so use one branch, in the order #1002, #1337, #1344, #1367. PR 1421 went nine review rounds on certifying module members structurally; don't add that here.
- crates/sema/src/test_support.rs:396-407 `Resolution::Entity(_) | Resolution::Member { .. } | ... => true`
- crates/sema/src/test_support.rs:521 `assembly_full_name_agrees(actual, &expected.full_name)`: accepted on the string alone
- tools/fcs-dump/Program.fs:5745-5757 emits SymbolKind namespace/module/type/member/unioncase/field, commented as "the only fields that witness that choice"
- crates/lsp/tests/all/resolve_real_project_diff.rs:555-563 compares assembly and name only, and never calls kind_admits

## 2. Names are compared identifier by identifier, and a quoted field of a generic record still agrees

Issues: [1344](https://github.com/WoofWare/borzoi/issues/1344), [1407](https://github.com/WoofWare/borzoi/issues/1407). Size M. Value: test gap.

**Claim.** The rendered route accepts an assembly answer only if it and the record have the same leaf as one identifier (outer quotes removed) and, where the record has a declaring path, the same number of enclosing identifiers. Outside that, only the structural route can accept. A quoted field of a generic record, which only the structural route accepts today, still agrees with its own record.

**First test.** Pure Rust, in the `tests` module of crates/corpus-diff/src/lib.rs. Build an env from `fixture_entity("M", Module, 0, &["Nested.f"])` with a nested module `Nested` holding `f`. Take the answer Member { M, "Nested.f" } against the record full_name "Demo.M.Nested.f", kind `member`, declaring path [M, Nested], leaf "f". `assembly_answer_agrees` returns true today and must return false. Mirror it: the answer Nested.f against the record "Demo.M.``Nested.f``" with path [M] and leaf "``Nested.f``". Each answer must still agree with its own record. For 1407, beside `the_rendering_is_ignored_and_the_structural_name_compared`: the field `field name` on a type `R` with one type parameter, against a record of kind `field`, full_name "Lib.R<_>.field name", declaring path [(R, 1)], leaf "``field name``" and no logical name. That agrees today, is pinned by nothing, and must stay true.

**Files.** `crates/sema/src/test_support.rs`, `crates/corpus-diff/src/lib.rs`, `crates/sema/tests/all/assembly_union_case_table.rs`, `crates/sema/tests/all/unmodelled_contributor_grid.rs`, `crates/lsp/tests/all/resolve_real_project_diff.rs`, `crates/lsp/tests/all/alias_resolve_through_diff.rs`, `crates/sema/tests/manifests/resolve_corpus_diff.txt`

**Suites.** borzoi-sema, borzoi-corpus-diff, borzoi

**Note.** 1407 is in this commit because the quote-dropping that 1344 removes is the only thing that makes its case agree today. The issue suggests splitting FCS's full name on its quotes. That doesn't work everywhere: FCS quotes a value's leaf but prints enclosing modules and record fields raw. Take the leaf from the record's display name (`StructuralName.leaf`) and the enclosing count from the declaring path. Must stay accepted: `Operators.``not```, an operator through `logical_full_name`, and a constructor record, whose full name is its type's. `certified_expected` has four callers outside corpus-diff that compare its result themselves: the two LSP tests, and assembly_union_case_table.rs and unmodelled_contributor_grid.rs in sema's tests. The last two change only if its result does. Run `bash tools/ci/corpus-sweeps.sh resolve-corpus`, outside `nix develop`: the suites don't.

**What the first reader found on 1344.** `assembly_full_name_agrees` still deletes every double-backtick pair and compares dotted strings, and our side joins unquoted segments. A module value ``Nested.f`` and the value `f` of nested module `Nested` therefore render alike and agree. Root cause: crates/sema/src/test_support.rs::assembly_full_name_agrees compares flattened strings after dropping the quotes, so identifier boundaries are lost on both sides. `assembly_resolution_decl` has the segments and throws them away. The issue suggests splitting FCS's full name on its quotes. That doesn't work everywhere, because FCS quotes only some segments. By source (TypedTreeOps.FreeVars.fs:1473-1518), a value's leaf is its quoted DisplayName, but enclosing modules (DemangledModuleOrNamespaceName) and record fields (FieldName) are printed raw. Take the leaf from the record's display name (`StructuralName.leaf`) and the enclosing count from the declaring path instead of parsing the rendering.
Must stay accepted: `Operators.``not```; an operator through `logical_full_name`; a constructor record, whose full name is its type's; and a quoted field of a generic record (#1407), which main accepts today only because the quotes are dropped from the certified name, so pin that case here.
Same functions as #1337 and #1367: one branch, after #1337. The grid the issue refers to is not on main.
- crates/sema/src/test_support.rs:204-207 `let unquote = |s: &str| s.replace("``", ""); unquote(actual) == unquote(expected)`
- crates/sema/src/test_support.rs:436-441 our member name is `format!("{}.{}", entity_full_name, member_display_name)`, with no quotes
- crates/corpus-diff/src/lib.rs:4835 the reverse check uses the same string comparison

**What the first reader found on 1407.** The over-decline exists only in PR 1421, which is unmerged; the issue itself says the structural route accepted this case before that PR. The triaged code has no plain-identifier rule: it certifies the declaring type plus the display leaf, and the comparison drops the quotes, so ``field name`` on `R<'T>` agrees. By reading, not by running. No test on main pins this case, and the issue's done-when asks for one. #1344 changes exactly the quote-dropping that makes it work, so I put the pin in #1344's notes. It becomes live again if PR 1421 is resumed as it stands.
- crates/sema/src/test_support.rs:278-282 `format!("{named}.{}", structural.leaf)`, with no test on the leaf's spelling
- crates/sema/src/test_support.rs:205 `s.replace("``", "")`, so `Lib.R.``field name``` equals our `Lib.R.field name`
- crates/sema/src/test_support.rs:526 the certified name is compared through assembly_full_name_agrees
- the plain-identifier rule is commit 479dd656f, on branch claude/issue-1002-module-suffix-nested (PR 1421) only

## 3. A module's `let` and a same-named extension member no longer agree with each other's records

Issue: [1367](https://github.com/WoofWare/borzoi/issues/1367). Size M. Value: test gap.

**Claim.** A Member answer agrees with a value record only if they are the same kind of value. A member of a module that is `Augmentation::No`, or that isn't a method, needs FCS's value kind `module`. A module method with `Augmentation::Certain`, or any member of a type, needs value kind `member`. A record of SymbolKind `field` agrees only with a type's member, whether its value kind is `field` (the `uses` records corpus-diff reads) or absent (sema's census records). `Augmentation::Possible`, or a record of SymbolKind `member` with no value kind, is refused.

**First test.** Pure Rust, in the `tests` module of crates/corpus-diff/src/lib.rs. Build a module `Demo.M` with two methods displayed as `Foo`, one `Augmentation::No` and one `Augmentation::Certain { target_typars: Some(0) }`. Take the answer naming the extension against the record { full_name: "Demo.M.Foo", kind: "member", value kind: `module` }. `assembly_answer_agrees` returns true today (the value kind can't even be expressed) and must return false. The mirror pair must also fail, and each answer must agree with its own record. Add a type's field against its own `field` record in both forms, value kind `field` and value kind absent: both must agree.

**Files.** `crates/sema/src/test_support.rs`, `crates/corpus-diff/src/lib.rs`, `crates/sema/tests/all/common/mod.rs`, `crates/lsp/tests/all/common/mod.rs`, `crates/lsp/tests/all/resolve_real_project_diff.rs`, `crates/sema/tests/manifests/resolve_corpus_diff.txt`

**Suites.** borzoi-sema, borzoi-corpus-diff, borzoi

**Note.** Needs 1337. No fcs-dump change looks necessary: `uses` records carry the value kind (corpus-diff's OracleValue/ValueKind, which has a `Field`), and census records carry IsMember and IsModuleValueOrMember. Refusing a `field` record because it has a value kind would reject correct answers for referenced record fields, enum values and .NET constants. corpus-diff's `assembly_decl` drops the value kind, and the LSP test's own parser may not read it yet. This also separates a static member of a non-generic type from the same-named value of its companion module, which the proptest `certification_never_equates_distinct_declarations` records as indistinguishable: tighten that property's formula. Leave the structural route alone; PR 1421 tried to extend it and did not converge in nine rounds. Run `bash tools/ci/corpus-sweeps.sh resolve-corpus`, outside `nix develop`: the suites don't.

**What the first reader found on 1367.** A module function and a same-named extension member beside it share a full name and SymbolKind `member`, and the comparator reads nothing else, so either answer agrees with either record. FCS's value kind (`module` or `member`) already reaches corpus-diff and the census, but it is dropped when the AssemblyDecl is built. The structural half of the issue describes PR 1421: on main that route certifies no module member at all. Root cause: crates/sema/src/test_support.rs::AssemblyDecl has no field for FCS's value kind, so `kind_admits` cannot tell a module `let` from an extension member declared in the module. No fcs-dump change looks necessary: `uses` records carry `Value.Kind` (corpus-diff's OracleValue/ValueKind), and census records carry IsMember and IsModuleValueOrMember. The LSP test's own use parser may not read `Value` yet.
This also separates a static member of a non-generic type from the same-named value of its companion module, which corpus-diff's proptest `certification_never_equates_distinct_declarations` records as indistinguishable (lib.rs:6691-6694). Tighten that property's formula rather than working round it.
Leave the structural route alone; its half of the done-when belongs to PR 1421's design, which did not converge. #1406 is a separate projection gap: an extension wrongly marked `Augmentation::No` would still pass here.
- crates/sema/src/test_support.rs:349-361 AssemblyDecl has only assembly, full_name, kind and structural
- crates/corpus-diff/src/lib.rs:4572-4587 `assembly_decl` copies symbol_kind and ignores `use_.value`
- tools/fcs-dump/Program.fs:5908-5910 `if m.IsMember then box "member" elif m.IsModuleValueOrMember then box "module"`
- crates/assembly/src/model.rs:1332 `enum Augmentation { No, Certain, Possible }`, projected per member
- crates/sema/src/test_support.rs:340 `(!env.is_module(chain[position])).then_some(position)`: the structural route refuses a module declarer

## 4. A type under `DupModule` no longer agrees with an exception or field under a suffixed `Dup`

Issue: [1422](https://github.com/WoofWare/borzoi/issues/1422). Size S. Value: test gap.

**Claim.** The comparator never accepts, by rendered name, an answer that is a type or a type's member when an enclosing module's logical name is the compiled name of a differently named sibling module. The domain is a suffixed `Dup` beside a suffixed `DupModule`, at top level or nested. The three pairs the issue lists (a static member against a module value, a type against a module, a static member against a union case) are already refused by sort and value kind once 1337 and 1367 are in, and are pinned here. The guard is for the pairs of one sort that remain: a type against an exception, and a type's member against a record field.

**First test.** Pure Rust, in the `tests` module of crates/corpus-diff/src/lib.rs. An env with a module `Dup` (metadata name `DupModule`) holding an exception `E`, beside a module `DupModule` (metadata name `DupModuleModule`) holding a class `E`. Our answer is the class DupModule.E; the record is what FCS reports for the exception Dup.E: full_name "Demo.DupModule.E", kind `type`, declaring path [(DupModule, 0)], leaf `E`. By reading, `assembly_answer_agrees` returns true today and still does after 1337 and 1367; it must return false. Do the same for a static member `DupModule.R.F` against the record field Dup.R.F (kind `field`). Then pin the issue's three pairs as refused, and check that DupModule.R.F still agrees with its own record (path [(DupModuleModule, 0), (R, 0)]) through the structural route. FCS's renderings are inferred from SymbolHelpers.fs; confirm them with fcs-dump if .NET is there.

**Files.** `crates/sema/src/test_support.rs`, `crates/corpus-diff/src/lib.rs`

**Suites.** borzoi-sema, borzoi-corpus-diff

**Note.** The single reader stacked this on 1002's unpushed branch. Reading it beside 1337 and 1367 shows it can be done on main. The guard: some enclosing module's logical name equals a sibling module's `metadata_name` while that sibling's logical name differs; then the rendered route refuses. `assembly_resolution_confirms_decl` must ask it too. Cost: the type `DupModule.E` is then refused against its own record as well, because `chain_position` certifies nothing whose declarer is a module. That is a false reject on a contrived shape, and the issue asks for it: pin it. The issue's grid is not on main, so its done-when lines about grid pins don't apply. Check that `bash tools/ci/corpus-sweeps.sh resolve-corpus`, run outside `nix develop`, still passes.

**What the first reader found on 1422.** On main the comparator compares only the rendered full names, so an answer `DupModule.Inner.x` (a static member) equals FCS's rendering of the module value `Dup.Inner.x` and is accepted. That is a harness that can pass on a wrong target, which AGENTS.md keeps in scope. The guard to extend, `rendering_is_shared`, exists only on the unmerged #1002 branch. Root cause: crates/sema/src/test_support.rs::rendering_is_shared (added by commit 320c81778) judges only answers spelled with compiled modules and returns false for `ModuleSpelling::Logical`. On main there is no such guard at all in `assembly_full_name_agrees_for`. Stack on the LOCAL branch claude/issue-1002-compiled-module-segments (commit 320c81778, not on origin; only .gitattributes conflicts with the triage head), not on PR 1421's branch. The check for a logical answer mirrors the existing one: some enclosing module's logical name equals a sibling module's `metadata_name` while that sibling's logical name differs. corpus-diff's reverse check, `assembly_resolution_confirms_decl`, reads the same function, so both directions are covered. Cost: the type `DupModule.Inner` itself is then refused against its own record too, because `chain_position` certifies nothing whose declarer is a module. That is a false reject on a contrived shape and is what the issue's done-when asks for; pin it. #1337 (no comparison of sorts) touches the same functions, so do the two in sequence.
- crates/sema/src/test_support.rs:521 `assembly_full_name_agrees(actual, &expected.full_name)` (accepted on the rendered name alone)
- crates/sema/src/test_support.rs:439 `env.entity_full_name(parent),` (our type member's place, spelled logically)
- $BORZOI_CORPUS/src/Compiler/Symbols/SymbolHelpers.fs:728 `| Item.Value vref | Item.CustomBuilder (_, vref) -> fullDisplayTextOfValRef vref` (mangled path)
- $BORZOI_CORPUS/src/Compiler/Symbols/SymbolHelpers.fs:738 `Item.Property(info = pinfo :: _) -> ... NicePrint.outputTyconRef denv os pinfo.DeclaringTyconRef` (demangled path)
- commit 320c81778 (local branch claude/issue-1002-compiled-module-segments): `rendering_is_shared` returns false unless the spelling is `Compiled`, and its doc comment leaves the other side to #1422
