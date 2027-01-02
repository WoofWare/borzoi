# qualified-values: after Codex round 5

**Commit:** `fc90aaf2e` on `claude/references-miss-qualified-values`, one commit on `origin/main` `2142bee41`.
**This round** answers Codex round 5, which reviewed `96510f24a` (my `70b2b37ed`). Earlier reports are in this branch's history.

## The finding: the traced count

**The bug:** the single-file path searched, counted its results, and only then did the request turn the answer into a signature refusal. So the trace said 3 results where the client got an error.

**The fix:**
- **The single-file path** asks whether the signature refuses before the search. Its other refusals (no name, hover's reason, undecided defines, a possible label) still come first, so no refusal message changes, and a refused file isn't searched.
- **The project path** already asked before its scan; its early return now carries the refusal itself instead of an empty scan.
- **The request span** records its `result_count` from the answer the client gets, so a refusal counts 0 wherever it's decided.

**Every refusal comes before the count.** I went through the handler:
- no text, undecided defines, parse failures, no name, hover's reason, deferred targets and possible labels all return before any search;
- the signature refusals now do too;
- the one count left, the request span's, is taken from the final answer.

**The test:** `the_traced_result_count_is_what_the_client_gets` asks at every byte of:
- a project with a signature, a label, an unbound name and lists;
- the same files beside a project whose Compile set is uncertain;
- a file whose `#if` the project may or may not define;
- no buffer.

For every answer, the request span's `result_count` must be the number of locations the client got, and the refusals seen must be all of: no name, no text, possible label, signature not known, hover's reason, through a signature, undecided defines, plus lists. `NotAnalysed` isn't reached: it needs a file the parser gives nothing for.

**Mutations:**
- with the count taken the old way and the single-file check left after the search, the test fails;
- with only the count taken the old way, it passes, because every refusal now comes before the count anyway. Counting from the final answer is a second guarantee, not the fix.

**Nothing else moved:** no manifest, no census.

## Where the others stand

Unchanged.
- **2483:** `6fba83ceb`, on round-3 qualified-values, unchecked there.
- **1474-own-file:** `ec4badffa`, needing a rebase, with no report.

## The issue text

It's in the round-4 report, which is in this branch's history, as you're filing it.

## PR text

**Give no references list for what a file with a signature exports (#2208)**

**The price, on the test projects: of 1,602 lists, 178 wrong ones are now refused, and 89 right ones with them.**
- **The wrong ones** include 100 in WoofWare.Incremental that left out every use in a later file, some answering `[]` for a value that is used.
- **The right ones** are of files with a signature whose signature spells the name, and whose uses the search happened to reach.
- **Also refused:** a file the project's analysis doesn't serve, where a candidate project's Compile set is uncertain, as whether a signature pairs with it isn't known.

**The bug.** A later file names what a signature file declares through the signature, and F# records those uses against the signature's declaration. The search from the implementation's declaration doesn't follow them. With `Q.fsi` (`val height : int -> int`), `Q.fs` and `U.fs` (`Q.height 3`), find-references at `Q.fs`'s `height` answered an empty list.

**The fix.** Find-references now refuses, with `ThroughSignature { signature }`, a target declared in a signature file, or in an implementation file that a signature pairs with. It keeps the list only where the signature file's text doesn't spell the target's name. Another file can't name what the signature doesn't spell.
- **What counts as spelled:** the name as a whole word, backticks off. A name that isn't a plain identifier counts, and so does one that begins `op_`.
- **How it's decided:** by the key the whole project uses, before the project is scanned.
- **Whether a signature may name the target** is a value of three cases: through this signature, through none, not known. "Not known" refuses, with `SignatureNotKnown`.
- **A file answered alone** gives no list if it's a signature (known from its name), if the folds pair it with one, or if any candidate project's Compile set is uncertain.
- **What keeps its list:** a referenced assembly's symbol.
- **Still not covered:** a target of a file with no signature that a later signature names, filed as #ISSUE.

**Tests.**
- **`references_through_signature`** holds each kind of thing a signature can declare to a refusal or exactly FCS's list.
  - **Where it asks:** at every spelling of the name and every place F# records the symbol, in the `.fsi`, the `.fs` and a later file.
  - **The kinds:** a value, a function, a type, a union case, a field, an exception, an active pattern, a nested module, a member, a static member and an operator declared by its compiled name, plus a local.
  - **FCS's side:** its list is the uses F# calls the same as the symbol at that place (`fcs-dump symbol-numbers-check`'s `SameAs`).
- **A unit test** asks at every byte of projects that give every refusal the handler reaches, and lists. The traced result count must be what the client got.
- **Handler tests:**
  - the smallest project;
  - files the project's analysis doesn't serve, including two projects side by side in both orders.
- **Also:** both refusal censuses name the new reasons.

**On the corpus.** This sits on the whole-list check. 0 divergences. Of 1,602 lists:
- 1,219 are F#'s;
- 95 still differ (69 only where the resolver declined);
- 267 are refused through a signature;
- 21 aren't compared.

🤖 Generated with [Claude Code](https://claude.com/claude-code)

https://claude.ai/code/session_01PDQgwLtepS6KME4RYrKxuT

## Checks

All on `2142bee41`. main has since moved to `500201656` (#2615). The branch merges into it without conflict, but I haven't checked it there. As you asked, I ran only what this change needs:
- **Corpus gate:** 0 divergences. The regenerated manifest is identical to the committed one.
- **Clean:** fmt, workspace clippy with `-D warnings`, and doc (`-D warnings --document-private-items`) on borzoi.
- **`cargo test -p borzoi`:** 1,292 + 857 + 6 + 3 passed.
- **`--test all -- --include-ignored references`:** 54 passed.
- **Not rerun:** the corpus-diff tests and the sweeps. Nothing this round touches feeds them, and answers and messages are unchanged.

I didn't run codex.
