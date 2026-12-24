# Curated Technical Indicator Catalog

This file is the source of truth for the local indicator lookup tool. Keep entries
concise and cite the source for each formula or conventional default. Defaults
must be described as conventional, not universal, when platforms differ.

## Relative Strength Index

- Aliases: `RSI`; `Relative Strength Index`
- Category: Momentum oscillator
- Definition: Measures the magnitude of recent gains relative to recent losses.
- Formula: RSI = 100 - 100 / (1 + RS), where RS is average gain divided by average loss.
- Standard defaults: `period=14`; `source=close`; use Wilder's smoothed average for gains and losses. The common 30/70 reference levels are visualization guides, not part of the RSI calculation.
- Reference: J. Welles Wilder Jr., _New Concepts in Technical Trading Systems_ (1978).
