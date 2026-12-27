#!/usr/bin/env bash
# Every table of the plan, through compare2.py. One JSON line per entry.
P=/tmp/claude-0/s/966078398600/scratchpad/probe
run() { python3 $P/compare2.py "$@" --targets "BeforeBuild;BuildOnlySettings;PrepareForBuild;PreBuildEvent;ResolveReferences" --query-prop DisablePackageAssetsCache=true; }
run /tmp/claude-0/s/966078398600/scratchpad/exp2279/a/App/App.fsproj --label "2277/sdk10"
run /tmp/claude-0/s/966078398600/scratchpad/exp2279/sdk8/App/App.fsproj --root $BORZOI_DOTNET_ROOT_SDK8 --label "2277/sdk8"
for c in $(cat /tmp/claude-0/s/966078398600/scratchpad/exp2279/nine/cases.txt; echo); do [ -n "$c" ] && run /tmp/claude-0/s/966078398600/scratchpad/exp2279/nine/$c/App.fsproj --label "nine/$c"; done
while read c t; do [ -z "$c" ] && continue; if [ "$t" = - ]; then run /tmp/claude-0/s/966078398600/scratchpad/exp2279/cross/$c/App.fsproj --label "cross/$c"; else run /tmp/claude-0/s/966078398600/scratchpad/exp2279/cross/$c/App.fsproj --tfm $t --label "cross/$c"; fi; done < <(cat /tmp/claude-0/s/966078398600/scratchpad/exp2279/cross/cases.txt; echo)
for app in /tmp/claude-0/s/966078398600/scratchpad/exp2279/grid/App*/; do n=$(basename $app); run $app/$n.fsproj --label "grid/$n"; done
run /tmp/claude-0/s/966078398600/scratchpad/exp2279/steer/App/App.fsproj --label steer/before-build-target
run /tmp/claude-0/s/966078398600/scratchpad/exp2279/steer/Plain/App.fsproj --label steer/plain
