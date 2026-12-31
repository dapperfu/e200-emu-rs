#!/bin/bash
# Purpose: build the acceptance programs of this repository.
# Reference: Req: SCN-015, ACC-010, ACC-012, docs/acceptance.html
#
# usage: firmware/acceptance/build.sh
# Each directory beside this script is one program. They share start.S and acceptance.ld. NAME.elf
# and its record NAME.json go to target/firmware/elf, which git ignores.
#
# LLVM_DIR  directory with bin/clang and bin/ld.lld for the e200
set -euo pipefail
root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
llvm=${LLVM_DIR:-$HOME/.platformio/packages/toolchain-powerpc-e200-vle}
out=$root/target/firmware/elf
flags="--target=powerpc-unknown-eabi -mcpu=e200z4251n3 -mbig-endian -mvle -mregnames -mhard-float \
-std=c11 -O1 -g -ffreestanding -fno-common -Wall -Wextra -Werror"
[ -x "$llvm/bin/clang" ] || { echo "no clang in $llvm, set LLVM_DIR" >&2; exit 2; }
shared="firmware/acceptance/start.S firmware/acceptance/acceptance.ld firmware/acceptance/build.sh"
mkdir -p "$out"
cd "$root"

for dir in firmware/acceptance/*/; do
  dir=${dir%/} name=${dir##*/}
  # shellcheck disable=SC2086
  "$llvm/bin/clang" $flags -c firmware/acceptance/start.S -o "$out/$name-start.o"
  # shellcheck disable=SC2086
  "$llvm/bin/clang" $flags -c "$dir/main.c" -o "$out/$name-main.o"
  "$llvm/bin/ld.lld" -T firmware/acceptance/acceptance.ld --gc-sections --fatal-warnings \
    "$out/$name-start.o" "$out/$name-main.o" -o "$out/$name.elf"
  rm "$out/$name-start.o" "$out/$name-main.o"
  "$llvm/bin/llvm-objcopy" -O binary "$out/$name.elf" "$out/$name.bin"
  image=$(sha256sum "$out/$name.bin" | cut -d' ' -f1)
  # shellcheck disable=SC2086
  dirty=$(git status --porcelain -- "$dir" $shared)
  # shellcheck disable=SC2086
  cat >"$out/$name.json" <<JSON
{
  "program": "$dir",
  "source_commit": "$(git log -1 --format=%H -- "$dir" $shared)${dirty:+ with local changes}",
  "compiler": "$("$llvm/bin/clang" --version 2>/dev/null | head -1)",
  "flags": "$flags",
  "elf_sha256": "$(sha256sum "$out/$name.elf" | cut -d' ' -f1)",
  "image_sha256": "$image"
}
JSON
  echo "$name $image"
done
