#!/bin/sh
# Build the Mac app. GPUI 0.3 needs a newer Rust than the machine's default.
cd "$(dirname "$0")" && CARGO_TARGET_DIR=target/app cargo +1.100.1 "${@:-check}" -p ugot -j 5
