import assert from "node:assert/strict";
import { test } from "vitest";
import { compileContract } from "./compiler.js";
import { createCompilerServer } from "../server.js";

test("runs a contract and returns a chart document", async () => {
  const logs: string[] = [];
  const result = await compileContract(`
    export function run({ ChartGenerator, ohlcvData }) {
      const chart = new ChartGenerator();
      chart.createChart({ id: "price", title: "Price" }).candles(ohlcvData);
      return chart.build();
    }
  `, { log: (message) => logs.push(message) });

  assert.equal(result.ok, true);
  if (!result.ok) return;

  assert.equal(result.document.schemaVersion, 1);
  assert.equal(result.document.charts.length, 1);
  assert.equal(result.document.charts[0]?.series[0]?.type, "candles");
  assert.ok(logs.some((message) => message.includes("Executing run(context)")));
  assert.ok(logs.some((message) => message.includes("Validation succeeded")));
});

test("reports syntax errors without executing a contract", async () => {
  const result = await compileContract("export function run( {");

  assert.equal(result.ok, false);
  if (result.ok) return;
  assert.match(result.errors[0] ?? "", /Declaration|expected|'}'/i);
});

test("requires a run(context) export", async () => {
  const result = await compileContract("export const answer = 42;");

  assert.equal(result.ok, false);
  if (result.ok) return;
  assert.match(result.errors[0] ?? "", /export a run/);
});

test("rejects malformed chart documents", async () => {
  const result = await compileContract(`
    export function run() {
      return { schemaVersion: 1, charts: [{ id: "broken" }] };
    }
  `);

  assert.equal(result.ok, false);
  if (result.ok) return;
  assert.match(result.errors[0] ?? "", /id, title, and series array/);
});

test("rejects static imports because the runtime supplies its dependencies", async () => {
  const result = await compileContract(`
    import { ChartGenerator } from "open-charts";
    export function run() { return new ChartGenerator().build(); }
  `);

  assert.equal(result.ok, false);
  if (result.ok) return;
  assert.match(result.errors[0] ?? "", /imports are supplied by the compiler/);
});

test("serves and compiles the contract from index.ts", async () => {
  const server = createCompilerServer();
  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });

  try {
    const address = server.address();
    assert.ok(address && typeof address !== "string");
    const baseUrl = `http://127.0.0.1:${address.port}`;

    const contractResponse = await fetch(`${baseUrl}/api/contract`);
    assert.equal(contractResponse.status, 200);
    const { source } = (await contractResponse.json()) as { source: string };
    assert.match(source, /export function run/);

    const compileResponse = await fetch(`${baseUrl}/api/compile`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ source }),
    });
    assert.equal(compileResponse.status, 200);
    const result = (await compileResponse.json()) as
      | { ok: true; document: { charts: unknown[] } }
      | { ok: false; errors: string[] };

    assert.equal(result.ok, true, result.ok ? undefined : result.errors.join("\n"));
    if (result.ok) assert.equal(result.document.charts.length, 1);
  } finally {
    await new Promise<void>((resolve, reject) => {
      server.close((error) => (error ? reject(error) : resolve()));
    });
  }
});
