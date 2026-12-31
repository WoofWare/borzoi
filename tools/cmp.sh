#!/usr/bin/env bash
# cmp.sh CASEDIR OURS_DLL REAL_DLL
c=$1; T="$(cd "$(dirname "$0")" && pwd)"
$T/types.sh "$2" > $c/ours.types 2>&1; $T/types.sh "$3" > $c/real.types 2>&1
if diff $c/ours.types $c/real.types > $c/types.diff; then echo "TYPES SAME"; else echo "TYPES DIFFER:"; head -20 $c/types.diff; fi
