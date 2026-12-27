# Report: #2114b, the extension half

- **Branch:** `claude/static-extensions-may-join-2114b`, one commit, `49e15dc`, on `origin/main` `2834e28`. It amends the coordinator's `a5ae725` (`refs/reviews/claude/static-extensions-may-join-2114b/2`), which is round 2's patch on today's `main`, and is force-pushed over it.
- **Credit:** both of `a5ae725`'s lines, kept.

## Round 3: the review's three findings

### 1. An F# `[<Extension>]` member of its own type counted against it

**The fault.** An F#-authored C#-style extension (`[<Extension>] type CsExts = [<Extension>] static member ContainsKey(...)`) has two existence rows:
- a `TypeDef` row, carrying the method's `MethodDef` token, which `ExtensionOwner` excluded;
- a pickle row, carrying no token, which always counted.

So the type's own static declined whenever its namespace was open.

**It can be read off exactly**, so I did it rather than pin a decline. A pickle val that is not an optional extension (`VAL_IS_EXTENSION_MEMBER` clear) is a member of its apparent parent, a type of the same CCU. The fix links that parent to its `TypeDef`:
1. The pickle walk now keeps each entity's chain of **compiled** names alongside its logical ones.
2. Each such row carries the full metadata name of the `TypeDef` the parent compiles to: namespace, compiled enclosers, compiled name.
3. `existence_index` looks that name up among the same image's `TypeDef` rows, where a full metadata name is unique. It takes that row's every `MethodDef` token as the pickle row's `method_tokens` (`link_to_type_defs`).

`ExtensionOwner::declares` already asks that every token a site names is among the owner's. A `TypeDef`'s methods are its own, so that holds only when the owner is that `TypeDef`. The pickle row is then excluded exactly where its `TypeDef` twin is.

This resolves a name to a `TypeDef`, as FCS links a pickled entity to its IL type, and is exact within one image. It is not a comparison of the site's path with the owner's: the owner match stays by `AssemblyId` and tokens. Where the name finds no row, or more than one, the tokens stay empty and the row counts as before, which costs a decline and is never wrong.

An optional extension (a module's augmentation) has no apparent parent in this sense and gets no tokens: it always counts.

**Tests.**
- **New place cell `fse`:** `[<Extension>] type Pfse = [<Extension>] static member FseTail (a : int)` in `StaticOverload.Cs`, with the probe opening the namespace. FCS binds `Pfse.FseTail` on `(1)` and errors on `("abc")`. The resolver commits both, and inference declines both (the inference gate has no owner exclusion, as round 2 reported for `self`).
- **Mutation:** the link turned off (no tokens copied). Both `fse` lines go to resolve decline, and nothing else moves.
- **New test `every_pickled_member_extension_names_its_type_def`:** every non-optional pickle extension row in the F# fixture (`Pfse`'s and `Pgen`1`'s) has tokens. The same mutation fails it, listing both rows. Its output also shows the pickle's names carry the arity suffix (`Pgen`1`), as metadata names do.
- **The D1 check in `common/referenced.rs`** compares a compiled DLL's pickle rows with those decoded from the in-memory signature. The latter has no image to link against, so the DLL side is compared with its tokens cleared: the tokens come from the image, not the pickle.

I didn't run the reviewer's `ext_universe_env` reproduction (`ExtUniverse.Cs.CsExts.ContainsKey(null, 1)`) itself. `fse` is the same shape in a fixture the grid grades against FCS.

### 2. The grid's oracle compared only the declaring entity's last name

Both sides now name a declaration as `assembly:Outer.Inner`, with:
- its assembly;
- every entity it is declared in, outermost first, by compiled name and generic arity (`Pgen`1`).

FCS's side comes from its structural `declaring_path` and `assembly`, ours from `enclosing_chain_from_root`. Every manifest line's rendering changed with this, for example `fcs StaticOverloadFs:PcmModule`.

I compared every line's verdict before and after, per key, by script: whether FCS errs, and the resolve and inference verdicts. Two keys are new (`fse`). Two moved, both `cs14`, decline to commit, and the cause is finding 3, not the oracle. No other verdict moved.

### 3. The collision cells (and older cells) masked one another

**Place cells.** Each now has a member of its own name: `ModTail`, `ModuTail`, `NsTail`, `Tip`, `CsTail`, `Cs14Tail`, `OwnTail`, `CmTail`, `MswTail`, `MsiTail`, `DupTail`, `GenTail`, `CaseTail`, `SelfTail`, `FseTail`, `OwnuTail`. That moved one cell:
- **`cs14`** went from decline to commit on both calls, which agrees with FCS (`Pcs14`, and an error on `("abc")`).
- Its decline had come from the other cells' `Tail` extensions in `StaticOverload.Cs`, not from its own C# 14 block. The block's implementation static is not marked as an extension, so the index never counted it.
- Round 1's report said the reader records a C# 14 block "the same" as a C#-style method. **That was wrong**, and was hidden by this masking.

**The main grid's opened-extension cells** (`_xmo`, `_xpo`) were in one probe that opened `StaticOverload.Ext`. Every cell's `[<AutoOpen>] module X<key>` declared `Tail` there, so any one could have decided another's call. I didn't run the per-cell mutation before the split, so that masking is reasoned, not observed. Now:
- each extension module is in a namespace of its own, `StaticOverload.Ext.<key>`;
- each opened cell has a probe of its own that opens only that namespace.

No manifest line moved.

**Proved cell by cell.** I added a temporary hook in `ExtensionOwner::declares`, removed before committing: `MUT_EXCLUDE=<container>` treats that one container's sites as the owner's own, and `MUT_COUNT=<container>` never excludes them. Then I ran the grid once per container:

| Container broken | What moved |
|---|---|
| `Pcm` (`cm`'s `PcmModule`) | **only** `cm out ("abc")` wrong: we name `StaticOverloadCs:Pcm`, FCS `StaticOverloadFs:PcmModule` |
| `Pmsi` (`msi`'s `PmsiModule`) | **only** `msi out ("abc")` wrong: we name `StaticOverloadFs:Pmsi`, FCS `StaticOverloadFs:PmsiModule` |
| `PCASE` (`case`) | **only** `case out ("abc")` wrong: we name `StaticOverloadCs:Pcase`, FCS `StaticOverloadFs:PCASE` |
| `Pmsw` and `PmswModule` (`msw`), `Pdup` (`dup`), `Pgen` (`gen`) | **nothing**: see below |
| `XPmod` (`mod`) | only `mod out ("abc")` wrong |
| `XPns` (`ns`) | only `ns out ("abc")` wrong |
| `XPasm` (`asm`) | only `asm out ("abc")` wrong |
| `XPmodu` (`modu`) | only `modu`: both calls decline → commit (FCS errs on `("abc")`, binds `Pmodu` on `(1)`; our decline was a cost) |
| `PcsExt` (`cs`) | only `cs`: both calls decline → commit (the same) |
| `Pcs14Ext` (`cs14`) | nothing: not an extension site, as above |
| `Pself` (`self`), counted | only `self`: both calls commit → decline |
| `Pfse` (`fse`), counted | only `fse`: both calls commit → decline |
| each of `XF1e_n_pub_xmo`, `XF1e_n_pub_xpo`, `XF1m_n_pub_xpo`, `XF1p_n_pub_xmo`, `XF1p_n_pub_xpo` | only that cell's own lines: decline → commit, where FCS binds the type's own |
| `XF1m_n_pub_xmo` | only that cell's two `("abc")` calls wrong: we name `DF1m_n_pub_xmo`, FCS `XF1m_n_pub_xmo` (a run with a wrong answer stops before the manifest diff, so lines that only moved are not listed in these rows) |
| `XC1f_n_pub_xmo`, `XC1f_n_pub_xpo` | nothing: a field never declines here, so the extension is not its cause |

The hook matches a site's last container segment, which the index holds canonical (`Module` suffix and arity dropped), so `Pcm` selects `PcmModule`'s site. I ran `cm`'s, `msi`'s and `msw`'s modules both ways; only the canonical spelling moves anything.

**Cells that can't observe the exclusion:** `msw`, `dup` and `gen` decline whatever the exclusion says, before the extension gate is asked. Every segment of their paths is `Deferred`, the namespace head `UnboundName`. Each head `P<key>` names a module (or `Pgen<'T>`) and a type at one path in two assemblies, or at two arities, and the rooting walk declines that contest (`ContestedRooting`). So:
- no exclusion rule can make them wrong, including round 1's canonical-path rule;
- they can't be split to observe it, since the name collision that defines them is the contest.

They stay as cells that pin FCS's answers there.

**Not checked cell by cell:** the main grid's base-chain cells. Their cause is the base-member check, not an extension, and each has a chain of its own (`D<key>`, `B<key>`, `M<key>`), so cells cannot see one another's members. The kind cells hold no extensions.

### Round 3's gate

Every command was run on `49e15dc` under `nix develop`, with tests under `setpriv --bounding-set=-dac_override,-dac_read_search`. The container restarted partway through; the gate was resumed from the sema tests, and every step before that had already passed on this tree.

| Command | Result |
|---|---|
| `cargo fmt --check` | ok |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `cargo clippy -p borzoi-sema --lib -- -D warnings` | ok |
| `cargo clippy -p borzoi-assembly --lib -- -D warnings` | ok |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-sema` (and without features) | ok |
| the same for `-p borzoi-assembly` | ok |
| `cargo test -p borzoi-assembly` | ok: 592 unit, 497 integration (7 ignored) |
| `cargo test -p borzoi-sema` | ok: 371 unit, 1926 integration (40 ignored) |
| `cargo test -p borzoi` | ok: 787 passed (29 ignored) |
| `cargo test -p borzoi-corpus-diff --lib` | ok: 105 passed |
| `bash tools/ci/corpus-sweeps.sh sema lsp` | ok, every step; no manifest moved |
| `bash tools/ci/project-corpus-gate.sh` (every step) | ok |

The only manifest change is `static_overload_grid.txt`, described above.

Counts, against round 2's:

| | Round 2 | Round 3 |
|---|---|---|
| Project corpus matches | 18489 project, 8244 assembly; 0 divergences | 18489 project, 8244 assembly; 0 divergences |
| Handler probes | 0 divergences | 0 divergences |
| `resolve-diff` | 22895 match, 0 diverge, 5 alt-binder; 12843 of 16355 assembly-target uses | the same |
| `infer-diff` | 621 expression + 931 binder agree, 0 diverge | the same |

## Round 2: the review's two findings

### P1: an extension site was excluded by name, not by identity

**The fault.** An extension site counted as the owner's own member when its canonical path equalled the owner's. That path drops `Module` suffixes and generic arities, so a module `CalcModule` (or a module `Calc`, or a generic type `Calc<'T>`) read as `Calc` itself. Its extension was then not counted, and the type's own static committed where FCS binds the extension.

**The fix.** A site is the owner's only when it is one of the owner's own methods, by handle:
- the same assembly, by the env's per-DLL `AssemblyId`;
- each method the site names is one of the `MethodDef` tokens physically declared on the owner (`Entity::method_def_tokens`).

This needed the existence index to record, for each method it marks as an extension in the `TypeDef` layer, its `MethodDef` token (`ExtensionRow::method_tokens`, in `borzoi-assembly`). A pickle-layer site has no token, so it is never excluded: it always counts. An F# optional extension is declared in a module, never in the type, so it can't be the owner's own. A non-optional F# `[<Extension>]` member of the type itself is in the `TypeDef` layer too, where its token excludes it. Its pickle row still counts, so it declines: a cost, which no cell or corpus count showed. An entity with no `AssemblyId` (an env built from entities, as tests build it) has no owner identity, so nothing is excluded for it.

**The collision grid** (`static_overload_grid` place cells; FCS's binding for `("abc")` and `(1)`, then ours):

| Cell | Extension's container, against the owner `P<key>` | FCS `("abc")` | FCS `(1)` | Resolver, inference |
|---|---|---|---|---|
| `cm` | `[<AutoOpen>] module PcmModule`, other assembly | `PcmModule` | `Pcm` | decline, decline |
| `msw` | `module Pmsw`, `ModuleSuffix` written (compiles `PmswModule`), other assembly | `PmswModule` | `Pmsw` | decline, decline |
| `msi` | `module Pmsi` beside F# `type Pmsi`, suffix implied, same assembly | `PmsiModule` | `Pmsi` | decline, decline |
| `dup` | `module Pdup`, same full name as the C# type, other assembly | `Pdup` (the module) | `Pdup` | decline, decline |
| `gen` | `type Pgen<'T>` holding a C#-style `[<Extension>]` of `Pgen` | error | error | decline, decline |
| `case` | `module PCASE` against `Pcase` | `PCASE` | `Pcase` | decline, decline |
| `self` | `static class Pself`, whose one static, `SelfTail`, is its own extension method of `int`; the probe opens its namespace | error | `Pself` | commit, decline |

- **`gen`:** FCS errors on both calls, not only `("abc")`. I read this as F# not taking a type with no `<_>` for the generic one in this position, and haven't looked further.
- **`case`:** names that differ only in case do collide in F#: FCS binds `PCASE`'s extension. The index compares case-sensitively, so this cell never depended on the exclusion.
- **`self`:** the cell for the exclusion still working. Its first version observed nothing, which I found by mutating `declares` to answer `false` (exclude nothing) and seeing the grid still pass. Its probe opened no namespace, so the extension was never in scope. With `open StaticOverload.Cs` added, it declined, but because every other cell's `Tail` extension sits in that namespace too. Its member is now `SelfTail`, a name no other cell declares (what `PlaceCell::member` is for).
  - With that, `declares` answering `false` turns both `self` lines from resolve commit to resolve decline, so the cell fails. Reverted.
  - **Inference declines it.** `ExtensionScope::decline` asks `extension_named_in_scope` with no owner, so a C#-style container's own extension method counts against a type-qualified call on that container. This is on `main` already, not part of this change; it costs a decline, never a wrong answer. The grid records it (`self ... | resolve commit | infer decline`). Giving inference the same `ExtensionOwner` exclusion would turn it into a commit; I left it as a finding, since the review asked for the resolver's exclusion.

**Mutation.** `ExtensionOwner::declares` made to answer `true` (exclude every site, a superset of the old path rule): `static_overload_grid` gives 8 wrong. Among them are `cm out ("abc")` (we name `Pcm`, FCS `PcmModule`), `msi out ("abc")` and `case out ("abc")`, and the earlier `mod`, `ns`, `asm` and `F1m_n_pub_xmo` cells. The old rule excluded `cm`, `msi`, `msw`, `dup` and `gen`. `msw` and `dup` decline for another reason under both rules. Reverted.

**The same mistake nearby.** Every use of `canonical_path` or `canonical` in an equality or membership test in `assembly_env` and `resolve`. `canonical_path` is private to `assembly_env/existence.rs`, and nothing in `resolve` strips a `Module` suffix. Where two entities share a canonical path, each use errs as follows:

| Use | What it answers | If two entities share the path |
|---|---|---|
| `holds_nothing_at` (`prefixes.contains`) | nothing at or under the path | holds something more often: a lost "absent" claim, a decline, never a wrong answer |
| `names_namespaces_only` (`entities.contains` per prefix) | every prefix is a namespace | false more often: a decline |
| `lends_a_short_name_under` (the `children` tree, keyed canonically) | an auto-open chain may lend the name | the merged children answer true more often: a decline |
| `lends_extensions_through_an_abbreviation` | a container lends extensions | true more often: a decline |
| `extension_named` and `static_extension_beside_in` (`site.namespace == container`, `site.container.starts_with`) | an extension site is under a container in scope | matches more sites: a decline |
| `extension_named_beside`'s owner exclusion (removed) | the site is the owner's own | **excluded a real extension: the wrong answer fixed here** |
| `extension_named_anywhere_beside`'s owner exclusion (now by `ExtensionOwner`) | the same | **the same, fixed here** |

Each surviving use over-approximates presence, so a shared path costs a decline and never names a wrong target. So I have no further findings to file. The test-only `canonical` in `infer/extension_scope.rs`'s tests mirrors the index's spelling and decides nothing.

### P2: the scope was rebuilt for every call

**The fault.** Each eligible static lookup cloned every namespace and `open` so far, repeats included. The query then canonicalised each one again.

**The fix.** The resolver keeps one `StaticExtensionScope` per file (`Resolver::static_extension_scope`), holding:
- every path once;
- its canonical form once;
- whether any container lends through an abbreviation.

It's seeded once with the env's implicit opens and assembly-level auto-opens, then with the root. Before each query it takes in only what `Output::namespace_paths` and `Output::open_extension_namespaces`, both append-only, gained since the last query. A path already held costs one hash lookup. The query walks the canonical containers directly (`ExistenceSet::static_extension_beside_in`).

**Held by a count.** `resolve::static_scope_cost` (a unit test, since the counter is `cfg(test)`) resolves m sibling modules, each `open Demo` plus a call, then one module with n calls to `Calc.Zero`. It counts the paths the scope canonicalises, and checks that every call commits:

| Run | Result |
|---|---|
| (n, m) = (8, 4) | the base count, 12 commits |
| (8n, m) | the same count |
| (n, 8m) | the same count |
| Mutation: the scope rebuilt per call | 340 against 60 at 8n: fails |
| Mutation: paths no longer deduplicated | 37 against 9 at 8m: fails |

Both mutations reverted.

### Round 2's gate

Run by one script on `ca4d587` (round 2 before its last three fixes, below), in this order:

| Command | Result |
|---|---|
| `cargo fmt --check` | **failed**: formatting only, in `existence.rs`, `assembly_env.rs` and `resolve.rs`. Fixed with `cargo fmt` |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `cargo clippy -p borzoi-sema --lib -- -D warnings` | ok |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-sema`, and without `--all-features` | ok, ok |
| `cargo clippy -p borzoi-assembly --lib -- -D warnings`; its doc without features | ok, ok |
| `cargo test -p borzoi-assembly` | ok: 592 and 494 passed |
| `cargo test -p borzoi-sema` | **one failure**: `assembly_env::extension_view_guard::extension_queries_read_no_public_only_lookup` ("reached only {}"). The guard finds the view's methods by the literal `impl ExtensionView<'_> {`, which I had renamed `impl<'a> ExtensionView<'a>`. It then found the literal inside the guard itself and walked nothing. Fixed by searching for the new header; the guard then reaches the view's callees and passes. The integration binary: 1925 passed, 40 ignored |
| `cargo test -p borzoi` | ok: 1201 and 787 passed |
| `cargo test -p borzoi-corpus-diff --lib` | ok: 104 passed |
| `bash tools/ci/corpus-sweeps.sh sema lsp` | ok, every step; no manifest moved |
| `bash tools/ci/project-corpus-gate.sh` (all 8 steps) | ok |

Counts, against round 1's:

| | Round 1 | Round 2 |
|---|---|---|
| Project corpus matches | 18489 project, 8244 assembly | 18489 project, 8244 assembly; 0 divergences |
| Handler probes | — | 0 divergences |
| `resolve-diff` | 22895 match, 0 diverge, 5 alt-binder | the same; 12843 of 16355 assembly-target uses match, as before |
| `infer-diff` | 621 expression + 931 binder agree, 0 diverge | the same |

**After the gate**, three changes went into the commit (`f2eb18f`):
- the `cargo fmt` fix;
- the guard's search literal;
- the `self` cell, as above. Its two manifest lines moved: `infer commit` became `infer decline`, for the reason given there.

After them I reran these, all ok:
- `cargo fmt --check`;
- workspace clippy;
- sema's featureless clippy;
- sema's doc;
- `cargo test -p borzoi-sema --lib` (371 passed);
- `--test all static_overload_grid::`, the only group that builds the changed fixture.

I didn't rerun the rest of the gate: none of these changes alters non-test code apart from formatting.

**`main`** moved to `2834e28` during the gate (#2204, #2210, #2211, #2217). I didn't rebase, following your rule. The commit merges with it without conflict (`git merge-tree`). The only overlap is #2211, in `borzoi-assembly`'s reader, which bounds how much parsing copies. It doesn't touch `existence.rs` or how a method's token is read.

## Round 1
- **Rebase:** onto `3f53b85` (#2192's head) was clean. The full gate below ran there, on `83ccfc7`. `main` then moved twice: to `3f2be33` (#2192 merged, plus #2183 and #2187), then to `5a99959` (#2186, and a parser change in `cst`), then to `9f8a24a` (#2203). All three rebases were clean. After the first two, fmt, clippy, sema's featureless clippy and the `borzoi-sema` and `borzoi` tests were rerun. After the third, fmt, clippy and the `borzoi` tests were rerun, but not `borzoi-sema`'s: #2203 touches no file that sema's build reads. In `cst` it changes only tests, and sema doesn't depend on `msbuild`, the new `generator` crate or `lsp`. Results are under Cost. The sweeps and the project gate were not rerun after either rebase.
  - An earlier rebase onto `9dde7fa` conflicted only in the F# fixture source (`fs_source`). Both sides were kept: the kind cells' declarations first, then the extension namespace.
  - Its one other fault: `probe_source` runs twice, once with the extensions opened and once without, and the kind cells were probed in both. They now go only in the file that opens nothing.

## The rule

Where the walk would commit a referenced **type's** own static (a module's is unchanged), it asks, by the member's own name, whether an extension of that name may be declared where the use could see it. If so, it defers. **These are the inputs inference's extension-scope gate (`ExtensionScope`) already reads**, so both surfaces now ask one question:

- **Referenced assemblies.** The namespaces in scope at this point of the walk:
  - the root;
  - the file's namespaces, with their ancestors;
  - the namespaces its certified `open`s bring;
  - the implicit and assembly-level auto-opens.

  Any `open` the walk can't enumerate counts as well, and then an extension of the name anywhere declines.
- **This file:** every static extension name its text declares, anywhere in the file, scope-blind (`OwnExtensions`, read syntactically along with the parse's recovery).
- **Earlier files:** the union of their names, which the fold already threads. A committed type static of such a name is withdrawn when the file is stamped (`withdraw_statics_preceding_extensions`).
- **Exempt:** fields.
- **Not counted:** an extension declared inside the type itself.

## Where F# looks for an extension, what our code reads, and which cell shows it

The coordinator's question, answered place by place. "We" means both the resolver and inference, unless a row says otherwise. Every `static_overload_grid` cell below is gated on both surfaces, and `augmentation_head_grid` grades the resolver.

| Place F# looks | What our code reads | FCS, in the cell | Cell |
|---|---|---|---|
| **A module opened by name** (`open N.M`) | An assembly module's `open` is outside the certified domain, so it is unenumerated, and an assembly extension of the name **anywhere** declines (`static_extension_beside_anywhere`) | `("abc")` binds the extension, `(1)` the type's own; we decline both | `static_overload_grid` `mod` |
| **A module not opened, in an opened namespace** | The opened namespace's **whole tree**, auto-open or not | `("abc")` is an error; `(1)` binds the type's own; we decline both. A cost. | `modu` |
| **An `[<AutoOpen>]` module of an opened namespace** | the same | binds the extension where opened, the type's own where not | the `_xmo`/`_xpo` (opened, decline) and `_xmu`/`_xpu` (not opened, commit) cells |
| **The enclosing namespace** (`namespace A.B` or `module A.B.M`) | `namespace_paths`: `A` and `A.B`, every namespace the file declares so far | binds the extension; we decline | `ns` |
| **An assembly-level `[<AutoOpen>]`**, of a module or a namespace | `auto_open_bases`: every assembly's, FSharp.Core's included | binds the extension; we decline | `asm` (module-shaped) |
| **C#-style extension method** (`static T M(this X x, …)`) | The reader records every `TypeDef` row of an `[Extension]` container as reachable by either call shape (`instance: None`), so it declines a type-qualified call | FCS never reaches it from `X.M`: `("abc")` is an error, `(1)` binds the type's own. Our decline is a cost. | `cs` |
| **C# 14 static extension block** (`extension(X) { static … }`) | the same | FCS does not reach it either: `("abc")` is an error. Our decline is a cost, but would already stand if a later F# reached it. | `cs14` |
| **The type's own augmentation in the same file** | `OwnExtensions`: every static extension name the file declares, anywhere, scope-blind | in scope: binds the extension, we decline; out of scope: the type's own, we decline (a cost) | `own`, `ownu`; `augmentation_head_grid`, 684 cells over heads, containers, placements and call spellings |
| **The type's own augmentation in an earlier file** | The fold's union of earlier files' names, scope-blind, withdrawn at stamping | binds the extension where in scope | `augmentation_head_grid`'s `LaterFile` and `LaterFileUnopened` cells |
| **An extension declared inside the type** (a C#-style container's own static, an intrinsic augmentation) | One of the type's own members, so not counted | the container's own static | `extension_visibility_matrix`'s `ExtType.CsStyle` and `Exts.Doubled` cells |

**What the question found.** Before this round, the resolver read the project side differently from inference:
- **Readable text:** through the augmentation-head shadow, which follows a head as written.
- **Unreadable text:** through a "doubt" set.

`augmentation_head_grid` had 35 cells, excused as #1320, where the resolver named `Demo.Calc`'s intrinsic `Zero` while FCS bound the project's extension:
- a head reached through an `open` or the enclosing namespace;
- a qualified head used outside its module.

2114b, as ported, left them wrong. Reading the project side as inference does closes all 35. The grid's `unclaimed` excuse is gone, so any wrong commit now fails it.

Inference already declined those 35 cells, because it reads the same scope-blind names.

**The assembly side's reading is by name.** An extension of a name in scope declines `X.Name` whatever `X` the extension extends. That is why the `asm` cell's member is called `Tip`. An assembly-level auto-open is in scope in every probe, so a `Tail` there declines every `Tail` call in the grid: 340 manifest lines moved when I first planted it under that name. Sound, but blind to the receiver; inference's gate is the same.

## Mutations

Each mutation was run against `static_overload_grid` and `augmentation_head_grid`, then reverted.

| Mutation | Result |
|---|---|
| `OwnExtensions` keeps only the names the file cannot read, as before | `augmentation_head_grid`: 31 failures over 684 cells (wrong targets at the call). `static_overload_grid`: 1 wrong, `own out ("abc") [resolve]: we name Pown, FCS {"XPown"}` |
| The fold no longer withdraws for earlier files' names | `augmentation_head_grid`: 4 failures, the `LaterFile` cells (Anonymous, AutoOpenModule) |

## Cost

Every step was run under `nix develop --command`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`, on `83ccfc7` (this commit on `3f53b85`):

| Step | Result |
|---|---|
| `cargo fmt --check` | ok |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `cargo clippy -p borzoi-sema --lib -- -D warnings` | ok |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-sema`, and featureless | ok, ok |
| `cargo test -p borzoi-sema --no-fail-fast` | 1925 passed, 0 failed, 40 ignored |
| `cargo test -p borzoi --no-fail-fast` | 784 passed, 0 failed, 29 ignored (+ 1 and 3 in the other targets) |
| `cargo test -p borzoi-corpus-diff --lib` | 104 passed |
| `bash tools/ci/corpus-sweeps.sh sema lsp` | all ok; no manifest moved |
| `bash tools/ci/project-corpus-gate.sh resolution` (the `resolution` step only; round 1's report said the whole script, which was wrong) | ok |

**Both corpora, against 2114 (`9dde7fa`, gate `cost9`):**

| Measure | 2114 | 2114b |
|---|---|---|
| Project corpus matches | 18489 project, 8244 assembly | 18489 project, 8244 assembly |
| Project corpus divergences | 0 | 0 |
| Handler differential | 0 divergences | 0 divergences |
| `resolve-diff` (FCS's own sources) | 22895 match, 0 diverge, 5 alt-binder | 22895 match, 0 diverge, 5 alt-binder (the known ones) |
| `resolve-diff` assembly-target uses | 12843 match of 16355 | 12843 match of 16355 |
| `infer-diff` | 621 expr + 931 binder agree, 0 diverge | 621 expr + 931 binder agree, 0 diverge |

So the cost on both corpora is nil: every count is the same as under 2114 (I compared counts, not use by use). The whole cost is in the grids: 107 `augmentation_head_grid` commits of the intrinsic `Demo.Calc.Zero` (scope-blind, they were right) and the `modu`, `ownu`, `cs`, `cs14` and `mod (1)` place cells.

**After the rebase onto `3f2be33` (`10b6111`):** fmt, clippy and sema's featureless clippy ok. `borzoi-sema`: 1925 passed, 0 failed, 40 ignored (+ 1194 unit). `borzoi`: 786 passed, 0 failed, 29 ignored (+ 370, 1 and 3).

**After the rebase onto `5a99959` (`12dc9d0`):** fmt, clippy and sema's featureless clippy ok. `borzoi-sema`: 1925 passed, 0 failed, 40 ignored (+ 1200 unit). `borzoi`: 786 passed, 0 failed, 29 ignored (+ 370, 1 and 3).

**After the rebase onto `9f8a24a` (`248dcb9`):** fmt, clippy and sema's featureless clippy ok. `borzoi`: 787 passed, 0 failed, 29 ignored; its other targets passed.

## Also fixed in this commit

- `static_extension_may_join` had been inserted between `owned_deferral` and its doc comment, so it took that doc and `owned_deferral` lost its own. Each now has its own.
- `ExtensionDoubt` is renamed `OwnExtensions`, since it now holds everything the file declares.
- `FoldState::doubt` and `FileSurface::extension_doubt` are gone: the fold withdraws by the full union it already threads.

## Worth knowing

- **Possible narrowing:** C#-style containers. FCS reaches neither a classic extension method nor a C# 14 static block from `X.M` (`cs`, `cs14`), yet the reader records every `TypeDef` row as reachable by either call shape. I left it: it is the shared index's reading, and inference's instance gate uses it.
- **The test helper and the `autoopen_env` gap rows** are unchanged from the earlier report. `resolve_clean_project` gives clean files the empty recovery report. The 11 matrix cells whose environment's extension index can't be read now decline and are pinned as `KNOWN_GAPS`.
- **The companion corpus:** its 17 EXTENSION_OVERLOAD wrong answers become declines, and no row becomes wrong.

## Not run

Codex (BRIEF.md).
