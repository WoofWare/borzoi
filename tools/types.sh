#!/usr/bin/env bash
"$DOTNET_ROOT/dotnet" "$(dirname "$0")/typelist-bin/typelist.dll" "$1"
