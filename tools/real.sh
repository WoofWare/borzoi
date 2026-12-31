#!/usr/bin/env bash
# real.sh DOTNET PROJECT [extra...]: a plain dotnet build (as the tests do, plus forced compile)
dotnet=$1; proj=$2; shift 2
cd "$(dirname "$proj")" && DOTNET_CLI_USE_MSBUILD_SERVER=0 "$dotnet" build -nologo -m:1 -nodeReuse:false "$@" "$proj"
