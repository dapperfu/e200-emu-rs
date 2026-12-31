// The files the user selected: a build folder with sources, and single files. Works without a page.
//
// Purpose: Find the text of a source file that the debug information names by a path of the build computer.
// Constraints: A build folder can hold many large files, so a file is read only when it is needed.
// Reference: Req: WEB-016, WEB-017, plans/20261231_184647_select-folder-and-files.md

/** The parts of a path, with `.` and `..` resolved. Both separators count, because the build may have run on Windows. */
export function parts(path) {
  const out = [];
  for (const part of path.split(/[\\/]+/)) {
    if (part === "..") out.pop();
    else if (part && part !== ".") out.push(part);
  }
  return out;
}

/** The paths that agree best with `wanted`, compared from the end. More than one means that they agree equally well. */
export function closest(paths, wanted) {
  const goal = parts(wanted).reverse();
  let best = 1, found = [];
  for (const path of paths) {
    const own = parts(path).reverse();
    let same = 0;
    while (same < goal.length && own[same] === goal[same]) same++;
    if (same > best) [best, found] = [same, []];
    if (same === best) found.push(path);
  }
  return found;
}

/** True for a file with the ELF signature. The ending says little: `.elf`, `.out`, `.axf` or none. */
export async function isElf(file) {
  const start = new Uint8Array(await file.slice(0, 4).arrayBuffer());
  return String.fromCharCode(...start) === "\x7fELF";
}

export class Files {
  /** Name of the selected folder, or null. */
  folder = null;
  /** Files of the folder by their path in it. */
  inFolder = new Map();
  /** Single files by name. They win over the folder. */
  single = new Map();
  /** Changes with every selection. */
  version = 0;
  #texts = new Map();

  #changed() {
    this.version++;
    this.#texts.clear();
  }

  /** Replaces the folder. `list` comes from an input with `webkitdirectory`. */
  setFolder(list) {
    this.inFolder = new Map([...list].map((f) => [f.webkitRelativePath || f.name, f]));
    this.folder = parts(this.inFolder.keys().next().value ?? "")[0] ?? null;
    this.#changed();
  }

  add(list) {
    for (const f of list) this.single.set(f.name, f);
    this.#changed();
  }

  /** Returns {path, text}, {matches} with the number of files that fit when that is not one, or {error}. */
  source(wanted) {
    // A file that changed or went away after the selection cannot be read.
    if (!this.#texts.has(wanted)) this.#texts.set(wanted, this.#read(wanted).catch((e) => ({ error: e.message })));
    return this.#texts.get(wanted);
  }

  async #read(wanted) {
    const name = parts(wanted).pop();
    if (this.single.has(name)) return { path: name, text: await this.single.get(name).text() };
    const found = closest(this.inFolder.keys(), wanted);
    if (found.length !== 1) return { matches: found.length };
    return { path: found[0], text: await this.inFolder.get(found[0]).text() };
  }
}
