# Primitive visual callbacks

Visual callbacks run when `ChartGenerator.build()` builds a snapshot. They can
read a primitive's values and timeline, then add serializable style overrides
and annotations in time/value coordinates. They do not receive a Canvas
context.

The callback is the third argument for built-in primitives and candles. The
custom primitive keeps its existing draw callback; its context also exposes
the visual methods.

## Color a single histogram bar

`colorAt` targets a chart timestamp, not an array index:

```ts
chart2.histogram(macd, options, (ctx) => {
  ctx.colorAt(534, "yellow");
});
```

For line and step primitives, a color override applies to the segment starting
at that timestamp. For dots, areas, histograms, and candles, it applies to the
point or bar at that timestamp.

## Color bars from their values

The callback can inspect the complete read-only input and timeline:

```ts
chart2.histogram(macd, options, (ctx) => {
  for (let index = 1; index < ctx.data.length; index += 1) {
    const current = ctx.data[index];
    const previous = ctx.data[index - 1];
    if (current === null || previous === null) continue;

    if (current > previous) {
      ctx.colorAt(ctx.times[index]!, "yellow");
    }
  }
});
```

## Add a marker or label

Markers and labels use time/value coordinates, so they follow the chart scales
when the user pans or zooms:

```ts
chart2.histogram(macd, options, (ctx) => {
  for (let index = 1; index < ctx.data.length; index += 1) {
    const current = ctx.data[index];
    const previous = ctx.data[index - 1];
    if (current === null || previous === null) continue;

    if (previous <= 0 && current > 0) {
      ctx.marker({
        time: ctx.times[index]!,
        value: 0,
        shape: "diamond",
        color: "#26a69a",
        label: "Bullish",
      });
    }
  }
});
```

Standalone text can be added with `ctx.label({ time, value, text, color })`.
The default marker shape is `"circle"`; supported shapes are `"circle"`,
`"diamond"`, `"arrowUp"`, and `"arrowDown"`.

## Draw a series with its default style

The line inherits `color` and `lineWidth` from the primitive options:

```ts
chart1.custom(
  ema20Output,
  {
    id: "ema200",
    label: "EMA 200",
    color: "white",
    lineWidth: 3,
  },
  (ctx) => {
    ctx.line(
      ctx.data.map((value, index) =>
        value === null ? null : { time: ctx.times[index]!, value },
      ),
    );
  },
);
```

## Add a separately styled horizontal level

Multiple `ctx.line()` calls add multiple lines. Use chart timestamps for the
horizontal line endpoints:

```ts
  (ctx) => {
    const ema = ctx.data.map((value, index) =>
      value === null ? null : { time: ctx.times[index]!, value },
    );
    ctx.line(ema);

    const startIndex = Math.max(0, ctx.times.length - 80);
    const endIndex = ctx.times.length - 1;

    const startTime = ctx.times[startIndex];
    const endTime = ctx.times[endIndex];

    if (startTime !== undefined && endTime !== undefined) {
      ctx.line(
        [
          { time: startTime, value: 100 },
          { time: endTime, value: 100 },
        ],
        { color: "red", lineWidth: 1 },
      );
    }
  },
```

## Highlight values above a threshold

Returning `null` breaks the line at that point. Consecutive qualifying values
are drawn in the override color:

```ts
(ctx) => {
  const aboveThreshold = ctx.data.map((value, index) =>
    value !== null && value >= 150 ? { time: ctx.times[index]!, value } : null,
  );

  ctx.line(aboveThreshold, {
    color: "#26a69a",
    lineWidth: 2,
  });
};
```

## Current limits

- Annotation coordinates are chart `time` and `value`, not pixels.
- Custom drawing commands still emit lines only; markers and labels are separate
  visual annotations.
- `ctx.data` and `ctx.times` are readonly. Keep callbacks deterministic and
  avoid side effects because they run each time a snapshot is built.
- Canvas and DOM access are intentionally unavailable.
