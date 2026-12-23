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

  editor = monaco.editor.create(editorElement.value, {
    value: props.modelValue,
    language: 'typescript',
    theme: 'vs-dark',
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
  border-right: 1px solid #dce1ea;
  background: #1e1e1e;
}

.panel-header {
  display: flex;
  height: 48px;
  flex: 0 0 48px;
  align-items: center;
  gap: 10px;
  padding: 0 18px;
  border-bottom: 1px solid #343434;
  background: #252526;
  color: #e6e6e6;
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
  background: #e7bd53;
}

.file-name {
  margin-left: auto;
  color: #a7a7a7;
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
  border-top: 1px solid #343434;
  background: #252526;
  color: #b7d7a8;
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
  color: #ff9a9a;
}

@media (max-width: 760px) {
  .editor-panel {
    min-height: 440px;
    border-right: 0;
    border-bottom: 1px solid #dce1ea;
  }
}
</style>
