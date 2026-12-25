import {
  ChartGenerator,
  type ChartDocument,
  type OHLCV,
  type PrimitiveVisualContext,
  type ScalarValue,
} from "open-charts";

interface VisualPoint {
  readonly time: number;
  readonly value: number;
  readonly color?: string;
}

interface FillPolygon {
  readonly points: readonly [VisualPoint, VisualPoint, VisualPoint, VisualPoint];
}

interface IndicatorVisual {
  readonly id: string;
  readonly title: string;
  readonly type: "circles" | "line" | "fill";
  readonly pane: "overlay";
  readonly drawOrder: number;
  readonly visible: boolean;
  readonly color: string;
  readonly width?: number;
  readonly diameter?: number;
  readonly opacity?: number;
  readonly segments?: readonly (readonly VisualPoint[])[];
  readonly polygons?: readonly FillPolygon[];
}

interface IndexedPoint extends VisualPoint {
  readonly index: number;
}

interface IndexedPolygon {
  readonly firstStart: IndexedPoint;
  readonly firstEnd: IndexedPoint;
  readonly secondEnd: IndexedPoint;
  readonly secondStart: IndexedPoint;
}

const MS_PER_SECOND = 1_000;

/**
 * Validates generated calculation and visual outputs, then adapts the
 * renderer-neutral visual contract into an Open Charts document.
 */
export function buildIndicatorVisualDocument(
  ohlcvData: readonly OHLCV[],
  output: unknown,
  rawVisuals: unknown,
): ChartDocument {
  validateIndicatorOutput(output, ohlcvData.length);
  const visuals = validateIndicatorVisuals(rawVisuals, ohlcvData);

  const generator = new ChartGenerator();
  const chart = generator.createChart({
    id: "indicator",
    title: "Indicator",
  });
  chart.candles(ohlcvData, { id: "ohlc", label: "OHLC" });

  const reservedIds = new Set([
    "ohlc",
    ...visuals.map((visual) => visual.id),
  ]);
  visuals
    .map((visual, index) => ({ visual, index }))
    .filter(({ visual }) => visual.visible)
    .sort(
      (left, right) =>
        left.visual.drawOrder - right.visual.drawOrder ||
        left.index - right.index,
    )
    .forEach(({ visual }) => {
      if (visual.type === "fill") {
        appendFill(chart, visual, ohlcvData.length, reservedIds);
      } else {
        appendValueVisual(chart, visual, ohlcvData.length);
      }
    });

  return generator.build();
}

export function validateIndicatorOutput(
  value: unknown,
  expectedLength: number,
): void {
  if (!isRecord(value)) {
    throw new TypeError("calculate(input, options) must return an output object.");
  }

  const entries = Object.entries(value);
  if (entries.length === 0) {
    throw new TypeError("Indicator output must contain at least one series.");
  }

  for (const [name, values] of entries) {
    if (name.trim().length === 0 || !Array.isArray(values)) {
      throw new TypeError(
        "Each indicator output property must be a named numeric series.",
      );
    }
    if (values.length !== expectedLength) {
      throw new RangeError(
        `Indicator output series '${name}' must have length ${expectedLength}.`,
      );
    }
    for (const [index, value] of values.entries()) {
      if (value !== null && !isFiniteNumber(value)) {
        throw new TypeError(
          `Indicator output series '${name}' has an invalid value at index ${index}; expected a finite number or null.`,
        );
      }
    }
  }
}

function validateIndicatorVisuals(
  value: unknown,
  ohlcvData: readonly OHLCV[],
): IndicatorVisual[] {
  if (!Array.isArray(value)) {
    throw new TypeError("buildVisuals(...) must return an array of visuals.");
  }

  const timelineIndexes = new Map(
    ohlcvData.map((bar, index) => [bar.time, index] as const),
  );
  const ids = new Set<string>();

  return value.map((rawVisual, visualIndex) => {
    if (!isRecord(rawVisual)) {
      throw new TypeError(`Visual at index ${visualIndex} must be an object.`);
    }

    const {
      id,
      title,
      type,
      pane,
      drawOrder,
      visible,
      color,
      width,
      diameter,
      opacity,
    } = rawVisual;

    if (
      !isNonEmptyString(id) ||
      id === "ohlc" ||
      !isNonEmptyString(title) ||
      (type !== "circles" && type !== "line" && type !== "fill") ||
      pane !== "overlay" ||
      !isFiniteNumber(drawOrder) ||
      typeof visible !== "boolean" ||
      !isNonEmptyString(color)
    ) {
      throw new TypeError(`Visual at index ${visualIndex} has an invalid definition.`);
    }
    if (ids.has(id)) {
      throw new TypeError(`Visual IDs must be unique: '${id}'.`);
    }
    ids.add(id);

    if (
      width !== undefined &&
      (!isFiniteNumber(width) || width < 0.5 || width > 8)
    ) {
      throw new TypeError(`Visual '${id}' width must be between 0.5 and 8.`);
    }
    if (
      diameter !== undefined &&
      (!isFiniteNumber(diameter) || diameter <= 0 || diameter > 8)
    ) {
      throw new TypeError(`Visual '${id}' diameter must be greater than 0 and at most 8.`);
    }
    if (
      opacity !== undefined &&
      (!isFiniteNumber(opacity) || opacity < 0 || opacity > 1)
    ) {
      throw new TypeError(`Visual '${id}' opacity must be between 0 and 1.`);
    }

    if (type === "fill") {
      if (!Array.isArray(rawVisual.polygons)) {
        throw new TypeError(`Fill visual '${id}' must provide a polygons array.`);
      }
      return {
        id,
        title,
        type,
        pane,
        drawOrder,
        visible,
        color,
        ...(opacity === undefined ? {} : { opacity }),
        polygons: rawVisual.polygons.map((polygon, polygonIndex) =>
          validatePolygon(
            polygon,
            id,
            polygonIndex,
            timelineIndexes,
            ohlcvData.length,
          ),
        ) as unknown as FillPolygon[],
      };
    }

    if (!Array.isArray(rawVisual.segments)) {
      throw new TypeError(`Visual '${id}' must provide a segments array.`);
    }
    return {
      id,
      title,
      type,
      pane,
      drawOrder,
      visible,
      color,
      ...(width === undefined ? {} : { width }),
      ...(diameter === undefined ? {} : { diameter }),
      segments: validateSegments(
        rawVisual.segments,
        id,
        timelineIndexes,
        ohlcvData.length,
      ) as unknown as VisualPoint[][],
    };
  });
}

function validateSegments(
  value: readonly unknown[],
  visualId: string,
  timelineIndexes: ReadonlyMap<number, number>,
  timelineLength: number,
): IndexedPoint[][] {
  let previousSegmentEnd = -1;
  return value.map((segment, segmentIndex) => {
    if (!Array.isArray(segment)) {
      throw new TypeError(
        `Visual '${visualId}' segment ${segmentIndex} must be an array.`,
      );
    }
    let previousIndex = -1;
    const points = segment.map((point, pointIndex) =>
      validatePoint(
        point,
        `Visual '${visualId}' segment ${segmentIndex} point ${pointIndex}`,
        timelineIndexes,
        timelineLength,
      ),
    );
    for (const point of points) {
      if (point.index <= previousIndex || point.index <= previousSegmentEnd) {
        throw new TypeError(
          `Visual '${visualId}' points must use a strictly increasing timeline.`,
        );
      }
      previousIndex = point.index;
    }
    if (points.length > 0) previousSegmentEnd = points[points.length - 1]!.index;
    return points;
  });
}

function validatePolygon(
  value: unknown,
  visualId: string,
  polygonIndex: number,
  timelineIndexes: ReadonlyMap<number, number>,
  timelineLength: number,
): IndexedPolygon {
  if (!isRecord(value) || !Array.isArray(value.points) || value.points.length !== 4) {
    throw new TypeError(
      `Fill visual '${visualId}' polygon ${polygonIndex} must contain four points.`,
    );
  }

  const [firstStart, firstEnd, secondEnd, secondStart] = value.points.map(
    (point, pointIndex) =>
      validatePoint(
        point,
        `Fill visual '${visualId}' polygon ${polygonIndex} point ${pointIndex}`,
        timelineIndexes,
        timelineLength,
      ),
  );
  if (
    firstStart === undefined ||
    firstEnd === undefined ||
    secondEnd === undefined ||
    secondStart === undefined ||
    firstStart.index >= firstEnd.index ||
    firstEnd.index !== secondEnd.index ||
    firstStart.index !== secondStart.index
  ) {
    throw new TypeError(
      `Fill visual '${visualId}' polygon ${polygonIndex} must span one adjacent timeline interval.`,
    );
  }
  return { firstStart, firstEnd, secondEnd, secondStart };
}

function validatePoint(
  value: unknown,
  label: string,
  timelineIndexes: ReadonlyMap<number, number>,
  timelineLength: number,
): IndexedPoint {
  if (
    !isRecord(value) ||
    !isFiniteNumber(value.time) ||
    !Number.isInteger(value.time) ||
    !isFiniteNumber(value.value)
  ) {
    throw new TypeError(`${label} must have an integer time and finite value.`);
  }

  // Indicator visual timestamps are specified in Unix milliseconds; Open
  // Charts uses Unix seconds.
  const timeSeconds = value.time / MS_PER_SECOND;
  const index = timelineIndexes.get(timeSeconds);
  if (index === undefined || index >= timelineLength) {
    throw new TypeError(`${label} is not aligned with the OHLCV timeline.`);
  }
  if (value.color !== undefined && !isNonEmptyString(value.color)) {
    throw new TypeError(`${label} has an invalid color.`);
  }

  return {
    time: value.time,
    value: value.value,
    index,
    ...(value.color === undefined ? {} : { color: value.color }),
  };
}

function appendValueVisual(
  chart: ReturnType<ChartGenerator["createChart"]>,
  visual: IndicatorVisual,
  timelineLength: number,
): void {
  const values = new Array<ScalarValue>(timelineLength).fill(null);
  const pointColors = new Map<number, string>();
  for (const segment of visual.segments ?? []) {
    for (const rawPoint of segment) {
      const point = rawPoint as IndexedPoint;
      values[point.index] = point.value;
      if (point.color !== undefined) pointColors.set(point.index, point.color);
    }
  }

  const visualCallback =
    pointColors.size === 0
      ? undefined
      : (context: PrimitiveVisualContext<ScalarValue>): void => {
          for (const [index, color] of pointColors) {
            const time = context.times[index];
            if (time !== undefined) context.colorAt(time, color);
          }
        };
  const options = {
    id: visual.id,
    label: visual.title,
    color: visual.color,
    lineWidth:
      visual.type === "circles"
        ? (visual.diameter ?? visual.width ?? 2)
        : (visual.width ?? 1),
  };

  if (visual.type === "circles") {
    chart.dots(values, options, visualCallback);
  } else {
    chart.line(values, options, visualCallback);
  }
}

function appendFill(
  chart: ReturnType<ChartGenerator["createChart"]>,
  visual: IndicatorVisual,
  timelineLength: number,
  reservedIds: Set<string>,
): void {
  const polygons = (visual.polygons ?? []) as unknown as IndexedPolygon[];
  const runs: IndexedPolygon[][] = [];
  for (const polygon of polygons) {
    const currentRun = runs[runs.length - 1];
    const previous = currentRun?.[currentRun.length - 1];
    if (
      previous !== undefined &&
      previous.firstEnd.index === polygon.firstStart.index &&
      previous.firstEnd.value === polygon.firstStart.value &&
      previous.secondEnd.value === polygon.secondStart.value
    ) {
      currentRun.push(polygon);
    } else {
      runs.push([polygon]);
    }
  }
  if (runs.length === 0) runs.push([]);

  runs.forEach((run, runIndex) => {
    const first = new Array<ScalarValue>(timelineLength).fill(null);
    const second = new Array<ScalarValue>(timelineLength).fill(null);
    for (const polygon of run) {
      first[polygon.firstStart.index] = polygon.firstStart.value;
      first[polygon.firstEnd.index] = polygon.firstEnd.value;
      second[polygon.secondStart.index] = polygon.secondStart.value;
      second[polygon.secondEnd.index] = polygon.secondEnd.value;
    }

    const id =
      runIndex === 0 && runs.length === 1
        ? visual.id
        : uniqueDerivedId(`${visual.id}--segment-${runIndex + 1}`, reservedIds);
    chart.band(first, second, {
      id,
      label:
        runs.length === 1
          ? visual.title
          : `${visual.title} (segment ${runIndex + 1})`,
      color: visual.color,
      fillOpacity: visual.opacity ?? 0.2,
    });
  });
}

function uniqueDerivedId(base: string, reservedIds: Set<string>): string {
  let candidate = base;
  let suffix = 2;
  while (reservedIds.has(candidate)) {
    candidate = `${base}-${suffix}`;
    suffix += 1;
  }
  reservedIds.add(candidate);
  return candidate;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isFiniteNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

function isNonEmptyString(value: unknown): value is string {
  return typeof value === "string" && value.trim().length > 0;
}
