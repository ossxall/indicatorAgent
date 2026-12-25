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

test("compiles the indicator + visual contract and adapts its primitives", async () => {
  const result = await compileContract(`
    import { z } from "zod";
    import { ChartGenerator } from "open-charts";
    export { ChartGenerator };

    export const IndicatorInputSchema = z.object({
      O: z.array(z.number().finite()),
      H: z.array(z.number().finite()),
      L: z.array(z.number().finite()),
      C: z.array(z.number().finite()),
      V: z.array(z.number().finite()),
      T: z.array(z.number().int().finite()),
    }).strict();
    export const IndicatorOptionsSchema = z.object({}).strict();

    type Input = z.output<typeof IndicatorInputSchema>;
    type Output = { value: (number | null)[] };
    type VisualPoint = { time: number; value: number; color?: string };

    export function calculate(input: Input, _options?: z.output<typeof IndicatorOptionsSchema>): Output {
      return { value: input.C.map((value) => value * 2) };
    }

    export function buildVisuals(input: Input, output: Output) {
      const point = (index: number): VisualPoint => ({
        time: input.T[index]!,
        value: output.value[index]!,
      });
      return [
        {
          id: "fill",
          title: "Fill",
          type: "fill" as const,
          pane: "overlay" as const,
          drawOrder: 0,
          visible: true,
          color: "#123456",
          opacity: 0.1,
          polygons: [{ points: [point(0), point(1), point(1), point(0)] }],
        },
        {
          id: "line",
          title: "Line",
          type: "line" as const,
          pane: "overlay" as const,
          drawOrder: 1,
          visible: true,
          color: "#654321",
          width: 2,
          segments: [[point(0), point(1)]],
        },
        {
          id: "circles",
          title: "Circles",
          type: "circles" as const,
          pane: "overlay" as const,
          drawOrder: 2,
          visible: true,
          color: "#111111",
          diameter: 3,
          segments: [[{ ...point(2), color: "#00FF00" }]],
        },
      ];
    }
  `);

  assert.equal(result.ok, true, result.ok ? undefined : result.errors.join("\n"));
  if (!result.ok) return;

  const series = result.document.charts[0]?.series;
  assert.deepEqual(
    series?.map((item) => item.type),
    ["candles", "band", "line", "dots"],
  );
  assert.deepEqual(
    series?.map((item) => item.id),
    ["ohlc", "fill", "line", "circles"],
  );
  assert.equal(series?.[1]?.type === "band" ? series[1].fillOpacity : undefined, 0.1);
  assert.equal(series?.[2]?.data.length, 1_000);
  const circles = series?.[3];
  assert.deepEqual(
    circles?.type === "dots" ? circles.visual?.pointColors : undefined,
    [{ time: circles?.data[2]?.time, color: "#00FF00" }],
  );
});

test("requires all indicator and visual contract exports together", async () => {
  const result = await compileContract(`
    export function calculate(input: unknown) {
      return input;
    }
  `);

  assert.equal(result.ok, false);
  if (result.ok) return;
  assert.match(result.errors.join("\n"), /Missing exports/);
  assert.match(result.errors.join("\n"), /buildVisuals/);
});

test("rejects indicator outputs that do not align with the input length", async () => {
  const result = await compileContract(`
    import { z } from "zod";
    export const IndicatorInputSchema = z.object({
      O: z.array(z.number()), H: z.array(z.number()), L: z.array(z.number()),
      C: z.array(z.number()), V: z.array(z.number()), T: z.array(z.number()),
    });
    export const IndicatorOptionsSchema = z.object({});
    export function calculate() { return { value: [1] }; }
    export function buildVisuals() { return []; }
  `);

  assert.equal(result.ok, false);
  if (result.ok) return;
  assert.match(result.errors.join("\n"), /must have length 1000/);
});

test("rejects non-finite calculation values before building visuals", async () => {
  const result = await compileContract(`
    import { z } from "zod";
    export const IndicatorInputSchema = z.object({
      O: z.array(z.number()), H: z.array(z.number()), L: z.array(z.number()),
      C: z.array(z.number()), V: z.array(z.number()), T: z.array(z.number()),
    });
    export const IndicatorOptionsSchema = z.object({});
    export function calculate(input: { C: number[] }) {
      return { value: input.C.map((_, index) => index === 0 ? Number.NaN : 1) };
    }
    export function buildVisuals() { return []; }
  `);

  assert.equal(result.ok, false);
  if (result.ok) return;
  assert.match(result.errors.join("\n"), /expected a finite number or null/);
});

test("rejects indicator visuals that do not align with input timestamps", async () => {
  const result = await compileContract(`
    import { z } from "zod";
    export const IndicatorInputSchema = z.object({
      O: z.array(z.number()), H: z.array(z.number()), L: z.array(z.number()),
      C: z.array(z.number()), V: z.array(z.number()), T: z.array(z.number()),
    });
    export const IndicatorOptionsSchema = z.object({});
    export function calculate(input: { C: number[] }) {
      return { value: input.C };
    }
    export function buildVisuals() {
      return [{
        id: "bad-time", title: "Bad time", type: "line", pane: "overlay",
        drawOrder: 0, visible: true, color: "#000000",
        segments: [[{ time: 1, value: 1 }]],
      }];
    }
  `);

  assert.equal(result.ok, false);
  if (result.ok) return;
  assert.match(result.errors.join("\n"), /not aligned with the OHLCV timeline/);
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

test("rejects imports outside the compiler dependency allowlist", async () => {
  const result = await compileContract(`
    import { readFile } from "node:fs";
    export function run({ ChartGenerator }) {
      readFile("contract.ts");
      return new ChartGenerator().build();
    }
  `);

  assert.equal(result.ok, false);
  if (result.ok) return;
  assert.match(result.errors[0] ?? "", /Only.*zod.*open-charts/);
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
