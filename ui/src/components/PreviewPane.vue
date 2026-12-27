<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { ChartClient } from 'open-charts/client'
import type { ChartDocument } from 'open-charts/generator'
import AgentChat from './AgentChat.vue'

const props = defineProps<{
  document: ChartDocument | null
  source: string
}>()

const emit = defineEmits<{
  'generated-source': [source: string]
  'apply-edit': [source: string]
}>()

const previewElement = ref<HTMLElement | null>(null)
const renderError = ref<string | null>(null)
let client: ChartClient | undefined

function applyDocument(document: ChartDocument | null): void {
  if (!document || !previewElement.value) return

  try {
    if (!client) {
      client = new ChartClient()
      client.subscribe((event) => {
        //console.log('[PreviewPane] Chart event', event)
      })
      client.mount(previewElement.value, document)
    } else {
      client.update(document)
    }
    renderError.value = null
  } catch (error) {
    client?.destroy()
    client = undefined
    renderError.value =
      error instanceof Error ? error.message : String(error)
  }
}

onMounted(() => applyDocument(props.document))

watch(
  () => props.document,
  (document) => applyDocument(document),
  { flush: 'post' },
)

onBeforeUnmount(() => client?.destroy())
</script>

<template>
  <section class="preview-panel" aria-label="Preview and AI chat">
    <div class="preview-content">
      <section class="preview-section" aria-label="Chart preview">
        <header class="panel-header">
          <h2>Preview</h2>
        </header>
        <div ref="previewElement" class="preview-surface">
          <p v-if="renderError" class="preview-placeholder preview-error" role="alert">
            Preview failed: {{ renderError }}
          </p>
          <p v-else-if="!document" class="preview-placeholder">
            Run the contract to see its chart output.
          </p>
        </div>
      </section>
      <AgentChat
        class="preview-chat-surface"
        :contract-source="source"
        @generated-source="emit('generated-source', $event)"
        @apply-edit="emit('apply-edit', $event)"
      />
    </div>
  </section>
</template>

<style scoped>
.preview-panel {
  display: flex;
  min-width: 0;
  min-height: 0;
  flex-direction: column;
  background: var(--workspace-background);
}

.panel-header {
  display: flex;
  height: var(--panel-header-height);
  flex: 0 0 var(--panel-header-height);
  align-items: center;
  padding: 0 20px;
  border-bottom: 1px solid var(--border-subtle);
  background: var(--surface-raised);
}

.panel-header h2 {
  margin: 0;
  color: var(--text-primary);
  font-size: 13px;
  font-weight: 600;
}

.preview-content {
  display: grid;
  min-height: 0;
  flex: 1;
  grid-template-rows: minmax(0, 1fr) minmax(0, 1fr);
}

.preview-section {
  display: flex;
  min-width: 0;
  min-height: 0;
  flex-direction: column;
}

.preview-surface {
  position: relative;
  display: flex;
  min-height: 0;
  flex: 1;
  flex-direction: column;
  overflow: auto;
  background: var(--workspace-background);
}

.preview-chat-surface {
  min-height: 0;
  border-top: 1px solid var(--border-subtle);
  background: var(--workspace-background);
}

.preview-surface :deep(.chart-client__chart) {
  display: flex;
  flex: 1 0 320px;
  width: 100%;
  min-width: 0;
  min-height: 320px;
}

.preview-surface :deep(.chart-client__chart > .open-charts-root) {
  flex: 1 1 0%;
  min-height: 0;
}

.preview-placeholder {
  align-self: center;
  margin: auto;
  color: var(--text-muted);
  font-size: 13px;
}

.preview-error {
  color: #ff929b;
}

@media (max-width: 760px) {
  .preview-panel {
    min-height: 360px;
  }
}
</style>
