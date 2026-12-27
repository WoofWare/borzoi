#!/bin/bash
source <tmp>
W=<study>
export TMPDIR=$W/tmp CARGO_HOME=$W/cargo-home CARGO_TARGET_DIR=$W/target CARGO_BUILD_JOBS=3
unset RUSTFLAGS
cd $W/clone && exec nice -n 12 cargo build --offline --profile nr -p nrreplay
