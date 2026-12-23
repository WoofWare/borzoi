# The whole-project differential grades overloads, hovers and its own inputs correctly

Stack `tooling-corpusdiff-grading`. Branch: `claude/night/tooling-corpusdiff-grading`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** All five are the corpus-diff crate's own grading. 1645 rewrites the function 1644 fixes. 33's matched count means little until 1523 lets the handler grader tell overloads apart, and both edit the same record type. The first three have pure Rust tests, so the session can start without .NET.

**Watch out for:**

- sema's comparator tickets (1337, 1344, 1367, 1422) edit assembly_decl, assembly_resolution_confirms_decl and the unit tests in crates/corpus-diff/src/lib.rs. Those are other functions. 1523's new ProjectUse field is a textual merge with their tests.
- lsp's 1633 tests member_hover_label's three paragraphs. Land 1645 first, and have 1633 use the public enum while still asserting the literal phrases. lsp's 1598 edits project_hover and project_unavailable in the same file, which this stack leaves alone.
- lsp's 1250 changes which defines the LSP serves. Whichever lands second updates 1482's pinned defines row.
- Foundation 1121's compile-verdict stage changes how load_lsp_project_with_options reads the Compile list. 1482 only calls that function: don't edit it.
- Foundation 1782's stages for 1600 and 1601 edit handler_diff.rs's module docs and remove other lines of project_corpus.txt. The manifest merges by key, so no action is needed beyond the merge driver.
- The 1783 plan's S5 stage edits generator_metrics.txt and other counters in corpus-diff/src/lib.rs. If both land, regenerate that manifest.
- tooling-fcsdump-currencies edits currencyUse, which calls projectSymbolUse. The two changes are in different functions.

## 1. Two overloads of a referenced member are two symbols

Issue: [1523](https://github.com/WoofWare/borzoi/issues/1523). Size M. Value: wrong answer real code.

**Claim.** In the handler differential, two uses of members declared in a referenced assembly have the same SymbolId only if FCS gives them the same documentation signature (XmlDocSig). The covered set is uses FCS reports as a member, not a constructor, with no declaration inside the project. Every other identity stays as it is.

**First test.** A pure Rust unit test in `mod tests` of crates/corpus-diff/src/handler_diff.rs, beside grade_assembly_hover. Build the FileUses by passing hand-written `uses-project` JSON to parse_project_uses: one source with two `Substring` uses, both SymbolKind member, Assembly System.Runtime and declaring path String, with signatures `M:System.String.Substring(System.Int32)` and `M:System.String.Substring(System.Int32,System.Int32)`. Call grade_references for the two-argument use with an answer that lists the one-argument use's location. Today the unknown JSON field is ignored and the answer is Ok(Referenced); it must be an Err saying the location is not a use of that symbol. Also assert that same_as_first_answer keeps separate entries for the two overloads. The signatures are inferred from FCS's source; an ignored FCS test on a file calling both overloads should confirm that the oracle emits them.

**Files.** `tools/fcs-dump/Program.fs`, `crates/corpus-diff/src/lib.rs`, `crates/corpus-diff/src/handler_diff.rs`, `crates/corpus-diff/tests/project_resolution.rs`, `crates/corpus-diff/manifests/project_corpus.txt`

**Suites.** borzoi-corpus-diff

**Note.** Emit the signature in projectSymbolUse guarded (try ... with _ -> null). Treat an empty signature as absent, and compare absent as a value of its own, which is the strict choice. ProjectUse is built literally at about 30 places in tests/project_resolution.rs. Leave constructor records alone: symbol_id identifies them as their type on purpose.

projectSymbolUse also feeds the `uses` kind that sema and the LSP read, and currencyUse. sema's reader ignores unknown fields and currencyUse picks its fields by name, so neither should move; check the LSP's reader.

The one manifest line that should go is project_corpus.txt's `AttributeFormatting.fs:91:17-36 "Substring" handlers plain references last / referenced-differently`: an agreeing outcome has no line. Only the whole-project gate can regenerate that manifest, and you aren't to run it, so delete the line by hand and say in the commit that the gate was not run. The four InternalCall and RuntimeProvided lines are project symbols and stay. The comparator's own member grading (`assembly-match member`) has the same blind spot and is a separate claim; name it in your last message.

**What the first reader found on 1523.** SymbolId still holds only name, declaration, assembly, kind, arity and declaring path, and ProjectUse carries no parameter signature. Two overloads of a referenced-assembly method therefore compare equal in grade_references and same_as_first_answer. The manifest still pins the false `referenced-differently` line for Substring. Root cause: crates/corpus-diff/src/handler_diff.rs::symbol_id identifies a referenced-assembly member by name, kind, arity and declaring path. tools/fcs-dump/Program.fs::projectSymbolUse never reports which overload the use bound, so there is nothing to include. Emit the signature in projectSymbolUse guarded (`try ... with _ -> null`). Treat an empty signature as absent, and decide what an absent one means: comparing it as its own value is the strict choice. ProjectUse is built literally at about 30 places in tests/project_resolution.rs, so the new field is a mechanical edit there. Leave constructor records alone: symbol_id deliberately identifies them as their type. The other four `referenced-differently` lines (InternalCall and RuntimeProvided in IlFormatting.fs) are project symbols and should not move. The project_corpus manifest needs the whole-project gate, so it cannot be regenerated on a machine without .NET and the corpora. Keep the comparator's own member grading (`assembly-match member`, assembly_answer_agrees) out of this change and file it: it needs our own documentation ID for the member compared with FCS's, which is a separate claim.
- crates/corpus-diff/src/handler_diff.rs:910 `struct SymbolId {` (no signature field)
- crates/corpus-diff/src/handler_diff.rs:1257 `o.start <= *start && o.end == *end && start < end && symbol_id(o) == id`
- crates/corpus-diff/src/lib.rs:1170 `pub struct ProjectUse {` (no signature field)
- tools/fcs-dump/Program.fs:5870 `let private projectSymbolUse (u: FSharpSymbolUse) =` (emits no XmlDocSig)
- crates/corpus-diff/manifests/project_corpus.txt:10186 `AttributeFormatting.fs:91:17-36 "Substring" handlers plain references last referenced-differently`
- crates/sema/src/test_support.rs:432 `Resolution::Member { parent, idx } =>` (the comparator names a member by full name only, so it has the same blind spot)

## 2. The withheld reason is read from its own paragraph

Issue: [1644](https://github.com/WoofWare/borzoi/issues/1644). Size S. Value: wrong answer contrived.

**Claim.** The withheld reason is read only from the paragraph the hover writes for it, the one directly after the context line. Text in any later paragraph (provenance, Obsolete or Experimental banner) neither changes the reason nor makes a shown signature count as withheld.

**First test.** Unit test in hover_type.rs's `tests` module: the issue's `a_later_paragraph_does_not_change_the_reason`, an argument-groups paragraph followed by `⚠ Obsolete: Types not shown: drops units of measure`. Today it gives Some(Measures); the hover that writes the body means ArgGroups. Second case: "`member D: int`\n\nin `M`\n\nfrom M v1.0.0.0\n\n⚠ Obsolete: Types not shown: see the guide" must give None, and by the code gives Some(AssemblyOther) today.

**Files.** `crates/corpus-diff/src/handler_diff/hover_type.rs`

**Suites.** borzoi-corpus-diff

**Note.** Choose the paragraph by position, not by the first paragraph that starts with the marker: an Obsolete message is free text whose blank lines are not escaped, so it can itself begin a paragraph with the marker. Replace the comment in the_withheld_paragraphs_say_why that cites #1644. The one caller is grade_hover in handler_diff.rs. Iterate with `cargo test -p borzoi-corpus-diff --lib hover_type`.

**What the first reader found on 1644.** assembly_withheld still splits at the first marker and searches everything to the end of the signature, provenance and Obsolete banner included, with the measures phrase tested first. The existing unit test's comment records the gap. No foundation touches this function. Root cause: borzoi_corpus_diff::handler_diff::hover_type::assembly_withheld: it searches the rest of the body after the first marker instead of one paragraph, and does not require the marker to start a paragraph. One branch with 1645, which rewrites the same function; write this one first. Choose the paragraph by position rather than by the first paragraph starting with the marker: an Obsolete message is free text whose blank lines are not escaped, so it can itself begin a paragraph with the marker. The existing test bodies in the_withheld_paragraphs_say_why already have the head, context, paragraph shape. Replace the comment there that cites #1644. The one caller is grade_hover in crates/corpus-diff/src/handler_diff.rs:1204. The unit tests are pure Rust: `cargo test -p borzoi-corpus-diff --lib hover_type`.
- crates/corpus-diff/src/handler_diff/hover_type.rs:498: `let (_, why) = body.split_once("Types not shown: ")?;`
- crates/corpus-diff/src/handler_diff/hover_type.rs:499: `Some(if why.contains("drops units of measure") {`
- crates/corpus-diff/src/handler_diff/hover_type.rs, the_withheld_paragraphs_say_why: `the reading runs to the end of the body (#1644)`
- crates/lsp/src/handlers/hover.rs, assemble_body: pushes head, context, provenance, then `obsolete_banner(o)`, joined by a blank line

## 3. The hover's withheld paragraphs are defined once

Issue: [1645](https://github.com/WoofWare/borzoi/issues/1645). Size S. Value: test gap.

**Claim.** The hover's withheld-types paragraphs are defined once, in borzoi, as a closed public enum of reasons with each reason's paragraph. corpus-diff classifies a hover by comparing its withheld paragraph with those, so a reworded paragraph still classifies as its reason and a new reason does not compile until the classifier handles it.

**First test.** In hover_type.rs's `tests` module, rewrite the_withheld_paragraphs_say_why to go over the reasons borzoi exposes (for example hover::TypesWithheld::ALL with .paragraph()) and assert that assembly_withheld gives each its own corpus-diff reason and never AssemblyOther. Today that does not compile, because hover.rs exposes nothing. To show the gap itself, change `drops units of measure` in TYPES_WITHHELD and run `cargo test -p borzoi-corpus-diff --lib`: by the code it passes today with every such hover misfiled.

**Files.** `crates/lsp/src/handlers/hover.rs`, `crates/corpus-diff/src/handler_diff/hover_type.rs`, `crates/corpus-diff/src/handler_diff.rs`

**Suites.** borzoi-corpus-diff, borzoi

**Note.** With 1644 done, the classifier becomes an equality test against each reason's paragraph, and a paragraph that starts with the marker but equals none is AssemblyOther. Keep the marker `Types not shown: ` public in one place too. hover.rs's Withheld wraps SignatureUnknown, which has two variants; a flat three-variant public enum is simpler for the consumer. handler_diff.rs's test an_assembly_hover_shows_a_signature_withholds_it_or_has_none also copies the measures paragraph and should use the exposed one.

**What the first reader found on 1645.** The three paragraphs are still private constants in hover.rs, and the classifier matches phrases copied from them against test copies of them. Rewording one in hover.rs would move every such hover to assembly-other with no unit test failing. Root cause: borzoi::handlers::hover::{TYPES_WITHHELD, GROUPS_WITHHELD, TYPARS_WITHHELD} are private, so borzoi_corpus_diff::handler_diff::hover_type::assembly_withheld matches hand-copied phrases. Same branch as 1644, after it: with the paragraph isolated, the classifier becomes an equality test against each reason's paragraph, and a paragraph that starts with the marker but equals none is AssemblyOther. Keep the marker `Types not shown: ` public in one place too. hover.rs's Withheld wraps SignatureUnknown, which has two variants; a flat three-variant public enum is simpler for the consumer. handler_diff.rs's test an_assembly_hover_shows_a_signature_withholds_it_or_has_none also holds a copy of the measures paragraph and should use the exposed one. This does not settle #1633 (no LSP test renders a member hover for each reason), but that test would use the same enum, so it fits the same branch.
- crates/lsp/src/handlers/hover.rs:935: `const TYPES_WITHHELD: &str`, private; likewise GROUPS_WITHHELD at 940 and TYPARS_WITHHELD at 944
- crates/lsp/src/handlers/hover.rs:925: `enum Withheld {`, private
- crates/corpus-diff/src/handler_diff/hover_type.rs, WITHHELD_PARAGRAPHS: `Nothing checks the copies against the hover's constants, which are private to borzoi (#1645)`
- crates/lsp/src/handlers/mod.rs:26: `pub mod hover;`, so a public item there is reachable from corpus-diff

## 4. The served compilation is compared with a real build's fsc arguments

Issue: [1482](https://github.com/WoofWare/borzoi/issues/1482). Size L. Value: test gap.

**Claim.** For a closed table of fixture projects this test writes and builds, every difference between the compilation the LSP serves (ordered sources, defines, language version, reference identities) and the arguments a real build hands fsc is one the test names with its reason, and any other difference fails. The pinned corpus projects, and compiler switches outside those four dimensions, are left out.

**First test.** A new group in crates/corpus-diff/tests/project_resolution/. Write a plain net10.0 SDK project with A.fs and B.fs and `<DefineConstants>$(DefineConstants);MINE</DefineConstants>`, build it through msbuild_oracle::fsc_args, load it with load_lsp_project_with_options, and compare the two with no difference classified. By docs/sdk-implicit-defines-plan.md and #1250 (not rerun), the LSP's side is MINE while fsc also gets TRACE, DEBUG, NET, NET10_0 and the _OR_GREATER family, so the defines row fails. The sources row should fail too, on the generated files under obj/ (inferred). Pin those as named, reasoned differences. Then plant two faults on the LoadedProject side only, MINE removed and A.fs/B.fs swapped, and require each to be reported as unclassified.

**Files.** `crates/corpus-diff/src/lib.rs`, `crates/corpus-diff/src/served_compilation.rs`, `crates/corpus-diff/tests/project_resolution.rs`, `crates/corpus-diff/tests/project_resolution/served_compilation_diff.rs`, `crates/corpus-diff/AGENTS.md`

**Suites.** borzoi-corpus-diff

**Note.** This only adds a comparison, so report wrong inputs it finds and don't fix them. Make the comparison a pure function of the two values that returns typed differences, so the planted faults and most cases need no build. Pin the exact set of classified differences per fixture, so that fixing #1250 fails the test until its entry is removed. A classification that merely tolerates extra SDK defines is the leniency the plan document blames for hiding that bug.

Suggested fixtures: plain, an extra define, an explicit LangVersion, an F# project reference. For the last, fsc is probably handed the reference assembly under obj/ref and the LSP the DLL under bin, so compare manifest identities as reference_set_msbuild_diff does. Reuse that test's and fsc_args_oracle_calibration's layout and environment handling. If the fixtures become generated, boundaries.tsv needs a row. #1785 waits on this result.

**What the first reader found on 1482.** The whole-project differential still hands FCS the sources, defines, language version and references that Borzoi derived, so a shared wrong input shows as agreement. FscArguments and the real-build driver exist, but only borzoi-msbuild's tests use them, and none of those compares the compilation the LSP serves. Root cause: crates/corpus-diff/src/lib.rs::UsesProjectOracle::uses_paths builds the oracle's request from LoadedProject alone, and nothing compares a LoadedProject with an oracle-harness FscArguments. Make the comparison a pure function of the two values that returns typed differences, so the planted faults and most cases can be tested without a build. Pin the exact set of classified differences per fixture, so that fixing #1250 fails the test until its entry is removed; a classification that merely tolerates extra SDK defines is the leniency the plan document blames for hiding the bug. Suggested fixtures: plain, an extra define, an explicit LangVersion, and an F# project reference. For that last one, fsc is probably handed the reference assembly under obj/ref and the LSP the DLL under bin, so compare manifest identities as reference_set_msbuild_diff does. Reuse that test's and fsc_args_oracle_calibration's project layout and environment handling. If the fixtures become generated, crates/oracle-harness/src/hostile/boundaries.tsv needs a row. #1785 waits on this result.
- crates/corpus-diff/src/lib.rs:812 'pub fn uses_project(&mut self, loaded: &LoadedProject)' sends loaded.define_constants, lang_version and fcs_extra_refs to FCS
- crates/corpus-diff/src/lib.rs:72 'pub struct LoadedProject'
- crates/oracle-harness/src/msbuild_oracle.rs:566 'pub fn fsc_args(request: &FscArgsRequest) -> Result<FscBuild, FscArgsDecline>'
- crates/msbuild/tests/all/fsc_args_oracle_calibration.rs:529 'fn fsc_args_reads_what_real_builds_hand_fsc()'
- docs/sdk-implicit-defines-plan.md 'the oracle must observe the value at the point the consumer's counterpart consumes it'

## 5. The report says how many overloaded calls on real projects are answered

Issue: [33](https://github.com/WoofWare/borzoi/issues/33). Size M. Value: test gap.

**Claim.** The whole-project report says, for the oracle uses graded against an assembly, how many name an overloaded method and how many of those we matched, declined or diverged on. A use counts as overloaded when its declaring entity is found in the served env and declares at least two methods of the used name with the same staticness. A use whose declaring entity is not found is counted separately, not as non-overloaded.

**First test.** In crates/corpus-diff/tests/project_resolution.rs, beside a_member_answer_inference_supplies_is_put_to_the_oracle, using bcl_loaded_project and hand-written ProjectUse records (no FCS run). Source: `module B\nlet s = "hi"\nlet n = s.Length\nlet t = s.Substring(1)\nlet e = s.Equals(s)\n`. Give the three records System.String as declaring entity. Expected: overloaded uses 2 (Substring, Equals), matched 1, declined 1; Length is not counted. Today there is no such count, only member_commits_compared = 2 for Length and Substring together. That Substring(1) commits and s.Equals(s) declines is inferred from call_regime and resolve_overload, not run.

**Files.** `crates/corpus-diff/src/lib.rs`, `crates/corpus-diff/tests/project_resolution.rs`, `crates/corpus-diff/manifests/generator_metrics.txt`, `docs/continuous-measurements.md`, `docs/overload-resolution-plan.md`

**Suites.** borzoi-corpus-diff

**Note.** A measurement only, so it goes last. The first test needs System.Runtime.dll from the SDK's reference pack, not FCS; BORZOI_SYSTEM_RUNTIME_DLL can point at a copied file. Give the hand-written records FCS's real symbol kind and value kind (`member`): sema's comparator tickets (1337, 1367) will refuse a record that has neither, and the count would then move when the two branches meet. A new number has to reach the text report, the JSONL record and GeneratorStatistics, and the_metric_namespace_is_pinned checks generator_metrics.txt. Don't call the matched count `the right overload`: assembly_decl compares assembly, full name and declaring path with no signature, and 1523 fixes only the handler grader. The doc comment on member_commits_compared and docs/continuous-measurements.md both say it reads 1 on the pinned corpus, but the manifest now holds many `assembly-match member` lines; correct both.

**What the first reader found on 33.** The original blockers are gone: the whole-project gate already runs inference with the served assembly environment and grades member answers. What remains is the last comment's request. `member_commits_compared` counts a property read and an overloaded call alike, so nothing reports how many overloaded calls on real projects are answered or declined. Root cause: crates/corpus-diff/src/lib.rs::Comparison::observe_surface and Comparison::record: they count by answer surface and by project or assembly, and never ask whether the used member belongs to a group of several methods. The first test needs only System.Runtime.dll from the SDK's reference pack, not FCS; `BORZOI_SYSTEM_RUNTIME_DLL` can point at a copied file. The rest of the crate's suite needs fcs-dump. A new number has to reach the text report, the JSONL record and `GeneratorStatistics`, and `the_metric_namespace_is_pinned` checks generator_metrics.txt. Do not present the matched count as `the right overload`: `assembly_decl` (lib.rs:4573) compares assembly, full name and declaring path with no parameter signature, so a wrong overload of the right name is graded as a match. That is issue 1523, which edits the same records; put the two on one branch or do 1523 first if it is being done. The doc comment on `member_commits_compared` and docs/continuous-measurements.md both say it reads 1 on the pinned corpus, but the manifest now holds many `assembly-match member` lines; correct both. This is a measurement only, so rank it low.
- crates/corpus-diff/src/lib.rs:2057 `ServedAnswer::Committed(_, AnswerSurface::Member) => { self.member_commits_compared += 1; }`: the only count, with no split by method group
- crates/corpus-diff/manifests/project_corpus.txt:1311 `SnapshotUpdate.fs:132:31-45 "Substring" assembly-match member`: overloaded calls are already committed on real code
- crates/corpus-diff/src/lib.rs:3920 `infer_for_comparison`: `file_idx`'s inference comes `out of the project's fold`
- docs/overload-resolution-plan.md:393 still says `Real-corpus sweep — blocked on a per-file AssemblyEnv story`
