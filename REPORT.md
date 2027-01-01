# qualified-values: find-references misses uses made through a signature file

**Commit:** `09f57c40a` on `claude/references-miss-qualified-values`, one commit on `origin/main` (`870379e66`).

## The cause

The 100 lists in the 2208 check that miss only "other" places are all in WoofWare.Incremental: `Scope.height`, `Cutoff.never`, `Bind.invariant` and the like.
- **What they share:** each of these values is declared in a `.fs` file that has a `.fsi`. I checked all 101 symbols whose lists miss an "other" place, and every one is declared in a file with a signature.
- **What goes wrong:** a later file names such a value through the signature, and F# records the use against the signature's declaration. The search from the implementation's declaration doesn't follow that.
- **My first guess was wrong:** it was that the resolver records the whole path and the collector looks for the last name. Before building on it, I tested it.

**The smallest project,** asked through the handler:
- `Q.fsi`: `module Q` / `val height : int -> int`
- `Q.fs`: `module Q` / `let height (x: int) = x + 1`
- `U.fs`: `module U` / `let h = Q.height 3`

| Where find-references starts | With `Q.fsi` | Without it |
|---|---|---|
| At `height` in `Q.fs`, without the declaration | **`[]`**, an empty list, which is wrong | the use in `U.fs` (1:8–16) |
| At the use in `U.fs`, with the declaration | the use and a declaration | the use and `Q.fs`'s declaration |

So the answer isn't only short, it can be empty: "no uses" for a value that is used. This is #2208's own case, not a new issue, so I haven't filed one. The smallest project above is in the commit as a test.

## The fix

A refusal, as you asked ("if a use can't be listed, the list must be refused, not shortened"). I adapted it from the parked 2208a (`3d4ce2db0`) and narrowed it.
- **The refusal:** `UsesUnknown::ThroughSignature { signature }`, for a target exported from an implementation file that a signature file pairs with (sema's `signature_partners`), or declared in that signature file.
- **The message** names the signature file, says find-references can't list uses made through a signature file yet, and says this doesn't mean there are none.
- **Narrower than 2208a:** a local (`Resolution::Local`) can't be named from another file, so it keeps its list. 2208a refused locals too, and that cost 1,022 lists that were exactly F#'s.
- **Also kept:** a referenced assembly's symbol, which no file of the project declares, keeps its list.
- **In the signature file itself:** asked there, the analyzer already refuses, because it doesn't track a signature's names.

**The size of the fix:** about 60 lines in the handler.
- `through_signature`, the variant, its message, and the check after `declaration_anchor`;
- the label filter's two unit tests, which now ask from a file with no signature (their `chain` leaves the asked file without one), with the export count adjusted;
- the two censuses of refusals, which name the new reason.

**Tests:** `a_value_a_signature_declares_gives_no_list` checks that, with the signature:
- the value is refused at its declaration and at the later use, with `Q.fsi` named;
- in `Q.fsi` there is a refusal too;
- a local of `Q.fs` keeps its list.

Without the signature, the list is exactly the use.

## On the corpus

0 divergences. 140 places, all in WoofWare.Incremental and G-Research TypeEquality, whose files have signatures, now give no list where they gave one. Of the 353 new lines, 234 are for the fresh-project comparison and 119 for the served one. Nothing else moves.

**How many of the 2208 check's 272 become right.** I put this commit on top of the 2208 check (`4d9c1d66b`) on a scratch branch and regenerated. 0 divergences. Of the 1,602 declarations:

| Outcome | 2208 check alone | With this commit |
|---|---|---|
| The list is F#'s | 1,309 | 1,173 |
| The list differs from F#'s | 272 | 118 |
| Refused: used through a signature file | 0 | 290 |
| Not compared | 21 | 21 |

- **What it fixes:** 154 of the 272 wrong lists are now refusals, and all 100 "other" lists are among them.
- **What it costs:** 136 lists that were exactly F#'s are refused too. Those are values of files with a signature that happen to have no uses in a later file, or only uses the search reached.
- **What still differs (118 lists):**
  - 67 where only the resolver declined a place;
  - 20 that miss only uses written in a signature file, of targets whose own file has no signature;
  - 31 with both.

## Checks

All of these ran on the commit before the manifest was amended in. The tree is otherwise identical.

| Check | Result |
|---|---|
| `cargo fmt --check` | pass |
| Workspace clippy, `-D warnings`, all targets, all features | pass |
| `cargo doc` (`borzoi`, `borzoi-corpus-diff`), `-D warnings`, private items | pass |
| Lint job | pass |
| `borzoi-corpus-diff` tests, ignored included | 106 + 78 + 6 pass |
| `borzoi` tests | 1,274 unit + 834 integration + 6 + 3 doctests pass |
| The references groups, ignored included | 49 pass |
| Sweeps for `lsp` | 11 pass |
| Corpus gate, regenerated | 0 divergences; 353 lines added, none removed (above) |

After the push, main gained #2552 and #2556, both cst changes. I didn't rebase onto them. I didn't run codex.
