# The hostile-value library's gates are themselves tested

Stack `tooling-harness-hostile`. Branch: `claude/night/tooling-harness-hostile`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** All four are the hostile library and the manifest gate beside it, and three of them edit coverage.rs or its tests. 1163 goes first because 1119 adds census manifests, which its check then requires to be registered.

**Watch out for:**

- Every branch that decides a pending row edits the PENDING_BACKLOG line: lsp's 1286, the 1781 plan's S2 and S9, and any retrofit in cst. When the second lands, recount the pending rows; don't pick a side.
- Any branch that adds a census tonight fails 1163's check until its manifest has a .gitattributes line. That includes PRs 1773, 1787, 1795 and 1243, lsp's 1286 and cst's 1244. The failure names the file; add the line. If foundation 1779 deletes the judge_operands census, delete its line too.
- cst's 1322, 1335, 1381 and 1059 edit directives/driver.rs or directives/line.rs, and 98 and 1705 edit warn_directives.rs. Those change the product code and perhaps the properties' models; 1119 changes only the test strategies. cst's 1489, 1639 and 1640 add tests to parser/tests/expressions.rs. Land the cst tickets first and rerun 1119's draws.

## 1. Every census manifest goes to the keyed merge driver

Issue: [1163](https://github.com/WoofWare/borzoi/issues/1163). Size S. Value: test gap.

**Claim.** Every census declared in boundaries.tsv has its manifest named by literal path in the root .gitattributes with merge=borzoi-manifest, and the hostile coverage tests fail, naming the file, when one does not. The domain is the declared censuses, whose manifest paths coverage::manifest_path computes.

**First test.** Add every_census_manifest_goes_to_the_merge_driver to the tests in crates/oracle-harness/src/hostile/coverage.rs. For each Status::Draws census in BOUNDARIES, take manifest_path relative to the workspace and require the line `<path> merge=borzoi-manifest` in the root .gitattributes. Today it fails and names 20 of the 30 files, for example crates/msbuild/tests/manifests/hostile/judge_operands.txt and crates/lsp/tests/manifests/hostile/uri_classifier_names.txt. Git's own answer agrees: `git check-attr merge` says `unspecified` for those 20.

**Files.** `.gitattributes`, `crates/oracle-harness/src/hostile/coverage.rs`, `crates/oracle-harness/AGENTS.md`

**Suites.** borzoi-oracle-harness

**Note.** Use literal lines and no glob: every_merge_driver_manifest_is_keyed opens each named path literally. Keep the check a separate test and not part of `check`, whose own tests use temporary workspaces with no .gitattributes. Because it sits in hostile::coverage, the ungated lint step already runs it. Don't lift PR 1384's code: its six rounds went on asking Git about routing and nested attribute files.

**What the first reader found on 1163.** I ran `git check-attr merge` on all 30 hostile census manifests: 20 still have no merge driver (13 in msbuild, 6 in lsp, 1 in oracle-harness), and no test requires a line for a new one. All 30 are fully keyed, so registering them is safe. Root cause: The root `.gitattributes` lists census manifests by hand, and crates/oracle-harness/src/hostile/coverage.rs has no check that a declared census's manifest is on that list. Draft PR 1384 does this with a glob and about 370 added lines, and now conflicts with main. Lift only the idea of putting the check in `hostile::coverage`, so that it runs in the ungated lint step. Its six review rounds went on asking Git about routing, nested attribute files and pathspec spellings; literal lines plus the existing `every_merge_driver_manifest_is_keyed` avoid all of that. A glob would break that existing test, which opens each named path literally. Keep the check a separate test rather than part of `check`, whose own tests use temporary workspaces with no `.gitattributes`. Issue 1382 (running `manifest::tests` in the ungated step) stays separate. 1779 may delete some rejection censuses; their lines go with them.
- .gitattributes:16 names crates/msbuild/tests/manifests/hostile/nuget_guards.txt, but no line names assembly_name_values.txt or the other 12 in msbuild
- crates/oracle-harness/src/manifest.rs:1060 fn every_merge_driver_manifest_is_keyed (checks only the files already named)
- crates/oracle-harness/src/hostile/coverage.rs:467 pub fn check (never looks at .gitattributes)
- .github/workflows/ci.yml:232 cargo test -p borzoi-oracle-harness --lib hostile:: (where the new check would run)

## 2. The option rows say which values fsc reads as an option

Issue: [1593](https://github.com/WoofWare/borzoi/issues/1593). Size S. Value: cleanup.

**Claim.** For every row of hostile::value's TABLE in Dimension::Option or Dimension::OptionAfterLineBreak, the reason says whether fsc reads an option there: the two `/out:obj/Evil.dll` rows and the NEL and U+2028 rows say fsc reads none. In hostile::name's LineBreak rows, the reasons for NEL and for U+2028 no longer say that .NET's line reader splits there. No value changes. The other dimensions make no claim.

**First test.** In the tests module of crates/oracle-harness/src/hostile/value.rs, add a small model of fsc's reading: decode %XX, split at CR, LF and CRLF only, trim each line, and call a line an option if it starts with `-`, or starts with `/` with no later `/` or with `:` third. For each Option and OptionAfterLineBreak row, assert that the model finds an option exactly when the reason does not carry one agreed phrase such as `fsc reads no option here`. It fails today on four rows: `/out:obj/Evil.dll`, `{}\r\n/out:obj/Evil.dll`, the NEL row and the U+2028 row. fsc's reading is inferred from CompilerOptions.fs and .NET's documented ReadLine, not run.

**Files.** `crates/oracle-harness/src/hostile/value.rs`, `crates/oracle-harness/src/hostile/name.rs`

**Suites.** borzoi-oracle-harness

**Note.** Change reasons, not values: a changed value moves the projects rejection_generative_diff draws at its fixed seed, and their baseline would need an MSBuild run on a file 1779 is likely to delete. The census manifests pin dimensions only, so rewording a reason moves none of them. name.rs's U+2028 row (`a line break to .NET and whitespace JSON does not allow raw`) makes the same mistake as the NEL row above it; it is not in the issue. crates/msbuild/src/fsc.rs already has the slash rule right.

**What the first reader found on 1593.** Both rows still stand in the table with the reasons the issue quotes, and F#'s compiler source contradicts them: isSlashOpt refuses a '/' argument holding a second '/', and the response file is read with StreamReader.ReadLine, which does not split at NEL. Root cause: crates/oracle-harness/src/hostile/value.rs::TABLE (and hostile/name.rs's LineBreak rows): the reasons were written by hand and nothing holds them to how fsc splits a response file and recognises a slash option. Change reasons, not values. The issue also allows '/out:Evil.dll', but any changed or added value moves the projects rejection_generative_diff draws at its fixed seed. crates/msbuild/tests/manifests/rejection_projects_baseline.txt holds the old text (cases 0054, 0082, 1129 and 1244) and would need tools/rejection-baseline.sh plus an MSBuild run, on a file #1779 is likely to delete. '/o:obj/Evil.dll' already covers a slash switch fsc does read. The census manifests pin dimensions only, so rewording a reason moves none of them. fsproj_assembly_name_perturbation_diff's own VALUES list also has 'x\r\n/out:obj/Evil.dll'; its doc comment says the values are shaped to move fsc's output, which this one does not.
- crates/oracle-harness/src/hostile/value.rs:95: 'last("/out:obj/Evil.dll")', reason 'the long switch behind a slash'
- crates/oracle-harness/src/hostile/value.rs:172: 'last("{}\r\n/out:obj/Evil.dll")', reason 'an option behind a carriage return and line feed'
- crates/oracle-harness/src/hostile/value.rs:182: 'last("{}\u{85}--out:obj/Evil.dll")', reason 'an option behind NEL, a line break to .NET's line reader'
- crates/oracle-harness/src/hostile/name.rs:434-435: the same false NEL reason, 'NEL, a line break to .NET's line reader and to no Unix tool'
- $BORZOI_CORPUS/src/Compiler/Driver/CompilerOptions.fs:225: 'opt[0] = '/' && (opt.Length = 1 || not (opt[1..].Contains "/"))'
- $BORZOI_CORPUS/src/Compiler/Driver/CompilerOptions.fs:249: '!!reader.ReadLine()'

## 3. The exact-manifest gate and the census are seen to fail

Issue: [1177](https://github.com/WoofWare/borzoi/issues/1177). Size M. Value: test gap.

**Claim.** Each of the 27 mutants listed in the issue is killed by a test in borzoi-oracle-harness, or no longer exists because the redundant code it sat in is gone, or is argued in the commit message to be unobservable. The set is closed: those 27, in manifest.rs, hostile/census.rs, hostile/coverage.rs and mutants.rs. Registering the set for tools/mutants is left out.

**First test.** In manifest.rs `mod tests`: write a manifest holding `a 1`, then call `check` and `compare` with an actual of `a 2`, in a child copy of the test binary whose BORZOI_UPDATE_MANIFESTS is set explicitly (removed, empty, `0`, `1`). Expect a panic or Err naming `- a 1` and `+ a 2` for the first three, and a rewritten file for `1`. The code already behaves this way, so the red state is the mutant: with `compare` replaced by Ok(()), today's suite passes and this test must fail. Apply each listed mutation by hand, see its test fail, and restore the file.

**Files.** `crates/oracle-harness/src/manifest.rs`, `crates/oracle-harness/src/hostile/census.rs`, `crates/oracle-harness/src/hostile/coverage.rs`, `crates/oracle-harness/src/mutants.rs`

**Suites.** borzoi-oracle-harness

**Note.** Passing at first is expected and is not a reason to skip. The harness-gates row in sets.tsv, its manifest and any equivalent.tsv row must land together, and the manifest only comes from a sandboxed run on a Mac, so leave all three and say so. Iterate with the filters manifest::, hostile::census, hostile::coverage and mutants::. The child-process pattern to copy is xml_pump.rs's run_child. The crate's clippy.toml bans std::env readers, so keep the one allowed read.

Hints, from reading: `< with <=` in Manifest::diff is equivalent, because the equal case is matched by the arm before it. `delete !` in merge_files sits in a filter that looks redundant, so deleting the filter removes the mutant. has_count_suffix: from_counted(["a x"]) must be Ok. `parse` in coverage.rs: a reason of exactly 10 characters is accepted. `check` #2 and #3 are the pending and not_applicable counters. The second `delete !` in compare_described changes only stderr, so read the child's stderr. `Census::finish -> ()` is probably caught already, since an unfinished census panics on drop.

**What the first reader found on 1177.** The harness's tests call only `compare_with`, never `check` or `compare`, and nothing tests `update_requested`, the census's counts, `render`'s elision or `rust_files`' guards. By reading, 26 of the 27 survivors still survive. `Census::finish -> ()` is probably caught now, because a census added on 19 December panics when it is dropped unfinished. Root cause: Test gap, not a product fault. `manifest.rs::check`, `compare` and `update_requested` read the process environment, so the tests go round them through `compare_with`, and nothing observes the entry points every gate uses. Likewise `Census::reached`'s counts, `ManifestDiff::render`'s elision bound, `Manifest::parse`'s line numbers, `coverage::rust_files`' error guards and the two Display impls have no assertion. Run the filtered tests: `manifest::`, `hostile::census`, `hostile::coverage`, `mutants::`. They are pure Rust apart from three shell tests in `mutants::`. Other unit tests in the crate, in msbuild_oracle.rs, start dotnet.

The child-process pattern to copy is xml_pump.rs `run_child`, which takes extra environment pairs. The crate's clippy.toml bans std::env readers, so keep the one allowed read.

Hints per mutant, from reading:
- `< with <=` in `Manifest::diff` is equivalent: the equal case is matched by the arm before it.
- `delete !` in `merge_files` sits in a filter that looks redundant (`clean` cannot hold a conflicted key), so deleting the filter removes the mutant. Otherwise assert that unconflicted entries appear in the marked output.
- `has_count_suffix`: `from_counted(["a x"])` must be Ok.
- `parse` in coverage.rs: a reason of exactly 10 characters is accepted.
- `check` #2 and #3 are the `pending` and `not_applicable` counters.
- The second `delete !` in `compare_described` changes only what goes to stderr, so read the child's stderr.

The set row, its manifest and any equivalent.tsv row must land together: `manifest_items` refuses an equivalent row for an undeclared set, and CI fails a set with no manifest. The manifest can only come from a sandboxed run (`BORZOI_UPDATE_MANIFESTS=1 tools/mutants/run.sh harness-gates` on a Mac), so it can't be made on the cloud machines. Do the tests tonight and leave the set for that run. PR 1773 edits the same crate but none of these four files.
- crates/oracle-harness/src/manifest.rs:349 `compare_with(path, actual, regenerate, update_requested())`: no test in the crate reaches it on a mismatch
- crates/oracle-harness/src/manifest.rs, test `check_passes_on_a_match_and_names_the_moved_lines_otherwise`, calls only `compare_with`
- crates/oracle-harness/src/hostile/census.rs `reached`: `.or_default() += 1`; no test reads a count out of `report()`
- crates/oracle-harness/src/fcs_position.rs:412 `census.finish(REGENERATE)`, in a test added by 478fc4604 (2026-12-19); `Drop for Census` panics if unfinished
- tools/mutants/sets.tsv has no harness-gates set

## 4. No generator under crates/cst/src is still pending

Issue: [1119](https://github.com/WoofWare/borzoi/issues/1119). Size L. Value: test gap.

**Claim.** No file under crates/cst/src is pending in boundaries.tsv. Each of the 11 either draws the hostile kinds its generator takes, with a finished census and a pinned manifest, or is not-applicable with a reason naming the closed domain it draws from. The 11 are directives/{driver,expr,line,line_store}.rs, language_version.rs, lexfilter/{position_tests,undentation_tests}.rs, parser/tests/{expressions,tabs}.rs, parser/tree_builder.rs and parser/warn_directives.rs. Every other pending row, and the per-input-type check, stay on the issue.

**First test.** In borzoi-oracle-harness, hostile::coverage::tests::the_checked_in_table_matches_the_workspace: lower the level 3 ceiling in PENDING_BACKLOG by 11, from 235 to 224. It fails with `235 rows are pending at level 3, and the backlog ... was 224` until all 11 rows are decided. Then, per file that draws, the census opened through coverage::open(file!(), ...) fails `finish` until every source dimension has reached the subject. No reference tool: these properties compare our code with a model in the same file.

**Files.** `crates/oracle-harness/src/hostile/boundaries.tsv`, `crates/oracle-harness/src/hostile/coverage.rs`, `crates/cst/src/directives/driver.rs`, `crates/cst/src/directives/line.rs`, `crates/cst/src/parser/warn_directives.rs`, `crates/cst/src/parser/tests/tabs.rs`, `crates/cst/src/parser/tests/expressions.rs`, `crates/cst/tests/manifests/hostile/`, `.gitattributes`

**Suites.** borzoi-oracle-harness, borzoi-cst

**Note.** One slice of the issue; it doesn't close it. If time runs short, do the not-applicable rows and as many drawing files as you finish, lower the ceiling by that number, and narrow the claim to them. A text generator owes the `source` kind, and an exclusion needs a reason per dimension: don't mark a row not-applicable to save work. Which of the 11 draw is a reading of their strategies, so confirm each. fcs_position.rs (every_hostile_source_maps_as_the_models_do) is the pattern for a source census: enumerate the alphabet once, then mix at hostile::RATE, once per case.

Hostile text may expose real lexer or parser bugs. Report those and don't narrow the draw to hide them. Three known ones are being fixed on cst branches tonight: a byte-order mark away from the start of the file (1381), a `#!` past the start (1322), and `#else` or `#endif` with trailing text (1335). If a draw hits one, exclude that dimension with a reason naming the issue. Each new manifest needs its .gitattributes line, which 1163's check now requires. Iterate with `cargo test -p borzoi-cst --lib` and the harness's `hostile::` tests.

**What the first reader found on 1119.** 318 of the table's rows are still pending (83 at level 2, 235 at level 3), against ceilings of exactly 83 and 235, and the coverage check works per file. The issue as a whole is too big for one change and its per-input-type check has no design. The backlog can be cut in closed slices, though, and the ceiling gives each slice a failing test. This item is the slice that needs no oracle: the 11 pending files under crates/cst/src. Root cause: The harnesses predate the hostile library (`coverage.rs::PENDING_BACKLOG`). Those that generate source text (driver.rs, line.rs, warn_directives.rs, probably tabs.rs and expressions.rs) build it from their own strategies and never mix in `hostile::source::alphabet()`. Those that generate tokens, contexts, positions or tree operations take no hostile kind, and their rows don't say so. Iterate with `cargo test -p borzoi-cst --lib` and the harness's `hostile::` tests. crates/oracle-harness/src/fcs_position.rs (`every_hostile_source_maps_as_the_models_do`) is a good pattern for a source census in a src test: enumerate the alphabet once, then mix at hostile::RATE.

Don't mark a row not-applicable to save work. A text generator owes the `source` kind, and exclusions need a reason per dimension. Hostile text may expose real lexer or parser bugs: file those, don't narrow the draw. Which of the 11 draw is my reading of their strategies, so confirm each.

Other slices, by pending rows: sema 105, lsp 56, cst's 39 under tests, assembly 21 (all level 3); msbuild 67, nuget 7, corpus-diff 7 (level 2). Leave msbuild's until #1779 has landed, since it deletes much of the rejection code some of them grade. #1262, #1286 and #1244 are single files of this backlog or near it; #1360 adds a kind.
- crates/oracle-harness/src/hostile/coverage.rs `pub const PENDING_BACKLOG: &[(u8, usize)] = &[(2, 83), (3, 235)];`
- crates/oracle-harness/src/hostile/boundaries.tsv: 24 draws, 97 not-applicable, 83 `pending 2`, 235 `pending 3`
- crates/oracle-harness/src/hostile/coverage.rs::check walks one row per source file (`for row in &rows`)
- crates/cst/src/directives/driver.rs:2571 `fn arb_content() -> impl Strategy<Value = String>`: a source-text generator that draws no hostile source
- AGENTS.md, 'A new generator needs a row': `answered by adding a dimension there` already states most of the third proposal
