import assert from "node:assert/strict";
import { test } from "node:test";
import {
  compileContract,
  validateCalculationModule,
} from "./compiler.js";
import { createCompilerServer } from "../server.js";

function makeV2ContractSource(
  visuals: readonly unknown[],
  chartGroups: readonly unknown[] = [{ id: "price", title: "Price" }],
  visualsExpression?: string,
): string {
  return `
    export const IndicatorInputSchema = {
      parse(value: any) { return value; },
    };
    export const IndicatorOptionsSchema = {
      parse(value: any) { return value; },
    };
    export function calculate(input: any) {
      return { value: input.C };
    }
    export function buildVisuals() {
      return {
        version: 2,
        chartGroups: ${JSON.stringify(chartGroups)},
        visuals: ${visualsExpression ?? JSON.stringify(visuals)},
      };
    }
  `;
}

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

test("compiles v2 primitive specs, chart groups, references, and custom commands", async () => {
  const result = await compileContract(`
    import { z } from "zod";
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
    type Output = {
      value: (number | null)[];
      upper: (number | null)[];
      lower: (number | null)[];
      histogram: (number | null)[];
    };
    export function calculate(input: Input): Output {
      return {
        value: input.C,
        upper: input.H,
        lower: input.L,
        histogram: input.C.map((value) => value - input.O[0]!),
      };
    }
    export function buildVisuals(input: Input, output: Output) {
      return {
        version: 2,
        chartGroups: [
          { id: "price", title: "Price" },
          { id: "momentum", title: "Momentum" },
        ],
        visuals: [
          {
            id: "line",
            title: "Close",
            type: "line",
            chartId: "price",
            drawOrder: 0,
            data: { source: "value" },
            options: { color: "#ffffff", lineWidth: 2 },
          },
          {
            id: "step",
            title: "Step",
            type: "step",
            chartId: "price",
            drawOrder: 1,
            data: { values: output.value },
          },
          {
            id: "dots",
            title: "Signals",
            type: "dots",
            chartId: "price",
            drawOrder: 2,
            data: { source: "value" },
            visual: {
              pointColors: [{ time: input.T[2]!, color: "#00ff00" }],
              annotations: [{
                type: "marker",
                time: input.T[3]!,
                value: output.value[3]!,
                shape: "diamond",
                label: "Signal",
              }],
            },
          },
          {
            id: "area",
            title: "Area",
            type: "area",
            chartId: "price",
            drawOrder: 3,
            data: { source: "value" },
            options: { layer: "background" },
          },
          {
            id: "band",
            title: "Range",
            type: "band",
            chartId: "price",
            drawOrder: 4,
            upper: { source: "upper" },
            lower: { source: "lower" },
            options: { fillOpacity: 0.15 },
          },
          {
            id: "profile",
            title: "Volume profile",
            type: "profile",
            chartId: "price",
            drawOrder: 5,
            profiles: [{
              id: "window",
              bins: [{ low: 10, high: 11, value: 4 }],
              placement: {
                type: "range",
                startTime: input.T[0]!,
                endTime: input.T[2]!,
              },
            }],
            options: { maxWidth: 120 },
          },
          {
            id: "price-level",
            title: "Resistance",
            type: "priceLine",
            chartId: "price",
            drawOrder: 6,
            price: 12,
            options: { lineStyle: "dashed", axisLabel: false },
          },
          {
            id: "event-time",
            title: "Event",
            type: "timeLine",
            chartId: "price",
            drawOrder: 7,
            time: input.T[1]!,
          },
          {
            id: "custom",
            title: "Custom drawings",
            type: "custom",
            chartId: "price",
            drawOrder: 8,
            data: { source: "value" },
            commands: [
              {
                type: "line",
                points: [
                  { time: input.T[0]!, value: 10 },
                  { time: input.T[1]!, value: 11 },
                ],
                extend: "right",
              },
              {
                type: "rectangle",
                startTime: input.T[0]!,
                endTime: input.T[2]!,
                topValue: 12,
                bottomValue: 9,
                fillOpacity: 0.25,
              },
              {
                type: "timeRange",
                startTime: input.T[1]!,
                endTime: input.T[3]!,
                opacity: 0.1,
              },
            ],
          },
          {
            id: "histogram",
            title: "Momentum histogram",
            type: "histogram",
            chartId: "momentum",
            data: { source: "histogram" },
            options: { baseValue: 0, negativeColor: "#ff0000" },
          },
        ],
      };
    }
  `);

  assert.equal(result.ok, true, result.ok ? undefined : result.errors.join("\n"));
  if (!result.ok) return;

  assert.deepEqual(
    result.document.charts.map((chart) => chart.id),
    ["price", "momentum"],
  );
  const priceSeries = result.document.charts[0]?.series;
  assert.deepEqual(
    priceSeries?.map((series) => series.type),
    [
      "candles",
      "line",
      "step",
      "dots",
      "area",
      "band",
      "profile",
      "priceLine",
      "timeLine",
      "custom",
    ],
  );
  assert.deepEqual(
    result.document.charts[1]?.series.map((series) => series.type),
    ["histogram"],
  );

  const timelineStart = result.document.charts[0]?.series[0]?.data[0]?.time;
  const eventTime = priceSeries?.find((series) => series.id === "event-time");
  assert.equal(
    eventTime?.type === "timeLine" ? eventTime.time : undefined,
    (timelineStart ?? 0) + 3600,
  );
  const custom = priceSeries?.find((series) => series.id === "custom");
  assert.deepEqual(
    custom?.type === "custom"
      ? custom.commands.map((command) => command.type)
      : undefined,
    ["line", "rectangle", "timeRange"],
  );
  assert.equal(
    custom?.type === "custom" && custom.commands[0]?.type === "line"
      ? custom.commands[0].points[0]?.time
      : undefined,
    timelineStart,
  );
  assert.equal(
    custom?.type === "custom" && custom.commands[1]?.type === "rectangle"
      ? custom.commands[1].startTime
      : undefined,
    timelineStart,
  );
  assert.equal(
    custom?.type === "custom" && custom.commands[2]?.type === "timeRange"
      ? custom.commands[2].endTime
      : undefined,
    (timelineStart ?? 0) + 10_800,
  );
  const profile = priceSeries?.find((series) => series.id === "profile");
  assert.equal(
    profile?.type === "profile" &&
      profile.profiles[0]?.placement.type === "range"
      ? profile.profiles[0].placement.startTime
      : undefined,
    timelineStart,
  );
  const dots = priceSeries?.find((series) => series.id === "dots");
  assert.equal(
    dots?.type === "dots" ? dots.visual?.pointColors[0]?.time : undefined,
    (timelineStart ?? 0) + 7200,
  );
});

test("rejects malformed v2 visual specifications", async (t) => {
  const cases: Array<{
    name: string;
    visuals: unknown[];
    match: RegExp;
    chartGroups?: unknown[];
  }> = [
    {
      name: "unknown primitive kind",
      visuals: [{ id: "bad", title: "Bad", chartId: "price", type: "unknown" }],
      match: /unknown primitive type/,
    },
    {
      name: "missing output reference",
      visuals: [{
        id: "bad",
        title: "Bad",
        chartId: "price",
        type: "line",
        data: { source: "missing" },
      }],
      match: /references missing output series/,
    },
    {
      name: "misaligned inline series",
      visuals: [{
        id: "bad",
        title: "Bad",
        chartId: "price",
        type: "line",
        data: { values: [1, 2] },
      }],
      match: /must match timeline length/,
    },
    {
      name: "invalid primitive option",
      visuals: [{
        id: "bad",
        title: "Bad",
        chartId: "price",
        type: "line",
        data: { source: "value" },
        options: { lineWidth: 10 },
      }],
      match: /lineWidth must be between/,
    },
    {
      name: "duplicate IDs within a chart",
      visuals: [
        { id: "same", title: "One", chartId: "price", type: "line", data: { source: "value" } },
        { id: "same", title: "Two", chartId: "price", type: "dots", data: { source: "value" } },
      ],
      match: /Series IDs must be unique/,
    },
    {
      name: "misaligned custom drawing point",
      visuals: [{
        id: "bad",
        title: "Bad",
        chartId: "price",
        type: "custom",
        data: { source: "value" },
        commands: [{
          type: "line",
          points: [{ time: 1, value: 2 }],
        }],
      }],
      match: /not aligned with the OHLCV timeline/,
    },
    {
      name: "executable callback field",
      visuals: [{
        id: "bad",
        title: "Bad",
        chartId: "price",
        type: "line",
        data: { source: "value" },
        draw: "not allowed",
      }],
      match: /unsupported field 'draw'/,
    },
    {
      name: "duplicate chart groups",
      chartGroups: [
        { id: "price", title: "Price" },
        { id: "price", title: "Duplicate" },
      ],
      visuals: [],
      match: /Chart group IDs must be unique/,
    },
  ];

  for (const testCase of cases) {
    await t.test(testCase.name, async () => {
      const source = makeV2ContractSource(
        testCase.visuals,
        testCase.chartGroups,
      );
      const result = await compileContract(source);
      assert.equal(result.ok, false);
      if (result.ok) return;
      assert.match(result.errors.join("\n"), testCase.match);
    });
  }
});

test("rejects non-finite inline v2 values", async () => {
  const source = makeV2ContractSource(
    [],
    [{ id: "price", title: "Price" }],
    `[
      {
        id: "bad",
        title: "Bad",
        chartId: "price",
        type: "line",
        data: {
          values: Array.from(
            { length: 1000 },
            (_, index) => index === 4 ? Number.NaN : 1,
          ),
        },
      },
    ]`,
  );
  const result = await compileContract(source);

  assert.equal(result.ok, false);
  if (result.ok) return;
  assert.match(result.errors.join("\n"), /invalid value at index 4/);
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
