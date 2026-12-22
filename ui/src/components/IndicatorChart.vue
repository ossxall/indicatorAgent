<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue'
import type { VisualizationInstructions } from '@/types/visualization'

interface IndicatorPoint {
  time: number
  value: number | null
}

interface IndicatorModule {
  calculate: (
    input: Record<string, number[]>,
    options: Record<string, number>,
  ) => Array<number | null>
}

interface ChartInstance {
  api: {
    applyOptions: (options: Record<string, unknown>) => void
    addSeries: (definition: unknown) => { setData: (data: IndicatorPoint[]) => void }
    destroy: () => void
  }
}

interface OpenChartsModule {
  createChart: (element: HTMLElement) => ChartInstance
  createIndicatorSeries: (options: {
    id: string
    label: string
    color: string
    visual: VisualizationInstructions['visual']
  }) => unknown
}

const props = defineProps<{
  instructions: VisualizationInstructions
  previewUrl: string
}>()

const chartElement = ref<HTMLElement | null>(null)
const statusMessage = ref('Preparing indicator data…')
const errorMessage = ref('')
let chart: ChartInstance | undefined
let isDisposed = false

function createSyntheticInputs(
  instructions: VisualizationInstructions,
): { times: number[]; input: Record<string, number[]> } {
  const numericDefaults = instructions.parameters
    .map((parameter) => parameter.default)
    .filter((value) => Number.isFinite(value))
  const warmupHint = Math.max(0, ...numericDefaults)
  const sampleCount = Math.max(
    instructions.chart.minimumSamples,
    Math.min(
      instructions.chart.maximumSamples,
      Math.ceil(warmupHint * 3 + 100),
    ),
  )
  const times = Array.from(
    { length: sampleCount },
    (_, index) =>
      instructions.chart.startTimeUnixSeconds +
      index * instructions.chart.intervalSeconds,
  )
  const close = times.map(
    (_, index) =>
      100 + index * 0.035 + 2.4 * Math.sin(index / 17) + 0.9 * Math.sin(index / 5),
  )
  const open = close.map((value, index) =>
    index === 0 ? value - 0.15 : close[index - 1]! + 0.15 * Math.sin(index / 3),
  )
  const high = close.map((value, index) =>
    Math.max(value, open[index]!) + 0.25 + Math.abs(Math.sin(index / 7)) * 0.55,
  )
  const low = close.map((value, index) =>
    Math.min(value, open[index]!) - 0.25 - Math.abs(Math.cos(index / 9)) * 0.55,
  )
  const volume = times.map(
    (_, index) => 500 + 250 * (1 + Math.sin(index / 11)) + (index % 13) * 7,
  )
  const inputTimes = times.map((time) => time * 1000)
  const availableInputs: Record<string, number[]> = {
    O: open,
    H: high,
    L: low,
    C: close,
    V: volume,
    T: inputTimes,
  }
  const input = Object.fromEntries(
    instructions.inputs.map((field) => [field, availableInputs[field]!]),
  )

  return { times, input }
}

async function renderIndicator() {
  try {
    if (!/^[a-z0-9_]+\.js$/.test(props.instructions.indicatorModule)) {
      throw new Error('The visualization instructions contain an invalid indicator module.')
    }

    const indicatorUrl = new URL(
      `${props.previewUrl}/${props.instructions.indicatorModule}`,
      window.location.origin,
    ).href
    const chartModulePath = '/open-charts/dist/index.js'
    const [indicatorModule, openCharts] = await Promise.all([
      import(/* @vite-ignore */ indicatorUrl) as Promise<IndicatorModule>,
      import(/* @vite-ignore */ chartModulePath) as Promise<OpenChartsModule>,
    ])
    if (isDisposed || !chartElement.value) return

    const { times, input } = createSyntheticInputs(props.instructions)
    const options = Object.fromEntries(
      props.instructions.parameters.map((parameter) => [
        parameter.name,
        parameter.default,
      ]),
    )
    const output = indicatorModule.calculate(input, options)
    if (!Array.isArray(output) || output.length !== times.length) {
      throw new Error('The indicator output is not aligned with its input data.')
    }

    chart = openCharts.createChart(chartElement.value)
    chart.api.applyOptions({
      legend: `${props.instructions.name} · ${props.instructions.outputName}`,
      watermark: props.instructions.name,
      showWatermark: true,
    })
    const series = chart.api.addSeries(
      openCharts.createIndicatorSeries({
        id: 'generated-indicator',
        label: props.instructions.outputName || props.instructions.name,
        color: props.instructions.visual.color,
        visual: props.instructions.visual,
      }),
    )
    series.setData(
      output.map((value, index) => ({
        time: times[index]!,
        value: typeof value === 'number' && Number.isFinite(value) ? value : null,
      })),
    )

    const populated = output.filter(
      (value) => typeof value === 'number' && Number.isFinite(value),
    ).length
    statusMessage.value =
      populated === 0
        ? 'The synthetic sample did not produce any finite indicator values.'
        : `${populated} values calculated from ${output.length} samples.`
  } catch (error) {
    if (isDisposed) return
    errorMessage.value =
      error instanceof Error ? error.message : 'The indicator chart could not be rendered.'
    statusMessage.value = 'The indicator could not be visualized.'
  }
}

onMounted(() => {
  void renderIndicator()
})

onBeforeUnmount(() => {
  isDisposed = true
  chart?.api.destroy()
})
</script>

<template>
  <div class="overflow-hidden rounded-2xl border border-[#252d40] bg-[#0b0f14]">
    <div class="border-b border-[#252d40] px-4 py-3">
      <h2 class="text-sm font-semibold text-[#e2e8f0]">{{ instructions.name }}</h2>
      <p class="mt-1 text-xs leading-5 text-[#929db2]">{{ instructions.summary }}</p>
      <p class="mt-2 text-[11px] text-[#7dd3fc]" role="status">{{ statusMessage }}</p>
    </div>
    <div
      ref="chartElement"
      class="h-[340px] min-h-[260px] w-full"
      role="img"
      :aria-label="`${instructions.name} indicator chart`"
    />
    <p
      v-if="errorMessage"
      class="border-t border-[#252d40] px-4 py-3 text-xs text-[#fca5a5]"
      role="alert"
    >
      {{ errorMessage }}
    </p>
  </div>
</template>
