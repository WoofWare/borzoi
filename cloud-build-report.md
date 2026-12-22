# Building and testing borzoi in a cloud session

Measured on 22 December 2026, from `main` at `e9e1c718`, in one Claude Code cloud session.

## The machine

| | |
|---|---|
| CPU | 4 vCPUs, Intel Xeon at 2.1 GHz, one thread per core |
| Memory | 16,087 MB, no swap |
| Disk | 252 GB filesystem, 60 GB available at the start, 8.9 GB used |
| System | Ubuntu 24.04.5, Linux 6.18.44, KVM guest |
| User | root |
| Checkout | `/home/user/borzoi` |
| Nix | 2.34.6, already installed, no daemon running |
| Rust | 1.97.0 through rustup (the dev shell brings its own 1.99.1) |
| .NET | not installed (the dev shell brings its own) |
## Step 2: Nix

The base image already has Nix 2.34.6, set up for root without a daemon and with flakes enabled, so nothing had to be installed. The installer the task named is reachable: `https://releases.nixos.org/nix/nix-2.36.1/install` answered HTTP 200 in 0.2 s.

## Step 3: `nix develop --command true`

It took three attempts, because the environment's network settings refused two hosts.

| Attempt | Time | Result |
|---|---|---|
| 1 | 80.8 s | exit 1: `globalcdn.nuget.org` refused |
| 2 (`--keep-going`) | 80.3 s | exit 1: `builds.dotnet.microsoft.com` refused; everything else was fetched or built |
| 3, both hosts allowed | 3.2 s | exit 0 |

Afterwards `/nix/store` held 6,588 MB in 4,171 entries, and 54 GB of disk was free.

### What was refused

- `globalcdn.nuget.org:443`. The flake downloads NuGet packages from `www.nuget.org`, which is allowed but redirects to this host. 20 of the 78 packages in `nix/deps.json` are not in `cache.nixos.org`, so they need it.

      HTTP/1.1 403 Forbidden (agent proxy: no rule or network setting allows this host)
      curl: (56) CONNECT tunnel failed, response 403

  Inside the Nix build the same refusal reads:

      curl: (22) The requested URL returned error: 403
      error: cannot download FSharp.Core.10.1.204.nupkg from any mirror

- `builds.dotnet.microsoft.com:443`. `nix/hostfxr-grading.nix` pins nine packages there (`dotnet-hostfxr-<version>-x64.deb` for 8.0.34, 9.0.23, 10.0.11, 10.0.13 to 10.0.16, 11.0.0 and 11.0.1).

      connect_rejected, HTTP 403 (this session's network settings don't allow this host)
      error: cannot download dotnet-hostfxr-10.0.11-x64.deb from any mirror

The maintainer added both hosts to the environment while the test was running, and each worked in this session within a minute. Before that, for attempt 2, the 20 NuGet packages were fetched from `api.nuget.org`, which the default allowlist includes, and checked against the hashes in `nix/deps.json`.

`cache.nixos.org`, `github.com`, `static.rust-lang.org`, `static.crates.io` and `www.nuget.org` were never refused.

## Step 4: `cargo test -p borzoi-nuget`

186.5 s in all, from an empty `target/`: 31 s compiling, 0.9 s of unit tests, 154.3 s of integration tests. 273 passed, 1 failed, 6 ignored. CI takes about 3 minutes with a warm cargo cache.

The failure:

    package_cache::list_committed_package_versions_errors_when_commit_marker_stat_fails

It makes a directory unreadable (mode 000) and expects a permission error. Cloud sessions run as root, which ignores permission bits. See "Running as root" below.

## Step 5: `cargo test -p borzoi-cst --test all parser_diff_assignment::`

214.3 s in all: 3 min 19 s compiling `borzoi-cst` and its tests, then 14.4 s for the group, which includes building the `tools/fcs-dump` oracle with `dotnet`. 19 passed, 0 failed. `target/` had reached 5,967 MB, with 48 GB of disk free.

## Step 6: the inner loop

`nix develop --command cargo test -p borzoi-msbuild --no-run`:

| | Whole command | cargo's own figure |
|---|---|---|
| First build (shared dependencies already built by steps 4 and 5) | 33.6 s | 33.20 s |
| After adding a blank line to `crates/msbuild/src/condition.rs` | 6.8 s | 4.59 s |

A blank line changes no code, so this is the cheapest edit there is; a real one will take longer. `nix develop` itself adds about 2 s to each command.

*Draft: steps 7 to 9 are still to come, and `cloud-setup.sh` has not been run yet.*
