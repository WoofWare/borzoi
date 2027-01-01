# qualified-values: after Codex round 3

**Commit:** `559e3904e` on `claude/references-miss-qualified-values`, one commit on `origin/main` `0bd00bcdc`.
**This round** answers Codex round 3, which reviewed `c11b15f1b` (my `38b07e3b6`). The round-3 report is in this branch's history.

## A question for you first

**A subagent given only the code and the issue broke the change, outside what round 3 asked about.** It confirmed four projects where find-references gives a list missing a use inside a `.fsi`. In each, the target is declared in an earlier file that has no signature of its own:

1. `type Tee` in `P.fs`, and a later `Q.fsi` has `val f : P.Tee -> int`. The list at `Tee` leaves out `Q.fsi`'s `P.Tee`.
2. `[<Literal>] let Msg` in `P.fs`, used in a later signature's attribute `[<System.Obsolete(P.Msg)>]`.
3. An enum case `E.Alpha` in `P.fs`, used in a later signature's attribute argument.
4. `type Num = int` in `P.fs`, and `val f : P.Num -> int` in a later `Q.fsi`.

- **Why:** the scan never reads a `.fsi`, because a signature is inert in the folds. This commit refuses only a target whose own file has a signature.
- **It's old:** the gap predates this change. It's the "misses uses in signature files" part of the 95 lists that still differ (11 miss only those, 15 miss those and places the resolver declined).
- **The subagent's view of the approach:** the spelled-name test is sound for what it covers. It found no hole in `op_` names, the three-case type, the `.fsi`-first check, pairing, or the export kinds.
- **Its proposed rule:** refuse whenever any `.fsi` at or after the declaring file spells the name as a whole word. Same spelled test; it catches all four cases.

**Should this change take on that wider rule, or should it be a follow-up of its own?** I haven't built it.
- **For taking it on here:** a file with no signature still gets confident lists that miss signature uses. It's the same spelled test, one loop wider, and it would be tested with rows where `Q.fsi` comes after the declaring file.
- **Against:** it goes past what round 3 found.
- **The repo's rule on this:** round 3's `op_` finding chains to round 2's fix, the spelled-name rule, as round 2's chained to round 1's. That's the trigger for an independent design review before more review rounds. The subagent is the nearest thing I have to one, but it's yours to call.

## The three findings

**1. `op_` names.** A name that begins `op_` now counts as spelled in the signature: it's an operator's compiled name.
- **The test:** a row in `references_through_signature` has `val (+) : int -> int -> int` in `Q.fsi`, `let op_Addition (x: int) (y: int) = x - y` in `Q.fs`, and `open Q` then `3 + 2` in `U.fs`.
- **Mutation:** without the `op_` rule, the test fails: at `Q.fs`'s `op_Addition` it lists `[]`, while FCS has the use `+` in `U.fs`.
- **Active patterns** were already refused: their row shows it, as `Even` is spelled in `val (|Even|Odd|)`.

**2. A three-case type.** `signature: Option<PathBuf>` is now `NamedThrough`: through this signature, through none, or not known. Each path states one, so none takes "not known" for "none".
- **A `.fsi` buffer** is recognised from its name first, so it's refused through itself, whatever the folds know.
- **Where the folds don't serve the file:**
  - a project whose Compile set is uncertain, or whose evaluation failed, gives a new refusal, `SignatureNotKnown`: "the project isn't analysed, so find-references can't tell whether this file has one";
  - a buffer with no file, a file under no project, and a file its project's certain Compile set leaves out are in no compilation, so nothing pairs with them. They keep the single-file answer, as before.
- **Why that last line:** a project that evaluated and doesn't compile the file pairs nothing with it, the same as no project. Treating that as "not known" would have refused every such file. I read membership from the workspace's existing `membership` (Member / NotMember / Unknown).
- **The test:** `a_file_the_projects_analysis_does_not_serve_gives_no_list`. `Q.fsi` and `Q.fs` sit beside a project that compiles only `U.fs`:
  - with an `Import` missing (Compile set uncertain), no place in `Q.fsi` gets a list, `Box` there names `Q.fsi`, and `Q.fs` is refused as not known;
  - with the project certain, a local of `Q.fs` keeps its list.
- **Mutations:**
  - the old behaviour ("no signature" wherever the folds are missing): `Box` in `Q.fsi` gets a one-place list;
  - skipping the `.fsi` check: `Box` is refused as `SignatureNotKnown` instead of naming `Q.fsi`;
  - treating every file as possibly compiled: the certain project's local is refused, and the defines grid's `Certain` rows are refused.

**3. The oracle asks F# directly.** `fcs-dump symbol-numbers-check` now gives each use its `Index` and `SameAs`: the indices of every use whose symbol is `IsEffectivelySameAs` its own, asked pair by pair. The test takes FCS's list for the symbol at a place as the non-definition uses in that record's `SameAs`. It doesn't group by shared numbers any more.
- **No mutation:** no row tells the two groupings apart. The change makes the oracle what the test says it is.

## What moved

- **The corpus:** nothing. The regenerated manifests are identical to round 3's. Against main's merged manifest, the figures are the same as last round:
  - 178 wrong lists are refused;
  - 89 right ones are refused with them;
  - none becomes right.
- **Tests whose pinned answers changed, all by refusing as not known:**
  - the partial-project test (an unresolved `Import`) now expects `SignatureNotKnown`; it was `orphan_file_falls_back_to_single_file_references`;
  - the defines grid expects references refused in its `Failed` and `InnerBuildDiscarded` projects, whose Compile set is uncertain;
  - the refusal census's project that doesn't evaluate: 15 places that had a list (or `[]`) are refused as "signature not known". Its check that a refusal means nothing is known exempts this reason, as the target may be known.

## PR text

**Give no references list for what a file with a signature exports (#2208)**

**The price, on the test projects: of 1,602 lists, 178 wrong ones are now refused, and 89 right ones with them.**
- **The wrong ones** include 100 in WoofWare.Incremental that left out every use in a later file, some answering `[]` for a value that is used.
- **The right ones** are of files with a signature whose signature spells the name, and whose uses the search happened to reach.
- **Also refused:** a file of a project whose Compile set is uncertain, where the project's analysis isn't available, as whether a signature pairs with it isn't known.

**The bug.** A later file names what a signature file declares through the signature, and F# records those uses against the signature's declaration. The search from the implementation's declaration doesn't follow them. With `Q.fsi` (`val height : int -> int`), `Q.fs` and `U.fs` (`Q.height 3`), find-references at `Q.fs`'s `height` answered an empty list.

**The fix.** Find-references now refuses, with `ThroughSignature { signature }`, a target declared in a signature file, or in an implementation file that a signature pairs with. It keeps the list only where the signature file's text doesn't spell the target's name. Another file can't name what the signature doesn't spell.
- **What counts as spelled:** the name as a whole word, backticks off. A name that isn't a plain identifier counts, and so does one that begins `op_`.
- **How it's decided:** by the key the whole project uses, before the project is scanned.
- **Whether a signature may name the target** is a value of three cases: through this signature, through none, not known. "Not known" refuses, with `SignatureNotKnown`.
- **A file answered alone** gives no list if it's a signature (known from its name), if the folds pair it with one, or if its project's Compile set is uncertain.
- **Still not covered:** a target of a file with no signature that a later signature names. See the follow-up.
- **What keeps its list:** a referenced assembly's symbol.

**Tests.**
- **`references_through_signature`** holds each kind of thing a signature can declare to a refusal or exactly FCS's list, asked at every place in the `.fsi`, the `.fs` and a later file.
  - **The kinds:** a value, a function, a type, a union case, a field, an exception, an active pattern, a nested module, a member, a static member and an operator declared by its compiled name, plus a local.
  - **FCS's side:** its list is the uses F# calls the same as the symbol at that place (`fcs-dump symbol-numbers-check`'s `SameAs`).
- **Handler tests:** one for the smallest project, and one for files the project's analysis doesn't serve.
- **Also:** both refusal censuses name the new reasons.

**On the corpus.** This sits on the whole-list check. 0 divergences. Of 1,602 lists:
- 1,219 are F#'s;
- 95 still differ (69 only where the resolver declined);
- 267 are refused through a signature;
- 21 aren't compared.

🤖 Generated with [Claude Code](https://claude.com/claude-code)

https://claude.ai/code/session_01PDQgwLtepS6KME4RYrKxuT

## Where the others stand

I've started nothing else, as you asked.
- **2483** is pushed as it stands: `6fba83ceb` on `claude/type-lists-need-every-spelling-2483`.
  - **Its base:** round-3 qualified-values (`38b07e3b6`), not this round's.
  - **Since its last report:** its round-4 work, plus two fixes found on that base:
    - the early refusal's scan result lacked 2483's new fields;
    - the type scan counted zero-width ERROR tokens, the parser's markers, about 4 extra per line, so `a_types_check_visits_each_identifier_once` failed at 4,023 against 810. It now skips empty tokens; with the fix it passes, without it it fails.
  - **Not done:** the manifests weren't regenerated. The whole-list fixture manifest is known to be stale: four `kinds` type lists that differed are now refused. Only the find-references unit tests were run. The commit message says so.
- **1474-own-file** is unchanged at `ec4badffa` on `claude/empty-references-own-file-1474`, on an old 2483. It needs rebasing, and it has no report.

## Checks

All on `0bd00bcdc`. After they ran, main moved to `9536cf3ad` (#2604). The branch merges into it without conflict, but I haven't checked it there.
- **Corpus gate:** 0 divergences. The regenerated manifest is identical to the committed one, and so are the regenerated pinned outcomes.
- **Clean:**
  - fmt;
  - workspace clippy, `--all-targets --all-features -D warnings`;
  - doc, with `-D warnings --document-private-items`, on borzoi and borzoi-corpus-diff;
  - the hostile-table lint.
- **`cargo test -p borzoi-corpus-diff --features surface-reference --include-ignored`**, less the corpus run itself and `explain_token_at_position`: 111 + 82 + 6 passed.
- **`cargo test -p borzoi`:** 1,291 + 857 + 6 + 3 passed.
- **`--test all -- --include-ignored references`:** 54 passed.
- **`tools/ci/corpus-sweeps.sh lsp`:** 11 passed.

I didn't run codex.
