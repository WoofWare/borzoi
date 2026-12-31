#!/usr/bin/env bash
# case.sh CASEDIR PROJ_REL [sdk8]: restore, ours, real build, compare types of ours vs real /out
set -u
T="$(cd "$(dirname "$0")" && pwd)"
c=$1; p=$c/$2; D=$DOTNET_ROOT/dotnet; [ "${3:-}" = sdk8 ] && D=$BORZOI_DOTNET_ROOT_SDK8/dotnet
shift 2; [ "${1:-}" = sdk8 ] && shift
(cd $c && $D restore -nologo -v:q "$p" >/dev/null 2>&1) || echo "restore failed"
rm -rf $c/.ours; mkdir -p $c/.ours/out
find $c -path $c/.ours -prune -o -type f -newer $c/.ours -print > /dev/null
touch $c/.ours/stamp; sleep 1
echo "== ours"; python3 $T/ours.py $D $p $c/.ours/out "$@"
echo "== files written outside .ours/out since ours started (excluding obj/):"
find "$T/.." -newer $c/.ours/stamp -type f 2>/dev/null | grep -v -e '/obj/' -e "$c/.ours/" -e '/tools/' | head
echo "== real"; out=$($T/real.sh $D $p -p:NonExistentFile=__NonExistentSubDir__/__NonExistentFile__ 2>&1); echo "$out" | grep -E "error|Warn|->" | head -5
