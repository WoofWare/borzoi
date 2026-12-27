# #2208 (a): no list for a symbol a later file may name through a signature file

**Commit:** `2ab0bc129` on `claude/signature-references-refuse-2208`, one commit on `origin/main` (`c914fea7d`), by itself.
- Built first on top of `5b5be6832`, as you asked, then ported to `main` when you asked for it alone.
- Main doesn't have 1474's empty-list search, so the port brings its own small pieces: `target_def`, `plain_name`, `unticked`, and `may_spell` (the token rule of `classify_token`, as a bool, for one name).
- No other conflict.

## What it does

**From an implementation file:** `UsesUnknown::ThroughSignature { signature }` wherever the target is declared in a signature file, or in an implementation file the project pairs with one, unless it is proved private.
- Pairing comes from the Compile list: sema's `signature_partners`, the first later implementation of the signature's qualified name. It doesn't depend on whether the resolver matched the declaration in the `.fsi`.
- The sentence: "This symbol's file has a signature file, {path}, through which later files may use it, and find-references can't list uses made through a signature file yet. This doesn't mean it has no uses."

**Proved private, so its list is kept:**
- **A local no other file can name.** That means a parameter or value bound inside an expression, a class's own `let`, or a module function's parameter. A method's, property's, constructor's or primary constructor's parameter can be named from a later file by a named argument, so it is not one of these.
- **Or the signature file never spells the name.** No identifier in it is the name (backticks removed), and no other code token contains it; comments, strings and keywords never do. What a signature file doesn't name, it hides.
- An operator or an active pattern is never proved private.

**Your question:** yes, a symbol that's in the `.fs` and not in the `.fsi` can be told apart with certainty: by the signature never spelling its name. FCS confirms the edges:
- a later file's `c.ToString ()` is not a use of an override the signature hides;
- a parameter the signature leaves unnamed gets no named-argument use from another file;
- a parameter it names does get one, keyed to the `.fsi`.

**From a signature file:** `UsesUnknown::SignatureFile` wherever the analysis identified a symbol.
- Its sentence: "This is a signature file, and find-references can't list the uses of what a signature file declares yet: later files use it through the signature file. This doesn't mean the name has no uses."
- Where nothing is identified, the reason stays hover's. That is D's invariant, tested in `references_refusals`, and hover's note already says a signature file is analysed without its project.
- I first gave `SignatureFile` at every name in an `.fsi`, but that broke the invariant, so I narrowed it.

**The single-file fallback** never lists for a file the project pairs with a signature file. It doesn't read the signature, so it can't prove privacy.

## Tests

**`references_signature`.** Four FCS-checked projects, asked at every record FCS reports, declarations and uses alike.
- The projects:
  - module values, including one spelled only in a comment and inside `hiddenToo`;
  - a class with a named, an unnamed and a hidden method parameter, a primary constructor, a class `let` and a lambda;
  - types with an abstract type and a hidden field;
  - a namespace.
- Every list must be exactly FCS's uses, with the two declarations joined: by FCS's own link, or by the same full name and kind in the paired files.
- Every cursor's outcome is pinned in `tests/manifests/references_signature.txt`.
- Lists are kept in paired files for `hidden`, `y` and `z` (unnamed and hidden method parameters), `k`, `secret`, `w`, and the cases the signature doesn't export.

**The whole-list gate** (`corpus-diff`, `handler_diff/whole_lists.rs`), every corpus run.
- It asks each symbol once, from its implementation's declaration if it has one, without the declaration.
- **Divergence:** a list, empty or not, for a symbol a signature file declares that leaves out a use.
- **Pinned item by item** in `project_corpus.txt`: every other list that leaves uses out, or names places where FCS keys no record of the symbol. These can only go down.
- A list may name any FCS record of the symbol, a definition included (a type's augmentation `type T with`), as the sampled grading already allows.

**`references_refusals`:** `Inner`, which `Sig.fsi` declares, moved from `[]` to the signature-file refusal (the manifest's one moved line). That test's "a refusal means nothing is known" check now groups the two signature reasons with a possible label: they say only that the uses can't be listed.

## Two things the gate caught in itself, before it was right

1. **Joining by bare name and kind tied a local to a module `val` of its name.** `let observing = …` inside a function was joined to `InternalObserver.fsi`'s `val observing`, and so was a `maxHeightAllowed` parameter. That produced two false divergences. The join now needs FCS's link or an equal full name; a local's full name is its own name alone.
2. **Extra locations at a type's augmentation** (`type NodeCrate with`) are FCS definition records of the type, and are now allowed. The remaining extra is `_uint16`'s, the or-pattern (#2209), and it is pinned.

## Corpus

0 divergences. `project_corpus.txt` moves:
- **102 lines removed:** reference probes in `.fsi` files that listed, and now decline as the comparator expects.
- **446 lines added:** reference probes in files with a signature that now decline where the comparator matched. That is what (a) costs at the sampled cursors.
- **100 whole lists pinned:**
  - 91 partial lists of symbols with no signature, leaving out 1,925 uses between them with the 9 below. These are exactly the 91 of my #2208 report, so they are #2225's;
  - 9 empty lists over a use (main has no 1474 empty-list rule yet);
  - `_uint16`'s list, which names 5 other places (#2209).

## Commands and results

**On `791e10aeb` (on `ea75dce95`), before the fixes below.** All exit 0:
- `cargo fmt --check`;
- `cargo test -p borzoi-corpus-diff --features surface-reference -- --include-ignored --skip project_corpus_resolution_diff --skip explain_token_at_position --skip deep_`: 106 + 74 passed;
- `bash tools/ci/corpus-sweeps.sh lsp`;
- the project corpus gate against the regenerated manifest: 0 divergences.

**The fixes that run needed:**
- clippy's too-many-arguments: the fallback's inputs became one `Fallback` struct;
- a rustdoc private link;
- `other_files_heads_cost_one_pass_over_the_exports`, which asked from `F0.fs`'s `g` and so now gets the signature refusal. It asks from a private `h` instead, which the signature doesn't name, so the scan it measures still runs; F0 exports one more item;
- a type-complexity lint in the fixture test.

**On `67f541268`, the amended commit:**
- workspace clippy `--all-targets --all-features -D warnings` and `cargo doc -D warnings` for `borzoi` and `borzoi-corpus-diff`: pass;
- `cargo test -p borzoi --no-fail-fast`: lib 1216 passed, `all` 787 passed and 1 failed, `walk_stack_bound::every_request_fits_half_the_server_stack`. Its probe couldn't spawn its own test binary ("No such file or directory"). Rerun alone, it passed. I take it to be the environment, not the change;
- CI's lint step `cargo test -p borzoi-oracle-harness --lib -- hostile:: manifest::tests::every_` (which catches a generator with no `boundaries.tsv` row): pass.

**After each rebase,** onto `f5a34d63d`, `62ba4c1f5` and then `c914fea7d` (lsp tests, the generator and `flake.nix`, and a `cst` facade change), I reran:
- workspace clippy;
- `cargo test -p borzoi --no-fail-fast`: lib 1222, `all` 788, no failure, the stack-probe test included;
- `cargo test -p borzoi-corpus-diff --features surface-reference`;
- the CI lint step.

All passed on the final commit. The corpus gate and the sweeps ran on the first base only, `ea75dce95`. None of the later main commits touches `project_corpus.txt`.

## Mutations (each applied, confirmed applied, and restored)

| | Mutation | Caught by |
|---|---|---|
| S1 | never refuse through a signature | `references_signature` (17 lists); and over the corpus, the whole-list gate fails with 179 divergences |
| S2 | the signature never spells the name (privacy by spelling always proved) | `references_signature` (14 lists) |
| S3 | a method's or constructor's parameter counts as unnameable elsewhere | `references_signature` |
| S4 | no `SignatureFile` refusal in a signature file | `references_refusals` and `references_signature` (5 lists) |
| S5 | the single-file fallback ignores the pairing | **not caught**: no test reaches it (below) |
| S6 | no local is unnameable elsewhere | `references_signature`'s manifest, after I added a local named as the signature's `val` (it first survived) |

## What I did not check

- No codex review (the brief's).
- The `deep_` runs and other crates' sweeps.
- **No test reaches the single-file fallback in a paired file** (S5 below). It needs a project file where the folds record nothing at the cursor but the single-file analysis identifies a target. I found no such cursor in the fixtures, and the corpus answers didn't move there either.

## Notes for the reviewer

- **The gate's notion of "has a signature" is FCS's:** a declaration in an `.fsi` joined to the symbol. The server's notion is the Compile list's. They meet in the corpus with no divergence.
- **The join heuristic can only add expected uses.** A wrong join fails loudly; it can't pass a partial list. A missed join could hide a partial list only where FCS gives neither its link nor full names.
- **This doesn't touch the 1474 restart.** Whichever lands second rebases; the conflict is in the `UsesUnknown` variants and the two reason censuses.

## Does the argument hold on today's main?

Yes. It reads the Compile list's pairing and the paired signature's tokens, and both are unchanged on main. The commit was rebased onto `ea75dce95` without conflict, and the checks ran there.
