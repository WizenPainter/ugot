#!/bin/sh
# Makes src/bridge_pb.rs from bridge.proto. Only needed after a change to it. Needs protoc.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/src"
cat > "$tmp/Cargo.toml" <<'T'
[package]
name = "make"
version = "0.0.0"
edition = "2021"
[dependencies]
tonic-prost-build = "=0.14.11"
T
cat > "$tmp/src/main.rs" <<'T'
fn main() {
    let dir = std::env::args().nth(1).unwrap();
    tonic_prost_build::configure().out_dir(".").compile_protos(&[format!("{dir}/bridge.proto")], &[dir]).unwrap();
}
T
(cd "$tmp" && cargo +1.100.1 run -q -- "$here")
{ echo "// Made by proto/make.sh from proto/bridge.proto. Do not edit."; sed "s/super::bool/bool/g" "$tmp/grpc.rs"; } > "$here/../src/bridge_pb.rs"
