// Small helpers. Text is always set as text, because names and messages come from firmware files.

export const $ = (id) => document.getElementById(id);

export function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k in node) node[k] = v;
    else node.setAttribute(k, v);
  }
  node.append(...children.filter((c) => c != null));
  return node;
}

export function options(select, values, keep = select.value) {
  select.replaceChildren(...values.map((v) => el("option", { value: v, textContent: v })));
  if (values.includes(keep)) select.value = keep;
}

/** Handles a form without sending it anywhere. */
export function onSubmit(id, action) {
  $(id).addEventListener("submit", (e) => {
    e.preventDefault();
    action(e);
  });
}

/** Hands a file to the user. The browser writes it to disk. */
export function save(name, data, type) {
  const url = URL.createObjectURL(new Blob([data], { type }));
  el("a", { href: url, download: name }).click();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
}
