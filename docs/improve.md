# Visual Contract v2

## Goal

Give generated indicators access to the useful range of Open Charts primitives while
keeping indicator calculations independent of chart construction. Indicator modules
describe their visuals; the compiler validates those descriptions and builds the
`ChartDocument`.

The legacy `run(context)` contract already has access to the public `ChartBuilder` API.
The limitation addressed here is specifically the generated-indicator visual contract,
which currently supports only `circles`, `line`, and `fill`.

## Calculation contract

Keep the calculation exports unchanged:

- `IndicatorInputSchema`
- `IndicatorOptionsSchema`
- `calculate(input, options?)`

`calculate` returns a plain object of named, aligned output arrays. Each value must be a
finite number or `null`. The compiler continues to own the OHLCV input and the calculation
contract must not import or assemble Open Charts primitives.

## Versioned visual contract

`buildVisuals(input, output, options?)` returns a serializable object with an explicit
version. The root shape is:

```ts
{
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
  ],
}
```

The root `version: 2` avoids confusing new specs with the legacy array format. Reject
unknown root, visual, options, and command fields rather than silently accepting
unsupported or executable properties.

Each visual has `id`, `title`, `chartId`, and a primitive `type`. `drawOrder` is optional
and defaults to `0`; visuals are inserted by ascending `drawOrder`, preserving their
returned-array order for ties. IDs must be unique within a chart; the `price` chart
reserves `ohlc`.

### Data representation

- `line`, `step`, `dots`, `area`, `histogram`, and `custom` use
  `data: { source: "outputProperty" }` to reference a calculated series.
- A visual that needs derived values may instead use
  `data: { values: [...] }`. Inline values must have exactly the input timeline length
  and contain only finite numbers or `null`.
- `band` uses `upper` and `lower`, each expressed as a `source` reference or inline
  `values`.
- A source must name an existing property of the calculated output. Referenced and
  inline arrays are validated for length and values before adaptation.

### Supported primitives

The v2 union covers these Open Charts methods:

- Scalar series: `line`, `step`, `dots`, `area`, and `histogram`.
- Ranges: `band`.
- References: `priceLine` with a finite `price`; `timeLine` with a `time`.
- Precomputed distributions: `profile` with bins and `edge` or `range` placement.
- Custom drawings: `custom` with declarative `line`, `rectangle`, and `timeRange`
  commands.

Candles and bars remain reserved for the compiler-owned OHLCV input. Each Open Charts
primitive's supported style options are carried in its `options` object:

- Scalar and custom primitives: `color`, `layer`, `lineWidth`, `priceTagColor`,
  `baseValue`, and `negativeColor`.
- Bands: `color`, `layer`, and `fillOpacity`.
- Profiles: `color`, `positiveColor`, `negativeColor`, `layer`, `maxWidth`, and `opacity`.
- Reference lines: `color`, `layer`, `lineWidth`, and `lineStyle`; `priceLine` also
  accepts `axisLabel`.
- Custom command options follow the public custom primitive: line color/width/extension,
  rectangle color/fill opacity/line width, and time-range color/opacity.

The visual `title` becomes the Open Charts series label. IDs and labels are passed by the
compiler, not duplicated in `options`.

Scalar and custom visuals may also describe `visual` effects: per-point colors and
marker/label annotations. The compiler translates these and custom commands into
deterministic callbacks. Generated modules must not return or pass executable callbacks.

## Chart groups and timelines

`chartGroups` declares chart IDs and titles in stable output order. The first group must
be `price`; the compiler adds the OHLC candles there. Additional groups create separate
charts with independent scales, not arbitrary panes. Every visual names a declared
`chartId`. The compiler supplies the full input timeline to additional charts; each
series therefore remains aligned to the same input bars.

Indicator input `T` and every timestamp in visual specs are Unix milliseconds. This
includes scalar visual effects, `timeLine`, profile range placements, and custom drawing
commands. The compiler validates integer millisecond timestamps, checks exact timeline
alignment where required, and converts timestamps to Open Charts Unix seconds. Range
bounds and reference times are converted even when they do not have to match a bar.

## Compiler behavior

The adapter:

1. Distinguishes the versioned v2 object from the legacy visual array.
2. Validates chart groups, discriminated primitive variants, allowed fields, options,
   references, aligned values, and timestamp units.
3. Creates the chart groups in declared order, adding OHLC candles only to `price`.
4. Inserts each chart's visuals in stable `drawOrder` order and routes them to the
   corresponding public `ChartBuilder` method.
5. Converts declarative annotations and custom commands into deterministic callbacks
   before building the serializable `ChartDocument`.

The generated entry point remains independent of `ChartGenerator`; chart assembly and
the Open Charts adapter belong to the compiler.

## Compatibility and migration

Continue accepting the existing `circles`/`line`/`fill` visual array during migration.
The v2 object is unambiguous because it has `version: 2`; keep the legacy `run(context)`
contract for existing consumers. New `specBuilder` output should always use v2.

Remove compatibility paths only in a separately announced breaking change.

## Prompt, examples, and tests

Keep `src/subagents/spec_builder/prompt.md` and `compiler/examples.ts` aligned with this
contract, including chart grouping, source references, inline values, timestamp units,
primitive-specific options, custom commands, and the prohibition on generated callbacks.

Compiler tests should cover:

- Every supported v2 primitive and its serialized output, including each custom command.
- Series references, inline values, chart-group ordering, independent chart timelines,
  and timestamp conversion for every timestamp-bearing field.
- Invalid primitive options, unknown kinds/fields, missing references, duplicate IDs,
  misaligned arrays, and non-finite values.
- Legacy visual-array and `run(context)` compatibility.

The workflow's post-generation compiler validation should execute `buildVisuals` and
validate v2 against sample OHLCV data. This is structural and runtime validation; it does
not replace running the generated `index.test.ts` suite.
