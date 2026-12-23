# Find-references says why when it can't identify the symbol

Stack `lsp-references-reason`. Branch: `claude/night/lsp-references-reason`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**This stack starts somewhere else.** Run `git ls-remote origin 'refs/heads/claude/night/sema-unread-references*'`. If that branch has a commit for issue 1601, whether done or skipped, start yours from its tip. Otherwise use the common base, as the brief describes.

**Why these belong together.** Find-references already takes its target from the same place as hover and go-to-definition (#1527). Three faults are left:

- **A decline looks like "unused".** The handler answers `[]` when the name is deferred, unrecorded or in a file it can't parse, and `null` when the document isn't open.
- **It drops real uses.** In `let f b = b` then `f (x = 1)`, hover describes that `x`, but find-references leaves it out. The resolver already leaves real argument labels unrecorded, so this filter only removes correct uses.
- **`[]` can be false for a known symbol.** This happens when a use is undecided, as in `not (limit = 2)`. It also happens when only one file was searched: a project that doesn't evaluate, a file in no project, or a signature file.

After this plan the handler returns a list or a typed reason, and the server sends the reason as `RequestFailed` (-32803), in hover's words where hover explains the name. `[]` is given only when the project's files were searched and every name spelled like the target got an answer.

All seven of the reviewer's points hold in the code. The plan goes from eleven stages to nine, and no longer waits for sema-unread-references. The first four stages don't depend on that stack. Stage 6 is the first point worth landing. I ran no builds or tests; answers from the F# compiler service (FCS) come from its source, a source comment or an issue.

**Watch out for:**

- Issue 938 stays open: it also covers hosts with no home directory. The other Windows issues are already closed.
- In flight: Nothing. When the session starts, look at claude/night/sema-unread-references on origin. If it holds that stack's stage 7 (#1601), done or recorded as skipped, branch from its tip. If not, branch from the common base 6d7b573a1. Don't wait for it and don't rebase later tonight. At 23:36 GMT on 22 December the branch wasn't on origin. Stages 1 to 4 and 9 are the same from either base. Stages 5 and 6 say what differs if #1601's commit isn't there.
- In flight: sema-unread-references, running now, also edits `project_references`, `single_file_references`, handlers_references.rs, project_file_answers.rs and hover's `single_file_unavailable`. If this stack starts from the common base, expect to merge those by hand. The rule to keep: once #1601 is in, the single-file fallback for a file the folds serve goes, and the reason is the project's.
- In flight: lsp-hover-reasons (#1723, #1598, #1612), running now: edits the reason enum, `in_env`, `sentence` and probably `explain` in definition_availability.rs, and probably `project_hover` and `project_unavailable` in hover.rs. Stage 5 stays out of those. Its #1476 test calls `references::handle`, whose type stage 5 changes, so whichever lands second fixes that line.
- In flight: sema-signature-files, stage 6 (H1), running now: changes hover's `handle_watched` and `project_hover`, and deletes `serves_implementation`. This plan edits only `single_file_unavailable` in that file.
- In flight: sema-qualifiers, running now: renames a Resolution variant in references.rs, adds targets to references_served_target_exhaustive, and changes EXPECTED_DECLINED in handlers_references_diff. When both have landed, `Library`, `add` and `pair` may be answered, so read those lists again.
- In flight: sema-enums-and-labels, running now: gives record labels an answer, so stage 4 must not use one as its example of an unanswered name.
- In flight: tooling-corpusdiff-grading (#1523), running now: edits `symbol_id` and the location check in `grade_references`, a few lines below stage 7's edit.
- In flight: lsp-parse-inputs (#1250), running now: rewrites the file table and the expected answers in defines_verdict_handler_grid.rs, where stage 5 changes one line of `answers`. It also widens which files have undecided `#if` symbols, which stage 7's sentence allows for.
- In flight: lsp-session-tests (#743, #745), running now: edits dispatch_coalescing.rs and the trace helper that references.rs's unit tests use.
- In flight: lsp-served-build, lsp-confirmed-values and lsp-parse-inputs all edit server.rs, in other functions than `references_response`. Several stacks add a line to tests/all/main.rs and boundaries.tsv: one-line conflicts.
- Risk: Nothing was compiled or run. Stage 2 is the first check of the FCS answers behind stages 3 and 8.
- Risk: All seven of the reviewer's points hold in the code. I took a narrower fix in three places, given in the next three items.
- Risk: Single-file mode: the reviewer would still answer `[]` for a local that isn't a type. Stage 8 refuses every empty list there, which needs no test for which locals are types. The cost is an error instead of a correct `[]` for an unused local in a script or a file in no project.
- Risk: The two-byte name between operators: the reviewer would add a fixture to FIXTURES. Stage 8 uses a test of its own, so the table shared with hover_served_exhaustive.rs, which lsp-hover-reasons edits tonight, stays as it is.
- Risk: Order: the reviewer would put the README stage first. It stays last, as asked, but depends on nothing and has a time by which to do it.
- Risk: Cut to shorten the stack: the #1584 stage, the separate stage for the whole-project differential (now part of stage 7), the `viaOpen` row, hover's reason inside the undecided-use error, and the handler assertion that could have ended a session.
- Risk: Your ruling covers a symbol that can't be identified. I read that as including whitespace, an unopened document and a file whose `#if` symbols are unknown, where hover says nothing. An editor will then show a message when someone asks for references on whitespace. Stage 7 is separate, but stage 8 builds on it.
- Risk: Stage 8 refuses more than it must. Any unresolved member, field or signature-file name that shares the target's spelling is enough to refuse, so common names will rarely get `[]`. A decline is always correct, but count how often it happens on the corpus before it lands.
- Risk: An active-pattern case is refused because its name in the definition and its uses are separate symbols, in FCS as here. `[]` there would agree with FCS and still read as unused.
- Risk: sema-unread-references stage 3 makes false empty lists more common in projects that were never restored, because a use after an `open` now declines. If it lands without stage 8, find-references will call used names unused more often than today.
- Risk: The error message carries hover's Markdown (backticks, and a note in underscores). A client that shows plain text will show those characters.
- Risk: Stage 5 gets the reason by removing the heading from `explain()`. That avoids a conflict with lsp-hover-reasons, but it is the wrong way round. After both land, build the reason first and add the heading in hover.
- Risk: The whole-project gate can't run tonight, so the claim that project_corpus.txt doesn't move in stages 1, 3, 6, 7 and 8 is unconfirmed. Run it before any of them lands.
- Risk: Nine stages may still not fit in one night, since most run the full `borzoi` suite (17 to 35 minutes). Every stage leaves the tests passing, and stage 6 is the first stop that delivers the ruling.

**Order.** The stages are in the order they must be done. You may not reach the end; every stage leaves its crates' tests passing, so stopping early is fine.

## 1. The harnesses that read server answers take a references RequestFailed as a decline

Stage 1-harnesses-read-a-refusal of the plan for issue [1474](https://github.com/WoofWare/borzoi/issues/1474). Size M; tests only, pinning what we answer today.

**Claim.** Four harnesses fail today on any protocol error: dispatch_coalescing, path_equal_buffers, walk_stack_bound and corpus-diff's handler differential. Each now takes error code RequestFailed (-32803), from textDocument/references only, as a decline. Every other code and every other method still fails them.

**First test.** Pure Rust, in handler_diff.rs's `mod tests`: a function from handler and error to outcome gives Declined for references with -32803. It gives a divergence for references with InternalError, and for hover with -32803. Today every error is a divergence. For the three LSP groups, make a temporary server change that answers every empty references list with RequestFailed and see them pass, then with InternalError and see each fail. Restore from a copy, and check by grep that the change went in and came out.

**Done when.** The unit test passes, both temporary changes behaved as described, and no product file changed. project_corpus.txt can't move, because the server sends no such error yet. Three other callers need no edit: incremental_state_machine already compares errors, observed_counts reads an error as null, and handlers_qualifier_cursors calls `unwrap_or_default`, which also works on a Result. tooling-corpusdiff-grading (#1523) edits `symbol_id` and the middle of `grade_references` tonight, so leave both alone.

**Files.** `crates/lsp/tests/all/dispatch_coalescing.rs (both checks of `code` against the request's fate, and the two comparisons with the sequential session, which skip errors today: compare code and message)`, `crates/lsp/tests/all/path_equal_buffers.rs (`ask`, and the `is_null` tests in `check`: a refusal of the later buffer counts as null does today)`, `crates/lsp/tests/all/walk_stack_bound.rs (`Client::request`)`, `crates/corpus-diff/src/lsp_client.rs (`Answer`'s error becomes a struct of code and message with a Display)`, `crates/corpus-diff/src/handler_diff.rs (the `Err` arm of `run_copy`, the `Declined` docs, and the refusal's text stored in `answers`, so the perturbed run compares it)`

**Suites.** borzoi, borzoi-corpus-diff

## 2. Hold an empty references answer to FCS

Stage 2-false-empties of the plan for issue [1474](https://github.com/WoofWare/borzoi/issues/1474). Size S; tests only, pinning what we answer today.

**Claim.** In the handlers_references_diff fixture, every target is also asked with the declaration left out. The targets answered with an empty list while FCS reports another use are pinned exactly, in a list named FALSE_EMPTY.

**First test.** handlers_references_diff, which needs fcs-dump. Add a third Compile item, Unused.fs, so the line numbers in EXPECTED_DECLINED for the other two files don't move: `module Unused` / `let check b = b` / `let viaFilter = 1` / `let viaCallee = 2` / `let unused = 3` / `let a = check (viaFilter = 1)` / `let b = not (viaCallee = 2)`. We answer `[]` today for viaFilter, viaCallee and `unused`. FCS should report one use of each of the first two and none of `unused`. I inferred that from the docs of `callee_kind` in crates/sema/src/resolve/exprs.rs, which say FCS reads `x = y` as an equality when the callee is a function.

**Done when.** FALSE_EMPTY holds exactly five targets, each with its cause in a comment: `add` and `pair` (their only use is a qualified path we decline), `Library` (a module, not recorded), viaFilter (dropped by the label filter) and viaCallee (`not` isn't known to be a function). `unused` isn't in it. New EXPECTED_DECLINED lines are all in Unused.fs. Stop and correct stages 3 and 8 only if FCS reports no use of viaFilter or viaCallee, or reports one of `unused`. Any other surprise is pinned and explained. The fixture has no `open` before a use of the file's own names, so the list is the same with or without sema-unread-references. If .NET isn't available, say in the commit message that the list is unconfirmed.

**Files.** `crates/lsp/tests/all/handlers_references_diff.rs`

**Suites.** borzoi

## 3. Find-references lists the left of an equality argument wherever the resolver resolved it

Stage 3-label-filter-goes of the plan for issue [1474](https://github.com/WoofWare/borzoi/issues/1474). Size M; changes behaviour.

**Claim.** For a call argument shaped `name = value`, find-references treats `name` as the resolver does. If the resolver recorded a symbol there, that position is a use and a cursor on it is answered. If it recorded nothing, because the callee may be a method, the position is still left out. The resolver records one only where `callee_kind` proves that the callee is a function, or a union case with no field of that name.

**First test.** handlers_references.rs, pure Rust, a file in no project: `let f b = b` / `let x = 1` / `let r = f (x = 1)`. From `x`'s binder with the declaration left out we answer `[]` today, and also `[]` from the `x` in the argument, where hover describes `x`. FCS reports a use there (inferred as in stage 2, whose viaFilter row checks it). Expect one location from the binder, and the same symbol from the argument.

**Done when.** viaFilter leaves FALSE_EMPTY. The existing label tests keep their assertions, because their callees aren't proven functions. No project_corpus.txt line should move: it has no references row that declines where the comparator served. Say in the commit that the gate wasn't run.

**Files.** `crates/lsp/src/handlers/references.rs`, `crates/lsp/tests/all/handlers_references.rs`, `crates/lsp/tests/all/handlers_references_diff.rs`, `crates/lsp/tests/all/references_served_target_exhaustive.rs (only its docs, which name the filter as the one exception; add no fixture)`

**Deletes.**

- ambiguous_argument_label_ranges, is_query_join_on_wrapper, collect_ambiguous_argument_labels and ambiguous_argument_label
- their three call sites, and the module docs about labels

**Suites.** borzoi

## 4. Pin what find-references answers beside what hover says

Stage 4-wire-table of the plan for issue [1474](https://github.com/WoofWare/borzoi/issues/1474). Size M; tests only, pinning what we answer today.

**Claim.** A closed table of small files, each in seven situations, pins what the server sends for textDocument/references beside what hover says at the same cursor, at every cursor byte and in both declaration modes. The situations: a file in no project; a file in a project with no .NET root; one in a project that doesn't evaluate; a signature file in a project; undecided `#if` symbols (copy the `Evaluation` project from defines_verdict_handler_grid.rs); a document that isn't open; a buffer shadowed by a path-equal one. Hover's class is one of: describes a symbol, shows only an expression's type, explains, silent. References' class is one of: null, [], list, refused with hover's reason, refused otherwise. Lines name the relation and never quote hover's sentence, because two stacks reword those sentences tonight.

**First test.** New group references_refusals, sent through `handle_request` as path_equal_buffers::respond does. Pure Rust. Smallest row: a file in no project holding `let e = "h".Length`, cursor on `Length`, declaration included. We answer `[]` today, and hover says it recorded no resolution there. FCS binds String.Length and has a use under the cursor, so `[]` is false. The implementation text also needs an unused public value, a used one, the unbound name `nowhere`, `System.Console.WriteLine`, `C.M(used = 2)` with `C` undeclared, and `let c = 1+nowhere`. In the last, the byte between `1` and `+` is served the operator's deferral while hover shows the literal's type. The signature text is `module Sig` / `type Inner = int`. Use no `open`, record label or module qualifier: other stacks change those answers tonight.

**Done when.** The manifest is checked in and no product file changed. It holds at least one `[]` row for each of: a deferral, an unrecorded identifier, whitespace, undecided `#if` symbols, a byte where hover shows only a type, an unused public value in the project that doesn't evaluate, and `Inner` in the signature file, the last two with the declaration left out. The unopened and shadowed rows read `null`. Tell a type-only hover from a described symbol by the code span after its dash; the texts hold no backticks. Build workspaces with common::workspace and an explicit SdkDiscoveryEnv, never the host's, so the file is the same on every machine.

**Files.** `crates/lsp/tests/all/references_refusals.rs (new)`, `crates/lsp/tests/all/main.rs`, `crates/lsp/tests/manifests/references_refusals.txt (new)`, `crates/oracle-harness/src/hostile/boundaries.tsv (a not-applicable row: a closed table of files and situations)`

**Suites.** borzoi

## 5. The references handler returns why it has no list

Stage 5-typed-reason of the plan for issue [1474](https://github.com/WoofWare/borzoi/issues/1474). Size M; no change in behaviour: manifests stay byte-identical.

**Claim.** `references::handle` and `handle_watched` return `Result<Vec<Location>, UsesUnknown>` in place of `Option<Vec<Location>>`. UsesUnknown is a closed enum: Symbol(DefinitionUnavailable), NoName, NoText, UndecidedDefines and NotAnalysed. The server still sends exactly what it sends today: NoText as null, every other reason as `[]`. Where hover explains a cursor, the Symbol reason renders to hover's explanation without its heading.

**First test.** handlers_references.rs: `let _ = nowhere` in no project, cursor on `nowhere`. The handler must return Symbol; today it returns Some([]), so the test doesn't compile. Then two properties. Over FIXTURES, at every byte not served a symbol, the reason is what `classify` gives there over the same fold, or NoName where it gives none. Over stage 4's table, wherever hover explains, the reason's text equals the rest of hover's. Our own hover and classifier are the reference.

**Done when.** references_refusals.txt is byte-identical and both properties hold. Rules for the edit: `project_references` returns an answer, a reason, or `not served` with the Analysis hover would use (Signature for a signature item, SingleFile otherwise). In a file the project's folds serve, the reason is `classify(..., Analysis::Project)?.in_env(shortfall)` over the fold the answer read. NotAnalysed covers a file the parser fails on. If your base holds #1601's commit, the exit where inference is unavailable answers nothing, and its reason is NotAnalysed too. If it doesn't, leave that exit alone, and keep the single-file fallback where the folds recorded nothing. When that fallback finds no symbol either, give the project's reason, as hover does. The two properties then skip the cursors where it still gives a list, and count them. Don't edit explain, in_env, the reason enum, project_hover, project_unavailable, hover's handle_watched or serves_implementation: other stacks edit those tonight. Don't rely on DefinitionUnavailable being Copy, because #1598 adds a file name to it. Keep the telemetry fields as they are.

**Files.** `crates/lsp/src/handlers/references.rs (and its telemetry unit tests)`, `crates/lsp/src/handlers/hover.rs (only: split `single_file_unavailable` into a function returning the reason and its range, and a wrapper that makes the hover)`, `crates/lsp/src/handlers/definition_availability.rs (only: a method, in an impl block of its own just above the tests, that returns `explain()` without its heading)`, `crates/lsp/src/server.rs (the References arm and `references_response`)`, `crates/lsp/tests/all/handlers_references.rs`, `crates/lsp/tests/all/references_refusals.rs`, `crates/lsp/tests/all/references_served_target_exhaustive.rs`, `crates/lsp/tests/all/handlers_references_diff.rs`, `crates/lsp/tests/all/handlers_references_corpus_diff.rs`, `crates/lsp/tests/all/defines_verdict_handler_grid.rs (one line in `answers`)`, `crates/lsp/tests/all/project_file_answers.rs (only if your base holds sema-unread-references stage 7)`

**Deletes.**

- the claim in references.rs's docs that the spec forbids an error

**Suites.** borzoi

## 6. Find-references answers an error with hover's reason for a name it can't identify

Stage 6-refuse-with-hovers-reason of the plan for issue [1474](https://github.com/WoofWare/borzoi/issues/1474). Size S; changes behaviour.

**Claim.** At every cursor where hover's classifier gives a reason (a deferred, unresolved or unrecorded identifier, in a project file, a file alone or a signature file), textDocument/references answers the error RequestFailed (-32803). The message is `Find-references can't tell which symbol this is, so it doesn't know its uses. This doesn't mean it has none.`, a blank line, then the classifier's reason and note. All other answers are as before. If #1601's commit isn't in your base, one exception stays: a cursor in a project's implementation file where the folds recorded nothing and the single-file analysis still gives an answer.

**First test.** references_refusals, pure Rust: `let e = "h".Length` in no project, cursor on `Length`. Today the response is `[]`. FCS has String.Length with a use right there. Expect error -32803 whose message ends with whatever hover explains at that cursor. Don't name the reason in the test: today it is the `recorded no resolution` one, not the qualified-access one.

**Done when.** The manifest lines that move are exactly the `[]` lines where the classifier gives a reason: every one beside `explains`, and those beside `shows only a type` where a deferral is served, such as the byte between `1` and `+` in `1+nowhere`. In code, check the message against hover where hover explains, and against `classify` where it shows only a type. The four harnesses of stage 1 pass unchanged. This is the first point worth landing: title the commit `part of #1474`.

**Files.** `crates/lsp/src/server.rs (`references_response` and its unit test)`, `crates/lsp/src/handlers/references.rs (the message and the module docs)`, `crates/lsp/tests/all/lsp_integration.rs (the unresolvable-cursor test expects `[]` today; its typed `request` panics on an error, so add one that returns it)`, `crates/lsp/tests/all/handlers_references_diff.rs (`Library` leaves FALSE_EMPTY, which counts only empty lists)`, `crates/lsp/tests/all/references_refusals.rs`, `crates/lsp/tests/manifests/references_refusals.txt`

**Suites.** borzoi, borzoi-corpus-diff

## 7. Find-references never answers null, and gives a list only for a symbol it identified

Stage 7-refuse-everywhere-else of the plan for issue [1474](https://github.com/WoofWare/borzoi/issues/1474). Size M; changes behaviour.

**Claim.** Where no symbol is identified and the classifier gives no reason, the answer is the same error code with one sentence of its own. NoName: `There is no identifier at this position, and the analyzer recorded no symbol here.` NoText: the document isn't open, or one opened earlier names the same file with different text. UndecidedDefines: the file's `#if` directives read a symbol the build may or may not define, so the analyzer doesn't know which code is compiled. NotAnalysed: the analyzer couldn't analyse this file. After this no references answer is null, and a list asked for with the declaration is never empty. Whether an empty list is true is stage 8's claim.

**First test.** references_refusals, pure Rust: `let x = 1`, cursor at column 3, the space after `let`. Today `[]`; expect the NoName error. Don't use column 5, the space before `=`: a name's range includes its end, so that cursor is served `x` and must keep its list. Second row: a URI the client never opened. Today null; expect the NoText error. No reference tool is involved: FCS has no symbol at either. In handler_diff.rs's `mod tests`, `grade_references` on `[]` returns Err; today it returns Declined.

**Done when.** No row reads null. references_served_target_exhaustive already asserts that a list with the declaration holds the cursor's own range; add no assertion to the handler. path_equal_buffers passes with the shadowed buffer refused. The NoName sentence must be true on an operator, which FCS counts as a name, so don't write `there is no name here`. The corpus differential always asks with the declaration, so there an empty list or null is now a wrong answer. No project_corpus.txt line should move, but the gate isn't run tonight: say so, and run tools/ci/project-corpus-gate.sh before this lands. If #1523 lands first, keep its signature check and change only the empty case. Title the commit `part of #1474`.

**Files.** `crates/lsp/src/server.rs`, `crates/lsp/src/handlers/references.rs`, `crates/lsp/tests/all/handlers_references.rs`, `crates/lsp/tests/all/references_refusals.rs`, `crates/lsp/tests/manifests/references_refusals.txt`, `crates/corpus-diff/src/handler_diff.rs (the first check in `grade_references`, the `Declined` docs, and the module docs under `What must hold`)`

**Deletes.**

- the null answer, and the test missing_buffer_returns_none

**Suites.** borzoi, borzoi-corpus-diff

## 8. An empty list means that the project was searched and no name was left undecided

Stage 8-empty-only-when-searched of the plan for issue [1474](https://github.com/WoofWare/borzoi/issues/1474). Size M; changes behaviour.

**Claim.** `[]` is given only for a target in a file its project's folds serve, and only if every identifier token spelled like the target, in every file that could use it, was given an answer. Otherwise the answer is the error, with one of two new reasons:
- OneFileSearched: the file was analysed alone (in no project, in a project that doesn't evaluate, a signature file). An empty list there is always this error, for a local too.
- UndecidedUse: names the file and line of the first undecided token.

The files are the cursor's file for a local that isn't a type, and every Compile item otherwise. A token was given an answer if a served record that isn't a deferral ends where the token ends. Compare spellings without backticks; for a type whose name ends in `Attribute`, also try the name without that ending. If the declared range isn't a single identifier, or the target is an active-pattern case, refuse. Not claimed: other projects (#175), code in an inactive `#if` branch, and lists that hold anything.

**First test.** handlers_references.rs, pure Rust, declaration left out, cursor on the binder. (1) A plain `<Project>` that folds, holding `let limit = 2` / `let r = not (limit = 2)`. Today `[]`, because `not` is unknown there and the resolver leaves `limit` unrecorded in case it is an argument label. FCS reports a use at line 2 (inferred, and checked by stage 2's viaCallee row). Expect UndecidedUse at line 2. (2) `let limit = 2` in a project with a missing import. Today `[]`, though a later file could use it. Expect OneFileSearched. (3) `module Sig` / `type Inner = int` in a project's .fsi, cursor on `Inner`: the same. Control: `let limit = 2` alone in the plain `<Project>` still answers `[]`.

**Done when.** FALSE_EMPTY is empty (`add`, `pair` and viaCallee are refused) and `unused` still answers `[]`, so the check doesn't refuse everything. A separate test in handlers_references.rs, not a new FIXTURES entry, holds `let π = 10` / `let c = 1+π+1`: no cursor is served that use, so the binder's empty list is refused. In references_served_target_exhaustive, a refusal with the declaration left out is allowed only where the expected list is empty, and the table reaches both `[]` and a refusal. The scan runs only when the list is empty and reads no inference the request hadn't read already. Mutation checks: treat every token as answered and see viaCallee fail; let a single-file empty list through and see case 2 fail. Name in your last message what #1474 needs before it is closed (see absorbs).

**Files.** `crates/lsp/src/handlers/references.rs`, `crates/lsp/tests/all/handlers_references.rs`, `crates/lsp/tests/all/handlers_references_diff.rs`, `crates/lsp/tests/all/references_served_target_exhaustive.rs`, `crates/lsp/tests/all/references_refusals.rs`, `crates/lsp/tests/manifests/references_refusals.txt`

**Deletes.**

- the FALSE_EMPTY list, replaced by an assertion that there is none

**Settles.** [1474](https://github.com/WoofWare/borzoi/issues/1474)

**Suites.** borzoi

## 9. README says that Windows isn't supported

Stage 9-readme-windows of the plan for issue [1474](https://github.com/WoofWare/borzoi/issues/1474). Size S; no change in behaviour: manifests stay byte-identical.

**Claim.** README.md's Status section says which systems Borzoi runs on. Suggested text: `Borzoi runs on macOS and Linux. Windows isn't supported: the helper that asks .NET which SDK a project uses works only on Unix, so there a project that names an SDK gets no answer that needs a package, a framework or another file. Nothing is tested on Windows.`

**First test.** None: documentation only. The facts are in the code: `ask_hostfxr` in crates/lsp/src/sdk_host.rs returns an error on any system that isn't Unix, and every CI job runs on Ubuntu. AGENTS.md gives macOS as the developer machine.

**Done when.** The paragraph is in README.md and no other file changes. Leave the `cfg(windows)` and `cfg(not(unix))` code alone. List the six Windows issues in the last message so the maintainer can close them; don't close them. It depends on nothing: if it is 06:30 GMT and you haven't reached it, do it next.

**Files.** `README.md`

**Settles.** [938](https://github.com/WoofWare/borzoi/issues/938), [1026](https://github.com/WoofWare/borzoi/issues/1026), [1225](https://github.com/WoofWare/borzoi/issues/1225), [1305](https://github.com/WoofWare/borzoi/issues/1305), [1539](https://github.com/WoofWare/borzoi/issues/1539), [1730](https://github.com/WoofWare/borzoi/issues/1730)

**Suites.** 
