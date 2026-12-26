# Report: #1340, parsing an assembly copies at most a fixed multiple of the file

- **Commit:** `d95b153` on `claude/bounded-copies-1340`, one commit on `origin/main` `5a99959` (round 2; round 1 was `700fce5`, reviewed as `107279b`). It was cherry-picked from `f3b9612a3` (`origin/claude/night/train-sema`) with no conflicts, and has a fresh message.
- **`main` had not solved it.** It has no `copy_budget` and no `CopyBudgetExceeded`.
- **The product change is the overnight commit's, unchanged.** This port adds the review's boundary tests and an emitter extension for them.

## The review's P2: cases at the limit

**The fault, on the port.** With the charge halved (`checked_add(bytes / 2)`), `parse_refuses_past_its_copy_budget` still refuses 27 of its 28 shapes. It fails only on `MethodDef.Signature`, by running out of its memory allowance, not by the budget. So the review was right for all but that one column, which fails by accident.

**The new test:** `parse_is_refused_exactly_past_its_copy_budget`.
- The budget is worked out in the test: `16 * len + 256 * 1024`, without calling the product.
- What a parse charges is counted from the fixture's construction: the shape with no rows' charge, plus each row's share. Row `i`'s share is the entry, plus the emitter's other names on that row (`r<i>`, and `mscorlib` for a type reference, since the emitter gives each its own `AssemblyRef`).
- For each case it finds the most rows that fit, by emitting around an estimate, since a row also grows the file and so the budget. It then checks:
  - that many rows parse, and charge **exactly** what the test counts;
  - the slack is under one row's share, so the case really is at the edge;
  - one row more is refused, with the refusal's own message.
- The cases, one per kind of entry the parse charges, plus one naming the entry by two columns:

| Case | Rows that fit | Charged | Budget |
|---|---|---|---|
| `TypeRef.Name` (a `#Strings` entry) | 34 | 557,466 | 573,440 |
| `TypeRef.Name+TypeRef.Namespace` (two columns, one entry) | 17 | 557,238 | 565,248 |
| `AssemblyRef.PublicKeyOrToken` (a `#Blob` entry) | 34 | 557,194 | 565,248 |
| `ManifestResource.Data` (an embedded resource) | 34 | 557,194 | 565,248 |

**The emitter.** `shared_entry:<columns>:<rows>:<bytes>` sets the row count and the entry's size. `<columns>` may join two with `+` where the shape names the entry by both (`TypeRef`'s name and namespace; any two of `AssemblyRef`'s). The plain `shared_entry:<column>` shapes are as before.

**Mutations** (each against the new test, then reverted):

| Mutation | Result |
|---|---|
| Every charge halved | fails: `TypeRef.Name`, 278,721 charged against 557,443 counted |
| `#Strings` entries uncharged (`owned_string`) | fails: 0 against 557,420 |
| `#Blob` entries uncharged (`charged_blob`) | fails: `AssemblyRef.PublicKeyOrToken`, 138 against 557,194 |
| Embedded resources uncharged (`read_resources`) | fails: `ManifestResource.Data`, 138 against 557,194 |

## No real assembly is refused

`projection_skip_sweep::no_assembly_is_skipped_whole_without_a_named_reason` (ignored) and `bcl_ref_pack_sweep` ran over every assembly this machine has. That is `BORZOI_DLL_SWEEP_ROOT` set to:
- the devshell's five .NET installs (`DOTNET_ROOT`, and `BORZOI_DOTNET_ROOT_SDK8`, `_SDK8_1XX`, `_SDK11`, `_SDK11_RELEASE`): SDKs 8.0.1xx, 8.0.4xx, 10 and 11, their `packs/` and `shared/` runtimes;
- the devshell's NuGet cache (`NUGET_PACKAGES`, 1,853 files; `~/.nuget/packages` is empty here).

**Results:**
- **18,967 assemblies**: 18,948 projected, 19 native PEs exempt, **none refused**. A refusal would be a non-exempt skip, and the sweep fails on those.
- **The highest ratio of bytes charged to file size: 1.95**, for `shared/Microsoft.NETCore.App/8.0.31/mscorlib.dll` (49,152 bytes, 95,851 charged). The limit is 16 per byte, plus 256 KiB.
- **The nearest any file comes to its budget: 10.24%**, for `packs/Microsoft.NETCore.App.Ref/8.0.31/ref/net8.0/netstandard.dll` (90,624 bytes, 175,251 charged).
- The 10.0.12 reference pack alone (`bcl_ref_pack_sweep`): `netstandard.dll`, 1.93 per byte, 10.23% of the budget.

So the multiple has about 8× headroom over the worst file here. What isn't covered: packages not in this cache. The overnight commit's 165-package census, at most 0.98 per byte, is the only wider sample.

## What a user sees when an assembly is refused

It is not silent. I traced it in `crates/lsp/src/semantic.rs`:
- `project_dll` maps every parse error but `NotAManagedAssembly` to `SkipCause::UnknownIdentity`, `CopyBudgetExceeded` included. It logs at `warn`: `failed to parse DLL; skipping`, with `dll` and `error = assembly reader: copies out of the heaps and resources exceed the file's budget`.
- `build_env` marks the env's identity set incomplete and logs the set of such DLLs at `warn`. The shortfall is `ReferenceShortfall::Unread`.
- Every name that could resolve into a referenced assembly then declines rather than answer. A definition request explains it (`UnavailableReason::IncompleteAssemblies`): "One of this project's referenced assemblies couldn't be read, so any name that resolves into a referenced assembly, or that an `open` after its declaration could bring in again, could be shadowed by something in the one that's missing — the analyzer declines all of them rather than guess. The server log names the DLL."
- The one other parse site, `restore::nuget_identity`, turns the error into `IdentityDecline::Unreadable { path, why }`, a decline of the in-house restore.

What a user does **not** get: the refusal's specific cause in the explanation. It says a reference couldn't be read and points to the log, which has the cause. I made no change there.

## Commands run

All under `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

1. `git checkout -b claude/bounded-copies-1340 origin/main` (`8b90ee6`), pushed empty; `git cherry-pick f3b9612a3`: clean.
2. `cargo test -p borzoi-assembly --test all -- attribute_blob_memory::parse_is_refused_exactly --nocapture`:
   - 1st: the emitter didn't compile (a parameter named `spec` shadowed a local of that name);
   - then passed, giving the table above.
3. The four mutations above. Also `parse_refuses_past_its_copy_budget` under the halved charge: failed on `MethodDef.Signature` alone, as described.
4. `BORZOI_DLL_SWEEP_ROOT=… cargo test -p borzoi-assembly --test all -- projection_skip_sweep::no_assembly_is_skipped_whole_without_a_named_reason bcl_ref_pack_sweep:: --include-ignored --nocapture`: 3 passed (131 s). My first run used wrong test names and ran nothing.
5. The gate:
   - First, on `79ed1df` (base `8b90ee6`), all passed:
     - `cargo fmt --check`;
     - `cargo clippy --workspace --all-targets --all-features -- -D warnings`;
     - featureless `cargo clippy -p <c> --lib -- -D warnings` and `cargo doc -p <c> --no-deps --document-private-items` (`RUSTDOCFLAGS=-D warnings`), for `borzoi-assembly` and `borzoi-sema`;
     - `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items` (workspace);
     - `cargo test -p borzoi-assembly`, `-p borzoi-sema`, `-p borzoi`;
     - `bash tools/ci/corpus-sweeps.sh sema lsp`.
   - `origin/main` then moved three times while I was finishing, and I rebased each time, with no conflicts:
     - Onto `cb6e90a` (#2177, msbuild): workspace clippy and the tests for `borzoi-assembly`, `borzoi-sema` and `borzoi` passed.
     - Onto `192bb83` (#2181, sema): the same four passed.
     - Onto `f73b2e6` (#2184, which touches only `crates/lsp` tests and `boundaries.tsv`): both passed. I did not rerun the `borzoi-assembly` or `borzoi-sema` tests, because that move changes neither crate.

## Not checked

- The whole-project gate (`tools/ci/project-corpus-gate.sh`).
- The fmt, doc and sweep steps after the rebases: none of the rebases changed a file this commit touches.
- Packages outside this machine's NuGet cache, for the census.

## For the reviewer

- The emitter's `+` form is honoured only by the `TypeRef` and `AssemblyRef` shapes. Another shape given two columns reads its first.

## Round 2: the first review's two P3s

I started from `107279b`, the reviewed head, keeping its credit lines, and amended it in place, so the branch still has one commit.

1. **The inclusive limit.** The new test is `parse_is_accepted_at_exactly_its_copy_budget`.
   - How the fixtures were found. The file grows in 512-byte steps, and within one step an entry one byte longer adds one byte per row to the charge while leaving the budget unchanged. So a row count has an entry size that lands exactly on the budget only when the room left at that step is a multiple of the row count.
   - I searched row counts up to 1,500 once, offline (a temporary test that is not committed), for each kind of entry. The fixtures it found are now fixed numbers in the test (`EXACT_CASES`), and the test asserts the equality, as you allowed.
   - The budget is worked out by hand (16 × the file's length, plus 256 KiB) and the charge is counted from the fixture's construction. Then:
     - at `over` 0, the parse is accepted and reports exactly the budget;
     - at `over` 1, it is refused with the copy-budget error.

     | Entry | Over | Rows | Entry bytes | File bytes | Charged |
     |---|---|---|---|---|---|
     | TypeRef.Name (#Strings) | 0 | 102 | 3,924 | 8,704 | 401,408 |
     | TypeRef.Name (#Strings) | 1 | 35 | 16,372 | 19,456 | 573,441 |
     | AssemblyRef.PublicKeyOrToken (#Blob) | 0 | 76 | 5,386 | 9,216 | 409,600 |
     | AssemblyRef.PublicKeyOrToken (#Blob) | 1 | 133 | 2,953 | 8,192 | 393,217 |
     | ManifestResource.Data (resource) | 0 | 30 | 21,295 | 23,552 | 638,976 |
     | ManifestResource.Data (resource) | 1 | 65 | 6,298 | 9,216 | 409,601 |

   - The row that names the entry by both its name and namespace has no exact fixture. Its room must be a multiple of twice the row count, and the search to 1,500 rows found none. That case is held only to the edge, by the earlier test, and the test's comment says so.
   - Mutations of `MetadataFile::charge`, each run against the `attribute_blob_memory::` group and each restored:
     - `used <= limit` → `used < limit` fails: "TypeRef.Name: 102 rows of 3924 bytes charge the whole budget, 401408, and are refused";
     - `used <= limit` → `used <= limit + 1` fails: "TypeRef.Name: 35 rows of 16372 bytes charge 573441 of 573440, and the parse gives Ok(573441)".
2. **`boundaries.tsv`.** `crates/assembly/tests/all/attribute_blob_memory.rs` now has a `not-applicable` row, in sorted place. It says that what varies is how far rows share an entry and how many bytes they reach, and that every name is the emitter's own short one. `hostile::coverage` passes with it. The table's rule is that a hand-added row needs only its file to exist.

### Commands, round 2

- The `attribute_blob_memory::` group: 6 passed, 2 ignored (the child-process entries).
- On the round-2 commit, rebased onto `73edd2c`, all passed:
  - `cargo fmt --check`;
  - workspace clippy;
  - featureless `borzoi-assembly` clippy and docs;
  - workspace docs;
  - `cargo test` of `borzoi-oracle-harness`, `borzoi-assembly`, `borzoi-sema` and `borzoi`.
- `origin/main` then moved to `3f2be33` (sema and lsp). I rebased onto it with no conflicts: workspace clippy, the `hostile::` check and `cargo test` of `borzoi-sema` and `borzoi` passed.
- It then moved to `5a99959` (cst, lsp tests, `boundaries.tsv`). I rebased onto it with no conflicts, and workspace clippy, the 84 `hostile::` tests and `cargo test -p borzoi-assembly` passed. I did not rerun `borzoi-sema` or `borzoi` on this last base. The change touches neither, but the move did change `cst`, which both depend on, so their tests on this exact base are unchecked.
