#!/bin/bash
# How long each key takes in a made-up mailbox of 100,000 messages, from the key to the drawn frame.
# bench.sh [FOLDER]: the folder keeps the mailbox (800 MB) for the next time. Takes some minutes; leave the Mac alone.
set -euo pipefail
cd "$(dirname "$0")/../../.."
folder=${1:-${TMPDIR:-/tmp}/ugot-bench}
mkdir -p "$folder"; chmod 700 "$folder"
bin=target/app/release/ugot
# An old binary would not know --bench and open the real mail instead.
rm -f "$bin"
./check.sh build --release --features bench
[ "$(strings -a "$bin" | grep -c 'ms from key to drawn frame')" -ge 1 ] || { echo "$bin has no benchmark in it"; exit 3; }
export BENCH_T0=$(python3 -c 'import time;print(int(time.time()*1000))')
exec perl -e 'alarm shift; exec @ARGV' 1200 "$bin" --bench "$folder/mail.db"
