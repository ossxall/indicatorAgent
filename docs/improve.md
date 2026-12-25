# Visual Contract Improvements

## Goal

Give generated indicators access to the useful range of Open Charts primitives while
keeping indicator calculations independent of chart construction. The indicator module
should describe its visuals; the compiler should validate those descriptions and build
the `ChartDocument`.

## Current limitation

The current visual contract supports only `circles`, `line`, and `fill`, and places all
visuals on the price overlay. It describes explicit points and polygons rather than
exposing the broader public `ChartBuilder` primitive API. As a result, `specBuilder` can
read the Open Charts skill but cannot request many of the documented primitives.

## Proposed design

Keep the calculation contract unchanged:

- `IndicatorInputSchema`
- `IndicatorOptionsSchema`
- `calculate(input, options?)`

Expand `buildVisuals(input, output, options?)` to return a serializable, discriminated
union of primitive specifications. Prefer references to calculated output series over
duplicating their values. Allow inline aligned values when a visual genuinely needs
derived data.

The v2 contract should cover these primitive families:

- Scalar series: `line`, `step`, `dots`, `area`, and `histogram`.
- Ranges: `band`.
- References: `priceLine` and `timeLine`.
- Precomputed distributions: `profile`.
- Custom visuals: serialized commands supported by the public custom primitive, such
  as lines, rectangles, and time ranges.

Do not pass executable drawing callbacks from generated modules. The compiler should
translate declarative custom commands into deterministic Open Charts callbacks.

## Chart grouping and timelines

Each visual specification should identify its chart group. Use the existing price chart
for overlays; use a separate chart ID when a primitive needs an independent scale.
Open Charts models independent scales as separate charts, not as panes, so the contract
should not imply that arbitrary panes are available.

The compiler should continue to own the OHLC price series by default. Candles and bars
can remain reserved for that input unless a future use case requires indicators to add
their own OHLC series.

Keep the timestamp boundary explicit: indicator input and visual points use Unix
milliseconds; Open Charts timelines use Unix seconds. Convert and validate timestamps
in the compiler adapter.

## Compiler changes

Update the visual validator and adapter to:

1. Validate each discriminated-union variant and its primitive-specific options.
2. Resolve referenced output series and verify their lengths and values.
3. Enforce unique chart and series IDs, timeline alignment, finite coordinates, and
   valid primitive options.
4. Route each valid specification to the corresponding public `ChartBuilder` method.
5. Create separate charts for distinct chart groups while preserving stable ordering.

The generated entry point should remain independent of `ChartGenerator`; chart assembly
belongs to the compiler.

## Compatibility and migration

Keep the existing `circles`/`line`/`fill` visual format working during migration. The
compiler can accept both the current format and v2, while the `specBuilder` prompt moves
to v2. Retain the legacy `run(context)` contract until existing consumers have migrated.
Remove compatibility paths only in a separately announced breaking change.

## Prompt, examples, and tests

Update `src/subagents/spec_builder/prompt.md` and `compiler/examples.ts` to document the
v2 primitive union, chart grouping, series references, timeline units, and the rule
against generated callbacks.

Add compiler tests for:

- Every supported primitive and its serialized output.
- Series references, separate chart groups, and timestamp conversion.
- Invalid primitive options, unknown primitive kinds, missing series references,
  duplicate IDs, misaligned series, and non-finite values.
- Existing visual-contract and `run(context)` compatibility.

The workflow's post-generation compiler validation should validate the v2 contract
against sample OHLCV data. This check is structural and runtime validation; it does not
replace running the generated `index.test.ts` suite.
