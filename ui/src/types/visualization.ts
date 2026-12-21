export interface VisualizationInstructions {
  schemaVersion: number
  indicatorModule: string
  name: string
  summary: string
  inputs: string[]
  parameters: Array<{ name: string; default: number }>
  outputName: string
  visual: {
    kind: 'line' | 'step' | 'dots' | 'bars' | 'area'
    color: string
    lineWidth: number
  }
  chart: {
    library: 'open-charts'
    seriesType: 'indicator'
    panel: 'independent'
    minimumSamples: number
    maximumSamples: number
    startTimeUnixSeconds: number
    intervalSeconds: number
  }
}
