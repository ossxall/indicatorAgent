import type { DiffLine } from "./myers-diff.js";

const MARKERS = { equal: " ", insert: "+", delete: "-" } as const;

/** Dibuja el diff en el contenedor. Usa textContent: el código nunca se interpreta como HTML. */
export function renderDiff(container: HTMLElement, changes: DiffLine[]): void {
  const fragment = document.createDocumentFragment();

  for (const change of changes) {
    const row = document.createElement("div");
    row.className = `diff-line diff-${change.type}`;

    const marker = document.createElement("span");
    marker.className = "diff-marker";
    marker.textContent = MARKERS[change.type];

    const code = document.createElement("code");
    code.textContent = change.value;

    row.append(marker, code);
    fragment.append(row);
  }

  container.replaceChildren(fragment);
}
