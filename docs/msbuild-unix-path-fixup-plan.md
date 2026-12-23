# MSBuild's unix path fixup (`MaybeAdjustFilePath`)

> Found by the E0 decoder differential in `docs/completed/msbuild-escaped-value-plan.md`,
> on its first run against real MSBuild. It is **not** an escaping bug and does
> not belong to that stack: it is a separate, host- and cwd-dependent
> normalisation.

> **Status:** P0 (#948), the P3 keystone (#953) and the expansion stage
> (#987) have landed. The keystone needed only *two path functions* —
> `[System.IO.Path]::Combine` and `IsPathRooted` — to stop declining on
> backslash and instead commit cwd-independently, which is all the SDK chain's
> fixup-ambiguity ever reaches. The expansion stage models the fixup on every
> expansion, asking a relative probe in the folder the build is taken to
> start in (#993). Item metadata is what remains (below).

## The behaviour (reference)

On **non-Windows hosts only**, MSBuild's expander passes every expanded piece
through `FileUtilities.MaybeAdjustFilePath` (`Expander.cs:186,225,229`;
`FileUtilities.cs:608`). For a piece that

- is not empty, and does not start with `$(`, `@(` or `\\`, and
- contains a `\`,

MSBuild converts **every** `\` to `/` *and collapses runs of slashes*
(`CollapseSlashes`, a `[\\/]+` → `/` rewrite — so `a\\b` and `a\/b` both become
`a/b`), then keeps the rewrite **iff the result "looks like a unix file path"**
(`LooksLikeUnixFilePath`, `FileUtilities.cs:718`): its first segment exists **as
a directory**, probed with `Directory.Exists(Path.Combine(baseDirectory, seg))`.

The `baseDirectory` is the load-bearing part, and it differs by call site:

| call site | `baseDirectory` | decidable by us? |
| --- | --- | --- |
| property values (`Expander`'s builder) | **`""` → the MSBuild process's current working directory** | In the folder the build is taken to start in |
| item metadata (`LazyItemOperation.cs:215,252`) | the containing project's directory | Yes |

So **the evaluated property table is not a function of the project text**: the
same project evaluates differently depending on the directory `dotnet build` was
invoked from. The walk takes the build to start in the project's own folder, or
in the one its caller supplies, and claims nothing about a build started
elsewhere (#993). An *escaped* backslash is invisible to the fixup (`.%5cx`
keeps its backslash where `.\x` would not): the fixup runs on escaped text,
upstream of unescaping.

## Why declining is wrong (reference)

"A backslash-bearing property value is ambiguous, so decline it" would poison
the SDK chain: `Microsoft.Common.props` writes `<BaseIntermediateOutputPath …>obj\</…>`
(one of ~46 backslash-bearing SDK property writes), and `BaseIntermediateOutputPath`
feeds `MSBuildProjectExtensionsPath`, which discovers the `NuGet.props` →
`Directory.Packages.props` chain. Declining it would take package resolution down
for every project — to fix a divergence with no consumer-visible consequence:
`obj\` and `obj/` name the same directory once used as a path, and we normalise
separators at every path use. The ambiguity is real but usually **immaterial**.

The model that follows: for each eligible piece the fixup has exactly **two**
possible results (probe hits ⇒ `converted`, misses ⇒ `raw`). Evaluate the
consumer under each world and commit iff they agree. Path uses are provably
immaterial (both worlds normalise to the same `Path::components()`), conditions
bracket ≤ 2^k worlds and commit on unanimity, exact-value consumers degrade only
on genuine disagreement. A key refinement the keystone forced: a fixup-eligible
piece consumed *through a path function* collapses its two worlds back to one
(`Combine`'s result crosses an expansion boundary and meets `MaybeAdjustFilePath`
again), so a value whose worlds agree is *committed determinate*, not degraded.

## Landed stages (one line each)

- **doc** (#928) — pin the behaviour against real MSBuild and plan the response.
- **P0** (#948) — `properties/path_fixup.rs`: `fn worlds(value) -> Option<String>`
  (the eligibility + `\`→`/`/slash-collapse rewrite, ported from `FileUtilities.cs`
  with citations), plus the two-cwd `path_fixup_diff.rs` oracle that runs `dotnet
  msbuild` from a hit-cwd and a miss-cwd and asserts our two worlds bracket both
  answers exactly. Inert on Windows.
- **P3 keystone** (#953) — the fixup-ambiguity in the MSBPEP chain never reaches a
  *stored* exact value; it is consumed entirely inside two functions whose
  committed answer is cwd-independent (oracle-pinned both cwds, guarded by the
  two-cwd expression differential in `path_fixup_diff.rs`):
  - `[System.IO.Path]::Combine` converts a **live** backslash unconditionally, so
    `combine_path` (joins with `/`, rewrites each part) *is* the answer; the old
    "declines any backslash-bearing part" guard was removed. An **escaped** `%5c`
    survives as a literal `\` that `combine_path` cannot represent, so the shared
    path-arg layer (`eval_exact_path_arg`) declines it *for Combine only* (flag
    `reject_escaped_backslash`). `NormalizePath`/`GetDirectoryNameOfFileAbove`
    normalise via `GetFullPath` (converts a backslash however spelled) and keep
    committing.
  - `[System.IO.Path]::IsPathRooted` commits every **non-leading** backslash
    (rootedness is fixed by the first character, which the fixup leaves alone) and
    declines only a **leading** one (a live `\a`→`/a` is indistinguishable from an
    escaped `%5ca` once decoded).

  This pins `MSBuildProjectExtensionsPath` to `<projdir>/obj/`, keeps
  `walk_opaque` from latching at the `Common.props` import gate, un-ignores
  `tests::msbuild_project_extensions_path_normalises_the_obj_default`, and drops
  the `sdk_style_netcoreapp_fsharp_implicit_dependencies_match_msbuild` Stage-C
  fixture **270 → 52** causes (the `TargetPlatformVersion`/`PublishAot`/
  `RuntimeIdentifier`/`TargetsNet*` cascades were all collateral of this one
  decline). No world-set, provenance bit, or table degradation was needed.
- **Plain imports** (#903) — a `\` a property supplies to `<Import Project>`
  (the attribute's own are `/` already, by `FixFilePath`). MSBuild opens
  `FixFilePath(GetFullPath(dir/expansion))`: it collapses `..` over `/` alone,
  so a `\` the fixup kept is a name character there (`q\..\../..` pops
  `q\..\..` whole), and the kept spelling is the duplicate-import key
  (`zz\..\T.props` imports an already-imported `T.props` again). Each piece's
  fixup only rewrites slashes, so when the *whole* expansion's probe hits, the
  path is lexically the expansion with every `\` a `/` whatever the pieces did.
  `unix_adjustment_rewrites` asks that probe of `path_fixup::adjust`, a
  relative segment's in the folder the build is taken to start in, and the
  walk commits where it hits, or where no spelling the fixup can leave opens
  another file (`adjustment_is_immaterial`), and declines the import
  otherwise. The pieces'
  decisions are not modelled; `sdk_import_project_path_diff` holds the served
  walk to MSBuild started in the project's folder, and the walk given each of
  three starts to MSBuild started there.
- **Expansions** (#987) — `properties::substitute` adjusts each piece (a
  literal run, a reference's value) and then the whole value, as MSBuild's
  `SpanBasedConcatenator` and `ExpandIntoStringLeaveEscaped` do
  (`path_fixup::adjust`). A probe of `.`/`..` hits, an absolute one is asked
  through `observed` (`dotnet_io`'s `Directory.Exists` /
  `FileOrDirectoryExists`), and a relative one turns on the working directory,
  which an evaluation that may read the disk takes to be the folder the build
  starts in: the project's own, or one its caller supplies (#993,
  `Observer::started_in`). It asks there, through `observed`.
  A value MSBuild stores without expanding it — a global, the environment, a
  toolset or reserved name, a task output (`properties::Origin::Seed`) — keeps
  its `\` until a read adjusts it: `MSBuildUserExtensionsPath`, the host's
  `$(LocalAppData)` joined with `Microsoft\MSBuild`, reads as
  `…/Microsoft/MSBuild`. On the path that asks no file system
  (`parse_fsproj`), a seed's backslash that meets a relative probe, and any
  absolute probe, declines (`PathAdjustmentUndecided`), and project text's
  relative probe is taken to miss. A condition operand is expanded, and adjusted, only when
  MSBuild's scanner saw something to expand in it. Before that, MSBuild's
  `FixFilePath` turns each `\` written in an import's `Project`, SDK or plain,
  and in the argument of a condition's `Exists` or `HasTrailingSlash`, into
  `/` on Unix (`path_fixup::fix_file_path`), for every reader of the text: the
  walk following the import, the rejection judgement, and the condition
  evaluator and its judges. An SDK import written rooted that keeps a `\` a
  property or an escape supplied declines, since MSBuild's `..` there pops
  the segment the `\` joins. Targets run in the project's
  directory, so the executor declines every relative probe
  (`substitute_declining_relative_probes`), and so does a condition decided
  with no file system (a `<When>` after an undecided one, a gate judged
  without its directory). `path_fixup_expansion_diff` runs MSBuild from the
  project's directory, with and without the relative segments, and from four
  unrelated directories (holding none, every one, and each alone), over
  generated values × sources × read sites (body, condition, `Exists`, property
  function, a `Compile` include or glob, a generic item's identities beside a
  `Remove`, and three rejection shapes: an indexer past the end, a coercion,
  a gate over a coerced write). Each claim is held to one start: the served
  walk's to the project's own directory, a supplied one's to that directory,
  and the walk that reads no disk's to the directory holding no segment. The
  fresh-seed soak holds every commit so. The fixed-seed sweep
  (`fixed_seed_sweep_regresses_nothing_main_answers`) does too, and
  pins each wrong claim the baseline walk shares
  (`tests/manifests/path_fixup_pins.txt`) against that walk's claims over the
  same points (`tests/manifests/path_fixup_baseline.txt`, recorded by
  `tools/path-fixup-baseline.sh <merge base>`): a claim wrong where the
  baseline was right or declined fails it. Each pin names the directories
  MSBuild contradicts it from. The pins sit at the rejection-shaped sites,
  which meet #1097's wrong answers. The SDK's trusted `obj\` and `bin\` are
  held to the same contract
  (`sdk_output_paths_moved_by_the_startup_directory_are_pinned`). A build
  started elsewhere than the project's folder (a solution's, a referencing
  project's: MSBuild uses one start for a whole build) is outside the claim.

The three superseded stages — the original P1 (conditions bracket the worlds),
P2 (exact-value consumers degrade), and their "scan the evaluated property table"
framing — are superseded by asking each probe where the build starts. They were wrong to
treat fixup-ambiguity as a property of the *final evaluated string*; it is a
property of the *derivation*.

## Still to do

### The collapse rule (reference)

**The collapse rule — pinned (#78).** `path_fixup_diff.rs`'s
`the_fixup_collapse_rule_is_pinned` evaluates one table of bodies with
`dotnet msbuild` from three working directories (one holding the first
segments, an empty one, and one holding a different set) and asserts every
value. On SDK 10.0.401 it shows:

- **Two passes, not one.** A property value meets `MaybeAdjustFilePath` once
  per literal piece as it is built, *and then once more as a whole*. Each pass
  converts iff the first segment of what *it* sees exists under the working
  directory. The per-piece pass is why `a\x;$(Empty)b\y` is `a\x;b/y` where
  only `b/` exists. The whole-value pass
  is new: with `R` stored raw as `obj\`, `x$(R)` is `xobj/` where `xobj/`
  exists and `obj/` does not, and `q\$(R)` is `q/obj/` where `q/` exists. So a
  provenance model must bracket each piece *and* the composed result. The
  worlds of a value are not a product over its pieces alone.
- **A splice carries what its property stored**, having passed both passes
  where it was written. `$(R)` is `obj/` from a directory holding `obj/`
  because `R` was stored converted there.
- **Path functions collapse.** `System.IO.Path`'s `Combine`,
  `GetDirectoryName` and `GetFullPath`, and `[MSBuild]::NormalizePath`, convert
  their arguments' backslashes whatever the working directory.
  `GetDirectoryName('obj\x')` is `obj` from every directory; on Linux it would
  be empty for the unconverted argument. So their results have one world, which
  is why `Combine` converts under a missing root.
- **Other functions do not.** `String.Concat`, `String.Copy` and a `Replace`
  on a splice return text that the whole-value pass then probes, so they keep
  two worlds.
- **A literal absolute path stays raw** under a missing root
  (`/definitely-missing/proj/obj\`), while `$(MSBuildProjectDirectory)\obj\`
  converts, its first segment being the existing root.

GitHub's `main` no longer matches the installed SDK's `Expander` layout, so
the rule is held to the oracle and not to a source reading.

### Note on item metadata

Item metadata takes the *project directory* as its probe base, so it is fully
decidable — we can model it exactly rather than bracket it (probe the filesystem,
which the with-imports evaluator already does). Out of scope until a consumer
needs metadata exactness; recorded here so the asymmetry is not rediscovered.
