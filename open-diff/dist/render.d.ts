import type { DiffLine } from "./myers-diff.js";
/** Dibuja el diff en el contenedor. Usa textContent: el código nunca se interpreta como HTML. */
export declare function renderDiff(container: HTMLElement, changes: DiffLine[]): void;
