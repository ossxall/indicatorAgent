export type DiffType = "equal" | "insert" | "delete";

export interface DiffLine {
  type: DiffType;
  value: string;
}

export interface DiffOptions {
  /** Distancia máxima de edición antes de usar el fallback. */
  maxEditDistance?: number;
}

function toLines(text: string): string[] {
  if (text.length === 0) return [];
  return text.replace(/\r\n?/g, "\n").split("\n");
}

function fallback(a: string[], b: string[]): DiffLine[] {
  return [
    ...a.map(value => ({ type: "delete" as const, value })),
    ...b.map(value => ({ type: "insert" as const, value }))
  ];
}

/** Calcula un diff Myers para las secciones que no son prefijo/sufijo común. */
function myers(
  a: string[],
  b: string[],
  maxEditDistance: number
): DiffLine[] {
  const n = a.length;
  const m = b.length;

  let x = 0;

  // Snake inicial: avanzar por las líneas iguales al comienzo.
  while (x < n && x < m && a[x] === b[x]) x++;

  const trace: Int32Array[] = [Int32Array.of(x)];

  if (x === n && x === m) {
    return a.map(value => ({ type: "equal", value }));
  }

  const maxD = Math.min(n + m, maxEditDistance);

  for (let d = 1; d <= maxD; d++) {
    const previous = trace[d - 1]!;
    const current = new Int32Array(d + 1);

    for (let i = 0; i <= d; i++) {
      const k = -d + 2 * i;
      let nextX: number;

      if (k === -d) {
        nextX = previous[0]!;
      } else if (k === d) {
        nextX = previous[d - 1]! + 1;
      } else {
        const left = previous[(k - 1 + d - 1) / 2]!;
        const right = previous[(k + 1 + d - 1) / 2]!;
        nextX = left < right ? right : left + 1;
      }

      let nextY = nextX - k;

      // Snake: consumir todas las líneas iguales desde este punto.
      while (
        nextX < n &&
        nextY < m &&
        a[nextX] === b[nextY]
      ) {
        nextX++;
        nextY++;
      }

      current[i] = nextX;

      if (nextX >= n && nextY >= m) {
        trace.push(current);
        return backtrack(a, b, trace, d);
      }
    }

    trace.push(current);
  }

  // No se encontró una ruta dentro del límite: reemplazar esta sección.
  return fallback(a, b);
}

function backtrack(
  a: string[],
  b: string[],
  trace: Int32Array[],
  distance: number
): DiffLine[] {
  let x = a.length;
  let y = b.length;
  const result: DiffLine[] = [];

  for (let d = distance; d > 0; d--) {
    const previous = trace[d - 1]!;
    const k = x - y;

    const left = previous[(k - 1 + d - 1) / 2]!;
    const right = previous[(k + 1 + d - 1) / 2]!;

    const previousK =
      k === -d || (k !== d && left < right)
        ? k + 1
        : k - 1;

    const previousX = previous[(previousK + d - 1) / 2]!;
    const previousY = previousX - previousK;

    // Recuperar las líneas iguales del snake.
    while (x > previousX && y > previousY) {
      result.push({ type: "equal", value: a[x - 1]! });
      x--;
      y--;
    }

    // Recuperar la operación de edición.
    if (x === previousX) {
      result.push({ type: "insert", value: b[y - 1]! });
      y--;
    } else {
      result.push({ type: "delete", value: a[x - 1]! });
      x--;
    }
  }

  // Recuperar el snake inicial y cualquier resto anterior.
  while (x > 0 && y > 0) {
    result.push({ type: "equal", value: a[x - 1]! });
    x--;
    y--;
  }

  while (x > 0) {
    result.push({ type: "delete", value: a[--x]! });
  }

  while (y > 0) {
    result.push({ type: "insert", value: b[--y]! });
  }

  return result.reverse();
}

/** API pública: compara dos textos y devuelve las líneas del diff. */
export function diffLines(
  oldText: string,
  newText: string,
  options: DiffOptions = {}
): DiffLine[] {
  const oldLines = toLines(oldText);
  const newLines = toLines(newText);

  // Eliminar prefijo común.
  let prefix = 0;
  while (
    prefix < oldLines.length &&
    prefix < newLines.length &&
    oldLines[prefix] === newLines[prefix]
  ) {
    prefix++;
  }

  // Eliminar sufijo común sin solaparlo con el prefijo.
  let suffix = 0;
  while (
    suffix < oldLines.length - prefix &&
    suffix < newLines.length - prefix &&
    oldLines[oldLines.length - 1 - suffix] ===
      newLines[newLines.length - 1 - suffix]
  ) {
    suffix++;
  }

  const a = oldLines.slice(prefix, oldLines.length - suffix);
  const b = newLines.slice(prefix, newLines.length - suffix);

  const requestedLimit = options.maxEditDistance ?? 1500;
  const maxEditDistance = Math.max(0, Math.floor(requestedLimit));

  const middle = myers(a, b, maxEditDistance);

  return [
    ...oldLines.slice(0, prefix).map(value => ({
      type: "equal" as const,
      value
    })),
    ...middle,
    ...oldLines.slice(oldLines.length - suffix).map(value => ({
      type: "equal" as const,
      value
    }))
  ];
}
