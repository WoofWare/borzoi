# The hostfxr builds the resident server's verified list is graded against
# (`crates/lsp/tests/all/sdk_host_verified.rs`), as one directory laid out as
# an install's `host/fxr`: `$out/host/fxr/<version>/libhostfxr.{so,dylib}`.
# The devshell exports it as `BORZOI_HOSTFXR_GRADING`, and the list is
# exactly the versions in it that pass the grading.
#
# It holds the devshell's own hostfxr (`dotnetRoot`'s, linked in place) and
# each version `builds` names that the devshell does not provide: Microsoft's
# published build, pinned by the SHA-512 Microsoft publishes for the file in
# https://builds.dotnet.microsoft.com/dotnet/checksums/<version>-sha.txt.
# On Linux that file is the `dotnet-hostfxr-<version>-x64.deb` package,
# whose library alone is extracted and given a RUNPATH into the store; on
# macOS it is the `dotnet-runtime-<version>-osx-arm64.tar.gz` archive, whose
# library is extracted unchanged.
#
# Every version names a build for each system in `systems`, the systems the
# gate runs on (CI's Linux, the pre-push gate's macOS), so both grade the
# same set; the list has no platform dimension, and each gate holds it to
# what it graded. On any other system there is no grading set (null).
{ pkgs, system, dotnetRoot }:
let
  inherit (pkgs) lib;
  systems = [ "aarch64-darwin" "x86_64-linux" ];
  builds = {
    "8.0.34" = {
      x86_64-linux = "42ed8595b128a1fb8f4fdc85550d9aa26298f1ab4658fed20cf13a490c9a47195b4b591cbc2ccafe853accc32c78806bd46fdd44383e6391cdc2f5eb33c827b1";
      aarch64-darwin = "7f0eef5544daafc6e7674f86b2ac5291f59f1a060e5540c74be5f7fe8e76654297e8164e6cdc98e0c7a6bb76d9577578ec5452667077515380e5d45d9214d9d1";
    };
    "9.0.23" = {
      x86_64-linux = "a2f794e3d34e899606ad6175c34f27ed438a1820515672ff4b89b45ac2eba08323a80fbf9b0c9a21efc1ccf5d97e9a4f228307896340da4a5923d643bd31a957";
      aarch64-darwin = "9c1cc0308303460ef8474c0e7ca19b737e2d34e5898af3ff6a9c0846fff3b8eb2f1cdcb9cb6fd46737dc39800c0b87c0d6e272a9afae9068b488089fba3ff71e";
    };
    "10.0.11" = {
      x86_64-linux = "5240d3231dbbb704c000541f81458576931bf96f5c1d331df2a4954bcf01e83dd6d46c0dafd1fcc5bc0495c8aad0a09cdb2e6e857945849eb04891a9b4966688";
      aarch64-darwin = "e96a8a8108d5a3b70e827567b2493ede540f3705c1209e7f34736ba6aa398dd4d0d15f31eb667c9cca3dbcd30ad83b315a86d5e9a13fd2c370e2fc0cece72436";
    };
    "10.0.13" = {
      x86_64-linux = "1d8cae78b2b61c163ecc0b85498f0f62d026c23d6bc188cf28f8bc3f2600454ed8a18fd9086d8c7e7ec3b849cf4f69bd323c01fab92d6df35345d73c48c2de63";
      aarch64-darwin = "339c5b031b5fd7d64edd27314a1d0f8a1320b8c61f9ac305c1d4cdb61c94bc438482867ceea09d38fc7194da2a05e6a86b164992a5ec793ea3d65ccce0ea6bac";
    };
    "10.0.14" = {
      x86_64-linux = "a0451922da71027b4434c4afe6b8ec5d83a1ab75bf225a423a87d610d7889428e2e1ce9c5cd25d274d9d9eab9a29a0b67278ad1edcd693f19dc68ff92eefc9c7";
      aarch64-darwin = "19c5781dc2f87600865886b8774a4c5851caf1f5cf3f591185b922b0e51dea6b8c0ed0bf80ae4d3be2e083db662124258743e779fab6885322d641eff52b0382";
    };
    "10.0.15" = {
      x86_64-linux = "f9f58c0efcaf7e7e7ac33b4ed5f5b45b710c7191341dd3ff4a0d67b89178cd9da235431f966c3c3c1c558c9e9aeb931cd7035ac3ef01632e45f5f55e423d9be8";
      aarch64-darwin = "185c264d9e45f14da8c0b2b49a24d3a7aea471999a83aeed7a2bf164430292aabc15d9c22d2eb44b26576a4e331ca0f6b564805eb2f6588d5a290f026b86cce0";
    };
    "10.0.16" = {
      x86_64-linux = "f6fe54811e48061fa671f3a78fcb45a21eaacf6b620ca260cf4e968dd7ab765d3c5723b31bbf3de6cdac747f2c3d7af511dff3bc31ce79aa7085b059bc21dd67";
      aarch64-darwin = "33373e33c543962c02936761c1f5f0fa766896b503f878bc4b6bcb153175f1595e2788c40a9c8592bfc338cfc13080189668cc9b97dba396d8370dee1ba727f7";
    };
    "11.0.0" = {
      x86_64-linux = "132786e4137b12c75cd78a134df6edd8860bc824f21709c8ab44fd21cdfceae25347b6921ce3cff53d23adb496dbb0914b64ac7633bcc10b79d1592fa696cd9f";
      aarch64-darwin = "1e09943c0fc580e4781726a9b7264b35e5052c78129619b102b295952f6a87e1805dce85864eda0dd913ab38da47649ba96a8043a638dc0be979685ea6fcc72d";
    };
    "11.0.1" = {
      x86_64-linux = "893b065e53dedc5f714b08c0886ec13e67fad0acc7cde3d83d7e97848c5323f73ad57723d31feec1cbf5b6d23d93d847845bb3f8d837fc30c5246d8e528a3931";
      aarch64-darwin = "ea3ba381d3313ef87fdcc8efbfdf2ad5f45e0dfec1d33e6a79a9780d0a3f300717c8f58a2d8d5ba6fe1ce3847c33a78740b993753470a505895cdfecb30c695a";
    };
  };
  library = if pkgs.stdenv.hostPlatform.isDarwin then "libhostfxr.dylib" else "libhostfxr.so";
  extracted = version: hashes:
    assert lib.assertMsg (lib.attrNames hashes == systems)
      "nix/hostfxr-grading.nix: ${version} names builds for ${toString (lib.attrNames hashes)}, not exactly ${toString systems}";
    let
      within = "host/fxr/${version}/${library}";
      linux = system == "x86_64-linux";
      src = pkgs.fetchurl {
        url =
          if linux then
            "https://builds.dotnet.microsoft.com/dotnet/Runtime/${version}/dotnet-hostfxr-${version}-x64.deb"
          else
            "https://builds.dotnet.microsoft.com/dotnet/Runtime/${version}/dotnet-runtime-${version}-osx-arm64.tar.gz";
        sha512 = hashes.${system};
      };
    in
    pkgs.runCommand "hostfxr-${version}" { nativeBuildInputs = lib.optionals linux [ pkgs.stdenv.cc.bintools pkgs.patchelf ]; } (
      if linux then ''
        ar x ${src} "$(ar t ${src} | grep '^data\.tar\.')"
        tar -xf data.tar.* ./usr/share/dotnet/${within}
        patchelf --set-rpath ${lib.makeLibraryPath [ pkgs.stdenv.cc.cc.lib ]} usr/share/dotnet/${within}
        install -D -m 555 usr/share/dotnet/${within} $out/${within}
      '' else ''
        tar -xzf ${src} ./${within}
        install -D -m 555 ${within} $out/${within}
      ''
    );
in
if !(lib.elem system systems) then
  null
else
  pkgs.runCommand "hostfxr-grading" { } ''
    mkdir -p $out/host/fxr
    for dir in ${dotnetRoot}/host/fxr/*; do
      ln -sn "$dir" "$out/host/fxr/''${dir##*/}"
    done
    # A pinned version the devshell already provides is graded as the
    # devshell's build, the one the rest of the suite loads.
    for dir in ${lib.concatMapStringsSep " " (v: "${extracted v builds.${v}}/host/fxr/${v}") (lib.attrNames builds)}; do
      if [ ! -L "$out/host/fxr/''${dir##*/}" ]; then
        ln -sn "$dir" "$out/host/fxr/''${dir##*/}"
      fi
    done
  ''
