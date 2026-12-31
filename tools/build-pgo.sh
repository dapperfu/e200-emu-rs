#!/bin/bash
# Purpose: build e200-sim with profile-guided optimization, which orders the code by how often
#   the example programs use it.
# Rationale: The interpreter is made of many small branches. A profile saves up to a quarter of
#   the time, where wider vector instructions do not help at all (docs/performance.html).
# Assumptions: The firmware of the training scenarios is built (docs/acceptance.html).
# Constraints: llvm-profdata has to come from the LLVM of the compiler. It is a part of the rustup
#   component llvm-tools, which this script does not install.
# Reference: Req: TIME-004, plans/20261231_111250_simulation-speed.md
#
# usage: tools/build-pgo.sh [TOOLCHAIN]
# TOOLCHAIN is a name of rustup, such as stable or nightly. The program is
# target/pgo/release/e200-sim. The normal build in target/release stays as it is.
set -euo pipefail
cd "$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"
[ $# -eq 0 ] || export RUSTUP_TOOLCHAIN=$1
host=$(rustc -vV | sed -n 's/^host: //p')
profdata=$(rustc --print sysroot)/lib/rustlib/$host/bin/llvm-profdata
[ -x "$profdata" ] || {
  echo "no $profdata. 'rustup component add llvm-tools' installs it" >&2
  exit 2
}
# Different kinds of programs: timers, polling, DMA, ADC, three cores, an operating system.
training=(blink5 fault-manager mpc5748g-i2c mpc5748g-adc buttons-pot-can freertos-xcp)

out=$PWD/target/pgo
raw=$out/raw
rm -rf "$raw"
RUSTFLAGS="-C profile-generate=$raw" CARGO_TARGET_DIR=$out/training \
  cargo build --release -p e200-cli
files=()
for name in "${training[@]}"; do files+=("scenarios/$name.yaml"); done
"$out/training/release/e200-sim" test "${files[@]}"
"$profdata" merge -o "$out/all.profdata" "$raw"/*.profraw
RUSTFLAGS="-C profile-use=$out/all.profdata" CARGO_TARGET_DIR=$out \
  cargo build --release -p e200-cli
echo "$out/release/e200-sim"
