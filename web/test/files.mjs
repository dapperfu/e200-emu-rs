// Run: node --test web/test/*.mjs
// Verifies WEB-016, WEB-017.
import assert from "node:assert/strict";
import test from "node:test";
import { Files, closest, isElf, parts } from "../js/files.js";

const file = (path, text = path) => Object.assign(new File([text], path.split("/").pop()), { webkitRelativePath: path });

test("paths of both systems, with dots", () => {
  assert.deepEqual(parts("/work/fw/build/../src/./main.c"), ["work", "fw", "src", "main.c"]);
  assert.deepEqual(parts("C:\\work\\fw\\src\\main.c"), ["C:", "work", "fw", "src", "main.c"]);
});

test("the longest common end wins", () => {
  const paths = ["fw/main.c", "fw/src/main.c", "fw/test/main.c", "fw/src/domain.c"];
  assert.deepEqual(closest(paths, "/home/ci/fw/src/main.c"), ["fw/src/main.c"]);
  assert.deepEqual(closest(paths, "/home/ci/other/main.c"), ["fw/main.c", "fw/src/main.c", "fw/test/main.c"]);
  assert.deepEqual(closest(paths, "/home/ci/fw/src/uart.c"), []);
});

test("a source comes from the folder, and a single file wins over it", async () => {
  const files = new Files();
  assert.deepEqual(await files.source("/ci/fw/src/main.c"), { matches: 0 });
  files.setFolder([file("fw/src/main.c", "one"), file("fw/a/util.c"), file("fw/b/util.c")]);
  assert.equal(files.folder, "fw");
  assert.deepEqual(await files.source("/ci/fw/src/main.c"), { path: "fw/src/main.c", text: "one" });
  assert.deepEqual(await files.source("/ci/lib/util.c"), { matches: 2 });
  files.add([new File(["two"], "main.c")]);
  assert.deepEqual(await files.source("/ci/fw/src/main.c"), { path: "main.c", text: "two" });
});

test("a file that cannot be read is reported", async () => {
  const files = new Files();
  files.add([{ name: "main.c", text: () => Promise.reject(new Error("gone")) }]);
  assert.deepEqual(await files.source("/ci/main.c"), { error: "gone" });
});

test("a new folder replaces the old one and keeps single files", async () => {
  const files = new Files();
  files.setFolder([file("old/main.c")]);
  files.add([new File([""], "net.dbc")]);
  files.setFolder([file("new/uart.c")]);
  assert.deepEqual([files.folder, [...files.inFolder.keys()], [...files.single.keys()]], ["new", ["new/uart.c"], ["net.dbc"]]);
  assert.deepEqual(await files.source("/old/main.c"), { matches: 0 });
});

test("an ELF file is known by its signature", async () => {
  assert.equal(await isElf(new File(["\x7fELF\x01\x02"], "firmware.out")), true);
  assert.equal(await isElf(new File(["ASAP2_VERSION"], "firmware.elf")), false);
  assert.equal(await isElf(new File([], "empty.elf")), false);
});
