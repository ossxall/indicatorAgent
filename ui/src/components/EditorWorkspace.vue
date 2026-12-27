<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import type { ChartDocument } from 'open-charts/generator'
import MonacoEditor from './MonacoEditor.vue'
import PreviewPane from './PreviewPane.vue'

const SOURCE_STORAGE_KEY = 'indicator-agent:editor-source:v1'

type CompileResponse =
  | { ok: true; document: ChartDocument }
  | { ok: false; errors: string[] }

type SaveState = 'empty' | 'saved' | 'unsaved' | 'saving' | 'error'

const source = ref('')
const quickEditApply = ref<{ source: string; id: number } | null>(null)
const document = ref<ChartDocument | null>(null)
const isCompiling = ref(false)
const status = ref('Checking for locally saved code…')
const errors = ref<string[]>([])
const saveState = ref<SaveState>('empty')

const canCompile = computed(() => source.value.trim().length > 0)
let savedSource: string | null = null
let saveTimeout: ReturnType<typeof setTimeout> | undefined
let quickEditApplyId = 0

onMounted(() => {
  window.addEventListener('beforeunload', flushPendingSave)

  try {
    const storedSource = localStorage.getItem(SOURCE_STORAGE_KEY)
    if (storedSource !== null) {
      source.value = storedSource
      savedSource = storedSource
      status.value = 'Restored code saved in this browser.'
      return
    }

    status.value = 'No saved code found. Write code or generate it with the assistant.'
    saveState.value = 'empty'
  } catch (error) {
    saveState.value = 'error'
    status.value = 'Could not access locally saved code.'
    console.warn('Could not restore editor source from local storage.', error)
  }
})

watch(source, (value) => {
  if (value === savedSource) return

  saveState.value = 'unsaved'
  if (saveTimeout) clearTimeout(saveTimeout)
  saveTimeout = setTimeout(() => persistSource(value), 500)
})

onBeforeUnmount(() => {
  window.removeEventListener('beforeunload', flushPendingSave)
  flushPendingSave()
})

function saveSource(): void {
  if (saveTimeout) clearTimeout(saveTimeout)
  saveTimeout = undefined
  persistSource(source.value)
}

function persistSource(value: string): void {
  saveState.value = 'saving'

  try {
    localStorage.setItem(SOURCE_STORAGE_KEY, value)
    savedSource = value
    saveState.value = 'saved'
  } catch (error) {
    saveState.value = 'error'
    console.warn('Could not save editor source to local storage.', error)
  }
}

function flushPendingSave(): void {
  if (saveTimeout) clearTimeout(saveTimeout)
  saveTimeout = undefined

  if (source.value !== savedSource && !(savedSource === null && source.value === '')) {
    persistSource(source.value)
  }
}

function importSource(importedSource: string): void {
  source.value = importedSource
  status.value = 'Imported contract into the editor. The original file was not changed.'
  errors.value = []
}

function downloadSource(): void {
  downloadTypeScript(source.value, 'contract.ts')
}

function applyQuickEditSource(editedSource: string): void {
  quickEditApply.value = {
    source: editedSource,
    id: ++quickEditApplyId,
  }
}

function downloadTypeScript(contents: string, fileName: string): void {
  const url = URL.createObjectURL(new Blob([contents], { type: 'text/typescript;charset=utf-8' }))
  const link = window.document.createElement('a')
  link.href = url
  link.download = fileName
  link.click()
  window.setTimeout(() => URL.revokeObjectURL(url), 1000)
}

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
      :quick-edit-apply="quickEditApply"
      :is-compiling="isCompiling"
      :can-compile="canCompile"
      :status="status"
      :errors="errors"
      :save-state="saveState"
      @compile="compile"
      @save="saveSource"
      @import="importSource"
      @download="downloadSource"
    />
    <PreviewPane
      :document="document"
      :source="source"
      @generated-source="source = $event"
      @apply-edit="applyQuickEditSource"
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
