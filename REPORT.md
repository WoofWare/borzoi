# Report: 2d round 3, FsYacc's engine (#2)

**Branch:** `claude/fsyacc-engine-2d`, one commit `6b7d8b97` on `main` at `6b956d27` (2cr merged,
#2218). It starts from `76ebc329`, the parent of `refs/reviews/claude/fsyacc-engine-2d/2`, and keeps
both credit lines. The change against `76ebc329` touches `engine.rs` (doc only), `verdict.rs`
(regenerated) and `fsyacc_engine.rs`.

## P2: `ParseAssemblyCodeType` can raise

- **What `may_raise` means now:** the action may raise instead of returning. That's either
  `RecoverableParseError`, where `interpret` pops to an error state, or any other exception, where
  FCS's parse stops (FS0192).
  - Either way, nothing after that reduction is claimed. A rejection still is, because FCS's parse
    reports an error.
  - The engine itself is unchanged: it already treated `may_raise` this way.
- **The wording is widened in three places:** `REPORTERS`, `Run::uncertain_from`, and the
  generated header of `verdict.rs`.
- **`REPORTERS`:**
  - `ParseAssemblyCodeType` → may raise. It catches only `RecoverableParseError`, so the inline-IL
    parser's `failwith "parse error"` escapes.
  - `failwith` → may raise.
  - `ParseAssemblyCodeInstructions` stays unable to raise: it catches everything (`with _`).
- **New test, `an_inline_il_type_may_stop_fcs_s_parse`:** on `type T = (# "" #) member x.P = 1`:
  - `uncertain_from` is the index of the reduction of
    `tyconDefnOrSpfnSimpleRepr: opt_attributes opt_access LPAREN HASH string HASH rparen`. The test
    finds that production by its text; it is production 310.
  - The run has events after it.
  - FCS rejects the file with FS0192, which the test checks through `fcs_ast_batch`.
  - It failed when it was first run against the table that hadn't been regenerated (310 still
    `may_raise: false`), and it passes on the regenerated one.

### What moved

`verdict.rs` moves by two productions, plus the header:

```
-    (308, Reports::DependsOnValues { may_raise: false }), // tyconDefnOrSpfnSimpleRepr: opt_attributes opt_access unionTypeRepr
+    (308, Reports::DependsOnValues { may_raise: true }),
-    (310, Reports::DependsOnValues { may_raise: false }), // … LPAREN HASH string HASH rparen
+    (310, Reports::DependsOnValues { may_raise: true }),
```

- 308 moves because its action calls `failwith "huh?"`, and 310 because it calls
  `ParseAssemblyCodeType`.
- The counts are now: 167 always report (2 raise), 48 report unless a child is an error (1 may
  raise), and 157 depend on values (**25** may raise, up from 23).
- **`fsyacc_corpus.txt` doesn't move.** The `parser-corpus-diff` run with
  `BORZOI_UPDATE_MANIFESTS=1` rewrote nothing. 61 pins say `may-raise(true)` and 78 say
  `may-raise(false)`, as before. None of the 78 lists production 308 or 310, so no file graded
  as unrejected reduces either one before it becomes uncertain.

## The other ways an action can fail to return, which you asked me to check

I read every `failwith`, `assert`, `List.head`, `.Head`, `List.last` and `List.tail` in pars.fsy,
and the same in ParseHelpers.fs, at the pinned source.

**`failwith "huh?"` (pars.fsy ~2484): it can't fail on any input.**
- It sits in the `Union` branch, which runs only when no case is a `Choice1Of2` (an enum case),
  and the `failwith` is the `Choice1Of2` arm of that branch's `List.choose`.
- It's still marked may-raise, as you suggested, because the reader of the actions can't see the
  guard. So every run that reduces 308, which is every union type, is uncertain from there.
- The corpus pins show that costs nothing today. If you'd rather keep those runs certain, the
  alternative is a hand-kept list of proven-unreachable call sites. I haven't added one.

**`List.head path` (691, 1368): can't fail.** Each comes after
`if not (isSingleton path) then raiseParseErrorAt …`, so `path` has one element whenever the line
is reached. Those productions are may-raise already.

**`List.head lidwd.LongIdent` / `List.head lidwd.IdentsWithTrivia` (3879, 3882): can't fail.**
`atomicPatternLongIdent` comes from `underscoreLongIdentPat` (always prepends `_`), `GLOBAL DOT
pathOp` (prepends `global`) or `pathOp`. Every alternative of `pathOp` holds at least one ident.

**`exprs.Head` / `List.last exprs` (4743, `tupleExpr`): can't fail.** Every alternative of
`tupleExpr` builds a list of two or more.

**`List.head l` / `List.tail l` (5862, `recdExpr` with `INHERIT`): can't fail.** `l` is
`rebindRanges dummyField …`, which always puts the dummy field first, so `l` is non-empty.

**`List.last moreBindingRanges` (3356): can't fail.** It's guarded by `if
moreBindingRanges.IsEmpty then None`.

**`rangeOfLongIdent` (ParseHelpers; `lid.Head`): can't fail.** Its only caller in pars.fsy is
`exconCore`, with an `exconRepr` `path`. `path` always has at least one ident.

**The three `assert`s (2122, 2136, 2150): can't fail on any input.**
- Each checks that the `declPat` built on the line before, `SynPat.LongIdent` of `new` with one
  argument, matches `SynPatForConstructorDecl`. That holds by construction.
- **Are they compiled into the F# build we compare with?** F#'s `assert` is
  `System.Diagnostics.Debug.Assert`, which is `[Conditional("DEBUG")]`. So it's compiled out of a
  Release build. fcs-dump references the `FSharp.Compiler.Service` 43.13.101 NuGet package.
  - I'm confident, but haven't checked the DLL, that the package is a Release build.
  - Either way the asserts hold, so it doesn't change any verdict.

**ParseHelpers.fs:** besides `raiseParseErrorAt` (`raise RecoverableParseError`), the only other
`.Head` is the `rangeOfLongIdent` above.

So `ParseAssemblyCodeType` is the only real addition, and `failwith` is a conservative one.

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

```
cargo fmt --check                                                     ok
cargo clippy --workspace --all-targets --all-features -- -D warnings  ok (see note)
cargo clippy -p borzoi-cst --lib -- -D warnings                       ok
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst   ok
the same, featureless                                                 ok
cargo test -p borzoi-cst --all-features (whole suite: 1367 unit, 4214 integration)   ok
bash tools/ci/corpus-sweeps.sh cst                                    ok
tools/cst-grid-base.sh 6b956d27                                       ok (8 bases written, reverted)
```

**Note on clippy.** Workspace clippy first failed: `source::sweep` was not found in
`borzoi-oracle-harness`, though it is in the source. Cargo hadn't rechecked that crate. Its cached
check metadata was stale, with the target directory shared between checkouts after a container
restart. After `cargo clean -p borzoi-oracle-harness` it passed. The tests use separately built
artifacts, which were current.

2e comes next. It's already rebased onto this commit.
