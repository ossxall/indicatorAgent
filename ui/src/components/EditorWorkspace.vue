<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import type { ChartDocument } from 'open-charts/generator'
import MonacoEditor from './MonacoEditor.vue'
import PreviewPane from './PreviewPane.vue'

interface ContractResponse {
  source: string
}

type CompileResponse =
  | { ok: true; document: ChartDocument }
  | { ok: false; errors: string[] }

const source = ref('')
const document = ref<ChartDocument | null>(null)
const isCompiling = ref(false)
const status = ref('Loading contract…')
const errors = ref<string[]>([])

const canCompile = computed(() => source.value.trim().length > 0)

onMounted(async () => {
  try {
    const response = await fetch('/api/contract')
    if (!response.ok) throw new Error(`Compiler returned HTTP ${response.status}.`)
    const result = (await response.json()) as ContractResponse
    source.value = result.source
    status.value = 'Ready to compile.'
  } catch (error) {
    status.value = 'Could not load the sample contract.'
    errors.value = [errorMessage(error)]
  }
})

async function compile(): Promise<void> {
  if (!canCompile.value || isCompiling.value) return

  isCompiling.value = true
  status.value = 'Compiling contract…'
  errors.value = []

  try {
    const response = await fetch('/api/compile', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ source: source.value }),
    })
    const result = (await response.json()) as CompileResponse | { error: string }

    if (!response.ok) {
      const message = 'error' in result ? result.error : `Compiler returned HTTP ${response.status}.`
      throw new Error(message)
    }
    if (!('ok' in result)) throw new Error('Compiler returned an invalid response.')
    if (!result.ok) {
      errors.value = result.errors
      status.value = 'Compilation failed.'
      return
    }

    document.value = result.document
    status.value = 'Compiled successfully.'
  } catch (error) {
    status.value = 'Could not compile the contract.'
    errors.value = [errorMessage(error)]
  } finally {
    isCompiling.value = false
  }
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}
</script>

<template>
  <section class="workspace" aria-label="Code workspace">
    <MonacoEditor
      v-model="source"
      :is-compiling="isCompiling"
      :can-compile="canCompile"
      :status="status"
      :errors="errors"
      @compile="compile"
    />
    <PreviewPane
      :document="document"
      @generated-source="source = $event"
    />
  </section>
</template>

<style scoped>
.workspace {
  display: grid;
  width: 100%;
  height: 100dvh;
  min-height: 0;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  overflow: hidden;
  border: 1px solid var(--border-subtle);
  border-radius: 0;
  background: var(--workspace-background);
  box-shadow:
    0 24px 60px rgb(0 0 0 / 24%),
    0 2px 8px rgb(0 0 0 / 16%);
}

@media (max-width: 760px) {
  .workspace {
    height: auto;
    min-height: 0;
    grid-template-columns: minmax(0, 1fr);
  }
}
</style>
