#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
echo 'unsigned long step(unsigned long x) { return x + 37; }' >"$tmp/step.c"
"${CLANG:-clang}" --target=aarch64-linux-android24 -ffreestanding -fPIC -O2 -c "$tmp/step.c" -o "$tmp/step.o"
"$(rustc --print sysroot)/lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-lld" -flavor gnu -shared -e step "$tmp/step.o" -o "$tmp/step.so"
readelf -h -x .text "$tmp/step.so"
cargo run --locked --offline -p binary-translator --example android_leaf -- "$tmp/step.so"
