#!/bin/bash
# Purpose: build MPC5748G example firmware, which has no tracked ELF, outside of the submodule.
# Reference: Req: ACC-012, docs/acceptance.html
#
# usage: tools/firmware/build-mpc5748g.sh [example...]
# Each example has one program per core. They are joined into target/firmware/mpc5748g/<name>.elf.
# Without a name, all examples are built that hold one program per core.
# The sources are the commit checked out in the submodule, exported with `git archive`. Nothing is
# written to the submodule.
#
# MPC5748G_EXAMPLES  another checkout, or a folder of sources without git
# LLVM_DIR  directory with bin/clang, bin/ld.lld and compiler-rt for the e200
set -euo pipefail
tools=$(cd "$(dirname "$0")" && pwd)
root=$(git -C "$tools" rev-parse --show-toplevel)
examples=${MPC5748G_EXAMPLES:-$root/firmware/DEVKIT-MPC5748G-Examples}
out=$root/target/firmware/mpc5748g
llvm=${LLVM_DIR:-$HOME/.platformio/packages/toolchain-powerpc-e200-vle}

[ -e "$examples/make/cores.txt" ] || { echo "submodule is not checked out: $examples" >&2; exit 2; }
[ -x "$llvm/bin/clang" ] || { echo "no clang in $llvm, set LLVM_DIR" >&2; exit 2; }

src=$out/src
rm -rf "$src"
mkdir -p "$src" "$out/bin"
if [ -e "$examples/.git" ]; then
  commit=$(git -C "$examples" rev-parse HEAD)
  git -C "$examples" archive "$commit" | tar -x -C "$src"
else
  commit=unversioned
  cp -r "$examples/." "$src"
fi
# cores.txt also lists examples that are not in the repository.
[ $# -gt 0 ] || set -- $(sed -n 's/^example=\([^ ]*\) core=0 dir=\([^ ]*\) .* kind=core$/\1 \2/p' "$src/make/cores.txt" |
  while read -r name dir; do [ ! -d "$src/$dir" ] || echo "$name"; done)
for t in clang clang++ ld.lld llvm-objcopy llvm-objdump llvm-size llvm-nm llvm-ar; do
  ln -sfn "$llvm/bin/$t" "$out/bin/powerpc-unknown-eabi-$t"
done
export PATH=$out/bin:$PATH

status=0
for e in "$@"; do
  log=$out/$e.log
  rm -f "$out/$e.elf"
  : >"$log"
  for dir in $(sed -n "s/^example=$e core=[012] dir=\([^ ]*\) .*/\1/p" "$src/make/cores.txt"); do
    make -C "$src/$dir" V=1 all >>"$log" 2>&1 || true
  done
  if ! "$tools/merge_elf.py" "$out/$e.elf" "$src/build/$e"/core[012]/flash/"$e.elf" 2>>"$log"; then
    echo "FAILED $e, see $log" >&2
    status=1
    continue
  fi
  echo "$e $commit $(sha256sum "$out/$e.elf" | cut -d' ' -f1)"
done
exit $status
