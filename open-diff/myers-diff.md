# Comparador de código sin dependencias (TypeScript)

Implementación propia de un comparador de texto por líneas usando el algoritmo **Myers**. No requiere librerías externas ni un framework.

## Características

- Cero dependencias.
- Escrito en TypeScript. Para JavaScript puro, usa la versión compilada de `dist/`.
- Compara por líneas.
- Identifica líneas iguales, insertadas y eliminadas.
- Recorta prefijos y sufijos comunes para reducir el trabajo.
- Permite limitar la distancia máxima de edición.
- Separa el motor de comparación del renderizado HTML, de modo que se puede crear una vista inline o side-by-side sin cambiar el algoritmo.

## Contenido del paquete

| Archivo | Para qué sirve |
|---|---|
| `demo.html` | Demo que se abre con doble clic, sin instalar nada |
| `src/myers-diff.ts` | Motor de comparación |
| `src/render.ts` | Visor HTML |
| `style.css` | Estilos del visor |
| `dist/` | JavaScript compilado (módulos ES) y tipos |
| `test/` | Pruebas contra una implementación de referencia |

Para recompilar o probar (requiere Node.js; TypeScript es la única dependencia, y solo de desarrollo):

```bash
npm install
npm test
```

`npm test` compila el código, regenera `demo.html` y ejecuta las pruebas.

## 1. Motor de comparación

Archivo `src/myers-diff.ts`. Compila con `strict` y `noUncheckedIndexedAccess`.

```typescript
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
```

## 2. Uso

```typescript
import { diffLines } from "./myers-diff.js";

const oldCode = `function hello() {
  console.log("Hello");
}`;

const newCode = `function hello() {
  console.log("Hello world");
}`;

const changes = diffLines(oldCode, newCode);
console.log(changes);
```

El resultado es un arreglo de objetos con esta forma:

```typescript
[
  { type: "equal", value: "function hello() {" },
  { type: "delete", value: '  console.log("Hello");' },
  { type: "insert", value: '  console.log("Hello world");' },
  { type: "equal", value: "}" }
]
```

## 3. Renderizado HTML seguro

Archivo `src/render.ts`. Crea los nodos con la API del DOM y asigna el contenido mediante `textContent`, así el código comparado no se interpreta como HTML.

```typescript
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
```

Uso:

```typescript
import { diffLines } from "./myers-diff.js";
import { renderDiff } from "./render.js";

const container = document.querySelector<HTMLElement>("#diff");

if (!container) {
  throw new Error('No se encontró el contenedor "#diff".');
}

renderDiff(container, diffLines(oldCode, newCode));
```

HTML mínimo:

```html
<link rel="stylesheet" href="style.css">
<div id="diff" role="region" aria-label="Comparación de código" tabindex="0"></div>
```

## 4. CSS

Archivo `style.css`:

```css
#diff {
  display: grid;
  /* Todas las filas miden lo mismo que la más larga (o que el contenedor),
     así el fondo de color no se corta al hacer scroll horizontal. */
  grid-template-columns: minmax(max-content, 1fr);
  align-content: start;
  overflow: auto;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 13px;
  line-height: 1.5;
  tab-size: 2;
}

.diff-line {
  display: flex;
  min-height: 1.5em;
  white-space: pre;
}

.diff-line code {
  white-space: pre;
  font: inherit;
}

.diff-marker {
  width: 24px;
  flex: 0 0 24px;
  text-align: center;
  user-select: none;
}

.diff-insert {
  background: #e6ffed;
  color: #14532d;
}

.diff-delete {
  background: #ffebe9;
  color: #7f1d1d;
}

.diff-equal {
  background: transparent;
  color: inherit;
}
```

## 5. Resultado de ejemplo

Para comparar:

**Versión anterior**

```javascript
const name = "John";
console.log(name);
```

**Versión nueva**

```javascript
const name = "Peter";
console.log(name);
```

El visor mostrará la línea anterior como eliminada (`-`), la nueva como insertada (`+`) y conservará las líneas iguales.

## 6. Rendimiento y límites

| Aspecto | Detalle |
|---|---|
| Dependencias en ejecución | 0 |
| Algoritmo | Myers |
| Unidad de comparación | Línea |
| Prefijo/sufijo común | Se recortan antes de comparar |
| Distancia máxima | 1.500 por defecto, configurable |
| Fallback | Si se supera el límite, marca la sección restante como eliminada e insertada |

La complejidad típica del algoritmo Myers se expresa como `O((N + M)D)`, donde `N` y `M` son las longitudes de las secuencias y `D` es la distancia de edición. Esta implementación conserva el historial de diagonales para reconstruir el resultado; por tanto, la memoria usada por ese historial crece aproximadamente de forma cuadrática con `D` (`O(D²)`). El límite configurable evita que una comparación con demasiados cambios acumule un historial ilimitado.

Ejemplo con un límite menor:

```typescript
const changes = diffLines(oldCode, newCode, {
  maxEditDistance: 300
});
```

La distancia cuenta líneas eliminadas más líneas insertadas: una línea modificada suma 2, así que el valor por defecto equivale a unas 750 líneas modificadas.

**Importante:** si se supera el límite, el resultado sigue siendo válido como representación de cambios, pero pierde el alineamiento óptimo dentro de esa sección: todas las líneas de la versión anterior se marcan como eliminadas y todas las de la nueva como insertadas.

## 7. Consideraciones para producción

- Las diferencias entre finales de línea CRLF y LF se ignoran.
- Un salto de línea final de más o de menos aparece como una línea vacía insertada o eliminada.
- El diff compara líneas completas; no resalta cambios dentro de una misma línea.
- No detecta movimientos como una operación independiente: un bloque movido puede aparecer como eliminación e inserción.
- Para archivos muy grandes, conviene ejecutar el cálculo en un Web Worker para no bloquear la interfaz. El Worker no cubre el renderizado: el visor crea una fila del DOM por línea, así que con muchas líneas puede convenir virtualizar la lista.
- Para mostrar números de línea, lleva contadores separados para las líneas originales y las nuevas; las inserciones no incrementan el contador original y las eliminaciones no incrementan el nuevo.
- Para una vista side-by-side, primero calcula el diff y después agrupa las operaciones en filas alineadas. El motor de comparación no necesita cambiar.
- Si se necesita coloreado de sintaxis, puede añadirse por separado; no forma parte del motor y no es necesaria para comparar.
