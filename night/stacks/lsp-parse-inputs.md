# What a file is parsed under, and what is kept from its parse

Stack `lsp-parse-inputs`. Branch: `claude/night/lsp-parse-inputs`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** #685 and #1477 both edit SourceParse in parses.rs. #1250 decides when State::parse_buffer may serve a parse, and #1477 changes the outline handlers that read it. #686 pins the list of places that may start a parse, so it goes last, over the code the others leave.

**Watch out for:**

- sema-env-gaps, stage 12: changes the env that the single-file handlers resolve against. #1250 changes only when State::parse_buffer serves them a parse; don't edit those handlers. The fold half of #1250 can't land before that stage.
- lsp-confirmed-values, stage 10: rewrites CachedParses, validate_cached_fold and parses_for_project_watched. CachedParse and build_parses are separate; don't edit the first three.
- sema-env-gaps, stage 5: renames AssemblyEnv::default() in file_export_symbols with one sed command, which can be run again after a rebase.
- sema-inference-free-models, stages 9 and 19: new DefKinds change symbol_kind_for in handlers/mod.rs, beside file_export_symbols. Don't touch symbol_kind_for.
- Sema ticket #65 also lists handlers/mod.rs, and cst ticket #98 edits diagnostics.rs. Neither edits a function this stack does, as far as their tickets say.

## 1. Diagnostics and single-file answers are withheld where the SDK may define a name the file reads

Issue: [1250](https://github.com/WoofWare/borzoi/issues/1250). Size M. Value: wrong answer real code.

**Claim.** Under a Certain defines verdict, a name the SDK's own F# build can add or remove is not decided, unless it is already in the evaluated list; TRACE is never decided, because a target can remove it. The names are given by the rule the SDK's targets use: TRACE; DEBUG and RELEASE; $(Configuration) in upper case with `-` and `.` as `_`; the NET, NETCOREAPP, NETSTANDARD and NETFRAMEWORK families; the project's own TargetFrameworkIdentifier (dots removed) and TargetPlatformIdentifier, in upper case; and CSWINRT3_0. A family or identifier counts bare, with a version, and with a version and _OR_GREATER. Where one of those three properties is not trusted, only the implicit names and the evaluated list's own names (bar TRACE) are decided. For a file whose directives read an undecided name, everything that reads State::parse_buffer declines, and the syntactic diagnostics are replaced by the withheld notice. Every other name is decided as today. Not covered: the project fold, which goes on parsing under the evaluated list, and symbols written by a user's own target.

**First test.** In crates/lsp/tests/all/defines_verdict_handler_grid.rs, replace the bool in FILES with the class of name the file reads: implicit only, listed (FOO), a name nothing adds (BAR), or a name the SDK may add. Compute `expected` from the state and the class. NoProject answers every class; Certain answers all but the last; the other states answer only the first. Just adding a row isn't enough: `expected` is true for every file in the Certain state today, so it would pass. The new file is `let value = 1\n#if NET8_0_OR_GREATER\nlet b = 1\n#endif\nlet usage = value\n`. In the Certain state all six handlers answer today and must decline. The Certain project there has no Sdk, so nothing really adds the name to it, and declining is a safe over-decline. The wrong answer is on a net8.0 SDK project, where fsc is passed NET8_0_OR_GREATER (measured table in docs/sdk-implicit-defines-plan.md, not run again). Second test: in the same project, the syntactic diagnostics of a file with a syntax error inside that `#if` must be the withheld notice naming NET8_0_OR_GREATER; today the report is empty.

**Files.** `crates/lsp/src/workspace.rs`, `crates/lsp/src/server.rs`, `crates/lsp/src/pull.rs`, `crates/lsp/tests/all/defines_verdict_handler_grid.rs`, `crates/lsp/tests/all/ifdef_diagnostics_integration.rs`, `docs/sdk-implicit-defines-plan.md`

**Suites.** borzoi

**Note.** This is half of the issue: title the commit 'part of #1250' and don't close it. Leave the fold alone tonight. Refusing the fold sends every file of the project to the single-file handlers, which resolve against an empty env they read as complete (#1600), so files that are answered correctly today would get wrong answers. That half (ParseInputs::of, build_parses, FoldRefusal) waits for sema-env-gaps stage 12, and the commit must say so. Read the three properties with ParsedProject::property; PropertyRead::is_exact says whether one is trusted. Treat a value holding anything but ASCII letters, digits, `.`, `-` and `_` as untrusted. The rule was read from Microsoft.NET.Sdk.FSharpTargetsShim.targets and Microsoft.NET.Sdk.BeforeCommon.targets. Don't reuse TARGET_PLATFORM_DEFINE_PREFIXES from fsproj_msbuild_corpus_diff.rs: it lists seven platforms, and the targets accept any. The withheld notice blames DefineConstants for not being known exactly, which is untrue here, so it needs a second reason. pull.rs::diagnostic_result_id must key on the new decided set. Don't model the symbols: that is the plan's stages 3 to 6.

**What the first reader found on 1250.** A Certain DefineConstants list still becomes DecidedSymbols::Every, and the fold parses under {COMPILED} plus that list. The list's own doc says it leaves out DEBUG, TRACE and the NETx family, so a file reading `#if NET8_0_OR_GREATER` is parsed, folded and diagnosed from the branch fsc skips. Declining those names closes the wrong answer now; modelling them is a separate, much larger plan. Root cause: crates/lsp/src/workspace.rs::Workspace::file_symbols_for_project maps Verdict::Certain to DecidedSymbols::Every, and crates/lsp/src/semantic.rs::ParseInputs::of / build_parses use the Certain list with no check of which names each file's preprocessor asked about. This trades answers for correctness: a real project with one `#if DEBUG` or `#if NETSTANDARD2_0` file loses its whole-project fold until the symbols are modelled. Before merging, count how many corpus projects move with tools/ci/project-corpus-gate.sh, which needs .NET. The plan rejects flagging every SDK project; this declines only files that ask. The full fix is stages 3 to 6 of docs/sdk-implicit-defines-plan.md (XL, needs the oracle) and later re-admits the names. PR 288 is that plan's stage 1, a `defines` oracle op with a calibration test: worth lifting for the modelling work, not needed here. Things to watch: build_parses returns a cached file variant before it reads the parse, so the check must cover that hit path too; Preprocessed::queried_symbols already records the names; pull.rs keys results on the decided set; is_known_sdk_injected_define_constant in crates/msbuild/tests/all/fsproj_msbuild_corpus_diff.rs already spells out the name families. I did not establish whether the walk holds DEBUG or TRACE today; the corpus comparison accepts either. The stamps stream is also editing workspace.rs and semantic.rs.
- crates/lsp/src/workspace.rs:2342 `symbols.extend(defines.iter().cloned()); DecidedSymbols::Every`
- crates/lsp/src/workspace.rs:117-122 `Not claimed: the symbols the SDK's targets add at build time ... (#1250). Every,`
- crates/lsp/src/semantic.rs:2613-2614 `let mut symbols = implicit_symbols(false); symbols.extend(defines...)`
- crates/msbuild/src/lib.rs:1495-1498 `**Not** the symbols the SDK's targets add at build time`
- crates/msbuild/src/fsc.rs:1641-1651 the AddImplicitDefineConstants site is registered, but only for the assembly-name derivation
- docs/sdk-implicit-defines-plan.md:20 `#if DEBUG and #if NET8_0_OR_GREATER fold as false in every SDK project`

## 2. A panicked parse reports its directives at the file's own language version

Issue: [685](https://github.com/WoofWare/borzoi/issues/685). Size S. Value: wrong answer contrived.

**Claim.** For any text, file kind, symbol set and language version, a SourceParse whose parser panicked reports exactly the preprocessor errors, #line directives and queried symbols that a successful parse of the same inputs records in Parse::preprocessor. Its syntactic diagnostics are the preprocessor's alone, grouped by those directives.

**First test.** In crates/lsp/src/parses/tests.rs, which can build a SourceParse with `parse: None` directly: for each text, grammar, symbol set and version, compare its preprocessed() with SourceParse::new(same inputs).parse().unwrap().preprocessor. Smallest failing input: `let s = $$"""{`}"""` and a newline, at LanguageVersion::MIN, implementation file, no symbols. The fallback reports no error today, because it always lexes at preview; the real parse at 4.6 reports a lexer error at the backtick. Both answers were read from the lexer source, not run. The reference is our own lex at that version.

**Files.** `crates/lsp/src/parses.rs`, `crates/lsp/src/parses/tests.rs`, `docs/incremental-lsp-plan.md`

**Suites.** borzoi

**Note.** The fix is preprocess_at(&self.text, &self.symbols, self.lang) in SourceParse::preprocessed. Add the `$$"""` text to TEXTS so the version matters there, and assert syntactic_diagnostics on the panicked value too. The doc of Parse::preprocessor in crates/cst says the report never depends on the version, which is wrong; mention it in your last message, don't fix it here.

**What the first reader found on 685.** No test reaches the fallback, and reading it shows it is wrong. When the parser panicked, SourceParse::preprocessed calls preprocess, which always lexes as F# preview, while the parse's own report is lexed at the file's language version. Below F# 8 a `$$"""` string lexes differently, so the two reports can differ. Root cause: crates/lsp/src/parses.rs::SourceParse::preprocessed drops self.lang: it calls borzoi_cst::directives::preprocess (fixed at Preview) where it needs preprocess_at(&self.text, &self.symbols, self.lang). The existing TEXTS table already has a lexer error, an unclosed #if and a #line, so planting `drop #line` or `drop lexer errors` in the fallback is caught once the comparison exists. Add the `$$"""` text to TEXTS so the version axis matters there too.

Also assert syntactic_diagnostics on the panicked value.

Two cst comments are wrong for the same reason: Parse::preprocessor's doc (crates/cst/src/parser/mod.rs:248-254) says the report is never a function of Parse::lang, and token_table_reference.rs compares only with preprocess. Fixing them is optional and pulls in the cst suites, so leave them for a separate change or mention them in the pull request.
- crates/lsp/src/parses.rs:95: None => Cow::Owned(preprocess(&self.text, &self.symbols))
- crates/cst/src/directives/driver.rs:565: preprocess_at(source, symbols, LanguageVersion::Preview)
- crates/cst/src/directives/driver.rs:569: the lexer errors in active code can differ below F# 8.0
- crates/cst/src/parser/mod.rs:693: let lexed = lex_full_trivia_at(source, symbols, lang);
- crates/cst/src/tokens.rs:415: crate::directives::preprocess_at(source, symbols, lang) (the reference assertion uses the version)
- crates/cst/tests/all/token_table_reference.rs:275: let want = preprocess(src, &symbols); (compared at MIN and MAX, evidently with no source where the version matters)

## 3. A file's outline is computed once per parse

Issue: [1477](https://github.com/WoofWare/borzoi/issues/1477). Size M. Value: performance.

**Claim.** A file's outline (name, kind, range and lowercased search key for each listed export) is computed once per immutable parse and syntax-recovery reading, and workspace/symbol and documentSymbol both read it from there. This covers implementation files whose parse the memo remembers. A buffer that names no file is recomputed, as its parse is. Responses do not change.

**First test.** In crates/lsp/tests/all/handlers_workspace_symbol.rs, on the existing two_file_project() fixture. First add a counter of outlines computed, raised where file_export_symbols does its work. Search "" twice: the second search must compute 0 outlines, and today it computes 2. Then replace B's buffer with `module Other\n\nlet bar = 2` and search again: exactly 1 is computed, and `bar` is reported on line 2. This is a work count, so no reference tool is involved.

**Files.** `crates/lsp/src/handlers/mod.rs`, `crates/lsp/src/handlers/workspace_symbol.rs`, `crates/lsp/src/handlers/document_symbol.rs`, `crates/lsp/src/parses.rs`, `crates/lsp/src/semantic.rs`, `crates/lsp/src/semantic/file_folds.rs`, `crates/corpus-diff/tests/project_resolution.rs`, `crates/lsp/tests/all/handlers_workspace_symbol.rs`, `crates/lsp/tests/all/handlers_document_symbol.rs`

**Suites.** borzoi, borzoi-corpus-diff

**Note.** A natural home is a memo on SourceParse keyed by SyntaxRecovery (it is Eq, and documentSymbol passes a different one). ParsedItem has no handle to its SourceParse today. If you give it one, file_folds.rs and corpus-diff's tests build ParsedItem literals that need it; if you store it elsewhere, leave those two files alone. Don't cache the URI, because preferred_uri depends on which buffers are open. Hold the cached answer to a fresh one over an edit script that includes a non-ASCII name and one file linked into two projects under different defines.

**What the first reader found on 1477.** Both handlers still call file_export_symbols on every request. It resolves the file afresh against an empty env and builds a new LineIndex, and nothing keeps the result. An outline is a pure function of an immutable parse, so memoising it needs no cache-confirmation rule and #1784 does not absorb it. Root cause: crates/lsp/src/handlers/mod.rs::file_export_symbols recomputes the resolution, the line index and the names on each call, and no owner of the parse (parses.rs::SourceParse, or semantic.rs::CachedParse and ParsedItem) keeps the result. One natural home is a memo on SourceParse, keyed by the SyntaxRecovery it was computed under. SyntaxRecovery is Eq, documentSymbol passes without_inference() while the project path passes the item's own recovery, and I did not establish that exports ignore it. ProjectParses does not carry the SourceParse today, so ParsedItem or ProjectFile's neighbour in ParsedEntries needs a handle to it. ParsedItem is also built in file_folds.rs and in corpus-diff's tests; drop those two files from the change if the handle is stored elsewhere. build_parses' cache hit clones from CachedParse, so an unchanged file keeps its handle after another file is edited. Do not cache the URI: preferred_uri depends on which buffers are open. Hold the cached answer to a fresh file_export_symbols over an edit script, including a non-ASCII name and one file linked into two projects under different defines. Leave replacing the full resolve with a surface walk for later, as the issue says. The in-flight cache session also edits semantic.rs.
- crates/lsp/src/handlers/mod.rs:56 'pub fn file_export_symbols('
- crates/lsp/src/handlers/mod.rs 'let resolved = resolve_file(file, &ProjectItems::default(), &env, recovery); let lines = LineIndex::new(text);'
- crates/lsp/src/handlers/workspace_symbol.rs:220 'for (name, kind, range) in file_export_symbols(text, file, recovery)'
- crates/lsp/src/handlers/document_symbol.rs:45 'let exports = file_export_symbols(&text, &file, &recovery);'
- crates/lsp/src/parses.rs:8 'So the syntactic diagnostics, the project fold and the single-file handlers share one parse of a text, and a hit is never stale'

## 4. A new parse outside the memo fails a test

Issue: [686](https://github.com/WoofWare/borzoi/issues/686). Size M. Value: test gap.

**Claim.** In the non-test code of crates/lsp/src, every path (a `use` or an expression) that reaches a parsing function of borzoi_cst::parser, a function of crate::cst_panic_safe, or SourceParse::new sits in a function on a closed exemption list, each entry with a reason. A new one anywhere else, or a stale entry, fails a pure Rust test. Out of scope: lexer calls, and parses made inside borzoi-sema.

**First test.** New group parse_entry_points in crates/lsp/tests/all. Give the scanner planted source and require each to be reported: `pub fn handle(text: &str) { let _ = borzoi_cst::parser::parse(text); }`, `use borzoi_cst::parser::parse_with_options;`, `use borzoi_cst::parser as p; p::parse(..)`, a glob import, and a call inside a macro's arguments. No such check exists today, so all of them pass every gate. A second test runs the scanner over the real crates/lsp/src and expects exactly the exemption list.

**Files.** `crates/lsp/tests/all/parse_entry_points.rs`, `crates/lsp/tests/all/main.rs`, `crates/lsp/Cargo.toml`, `Cargo.lock`, `docs/incremental-lsp-plan.md`

**Suites.** borzoi

**Note.** Use a syn scan. syn is already a workspace dependency; add it as a dev-dependency (see the add-cargo-dependency skill). Make the rule positive: any mention of borzoi_cst::parser that isn't an allowed non-parsing name fails, and so does a glob or a rename. Don't match the bare name `parse`. Expected exemptions: cst_panic_safe.rs, SourceParse::new, the version gate in semantic.rs::build_parses, and grouped_diagnostics and parse_diagnostics in diagnostics.rs. Skip items under #[cfg(test)] and files reached only by a `#[cfg(test)] mod`.

**What the first reader found on 686.** Every production parse in crates/lsp/src goes through cst_panic_safe today, but only by convention: nothing in crates/lsp/clippy.toml or the test suite rejects a handler that calls borzoi_cst::parser directly. A clippy ban fits badly, because the in-crate test modules and about ten integration-test files call the parser, and allowing it there would also lift the spawn and file-system bans. Root cause: No product bug. The missing piece is a gate: crates/lsp/src/parses.rs::ParseMemo::parse is the only intended entry, but borzoi_cst::parser::{parse, parse_sig, parse_with_symbols, parse_sig_with_symbols, parse_with_options} and the pub functions of cst_panic_safe can be called from any handler, and ParseCounts counts memo lookups only. Use a syn scan. syn is already a workspace dependency (Cargo.toml:80) and used by cst, so it is vendored; add it as a dev-dependency of crates/lsp (see the add-cargo-dependency skill; Cargo.lock's borzoi entry changes). quote/proc-macro2 are needed only if macro arguments are scanned as tokens.

Make the rule positive: any mention of borzoi_cst::parser that is not one of the allowed non-parsing names (FileKind, Parse, ParseOptions, ParseDiagnostic, and so on) fails, and so does a glob or a rename. That avoids listing parser functions by hand. Do not match on the bare name `parse`: ParseMemo::parse and str::parse are everywhere.

Expected exemptions: cst_panic_safe.rs itself; SourceParse::new in parses.rs; the language-version shape gate in semantic.rs (about line 2850); grouped_diagnostics and parse_diagnostics in diagnostics.rs, which call SourceParse::new and are used only by tests and the corpus sweep.

Skip items under #[cfg(test)] and files reached only by `#[cfg(test)] mod tests;` (for example crates/lsp/src/parses/tests.rs, crates/lsp/src/semantic/commit_marker_tests.rs). In-crate tests that call the parser: xml_doc/source.rs, semantic/file_folds.rs, semantic.rs, handlers/semantic_tokens.rs, handlers/definition_availability.rs.

The scan reads only crates/lsp/src, so the lsp job's change filter is enough.
- crates/lsp/src/parses.rs:53: let parse = crate::cst_panic_safe::parse_kind_with_symbols(&text, symbols, lang, file_kind)
- crates/lsp/src/cst_panic_safe.rs:17: use borzoi_cst::parser::{FileKind, Parse, ParseOptions, parse_with_options}
- crates/lsp/src/semantic.rs:2850: parse_sig_with_symbols(&text, symbols, other_side) (the deliberate parse outside the memo)
- crates/lsp/clippy.toml: disallowed-methods has no borzoi_cst::parser entry
- docs/incremental-lsp-plan.md Stage 5 Departures: Not every parse goes through the memo
- crates/cst/tests/all/common/accessor_coverage.rs:163: syn::parse_file(&text) (existing syn scan that already covers crates/lsp/src)
