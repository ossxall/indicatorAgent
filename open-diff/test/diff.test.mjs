import assert from "node:assert/strict";
import { test } from "node:test";
import { diffLines } from "../dist/myers-diff.js";

const lines = text => (text === "" ? [] : text.replace(/\r\n?/g, "\n").split("\n"));

// Referencia independiente: subsecuencia común más larga por programación dinámica.
function lcs(a, b) {
  let previous = new Array(b.length + 1).fill(0);
  for (const x of a) {
    const current = [0];
    for (let j = 1; j <= b.length; j++) {
      current[j] = x === b[j - 1] ? previous[j - 1] + 1 : Math.max(previous[j], current[j - 1]);
    }
    previous = current;
  }
  return previous[b.length];
}

function check(oldText, newText, maxEditDistance) {
  const a = lines(oldText);
  const b = lines(newText);
  const result = diffLines(oldText, newText, { maxEditDistance });
  const context = JSON.stringify({ oldText, newText, maxEditDistance });
  const side = skip => result.filter(line => line.type !== skip).map(line => line.value);

  assert.deepEqual(side("insert"), a, context);
  assert.deepEqual(side("delete"), b, context);

  const distance = a.length + b.length - 2 * lcs(a, b);
  if (maxEditDistance === undefined || distance <= maxEditDistance) {
    assert.equal(result.filter(line => line.type !== "equal").length, distance, context);
  }
}

test("todas las combinaciones de hasta 5 líneas con 3 símbolos", () => {
  const all = [[]];
  let level = [[]];
  for (let length = 1; length <= 5; length++) {
    level = level.flatMap(s => ["a", "b", "c"].map(c => [...s, c]));
    all.push(...level);
  }
  for (const a of all) for (const b of all) check(a.join("\n"), b.join("\n"));
});

test("textos aleatorios, con y sin límite", () => {
  let seed = 1;
  const random = n => (seed = (seed * 48271) % 2147483647) % n;
  const text = () =>
    Array.from({ length: random(80) }, () => `l${random(1 + random(12))}`).join(random(2) ? "\n" : "\r\n");
  for (let i = 0; i < 5000; i++) {
    check(text(), text());
    check(text(), text(), random(60));
  }
});

test("casos límite", () => {
  assert.deepEqual(diffLines("", ""), []);
  assert.deepEqual(diffLines("a\r\nb", "a\nb").map(l => l.type), ["equal", "equal"]);
  assert.deepEqual(diffLines("a\n", "a").map(l => l.type), ["equal", "delete"]);
  assert.deepEqual(diffLines("a\nb", "a\nc", { maxEditDistance: 0 }).map(l => l.type), ["equal", "delete", "insert"]);
});
