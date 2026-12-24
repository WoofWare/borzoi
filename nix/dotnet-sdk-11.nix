# .NET SDK 11.0.100, the first release of SDK 11, as Microsoft published it.
#
# The pinned `nixpkgs` predates that release: its `sdk_11_0_1xx` is a release
# candidate. So this file describes the release in the form of nixpkgs' own
# `releases.nix` files, for nixpkgs' builder of them
# (`dotnetCorePackages.buildDotnetSdk`), which patches the Linux binaries to
# find their libraries in the store. Once `nixpkgs` has a released SDK 11,
# `flake.nix` can take that one and this file can go.
#
# Each hash is the SHA-512 Microsoft publishes for the file, in
# https://builds.dotnet.microsoft.com/dotnet/checksums/11.0.0-sha.txt.
{ buildNetSdk, ... }:
let
  version = "11.0.100";
  srcs = builtins.mapAttrs
    (rid: hash: {
      url = "https://builds.dotnet.microsoft.com/dotnet/Sdk/${version}/dotnet-sdk-${version}-${rid}.tar.gz";
      inherit hash;
    })
    {
      linux-arm64 = "sha512-z6JIuxN3YG6GhgL7W01m+ha3VGFWWTk30ZgvfyFC5t7XbXHEom79q5n4fEarQMPGcqsbV+9/olRJ7+WxQKVa9A==";
      linux-x64 = "sha512-G+ycyi7GibHoAkW4TytTyUQdGqbazPLOsnSQdov/qVlU+lhb0nXe8xBp2HTVQ9m6nmWR/preLb2fNOxcD9AFDA==";
      osx-arm64 = "sha512-bIl44KjySgS2mlOf4p7fDGjjJH5G4kr7SSDuR54s4SVrF/3wYm+INbnHQ3hMCLQOyyWr3Y3Un8mdBA2vHdtN4g==";
    };
  none = builtins.mapAttrs (_: _: [ ]) srcs;
in
{
  sdk_11_0_100 = buildNetSdk {
    inherit version srcs;
    # What nixpkgs hands a package built with the SDK: the packages of its
    # offline restore and the runtimes to run it on. Nothing here is built so.
    commonPackages = [ ];
    hostPackages = none;
    targetPackages = none;
    runtime = { };
    aspnetcore = { };
  };
}
