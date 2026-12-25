import {
  ChartGenerator,
  type BandOptions,
  type ChartDocument,
  type CustomDrawPoint,
  type OHLCV,
  type PrimitiveOptions,
  type PrimitiveVisualContext,
  type ProfileInstance,
  type ProfileOptions,
  type PriceLineOptions,
  type ScalarValue,
  type TimeLineOptions,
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
function buildLegacyIndicatorVisualDocument(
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

type ScalarPrimitiveKind = "line" | "step" | "dots" | "area" | "histogram";

interface IndicatorChartGroup {
  readonly id: string;
  readonly title: string;
}

interface VisualAnnotation {
  readonly type: "marker" | "label";
  readonly time: number;
  readonly value: number;
  readonly color?: string;
  readonly shape?: "circle" | "diamond" | "arrowUp" | "arrowDown";
  readonly label?: string;
  readonly text?: string;
}

interface ValidatedVisualEffects {
  readonly pointColors: readonly { time: number; color: string }[];
  readonly annotations: readonly VisualAnnotation[];
}

interface CustomLineSpec {
  readonly type: "line";
  readonly points: readonly (CustomDrawPoint | null)[];
  readonly color?: string;
  readonly lineWidth?: number;
  readonly extend?: "left" | "right" | "both";
}

interface CustomRectangleSpec {
  readonly type: "rectangle";
  readonly startTime: number;
  readonly endTime: number;
  readonly topValue: number;
  readonly bottomValue: number;
  readonly color?: string;
  readonly fillOpacity?: number;
  readonly lineWidth?: number;
}

interface CustomTimeRangeSpec {
  readonly type: "timeRange";
  readonly startTime: number;
  readonly endTime: number;
  readonly color?: string;
  readonly opacity?: number;
}

type CustomCommandSpec =
  | CustomLineSpec
  | CustomRectangleSpec
  | CustomTimeRangeSpec;

interface IndicatorVisualV2Base {
  readonly id: string;
  readonly title: string;
  readonly chartId: string;
  readonly drawOrder: number;
}

type IndicatorVisualV2 =
  | (IndicatorVisualV2Base & {
      readonly type: ScalarPrimitiveKind;
      readonly values: ScalarValue[];
      readonly options: PrimitiveOptions;
      readonly visual?: ValidatedVisualEffects;
    })
  | (IndicatorVisualV2Base & {
      readonly type: "band";
      readonly upper: ScalarValue[];
      readonly lower: ScalarValue[];
      readonly options: BandOptions;
    })
  | (IndicatorVisualV2Base & {
      readonly type: "priceLine";
      readonly price: number;
      readonly options: PriceLineOptions;
    })
  | (IndicatorVisualV2Base & {
      readonly type: "timeLine";
      readonly time: number;
      readonly options: TimeLineOptions;
    })
  | (IndicatorVisualV2Base & {
      readonly type: "profile";
      readonly profiles: ProfileInstance[];
      readonly options: ProfileOptions;
    })
  | (IndicatorVisualV2Base & {
      readonly type: "custom";
      readonly values: ScalarValue[];
      readonly options: PrimitiveOptions;
      readonly commands: CustomCommandSpec[];
      readonly visual?: ValidatedVisualEffects;
    });

interface ValidatedVisualContractV2 {
  readonly chartGroups: IndicatorChartGroup[];
  readonly visuals: IndicatorVisualV2[];
}

const SCALAR_PRIMITIVE_KINDS = new Set<ScalarPrimitiveKind>([
  "line",
  "step",
  "dots",
  "area",
  "histogram",
]);

const VISUAL_OPTION_KEYS = new Set([
  "color",
  "layer",
  "lineWidth",
  "priceTagColor",
  "baseValue",
  "negativeColor",
]);

/**
 * Accepts both the legacy visual array and the versioned declarative contract.
 * The explicit root version keeps v2 unambiguous during migration.
 */
export function buildIndicatorVisualDocument(
  ohlcvData: readonly OHLCV[],
  output: unknown,
  rawVisuals: unknown,
): ChartDocument {
  if (Array.isArray(rawVisuals)) {
    return buildLegacyIndicatorVisualDocument(ohlcvData, output, rawVisuals);
  }
  return buildIndicatorVisualDocumentV2(ohlcvData, output, rawVisuals);
}

function buildIndicatorVisualDocumentV2(
  ohlcvData: readonly OHLCV[],
  output: unknown,
  rawContract: unknown,
): ChartDocument {
  validateIndicatorOutput(output, ohlcvData.length);
  const contract = validateVisualContractV2(rawContract, output, ohlcvData);
  const generator = new ChartGenerator();
  const times = ohlcvData.map((bar) => bar.time);
  const chartById = new Map<string, ReturnType<ChartGenerator["createChart"]>>();
  const chartOrder = new Map(
    contract.chartGroups.map((group, index) => [group.id, index] as const),
  );

  for (const group of contract.chartGroups) {
    const chart = generator.createChart({
      id: group.id,
      title: group.title,
      ...(group.id === "price" ? {} : { timeline: times }),
    });
    if (group.id === "price") {
      chart.candles(ohlcvData, { id: "ohlc", label: "OHLC" });
    }
    chartById.set(group.id, chart);
  }

  contract.visuals
    .map((visual, index) => ({ visual, index }))
    .sort(
      (left, right) =>
        chartOrder.get(left.visual.chartId)! - chartOrder.get(right.visual.chartId)! ||
        left.visual.drawOrder - right.visual.drawOrder ||
        left.index - right.index,
    )
    .forEach(({ visual }) => {
      const chart = chartById.get(visual.chartId);
      if (!chart) {
        throw new TypeError(
          `Visual '${visual.id}' refers to unknown chart group '${visual.chartId}'.`,
        );
      }
      appendV2Visual(chart, visual);
    });

  return generator.build();
}

function validateVisualContractV2(
  value: unknown,
  output: unknown,
  ohlcvData: readonly OHLCV[],
): ValidatedVisualContractV2 {
  if (!isRecord(value)) {
    throw new TypeError(
      "buildVisuals(...) must return a legacy array or a v2 contract object.",
    );
  }
  assertOnlyKeys(value, ["version", "chartGroups", "visuals"], "Visual contract");
  if (value.version !== 2) {
    throw new TypeError("Visual contract object must declare version: 2.");
  }
  if (!Array.isArray(value.chartGroups) || value.chartGroups.length === 0) {
    throw new TypeError("Visual contract v2 must provide chartGroups.");
  }
  if (!Array.isArray(value.visuals)) {
    throw new TypeError("Visual contract v2 must provide a visuals array.");
  }

  const chartGroups = value.chartGroups.map((rawGroup, index) => {
    if (!isRecord(rawGroup)) {
      throw new TypeError(`Chart group at index ${index} must be an object.`);
    }
    assertOnlyKeys(rawGroup, ["id", "title"], `Chart group at index ${index}`);
    if (!isNonEmptyString(rawGroup.id) || !isNonEmptyString(rawGroup.title)) {
      throw new TypeError(
        `Chart group at index ${index} must have non-empty id and title strings.`,
      );
    }
    return { id: rawGroup.id, title: rawGroup.title };
  });

  const chartGroupIds = new Set<string>();
  for (const group of chartGroups) {
    if (chartGroupIds.has(group.id)) {
      throw new TypeError(`Chart group IDs must be unique: '${group.id}'.`);
    }
    chartGroupIds.add(group.id);
  }
  if (chartGroups[0]?.id !== "price") {
    throw new TypeError(
      "The first v2 chart group must have id 'price'; the compiler owns its OHLC series.",
    );
  }
  if (!chartGroupIds.has("price")) {
    throw new TypeError("Visual contract v2 must declare the 'price' chart group.");
  }

  const timelineIndexes = new Map(
    ohlcvData.map((bar, index) => [bar.time, index] as const),
  );
  const outputRecord = output as Record<string, unknown>;
  const visuals = value.visuals.map((rawVisual, index) =>
    validateV2Visual(
      rawVisual,
      index,
      outputRecord,
      ohlcvData.length,
      timelineIndexes,
      chartGroupIds,
    ),
  );

  const idsByChart = new Map<string, Set<string>>();
  for (const visual of visuals) {
    const ids = idsByChart.get(visual.chartId) ?? new Set<string>();
    if (visual.chartId === "price" && visual.id === "ohlc") {
      throw new TypeError("Visual ID 'ohlc' is reserved for the compiler OHLC series.");
    }
    if (ids.has(visual.id)) {
      throw new TypeError(
        `Series IDs must be unique within chart '${visual.chartId}': '${visual.id}'.`,
      );
    }
    ids.add(visual.id);
    idsByChart.set(visual.chartId, ids);
  }

  for (const group of chartGroups) {
    if (group.id !== "price" && !visuals.some((visual) => visual.chartId === group.id)) {
      throw new TypeError(
        `Chart group '${group.id}' must contain at least one visual series.`,
      );
    }
  }
  return { chartGroups, visuals };
}

function validateV2Visual(
  value: unknown,
  visualIndex: number,
  output: Record<string, unknown>,
  timelineLength: number,
  timelineIndexes: ReadonlyMap<number, number>,
  chartGroupIds: ReadonlySet<string>,
): IndicatorVisualV2 {
  if (!isRecord(value)) {
    throw new TypeError(`Visual at index ${visualIndex} must be an object.`);
  }
  const { id, title, chartId, type } = value;
  const drawOrder = value.drawOrder === undefined ? 0 : value.drawOrder;
  if (
    !isNonEmptyString(id) ||
    !isNonEmptyString(title) ||
    !isNonEmptyString(chartId) ||
    !chartGroupIds.has(chartId) ||
    !isFiniteNumber(drawOrder)
  ) {
    throw new TypeError(
      `Visual at index ${visualIndex} has an invalid id, title, chartId, or drawOrder.`,
    );
  }

  const commonKeys = [
    "id",
    "title",
    "chartId",
    "drawOrder",
    "type",
    "options",
    "visual",
  ];
  const label = `Visual '${id}'`;

  if (SCALAR_PRIMITIVE_KINDS.has(type as ScalarPrimitiveKind)) {
    assertOnlyKeys(value, [...commonKeys, "data"], label);
    const options = validateV2Options(
      value.options,
      label,
      VISUAL_OPTION_KEYS,
      "primitive",
    ) as PrimitiveOptions;
    const values = resolveAlignedData(
      value.data,
      output,
      timelineLength,
      `${label} data`,
    );
    return {
      id,
      title,
      chartId,
      drawOrder,
      type: type as ScalarPrimitiveKind,
      values,
      options,
      ...(value.visual === undefined
        ? {}
        : {
            visual: validateVisualEffects(
              value.visual,
              timelineIndexes,
              `${label} visual`,
            ),
          }),
    };
  }

  if (type === "band") {
    assertOnlyKeys(value, [...commonKeys, "upper", "lower"], label);
    const options = validateV2Options(
      value.options,
      label,
      new Set(["color", "layer", "fillOpacity"]),
      "band",
    ) as BandOptions;
    return {
      id,
      title,
      chartId,
      drawOrder,
      type,
      upper: resolveAlignedData(
        value.upper,
        output,
        timelineLength,
        `${label} upper`,
      ),
      lower: resolveAlignedData(
        value.lower,
        output,
        timelineLength,
        `${label} lower`,
      ),
      options,
    };
  }

  if (type === "priceLine" || type === "timeLine") {
    assertOnlyKeys(value, [...commonKeys, type === "priceLine" ? "price" : "time"], label);
    const allowed = new Set([
      "color",
      "layer",
      "lineWidth",
      "lineStyle",
      ...(type === "priceLine" ? ["axisLabel"] : []),
    ]);
    const options = validateV2Options(value.options, label, allowed, "reference");
    if (title.length > 128) {
      throw new TypeError(`${label} reference-line title must be at most 128 characters.`);
    }
    if (type === "priceLine") {
      if (!isFiniteNumber(value.price)) {
        throw new TypeError(`${label} price must be finite.`);
      }
      return {
        id,
        title,
        chartId,
        drawOrder,
        type,
        price: value.price,
        options: options as PriceLineOptions,
      };
    }
    return {
      id,
      title,
      chartId,
      drawOrder,
      type,
      time: timestampToChartSeconds(value.time, `${label} time`),
      options: options as TimeLineOptions,
    };
  }

  if (type === "profile") {
    assertOnlyKeys(value, [...commonKeys, "profiles"], label);
    const options = validateV2Options(
      value.options,
      label,
      new Set([
        "color",
        "layer",
        "positiveColor",
        "negativeColor",
        "maxWidth",
        "opacity",
      ]),
      "profile",
    ) as ProfileOptions;
    return {
      id,
      title,
      chartId,
      drawOrder,
      type,
      profiles: validateProfileInstances(value.profiles, label),
      options,
    };
  }

  if (type === "custom") {
    assertOnlyKeys(value, [...commonKeys, "data", "commands"], label);
    const options = validateV2Options(
      value.options,
      label,
      VISUAL_OPTION_KEYS,
      "primitive",
    ) as PrimitiveOptions;
    return {
      id,
      title,
      chartId,
      drawOrder,
      type,
      values: resolveAlignedData(
        value.data,
        output,
        timelineLength,
        `${label} data`,
      ),
      commands: validateCustomCommands(
        value.commands,
        timelineIndexes,
        `${label} commands`,
      ),
      options,
      ...(value.visual === undefined
        ? {}
        : {
            visual: validateVisualEffects(
              value.visual,
              timelineIndexes,
              `${label} visual`,
            ),
          }),
    };
  }

  throw new TypeError(
    `${label} has unknown primitive type '${String(type)}'.`,
  );
}

function appendV2Visual(
  chart: ReturnType<ChartGenerator["createChart"]>,
  visual: IndicatorVisualV2,
): void {
  const options = {
    ...visual.options,
    id: visual.id,
    label: visual.title,
  };
  if (visual.type === "band") {
    chart.band(visual.upper, visual.lower, options as BandOptions);
    return;
  }
  if (visual.type === "priceLine") {
    chart.priceLine(visual.price, options as PriceLineOptions);
    return;
  }
  if (visual.type === "timeLine") {
    chart.timeLine(visual.time, options as TimeLineOptions);
    return;
  }
  if (visual.type === "profile") {
    chart.profile(visual.profiles, options as ProfileOptions);
    return;
  }
  if (visual.type === "custom") {
    chart.custom(visual.values, options as PrimitiveOptions, (context) => {
      applyVisualEffects(context, visual.visual);
      for (const command of visual.commands) {
        if (command.type === "line") {
          context.line(command.points, {
            ...(command.color === undefined ? {} : { color: command.color }),
            ...(command.lineWidth === undefined
              ? {}
              : { lineWidth: command.lineWidth }),
            ...(command.extend === undefined ? {} : { extend: command.extend }),
          });
        } else if (command.type === "rectangle") {
          context.rectangle({
            startTime: command.startTime,
            endTime: command.endTime,
            topValue: command.topValue,
            bottomValue: command.bottomValue,
            ...(command.color === undefined ? {} : { color: command.color }),
            ...(command.fillOpacity === undefined
              ? {}
              : { fillOpacity: command.fillOpacity }),
            ...(command.lineWidth === undefined
              ? {}
              : { lineWidth: command.lineWidth }),
          });
        } else {
          context.timeRange({
            startTime: command.startTime,
            endTime: command.endTime,
            ...(command.color === undefined ? {} : { color: command.color }),
            ...(command.opacity === undefined ? {} : { opacity: command.opacity }),
          });
        }
      }
    });
    return;
  }

  const callback =
    visual.visual === undefined
      ? undefined
      : (context: PrimitiveVisualContext<ScalarValue>): void =>
          applyVisualEffects(context, visual.visual);
  switch (visual.type) {
    case "line":
      chart.line(visual.values, options as PrimitiveOptions, callback);
      break;
    case "step":
      chart.step(visual.values, options as PrimitiveOptions, callback);
      break;
    case "dots":
      chart.dots(visual.values, options as PrimitiveOptions, callback);
      break;
    case "area":
      chart.area(visual.values, options as PrimitiveOptions, callback);
      break;
    case "histogram":
      chart.histogram(visual.values, options as PrimitiveOptions, callback);
      break;
  }
}

function applyVisualEffects(
  context: PrimitiveVisualContext<ScalarValue>,
  effects: ValidatedVisualEffects | undefined,
): void {
  if (!effects) return;
  for (const pointColor of effects.pointColors) {
    context.colorAt(pointColor.time, pointColor.color);
  }
  for (const annotation of effects.annotations) {
    if (annotation.type === "marker") {
      context.marker({
        time: annotation.time,
        value: annotation.value,
        ...(annotation.shape === undefined ? {} : { shape: annotation.shape }),
        ...(annotation.color === undefined ? {} : { color: annotation.color }),
        ...(annotation.label === undefined ? {} : { label: annotation.label }),
      });
    } else {
      context.label({
        time: annotation.time,
        value: annotation.value,
        text: annotation.text!,
        ...(annotation.color === undefined ? {} : { color: annotation.color }),
      });
    }
  }
}

function validateVisualEffects(
  value: unknown,
  timelineIndexes: ReadonlyMap<number, number>,
  label: string,
): ValidatedVisualEffects {
  if (!isRecord(value)) {
    throw new TypeError(`${label} must be an object.`);
  }
  assertOnlyKeys(value, ["pointColors", "annotations"], label);
  const pointColors: Array<{ time: number; color: string }> = [];
  if (value.pointColors !== undefined) {
    if (!Array.isArray(value.pointColors)) {
      throw new TypeError(`${label} pointColors must be an array.`);
    }
    for (const [index, rawPointColor] of value.pointColors.entries()) {
      const itemLabel = `${label} pointColors[${index}]`;
      if (
        !isRecord(rawPointColor) ||
        !isNonEmptyString(rawPointColor.color)
      ) {
        throw new TypeError(`${itemLabel} must have a time and non-empty color.`);
      }
      assertOnlyKeys(rawPointColor, ["time", "color"], itemLabel);
      const time = alignedTimestamp(
        rawPointColor.time,
        itemLabel,
        timelineIndexes,
      ).time;
      pointColors.push({ time, color: rawPointColor.color });
    }
  }

  const annotations: VisualAnnotation[] = [];
  if (value.annotations !== undefined) {
    if (!Array.isArray(value.annotations)) {
      throw new TypeError(`${label} annotations must be an array.`);
    }
    for (const [index, rawAnnotation] of value.annotations.entries()) {
      const itemLabel = `${label} annotations[${index}]`;
      if (!isRecord(rawAnnotation)) {
        throw new TypeError(`${itemLabel} must be an object.`);
      }
      if (
        !isFiniteNumber(rawAnnotation.value) ||
        (rawAnnotation.color !== undefined &&
          !isNonEmptyString(rawAnnotation.color))
      ) {
        throw new TypeError(`${itemLabel} has invalid value or color.`);
      }
      const time = alignedTimestamp(
        rawAnnotation.time,
        itemLabel,
        timelineIndexes,
      ).time;
      if (rawAnnotation.type === "marker") {
        assertOnlyKeys(
          rawAnnotation,
          ["type", "time", "value", "shape", "color", "label"],
          itemLabel,
        );
        const shapes = ["circle", "diamond", "arrowUp", "arrowDown"];
        if (
          rawAnnotation.shape !== undefined &&
          !shapes.includes(String(rawAnnotation.shape))
        ) {
          throw new TypeError(`${itemLabel} has an unsupported marker shape.`);
        }
        if (
          rawAnnotation.label !== undefined &&
          (!isNonEmptyString(rawAnnotation.label) ||
            rawAnnotation.label.length > 128)
        ) {
          throw new TypeError(`${itemLabel} label must be at most 128 characters.`);
        }
        annotations.push({
          type: "marker",
          time,
          value: rawAnnotation.value,
          ...(rawAnnotation.shape === undefined
            ? {}
            : {
                shape: rawAnnotation.shape as VisualAnnotation["shape"],
              }),
          ...(rawAnnotation.color === undefined
            ? {}
            : { color: rawAnnotation.color }),
          ...(rawAnnotation.label === undefined
            ? {}
            : { label: rawAnnotation.label }),
        });
      } else if (rawAnnotation.type === "label") {
        assertOnlyKeys(
          rawAnnotation,
          ["type", "time", "value", "text", "color"],
          itemLabel,
        );
        if (
          !isNonEmptyString(rawAnnotation.text) ||
          rawAnnotation.text.length > 128
        ) {
          throw new TypeError(`${itemLabel} text must be at most 128 characters.`);
        }
        annotations.push({
          type: "label",
          time,
          value: rawAnnotation.value,
          text: rawAnnotation.text,
          ...(rawAnnotation.color === undefined
            ? {}
            : { color: rawAnnotation.color }),
        });
      } else {
        throw new TypeError(`${itemLabel} type must be 'marker' or 'label'.`);
      }
    }
  }
  return { pointColors, annotations };
}

function validateCustomCommands(
  value: unknown,
  timelineIndexes: ReadonlyMap<number, number>,
  label: string,
): CustomCommandSpec[] {
  if (!Array.isArray(value)) {
    throw new TypeError(`${label} must be an array.`);
  }
  return value.map((rawCommand, index) => {
    const commandLabel = `${label}[${index}]`;
    if (!isRecord(rawCommand) || !isNonEmptyString(rawCommand.type)) {
      throw new TypeError(`${commandLabel} must be a command object with a type.`);
    }
    if (rawCommand.type === "line") {
      assertOnlyKeys(
        rawCommand,
        ["type", "points", "color", "lineWidth", "extend"],
        commandLabel,
      );
      if (!Array.isArray(rawCommand.points)) {
        throw new TypeError(`${commandLabel} points must be an array.`);
      }
      const points = rawCommand.points.map((rawPoint, pointIndex) => {
        if (rawPoint === null) return null;
        if (!isRecord(rawPoint)) {
          throw new TypeError(
            `${commandLabel} points[${pointIndex}] must be a point or null.`,
          );
        }
        assertOnlyKeys(
          rawPoint,
          ["time", "value"],
          `${commandLabel} points[${pointIndex}]`,
        );
        const point = alignedTimestamp(
          rawPoint.time,
          `${commandLabel} points[${pointIndex}]`,
          timelineIndexes,
        );
        if (!isFiniteNumber(rawPoint.value)) {
          throw new TypeError(
            `${commandLabel} points[${pointIndex}] must have a finite value.`,
          );
        }
        return { time: point.time, value: rawPoint.value };
      });
      const lineWidth = optionalBoundedNumber(
        rawCommand.lineWidth,
        0.5,
        8,
        `${commandLabel} lineWidth`,
      );
      const extend = rawCommand.extend;
      if (
        extend !== undefined &&
        extend !== "left" &&
        extend !== "right" &&
        extend !== "both"
      ) {
        throw new TypeError(`${commandLabel} extend must be left, right, or both.`);
      }
      if (
        extend !== undefined &&
        (points.length !== 2 ||
          points[0] === null ||
          points[1] === null ||
          points[0] === undefined ||
          points[1] === undefined ||
          points[0].time === points[1].time)
      ) {
        throw new TypeError(
          `${commandLabel} extended lines require two points at distinct times.`,
        );
      }
      return {
        type: "line",
        points,
        ...(optionalNonEmptyString(rawCommand.color, `${commandLabel} color`) ===
        undefined
          ? {}
          : { color: rawCommand.color as string }),
        ...(lineWidth === undefined ? {} : { lineWidth }),
        ...(extend === undefined ? {} : { extend }),
      };
    }
    if (rawCommand.type === "rectangle") {
      assertOnlyKeys(
        rawCommand,
        [
          "type",
          "startTime",
          "endTime",
          "topValue",
          "bottomValue",
          "color",
          "fillOpacity",
          "lineWidth",
        ],
        commandLabel,
      );
      const startTime = timestampToChartSeconds(
        rawCommand.startTime,
        `${commandLabel} startTime`,
      );
      const endTime = timestampToChartSeconds(
        rawCommand.endTime,
        `${commandLabel} endTime`,
      );
      if (
        startTime >= endTime ||
        !isFiniteNumber(rawCommand.topValue) ||
        !isFiniteNumber(rawCommand.bottomValue) ||
        rawCommand.topValue < rawCommand.bottomValue
      ) {
        throw new TypeError(`${commandLabel} has invalid rectangle bounds.`);
      }
      const fillOpacity = optionalBoundedNumber(
        rawCommand.fillOpacity,
        0,
        1,
        `${commandLabel} fillOpacity`,
      );
      const lineWidth = optionalBoundedNumber(
        rawCommand.lineWidth,
        0.5,
        8,
        `${commandLabel} lineWidth`,
      );
      const color = optionalNonEmptyString(rawCommand.color, `${commandLabel} color`);
      return {
        type: "rectangle",
        startTime,
        endTime,
        topValue: rawCommand.topValue,
        bottomValue: rawCommand.bottomValue,
        ...(color === undefined ? {} : { color }),
        ...(fillOpacity === undefined ? {} : { fillOpacity }),
        ...(lineWidth === undefined ? {} : { lineWidth }),
      };
    }
    if (rawCommand.type === "timeRange") {
      assertOnlyKeys(
        rawCommand,
        ["type", "startTime", "endTime", "color", "opacity"],
        commandLabel,
      );
      const startTime = timestampToChartSeconds(
        rawCommand.startTime,
        `${commandLabel} startTime`,
      );
      const endTime = timestampToChartSeconds(
        rawCommand.endTime,
        `${commandLabel} endTime`,
      );
      if (startTime >= endTime) {
        throw new TypeError(`${commandLabel} must have startTime before endTime.`);
      }
      const opacity = optionalBoundedNumber(
        rawCommand.opacity,
        0,
        1,
        `${commandLabel} opacity`,
      );
      const color = optionalNonEmptyString(rawCommand.color, `${commandLabel} color`);
      return {
        type: "timeRange",
        startTime,
        endTime,
        ...(color === undefined ? {} : { color }),
        ...(opacity === undefined ? {} : { opacity }),
      };
    }
    throw new TypeError(
      `${commandLabel} has unknown command type '${rawCommand.type}'.`,
    );
  });
}

function validateProfileInstances(
  value: unknown,
  label: string,
): ProfileInstance[] {
  if (!Array.isArray(value)) {
    throw new TypeError(`${label} profiles must be an array.`);
  }
  if (value.length === 0) {
    throw new TypeError(`${label} must provide at least one profile instance.`);
  }
  return value.map((rawProfile, profileIndex) => {
    const profileLabel = `${label} profiles[${profileIndex}]`;
    if (!isRecord(rawProfile)) {
      throw new TypeError(`${profileLabel} must be an object.`);
    }
    assertOnlyKeys(
      rawProfile,
      [
        "id",
        "bins",
        "placement",
        "metric",
        "color",
        "positiveColor",
        "negativeColor",
      ],
      profileLabel,
    );
    if (!Array.isArray(rawProfile.bins) || rawProfile.bins.length === 0) {
      throw new TypeError(`${profileLabel} must provide at least one bin.`);
    }
    if (!isRecord(rawProfile.placement)) {
      throw new TypeError(`${profileLabel} must provide a placement object.`);
    }
    let placement: ProfileInstance["placement"];
    if (rawProfile.placement.type === "edge") {
      assertOnlyKeys(
        rawProfile.placement,
        ["type", "side"],
        `${profileLabel} placement`,
      );
      if (
        rawProfile.placement.side !== undefined &&
        rawProfile.placement.side !== "left" &&
        rawProfile.placement.side !== "right"
      ) {
        throw new TypeError(`${profileLabel} edge side must be left or right.`);
      }
      placement = {
        type: "edge",
        ...(rawProfile.placement.side === undefined
          ? {}
          : { side: rawProfile.placement.side }),
      };
    } else if (rawProfile.placement.type === "range") {
      assertOnlyKeys(
        rawProfile.placement,
        ["type", "startTime", "endTime", "align"],
        `${profileLabel} placement`,
      );
      const startTime = timestampToChartSeconds(
        rawProfile.placement.startTime,
        `${profileLabel} placement startTime`,
      );
      const endTime = timestampToChartSeconds(
        rawProfile.placement.endTime,
        `${profileLabel} placement endTime`,
      );
      if (
        startTime >= endTime ||
        (rawProfile.placement.align !== undefined &&
          rawProfile.placement.align !== "left" &&
          rawProfile.placement.align !== "right")
      ) {
        throw new TypeError(`${profileLabel} has an invalid range placement.`);
      }
      placement = {
        type: "range",
        startTime,
        endTime,
        ...(rawProfile.placement.align === undefined
          ? {}
          : { align: rawProfile.placement.align }),
      };
    } else {
      throw new TypeError(`${profileLabel} placement type must be edge or range.`);
    }

    const bins = rawProfile.bins.map((rawBin, binIndex) => {
      if (!isRecord(rawBin)) {
        throw new TypeError(`${profileLabel} bin ${binIndex} must be an object.`);
      }
      assertOnlyKeys(
        rawBin,
        ["low", "high", "value"],
        `${profileLabel} bin ${binIndex}`,
      );
      if (
        !isFiniteNumber(rawBin.low) ||
        !isFiniteNumber(rawBin.high) ||
        !isFiniteNumber(rawBin.value) ||
        rawBin.low >= rawBin.high
      ) {
        throw new TypeError(`${profileLabel} bin ${binIndex} has invalid bounds or value.`);
      }
      return {
        low: rawBin.low,
        high: rawBin.high,
        value: rawBin.value,
      };
    });
    const sortedBins = [...bins].sort((left, right) => left.low - right.low);
    for (let index = 1; index < sortedBins.length; index += 1) {
      const previous = sortedBins[index - 1]!;
      const current = sortedBins[index]!;
      if (current.low < previous.high) {
        throw new TypeError(`${profileLabel} bins must not overlap.`);
      }
    }

    const optionalColors = ["color", "positiveColor", "negativeColor"] as const;
    for (const colorKey of optionalColors) {
      if (
        rawProfile[colorKey] !== undefined &&
        !isNonEmptyString(rawProfile[colorKey])
      ) {
        throw new TypeError(`${profileLabel} ${colorKey} must be a non-empty string.`);
      }
    }
    if (
      rawProfile.id !== undefined &&
      !isNonEmptyString(rawProfile.id)
    ) {
      throw new TypeError(`${profileLabel} id must be a non-empty string.`);
    }
    if (
      rawProfile.metric !== undefined &&
      rawProfile.metric !== "volume" &&
      rawProfile.metric !== "delta" &&
      rawProfile.metric !== "value"
    ) {
      throw new TypeError(`${profileLabel} metric must be volume, delta, or value.`);
    }
    return {
      ...(rawProfile.id === undefined ? {} : { id: rawProfile.id }),
      bins,
      placement,
      ...(rawProfile.metric === undefined
        ? {}
        : { metric: rawProfile.metric }),
      ...(rawProfile.color === undefined ? {} : { color: rawProfile.color }),
      ...(rawProfile.positiveColor === undefined
        ? {}
        : { positiveColor: rawProfile.positiveColor }),
      ...(rawProfile.negativeColor === undefined
        ? {}
        : { negativeColor: rawProfile.negativeColor }),
    } as ProfileInstance;
  });
}

function resolveAlignedData(
  value: unknown,
  output: Record<string, unknown>,
  timelineLength: number,
  label: string,
): ScalarValue[] {
  if (!isRecord(value)) {
    throw new TypeError(`${label} must be a series reference or inline values object.`);
  }
  assertOnlyKeys(value, ["source", "values"], label);
  const hasSource = value.source !== undefined;
  const hasValues = value.values !== undefined;
  if (hasSource === hasValues) {
    throw new TypeError(`${label} must provide exactly one of source or values.`);
  }
  if (hasSource) {
    if (!isNonEmptyString(value.source) || !Object.hasOwn(output, value.source)) {
      throw new TypeError(
        `${label} references missing output series '${String(value.source)}'.`,
      );
    }
    return [...(output[value.source] as ScalarValue[])];
  }
  if (!Array.isArray(value.values) || value.values.length !== timelineLength) {
    throw new RangeError(`${label} inline values must match timeline length ${timelineLength}.`);
  }
  return value.values.map((item, index) => {
    if (item !== null && !isFiniteNumber(item)) {
      throw new TypeError(`${label} has an invalid value at index ${index}.`);
    }
    return item;
  });
}

function validateV2Options(
  value: unknown,
  label: string,
  allowedKeys: ReadonlySet<string>,
  family: "primitive" | "band" | "reference" | "profile",
): Record<string, unknown> {
  const options = value === undefined ? {} : value;
  if (!isRecord(options)) {
    throw new TypeError(`${label} options must be an object.`);
  }
  assertOnlyKeys(options, [...allowedKeys], `${label} options`);
  for (const key of ["color", "priceTagColor", "negativeColor", "positiveColor"]) {
    if (options[key] !== undefined && !isNonEmptyString(options[key])) {
      throw new TypeError(`${label} option '${key}' must be a non-empty string.`);
    }
  }
  if (
    options.layer !== undefined &&
    options.layer !== "background" &&
    options.layer !== "foreground"
  ) {
    throw new TypeError(`${label} layer must be background or foreground.`);
  }
  if (options.lineWidth !== undefined) {
    optionalBoundedNumber(options.lineWidth, 0.5, 8, `${label} lineWidth`);
  }
  if (options.baseValue !== undefined && !isFiniteNumber(options.baseValue)) {
    throw new TypeError(`${label} baseValue must be finite.`);
  }
  if (
    options.fillOpacity !== undefined ||
    (family === "profile" && options.opacity !== undefined)
  ) {
    const key = options.fillOpacity === undefined ? "opacity" : "fillOpacity";
    optionalBoundedNumber(options[key], 0, 1, `${label} ${key}`);
  }
  if (options.maxWidth !== undefined) {
    if (
      !isFiniteNumber(options.maxWidth) ||
      options.maxWidth <= 0 ||
      options.maxWidth > 1_000
    ) {
      throw new TypeError(`${label} maxWidth must be greater than 0 and at most 1000.`);
    }
  }
  if (
    options.lineStyle !== undefined &&
    options.lineStyle !== "solid" &&
    options.lineStyle !== "dashed" &&
    options.lineStyle !== "dotted"
  ) {
    throw new TypeError(`${label} lineStyle must be solid, dashed, or dotted.`);
  }
  if (options.axisLabel !== undefined && typeof options.axisLabel !== "boolean") {
    throw new TypeError(`${label} axisLabel must be a boolean.`);
  }
  return { ...options };
}

function alignedTimestamp(
  value: unknown,
  label: string,
  timelineIndexes: ReadonlyMap<number, number>,
): { readonly index: number; readonly time: number } {
  const time = timestampToChartSeconds(value, `${label} time`);
  const index = timelineIndexes.get(time);
  if (index === undefined) {
    throw new TypeError(`${label} is not aligned with the OHLCV timeline.`);
  }
  return { index, time };
}

function timestampToChartSeconds(value: unknown, label: string): number {
  if (!isFiniteNumber(value) || !Number.isSafeInteger(value)) {
    throw new TypeError(`${label} must be a safe integer Unix-millisecond timestamp.`);
  }
  const seconds = value / MS_PER_SECOND;
  if (!Number.isFinite(seconds)) {
    throw new TypeError(`${label} cannot be represented in Unix seconds.`);
  }
  return seconds;
}

function optionalBoundedNumber(
  value: unknown,
  minimum: number,
  maximum: number,
  label: string,
): number | undefined {
  if (value === undefined) return undefined;
  if (
    !isFiniteNumber(value) ||
    value < minimum ||
    value > maximum
  ) {
    throw new TypeError(`${label} must be between ${minimum} and ${maximum}.`);
  }
  return value;
}

function optionalNonEmptyString(value: unknown, label: string): string | undefined {
  if (value === undefined) return undefined;
  if (!isNonEmptyString(value)) {
    throw new TypeError(`${label} must be a non-empty string.`);
  }
  return value;
}

function assertOnlyKeys(
  value: Record<string, unknown>,
  allowedKeys: readonly string[],
  label: string,
): void {
  const allowed = new Set(allowedKeys);
  const unknownKey = Object.keys(value).find((key) => !allowed.has(key));
  if (unknownKey !== undefined) {
    throw new TypeError(`${label} contains unsupported field '${unknownKey}'.`);
  }
}
