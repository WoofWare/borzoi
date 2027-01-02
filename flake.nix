{
  inputs = {
    # The full (not `-small`) channel: Hydra builds the whole package set
    # before it advances, so big darwin dependencies (e.g. codex's
    # livekit-libwebrtc) come from cache.nixos.org instead of being built —
    # and possibly failing — locally. `-small` advances faster but left us
    # compiling libwebrtc from source on 2026-07-09 (and its link step
    # crashes cctools ld on aarch64-darwin).
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
    crane.url = "github:ipetkov/crane";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    # The F# compiler source the differential/MSBuild-diff tests walk
    # (`BORZOI_CORPUS`). The single source of truth for the corpus
    # revision; `flake = false` so Nix fetches just the source tree
    # (content-addressed, cache-friendly) rather than evaluating it as a
    # flake. `nix develop` exports its store path as `BORZOI_CORPUS`
    # (see the shellHook), so the tests need no on-disk checkout of the F#
    # compiler — bump the rev here to move the corpus.
    #
    # This rev is the dotnet/fsharp source of SDK 11.0.100's F# compiler
    # (tag v15.2.101, built in dotnet/dotnet at 297acf93). Nothing checks it
    # against the SDKs the devshell provides: that one is pinned in
    # `nix/dotnet-sdk-11.nix`, and the others move with `nixpkgs`. To
    # find the rev for an SDK, read it off the shipped compiler: the
    # informational version of `<sdk>/FSharp/FSharp.Compiler.Service.dll`
    # ends `+<sha>`, the dotnet/dotnet (VMR) commit the SDK was built
    # from, and that commit's `src/source-manifest.json` gives the
    # `fsharp` commit. (The `Microsoft.FSharp.Compiler` entry in a
    # dotnet/sdk tag's `eng/Version.Details.xml` can name an older VMR
    # commit than the one the release was built from, so it is not a
    # substitute.) The corpus's own `global.json` then dictates which SDK
    # the tests that evaluate the corpus's projects need (see
    # `dotnet-sdk-corpus` below).
    fsharp-src = {
      url = "github:dotnet/fsharp/142fe4e6a0b1cbef6f8e18e473e03b9137644cc0";
      flake = false;
    };
    # WoofWare.Myriad: the inputs and outputs of the source generators a
    # borzoi generator is to replace (#1742), which `borzoi-cst`'s tests walk
    # as a second corpus. `nix develop` exports its store path as
    # `BORZOI_MYRIAD_CORPUS`. A bump moves `print_roundtrip_myriad.txt`,
    # `print_census_myriad.txt` and `parser_corpus_diff_myriad.txt`.
    myriad-src = {
      url = "github:Smaug123/WoofWare.Myriad/b8c4b0515e3a7ea21e845b9bae4bca1a9d6c9ccb";
      flake = false;
    };
  };

  outputs = { nixpkgs, flake-utils, crane, rust-overlay, fsharp-src, myriad-src, ... }:
    let
      inherit (nixpkgs) lib;

      mkPkgs = system: import nixpkgs {
        inherit system;
        config.allowUnfree = true;
        overlays = [ (import rust-overlay) ];
      };

      mkRustToolchain = pkgs:
        pkgs.rust-bin.stable.latest.default.override {
          extensions = [ "rust-src" "clippy" "rustfmt" ];
          # What a source generator is compiled to (`docs/generator-protocol.md`).
          # `borzoi-cst`'s tests build one.
          targets = [ "wasm32-unknown-unknown" ];
        };

      # Cargo's own fetcher (used inside crane's fixed-output deps build)
      # already targets `static.crates.io`, sidestepping the curl-UA 403 that
      # nixpkgs's legacy `importCargoLock` hits on the `crates.io/api/v1`
      # endpoint.
      mkRustSource = pkgs: craneLib:
        let
          sourceRoot = toString ./.;
          repoFilter = path: type:
            let
              rel = lib.removePrefix "${sourceRoot}/" (toString path);
            in
            rel == "Cargo.lock"
            || rel == "Cargo.toml"
            || rel == "crates"
            || lib.hasPrefix "crates/" rel
            # `tools/astgen` is a workspace member (the AST-facade generator), so
            # the workspace manifest references it; the filtered source must carry
            # it or `cargo metadata` fails on a missing member. `rel == "tools"`
            # only lets the walk descend — the rest of `tools/` (fcs-dump,
            # csharp-sidecar, …) is still pruned by falling through to `false`.
            || rel == "tools"
            || rel == "tools/astgen"
            || lib.hasPrefix "tools/astgen/" rel
            # `tools/stats` validates and assembles the durable observation
            # records published by the main-only statistics workflow.
            || rel == "tools/stats"
            || lib.hasPrefix "tools/stats/" rel;
        in
        pkgs.lib.cleanSourceWith {
          src = ./.;
          filter = path: type:
            let
              rel = lib.removePrefix "${sourceRoot}/" (toString path);
              cargoSource = craneLib.filterCargoSources path type;
              statsSite = rel == "tools/stats/src/site/index.html";
              # `include_str!`ed by `borzoi_nuget::dgspec`: the NuGet identities
              # its resolver commits for.
              nugetVerified = rel == "crates/nuget/src/dgspec/verified_nuget.txt";
              # `include_str!`ed by `borzoi_msbuild::fsc`: the SDKs, and their
              # workload manifests, its compiled-name derivation was graded on.
              fscVerified = rel == "crates/msbuild/src/fsc_verified_sdks.txt";
              # `include_str!`ed by `borzoi::sdk_host`: the hostfxr versions the
              # resident server answers for in its own process.
              hostfxrVerified = rel == "crates/lsp/src/sdk_host/verified_hostfxr.txt";
              # `include_str!`ed by `borzoi-astgen`: the language-feature table
              # the generator reads.
              featureTable = rel == "crates/cst/language-features.tsv";
              # And the format each syntax wire's schema is a digest of. `docs`
              # lets the walk descend; the rest of it is pruned.
              syntaxWire = rel == "docs" || rel == "docs/syntax-wire.md";
              # And the optional fields that the schemas' comments call always seen.
              alwaysSeen = rel == "crates/syntax-wire/always-seen.txt";
              # `include_str!`ed by `borzoi_oracle_harness::hostile`: the table
              # of generators and the seed corpus of review findings.
              hostileTables = rel == "crates/oracle-harness/src/hostile/boundaries.tsv"
                || rel == "crates/oracle-harness/src/hostile/seed.tsv";
            in
            (cargoSource || statsSite || nugetVerified || fscVerified || hostfxrVerified || featureTable || alwaysSeen || hostileTables) && (repoFilter path type)
            || syntaxWire;
        };

      # `doCheck = false`: the crate build does not run `cargo test`. The
      # dotnet-driven tests instead run offline in CI via
      # `nix develop --command cargo test` (see the `rust` job in
      # `.github/workflows/ci.yml`), where the devShell's shellHook points
      # NuGet at the offline closure (`nugetDeps`) and `BORZOI_CORPUS`
      # at the `fsharp-src` input — so they already hit the shared Nix cache
      # for packages without touching nuget.org.
      #
      # Running them inside the nix *build* sandbox too (`doCheck = true`)
      # was considered and deliberately not done: it buys only sandbox
      # hermeticity over the `nix develop` path, at a large cost. The whole
      # .NET surface would have to re-enter `mkRustSource`
      # (`craneLib.filterCargoSources` keeps only `.rs`/`.toml`, stripping
      # every `.cs`/`.fs`/`*proj`; only the Cargo workspace members under
      # `tools/` are retained) — ~30
      # fixture/sidecar projects — plus a writable HOME and an in-sandbox
      # rebuild of the NUGET symlink farm, and every `nix build` would then
      # rerun the full suite. Not worth it while `nix develop` already
      # runs them offline.
      #
      # `extraArgs` lets callers layer on, e.g., `cargoExtraArgs = "--locked
      # --features otel"` for an OpenTelemetry-enabled build (see `packages.otel`
      # below) without disturbing the lean default. `extraArgs` is shared with the
      # dependency-only build; `finalArgs` applies to the *package* build only —
      # for install-time steps (e.g. `postInstall` wrapping) that have no meaning
      # in the artifact-only pass and would fail there (no binary to wrap yet).
      mkBorzoi = pkgs: craneLib: extraArgs: finalArgs:
        let
          src = mkRustSource pkgs craneLib;
          commonArgs = {
            inherit src;
            pname = "borzoi";
            version = "0.1.0";
            strictDeps = true;
            doCheck = false;
            # The Rust build sandbox has no .NET SDK (the sidecar is a separate
            # `buildDotnetModule` wired in via the wrapper below), so tell the
            # crate's `build.rs` not to attempt — and warn about failing — the
            # in-tree `OUT_DIR` sidecar build. This is an attribute of the
            # *package* derivation only; `inputsFrom = [ borzoi ]` in
            # the devShell does not propagate it, so `nix develop` still builds
            # and tests the bundled sidecar the ordinary way.
            BORZOI_SIDECAR_SKIP_INTREE_BUILD = "1";
          } // extraArgs;
          cargoArtifacts = craneLib.buildDepsOnly (commonArgs // {
            pname = "borzoi-deps";
          });
        in
        craneLib.buildPackage (commonArgs // finalArgs // {
          inherit cargoArtifacts;
        });
    in
    flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = mkPkgs system;
        rustToolchain = mkRustToolchain pkgs;
        craneLib = (crane.mkLib pkgs).overrideToolchain (_: rustToolchain);

        # Offline cargo registry: every crates.io dependency in `Cargo.lock`
        # vendored into the store, with a `config.toml` that rewrites
        # `[source.crates-io]` to point at it. The devShell's shellHook wires
        # this into `CARGO_HOME` so `nix develop --command cargo …` resolves
        # crates from the Nix closure — the cargo analogue of the `nugetDeps`
        # closure below. Without it the CI lint/test jobs run cargo online on
        # the ephemeral, network-restricted guests: on a cold cache cargo's
        # first command refreshes the crates.io index itself (its own fetcher,
        # outside Nix), and crates.io isn't reachable from the guest, so the
        # fetch dies with a TLS reset — a cold-cache-dependent flake.
        #
        # This is the *same* derivation crane already builds for the package
        # (`buildDepsOnly` vendors the identical `mkRustSource` src), so the
        # per-crate `.crate` fixed-output derivations are content-addressed and
        # served from the shared binary cache rather than re-fetched; it only
        # rebuilds when `Cargo.lock` changes.
        cargoVendorDir = craneLib.vendorCargoDeps {
          src = mkRustSource pkgs craneLib;
        };

        # The default binary carries `sourcelink-fetch` through the crate's
        # `default` features: go-to-definition into a referenced assembly whose
        # PDB lacks embedded source falls back to fetching it from the SourceLink
        # URL (see `crates/lsp/Cargo.toml`). No `cargoExtraArgs` override, so
        # crane's default `--locked` (and the on-by-default features) both stay.
        borzoi = mkBorzoi pkgs craneLib { } (sidecarWrap csharp-sidecar);
        # OpenTelemetry-enabled binary for profiling (`nix build .#otel`). `otel`
        # is additive: default features (hence `sourcelink-fetch`) stay on, so
        # this binary keeps working go-to-definition. The HTTP/OTLP exporter
        # compiles without a TLS backend, so no extra system inputs are needed.
        # See `crates/lsp/src/telemetry.rs`.
        borzoi-otel = mkBorzoi pkgs craneLib {
          cargoExtraArgs = "--locked --features otel";
        } (sidecarWrap csharp-sidecar);

        # Builds `doggerel`, the program that runs source generators, for one of
        # the platforms supported by the NuGet package `WoofWare.Doggerel`.
        #
        # The Linux programs are statically linked, using the linker and the copy
        # of musl that come with the Rust toolchain. This means that they can be
        # built on any platform. The macOS program can only be built on macOS. The
        # only library it links dynamically is libSystem.
        mkDoggerel = target:
          let
            toolchain = pkgs.rust-bin.stable.latest.minimal.override { targets = [ target ]; };
            doggerelLib = (crane.mkLib pkgs).overrideToolchain (_: toolchain);
            variable = lib.toUpper (lib.replaceStrings [ "-" ] [ "_" ] target);
            args = {
              src = mkRustSource pkgs doggerelLib;
              pname = "doggerel-${target}";
              version = "0.1.0";
              strictDeps = true;
              doCheck = false;
              cargoExtraArgs = "--locked -p borzoi-generate --bin doggerel";
              CARGO_BUILD_TARGET = target;
              CARGO_PROFILE_RELEASE_STRIP = "true";
            } // lib.optionalAttrs (lib.hasSuffix "-musl" target) {
              "CARGO_TARGET_${variable}_LINKER" = "rust-lld";
              "CARGO_TARGET_${variable}_RUSTFLAGS" = "-C link-self-contained=yes";
            };
            # The toolchain's object files and static libraries for this target,
            # by the library that they come from. The package contains a licence
            # for each library that is linked into a program.
            # `crates/generator/AGENTS.md` ("Updating Rust") says what to do if
            # this list needs to change.
            selfContained = map (file: "self-contained/${file}");
            native = lib.concatLists (lib.attrValues
              (lib.optionalAttrs (lib.hasSuffix "-musl" target) {
                musl = selfContained [ "Scrt1.o" "crt1.o" "crti.o" "crtn.o" "libc.a" "rcrt1.o" ];
                compiler-rt = selfContained [ "crtbegin.o" "crtbeginS.o" "crtend.o" "crtendS.o" ];
                libunwind = selfContained [ "libunwind.a" ];
              } // lib.optionalAttrs (target == "x86_64-unknown-linux-musl") {
                # These are only linked into programs that are built with a
                # sanitizer. Ours aren't, so the package has no licence for them.
                sanitizers = map (name: "librustc-stable_rt.${name}.a") [ "asan" "lsan" "msan" "tsan" ];
              }));
          in
          doggerelLib.buildPackage (args // {
            cargoArtifacts = doggerelLib.buildDepsOnly args;
            preBuild = ''
              directory=${toolchain}/lib/rustlib/${target}/lib
              found=$(cd "$directory" && find -L . -name '*.[ao]' | sed 's|^\./||' | LC_ALL=C sort)
              expected=${lib.escapeShellArg (lib.concatStringsSep "\n" (lib.sort lib.lessThan native))}
              if [ "$found" != "$expected" ]; then
                echo "The Rust toolchain has these object files and static libraries in $directory:"
                echo "$found"
                echo "but flake.nix expects these:"
                echo "$expected"
                exit 1
              fi
            '';
            # A program has to run on systems that only have what we say it
            # needs. On Linux, that is nothing. On macOS, it is libSystem, and at
            # least the version of macOS in `crates/generator/package/README.md`.
            postFixup =
              if lib.hasSuffix "-musl" target then ''
                headers=$(${lib.getBin pkgs.binutils-unwrapped}/bin/readelf --wide --program-headers --dynamic $out/bin/doggerel)
                if echo "$headers" | grep -E 'INTERP|NEEDED'; then
                  echo "doggerel isn't statically linked"
                  exit 1
                fi
              '' else ''
                libraries=$(otool -L $out/bin/doggerel | awk 'NR > 1 { print $1 }')
                if [ "$libraries" != /usr/lib/libSystem.B.dylib ]; then
                  echo "doggerel is linked with other libraries than libSystem:"
                  echo "$libraries"
                  exit 1
                fi
                minimum=$(otool -l $out/bin/doggerel | awk '$1 == "minos" { print $2 }')
                if [ "$minimum" != 14.0 ]; then
                  echo "doggerel needs macOS $minimum, but the package's README says 14"
                  exit 1
                fi
              '';
          });

        # The .NET SDK every dotnet-driven test shells out to. Pinned once
        # here and reused for the devShell, the fetch-deps app, and any future
        # build-sandbox use. `nix/deps.json` must cover every package a restore
        # under the default SDK pulls in, so regenerate it (`nix run
        # .#fetch-deps`) when that SDK moves; an incomplete closure fails the
        # offline restore loudly. The second SDK is a second feature band for
        # the per-SDK differentials to grade (`restore_cone_census` pins its
        # cone under each installed SDK).
        dotnet-sdk = pkgs.dotnetCorePackages.combinePackages [
          pkgs.dotnet-sdk_10
          pkgs.dotnetCorePackages.sdk_10_0_1xx
        ];

        # A second dotnet root, never the default: `dotnet-sdk`'s SDKs plus
        # SDK 11, exported as `BORZOI_DOTNET_ROOT_SDK11` for the tests that
        # evaluate the F# compiler corpus's own projects
        # (`fsproj_msbuild_corpus_diff`). The corpus's `global.json` asks for
        # 11.0.100-rc.1 or later within 11.x (`latestMinor`), which no SDK in
        # `dotnet-sdk` satisfies. SDK 11 stays out of `dotnet-sdk` itself:
        # with no `global.json` above them, temporary fixtures and the project
        # corpus cache would resolve it as the newest SDK, and the offline
        # restores, the reference-pack choice and the net10 MSBuild oracle
        # (which cannot load SDK 11's MSBuild) would all move with it.
        dotnet-sdk-corpus = pkgs.dotnetCorePackages.combinePackages [
          pkgs.dotnet-sdk_10
          pkgs.dotnetCorePackages.sdk_10_0_1xx
          pkgs.dotnetCorePackages.sdk_11_0_1xx
        ];

        # A third dotnet root, never the default: `dotnet-sdk`'s SDKs plus
        # SDK 8, exported as `BORZOI_DOTNET_ROOT_SDK8` for the compile-order
        # differentials, which hold the walk to the MSBuild of every SDK in it
        # (`fsproj_compile_order_generative_diff`, #1175). MSBuild's item
        # semantics move between releases, and the walk serves projects built
        # by older SDKs too. SDK 8 stays out of `dotnet-sdk` itself, so the
        # per-SDK censuses and every other test that lists the installed SDKs
        # keep their set. (SDK 11 is not in it: the net10 MSBuild oracle cannot
        # load SDK 11's MSBuild.)
        dotnet-sdk-sdk8 = pkgs.dotnetCorePackages.combinePackages [
          pkgs.dotnet-sdk_10
          pkgs.dotnetCorePackages.sdk_10_0_1xx
          pkgs.dotnetCorePackages.sdk_8_0
        ];

        # A fourth dotnet root, never the default: SDK 8.0.1xx alone, which is
        # how a Linux distribution that packages .NET itself installs SDK 8.
        # Exported as `BORZOI_DOTNET_ROOT_SDK8_1XX` for the compile-order
        # differentials too, since its F# targets, older than SDK 8.0.4xx's,
        # order the files another way; and for the tests that hold workload
        # resolution to its own, also older (`workload_locator_diff`), and load a
        # project on it. It is alone because SDK 8.0.4xx puts the workload set it
        # ships in this one's own band, where this one would apply it. It is
        # unwrapped because the wrapper reaches it through a link, which its own
        # host spells another way than later ones do (#1447).
        dotnet-sdk-sdk8-1xx = pkgs.dotnetCorePackages.sdk_8_0_1xx.unwrapped;

        # A fifth dotnet root, never the default: the released SDK 11 alone, as
        # Microsoft ships it. Exported as `BORZOI_DOTNET_ROOT_SDK11_RELEASE` for
        # the tests that grade every SDK, and for one that loads a project on it.
        # It stays out of `dotnet-sdk-corpus`, whose newest SDK is nixpkgs' own
        # SDK 11, a release candidate at the pinned revision: were that root's
        # newest SDK a release, a `global.json`'s `allowPrerelease` would decide
        # nothing there (`global_json_host_field_diff`).
        #
        # nixpkgs' builder makes one edit to an SDK's own text, an import at the
        # end of `Microsoft.NET.Sdk.targets` of a file outside the SDK; it is
        # left out, so that the tests grade the files Microsoft ships. So are
        # Nix's passes over links, which start several processes for each of the
        # SDK's 1,830: they are relative already, and every one leads to a file
        # of the SDK.
        dotnet-sdk-sdk11-release =
          (pkgs.dotnetCorePackages.buildDotnetSdk ./nix/dotnet-sdk-11.nix)
          .sdk_11_0_100.unwrapped.overrideAttrs {
            postPatch = "";
            dontCheckForBrokenSymlinks = true;
            dontRewriteSymlinks = true;
          };

        # The hostfxr builds the resident server's verified list is graded
        # against, exported as `BORZOI_HOSTFXR_GRADING`: the devshell's own and
        # those `nix/hostfxr-grading.nix` pins. Null on a system the gate does
        # not run on, where nothing is exported and the list's test fails.
        hostfxrGrading = import ./nix/hostfxr-grading.nix {
          inherit pkgs system;
          dotnetRoot = "${dotnet-sdk}/share/dotnet";
        };

        # Offline NuGet store: a content-addressed closure of every package
        # `cargo test` restores (the C# sidecar, fcs-dump, the xUnit tests,
        # the assembly fixtures, and the bundled-e2e synthetic pair). Built
        # from the pinned `nix/deps.json`; regenerate that with
        # `nix run .#fetch-deps`. Because each .nupkg lands in its own store
        # path, a shared binary cache serves the whole set to ephemeral CI
        # builders instead of anyone hitting nuget.org.
        nugetDeps = pkgs.mkNugetDeps {
          name = "borzoi";
          sourceFile = ./nix/deps.json;
        };

        # The C# sidecar (Roslyn metadata-emit service for C# `<ProjectReference>`
        # resolution) as a framework-dependent .NET publish. Built offline from
        # the same `nix/deps.json` closure the devShell restores against — the
        # file is a superset (it also covers fcs-dump / fixtures / tests), and
        # extra entries are harmless: `buildDotnetModule` only fails on a package
        # the restore needs but the closure lacks.
        #
        # Framework-dependent (not self-contained): the LSP spawns it as
        # `dotnet <dll>` using the runtime it already discovered, so the DLL only
        # needs its `net10.0` runtimeconfig — we never invoke buildDotnetModule's
        # own `$out/bin` wrapper. This is the packaging half of plan-doc D13; the
        # runtime discovery half (the `BORZOI_SIDECAR_DLL` override wired up
        # by `sidecarWrap` below) already shipped.
        csharp-sidecar = pkgs.buildDotnetModule {
          pname = "csharp-sidecar";
          version = "0.1.0";
          # Just the sidecar project: drop its dev build outputs and the fixture
          # tree (each fixture is its own project; none is referenced by the
          # csproj, which already `<Compile Remove>`s `test-fixtures/**`).
          src = lib.cleanSourceWith {
            src = ./tools/csharp-sidecar;
            filter = path: type:
              let rel = lib.removePrefix "${toString ./tools/csharp-sidecar}/" (toString path);
              in !(rel == "bin" || lib.hasPrefix "bin/" rel
                 || rel == "obj" || lib.hasPrefix "obj/" rel
                 || rel == "test-fixtures" || lib.hasPrefix "test-fixtures/" rel);
          };
          projectFile = "csharp-sidecar.csproj";
          nugetDeps = ./nix/deps.json;
          # A *single* SDK, not the combined `dotnet-sdk`: buildDotnetModule
          # symlinks the SDK's bundled runtime packs into its offline nuget
          # fallback, and two SDKs contribute the same pack
          # (`microsoft.dotnet.ilcompiler`, …) twice, colliding in
          # `configureNuget`. `dotnet-sdk_10` is the devshell's default SDK, the
          # one `nix/deps.json` covers, so it is sufficient. Run under the
          # matching runtime.
          dotnet-sdk = pkgs.dotnet-sdk_10;
          dotnet-runtime = pkgs.dotnetCorePackages.runtime_10_0;
          executables = [ "csharp-sidecar" ];
        };

        # Wrap the LSP binary so it finds the sidecar via the D13 override env
        # var (see `crates/lsp/src/csharp_sidecar/process.rs::resolve_sidecar_dll`).
        # Pointing at the separate sidecar derivation by store path avoids copying
        # its whole publish tree into the Rust output. `buildDotnetModule`
        # publishes the app under `$out/lib/<pname>/`.
        sidecarWrap = sidecar: {
          nativeBuildInputs = [ pkgs.makeWrapper ];
          postInstall = ''
            wrapProgram $out/bin/borzoi \
              --set BORZOI_SIDECAR_DLL ${sidecar}/lib/csharp-sidecar/csharp-sidecar.dll
          '';
        };

        # Regenerates nix/deps.json. Run as `nix run .#fetch-deps` from the
        # repo root; it restores every project against nuget.org in an
        # isolated home and re-emits the {pname,version,hash} set.
        fetch-deps = pkgs.writeShellApplication {
          name = "fetch-deps";
          runtimeInputs = [
            dotnet-sdk
            pkgs.nuget-to-json
            pkgs.bash
            pkgs.coreutils
            pkgs.findutils
          ];
          text = ''exec bash "''${PWD}/nix/fetch-deps.sh" "$@"'';
        };

        # On macOS the devshell's cargo links with LLVM's lld. nixpkgs' Darwin
        # linker, ld64, writes a compact unwind entry's 24-bit offset into
        # `__eh_frame` without checking that the offset fits. Past 16 MiB of
        # `__eh_frame`, which an unoptimised test binary reaches, an entry
        # then names the wrong place, and a panic unwinding through its
        # function can die of SIGSEGV inside libunwind. lld leaves such an
        # offset out, and libunwind scans for the function instead.
        # `borzoi_oracle_harness::unwind_table` is the check each test binary
        # runs on itself.
        #
        # The linker cargo runs is the stdenv's compiler driver told to use
        # lld: by `-fuse-ld`, which says what kind of linker it is driving,
        # and by path, since lld is not on `PATH`. The script is named `cc`
        # because rustc reads a linker's flavour off its file name. It is
        # cargo's `target.<triple>.linker`, which an ambient `RUSTFLAGS`
        # leaves in force where it would replace `target.<triple>.rustflags`
        # whole.
        darwinLinker = lib.optionalAttrs pkgs.stdenv.hostPlatform.isDarwin {
          "CARGO_TARGET_${pkgs.stdenv.hostPlatform.rust.cargoEnvVarTarget}_LINKER" =
            "${pkgs.writeShellScriptBin "cc" ''
              exec ${pkgs.stdenv.cc}/bin/cc -fuse-ld=lld --ld-path=${pkgs.llvmPackages.lld}/bin/ld64.lld "$@"
            ''}/bin/cc";
        };
      in
      {
        packages = {
          default = borzoi;
          otel = borzoi-otel;
          nugetDeps = nugetDeps;
          # Exposed for isolated verification (`nix build .#csharp-sidecar`) — a
          # faster, narrower check than the full wrapped LSP when iterating on the
          # sidecar's .NET build.
          csharp-sidecar = csharp-sidecar;
          doggerel-linux-x64 = mkDoggerel "x86_64-unknown-linux-musl";
          doggerel-linux-arm64 = mkDoggerel "aarch64-unknown-linux-musl";
        } // lib.optionalAttrs pkgs.stdenv.hostPlatform.isDarwin {
          # This needs Apple's linker and SDK, which are only available on macOS.
          doggerel-osx-arm64 = mkDoggerel "aarch64-apple-darwin";
        };

        apps.fetch-deps = {
          type = "app";
          program = "${fetch-deps}/bin/fetch-deps";
        };

        devShells.default = craneLib.devShell (darwinLinker // {
          inputsFrom = [ borzoi ];

          packages = [
            # For tools/fcs-dump: a small F# binary that prints FCS ASTs so
            # the Rust parser can be differentially tested against the F#
            # compiler's own parser. Pinned to .NET 10 (current stable LTS);
            # the F# compiler source we test against uses a prerelease SDK
            # we don't want to take a dependency on.
            dotnet-sdk
            pkgs.cargo-audit
            # Mutation testing. Runs only in a sandbox: `tools/mutants/run.sh`
            # (a Linux container) or `tools/ci/mutants.sh` (a CI job).
            pkgs.cargo-mutants
          ];

          # Make every `dotnet` invocation under `cargo test` resolve packages
          # from the offline store instead of nuget.org.
          #
          #   - RestoreSources is read by MSBuild as a global property; setting
          #     it overrides whatever sources the user's ~/.nuget config lists,
          #     pinning restore to the local feed (plus the SDK's own
          #     library-packs, which MSBuild always adds). A package missing
          #     from both then fails loudly (NU1101) rather than silently
          #     fetching from the network, so an incomplete deps.json is caught
          #     instead of masked. `unset RestoreSources` if you deliberately
          #     need nuget.org; regenerate the closure with `nix run .#fetch-deps`.
          #
          #   - NUGET_PACKAGES points at a *writable* symlink farm, not the
          #     read-only store directly. F# projects pull an implicit
          #     FSharp.Core that ships in the SDK's library-packs (a different
          #     patch from the one our explicit deps pin); NuGet insists on
          #     installing it into the global-packages folder, which fails if
          #     that folder is read-only. The farm symlinks each store package
          #     in (no copy) while leaving the id-level dirs writable, so NuGet
          #     can drop those few SDK-sourced packages alongside. It's an
          #     inherited env var, so it also governs the bundled-e2e restore
          #     in a temp dir outside the repo. Keyed by the store path, so it
          #     rebuilds when the closure changes; built atomically so an
          #     interrupted shell never leaves a partial farm.
          shellHook = ''
            # Keep this environment alive for as long as the shell is.
            # `nix develop` registers no GC root for the environment it
            # enters; it exports the environment's store path as NIX_GCROOT
            # and leaves the garbage collector to find it in the environments
            # of running processes. Nix reads those on Linux
            # (/proc/<pid>/environ) but not on macOS, where it sees only the
            # files a process has open or mapped. So on macOS nothing roots a
            # `nix develop` shell, and `nix-collect-garbage` deletes whatever
            # of its closure no other root happens to hold (an SDK root
            # under a running `cargo test`, say). Holding the environment
            # open makes it a root the collector sees on both systems: the
            # descriptor passes to the command `nix develop --command` execs
            # and to every child that does not close it, so the environment
            # and its whole closure (every store path below, the shellHook's
            # included) stay live while the shell, or any process still
            # holding the descriptor, runs.
            #
            # Not covered: a collection whose root scan falls between
            # `nix develop` exec'ing this shell and the open below (the time
            # it takes bash to read the environment) does not see the
            # descriptor. Closing that window needs a root registered with a
            # running collection, which needs a Nix client this hook cannot
            # rely on finding (`nix develop --ignore-env` has none on PATH);
            # #1290.
            #
            # `nix print-dev-env` (nix-direnv) sets no NIX_GCROOT; nix-direnv
            # roots its own profile instead.
            if [ -n "''${NIX_GCROOT-}" ]; then
              if ! exec {borzoiGcRootFd}<"$NIX_GCROOT"; then
                echo "borzoi devshell: could not open this shell's environment ($NIX_GCROOT); refusing to start" >&2
                exit 1
              fi
            fi

            # Point cargo at the offline vendored registry (see `cargoVendorDir`
            # above), the cargo counterpart of the NuGet env below. A dedicated
            # CARGO_HOME keeps the generated config out of the developer's
            # ~/.cargo while staying writable for cargo's own bookkeeping; it's
            # keyed by the vendor-dir store path, so it's recreated whenever
            # `Cargo.lock` changes. CARGO_NET_OFFLINE is belt-and-suspenders:
            # with the vendor dir wired up nothing should need the network, so
            # any gap — e.g. a dependency added to a Cargo.toml without
            # re-vendoring — fails loudly with an offline error instead of
            # silently flaking on a blocked crates.io fetch. `unset
            # CARGO_NET_OFFLINE` (and the CARGO_HOME override) if you
            # deliberately need crates.io, e.g. `cargo add`; the vendor closure
            # refreshes on the next `nix develop` once `Cargo.lock` changes.
            export CARGO_NET_OFFLINE=true
            cargoHome="''${XDG_CACHE_HOME:-$HOME/.cache}/borzoi/cargo/${baseNameOf cargoVendorDir}"
            # crane's `vendorCargoDeps` emits its generated source-replacement
            # config at the *root* of the vendor dir ($out/config.toml), not
            # under .cargo/ (the latter is only how crane *captures* a project's
            # own config on the way in). Its `directory =` keys are absolute
            # store paths, so copying just this one file into a standalone
            # CARGO_HOME fully wires source replacement — this mirrors crane's
            # own configureCargoVendoredDepsHook, which appends the same file to
            # $CARGO_HOME/config.toml during its builds.
            if [ ! -f "$cargoHome/config.toml" ]; then
              mkdir -p "$cargoHome"
              cp ${cargoVendorDir}/config.toml "$cargoHome/config.toml"
            fi
            export CARGO_HOME=$cargoHome
            # The `Cargo.lock` that registry was vendored from. A shell outlives
            # it (direnv, or a long-lived editor or agent) and serves other
            # worktrees, so `tools/manifest-merge.sh` uses the ambient cargo
            # only where this matches the lock it builds against.
            export BORZOI_CARGO_LOCK_SHA256=${builtins.hashFile "sha256" ./Cargo.lock}

            export DOTNET_ROOT=${dotnet-sdk}/share/dotnet
            # Not on PATH and never DOTNET_ROOT: only the tests that evaluate
            # the corpus's own projects point their children at it (see
            # `dotnet-sdk-corpus` above).
            export BORZOI_DOTNET_ROOT_SDK11=${dotnet-sdk-corpus}/share/dotnet
            # Likewise only for the compile-order differentials' oracles (see
            # `dotnet-sdk-sdk8` above).
            export BORZOI_DOTNET_ROOT_SDK8=${dotnet-sdk-sdk8}/share/dotnet
            # Likewise (see `dotnet-sdk-sdk8-1xx` above).
            export BORZOI_DOTNET_ROOT_SDK8_1XX=${dotnet-sdk-sdk8-1xx}/share/dotnet
            # Likewise (see `dotnet-sdk-sdk11-release` above).
            export BORZOI_DOTNET_ROOT_SDK11_RELEASE=${dotnet-sdk-sdk11-release}/share/dotnet
            ${lib.optionalString (hostfxrGrading != null) ''
              # See `hostfxrGrading` above.
              export BORZOI_HOSTFXR_GRADING=${hostfxrGrading}
            ''}
            export DOTNET_CLI_TELEMETRY_OPTOUT=1
            export DOTNET_NOLOGO=1
            export DOTNET_SKIP_FIRST_TIME_EXPERIENCE=1
            export DOTNET_NUGET_SIGNATURE_VERIFICATION=false
            export RestoreSources=${nugetDeps}/share/nuget/source

            # Point the differential/MSBuild-diff tests at the pinned F#
            # source tree (the `fsharp-src` flake input), so the corpus
            # revision is content-addressed and the tests need no on-disk
            # checkout of the F# compiler.
            export BORZOI_CORPUS=${fsharp-src}
            # Likewise the `myriad-src` input.
            export BORZOI_MYRIAD_CORPUS=${myriad-src}

            nugetStore=${nugetDeps}/share/nuget/packages
            nugetFarm="''${XDG_CACHE_HOME:-$HOME/.cache}/borzoi/${baseNameOf nugetDeps}"
            if [ ! -e "$nugetFarm" ]; then
              mkdir -p "$(dirname "$nugetFarm")"
              tmp=$(mktemp -d "''${nugetFarm}.XXXXXX")
              for idp in "$nugetStore"/*; do
                id=''${idp##*/}
                mkdir -p "$tmp/$id"
                for vp in "$idp"/*; do
                  ln -sfn "$vp" "$tmp/$id/''${vp##*/}"
                done
              done
              mv "$tmp" "$nugetFarm" 2>/dev/null || rm -rf "$tmp"
            fi
            export NUGET_PACKAGES=$nugetFarm

            # Warm .NET first-time-use *serially*, once, before anything fans
            # out. The first `dotnet` command in a fresh home runs NuGet's
            # one-time migration (NuGet.Common.Migrations.MigrationRunner),
            # which takes a process-global named mutex "NuGet-Migrations". On
            # Unix coreclr backs that mutex with files under a hardcoded
            # /tmp/.dotnet/shm/session<N> path (it ignores TMPDIR). When `cargo
            # test` then fans out parallel `dotnet build`s on a cold machine,
            # they race that directory's creation and one dies with
            #   IOException: 'NuGet-Migrations' … mkdir(".../shm/session<N>") …
            #   errno == EEXIST    (dotnet/runtime#91987).
            # DOTNET_SKIP_FIRST_TIME_EXPERIENCE above does NOT suppress this
            # migration on .NET 10 (verified: the sentinel is still written), so
            # we force it to happen here under a single serial invocation. Once
            # the migration sentinel exists every later `dotnet` skips the
            # configurer entirely and never touches the shm path, so the race
            # window is closed. Gated on the sentinel so warm shells pay nothing;
            # `|| true` keeps a hiccup from breaking `nix develop`.
            nugetMigration="''${XDG_DATA_HOME:-$HOME/.local/share}/NuGet/Migrations/1"
            if [ ! -f "$nugetMigration" ]; then
              dotnet nuget locals all --list >/dev/null 2>&1 || true
            fi
          '';
        });
      }
    );
}
