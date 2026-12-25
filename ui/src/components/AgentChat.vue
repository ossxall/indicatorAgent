<script setup lang="ts">
import { useClipboard } from '@vueuse/core'
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'

const CHAT_STORAGE_KEY = 'indicator-agent.chat-sessions.v1'

interface AgentMessage {
  id: string
  role: 'user' | 'assistant'
  parts: Array<
    | { type: 'text'; text: string }
    | { type: 'indicator'; source: string }
    | { type: 'specification'; markdown: string; path: string }
  >
}

interface StoredChat {
  id: string
  title: string
  updatedAt: string
  messages: AgentMessage[]
}

type AgentStreamEvent =
  | { type: 'progress'; message: string }
  | { type: 'completed'; message: string; session_id: string; source: string }
  | {
      type: 'specification_created'
      message: string
      session_id: string
      path: string
      specification: string
    }
  | { type: 'blocked'; message: string; session_id: string }
  | { type: 'rejected'; message: string; session_id: string }
  | { type: 'error'; message: string; session_id: string | null }

interface ApiError {
  message?: string
}

const input = ref('')
const messages = ref<AgentMessage[]>([])
const chats = ref<StoredChat[]>([])
const activeChatId = ref('')
const isHistoryOpen = ref(false)
const isStreaming = ref(false)
const streamStatus = ref('')
const connectionStatus = ref('Connecting…')
const { copy, copied } = useClipboard()
let activeRequest: AbortController | undefined

const sortedChats = computed(() =>
  [...chats.value].sort(
    (first, second) => Date.parse(second.updatedAt) - Date.parse(first.updatedAt),
  ),
)

const messageActions = computed(() => [
  {
    label: copied.value ? 'Copied to clipboard' : 'Copy to clipboard',
    icon: copied.value ? 'i-lucide-copy-check' : 'i-lucide-copy',
    onClick: (_event: MouseEvent, message: AgentMessage) => {
      void copy(getMessageContent(message))
    },
  },
])

const emit = defineEmits<{
  'generated-source': [source: string]
}>()

onMounted(async () => {
  restoreChats()

  try {
    const response = await fetch('/api/health')
    if (!response.ok) throw new Error(`Agent returned HTTP ${response.status}.`)
    connectionStatus.value = 'Ready'
  } catch {
    connectionStatus.value = 'Unavailable'
  }
})

onBeforeUnmount(() => activeRequest?.abort())

function restoreChats(): void {
  try {
    const stored = localStorage.getItem(CHAT_STORAGE_KEY)
    if (stored) {
      const state: unknown = JSON.parse(stored)
      if (isStoredChatState(state)) {
        chats.value = state.chats
        const restoredChat =
          chats.value.find((chat) => chat.id === state.activeChatId) ?? sortedChats.value[0]
        if (restoredChat) {
          activeChatId.value = restoredChat.id
          messages.value = restoredChat.messages
          persistChats()
          return
        }
      }
    }
  } catch (error) {
    console.warn('Could not restore chat history from local storage.', error)
  }

  createNewChat()
}

function isStoredChatState(
  value: unknown,
): value is { activeChatId: string; chats: StoredChat[] } {
  if (!value || typeof value !== 'object') return false
  const state = value as { activeChatId?: unknown; chats?: unknown }
  return (
    typeof state.activeChatId === 'string' &&
    Array.isArray(state.chats) &&
    state.chats.every(isStoredChat)
  )
}

function isStoredChat(value: unknown): value is StoredChat {
  if (!value || typeof value !== 'object') return false
  const chat = value as Partial<StoredChat>
  return (
    typeof chat.id === 'string' &&
    typeof chat.title === 'string' &&
    typeof chat.updatedAt === 'string' &&
    Array.isArray(chat.messages) &&
    chat.messages.every(isAgentMessage)
  )
}

function isAgentMessage(value: unknown): value is AgentMessage {
  if (!value || typeof value !== 'object') return false
  const message = value as Partial<AgentMessage>
  return (
    typeof message.id === 'string' &&
    (message.role === 'user' || message.role === 'assistant') &&
    Array.isArray(message.parts) &&
    message.parts.every(
      (part) =>
        !!part &&
        typeof part === 'object' &&
        ((part.type === 'text' && typeof part.text === 'string') ||
          (part.type === 'indicator' && typeof part.source === 'string') ||
          (part.type === 'specification' &&
            typeof part.markdown === 'string' &&
            typeof part.path === 'string')),
    )
  )
}

function createNewChat(): void {
  if (isStreaming.value) return

  const chat: StoredChat = {
    id: crypto.randomUUID(),
    title: 'New chat',
    updatedAt: new Date().toISOString(),
    messages: [],
  }
  chats.value.unshift(chat)
  activeChatId.value = chat.id
  messages.value = []
  input.value = ''
  isHistoryOpen.value = false
  persistChats()
}

function restoreChat(chat: StoredChat): void {
  if (isStreaming.value) return

  activeChatId.value = chat.id
  messages.value = chat.messages
  input.value = ''
  isHistoryOpen.value = false
  persistChats()
}

function saveActiveChat(): void {
  const chat = chats.value.find((savedChat) => savedChat.id === activeChatId.value)
  if (!chat) return

  chat.messages = messages.value
  chat.updatedAt = new Date().toISOString()
  const firstUserMessage = messages.value.find((message) => message.role === 'user')
  if (firstUserMessage) {
    const firstText = firstUserMessage.parts
      .filter((part): part is Extract<(typeof firstUserMessage.parts)[number], { type: 'text' }> =>
        part.type === 'text',
      )
      .map((part) => part.text)
      .join(' ')
      .replace(/\s+/g, ' ')
      .trim()
    if (firstText) {
      chat.title = firstText.length > 48 ? `${firstText.slice(0, 48).trimEnd()}…` : firstText
    }
  }
  persistChats()
}

function persistChats(): void {
  try {
    localStorage.setItem(
      CHAT_STORAGE_KEY,
      JSON.stringify({ activeChatId: activeChatId.value, chats: chats.value }),
    )
  } catch (error) {
    console.warn('Could not save chat history to local storage.', error)
  }
}

function getAgentConversation(): Array<{ role: AgentMessage['role']; content: string }> {
  return messages.value.map((message) => ({
    role: message.role,
    content: message.parts
      .map((part) => {
        if (part.type === 'text') return part.text
        if (part.type === 'indicator') return `Generated indicator source:\n${part.source}`
        return `Indicator specification saved to ${part.path}.`
      })
      .join('\n\n'),
  }))
}

function getMessageContent(message: AgentMessage): string {
  return message.parts
    .map((part) =>
      part.type === 'text'
        ? part.text
        : part.type === 'indicator'
          ? `Generated indicator source:\n${part.source}`
          : `Specification saved to ${part.path}\n\n${part.markdown}`,
    )
    .join('\n\n')
}

async function submitMessage(): Promise<void> {
  const text = input.value.trim()
  if (!text || isStreaming.value) return

  messages.value.push({
    id: crypto.randomUUID(),
    role: 'user',
    parts: [{ type: 'text', text }],
  })
  saveActiveChat()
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
        messages: getAgentConversation(),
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
          appendAssistantMessage(event.message, event.source)
          break
        case 'specification_created':
          receivedTerminalEvent = true
          appendAssistantSpecification(event.message, event.path, event.specification)
          break
        case 'blocked':
          receivedTerminalEvent = true
          appendAssistantMessage(`BLOCKED: ${event.message}`)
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
  saveActiveChat()
}

function appendAssistantSpecification(message: string, path: string, markdown: string): void {
  messages.value.push({
    id: crypto.randomUUID(),
    role: 'assistant',
    parts: [
      { type: 'text', text: `${message}\nSaved to: ${path}` },
      { type: 'specification', markdown, path },
    ],
  })
  saveActiveChat()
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
    event.type !== 'specification_created' &&
    event.type !== 'blocked' &&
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
      <div class="agent-chat-header-actions">
        <UButton
          icon="i-lucide-plus"
          size="xs"
          color="neutral"
          variant="ghost"
          aria-label="Create a new chat"
          title="Create a new chat"
          :disabled="isStreaming"
          @click="createNewChat"
        />
        <UPopover
          v-model:open="isHistoryOpen"
          :content="{ align: 'end', side: 'bottom', sideOffset: 6 }"
          :ui="{ content: 'w-72 p-2' }"
        >
          <UButton
            icon="i-lucide-history"
            size="xs"
            color="neutral"
            variant="ghost"
            aria-label="Restore a previous chat"
            title="Restore a previous chat"
            :disabled="isStreaming"
          />

          <template #content>
            <div class="chat-history">
              <h4>Previous chats</h4>
              <p v-if="sortedChats.length === 0" class="chat-history-empty">
                No saved chats yet.
              </p>
              <UButton
                v-for="chat in sortedChats"
                :key="chat.id"
                class="chat-history-item"
                color="neutral"
                variant="ghost"
                block
                :aria-current="chat.id === activeChatId ? 'page' : undefined"
                @click="restoreChat(chat)"
              >
                <span class="chat-history-title">{{ chat.title }}</span>
                <span class="chat-history-count">{{ chat.messages.length }}</span>
              </UButton>
            </div>
          </template>
        </UPopover>
        <span class="agent-chat-status" :class="{ 'agent-chat-status--streaming': isStreaming }">
          <span class="agent-chat-status-dot" aria-hidden="true"></span>
          {{ isStreaming ? 'Working' : connectionStatus }}
        </span>
      </div>
    </header>

    <div class="agent-chat-content">
      <div v-if="messages.length === 0" class="agent-chat-empty">
        <p>Describe an indicator to specify.</p>
        <span>The technical specification will be saved with the session.</span>
      </div>
      <UChatMessages
        v-else
        class="agent-chat-messages"
        :messages="messages"
        :auto-scroll="false"
        :should-auto-scroll="true"
        :user="{ color: 'neutral', variant: 'soft', actions: messageActions }"
        :assistant="{
          color: 'neutral',
          variant: 'subtle',
          avatar: { icon: 'i-lucide-bot' },
          actions: messageActions,
          ui: { content: 'flex flex-col leading-relaxed' },
        }"
      >
        <template #part="{ part }">
          <span
            v-if="part.type === 'text'"
            class="agent-chat-message-text"
          >
            {{ part.text }}
          </span>
          <pre
            v-if="part.type === 'specification'"
            class="agent-chat-specification"
          >{{ part.markdown }}</pre>
          <UButton
            v-if="part.type === 'indicator'"
            class="indicator-card"
            color="neutral"
            variant="subtle"
            size="xs"
            aria-label="Load generated indicator code into editor"
            @click="emit('generated-source', part.source)"
          >
            <span class="indicator-card-content">
              <UIcon
                class="indicator-card-icon"
                name="i-lucide-code-xml"
                aria-hidden="true"
              />
              <span class="indicator-card-copy">
                <span class="indicator-card-title">Generated indicator</span>
                <span class="indicator-card-hint">Click to load code</span>
              </span>
            </span>
          </UButton>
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

.agent-chat-header-actions {
  display: flex;
  align-items: center;
  gap: 4px;
}

.chat-history {
  display: flex;
  max-height: 320px;
  flex-direction: column;
  gap: 4px;
  overflow: auto;
}

.chat-history h4 {
  margin: 4px 8px 8px;
  color: var(--text-primary);
  font-size: 12px;
  font-weight: 600;
}

.chat-history-empty {
  margin: 4px 8px 8px;
  color: var(--text-muted);
  font-size: 12px;
}

.chat-history-item {
  justify-content: flex-start;
  text-align: left;
}

.chat-history-title {
  min-width: 0;
  flex: 1;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.chat-history-count {
  flex: 0 0 auto;
  color: var(--text-muted);
  font-size: 10px;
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
  line-height: 1.55;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

.agent-chat-specification {
  max-height: 60vh;
  overflow: auto;
  margin: 8px 0 0;
  color: var(--text-primary);
  font: inherit;
  line-height: 1.55;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

.indicator-card {
  width: min(100%, 220px);
  max-width: 100%;
  margin-top: 8px;
  justify-content: flex-start;
  padding: 10px;
  text-align: left;
  white-space: normal;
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

.indicator-card-title {
  display: block;
  color: var(--text-primary);
  font-size: 12px;
  font-weight: 600;
}

.indicator-card-hint {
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
