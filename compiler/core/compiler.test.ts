import assert from "node:assert/strict";
import { test } from "node:test";
import {
  compileContract,
  validateCalculationModule,
} from "./compiler.js";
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

test("compiles and validates every public ChartBuilder primitive", async () => {
  const result = await compileContract(`
    export function run({ ChartGenerator, ohlcvData }) {
      const bars = ohlcvData.slice(0, 3);
      const timeline = bars.map((bar) => bar.time);
      const generator = new ChartGenerator();
      const chart = generator.createChart({
        id: "all-primitives",
        title: "All primitives",
        timeline,
      });

      chart.bars(bars, { id: "bars" });
      chart.line([1, 2, 3], { id: "line" });
      chart.step([1, 2, 3], { id: "step" });
      chart.dots([1, 2, 3], { id: "dots" });
      chart.area([1, 2, 3], { id: "area" });
      chart.histogram([1, -2, 3], { id: "histogram" });
      chart.band([3, 4, 5], [1, 2, 3], { id: "band" });
      chart.profile([{
        id: "profile-instance",
        bins: [{ low: 1, high: 2, value: 3 }],
        placement: { type: "edge", side: "right" },
      }], { id: "profile" });
      chart.priceLine(2, { id: "price-line" });
      chart.timeLine(timeline[1]!, { id: "time-line" });
      chart.custom([1, 2, 3], { id: "custom" }, (context) => {
        context.line(context.data.map((value, index) =>
          value === null ? null : { time: context.times[index]!, value },
        ));
      });

      return generator.build();
    }
  `);

  assert.equal(result.ok, true, result.ok ? undefined : result.errors.join("\n"));
  if (!result.ok) return;
  assert.equal(result.document.charts[0]?.series.length, 11);
});

test("reports syntax errors without executing a contract", async () => {
  const result = await compileContract("export function run( {");

  assert.equal(result.ok, false);
  if (result.ok) return;
  assert.match(result.errors[0] ?? "", /Declaration|expected|'}'/i);
});

test("strictly type-checks ChartGenerator primitives before execution", async () => {
  const result = await compileContract(`
    export function run({ ChartGenerator }) {
      const chart = new ChartGenerator();
      chart.createChart({ id: "price", title: "Price" }).line([1, 2], {
        id: "close",
        unsupportedOption: true,
      });
      return chart.build();
    }
  `);

  assert.equal(result.ok, false);
  if (result.ok) return;
  assert.match(result.errors.join("\n"), /unsupportedOption|does not exist/i);
});

test("compiles calculation and visual code together with the compiler-provided Zod dependency", async () => {
  const result = await compileContract(`
    import { z } from "zod";

    const InputSchema = z.object({
      C: z.array(z.number().finite()).readonly(),
    }).strict();

    function calculate(input: unknown): (number | null)[] {
      const { C } = InputSchema.parse(input);
      return C.map((value) => value * 2);
    }

    export function run({ ChartGenerator, ohlcvData }) {
      const values = calculate({
        C: ohlcvData.map((bar) => bar.close),
      });
      const chart = new ChartGenerator();
      chart.createChart({
        id: "calculation-and-visual",
        title: "Calculation and visual",
        timeline: ohlcvData.map((bar) => bar.time),
      }).line(values, { id: "doubled-close", label: "Doubled close" });
      return chart.build();
    }
  `);

  assert.equal(result.ok, true, result.ok ? undefined : result.errors.join("\n"));
  if (!result.ok) return;
  assert.equal(result.document.charts[0]?.series[0]?.data.length, 1_000);
});

test("strictly validates a calculation-only module without requiring a visual run export", () => {
  const result = validateCalculationModule(`
    import { z } from "zod";

    const InputSchema = z.object({
      C: z.array(z.number().finite()).readonly(),
    }).strict();

    export function calculate(input: unknown): (number | null)[] {
      const { C } = InputSchema.parse(input);
      return C.map((value) => value * 2);
    }
  `);

  assert.equal(result.ok, true, result.ok ? undefined : result.errors.join("\n"));
});

test("calculation validation rejects missing exports and unsupported imports", () => {
  const missingCalculate = validateCalculationModule("export const answer = 42;");
  assert.equal(missingCalculate.ok, false);
  if (missingCalculate.ok) return;
  assert.match(missingCalculate.errors.join("\n"), /export a calculate function/);

  const unsupportedImport = validateCalculationModule(`
    import { ChartGenerator } from "open-charts";
    export function calculate() { return []; }
  `);
  assert.equal(unsupportedImport.ok, false);
  if (unsupportedImport.ok) return;
  assert.match(unsupportedImport.errors.join("\n"), /Only.*zod/);
});

test("calculation validation catches strict TypeScript errors", () => {
  const result = validateCalculationModule(`
    export function calculate(input: readonly number[]) {
      return input.map((value) => value.toUpperCase());
    }
  `);

  assert.equal(result.ok, false);
  if (result.ok) return;
  assert.match(result.errors.join("\n"), /toUpperCase/);
});

test("requires a run(context) export", async () => {
  const result = await compileContract("export const answer = 42;");

  assert.equal(result.ok, false);
  if (result.ok) return;
  assert.match(result.errors[0] ?? "", /export a run/);
});

test("rejects dynamically imported contract dependencies", async () => {
  const result = await compileContract(`
    export async function run({ ChartGenerator }) {
      await import("node:fs");
      return new ChartGenerator().build();
    }
  `);

  assert.equal(result.ok, false);
  if (result.ok) return;
  assert.match(result.errors[0] ?? "", /Dynamic imports are not allowed/);
});

test("rejects malformed chart documents", async () => {
  const result = await compileContract(`
    export function run({}) {
      return { schemaVersion: 1, charts: [{ id: "broken" }] } as unknown as import("open-charts").ChartDocument;
    }
  `);

  assert.equal(result.ok, false);
  if (result.ok) return;
  assert.match(result.errors[0] ?? "", /id, title, and series array/);
});

test("requires a meaningful chart with aligned, increasing series data", async () => {
  const noCharts = await compileContract(`
    export function run({}) {
      return { schemaVersion: 1, charts: [] } as unknown as import("open-charts").ChartDocument;
    }
  `);
  assert.equal(noCharts.ok, false);
  if (noCharts.ok) return;
  assert.match(noCharts.errors[0] ?? "", /at least one chart/);

  const unaligned = await compileContract(`
    export function run({}) {
      return {
        schemaVersion: 1,
        charts: [{
          id: "indicator",
          title: "Indicator",
          series: [
            { id: "one", label: "One", color: "white", type: "line", data: [{ time: 1, value: 1 }] },
            { id: "two", label: "Two", color: "yellow", type: "line", data: [{ time: 2, value: 2 }] },
          ],
        }],
      } as unknown as import("open-charts").ChartDocument;
    }
  `);
  assert.equal(unaligned.ok, false);
  if (unaligned.ok) return;
  assert.match(unaligned.errors[0] ?? "", /not aligned with the chart timeline/);
});

test("rejects static imports because the runtime supplies its dependencies", async () => {
  const result = await compileContract(`
    import { ChartGenerator } from "open-charts";
    export function run() { return new ChartGenerator().build(); }
  `);

  assert.equal(result.ok, false);
  if (result.ok) return;
  assert.match(result.errors[0] ?? "", /Only.*zod/);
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
    assert.doesNotMatch(source, /CONTRACT START|CONTRACT END/);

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
