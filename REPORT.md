# qualified-values: after Codex round 2

**Commit:** `38b07e3b6` on `claude/references-miss-qualified-values`.
- **Its base:** one commit on `origin/main` `1375e0e7a`, which has the whole-list check merged (#2578). The figures below are against main's own manifest.
- **This round:** it answers Codex round 2, which reviewed `a5b3f2f5e` (my `d5b12bd18`). Earlier reports are in this branch's history.

## This one change is also 2208a's fix

2208a was to be the fix for the 100 "other" lists in WoofWare.Incremental. Those are values declared in files with a `.fsi`, whose uses later files reach through the signature. This change refuses every one of them (checked against the manifest: of WoofWare.Incremental's 220 differing lists, 177 are now refused, and each of the 43 left misses only places the resolver declined or uses in signature files; across the corpus no list differs for any other reason). So there's no second change to build: this one does both.

## The three findings

**1. Being a local proves nothing, so the rule is the signature's text.**
- **The rule now:** in a file that has a signature (or in the signature itself), a target keeps its list only if its name isn't spelled anywhere in the signature file's text.
- **How the name is looked for:** as a whole word, backticks off, so `(|Even|Odd|)` spells `Even`.
- **What counts as spelled:** a name that isn't a plain identifier (an operator, or one needing backticks), since another file might write it another way.
- **Why:** another file can't name what the signature doesn't spell.
- **Which target:** it's judged by the key the whole project uses, and its declaration is found from that key.
- **In the signature file itself:** everything there is refused.

**2. The test now groups by F#'s equality.**
- **`Same`:** `fcs-dump symbol-numbers-check` also prints `Same`, numbers over every symbol of any kind by `IsEffectivelySameAs`, compared pairwise. That's fine for the test's small projects. It also prints `IsFromDefinition`.
- **How the test uses it:** `references_through_signature` takes FCS's list for the symbol at a place as every record whose `Same` shares a number with that place's record. It no longer groups by declaration range.
- **The rows now:** a static member row is added (Codex's case). The active pattern's row now refuses, as `Even` is spelled in the signature. The local row keeps its list.
- **Mutation:** with round 2's rule (a local keeps its list), the test fails at the active pattern: `Q.fs`'s `Even` lists `[]`, while FCS counts the use in `U.fs` as the same symbol.

**3. Refused before the project is scanned.** When the target may be named through a signature, the project's answer returns at once, with no scan and no results counted.

## The price, against main's merged manifest

The whole-list check underneath grades every list it gives. 0 divergences.

| Outcome, of 1,602 lists | The check alone | With this commit |
|---|---|---|
| The list is F#'s | 1,308 | 1,219 |
| The list differs from F#'s | 273 | 95 |
| Refused: used through a signature file | 0 | 267 |
| Not compared | 21 | 21 |

- **Wrong lists gone:** 178 of 273.
- **Right lists lost:** 89 of 1,308, against 139 under round 2's rule.
- **The parameter rule's cost is in those 89.** That's a parameter named like a word of the signature, such as `x` beside `val f: x: int -> int`. I haven't split it out.
- **Lists that become right:** none. This change only refuses; it never changes a list it gives.
- **What still differs (95 lists):**
  - 69 where only the resolver declined a place;
  - 11 that miss only uses in signature files;
  - 15 with both.

## Other manifest moves

All are the same refusal, seen at requests the corpus makes one at a time:
- 815 request lines (`handlers plain references` and the like, at first, middle and last places) go from a served answer to `declined`, all at targets in a file with a signature or in the signature itself.
- 102 lines that were `referenced` become `declined` for the same reason.
- `whole_list_outcomes.txt` (the test fixtures): the `linked` project's `X.fs`, which has `X.fsi`, now refuses its 9 targets; 5 of them had differed from F#'s, missing uses in `Use.fs`.

## PR text

**Give no references list for what a file with a signature exports (#2208)**

**The price, on the test projects: of 1,602 lists, 178 wrong ones are now refused, and 89 right ones with them.**
- **The wrong ones** include 100 in WoofWare.Incremental that left out every use in a later file, some answering `[]` for a value that is used.
- **The right ones** are of files with a signature whose signature spells the name, and whose uses the search happened to reach.

**The bug.** A later file names what a signature file declares through the signature, and F# records those uses against the signature's declaration. The search from the implementation's declaration doesn't follow them. With `Q.fsi` (`val height : int -> int`), `Q.fs` and `U.fs` (`Q.height 3`), find-references at `Q.fs`'s `height` answered an empty list.

**The fix.** Find-references now refuses, with `ThroughSignature { signature }`, a target declared in a signature file, or in an implementation file that a signature pairs with, unless the signature file's text doesn't spell its name. Another file can't name what the signature doesn't spell.
- **How it's decided:** by the key the whole project uses, before the project is scanned.
- **A file answered alone,** whether a signature or a file with one, gives no list.
- **The message** names the signature file.
- **What keeps its list:** a referenced assembly's symbol.
- **Answering these instead** would need each `.fsi` item paired with its `.fs` item, which is a change of its own.

**Tests.** `references_through_signature` holds each kind of thing a signature can declare to a refusal or exactly FCS's list, asked at every place in the `.fsi`, the `.fs` and a later file.
- **The kinds:** a value, a function, a type, a union case, a field, an exception, an active pattern, a nested module, a member and a static member, plus a local.
- **FCS's side:** its uses are grouped by F#'s own equality (`fcs-dump symbol-numbers-check`'s new `Same`).
- **Also:** a handler test of the smallest project, and both refusal censuses name the new reason.

**On the corpus.** This sits on the whole-list check. 0 divergences. Of 1,602 lists:
- 1,219 are F#'s;
- 95 still differ (69 only where the resolver declined);
- 267 are refused through a signature;
- 21 aren't compared.

🤖 Generated with [Claude Code](https://claude.com/claude-code)

https://claude.ai/code/session_01PDQgwLtepS6KME4RYrKxuT

## Checks

Base `1375e0e7a`. After these ran, main moved on to `71dcd6d9b` (#2592). The branch merges into it without conflict, but I haven't checked it there. main had moved three times during the checks, each rerun takes about 50 minutes, so I stopped chasing it.

On `1375e0e7a`:
- corpus gate (`cargo run -p borzoi-corpus-diff --features surface-reference`): 0 divergences; regenerated manifest identical to the committed one;
- pinned outcomes (`every_symbol_has_one_pinned_outcome`), regenerated: no change;
- workspace clippy `--all-targets --all-features -D warnings`: clean;
- `cargo test -p borzoi-corpus-diff --features surface-reference --include-ignored` (less the corpus run itself and `explain_token_at_position`): 111 + 81 + 6 passed;
- `cargo test -p borzoi`: 1,283 + 846 + 6 + 3 passed.

On `118bc97ea`, one base earlier, all of the above plus:
- fmt, doc (`-D warnings --document-private-items`, borzoi and borzoi-corpus-diff), and the hostile-table lint: clean;
- `--test all -- --include-ignored references`: 53 passed;
- `tools/ci/corpus-sweeps.sh lsp`: 11 passed.

The mutation evidence is in the round-2 report, and this round's is under finding 2 above.

I didn't run codex.
