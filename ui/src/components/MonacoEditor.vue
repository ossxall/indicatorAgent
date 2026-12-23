<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import * as monaco from 'monaco-editor/editor/editor.api.js'
import 'monaco-editor/languages/definitions/typescript/register.js'
import EditorWorker from 'monaco-editor/editor/editor.worker.js?worker'
import '../../node_modules/monaco-editor/min/vs/editor/editor.main.css'

const props = defineProps<{
  modelValue: string
  isCompiling: boolean
  canCompile: boolean
  status: string
  errors: string[]
}>()

const emit = defineEmits<{
  'update:modelValue': [value: string]
  compile: []
}>()

const editorElement = ref<HTMLElement | null>(null)
let editor: monaco.editor.IStandaloneCodeEditor | undefined
let contentSubscription: monaco.IDisposable | undefined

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
})

watch(
  () => props.modelValue,
  (value) => {
    if (editor && editor.getValue() !== value) editor.setValue(value)
  },
)

onBeforeUnmount(() => {
  contentSubscription?.dispose()
  editor?.dispose()
})
</script>

<template>
  <section class="editor-panel" aria-label="Code editor">
    <header class="panel-header">
      <span class="file-indicator" aria-hidden="true"></span>
      <h1>Editor</h1>
      <span class="file-name">index.ts</span>
      <UButton
        size="sm"
        color="neutral"
        variant="solid"
        :loading="isCompiling"
        :disabled="!canCompile || isCompiling"
        @click="emit('compile')"
      >
        Run contract
      </UButton>
    </header>
    <div ref="editorElement" class="editor-surface"></div>
    <footer
      v-if="status || errors.length > 0"
      class="editor-status"
      :class="{ 'editor-status--error': errors.length > 0 }"
      :role="errors.length > 0 ? 'alert' : 'status'"
      aria-live="polite"
    >
      <p v-if="status">{{ status }}</p>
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
  height: 48px;
  flex: 0 0 48px;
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

.panel-header :deep(button) {
  margin-left: 8px;
}

.file-indicator {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--accent);
  box-shadow: 0 0 8px rgb(196 199 204 / 28%);
}

.file-name {
  margin-left: auto;
  color: var(--text-muted);
  font-size: 12px;
}

.editor-surface {
  width: 100%;
  min-height: 0;
  flex: 1;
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
</style>
