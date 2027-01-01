# qualified-values: after Codex round 1

**Commit:** `d5b12bd18` on `claude/references-miss-qualified-values`. It is one commit on `claude/whole-lists-by-fsharp-equality-2208` (`4baa52ae4`), so it lands after the whole-list check, which grades it. It answers Codex round 1, which reviewed `f3c579aea` (my `09f57c40a`). The first report is in this branch's history.

## The two findings

Both findings gave `[]` past the check, and both came from the check having paths of its own. So now there is one place, which every path goes through before a list is returned (`handle_watched`). If the answer carries a signature, there's no list.

**1. A type keyed apart from its resolution.**
- **How it was missed:** a type is recorded as its file's `Local` and becomes `EarlierFileType` only in its key, so `Thing` in `Q.fs` kept its wrong list.
- **The fix:** the project's answer now decides by the key the whole project uses (`occurrence_key`), and finds the declaration from that key. So only a true local keeps its list.

**2. Asked inside the signature, through the single-file fallback.**
- **How it was missed:** a union case in `Q.fsi` was answered by the fallback for a single file, which came before the check.
- **The fix:** when the folds don't serve the cursor (`NotServed`), the project's answer now carries the cursor file's own signature link: the file itself if it's a signature, or its partner. An answer from the fallback in such a file gives no list at all, local or not. That refuses more than it must, but the path is rare and it has no other way to know what another file names.

## The test you asked for

`references_through_signature` has nine rows, each a project of `Q.fsi`, `Q.fs` and a later `U.fs`. The rows cover a value, a function, a type, a union case, a field, an exception, an active pattern, a nested module and a member, plus a row for a local of `Q.fs`.
- **Where it asks:** at every place the row's name stands as a word, in all three files, without the declaration.
- **What each answer must be:** a refusal or exactly the uses FCS reports of the symbol at that place. A listed place must be a use's exact range or exactly its last identifier.
- **What is pinned:** which rows give any list: only the local and `Even` in the recognizer's own body. That `Even` is a local of `Q.fs`, whose uses FCS counts apart from the case that `U.fs` names, and its list equals FCS's.
- **Mutations, both caught:**
  - deciding by the resolution instead of the key: the type row gets a list;
  - dropping the single-file path's signature: the type and the union case get `[]` in `Q.fsi` while FCS has the use in `U.fs`.

**Two tests changed.**
- **The refusal census:** it pinned `Inner` in `Sig.fsi` as an empty list, which was wrong, and it's refused now. Its manifest moves by that one line.
- **The check that a refusal means nothing is known:** it now leaves this reason out, as the target is known, and the message says only that uses through the signature aren't followed. This is the same exemption it gives a possible label.

## Could these be answered instead of refused?

Not as a small change. `signature_partners` pairs files, not items. A later file's use resolves to the signature's item, whose `ItemId` differs from the implementation's. Treating the two declarations as one key would need an item-level pairing by qualified name and kind. Values and types can pair by name. Union cases, fields and members (with overloads) are keyed through their entity and need pairing of their own. So the refusal lands first.

## On the corpus

With the whole-list check underneath, there are 0 divergences.

| Outcome | The check alone | With this commit |
|---|---|---|
| The list is F#'s | 1,309 | 1,170 |
| The list differs from F#'s | 272 | 93 |
| Refused: used through a signature file | 0 | 318 |
| Not compared | 21 | 21 |

All 100 of the "other" lists are among the refusals. Of the 93 that still differ:
- 67 miss only places the resolver declined;
- 11 miss only uses in signature files;
- 15 have both.

## PR text

**Give no references list for what a file with a signature exports (#2208)**

**The price, on the test projects: of 1,602 lists, 179 wrong ones are now refused, and 139 right ones with them.** The wrong ones include 100 that left out every use in a later file, some answering `[]` for a value that is used. The right ones are values of files with a signature whose uses the search happened to reach.

**The bug.** A later file names what a signature file declares through the signature, and F# records those uses against the signature's declaration. The search from the implementation's declaration doesn't follow them. With `Q.fsi` (`val height : int -> int`), `Q.fs` and `U.fs` (`Q.height 3`), find-references at `Q.fs`'s `height` answered an empty list. In WoofWare.Incremental, `Scope.height`, `Cutoff.never` and `Bind.invariant` are such values.

**The fix.** Find-references now refuses, with `ThroughSignature { signature }`, for a target that another file may name through a signature file.
- **Which targets:** one declared in a signature file, or in an implementation file that a signature file pairs with, unless it's a local.
- **How it's decided:** by the key the whole project uses, in the one place that every path goes through before a list is returned.
- **The message:** it names the signature file and says those uses aren't listed yet.
- **What keeps its list:** a local, and a referenced assembly's symbol.

**Answering these instead** would need an item-level pairing of each signature declaration with its implementation, union cases, fields and members included.

**Tests.** `references_through_signature` holds each kind of thing a signature can declare, asked at every place in the `.fsi`, the `.fs` and a later file, to a refusal or exactly FCS's list. There's also a handler test of the smallest project, and the two refusal censuses name the new reason.

**On the corpus.** This sits on the whole-list check, which grades it. There are 0 divergences. Of 1,602 lists, 1,170 are F#'s, 93 still differ (67 only where the resolver declined), 318 are refused through a signature, and 21 aren't compared.

🤖 Generated with [Claude Code](https://claude.com/claude-code)

https://claude.ai/code/session_01PDQgwLtepS6KME4RYrKxuT

## Checks

| Check | On | Result |
|---|---|---|
| `cargo fmt --check`, workspace clippy (`-D warnings`, all targets, all features) | `aa70bd43a`, on main, the same handler | pass |
| `cargo doc` (`borzoi`, `borzoi-corpus-diff`), `-D warnings`, private items; the lint job | `aa70bd43a` | pass |
| `borzoi-corpus-diff` tests, ignored included | `aa70bd43a` | 106 + 78 + 6 pass |
| `borzoi` tests | `aa70bd43a` | 1,274 unit + 834 integration + 6 + 3 doctests pass, except the refusal census (fixed as above, and it passes on `7edfb8076`) |
| Sweeps for `lsp` | `aa70bd43a` | 11 pass |
| Workspace clippy | `d5b12bd18` | pass |
| The references groups, ignored included | `d5b12bd18` | 50 pass |
| Corpus gate, regenerated | `d5b12bd18` | 0 divergences; the whole-list outcomes above |

I didn't run codex.
