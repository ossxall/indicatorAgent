/**
 * Primitive API reference for specBuilder, not a compiler entry point.
 *
 * Generated entry points export IndicatorInputSchema, IndicatorOptionsSchema,
 * calculate(input, options?), and buildVisuals(input, output, options?). Visuals
 * use the versioned declarative v2 contract below; compiler/core/compiler.ts
 * owns ChartDocument assembly and the Open Charts adapter.
 */
import { z } from "zod";
import { createOHLCV } from "./utils";
import { ChartGenerator } from "open-charts";
export { ChartBuilder, ChartGenerator } from "open-charts";
export type {
  CandleOptions,
  CandleSeriesSnapshot,
  ChartDocument,
  ChartGeneratorOptions,
  ChartSnapshot,
  CustomDrawContext,
  CustomDrawPoint,
  CustomLineCommand,
  CustomSeriesSnapshot,
  PrimitiveLabelAnnotation,
  PrimitiveLabelOptions,
  PrimitiveMarkerAnnotation,
  PrimitiveMarkerOptions,
  PrimitiveMarkerShape,
  PrimitivePointColor,
  PrimitiveKind,
  PrimitiveOptions,
  PrimitiveVisualAnnotation,
  PrimitiveVisualContext,
  PrimitiveVisualSnapshot,
  ScalarValue,
  SeriesSnapshot,
  ValuePoint,
  ValueSeriesSnapshot,
} from "open-charts";

/**
 * Representative v2 wire format. Timestamp fields are Unix milliseconds;
 * the compiler converts them to Open Charts Unix seconds. `source` names a
 * calculated output property, while `values` is an inline aligned series.
 * Custom drawing commands and visual annotations are data, never callbacks.
 */
export const IndicatorVisualContractV2Example = {
  version: 2,
  chartGroups: [
    { id: "price", title: "Price" },
    { id: "momentum", title: "Momentum" },
  ],
  visuals: [
    {
      id: "ema",
      title: "EMA",
      chartId: "price",
      type: "line",
      drawOrder: 0,
      data: { source: "ema" },
      options: { color: "#f59e0b", lineWidth: 2 },
    },
    {
      id: "ema-range",
      title: "EMA range",
      chartId: "price",
      type: "band",
      drawOrder: 1,
      upper: { source: "upper" },
      lower: { source: "lower" },
      options: { fillOpacity: 0.15 },
    },
    {
      id: "resistance",
      title: "Resistance",
      chartId: "price",
      type: "priceLine",
      drawOrder: 2,
      price: 105,
      options: { lineStyle: "dashed", axisLabel: true },
    },
    {
      id: "event",
      title: "Event",
      chartId: "price",
      type: "timeLine",
      drawOrder: 3,
      time: 1_704_067_200_000,
    },
    {
      id: "volume-profile",
      title: "Volume profile",
      chartId: "price",
      type: "profile",
      drawOrder: 4,
      profiles: [
        {
          id: "session",
          metric: "volume",
          placement: {
            type: "range",
            startTime: 1_704_067_200_000,
            endTime: 1_704_103_200_000,
          },
          bins: [{ low: 99, high: 100, value: 120 }],
        },
      ],
      options: { maxWidth: 140 },
    },
    {
      id: "momentum",
      title: "Momentum",
      chartId: "momentum",
      type: "histogram",
      drawOrder: 0,
      data: { source: "histogram" },
      options: { baseValue: 0, negativeColor: "#ef5350" },
    },
    {
      id: "session-drawing",
      title: "Session drawing",
      chartId: "price",
      type: "custom",
      drawOrder: 5,
      data: { source: "ema" },
      commands: [
        {
          type: "timeRange",
          startTime: 1_704_067_200_000,
          endTime: 1_704_103_200_000,
          opacity: 0.12,
        },
      ],
      visual: {
        annotations: [
          {
            type: "marker",
            time: 1_704_067_200_000,
            value: 100,
            shape: "diamond",
            label: "Open",
          },
        ],
      },
    },
  ],
} as const;

export const IndicatorInputSchema = z
  .object({ C: z.array(z.number().finite()).readonly() })
  .strict();
export const IndicatorOptionsSchema = z
  .object({ period: z.number().finite().int().min(1).max(10000).default(14) })
  .strict();

export type IndicatorInput = z.input<typeof IndicatorInputSchema>;
export type IndicatorOptions = z.input<typeof IndicatorOptionsSchema>;

export function calculate(
  input: IndicatorInput,
  options?: IndicatorOptions,
): (number | null)[] {
  const parsedInput = IndicatorInputSchema.parse(input);
  const parsedOptions = IndicatorOptionsSchema.parse(options ?? {});

  const C = parsedInput.C;
  const p = parsedOptions.period;
  const n = C.length;

  const result: (number | null)[] = new Array(n).fill(null);

  if (n === 0) {
    return [];
  }

  if (n <= p) {
    return result;
  }

  let running = false;
  let count = 0;
  let sumGain = 0;
  let sumLoss = 0;
  let avgGain = 0;
  let avgLoss = 0;

  const resetState = (): void => {
    running = false;
    count = 0;
    sumGain = 0;
    sumLoss = 0;
    avgGain = 0;
    avgLoss = 0;
  };

  const computeRsi = (
    currentAvgGain: number,
    currentAvgLoss: number,
  ): number | null => {
    let value: number;

    if (currentAvgGain === 0 && currentAvgLoss === 0) {
      value = 50;
    } else if (currentAvgLoss === 0) {
      value = 100;
    } else if (currentAvgGain === 0) {
      value = 0;
    } else {
      const rs = currentAvgGain / currentAvgLoss;
      if (!Number.isFinite(rs)) {
        return null;
      }
      value = 100 - 100 / (1 + rs);
    }

    if (!Number.isFinite(value)) {
      return null;
    }

    return value;
  };

  for (let i = 1; i < n; i++) {
    const delta = C[i]! - C[i - 1]!;

    if (!Number.isFinite(delta)) {
      result[i] = null;
      resetState();
      continue;
    }

    const gain = delta > 0 ? delta : 0;
    const loss = delta < 0 ? -delta : 0;

    if (!Number.isFinite(gain) || !Number.isFinite(loss)) {
      result[i] = null;
      resetState();
      continue;
    }

    if (!running) {
      sumGain += gain;
      sumLoss += loss;
      count += 1;

      if (!Number.isFinite(sumGain) || !Number.isFinite(sumLoss)) {
        result[i] = null;
        resetState();
        continue;
      }

      if (count < p) {
        result[i] = null;
        continue;
      }

      const initialAvgGain = sumGain / p;
      const initialAvgLoss = sumLoss / p;

      if (
        !Number.isFinite(initialAvgGain) ||
        !Number.isFinite(initialAvgLoss)
      ) {
        result[i] = null;
        resetState();
        continue;
      }

      avgGain = initialAvgGain;
      avgLoss = initialAvgLoss;
      running = true;

      const value = computeRsi(avgGain, avgLoss);
      if (value === null) {
        result[i] = null;
        resetState();
      } else {
        result[i] = value;
      }
    } else {
      const nextAvgGain = (avgGain * (p - 1) + gain) / p;
      const nextAvgLoss = (avgLoss * (p - 1) + loss) / p;

      if (!Number.isFinite(nextAvgGain) || !Number.isFinite(nextAvgLoss)) {
        result[i] = null;
        resetState();
        continue;
      }

      avgGain = nextAvgGain;
      avgLoss = nextAvgLoss;

      const value = computeRsi(avgGain, avgLoss);
      if (value === null) {
        result[i] = null;
        resetState();
      } else {
        result[i] = value;
      }
    }
  }

  return result;
}

//---------------------------------------------

export function EMA(values: readonly number[], period = 30): number[] {
  if (!Number.isInteger(period) || period < 2 || period > 100000) {
    throw new RangeError("period debe ser un entero entre 2 y 100000");
  }

  const out = new Array<number>(values.length).fill(NaN);

  // Omite los NaN iniciales (útil al encadenar indicadores)
  let start = 0;
  while (start < values.length && Number.isNaN(values[start]!)) start++;

  const seedIndex = start + period - 1;
  if (seedIndex >= values.length) return out; // datos insuficientes

  // Semilla: SMA de los primeros `period` valores
  let sum = 0;
  for (let i = start; i <= seedIndex; i++) sum += values[i]!;

  let ema = sum / period;
  out[seedIndex] = ema;

  const k = 2 / (period + 1);
  for (let i = seedIndex + 1; i < values.length; i++) {
    ema = (values[i]! - ema) * k + ema;
    out[i] = ema;
  }

  return out;
}

//-----------------------------------------------------------------

export interface MACDResult {
  macd: number[];
  signal: number[];
  histogram: number[];
}

export function MACD(
  values: readonly number[],
  fastPeriod = 12,
  slowPeriod = 26,
  signalPeriod = 9,
): MACDResult {
  if (!Number.isInteger(signalPeriod) || signalPeriod < 1) {
    throw new RangeError("signalPeriod debe ser un entero >= 1");
  }
  // TA-Lib intercambia los periodos si vienen invertidos
  if (slowPeriod < fastPeriod)
    [fastPeriod, slowPeriod] = [slowPeriod, fastPeriod];

  let start = 0;
  while (start < values.length && Number.isNaN(values[start]!)) start++;

  const slow = EMA(values, slowPeriod);

  // Como TA-Lib: la EMA rápida arranca más tarde, para que su semilla
  // termine en la misma vela que la semilla de la EMA lenta
  const offset = start + slowPeriod - fastPeriod;
  const fast = EMA(values.slice(offset), fastPeriod);

  const line = values.map((_, i) =>
    i < offset ? NaN : fast[i - offset]! - slow[i]!,
  );
  const signal = signalPeriod === 1 ? [...line] : EMA(line, signalPeriod);

  // TA-Lib devuelve las tres series a partir de la primera señal válida
  const macd = line.map((v, i) => (Number.isNaN(signal[i]!) ? NaN : v));
  const histogram = macd.map((v, i) => v - signal[i]!);

  return { macd, signal, histogram };
}

//--------------------------------------------- VISUAL CONTRACT -----

const startTime = 1_704_067_200;
const ohlcvData = createOHLCV(1000).map((bar, index) => ({
  ...bar,
  time: startTime + index * 3600,
}));
const chartTimes = ohlcvData.map((bar) => bar.time);
const emaOutput = EMA(
  ohlcvData.map((bar) => bar.close),
  55,
).map((value) => (Number.isFinite(value) ? value : null));

const ema20Output = EMA(
  ohlcvData.map((bar) => bar.close),
  200,
).map((value) => (Number.isFinite(value) ? value : null));

const macdOutput = MACD(ohlcvData.map((bar) => bar.close));

// Each update creates a complete serializable snapshot; primitives never
// mutate the input arrays, and the frontend owns projection and interaction.
const engine = new ChartGenerator();

const chart1 = engine.createChart({
  id: "price",
  title: "Price · OHLC + EMA",
});
chart1.candles(ohlcvData, {
  id: "ohlc",
  label: "OHLC",
  bullColor: "#26a69a",
  bearColor: "#ef5350",
});
chart1.custom(
  emaOutput,
  {
    id: "ema55",
    label: "EMA 55",
    color: "orange",
    lineWidth: 2,
  },
  (ctx) => {
    ctx.line(
      ctx.data.map((value, index) =>
        value === null ? null : { time: ctx.times[index]!, value },
      ),
    );
  },
);

chart1.custom(
  ema20Output,
  {
    id: "ema200",
    label: "EMA 200",
    color: "white",
    lineWidth: 3,
  },
  (ctx) => {
    const aboveThreshold = ctx.data.map((value, index) =>
      value !== null && value >= 100
        ? { time: ctx.times[index]!, value }
        : null,
    );

    ctx.line(aboveThreshold, {
      color: "#26a69a",
      lineWidth: 2,
    });
  },
);

const chart2 = engine.createChart({
  id: "macd",
  title: "MACD",
  timeline: chartTimes,
});
chart2.line(macdOutput.macd, {
  id: "macd-line",
  label: "MACD",
  color: "white",
});
chart2.line(macdOutput.signal, {
  id: "signal-line",
  label: "Signal",
  color: "yellow",
});
chart2.histogram(
  macdOutput.histogram,
  {
    id: "histogram",
    label: "Histogram",
    color: "purple",
    negativeColor: "#ef5350",
  },
  (ctx) => {
    for (let index = 1; index < ctx.data.length; index += 1) {
      const current = ctx.data[index];
      const previous = ctx.data[index - 1];
      if (current === null || previous === null) continue;

      const rising = current > previous;
      ctx.colorAt(
        ctx.times[index]!,
        current >= 0
          ? rising
            ? "#26a69a"
            : "#80cbc4"
          : rising
            ? "#ef9a9a"
            : "#ef5350",
      );

      if (previous <= 0 && current > 0) {
        ctx.marker({
          time: ctx.times[index]!,
          value: 0,
          shape: "diamond",
          color: "#26a69a",
          label: "Zero",
        });
      }
    }
  },
);

export const JSONInstructions = engine.build();

