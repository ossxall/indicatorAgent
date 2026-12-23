# Recommended Spec: ChartGenerator Visual Contracts

**Status:** Proposal  
**Scope:** Teach `indicatorAgent` to generate and validate `open-charts` visual
contracts, using `ChartGenerator` and its primitives.

## 1. Goal

Every successfully generated indicator must have an executable visual-contract
entry point:

```ts
export function run({ ohlcvData, ChartGenerator }) {
  // Calculate the requested indicator and describe its chart with primitives.
  const chart = new ChartGenerator();
  // Add one or more charts and series.
  return chart.build();
}
```

The return value must be a serializable `ChartDocument` (`schemaVersion: 1`),
not HTML, Canvas instructions, or a frontend-specific chart configuration.
The generated contract describes the indicator and its visualization; the
`open-charts` renderer remains responsible for drawing and interaction.

For compatibility, the generated module should retain a pure `calculate(...)`
export for calculation tests and existing consumers. `run(...)` should use that
validated calculation implementation rather than reimplementing its formula.
The runtime supplies `ohlcvData` and `ChartGenerator`; generated source must not
statically import either dependency.

## 2. Current Repository Baseline

- `open-charts/src/generator/core/ChartGenerator.ts` defines
  `ChartGenerator`, `ChartBuilder`, supported primitives, and snapshot creation.
- `open-charts/src/generator/index.ts` is the public export list for generator
  types and classes.
- `compiler/core/compiler.ts` already executes `run({ ohlcvData,
  ChartGenerator })`, rejects static imports, and validates the returned
  `ChartDocument`.
- `compiler/index.ts` and `compiler/examples.ts` contain working visual-contract
  examples, including candles, lines, histograms, callbacks, colors, and markers.
- The main agent pipeline currently generates a single-series `calculate(...)`
  module. Its `visualBuilder` selects a style and creates a preview using
  `createIndicatorSeries`; it does not generate a `ChartGenerator` contract.
- `src/memory/precharged` currently indexes `.ts` files only. Retrieved
  knowledge is supplied to `specBuilder`, not `visualBuilder`, and is explicitly
  treated as an untrusted reference. A Markdown spec alone will therefore not
  make the agent generate this contract.

## 3. Required Generated Module

The accepted indicator module must:

1. Keep calculation pure, deterministic, and independently testable.
2. Export `run({ ohlcvData, ChartGenerator })`.
3. Use the injected `ChartGenerator` to create one or more charts and add
   appropriate primitives.
4. Return `chart.build()` (or the equivalent generator's `build()` result).
5. Contain no static imports, DOM access, Canvas access, network calls, file
   access, or renderer-specific code.
6. Use stable, non-empty, unique chart and series IDs.
7. Honor the indicator specification and resolved user visualization
   preferences. Do not invent outputs, reference levels, bounds, or semantics.

`run` uses parameter defaults from the resolved indicator specification. If
runtime-configurable parameters are added later, extend the runtime context
through a versioned contract rather than relying on ambient state.

## 4. Data and Timeline Rules

- `ohlcvData` is a readonly sequence of `{ time, open, high, low, close,
  volume }` bars.
- `bar.time` and chart timelines use finite, strictly increasing Unix seconds.
- When passing a time input (`T`) to the existing calculation API, convert chart
  seconds to Unix milliseconds if that API's contract requires milliseconds.
- Scalar series must align exactly with the chart timeline. Every line, step,
  dots, area, or histogram series must have the same number of values as times.
- Represent warm-up or unavailable values as `null`. Do not rely on `NaN` or
  infinities as visual values; normalize non-finite calculation results to
  `null` before plotting.
- For scalar-only charts, provide an explicit timeline:
  `createChart({ id, title, timeline })`.
- For price overlays, put candles and related price-scale primitives on the same
  chart. Put oscillators or other unrelated ranges in separate charts/panels.

`ChartGenerator` validates timelines, IDs, alignment, and serializable values
when building snapshots. Contracts must treat these validations as required
behavior, not bypass them.

## 5. Primitive Selection

Use the simplest primitive that represents the data:

| Data or intent | Primitive |
| --- | --- |
| OHLC price history | `candles(ohlcvData, options)` |
| Continuous scalar output | `line(values, options)` |
| Stepwise output | `step(values, options)` |
| Sparse events | `dots(values, options)` |
| Continuous filled output | `area(values, options)` |
| Difference or zero-centered output | `histogram(values, options)` |
| Upper/lower envelope | `band(upper, lower, options)` |
| Horizontal price level | `priceLine(price, options)` |
| Vertical event time | `timeLine(time, options)` |
| Specialized profile data | `profile(profiles, options)` |
| Drawing not covered by built-ins | `custom(values, options, draw)` |

`bars(...)` means OHLC bars; it is not the scalar histogram primitive. Prefer
`histogram(...)` for MACD histograms, deltas, and values around a baseline.

Primitive options should include readable `id`, `label`, and appropriate
`color`; use `negativeColor` or `baseValue` for histograms when relevant. Avoid
adding redundant primitives or decorative elements that do not clarify the
indicator.

## 6. Visual Callbacks and Annotations

Built-in primitives that accept a third visual-callback argument can use it for
per-point colors and annotations:

```ts
panel.histogram(values, {
  id: "histogram",
  label: "Histogram",
  color: "#26a69a",
  negativeColor: "#ef5350",
}, (ctx) => {
  for (let index = 1; index < ctx.data.length; index += 1) {
    const current = ctx.data[index];
    const previous = ctx.data[index - 1];
    const time = ctx.times[index];
    if (current === null || previous === null || time === undefined) continue;

    if (current > previous) ctx.colorAt(time, "#26a69a");

    if (previous <= 0 && current > 0) {
      ctx.marker({
        time,
        value: 0,
        shape: "diamond",
        color: "#26a69a",
        label: "Zero",
      });
    }
  }
});
```

Callback rules:

- `ctx.data` and `ctx.times` are aligned readonly arrays.
- `colorAt` takes a chart timestamp, not an array index.
- Markers and labels use chart-time/value coordinates, never pixel coordinates.
- Only use finite annotation values and timestamps from the chart timeline.
- Callbacks run during `build()`: keep them deterministic and free of side
  effects.
- Do not access Canvas, the DOM, or renderer internals.
- Use `custom(...)` only when built-in primitives and visual callbacks cannot
  express the requested visual. Its draw context emits serializable
  time/value-based commands, not direct drawing operations.

## 7. Single- and Multi-Series Indicators

The current calculation contract returns one `(number | null)[]`. Preserve that
behavior for ordinary single-output indicators.

Indicators that inherently produce multiple related outputs (for example,
MACD line, signal line, and histogram) must not silently omit essential outputs
or pretend the first output is the complete indicator. Extend the structured
indicator contract to describe named output series, each with:

- a unique output name;
- its formula and alignment/warm-up behavior;
- its intended primitive and relevant style guidance;
- any mathematically meaningful baseline or reference levels.

The calculation test harness must validate the length and finite-or-null
invariant for every named output. The visual contract must plot all required
outputs, with shared timeline alignment. Keep the existing single-array output
as a backwards-compatible case during migration.

## 8. Recommended Agent Pipeline Changes

1. **Keep `specIndicator` responsible for mathematical intent.** Extend its
   schema to describe multiple named outputs when required; do not put visual
   styling into the calculation formula.
2. **Keep `specBuilder` responsible for calculation correctness.** Continue
   validating the pure calculation module and its property tests.
3. **Add a visual-contract generation stage** after calculation validation. It
   should produce the `run(...)` export using the validated calculation and the
   resolved visual specification.
4. **Use `ChartGenerator` as the source of truth.** Generate a `ChartDocument`
   and pass it through `compiler/core/compiler.ts` (or a shared equivalent
   validator). Do not build a parallel JSON format.
5. **Replace or adapt the current scalar-only preview path** so the UI consumes
   the generated `ChartDocument` through `open-charts`. Keep HTML preview only
   as an optional compatibility/fallback path.
6. **Make the API knowledge available to the visual-contract stage.** Curate
   relevant TypeScript examples in `src/memory/precharged/open_charts/` or add
   direct source/type extraction. Update prompts so retrieved API references
   can guide visual-contract generation while remaining untrusted data.
7. **Version the generated artifact/contract** if its persisted format changes;
   preserve existing saved indicators and chats during migration.

Do not merely add this Markdown file and expect retrieval to work: current
precharged indexing ignores Markdown, and the current `visualBuilder` prompt
only accepts a small style JSON object.

## 9. Validation and Acceptance Criteria

An indicator is accepted only when all of the following pass:

1. The calculation module compiles and its existing property tests pass.
2. The visual module exports `run({ ohlcvData, ChartGenerator })` and executes
   against representative OHLCV data.
3. The returned document has `schemaVersion: 1`, at least one chart, and at
   least one meaningful series.
4. All chart and series IDs are unique and non-empty.
5. Every plotted series is aligned to its timeline; timelines are finite and
   strictly increasing.
6. Warm-up and unavailable values serialize as `null`; the document is
   JSON-serializable.
7. Each requested output is represented, including multiple outputs where the
   indicator requires them.
8. A 5,000-bar deterministic OHLCV fixture produces a valid document without
   runtime errors.
9. Visualization preferences affect presentation only and do not alter the
   calculation contract.

## 10. Repository References

- Generator implementation: `open-charts/src/generator/core/ChartGenerator.ts`
- Public generator exports: `open-charts/src/generator/index.ts`
- Primitive visual context: `open-charts/src/generator/primitives/shared/types.ts`
- Primitive callback guidance: `compiler/CustomDrawContext.md`
- Existing `run(...)` contract example: `compiler/index.ts`
- Multi-primitive example: `compiler/examples.ts`
- Contract execution and document validation: `compiler/core/compiler.ts`
- Current calculation contract and single-output limitation:
  `src/subagents/spec_indicator/mod.rs`
- Current scalar-only visualization stage:
  `src/subagents/visual_builder/mod.rs`
- Current precharged knowledge retrieval:
  `src/subagents/memory_admin/mod.rs`
