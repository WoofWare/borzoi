# Oracle answer cache

A plan for making the inner loop's FCS oracle cost scale with the number of
distinct questions asked, not with runs × worktrees.

## Why

Measured on 2026-12-16 (a logging proxy in front of `fcs-dump`):

- A partial `cargo test -p borzoi-sema` spent ~2,500 CPU-s in fcs-dump across
  109 children: `file-batch` ~77 ms per request, `uses-census-batch` ~46 ms,
  `uses-project-batch` ~95 ms.
- Three grid groups (`type_arity_route_grid`, `infer_builtin_operators_diff`,
  `global_root_grid`) run twice: 9,739 requests each, **0** identical request
  lines across the runs, **all 9,362** distinct inputs identical by content.
  The difference is the fixture file names (`borzoi_sema_<label>_<pid>_<n>`),
  which FCS turns into module names, so today an answer cannot be reused.

A rerun after a change to Rust code asks fcs-dump the same questions again,
and every concurrent worktree asks them too.

## The claim

> A cached answer is served for a request only if the oracle, run now on that
> request, could have given it: every input the oracle can read is either in
> the cache key or unable to change.

"Could have given it", not "would give it": the resident child's answers may
depend on earlier requests in the same child. fcs-dump already holds itself to
history independence (it refuses type providers for exactly that reason); the
cache inherits that claim rather than adding one.

## What the oracle reads

Traced with an interposed `open`/`stat`/`opendir` logger over `file-batch`,
`uses-project-batch` and `uses-census-batch` requests, then confirmed by
sandboxing the oracle to exactly the set below and comparing answers byte for
byte:

| Input | Seen as | How it is held |
| --- | --- | --- |
| The request's sources | named in the request | content-addressed store (below) |
| Referenced fixture DLLs (`crates/*/tests/fixtures/*/bin/…`) | named in the request | content hash of each named directory, in the key |
| fcs-dump's build output | its own directory | content hash, in the key |
| The .NET toolchain | 4 store paths read directly; 49 in its Nix closure (ICU, OpenSSL, zlib, …) | the closure's paths and a stat listing, in the key |
| macOS system files (dyld cache, `/usr/share/icu`, `/System/Library/CoreServices/SystemVersion.plist`) | sealed system volume | OS build version, in the key; firmlinked subtrees excluded (below) |
| The working directory | probes of `v4.5` … `v4.8.1`, `opt/corebreadcrumbs` relative to cwd | an empty directory of the child's own |
| Every ancestor's `global.json`, `/Applications/dotnet/dotnet` | existence probes | their absence, checked at start and in the key |
| `/etc/localtime`, `/var/db/timezone` | read | the link target and the tz version, in the key |
| `/Library/Preferences/Logging/com.apple.diagnosticd.filter.plist` | read | content hash, in the key |
| `TMPDIR` | written and read by the child | a fresh private directory per child |
| Environment variables | inherited | a closed list of names, values in the key |

The trace is evidence, not proof: it saw only the system calls it interposed,
and only the requests it ran. Completeness is enforced instead.

## Enforcement

The cached oracle runs under `sandbox-exec` with a profile that kills the
process on any read outside the set above (`(deny file-read* (with
send-signal SIGKILL))`, then the allowed roots), and on any `exec` other than
the toolchain's own `dotnet`. Prototyped: answers identical to the
unsandboxed oracle for `uses-project-batch` and `uses-census-batch`.

Three things the prototype showed that the design must carry:

1. **A kill can be absorbed.** FCS resolves a script's SDK by running
   `dotnet --version` (`FxResolver`, 30 s timeout). When the sandbox killed
   that child, FCS did not fail: it answered with FS3384 ("The .NET SDK for
   this script could not be determined") and checked without the SDK. So a
   sandboxed fcs-dump must refuse any answer whose script resolution failed,
   as it already refuses answers computed while `RegularFilesOnly` refused a
   read. The sandbox also allows `exec` of nothing else, so that is the only
   child whose death can be absorbed. The refusal is the sandboxed child's
   alone: there no `global.json` sits above a fixture, so every FS3384 is a
   failure. Unsandboxed, the corpus checkout pins an SDK the toolchain lacks,
   so `dotnet --version` fails there by design and every corpus answer is
   FCS's fallback one (#1677).
2. **The sandbox judges the path an access resolves to.** A symlink needs
   its node and its target granted (`/etc/localtime` reaches
   `/private/etc/localtime`, then `/private/var/db/timezone/…`), and a
   firmlinked spelling (`/System/Volumes/Data/…`) is judged as the path it
   names. A path that does not exist is not judged at all: probing it
   answers `ENOENT`, and once it exists the same probe kills. So a policy
   names only paths that exist, and an input that is a file's absence (a
   `global.json` above a fixture) is enforced by the kill when it appears.
3. **Firmlinks put mutable data under allowed roots.** `/usr/local`,
   `/System/Library/Caches`, `/System/Library/Assets*` and others
   (`/usr/share/firmlinks`) are on the data volume, under `/usr` and
   `/System`, which a policy grants whole. Each is carved out, below any
   deeper grant.

`borzoi_oracle_harness::sandbox` holds these as a policy whose deepest
covering entry decides, rendered so that the sandbox decides the same, and
pins each fact with a test.

`sandbox-exec` exists only on macOS, and is deprecated (but present on 27.2).
Elsewhere, CI included, the cache is off and nothing changes.

## Cache layout and use

- Opt-in: `BORZOI_ORACLE_CACHE=<dir>`. Unset, every path is today's.
- Fixtures are `borzoi_oracle_harness::fixture_store`'s (stage 1), which
  are content-addressed, so a path names its contents.
- `<dir>/answers/<key>`: one answer line, written temp + rename.
- Key: SHA-256 over a versioned encoding of (oracle hash, toolchain
  fingerprint, OS build, environment, mode, request line, hashes of named
  non-store files).
- A child is spawned only on the first miss, as today.
- `BORZOI_ORACLE_CACHE_VERIFY=1`: answer every request fresh as well, and fail
  on any difference. This is the calibration run for a change to the profile,
  the toolchain or fcs-dump.

## Stages

Each is its own PR.

1. **Fixture paths by content.** Sema's `temp_fs_file` and `temp_fs_tree`
   become `fixture_file` and `fixture_tree` on
   `borzoi_oracle_harness::fixture_store`, always, cache or no cache, under
   `$HOME/.cache/borzoi/fixtures`. A single file is
   `files/<prefix><sha1>.<ext>`, every one in one directory, because FCS
   resolves a script's SDK per directory with a `dotnet` process; a tree is
   `<sha1 of the tree>/<relative path>`. Nothing deletes a fixture but the
   store's own collection of what went a week unused. Graded answers must not
   move: certified by unchanged manifests. (The other crates' oracle
   fixtures are MSBuild and NuGet projects, out of scope below.)
2. **The sandboxed child**, in four PRs.
   - 2a. **One script-resolution site.** Each oracle resolves every script
     through one function, `scriptOptions`, so 2d's refusal is written once.
     No behaviour changes: certified by unchanged manifests, with a check
     that each oracle's source names `GetProjectOptionsFromScript` once.
   - 2b. **The sandbox.** `borzoi_oracle_harness::sandbox`: a policy as data
     (trees, files, stats, programs, carve-outs), the profile rendered from
     it, and a blocking run of one child with an empty working directory and
     a private `TMPDIR`, neither readable by another child of the sandbox,
     and an environment of that `TMPDIR` alone. Grader: the real sandbox
     kills exactly what the policy's model withholds, over generated policies
     of reads, listings and stats; a forbidden `exec` dies; and each fact
     above has a test.
   - 2c. **fcs-dump sandboxed**, in three PRs:
     - **A program outside the system.** A `Program` entry starts a script
       the test wrote, its first start included, which reads the metadata
       of the root link (`/tmp`) its path is also reached through (#1739).
       Grader: the generated differential starts its tree's files, held to
       `Policy::may_start` both ways.
     - **The child's environment** (#1737). A closed list of variables, the
       five `fcs-dump` reads for its callers' inputs; any other is unset in
       every child. Grader: the real sandbox delivers exactly each subset of
       the list, with hostile values mixed in, and the child's `TMPDIR`.
     - **fcs-dump's policy and child.** The policy (the toolchain's closure,
       its own build, the fixture store and the fixtures' assemblies, the
       system), and the harnesses' fcs-dump children spawned in the sandbox
       under an opt-in: a sandboxed `BatchChild` (#1735) and where its
       stderr goes (#1736). Grader: a resident fake oracle that reads
       outside its policy dies loudly; the sema grid groups pass sandboxed,
       their manifests unchanged.
   - 2d. **The refusal.** The sandboxed spawn tells fcs-dump to refuse, in
     `scriptOptions`, any answer whose resolution raised FS3384. Grader: a
     resolution failure reaches each caller as the refusal it reads, through
     `BatchChild` and the suite's own readers.
3. **The cache.** Keyed lookup in front of a sandboxed child, the VERIFY mode,
   and property tests: a change to any key input misses; concurrent writers
   of one key agree; a torn or foreign entry is a miss, never an answer.

The `msbuild-condition-oracle` and real `dotnet msbuild` builds are out of
scope: MSBuild reads the NuGet package folder and user configuration, and its
read set has not been traced.

## Open decisions

- **Toolchain fingerprint.** A stat listing (path, size, mtime, ctime, inode,
  link target) of the 49 closure paths, about 8,000 files, catches any
  modification that changes ctime, as git's index does. Alternatively, trust
  that a Nix store path never changes, which is Nix-specific.
- **Store growth.** Bounded by the distinct fixtures the suites ask for: a
  second full workspace run against one store added no entry. Stage 1
  removes what went a week unused.
