# qualified-values: after Codex round 4

**Commit:** `70b2b37ed` on `claude/references-miss-qualified-values`, one commit on `origin/main` `9536cf3ad`.
**This round** answers Codex round 4, which reviewed `076728bb3` (my `559e3904e`). Earlier reports are in this branch's history.

## The two findings

**1. Every candidate project, not the first.** A file the folds don't serve keeps its single-file list only if no candidate project compiles it.
- **How that's decided:** the ownership walk already weighs every project in every directory it climbs, and stops at the first directory holding a project it can't decide. It now records whether it found no member and never stopped (`Ownership::no_project_compiles`).
- **What changes:** references reads that, instead of asking one project, the first by name. One undecided project anywhere in the walk gives `SignatureNotKnown`. The three-case type is unchanged.
- **The test:** `a_file_the_projects_analysis_does_not_serve_gives_no_list` adds two projects side by side, one certain without the file and one uncertain (a missing `Import`), in both orders of their names. Both orders are refused as not known.
- **Mutation:** if the walk's stop isn't counted, the test fails: with an uncertain project, `Q.fs` gets a list.

**2. The oracle's places come from F#.** In `references_through_signature`, each row's symbol is taken from F#'s records: every record F# calls the same as the one at the name in `Q.fs`, or that calls that one the same.
- **Where the cursor goes:** at every spelling of the name, and at the last character of each such record, however it's spelled there. So `+` in `U.fs` is asked, for `op_Addition`.
- **Which files:** each row must be asked in all three files; the local row, in its own.
- **Mutation:** without the record places, the test fails: the operator's row is asked only in `Q.fs`.

## Is there another place where one project's answer stands for all?

I looked. One place takes one project's view, and I think it's sound for this claim.
- **Where:** in the project path, whether a signature pairs with the file comes from the owning project's fold.
- **Why the owning project only:** another project compiling the same file may pair a different `.fsi` with it (pairing is by the file's qualified name within each project's Compile order).
- **Why that's sound for this claim:** the list covers the owning project only. Uses from another project that compiles the same file are missed whether or not that project pairs a signature. That's the cross-project gap #175 is being rebuilt to refuse, not a claim this change makes.
- **If you'd rather this change didn't lean on #175:** refuse as not known wherever a second candidate project is a member or undecided. I haven't built it.

Nothing else in the change reads a project's answer:
- recognising a `.fsi` is by the buffer's name;
- the spelled test reads the paired signature's text;
- the key and declaration come from the fold the answer reads.

## Issue text for the wider rule (for you to file)

**Find-references lists miss uses in a later signature file, for a target of a file with no signature**

Find-references doesn't read signature files: a `.fsi` is inert in the folds. #2208's change refuses a target declared in a file *with* a signature, or in the signature itself, when the signature spells its name. But a target declared in a file with *no* signature can still be named in a later `.fsi`, and F# records that use. The list for it leaves that use out and still looks complete.

Confirmed examples; all files are clean under F#, and each list was compared with FCS's:
1. **A type in a later signature.**
   - `P.fs`: `module P` / `type Tee = { X: int }` / `let mk () : Tee = { X = 1 }`
   - `Q.fsi`: `module Q` / `val f : P.Tee -> int`
   - `Q.fs`: `module Q` / `let f t = ignore (t = P.mk ()); 0`
   - At `Tee` in `P.fs`, the list misses `Q.fsi`'s `P.Tee`.
2. **A literal in a later signature's attribute.**
   - `P.fs`: `[<Literal>] let Msg = "m"` / `let m2 = Msg`
   - `Q.fsi`: `[<System.Obsolete(P.Msg)>] val f : int`
   - `Q.fs`: `let f = 1`
   - At `Msg`, the list misses `P.Msg` in `Q.fsi`.
3. **An enum case in a later signature's attribute argument.**
   - `P.fs`: `type E = Alpha = 1 | Beta = 2` / `type KAttribute(e: E) = inherit System.Attribute()` / `let a = E.Alpha`
   - `Q.fsi`: `[<P.K(P.E.Alpha)>] val f : int`
   - `Q.fs`: `let f = 1`
   - At `Alpha`, the list misses `Q.fsi`'s `P.E.Alpha`.
4. **A type abbreviation in a later signature.**
   - `P.fs`: `type Num = int` / `let n : Num = 1`
   - `Q.fsi`: `val f : P.Num -> int`
   - `Q.fs`: `let f (t: P.Num) = t`
   - At `Num`, the list misses `Q.fsi`'s `P.Num`.

**The rule:** refuse a target's list when any signature file at or after the declaring file, in Compile order, spells its name. Use the same spelled test as #2208's: a whole word, backticks off, and anything that isn't a plain identifier or that begins `op_` counts. Another file can't name, through a signature, what no signature spells. This holds the same for a signature that names the target from another file.

**Tests:** rows like `references_through_signature`'s, with the declaring file before a `.fsi` that names its target, held to FCS.

**On the corpus:** of the lists that still differ after #2208's change, 26 miss uses in signature files (11 of them miss nothing else).

## Where the others stand

Unchanged since the last report.
- **2483:** `6fba83ceb` on `claude/type-lists-need-every-spelling-2483`, as it stood. Its base is round-3 qualified-values (`38b07e3b6`). Its manifests aren't regenerated, and only its unit tests were run.
- **1474-own-file:** `ec4badffa`, needing a rebase, with no report.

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

All on `9536cf3ad`. main has since moved to `5beb87a2c` (#2609). The branch merges into it without conflict, but I haven't checked it there.
- **Corpus gate:** 0 divergences. The regenerated manifest and pinned outcomes are identical to the committed ones. Against main's manifest the figures are unchanged: 178 wrong lists refused, 89 right ones with them, none becomes right.
- **Clean:**
  - fmt;
  - workspace clippy, `--all-targets --all-features -D warnings`;
  - doc, with `-D warnings --document-private-items`, on borzoi and borzoi-corpus-diff;
  - the hostile-table lint.
- **`cargo test -p borzoi-corpus-diff --features surface-reference --include-ignored`**, less the corpus run and `explain_token_at_position`: 111 + 82 + 6 passed.
- **`cargo test -p borzoi`:** 1,291 + 857 + 6 + 3 passed.
- **`--test all -- --include-ignored references`:** 54 passed.
- **`tools/ci/corpus-sweeps.sh lsp`:** 11 passed.

I didn't run codex.
