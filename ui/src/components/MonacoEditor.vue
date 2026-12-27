<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import * as monaco from 'monaco-editor/editor/editor.api.js'
import 'monaco-editor/languages/definitions/typescript/register.js'
import EditorWorker from 'monaco-editor/editor/editor.worker.js?worker'
import '../../node_modules/monaco-editor/min/vs/editor/editor.main.css'

const props = defineProps<{
  modelValue: string
  quickEditApply: { source: string; id: number } | null
  isCompiling: boolean
  canCompile: boolean
  status: string
  errors: string[]
  saveState: 'empty' | 'saved' | 'unsaved' | 'saving' | 'error'
}>()

const emit = defineEmits<{
  'update:modelValue': [value: string]
  compile: []
  save: []
  import: [source: string]
  download: []
}>()

const editorElement = ref<HTMLElement | null>(null)
const fileInput = ref<HTMLInputElement | null>(null)
const fileImportError = ref('')
let editor: monaco.editor.IStandaloneCodeEditor | undefined
let contentSubscription: monaco.IDisposable | undefined
let saveAction: monaco.IDisposable | undefined

const saveStatus = {
  empty: 'No saved code',
  saved: 'Saved locally',
  unsaved: 'Unsaved changes',
  saving: 'Saving…',
  error: 'Could not save',
}

async function importFile(event: Event): Promise<void> {
  const input = event.target
  if (!(input instanceof HTMLInputElement)) return

  const file = input.files?.[0]
  input.value = ''
  fileImportError.value = ''
  if (!file) return
  if (!file.name.toLowerCase().endsWith('.ts')) {
    fileImportError.value = 'Choose a .ts file to import.'
    return
  }

  try {
    const contents = await file.arrayBuffer()
    emit('import', new TextDecoder('utf-8', { fatal: true }).decode(contents))
  } catch (error) {
    fileImportError.value =
      error instanceof TypeError
        ? 'The selected file is not valid UTF-8.'
        : error instanceof Error
          ? `Could not read the file: ${error.message}`
          : 'Could not read the file.'
  }
}

self.MonacoEnvironment = {
  getWorker: () => new EditorWorker(),
}

onMounted(() => {
  if (!editorElement.value) return

  monaco.editor.defineTheme('indicator-matte-dark', {
    base: 'vs-dark',
    inherit: true,
    rules: [],
    colors: {
      'editor.background': '#111214',
      'editor.foreground': '#e7e8ea',
      'editorCursor.foreground': '#d4d6da',
      'editor.lineHighlightBackground': '#191b1f',
      'editor.selectionBackground': '#3a3d43',
      'editor.inactiveSelectionBackground': '#2b2e33',
      'editorLineNumber.foreground': '#777b82',
      'editorLineNumber.activeForeground': '#d0d2d6',
      'editorGutter.background': '#111214',
      'editorIndentGuide.background1': '#2b2e33',
      'editorIndentGuide.activeBackground1': '#555a62',
      'editorWidget.background': '#17191d',
      'editorWidget.border': '#2b2e33',
      'scrollbarSlider.background': '#666a7266',
      'scrollbarSlider.hoverBackground': '#858a9366',
      'scrollbarSlider.activeBackground': '#a0a5ae66',
    },
  })

  editor = monaco.editor.create(editorElement.value, {
    value: props.modelValue,
    language: 'typescript',
    theme: 'indicator-matte-dark',
    automaticLayout: true,
    minimap: { enabled: false },
    fontSize: 14,
    lineHeight: 22,
    padding: { top: 18 },
    scrollBeyondLastLine: false,
    roundedSelection: false,
  })

  contentSubscription = editor.onDidChangeModelContent(() => {
    emit('update:modelValue', editor?.getValue() ?? '')
  })

  saveAction = editor.addAction({
    id: 'indicator-agent.save-source',
    label: 'Save code locally',
    keybindings: [monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyS],
    run: () => emit('save'),
  })
})

watch(
  () => props.modelValue,
  (value) => {
    if (editor && editor.getValue() !== value) editor.setValue(value)
  },
)

watch(
  () => props.quickEditApply,
  (request) => {
    if (!editor || !request || editor.getValue() === request.source) return
    const model = editor.getModel()
    if (!model) return

    editor.pushUndoStop()
    editor.executeEdits('indicator-agent-quick-edit', [
      {
        range: model.getFullModelRange(),
        text: request.source,
        forceMoveMarkers: true,
      },
    ])
    editor.pushUndoStop()
  },
)

onBeforeUnmount(() => {
  contentSubscription?.dispose()
  saveAction?.dispose()
  editor?.dispose()
})
</script>

<template>
  <section class="editor-panel" aria-label="Code editor">
    <header class="panel-header">
      <span class="file-indicator" aria-hidden="true"></span>
      <h1>Editor</h1>
      <div class="panel-actions">
        <span
          class="save-status"
          :class="`save-status--${saveState}`"
          role="status"
          aria-live="polite"
        >
          {{ saveStatus[saveState] }}
        </span>
        <UButton
          icon="i-lucide-upload"
          size="xs"
          color="neutral"
          variant="outline"
          aria-label="Import a TypeScript contract"
          @click="fileInput?.click()"
        >
          <span class="save-button-label">Import</span>
        </UButton>
        <input
          ref="fileInput"
          class="file-input"
          type="file"
          accept=".ts,text/typescript"
          aria-label="Choose a TypeScript contract file"
          @change="importFile"
        >
        <UButton
          icon="i-lucide-download"
          size="xs"
          color="neutral"
          variant="outline"
          aria-label="Download current contract as a TypeScript file"
          :disabled="!modelValue"
          @click="emit('download')"
        >
          <span class="save-button-label">Download</span>
        </UButton>
        <UButton
          class="save-button"
          icon="i-lucide-save"
          size="xs"
          color="neutral"
          variant="outline"
          aria-label="Save code locally (Ctrl or Command + S)"
          :disabled="saveState === 'empty' || saveState === 'saved' || saveState === 'saving'"
          @click="emit('save')"
        >
          <span class="save-button-label">Save</span>
        </UButton>
        <UButton
          icon="i-lucide-play"
          size="xs"
          color="neutral"
          variant="solid"
          aria-label="Run contract"
          :loading="isCompiling"
          :disabled="!canCompile || isCompiling"
          @click="emit('compile')"
        />
      </div>
    </header>
    <div ref="editorElement" class="editor-surface"></div>
    <footer
      v-if="status || errors.length > 0 || fileImportError"
      class="editor-status"
      :class="{ 'editor-status--error': errors.length > 0 || !!fileImportError }"
      :role="errors.length > 0 || fileImportError ? 'alert' : 'status'"
      aria-live="polite"
    >
      <p v-if="status">{{ status }}</p>
      <p v-if="fileImportError">{{ fileImportError }}</p>
      <ul v-if="errors.length > 0">
        <li v-for="(error, index) in errors" :key="`${index}-${error}`">
          {{ error }}
        </li>
      </ul>
    </footer>
  </section>
</template>

<style scoped>
.editor-panel {
  display: flex;
  min-width: 0;
  min-height: 0;
  flex-direction: column;
  border-right: 1px solid var(--border-subtle);
  background: var(--workspace-background);
}

.panel-header {
  display: flex;
  height: var(--panel-header-height);
  flex: 0 0 var(--panel-header-height);
  align-items: center;
  gap: 10px;
  padding: 0 18px;
  border-bottom: 1px solid var(--border-subtle);
  background: var(--surface-raised);
  color: var(--text-primary);
}

.panel-header h1 {
  margin: 0;
  font-size: 13px;
  font-weight: 600;
}

.panel-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-left: auto;
}

.save-status {
  color: var(--text-muted);
  font-size: 11px;
  white-space: nowrap;
}

.save-status--unsaved {
  color: #e6bf77;
}

.save-status--error {
  color: #ff929b;
}

.file-indicator {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--accent);
  box-shadow: 0 0 8px rgb(196 199 204 / 28%);
}

.editor-surface {
  width: 100%;
  min-height: 0;
  flex: 1;
}

.file-input {
  display: none;
}

.editor-status {
  max-height: 120px;
  overflow: auto;
  padding: 8px 14px;
  border-top: 1px solid var(--border-subtle);
  background: var(--surface-raised);
  color: #91d4bd;
  font-size: 12px;
}

.editor-status p {
  margin: 0;
}

.editor-status ul {
  margin: 4px 0 0;
  padding-left: 18px;
}

.editor-status--error {
  color: #ff929b;
}

@media (max-width: 760px) {
  .editor-panel {
    min-height: 440px;
    border-right: 0;
    border-bottom: 1px solid var(--border-subtle);
  }
}

@media (max-width: 420px) {
  .save-status {
    display: none;
  }

  .save-button-label {
    display: none;
  }
}
</style>
