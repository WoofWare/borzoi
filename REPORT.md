# 2e, round 5: read F#'s declarations from its parser tables (tests only)

**Commit:** `6b50f91b0` on `claude/fsyacc-units-2e`, one commit on `origin/main` `9dddaa8f7`.
It's rebased, and its comments and message are rewritten in the wave-3 style.

## What it claims, and what it doesn't

`parser::fsyacc::units` reads the module-level declarations that F#'s parser tables build, from the engine's reductions.
It works from a table of the 48 productions that build a file's declarations (pars.fsy 1135 to 1492).
The tests compare those declarations with F#'s own tree, by kind, enclosing module and start.

It doesn't claim:
- module abbreviations, which it reads as a module holding one expression;
- where a declaration ends;
- actions that raise. F# drops a declaration there, and we keep it.

## Round 4's two findings, both fixed

- **The walker recursed over the tree.** It now keeps its own stack and only enters the 13 nonterminals of the family.
  - A new test runs 5,000 repeats of each recursive production on an ordinary test thread, and checks a count of declarations for each:
    - `open`, and `open … ;;`;
    - `#r`;
    - an expression with `;;`;
    - an error between `;;`;
    - `namespace`;
    - `;;` before an unfinished `let`.
  - With the old walker, the test overflows its stack (SIGABRT).
- **Raw `DO` with attributes.** The `Let` started at the attributes; now both declarations start at the `do`, because `mkDefnBindings` is given the binding's range for both.
  - A new test hands the engine terminals directly: `LBRACK_LESS IDENT GREATER_RBRACK DO LPAREN RPAREN EOF` gives `Attributes` and `Let` both at 3.
  - The same test covers the other row that no source reaches: `MODULE IDENT EQUALS IDENT DOT IDENT EOF` gives a nested module at 0, with its path's `Expr` at 3.
  - With the old code, this test fails.

## The figures (item 2), and a correction to the question

Of the 725 corpus files that F# rejects, we compare 724 (`libCodepage.fs` isn't UTF-8):
- 3 differ in their declarations;
- 3 more differ only in where one starts.

That's 0.83%, the same as before: the 160 or so pull requests since haven't moved it.

The question asked about *our parser* against the tables. These figures don't measure that. They compare **F#'s tables, replayed with no actions, against F#'s own tree**: they say how far the tables can stand in for F#, before anything grades our parser with them. Nothing on this branch measures our parser against the tables yet; that's the next stage's job.

Other figures:
- **Recovery grids:** 14,330 cells, all compared. None differs in its declarations. 106 differ only in a start, all with an unclosed `begin`, where F# starts at the body (#1419's shape).
- **Hostile-source sweep:** 21 texts listed, each differing only in a start. It's new this round, with its row in `boundaries.tsv`.

## The 6 files and their shapes (item 3)

| File | What F# does that the replay doesn't | Open issue |
|---|---|---|
| E_InvalidAbbrevName02.fs (`module MS.FS.Co.L = …List`) | The abbreviation's action raises on a dotted name (pars.fsy:1362). F# recovers elsewhere and drops it. | #2244 |
| E_IndexedPropertySetter01.fs (`with set x,y = ()`) | A get/set helper raises inside the member (ParseHelpers.fs, about lines 376 to 571), so F#'s recovery takes another path. | #2244 |
| E_AsModuleName.fsx (`module global`) | The parse keeps it, but F# drops it after the parser (`PostParseModuleImpl`, ParseAndCheckInputs.fs:139). | none found |
| E_orderingOfAccessibilityKeyword_let01.fs (`private let x1 = 42`) | Only the start differs: the action starts the `let` after the access (pars.fsy:1319). | none found |
| E_orderingOfAccessibilityKeyword_type01.fs (`private type Foo()`) | Only the start differs, as above (pars.fsy:1332). | none found |
| match01.fs (`match 3`) | Only the start differs: F# starts an unfinished `match` at its operand (pars.fsy:4298). | none found (#1417 is near, but about `begin`) |

Each shape on its own:
- **An action raises (#2244).** That issue says which of F#'s grammar rules report an error isn't modelled. This round's pinned cases are the same shape, and each differs as pinned:
  - a named module before a namespace;
  - `module rec M = A.B`;
  - `module A.B = C.D`.
- **A change F# makes after the parser.** I found no issue. It's one rule (`module global`, and the post-parse rewrites in general), and it's worth one.
- **The starts that actions choose.** I found no issue. The three cases are the access before `let` and `type`, and `match` at the end of a file. They are F#'s rules for where an action starts a declaration, and pars.fsy has them.

## What the fresh subagent found

It got the code, the issue and the claim, but not my reasoning. It found no `RULES` row that misreads its action (it checked all 48), and no panic or recursion on legal input.

**Fixed in this commit:**
- The commit message said F# rejects 724 files. F# rejects 725, and we compare 724.
- `docs/parser-recovery-oracle.md` named the wrong feature and left out the hostile manifest.
- One test doc claimed attributes before an unfinished `let` fall inside F#'s declaration. They don't: there it's a pair.

**Listed, not fixed:**
1. **`units` never declines** (the design's weak point, below). Some raises could be read off the tree: a named module before namespaces, and `rec`, dotted, attributed or access-qualified abbreviations. The subagent predicts that other raising actions outside the family will differ too. Examples: a type constraint such as `'T : foo`, and a `for` pattern binder such as `for (a, b) = 1 to 3`. I haven't run them.
2. **Coverage gaps:**
   - The corpus test skips F#'s 5,670 accepted files.
   - Nothing asserts that each row is reached by some compared run.
   - Nothing compares `module M = begin … end` bodies or `OBLOCKBEGIN error oblockend`.
3. **What `starts-later` proves.** Our end is the last terminal, often a layout token that takes the next declaration's span. So pairing could file a missing declaration as a start difference. The 1% gate counts both kinds, so the gate is sound, but "only a start" is the pairing's reading, not proven.
4. **What the pin misses:**
   - The pin covers the 48 family actions, but not the helpers that choose starts: `mkDefnBindings`, `mkSynExprDecl`, `rangeOfNonNilAttrs`.
   - Nothing checks that no production outside the family has a family nonterminal on its right-hand side. Today only `interaction`'s productions do.
5. **Small things:**
   - Rows are matched by right-hand-side names, where they could be matched by production number.
   - Nothing checks that `input.len()` matches the run's input.
   - A run whose top is neither `implementationFile` nor `_start` gives no units silently.
   - We don't count how many of the 724 are empty on both sides because the engine throws.
6. **Quadratic work in test code:** `compare`, and the walker's cloned scopes. A file of 50,000 `open` lines would be slow.

## Where the design is weakest

The replay runs no actions, but F#'s path through the tables depends on them wherever one raises. After a raise, F# pops to an error state and skips tokens, and the replay doesn't. So in exactly the broken files that recovery grading cares about, the units answer confidently, and only a comparison with F# shows them wrong. Today that's ≤1% of the corpus, and it's measured, not ruled out.

The fix I'd consider is a pinned table of the productions whose action, or a helper it calls, can raise. `units` would then decline on any run that reduces one of them. #2244 is the natural home. Its parked branch (`claude/parked-fsyacc-engine-port`) already classified 372 rules: 167 always raise, and 48 do unless a part of them was already an error. That turns "≤1% differ" into "exact where we answer".

## Checks

The full gate ran on `388857cee`. That commit differs from the pushed `6b50f91b0` only in the docs, one test comment and the commit message.

All of these pass:
- `cargo fmt --check`;
- workspace clippy `-D warnings`;
- featureless `cargo clippy -p borzoi-cst --lib -- -D warnings`;
- strict rustdoc for cst, with all features and featureless;
- `cargo test -p borzoi-cst --all-features`: 1,374 and 4,351 passed, plus the 17 doc tests;
- `tools/ci/corpus-sweeps.sh cst`;
- `tools/cst-grid-base.sh 9dddaa8f7`, in its own target folder;
- `cargo test -p borzoi-oracle-harness`, for the new `boundaries.tsv` row (run last round; the row is unchanged since).

After the last amendments, I reran `cargo fmt --check`, strict rustdoc for cst, and the changed test.

With the change undone, the long-run test overflows its stack, and the direct-terminal test fails.

The manifests moved:
- `fsyacc_units_hostile.txt`: the hostile alphabet on `main` has new rows (`#if` variants, an operator module, a late `#line`). So the texts drawn changed. Every line before and after is `starts-later`.
- `fsyacc_units.txt`: it gains the two count lines (`cells=14330`).

## Not checked

- The sema and lsp tests, and `project-corpus-gate.sh`. The change is test-only behind the `fsyacc-units` feature, so the server's answers can't move.
- The subagent's two predicted differences outside the family (the type constraint and the `for` binder): not run.

## Follow-ups worth an issue

- Decline on productions that raise (see #2244), and grade accepted files and row coverage.
- `module global` and the other post-parse rewrites (`PostParseModuleImpl`).
- Where actions start a declaration: after an access, and at an unfinished `match`'s operand.
