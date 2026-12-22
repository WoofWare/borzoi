# Building and testing borzoi in a cloud session

**It works.** borzoi builds in a Claude Code cloud session through `nix develop`, and its tests run, including the ones that need the real F# compiler and the full `borzoi-msbuild` suite. It needed two hosts added to the environment's network settings and the Claude GitHub App on the repository, both now done. Tests also need one extra prefix, because sessions run as root.

Measured on 22 December 2026 in one session, from `main` at `e9e1c718`.

| Step | Time | Result |
|---|---|---|
| 2. Install Nix | none | already in the base image (2.34.6); the 2.36.1 installer fails here |
| 3. `nix develop --command true` | 122 to 133 s on a like-new machine | exit 0, once both hosts were allowed; `/nix/store` 6,588 MB |
| 4. `cargo test -p borzoi-nuget` | 186.5 s | 273 passed, 1 failed (root) |
| 5. `borzoi-cst`, `parser_diff_assignment::` | 214.3 s | 19 passed |
| 6. Build `borzoi-msbuild` tests, then again after an edit | 33.6 s, then 6.8 s | |
| 7. `cargo test -p borzoi-msbuild`, as written | 91.0 s | stopped by 1 failed unit test (root) |
| 7. The same, without root's permission override | 1,423.8 s (23 min 44 s) | all passed |
| 8. `cloud-setup.sh`, in a new session's real setup step | 116 s | "ready"; that session's first `nix develop` took 1.7 s |

## For the other sessions

1. **Network.** The environment must allow `globalcdn.nuget.org` and `builds.dotnet.microsoft.com`, with "Allow package managers" left on. The maintainer's Default environment now does.
2. **Pushing.** The Claude GitHub App must be installed on the repository. It now is.
3. **Commands.** Use the ones CI uses, and put the `setpriv` prefix in front of tests:

   ```bash
   nix develop --command setpriv --bounding-set=-dac_override,-dac_read_search cargo test -p borzoi-msbuild
   ```

4. **Setup script.** Without `cloud-setup.sh`, a session's first `nix develop` takes a bit over two minutes. With it, about two seconds. It is specific to borzoi, so it is in an environment of its own, `borzoi`, rather than in Default, which other repositories share. That environment allows both hosts too.
5. **Disk.** Steps 3 to 7 took 14.6 GB: mostly `/nix/store` (6.6 GB) and `target/` (7.8 GB for three crates). `target/` will grow as more crates are built.
6. **Not here.** `codex` is not installed, so the review `CLAUDE.md` asks for (`tools/ci/codex-review.sh run`) cannot run. There is no `../fsharp` checkout either; the dev shell has the F# compiler source at `$BORZOI_CORPUS`.

## The machine

| | |
|---|---|
| CPU | 4 vCPUs, Intel Xeon at 2.1 GHz, one thread per core |
| Memory | 16,087 MB, no swap |
| Disk | 252 GB filesystem with 60 GB available and 8.9 GB used at the start |
| System | Ubuntu 24.04.5, Linux 6.18.44, KVM guest |
| User | root |
| Checkout | `/home/user/borzoi` |
| Nix | 2.34.6, no daemon running |
| Rust | 1.97.0 through rustup (the dev shell brings its own 1.99.1) |
| .NET | not installed (the dev shell brings SDKs 10.0.112 and 10.0.401) |

## Step 2: Nix

The base image already has Nix 2.34.6, set up for root without a daemon and with flakes enabled. `/etc/nix/nix.conf` needed no change. Everything below used that Nix.

The installer the task named, `https://releases.nixos.org/nix/nix-2.36.1/install`, downloads but does not work in this image. Run in a private mount namespace that had no Nix, it ended like this:

    tar: some links in this archive could lead outside the folder it is unpacked into. Each is saved as a plain file that holds its target [...]
    tar: saved as a file: "libgcc_s.so.1"
    nix-store: error while loading shared libraries: /nix/store/[...]-gcc-16.2.0-lib/lib/libgcc_s.so.1: invalid ELF header
    install: unable to register valid paths

The image's own `/usr/local/bin/tar` does this on purpose, and its message says to ask before keeping such links from someone else's archive. It was not worked around, because the image's Nix is enough.

## Step 3: `nix develop --command true`

In this session it took three attempts, because the network settings refused two hosts.

| Attempt | Time | Result |
|---|---|---|
| 1 | 80.8 s | exit 1: `globalcdn.nuget.org` refused |
| 2, with `--keep-going` | 80.3 s | exit 1: `builds.dotnet.microsoft.com` refused; everything else was fetched or built |
| 3, both hosts allowed | 3.2 s | exit 0 |

Afterwards `/nix/store` held 6,588 MB in 4,171 entries, with 54 GB of disk free.

What was refused:

- **`globalcdn.nuget.org:443`.** The flake downloads NuGet packages from `www.nuget.org`, which is allowed but redirects to this host. 20 of the 78 packages in `nix/deps.json` are not in `cache.nixos.org`, so they need it.

      HTTP/1.1 403 Forbidden (agent proxy: no rule or network setting allows this host)
      curl: (56) CONNECT tunnel failed, response 403

  Inside the Nix build the same refusal reads:

      curl: (22) The requested URL returned error: 403
      error: cannot download FSharp.Core.10.1.204.nupkg from any mirror

- **`builds.dotnet.microsoft.com:443`.** `nix/hostfxr-grading.nix` pins nine packages there: `dotnet-hostfxr-<version>-x64.deb` for 8.0.34, 9.0.23, 10.0.11, 10.0.13 to 10.0.16, 11.0.0 and 11.0.1.

      connect_rejected, HTTP 403 (this session's network settings don't allow this host)
      error: cannot download dotnet-hostfxr-10.0.11-x64.deb from any mirror

Both hosts were added to the environment during the test, and each then worked in this session within a minute. For attempt 2, before the first host was allowed, the 20 NuGet packages came from `api.nuget.org`, which the default allowlist includes, each checked against its hash in `nix/deps.json`. The later trials of `cloud-setup.sh` did without that.

`cache.nixos.org`, `github.com`, `static.rust-lang.org`, `static.crates.io` and `www.nuget.org` were never refused.

## Step 4: `cargo test -p borzoi-nuget`

186.5 s from an empty `target/`: 31 s compiling, 0.9 s of unit tests, 154.3 s of integration tests. 273 passed, 1 failed, 6 ignored. CI takes about 3 minutes with a warm cargo cache. The failure:

    package_cache::list_committed_package_versions_errors_when_commit_marker_stat_fails

## Step 5: `cargo test -p borzoi-cst --test all parser_diff_assignment::`

214.3 s: 3 min 19 s compiling `borzoi-cst` and its tests, then 14.4 s for the group, which includes building the `tools/fcs-dump` oracle. 19 passed, 0 failed.

## Step 6: the inner loop

`nix develop --command cargo test -p borzoi-msbuild --no-run`:

| | Whole command | cargo's own figure |
|---|---|---|
| First build, with shared dependencies already built by steps 4 and 5 | 33.6 s | 33.20 s |
| After adding a blank line to `crates/msbuild/src/condition.rs` | 6.8 s | 4.59 s |

A blank line changes no code, so this is the cheapest edit there is; a real one will take longer. The edit was undone.

## Step 7: the long run

**As written, the command stops early.** `nix develop --command cargo test -p borzoi-msbuild` ended after 91.0 s with exit code 101. 1,705 unit tests passed and one failed, which stopped cargo before the integration suite:

    with_imports_tests::explicit_imports::wildcard_import_over_unreadable_directory_is_conservative

**The full run passed.** It was started straight afterwards, without root's permission override and with `--no-fail-fast`:

```bash
nix develop --command setpriv --bounding-set=-dac_override,-dac_read_search cargo test -p borzoi-msbuild --no-fail-fast
```

| | |
|---|---|
| Started, ended | 22:22:10, 22:45:53 UTC |
| Time | 1,423.8 s (23 min 44 s); CI takes about 31 min |
| Unit tests | 1,706 passed in 83.3 s |
| Integration tests | 445 passed, 50 ignored, in 1,339.4 s |
| Doc tests | 1 passed |
| Failed | none |
| Most memory in use | 3,343 MB of 16,087, checked every 2 s (2,695 MB in the 30-second samples) |
| Load average | mean 4.3, highest 13.2 |
| `target/` afterwards | 7,835 MB, holding the builds of `borzoi-nuget`, `borzoi-cst` and `borzoi-msbuild` |

The machine was never paused or stopped. No two 30-second samples were more than 45 s apart, a 2-second loop saw no gap over 10 s, and from 22:07 to the end of the run the clock and the machine's uptime advanced by the same 2,311 s. Claude was idle for three stretches of six to eight minutes in that time, with only the tests running.

## Running as root

Root ignores permission bits, so a test that makes a file or directory unreadable and expects an error fails here, although it passes on CI. That is the cause of both failures above. With root's permission override dropped by `setpriv`, both pass, with no change to the code.

Tests change file permissions in 10 files of `crates/lsp`, 5 of `crates/msbuild`, 4 of `crates/oracle-harness`, 1 of `crates/nuget` and 1 of `crates/sema`. Some only make a file executable, which root does not affect. The `lsp`, `oracle-harness` and `sema` ones were not run here.

## Step 8: the setup script

`cloud-setup.sh` is for the environment's "Setup script" box. It runs `nix develop github:WoofWare/borzoi --command true`, stops that after 270 s, always exits 0, and logs to `/var/log/borzoi-setup.log`, whose last line says "ready" or "NOT ready".

It was first tried after step 7, in a private mount namespace: `/nix` held only what the base image ships (111 MB), the home directory was empty, and the environment had only the default PATH and the network settings.

| | |
|---|---|
| The script | 121.9 s, exit 0, "ready" (an earlier version took 133.3 s) |
| `/nix/store` afterwards | 6,588 MB |
| First `nix develop` in the checkout afterwards, with the network off | 2.0 s, exit 0 |
| The script on a machine with no Nix | 0 s, exit 0, "NOT ready: this image has no Nix" |
| The script when `nix develop` runs out of time | with a 20 s limit: exit 0 after 20.4 s, "NOT ready: nix develop exited 124", and the 701 MB fetched so far was kept |

It was then run for real, as the setup script of the new `borzoi` environment. The first session there booted at 23:13:47 UTC, and the script finished at 23:15:55, before Claude started. The log ended `[borzoi-setup +116s] ready; 6588 MB in /nix/store`. The session's first `nix develop` took 1.7 s and the second 0.3 s, and neither downloaded or built anything. Whether later sessions reuse that result or run the script again was not checked.

**`nix` on a later session's PATH:** nothing needs doing. The base image links it into `/usr/local/bin`, so it was found in a login shell, in plain `sh` with the default PATH, and in Claude's own shell.

## Step 9: pushing and signing

The first pushes, at 22:21 UTC, were refused:

    remote: Claude doesn't have GitHub access to WoofWare/borzoi for your organization. An org admin can install the Claude GitHub App at https://github.com/apps/claude/installations/select_target, [...]
    fatal: unable to access 'https://github.com/WoofWare/borzoi/': The requested URL returned error: 403

The maintainer then installed the Claude GitHub App, and the same push worked at 22:30. GitHub counts the commit as signed: `.commit.verification` says `"verified": true, "reason": "valid"`.
