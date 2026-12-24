<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue'

interface AgentMessage {
  id: string
  role: 'user' | 'assistant'
  parts: Array<
    | { type: 'text'; text: string }
    | { type: 'indicator'; source: string }
  >
}

type AgentStreamEvent =
  | { type: 'progress'; message: string }
  | { type: 'completed'; message: string; session_id: string; source: string }
  | { type: 'rejected'; message: string; session_id: string }
  | { type: 'error'; message: string; session_id: string | null }

interface ApiError {
  message?: string
}

const input = ref('')
const messages = ref<AgentMessage[]>([])
const isStreaming = ref(false)
const streamStatus = ref('')
const connectionStatus = ref('Connecting…')
let activeRequest: AbortController | undefined

const emit = defineEmits<{
  'generated-source': [source: string]
}>()

onMounted(async () => {
  try {
    const response = await fetch('/api/health')
    if (!response.ok) throw new Error(`Agent returned HTTP ${response.status}.`)
    connectionStatus.value = 'Ready'
  } catch {
    connectionStatus.value = 'Unavailable'
  }
})

onBeforeUnmount(() => activeRequest?.abort())

async function submitMessage(): Promise<void> {
  const text = input.value.trim()
  if (!text || isStreaming.value) return

  messages.value.push({
    id: crypto.randomUUID(),
    role: 'user',
    parts: [{ type: 'text', text }],
  })
  input.value = ''
  isStreaming.value = true
  streamStatus.value = 'Starting the agent…'
  activeRequest = new AbortController()

  try {
    const response = await fetch('/api/chat', {
      method: 'POST',
      headers: {
        accept: 'text/event-stream',
        'content-type': 'application/json',
      },
      body: JSON.stringify({
        messages: messages.value.map((message) => ({
          role: message.role,
          content: message.parts
            .filter((part): part is Extract<(typeof message.parts)[number], { type: 'text' }> =>
              part.type === 'text',
            )
            .map((part) => part.text)
            .join('\n'),
        })),
      }),
      signal: activeRequest.signal,
    })

    if (!response.ok) {
      let message = `Agent returned HTTP ${response.status}.`
      try {
        const error = (await response.json()) as ApiError
        if (error.message) message = error.message
      } catch {
        // Keep the HTTP status message when the response is not JSON.
      }
      throw new Error(message)
    }
    if (!response.body) throw new Error('Agent response did not include a stream.')

    let receivedTerminalEvent = false
    await readServerSentEvents(response.body, (event) => {
      switch (event.type) {
        case 'progress':
          streamStatus.value = event.message
          break
        case 'completed':
          receivedTerminalEvent = true
          emit('generated-source', event.source)
          appendAssistantMessage(
            `${event.message} The validated code is now in the editor.`,
            event.source,
          )
          break
        case 'rejected':
          receivedTerminalEvent = true
          appendAssistantMessage(event.message)
          break
        case 'error':
          receivedTerminalEvent = true
          appendAssistantMessage(event.message)
          break
      }
    })

    if (!receivedTerminalEvent) {
      throw new Error('Agent stream ended before returning a final result.')
    }
  } catch (error) {
    if (!(error instanceof DOMException && error.name === 'AbortError')) {
      appendAssistantMessage(`Could not complete the request: ${errorMessage(error)}`)
    }
  } finally {
    isStreaming.value = false
    streamStatus.value = ''
    activeRequest = undefined
  }
}

function appendAssistantMessage(text: string, indicatorSource?: string): void {
  const parts: AgentMessage['parts'] = [{ type: 'text', text }]
  if (indicatorSource) parts.push({ type: 'indicator', source: indicatorSource })

  messages.value.push({
    id: crypto.randomUUID(),
    role: 'assistant',
    parts,
  })
}

async function readServerSentEvents(
  body: ReadableStream<Uint8Array>,
  onEvent: (event: AgentStreamEvent) => void,
): Promise<void> {
  const reader = body.getReader()
  const decoder = new TextDecoder()
  let buffer = ''

  function processFrames(flush = false): void {
    while (true) {
      const boundary = /\r\n\r\n|\n\n|\r\r/.exec(buffer)
      if (!boundary || boundary.index === undefined) break
      const frame = buffer.slice(0, boundary.index)
      buffer = buffer.slice(boundary.index + boundary[0].length)
      const event = parseServerSentEvent(frame)
      if (event) onEvent(event)
    }

    if (flush && buffer.trim()) {
      const event = parseServerSentEvent(buffer)
      if (event) onEvent(event)
      buffer = ''
    }
  }

  try {
    while (true) {
      const { done, value } = await reader.read()
      if (done) break
      buffer += decoder.decode(value, { stream: true })
      processFrames()
    }
    buffer += decoder.decode()
    processFrames(true)
  } finally {
    reader.releaseLock()
  }
}

function parseServerSentEvent(frame: string): AgentStreamEvent | null {
  const data = frame
    .split(/\r\n|\n|\r/)
    .filter((line) => line.startsWith('data:'))
    .map((line) => line.slice(5).trimStart())
    .join('\n')
  if (!data) return null

  const event = JSON.parse(data) as AgentStreamEvent
  if (
    event.type !== 'progress' &&
    event.type !== 'completed' &&
    event.type !== 'rejected' &&
    event.type !== 'error'
  ) {
    throw new Error('Agent sent an unknown stream event.')
  }
  return event
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}
</script>

<template>
  <section class="agent-chat" aria-label="AI agent chat">
    <header class="agent-chat-header">
      <h3>AI agent</h3>
      <span class="agent-chat-status" :class="{ 'agent-chat-status--streaming': isStreaming }">
        <span class="agent-chat-status-dot" aria-hidden="true"></span>
        {{ isStreaming ? 'Working' : connectionStatus }}
      </span>
    </header>

    <div class="agent-chat-content">
      <div v-if="messages.length === 0" class="agent-chat-empty">
        <p>Describe an indicator to generate.</p>
        <span>The validated TypeScript will be loaded into the editor.</span>
      </div>
      <UChatMessages
        v-else
        class="agent-chat-messages"
        :messages="messages"
        :auto-scroll="false"
        :should-auto-scroll="true"
        :user="{ color: 'neutral', variant: 'soft' }"
        :assistant="{ color: 'neutral', variant: 'naked' }"
      >
        <template #part="{ part }">
          <span
            v-if="part.type === 'text'"
            class="agent-chat-message-text"
          >
            {{ part.text }}
          </span>
          <UCard
            v-if="part.type === 'indicator'"
            class="indicator-card"
            variant="subtle"
            :ui="{ body: 'p-2.5' }"
          >
            <div class="indicator-card-content">
              <UIcon
                class="indicator-card-icon"
                name="i-lucide-code-xml"
                aria-hidden="true"
              />
              <div class="indicator-card-copy">
                <p>Generated indicator</p>
                <span>Validated TypeScript · loaded in editor</span>
              </div>
            </div>
          </UCard>
        </template>
      </UChatMessages>
      <div
        v-if="isStreaming"
        class="agent-chat-streaming"
        role="status"
        aria-live="polite"
      >
        <UChatShimmer :text="streamStatus" />
      </div>

      <UChatPrompt
        v-model="input"
        class="agent-chat-prompt"
        color="neutral"
        variant="naked"
        placeholder="Message the AI agent..."
        :autofocus="false"
        :rows="1"
        :maxrows="4"
        @submit="submitMessage"
      >
        <template #footer>
          <UChatPromptSubmit
            class="agent-chat-submit"
            color="neutral"
            size="xs"
            :disabled="!input.trim() || isStreaming"
          />
        </template>
      </UChatPrompt>
    </div>
  </section>
</template>

<style scoped>
.agent-chat {
  display: flex;
  min-width: 0;
  min-height: 0;
  flex: 1;
  flex-direction: column;
  background: var(--workspace-background);
}

.agent-chat-header {
  display: flex;
  height: var(--panel-header-height);
  flex: 0 0 var(--panel-header-height);
  align-items: center;
  justify-content: space-between;
  padding: 0 16px;
  border-bottom: 1px solid var(--border-subtle);
}

.agent-chat-header h3 {
  margin: 0;
  color: var(--text-primary);
  font-size: 12px;
  font-weight: 600;
}

.agent-chat-status {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  color: var(--text-muted);
  font-size: 11px;
}

.agent-chat-status-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: #91d4bd;
}

.agent-chat-status--streaming .agent-chat-status-dot {
  background: #e6a23c;
  animation: agent-status-pulse 1.2s ease-in-out infinite;
}

.agent-chat-content {
  display: flex;
  min-height: 0;
  flex: 1;
  flex-direction: column;
  padding: 12px;
}

.agent-chat-empty {
  display: flex;
  min-height: 0;
  flex: 1;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 6px;
  text-align: center;
}

.agent-chat-empty p {
  margin: 0;
  color: var(--text-primary);
  font-size: 13px;
}

.agent-chat-empty span {
  color: var(--text-muted);
  font-size: 11px;
}

.agent-chat-messages {
  min-height: 0;
  flex: 1;
  overflow: auto;
}

.agent-chat-message-text {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

.indicator-card {
  max-width: min(100%, 280px);
  margin-top: 8px;
}

.indicator-card-content {
  display: flex;
  align-items: center;
  gap: 8px;
}

.indicator-card-icon {
  width: 16px;
  height: 16px;
  flex: 0 0 auto;
  color: var(--text-muted);
}

.indicator-card-copy {
  min-width: 0;
}

.indicator-card-copy p {
  margin: 0;
  color: var(--text-primary);
  font-size: 12px;
  font-weight: 600;
}

.indicator-card-copy span {
  display: block;
  margin-top: 3px;
  color: var(--text-muted);
  font-size: 11px;
}

.agent-chat-streaming {
  flex: 0 0 auto;
  padding: 8px 10px 12px;
  color: var(--text-muted);
  font-size: 12px;
}

.agent-chat-prompt {
  flex: 0 0 auto;
  border: 1px solid var(--border-subtle);
  background: var(--workspace-background);
}

.agent-chat-submit {
  margin-inline-start: auto;
}

.agent-chat-prompt:focus-within {
  border-color: var(--accent);
  box-shadow: 0 0 0 1px var(--accent);
}

@keyframes agent-status-pulse {
  50% {
    opacity: 0.45;
  }
}

</style>
