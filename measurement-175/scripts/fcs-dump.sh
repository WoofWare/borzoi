#!/usr/bin/env bash
export DOTNET_ROOT=/nix/store/l4ki7jq5c7zkd81zga6najjn8lh7ppiy-dotnet-wrapped-combined/share/dotnet
unset NUGET_PACKAGES RestoreSources
exec $DOTNET_ROOT/dotnet /tmp/claude-0/s/854233809383/scratchpad/fcsd/fcs-dump.dll "$@"
