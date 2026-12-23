# Fix what the review found in `lsp-parse-inputs`

Stack `fix-lsp-parse-inputs`. Branch: `claude/night/fix-lsp-parse-inputs`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/lsp-parse-inputs.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/lsp-parse-inputs-h74zc2` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/lsp-parse-inputs-h74zc2
    git switch -c claude/night/fix-lsp-parse-inputs FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of lsp-parse-inputs`, so the coordinator knows you have finished.

## 1. NULLABLE is still decided as undefined, but the SDK's Fsc task passes --define:NULLABLE when <Nullable> is enable

R1: wrong on realistic code. In `959fc58c7`, at `crates/lsp/src/workspace.rs:202`.

**What goes wrong.** Project: `<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><TargetFramework>net9.0</TargetFramework><Nullable>enable</Nullable></PropertyGroup><ItemGroup><Compile Include="Lib.fs"/></ItemGroup></Project>`, on SDK 9 or 10. Lib.fs: `#if NULLABLE\nlet a = 1\n#else\nlet b = \n#endif\n`. The defines verdict is Certain and NULLABLE is not listed. `SdkDefines::decides_name("NULLABLE")` therefore returns true, because the name is in neither SDK_DEFINE_NAMES nor any family. `parse_buffer` serves the parse with NULLABLE undefined: documentSymbol lists the `#else` branch's names, and the diagnostics report a syntax error in a branch fsc skips. fsc is given `--define:NULLABLE` and compiles the first branch. The file should be left undecided, with the withheld notice. This breaks the commit's claim that the single-file paths 'do not decide a name the SDK's own F# build can add or remove, unless the evaluated list holds it'.

**Evidence.** The rule was read only from targets that write $(DefineConstants), but the Fsc task adds a define of its own. fsharp/src/FSharp.Build/Fsc.fs:207-213: `match nullable with | Some true -> builder.AppendSwitch("--checknulls+"); builder.AppendSwitch("--define:NULLABLE")`. SDK 10.0.401 FSharp/Microsoft.FSharp.Targets:419 (line 417 in SDK 9.0.317) passes `Nullable="$(Nullable)"` to Fsc. The string `--define:NULLABLE` is in the shipped FSharp.Build.dll of both 9.0.317 and 10.0.401, and absent from 8.0.428. workspace.rs:202 is `const SDK_DEFINE_NAMES: [&str; 4] = ["TRACE", "DEBUG", "RELEASE", "CSWINRT3_0"];`. A grep for NULLABLE over the repo's .rs, .md and .txt files finds nothing.

**Suggested fix.** Add "NULLABLE" to SDK_DEFINE_NAMES, so it is never decided unless listed. Name the Fsc task as a source in the SdkDefines doc and in docs/sdk-implicit-defines-plan.md, and add NULLABLE to the `declines` list in the sdk_defines test.

**Second reader.** I could not refute it. The shipped Microsoft.FSharp.Targets of SDK 9.0.317 (line 417) and 10.0.401 (line 419) pass Nullable="$(Nullable)" to Fsc. Fsc.fs:207-211 appends --define:NULLABLE when it is `enable`, and the string is in both FSharp.Build.dll files (absent from 8.0.428). In workspace.rs, SDK_DEFINE_NAMES is TRACE, DEBUG, RELEASE and CSWINRT3_0. NULLABLE matches none of those, nor a family, nor an ordinary Configuration. So SdkAddable::may_add is false, decides_name is true, and State::parse_buffer serves the parse with NULLABLE undefined. Nothing else in the repo mentions NULLABLE, so no other guard catches it. fsc compiles the other branch, so the names and the syntax error come from code it skips. The commit claims that a name 'the SDK's own F# build can add' is not decided. Its stated exclusions (the project fold, a user's own targets, modelling the names) do not cover the SDK's Fsc task. The answer was wrong before the commit too, but it falls inside the claim. I did not run a build; reading the Fsc command line of a project with Nullable=enable would confirm it.

## 2. A renamed import of the two fresh-parse diagnostics helpers gets past the scan

R3: a test checks less than it claims. In `16c1e803f`, at `crates/lsp/tests/all/parse_entry_points.rs:225`.

**What goes wrong.** A handler has `use crate::diagnostics::parse_diagnostics as fresh;` and `fn f(t: &str) { fresh(t, &s, k, l); }`. `parse_diagnostics` calls `SourceParse::new`, so this starts a parse outside the memo. The scanner reports nothing, for the `use` or for the call, and `every_parse_outside_the_memo_is_exempt` still passes. It should report `<module>` (and `f`), as it does for the same import without `as`. The module doc says that calling an exempt helper that parses afresh is an entry point, and the commit's "Not covered" list doesn't mention this route.

**Evidence.** In `use_is_entry`, the `UseTree::Name` arm checks `PARSING_HELPERS.contains(last)`, but the `UseTree::Rename` arm returns only `names_entry(&full, None) || touches_entry(&full)`. For `[crate, diagnostics, parse_diagnostics]` both are false: the path has no `borzoi_cst::parser`, no `cst_panic_safe` and no `SourceParse`. `bind`'s Rename arm uses the same two tests, so `fresh` never enters `bound`. `check_path(["fresh"])` then matches neither `bound` nor `PARSING_HELPERS`. No planted case renames a helper.

**Suggested fix.** Add the `PARSING_HELPERS` check on the last segment to the Rename arm of `use_is_entry`, and plant `use crate::diagnostics::parse_diagnostics as fresh;` expecting `<module>`.

**Second reader.** Traced; not refuted. For `use crate::diagnostics::parse_diagnostics as fresh;`, `use_is_entry`'s Rename arm evaluates only `names_entry(&full, None) || touches_entry(&full)` on [crate, diagnostics, parse_diagnostics]. Both are false: there is no `borzoi_cst::parser`, `cst_panic_safe` or `SourceParse` segment. `bind`'s Rename arm uses the same two tests, so `fresh` never enters `bound`. `visit_item_use` doesn't recurse, so no other visitor sees the original name. `check_path(["fresh"])` then fails all three tests, so neither `<module>` nor `f` is reported. The Name arm does check `PARSING_HELPERS`, so the unrenamed import is caught. `parse_diagnostics` does call `SourceParse::new` (diagnostics.rs:155), and its own site is exempt, so the real-crate test would still pass. The module doc says calling an exempt helper that parses afresh is an entry point, and the plan says renames and calls of the two helpers are covered. The commit's 'Not covered' list omits this route. The helpers are beyond the three entry sets in the formal claim, but the commit states the rule for them. No current code uses such a rename, so this is a gap in the test, not a live defect.

## 3. Two review fixes have no test, though the message says taking each one out fails

R3: a test checks less than it claims. In `16c1e803f`, at `crates/lsp/tests/all/parse_entry_points.rs:544`.

**What goes wrong.** (a) In `visit_item_mod`, replace `path.join("/")` with the bare module name, which undoes the inline-module `mod` file fix. Every test still passes. (b) Delete `"SUCCESSIVE_ARGS_MESSAGE"` and `"MAX_TREE_HEIGHT"` from `NOT_PARSING`. Every test still passes. The message says each review fix was "taken out in turn" and failed the test, and that the second round's names, "the two constants" included, were fixed "with planted cases, and taking each fix out fails them".

**Evidence.** (a) `planted` discards the module list (`let (sites, _) = scan_source(...)`), so no planted case can see it. The real crate has no `mod x;` inside an inline module: a search of crates/lsp/src for an indented `mod name;` finds none. (b) The only planted negative from that group is `borzoi_cst::parser::ident_leads_uppercase("A")`. Neither constant appears in any planted source or anywhere in crates/lsp/src.

**Suggested fix.** Name the two constants in the existing negative case, and assert that `scan_source("x.rs", "mod a { mod b; }")` returns modules `["a/b"]`. Otherwise drop those two claims from the message.

**Second reader.** Not refuted. (a) `planted` discards the module list from `scan_source`, so only `scan_crate` reads `modules`. A search of crates/lsp/src finds no indented `mod name;` inside an inline module, so `inline` is always empty when a file module is pushed. Pushing the bare name instead of `path.join("/")` therefore changes nothing in either test. The message lists 'inline-module `mod` files' among the review fixes and says 'each review fix below taken out in turn' fails the test, which is false for this one. (b) `SUCCESSIVE_ARGS_MESSAGE` and `MAX_TREE_HEIGHT` appear in no planted source and nowhere in crates/lsp/src; the only other use in the crate is tests/all/walk_stack_bound.rs, which isn't scanned. Deleting them from `NOT_PARSING` breaks nothing. Part (b) is weaker: if the three names count as one fix, removing all three does fail, through the planted `ident_leads_uppercase` case. Part (a) is enough on its own. Running the two mutations would confirm it.

## 4. "No exemption covers a module-level `use`" is false for cst_panic_safe.rs

R4: tidiness. In `16c1e803f`, at `crates/lsp/tests/all/parse_entry_points.rs:19`.

**What goes wrong.** The `("cst_panic_safe.rs", "*")` entry exempts that file's own module-level import of `parse_with_options`. A child module, crates/lsp/src/cst_panic_safe/x.rs, calling `super::parse_with_options(text, opts)` would start a parse and not be reported. That is the `super` route the comment says is closed. The same statement is in docs/incremental-lsp-plan.md ("No module-level `use` is exempt") and in the commit message ("none remains").

**Evidence.** crates/lsp/src/cst_panic_safe.rs:17 is `use borzoi_cst::parser::{FileKind, Parse, ParseOptions, parse_with_options};`. `unexempt` allows any site in a file whose entry is `*`, `<module>` included. The path `super::parse_with_options` matches nothing in `names_entry`, and `bound` is kept per file. No such child module exists today.

**Suggested fix.** Narrow the sentence in the module doc and the plan: no exemption covers a module-level `use` outside cst_panic_safe.rs, which is exempt whole and has no child modules.

**Second reader.** Not refuted. crates/lsp/src/cst_panic_safe.rs:17 is a module-level `use borzoi_cst::parser::{FileKind, Parse, ParseOptions, parse_with_options};`. `use_is_entry` reports it as a `<module>` site because of `parse_with_options`, and `unexempt` allows it through the `("cst_panic_safe.rs", "*")` entry. So 'No exemption covers a module-level `use`' in the module doc, and 'No module-level `use` is exempt' in the plan and the commit message, are false as written. The consequence is also as described. A child file cst_panic_safe/x.rs calling `super::parse_with_options` gives the path [super, parse_with_options], which matches nothing in `names_entry`, and `bound` is per file, so it isn't reported. The message's 'none remains' is about modules importing a wrapper, so it is arguably true of the wrappers themselves, but the other sentences are not. No such child module exists today, so only the wording is wrong: tidiness.

## 5. The sibling diagnostics grid in server.rs still models Certain as deciding every symbol, and has no SDK-name row

R4: tidiness. In `959fc58c7`, at `crates/lsp/src/server.rs:5191`.

**What goes wrong.** `parse_diagnostics_are_published_only_where_the_verdict_decides_the_parse` states that under Certain the diagnostics are 'always' published. Its oracle is `decides_every_symbol() = NoProject | Certain`. Under this commit that is false: in the grid's own Certain project, `#if NET8_0_OR_GREATER\nlet a = 1\n#endif\nlet = \n` is withheld. If that file were added to the grid, its `expected` would be wrong. The grid passes with or without the fix, because its files read only COMPILED and FOO. So the test written to hold the publish/withhold rule over every verdict state does not check the class this commit changes. The commit corrected the same oracle in defines_verdict_handler_grid.rs but not here.

**Evidence.** server.rs:5191-5194: `/// Whether the served verdict decides every symbol. fn decides_every_symbol(self) -> bool { matches!(self, DefinesState::NoProject | DefinesState::Certain) }`. server.rs:5223-5227: 'under a verdict that decides every symbol (no project, `Certain`) always, and under any other only for a file whose directives read the implicit symbols alone'. server.rs:5271: `let expected = state.decides_every_symbol() || only_implicit;`. The commit's diff to server.rs touches only `withheld_notice`.

**Suggested fix.** Replace the bool in this grid's `files` with the class of name read, as was done in defines_verdict_handler_grid.rs. Add a NET8_0_OR_GREATER row that Certain withholds, and correct the two doc comments.

**Second reader.** The facts are right, but the label should be R4. server.rs:5191 still says Certain 'decides every symbol', and the test's doc (5223-5227) says diagnostics are published under Certain 'always'. Since this commit Certain gives DecidedSymbols::AllButSdk, so a file reading NET8_0_OR_GREATER in that project is withheld. Both comments are false, and the `expected` formula would be wrong for such a row. The commit corrected the same helper in defines_verdict_handler_grid.rs but not here. It is not a test gap: the grid's existing rows still have correct expectations. The missing class is tested on the same diagnostics path by ifdef_diagnostics_integration::a_name_the_sdk_may_add_withholds_the_syntax_diagnostics, which the commit says fails without the fix, and the handler grid covers the six handlers. What remains is a stale comment and a stale model in a test.

## 6. The msbuild doc still says the single-file path resolves #if DEBUG / #if NET6_0 as undefined, consistently with the fold

R4: tidiness. In `959fc58c7`, at `crates/msbuild/src/lib.rs:910`.

**What goes wrong.** The doc of `ParsedProject::define_constants_uncertain` justifies not flagging SDK defines by saying the single-file path has the same incompleteness, so the divergence 'is consistent across single-file and cross-file resolution'. After this commit the single-file path declines a file that reads DEBUG or NET6_0 unless the name is listed, while the project fold still parses it with the name undefined. The two paths now differ on exactly the names the paragraph uses as examples, so its stated rationale is false.

**Evidence.** crates/msbuild/src/lib.rs:910-917: 'This is the same incompleteness the single-file resolution path already has — `#if DEBUG`/`#if NET6_0` resolve to the branch taken when those symbols are *undefined*. ... We deliberately accept the bounded divergence instead — it is consistent across single-file and cross-file resolution.' Against that, workspace.rs `SdkAddable::may_add` returns true for DEBUG and for the NET family, so `State::parse_buffer` returns None for such a file.

**Suggested fix.** Delete the two sentences about the single-file path from that paragraph, or replace them with one saying that the LSP's single-file paths leave these names undecided (`workspace::SdkDefines`) and only the fold still reads them as undefined.

**Second reader.** crates/msbuild/src/lib.rs:910-917 is unchanged by the commit. It still says the single-file path resolves `#if DEBUG` and `#if NET6_0` as undefined, and that the divergence 'is consistent across single-file and cross-file resolution'. After the commit, SdkAddable::may_add is true for DEBUG and for NET6_0 (the NET family). State::parse_buffer therefore declines a file that reads either name, unless the name is listed, while the project fold still parses it as undefined. The statement was true before this commit and is false after it, on exactly the names it uses as examples. AGENTS.md requires comments to describe the current state. docs/sdk-implicit-defines-plan.md disputes only that the divergence is 'bounded and harmless', so it does not correct this. The effect is documentation only: define_constants_uncertain itself behaves as before.

