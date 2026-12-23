import type { OHLCV } from "open-charts";

export type { OHLCV } from "open-charts";

export function createOHLCV(count: number): OHLCV[] {
  if (!Number.isInteger(count) || count < 0) {
    throw new RangeError("count must be a non-negative integer");
  }

  const startTime = 1_704_067_200;
  const bars: OHLCV[] = [];
  let previousClose = 100;
  let randomState = 0x6d2b79f5;

  const random = (): number => {
    randomState ^= randomState << 13;
    randomState ^= randomState >>> 17;
    randomState ^= randomState << 5;
    return (randomState >>> 0) / 0x1_0000_0000;
  };

  const randomOffset = (): number => random() + random() - 1;

  for (let i = 0; i < count; i++) {
    const trend = Math.sin(i / 90) * 0.00015;
    const volatility = 0.0025 + (0.5 + 0.5 * Math.sin(i / 37)) * 0.0025;
    const open = previousClose * Math.exp(randomOffset() * 0.0015);
    const bodyReturn = trend + randomOffset() * volatility;
    const close = open * Math.exp(bodyReturn);
    const high = Math.max(open, close) * Math.exp(0.001 + random() * 0.003);
    const low = Math.min(open, close) * Math.exp(-(0.001 + random() * 0.003));

    bars.push({
      time: startTime + i * 3600,
      open,
      high,
      low,
      close,
      volume: Math.round(100 + random() * 900 + Math.abs(bodyReturn) * 80_000),
    });

    previousClose = close;
  }

  return bars;
}
