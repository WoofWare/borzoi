# The print check compares everything FCS says, and no walk hangs

Stack `tooling-fcsdump-currencies`. Branch: `claude/night/tooling-fcsdump-currencies`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** 1594 and 1609 rewrite the same check-currencies record functions in fcs-dump and the same table of pairs. 1704 extends check-currencies' refusal to the other typed-tree kinds and changes check_refusal.rs, in the same test group. 1609 is the large one, so it is last.

**Watch out for:**

- print's 1713 and 1571 are tickets of the print area, so they aren't placed here. They edit the code beside this stack: 1713 adds a second predicate and edits checkCurrencies and check_refusal.rs's cells, and 1571 edits the Exprs line of addExprCurrencies. The notes on 1594, 1704 and 1609 keep the functions apart, and what is left is a textual merge. The safer choice is one session: if the print arrangement gives them up, append both to this stack, 1571 after 1594 and 1713 after 1704. If they stay apart, land 1713 before 1704.
- Foundation 1780's T2 stage edits check_level::check, the corpus sweep and the last block of check_refusal.rs's test to pin a refused file, and its later stages move lines of print_check_level_corpus.txt. Land T2 first if both are ready: it matches on the refusal's text, so 1704 must leave check-currencies' wording as it is.
- print's 1562, 1563, 1569, 1570 and 1776 add pairs or manifest lines beside these. Those are textual conflicts only.
- tooling-corpusdiff-grading adds a field to projectSymbolUse, which currencyUse reads. sema's 864 and the 1778 plan's names-in-scope stage may add kinds to fileBatchCore. Keep both sides.

## 1. Type parameters are compared by identity, with exact constraints

Issue: [1594](https://github.com/WoofWare/borzoi/issues/1594). Size M. Value: test gap.

**Claim.** In check-currencies, every type in a Definitions or Binders record is rendered with type parameters keyed by identity and numbered from the enclosing declaration's own parameter list. A parameter outside that list, such as an inner generic let's own, is numbered after it by first appearance in the type, in a spelling the declaration's parameters never take. Each binder's constraints are recorded per parameter with their exact kind. A form of FSharpType or constraint the walk does not know fails the request instead of falling back to a name. The renderer the inference differentials use is unchanged.

**First test.** In print_roundtrip::check_level::PAIRS, change the verdict of `a generic record's field types exchanged` (`type R<'a, 'b> = { X: 'a; Y: 'b }` against `{ X: 'b; Y: 'a }`) from `same` to `differ definitions`. Today both fields render as 'a in both texts. Do the same for the union and abbreviation pairs. The static-property pair becomes `differ definitions binders`: addDeclarationCurrencies adds every member to both lists, and P's type moves from the class's first parameter to its second in each. Make `two functions' inferred constraints exchanged` `differ binders`. Add the pairs the issue lists: an anonymous record, a measure parameter, a statically resolved parameter, constraints exchanged between two parameters of one binder, and two different constraints of the `other` kind.

**Files.** `tools/fcs-dump/Program.fs`, `crates/cst/tests/all/print_roundtrip/check_level.rs`, `crates/print/AGENTS.md`, `crates/cst/tests/manifests/print_check_level_corpus.txt`

**Suites.** borzoi-cst

**Note.** None of the expected verdicts was measured. The issue's `differ definitions` for all four exchanged pairs comes from an attempt that rendered only definitions this way. Read each verdict from the run and explain it in the commit: a pair may name one more list than expected, because the compiler's own members of a type are binders too. What must not happen is `same`. Don't narrow the claim to make a verdict fit.

Write a second renderer and constraint reader for check-currencies only, as a total walk that fails on a shape it does not know. Patching the shared renderer shape by shape repeats the attempt that was withdrawn, and would move sema's inference currency. FSharpGenericParameter compares by identity, so key the table by it. Number a member's or function's types from v.GenericParameters, which for a member of a generic class should hold the class's parameters too, and a field's, case's or abbreviation's from the entity's GenericParameters. Check on a generic member that its parameters and body hold the same parameter identities as v.GenericParameters; that was not traced. Anonymous records are readable through IsAnonRecordType and AnonRecordTypeDetails. The issue records that rendering under a declaration's parameters moved no line of the 921-file sweep.

print's 1571 changes how addExprCurrencies renders an Exprs record's type, in another session. Carry the declaration's table in the TreeCurrencies value, so that in addExprCurrencies you change only the line that adds a binder.

**What the first reader found on 1594.** Each type is still rendered alone by renderTypeCanonical with a fresh rename table, and typarConstraints still reads one parameter per name and folds most kinds into `other`. The five pairs for this issue are still pinned `same`. An earlier fix was withdrawn because it was a list of shapes, so the change must be a total walk that fails on a shape it does not know. Root cause: tools/fcs-dump/Program.fs::renderTypeCanonical starts its numbering afresh for each type, writes measure and statically resolved parameters by name, and falls back to FCS display text for an anonymous record. typarConstraints in the same file keys parameters by name and reports most constraint kinds as `other`. The check-currencies records use both. Write a second renderer and constraint reader for check-currencies only. That meets the issue's condition that the inference currency does not move, and avoids regrading sema. Take the numbering from the entity's and the member's GenericParameters; anonymous records are readable through IsAnonRecordType and AnonRecordTypeDetails. The issue records that rendering under a declaration's parameters moved no line of the 921-file sweep. An implementation that patches the shared renderer shape by shape repeats the attempt that was withdrawn. Issue 1609 edits the same records, so do the two one after the other. The manifest's directory is not checked.
- tools/fcs-dump/Program.fs:5536 `let private renderTypeCanonical (t: FSharpType) : string =` (rename table fresh per call)
- tools/fcs-dump/Program.fs:8635 `let private typarConstraints (t: FSharpType) : string[] =` (`if seen.Add tp.Name then`, else `other`)
- tools/fcs-dump/Program.fs:9340 `/// in anything else of them answer alike (#1594):`
- crates/cst/tests/all/print_roundtrip/check_level.rs:731 `// The other five differ in type parameters (#1594). Four exchange two`

## 2. The typed-tree kinds refuse a member FCS can't convert

Issue: [1704](https://github.com/WoofWare/borzoi/issues/1704). Size M. Value: missing answer.

**Claim.** The file-batch kinds `types`, `binder-types` and `overloads`, for one file or a project, refuse at once a text that declares an instance member, not an extension, that compiles as a static method and has two or more parameters in one group. The refusal is a BatchError naming the members. Texts that only use such a member from elsewhere (#1703), and static members stated `Instance` (#1713), are outside the claim.

**First test.** In crates/sema/tests/all/fcs_dump_tolerance.rs, send the issue's text (`[<CompilationRepresentation(CompilationRepresentationFlags.UseNullAsTrueValue)>] type DU = | A | B of string`) to each of `types`, `binder-types` and `overloads` on a child with a short bound. Expect a BatchError naming `Equals(DU, IEqualityComparer)`. The issue measured no answer in 40 s for each kind. Add the same text without the attribute, which must be answered.

**Files.** `tools/fcs-dump/Program.fs`, `crates/cst/tests/all/print_roundtrip/check_refusal.rs`, `crates/sema/tests/all/fcs_dump_tolerance.rs`, `crates/sema/tests/all/common/mod.rs`

**Suites.** borzoi-cst, borzoi-sema

**Note.** check_refusal.rs's `grade` uses `types` to prove that 24 cells refused by check-currencies do convert whole, so a refusal in `types` removes that evidence. Replace it with a small test-only file-batch kind that walks the tree without the refusal and says only whether it finished.

print's 1713 runs in another session tonight. It adds a second predicate, edits checkCurrencies, and in check_refusal.rs edits member_cells, MEMBERS, other_cells, Expected and CONVERTIBLE_AND_REFUSED. So call membersCompiledStaticWithAGroupOfTwo as it is, leave checkCurrencies and its wording alone, and in check_refusal.rs edit only `grade`, `ask` and the module doc's paragraph about `types`. 1713's new cells go through `grade`, so they use your walking kind once both land.

The refusal is wider than the fault (#1702): a corpus file that declares such a member and never uses it is answered today and would become `fcs-failed` in the infer_corpus_diff manifest. The issue requires that no manifest reading these kinds moves, so run sema's sweeps (`bash tools/ci/corpus-sweeps.sh infer-corpus-diff infer-corpus-dump`); if one moves, stop and report the file. The types-census kinds walk the same trees and are left out: say so, since the issue names them. with_bounded_file_batch_child is in cst's test support, so sema needs its own.

**What the first reader found on 1704.** The refusal added for #1589 is called only in checkCurrencies. The `types`, `binder-types` and `overloads` kinds, and typesProjectFiles, still walk every body, so a union with a null case still hangs the child until its deadline. Root cause: tools/fcs-dump/Program.fs::collectExprTypes, collectBinderTypes and collectOverloads read declaration bodies without first asking membersCompiledStaticWithAGroupOfTwo. FCS's conversion of such a body loops for ever and does not throw, so convertPerDeclaration cannot record it. check_refusal.rs uses `types` to prove that 24 cells refused by check-currencies do convert whole, so a refusal in `types` removes that evidence. Replace it with a small test-only file-batch kind that walks the tree without the refusal and says only whether it finished, or the 24 cells lose their check. The refusal is wider than the fault (#1702): a corpus file that declares such a member and never uses it is answered by `types` today and would become `fcs-failed` in the infer_corpus_diff manifest. The issue requires that no manifest reading these kinds moves, so run sema's sweeps; if one moves, stop and report the file. The types-census kinds (Program.fs:10425) walk the same trees and are left out here. The bounded-child helper with_bounded_file_batch_child is in cst's test support; sema would need its own.
- tools/fcs-dump/Program.fs:9401 `match List.collect membersCompiledStaticWithAGroupOfTwo declarations with` (the only caller)
- tools/fcs-dump/Program.fs:10314 `let exprs, unconverted = collectExprTypes true (implFile ())` (no check before the walk)
- tools/fcs-dump/Program.fs:10342 `let calls = collectOverloads (implFile ())`
- tools/fcs-dump/Program.fs:8986 `let exprs, u1 = collectExprTypes true impl` (typesProjectFiles)
- crates/cst/tests/all/print_roundtrip/check_refusal.rs:919 `let types: Value = serde_json::from_str(&ask(child, "types", &path, cell))`

## 3. Every FCS property is in a record or on a reasoned list

Issue: [1609](https://github.com/WoofWare/borzoi/issues/1609). Size L. Value: test gap.

**Claim.** Every public instance property of FSharpSymbolUse, FSharpEntity, FSharpField, FSharpUnionCase, FSharpMemberOrFunctionOrValue and FSharpParameter is either held in a check-currencies record or named in a list of omissions with a reason. A test that reflects over the FCS assembly fails on any property in neither place. The two pairs pinned for this issue then compare as differing. FSharpExpr operands are outside this claim and stay a stated omission.

**First test.** In print_roundtrip::check_level::PAIRS, change two verdicts. `a record field's mutable removed` (`type R = { mutable F: int; G: int }` against the same without `mutable`) goes from `same` to `differ definitions`. `an override and a name exchanged between two members` goes from `same` to `differ uses`. Today both compare `same`; the issue measured the two new verdicts with the fields added. Then add a coverage test in the same group that asks fcs-dump for the reflected property list and the held and omitted lists, and fails on a property in neither.

**Files.** `tools/fcs-dump/Program.fs`, `crates/cst/tests/all/print_roundtrip/check_level.rs`, `crates/cst/tests/all/common/mod.rs`, `crates/print/AGENTS.md`, `crates/cst/tests/manifests/print_check_level_corpus.txt`

**Suites.** borzoi-cst

**Note.** Do IsMutable on fields and the two IsFrom members first: that is small, settles both pinned pairs, and the issue measured no manifest movement. If time runs short, narrow the claim to that and leave the issue open. The omission lists are the long part: FSharpEntity and FSharpMemberOrFunctionOrValue have over a hundred properties, and some throw on some symbols. A property that holds a position or a per-process stamp must be omitted, or the pairs that must stay `same` will move. Count as held what 1594's renderer reads. Answer the property lists from an op of their own, not from checkCurrencies, which print's 1713 edits.

**What the first reader found on 1609.** currencyField still records only a name and a type, and currencyUse still omits IsFromDispatchSlotImplementation and IsFromUse. Both example pairs are pinned `same`, and nothing checks the records against FCS's public properties. No foundation touches this code. Root cause: tools/fcs-dump/Program.fs::currencyUse, currencyField, currencyEntity, currencyValue and currencyBinder pick their fields by hand, with nothing that enumerates what FCS offers. The issue asks for one pull request per addition, each stating how many manifest lines it moves. Suggested order: IsMutable on fields plus the two IsFrom members (S; the issue measured no manifest movement), then the reflection test with its omission lists, then FSharpExpr operands as a separate piece of work. The omission lists are the long part: FSharpEntity and FSharpMemberOrFunctionOrValue have over a hundred properties, and some throw on some symbols. Properties holding a position or a per-process stamp must be omitted, or the pairs that must stay `same` will move. The last file path is from the manifest's name in crates/print/AGENTS.md; I did not check its directory. Issue 1594 edits the same records, so do not run the two in parallel.
- tools/fcs-dump/Program.fs:9147 `let private currencyField (f: FSharpField) =` (Name and Type only)
- tools/fcs-dump/Program.fs:9108 `let private currencyUse (u: FSharpSymbolUse) =` (six IsFrom fields)
- tools/fcs-dump/Program.fs:9301 `/// holds much that none of them does (#1609): a constant's value, which`
- crates/cst/tests/all/print_roundtrip/check_level.rs:699 `// record's fields hold (#1609): a field's mutability, and which of`
