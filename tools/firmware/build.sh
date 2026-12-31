#!/bin/bash
# Purpose: build example firmware that has no tracked ELF, without writing into the submodule.
# Reference: Req: ACC-012, docs/acceptance.html
#
# usage: tools/firmware/build.sh [example directory...]
# The sources are the commit checked out in the submodule, exported with `git archive`, so local
# changes there take no part. Every output goes to target/firmware, which git ignores.
#
# LLVM_DIR  directory with bin/clang, bin/ld.lld and compiler-rt for the e200
# EWL_REPO  a clone of e200_ewl2 that has the commit the examples ask for
set -euo pipefail
root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
examples=$root/firmware/DEVKIT-MPC5744P-Examples
out=$root/target/firmware
llvm=${LLVM_DIR:-$HOME/.platformio/packages/toolchain-powerpc-e200-vle}
ewl_repo=${EWL_REPO:-$examples/third_party/e200_ewl2}
[ $# -gt 0 ] || set -- basics/Hello_World basics/Hello_World_PLL_Interrupt \
  basics/Hello_World_FreeRTOS basics/HeartBeatCAN llvm-ir/RGB_LED_Blink \
  safety/FLASH_ECC_Error_Injection_MPC5744P safety/FCCU_MPC5744P \
  safety/SIUL_RegisterProtection_MPC5744P safety/XBIC_DMA_MPC5744P

[ -e "$examples/.git" ] || { echo "submodule is not checked out: $examples" >&2; exit 2; }
[ -x "$llvm/bin/clang" ] || { echo "no clang in $llvm, set LLVM_DIR" >&2; exit 2; }
commit=$(git -C "$examples" rev-parse HEAD)
ewl=$(git -C "$examples" rev-parse HEAD:third_party/e200_ewl2)
[ -e "$ewl_repo/.git" ] && git -C "$ewl_repo" cat-file -e "$ewl^{commit}" ||
  { echo "$ewl_repo is no clone with e200_ewl2 commit $ewl, set EWL_REPO" >&2; exit 2; }

src=$out/src
rm -rf "$src"
mkdir -p "$src/third_party/e200_ewl2" "$out/toolchain/bin" "$out/elf"
git -C "$examples" archive "$commit" | tar -x -C "$src"
git -C "$ewl_repo" archive "$ewl" | tar -x -C "$src/third_party/e200_ewl2"

# The makefiles want the names with the target in front, and this package has the plain ones.
for t in clang clang++ ld.lld llvm-objcopy llvm-objdump llvm-size llvm-nm llvm-ar; do
  ln -sfn "$llvm/bin/$t" "$out/toolchain/bin/powerpc-unknown-eabi-$t"
done

status=0
for e in "$@"; do
  name=${e##*/} log=$out/elf/${e##*/}.log
  rm -f "$out/elf/$name".{elf,json}
  if ! make -C "$src/examples/$e" V=1 LLVM_TOOLCHAIN_DIR="$out/toolchain" >"$log" 2>&1 ||
    [ ! -f "$src/examples/$e/$name.elf" ]; then
    echo "FAILED $e, see $log" >&2
    status=1
    continue
  fi
  cp "$src/examples/$e/$name.elf" "$out/elf/"
  # The ELF holds the build path in its debug information. The binary image has the loaded bytes
  # only, so its hash is the same in every checkout.
  sum() { sha256sum "$1" | cut -d' ' -f1; }
  cat >"$out/elf/$name.json" <<JSON
{
  "example": "$e",
  "source_commit": "$commit",
  "ewl_commit": "$ewl",
  "compiler": "$("$llvm/bin/clang" --version 2>/dev/null | head -1)",
  "flags": "$(sed -e 's/clang version.*//' -e 's/"//g' -e "s#$src/##g" -e 's#.*eabi-clang ##' "$src/examples/$e/cc.args" 2>/dev/null | tr -s ' \n' ' ')",
  "elf_sha256": "$(sum "$out/elf/$name.elf")",
  "image_sha256": "$(sum "$src/examples/$e/$name.bin")"
}
JSON
  echo "$name $(sum "$src/examples/$e/$name.bin")"
done
exit $status
