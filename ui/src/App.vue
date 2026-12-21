<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import IndicatorChart from '@/components/IndicatorChart.vue'
import type { VisualizationInstructions } from '@/types/visualization'

type MessageRole = 'user' | 'assistant'

interface ChatMessage {
  id: number
  role: MessageRole
  parts: Array<{ type: 'text'; id: string; text: string }>
  previewUrl?: string
  sessionId?: string
  visualizationInstructions?: VisualizationInstructions
}

interface ChatRequestMessage {
  role: MessageRole
  content: string
}

interface SavedChat {
  id: string
  title: string
  updatedAt: number
  messages: ChatMessage[]
}

interface GenerateResponse {
  message: string
  previewUrl?: string | null
  sessionId?: string | null
  visualizationInstructions?: VisualizationInstructions | null
}

const CHAT_STORAGE_KEY = 'indicator-agent-chats-v1'
const prompt = ref('')
const messages = ref<ChatMessage[]>([])
const savedChats = ref<SavedChat[]>([])
const activeChatId = ref<string | undefined>()
const messageList = ref<HTMLElement | null>(null)
const isSending = ref(false)
const persistenceError = ref('')
const copiedMessageId = ref<number | null>(null)
const copyFailedMessageId = ref<number | null>(null)
let nextMessageId = 0

const chatSelectItems = computed(() =>
  savedChats.value.map((chat) => ({
    label: chat.title,
    description: formatSessionTime(chat.updatedAt),
    value: chat.id,
  })),
)

function messageActions(message: ChatMessage) {
  const copied = copiedMessageId.value === message.id
  const failed = copyFailedMessageId.value === message.id

  return [
    {
      label: copied ? 'Copied' : failed ? 'Copy failed' : 'Copy message',
      icon: copied ? 'i-lucide-check' : failed ? 'i-lucide-circle-alert' : 'i-lucide-copy',
      onClick: () => {
        void copyMessage(message)
      },
    },
  ]
}

async function copyMessage(message: ChatMessage) {
  const text = message.parts.map((part) => part.text).join('\n')

  try {
    await navigator.clipboard.writeText(text)
    copiedMessageId.value = message.id
    copyFailedMessageId.value = null
  } catch {
    copiedMessageId.value = null
    copyFailedMessageId.value = message.id
  }
}

function addMessage(role: MessageRole, text: string): ChatMessage {
  const message: ChatMessage = {
    id: ++nextMessageId,
    role,
    parts: [{ type: 'text', id: String(nextMessageId), text }],
  }
  messages.value.push(message)
  return message
}

function formatSessionTime(timestamp: number): string {
  return new Intl.DateTimeFormat(undefined, {
    dateStyle: 'medium',
    timeStyle: 'short',
  }).format(timestamp)
}

function createChatId(): string {
  return globalThis.crypto?.randomUUID?.() ?? `${Date.now()}-${Math.random().toString(36).slice(2)}`
}

function reportUrlForMessage(message: ChatMessage): string | undefined {
  const sessionId =
    message.sessionId ??
    message.previewUrl?.match(/^\/sessions\/([A-Za-z0-9-]+)\/indicator(?:\/|$)/)?.[1]
  return sessionId ? `/sessions/${encodeURIComponent(sessionId)}/timeline.html` : undefined
}

function isChatMessage(value: unknown): value is ChatMessage {
  if (!value || typeof value !== 'object') return false
  const message = value as Partial<ChatMessage>
  return (
    typeof message.id === 'number' &&
    (message.role === 'user' || message.role === 'assistant') &&
    Array.isArray(message.parts) &&
    message.parts.every(
      (part) =>
        part &&
        typeof part === 'object' &&
        (part as ChatMessage['parts'][number]).type === 'text' &&
        typeof (part as ChatMessage['parts'][number]).id === 'string' &&
        typeof (part as ChatMessage['parts'][number]).text === 'string',
    ) &&
    (message.previewUrl === undefined || typeof message.previewUrl === 'string') &&
    (message.sessionId === undefined || typeof message.sessionId === 'string') &&
    (message.visualizationInstructions === undefined ||
      isVisualizationInstructions(message.visualizationInstructions))
  )
}

function isVisualizationInstructions(value: unknown): value is VisualizationInstructions {
  if (!value || typeof value !== 'object') return false
  const instructions = value as Partial<VisualizationInstructions>
  const visual = instructions.visual
  const chart = instructions.chart
  return (
    instructions.schemaVersion === 1 &&
    typeof instructions.indicatorModule === 'string' &&
    typeof instructions.name === 'string' &&
    typeof instructions.summary === 'string' &&
    Array.isArray(instructions.inputs) &&
    instructions.inputs.every((input) => typeof input === 'string') &&
    Array.isArray(instructions.parameters) &&
    instructions.parameters.every(
      (parameter) =>
        parameter &&
        typeof parameter.name === 'string' &&
        typeof parameter.default === 'number' &&
        Number.isFinite(parameter.default),
    ) &&
    typeof instructions.outputName === 'string' &&
    !!visual &&
    ['line', 'step', 'dots', 'bars', 'area'].includes(visual.kind) &&
    typeof visual.color === 'string' &&
    /^#[0-9a-f]{6}$/i.test(visual.color) &&
    typeof visual.lineWidth === 'number' &&
    Number.isFinite(visual.lineWidth) &&
    !!chart &&
    chart.library === 'open-charts' &&
    chart.seriesType === 'indicator' &&
    chart.panel === 'independent' &&
    Number.isInteger(chart.minimumSamples) &&
    Number.isInteger(chart.maximumSamples) &&
    Number.isInteger(chart.startTimeUnixSeconds) &&
    Number.isInteger(chart.intervalSeconds)
  )
}

function loadSavedChats() {
  try {
    const stored = localStorage.getItem(CHAT_STORAGE_KEY)
    if (!stored) return
    const parsed: unknown = JSON.parse(stored)
    if (!Array.isArray(parsed)) return

    savedChats.value = parsed
      .filter((value): value is SavedChat => {
        if (!value || typeof value !== 'object') return false
        const chat = value as Partial<SavedChat>
        return (
          typeof chat.id === 'string' &&
          typeof chat.title === 'string' &&
          typeof chat.updatedAt === 'number' &&
          Array.isArray(chat.messages) &&
          chat.messages.every(isChatMessage)
        )
      })
      .sort((left, right) => right.updatedAt - left.updatedAt)

    for (const chat of savedChats.value) {
      for (const message of chat.messages) {
        nextMessageId = Math.max(nextMessageId, message.id)
      }
    }
  } catch {
    persistenceError.value = 'Saved chats could not be read from this browser.'
  }
}

function saveCurrentChat() {
  if (!messages.value.length) return

  const id = activeChatId.value ?? createChatId()
  activeChatId.value = id
  const firstUserMessage = messages.value.find((message) => message.role === 'user')
  const fullTitle = firstUserMessage?.parts.map((part) => part.text).join(' ').trim() || 'New conversation'
  const chat: SavedChat = {
    id,
    title: fullTitle.length > 64 ? `${fullTitle.slice(0, 61)}…` : fullTitle,
    updatedAt: Date.now(),
    messages: messages.value.map((message) => ({
      ...message,
      parts: message.parts.map((part) => ({ ...part })),
    })),
  }
  savedChats.value = [chat, ...savedChats.value.filter((savedChat) => savedChat.id !== id)]

  persistSavedChats()
}

function persistSavedChats() {
  try {
    localStorage.setItem(CHAT_STORAGE_KEY, JSON.stringify(savedChats.value))
    persistenceError.value = ''
  } catch {
    persistenceError.value = 'This chat could not be saved in browser storage.'
  }
}

function updateChatMessage(
  chatId: string,
  messageId: number,
  text: string,
  previewUrl?: string,
  sessionId?: string,
  visualizationInstructions?: VisualizationInstructions,
) {
  if (activeChatId.value === chatId) {
    const message = messages.value.find((chatMessage) => chatMessage.id === messageId)
    if (message) {
      message.parts[0]!.text = text
      message.previewUrl = previewUrl
      message.sessionId = sessionId
      message.visualizationInstructions = visualizationInstructions
      return
    }
  }

  const chat = savedChats.value.find((savedChat) => savedChat.id === chatId)
  const message = chat?.messages.find((chatMessage) => chatMessage.id === messageId)
  if (!chat || !message) return

  message.parts[0]!.text = text
  message.previewUrl = previewUrl
  message.sessionId = sessionId
  message.visualizationInstructions = visualizationInstructions
  chat.updatedAt = Date.now()
  savedChats.value.sort((left, right) => right.updatedAt - left.updatedAt)
  persistSavedChats()
}

function openChat(chatId: string) {
  const chat = savedChats.value.find((savedChat) => savedChat.id === chatId)
  if (!chat) return
  messages.value = chat.messages.map((message) => ({
    ...message,
    parts: message.parts.map((part) => ({ ...part })),
  }))
  prompt.value = ''
  scrollToLatest()
}

watch(
  messages,
  () => {
    saveCurrentChat()
  },
  { deep: true },
)

watch(activeChatId, (chatId) => {
  if (chatId) openChat(chatId)
})

onMounted(() => {
  loadSavedChats()
})

function scrollToLatest() {
  nextTick(() => {
    messageList.value?.scrollTo({
      top: messageList.value.scrollHeight,
      behavior: 'smooth',
    })
  })
}

async function submitPrompt() {
  const text = prompt.value.trim()
  if (!text || isSending.value) return

  if (!activeChatId.value) activeChatId.value = createChatId()
  addMessage('user', text)
  prompt.value = ''
  const requestMessages: ChatRequestMessage[] = messages.value.map((message) => ({
    role: message.role,
    content: message.parts.map((part) => part.text).join('\n'),
  }))
  const responseChatId = activeChatId.value
  const responseMessageId = addMessage('assistant', 'Generating and validating your indicator…').id
  isSending.value = true
  scrollToLatest()

  try {
    const response = await fetch('/api/chat', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ messages: requestMessages }),
    })
    const result = (await response.json()) as GenerateResponse
    if (!response.ok) {
      throw new Error(result.message || 'The indicator request failed.')
    }

    updateChatMessage(
      responseChatId!,
      responseMessageId,
      result.message,
      result.previewUrl ?? undefined,
      result.sessionId ?? undefined,
      result.visualizationInstructions ?? undefined,
    )
  } catch (error) {
    updateChatMessage(
      responseChatId!,
      responseMessageId,
      error instanceof Error ? error.message : 'Could not reach the indicator agent.',
    )
  } finally {
    isSending.value = false
    scrollToLatest()
  }
}

function onPromptSubmit(_event: Event) {
  void submitPrompt()
}

function startNewChat() {
  messages.value = []
  prompt.value = ''
  activeChatId.value = undefined
}
</script>

<template>
  <UApp>
    <div class="flex min-h-screen bg-[#080b12] text-[#e7eaf2]">
      <aside class="sticky top-0 hidden h-screen w-[260px] shrink-0 flex-col border-r border-[#20283a] bg-[#0c1019] px-4 py-5 md:flex">
        <div class="flex items-center gap-3 px-2">
          <div class="flex size-10 items-center justify-center rounded-xl bg-[#2563eb] text-white shadow-[0_6px_20px_rgba(37,99,235,0.28)]">
            <UIcon name="i-lucide-chart-no-axes-combined" class="size-5" />
          </div>
          <div>
            <p class="text-sm font-semibold tracking-tight">Indicator Agent</p>
            <p class="mt-0.5 text-xs text-[#858ea3]">Your market companion</p>
          </div>
        </div>

        <UButton
          class="mt-9 justify-center"
          color="neutral"
          variant="outline"
          icon="i-lucide-plus"
          label="New chat"
          @click="startNewChat"
        />

        <div class="mt-9 px-2">
          <div class="flex items-center justify-between">
            <p class="text-[11px] font-semibold uppercase tracking-[0.14em] text-[#858ea3]">History</p>
          </div>
          <p v-if="persistenceError" class="mt-3 px-2 text-xs text-[#fca5a5]">{{ persistenceError }}</p>
          <p v-else-if="!savedChats.length" class="mt-3 px-2 text-xs text-[#78839a]">
            No saved chats yet.
          </p>
          <div v-else class="mt-3 max-h-[45vh] space-y-1 overflow-y-auto">
            <UButton
              v-for="chat in savedChats"
              :key="chat.id"
              block
              color="neutral"
              :variant="activeChatId === chat.id ? 'soft' : 'ghost'"
              class="min-h-0 justify-start px-3 py-2 text-left"
              :aria-current="activeChatId === chat.id ? 'page' : undefined"
              @click="activeChatId = chat.id"
            >
              <span class="min-w-0 flex-1">
                <span class="block truncate text-xs">{{ chat.title }}</span>
                <span class="mt-1 block text-[10px] text-[#78839a]">
                  {{ formatSessionTime(chat.updatedAt) }}
                </span>
              </span>
            </UButton>
          </div>
        </div>

        <div class="mt-auto rounded-2xl border border-[#252d40] bg-[#111722] p-4">
          <div class="flex items-center gap-2 text-sm font-medium">
            <span class="size-2 rounded-full bg-[#60a5fa]"></span>
            Indicator agent
          </div>
          <p class="mt-2 text-xs leading-5 text-[#929db2]">
            Requests are generated, tested, and previewed in this conversation.
          </p>
        </div>
      </aside>

      <main class="flex min-h-screen min-w-0 flex-1 flex-col">
        <div v-if="savedChats.length" class="border-b border-[#20283a] px-4 py-2 md:hidden">
          <USelect
            v-model="activeChatId"
            :items="chatSelectItems"
            value-key="value"
            placeholder="Open a saved chat"
            aria-label="Select a saved chat"
            size="sm"
            class="w-full"
          />
        </div>

        <section
          ref="messageList"
          class="flex flex-1 flex-col overflow-y-auto px-4 sm:px-8"
          aria-live="polite"
          aria-label="Chat conversation"
        >
          <div v-if="messages.length" class="mx-auto w-full max-w-[760px] flex-1 py-8 sm:py-12">
            <div v-for="message in messages" :key="message.id" class="mb-6">
              <UChatMessage
                :id="String(message.id)"
                :role="message.role"
                :parts="message.parts"
                :actions="messageActions(message)"
                :side="message.role === 'user' ? 'right' : 'left'"
                :variant="message.role === 'user' ? 'soft' : 'naked'"
                :avatar="message.role === 'assistant' ? { icon: 'i-lucide-sparkles' } : undefined"
                :ui="{
                  container: 'gap-3',
                  content: message.role === 'user' ? 'rounded-2xl! bg-[#1a2a46]! px-4! py-3! text-[#c4d9ff]!' : 'px-0! py-1! text-[#ccd4e4]!',
                  leadingAvatar: 'rounded-xl bg-[#17243a] text-[#9ec5ff]',
                }"
              />
              <div
                v-if="message.previewUrl && message.visualizationInstructions"
                class="ml-12 mt-3"
              >
                <div class="mb-2 flex items-center justify-between">
                  <span class="flex items-center gap-2 text-xs font-semibold text-[#cbd5e1]">
                    <UIcon name="i-lucide-chart-no-axes-combined" class="size-4 text-[#7dd3fc]" />
                    Indicator preview
                  </span>
                  <div class="flex items-center gap-3">
                    <a
                      v-if="reportUrlForMessage(message)"
                      :href="reportUrlForMessage(message)"
                      target="_blank"
                      rel="noopener noreferrer"
                      class="inline-flex items-center gap-1 text-xs font-medium text-[#93c5fd] hover:text-white"
                    >
                      <UIcon name="i-lucide-file-text" class="size-3.5" />
                      View report
                    </a>
                    <a
                      :href="message.previewUrl"
                      target="_blank"
                      rel="noopener noreferrer"
                      class="text-xs font-medium text-[#93c5fd] hover:text-white"
                    >
                      Open separately
                    </a>
                  </div>
                </div>
                <IndicatorChart
                  :instructions="message.visualizationInstructions"
                  :preview-url="message.previewUrl"
                />
              </div>
              <div
                v-else-if="message.previewUrl"
                class="ml-12 mt-3 overflow-hidden rounded-2xl border border-[#252d40] bg-[#0b0f14] shadow-[0_12px_36px_rgba(0,0,0,0.28)]"
              >
                <div class="flex items-center justify-between border-b border-[#252d40] px-4 py-3">
                  <span class="flex items-center gap-2 text-xs font-semibold text-[#cbd5e1]">
                    <UIcon name="i-lucide-chart-no-axes-combined" class="size-4 text-[#7dd3fc]" />
                    Indicator preview
                  </span>
                  <div class="flex items-center gap-3">
                    <a
                      v-if="reportUrlForMessage(message)"
                      :href="reportUrlForMessage(message)"
                      target="_blank"
                      rel="noopener noreferrer"
                      class="inline-flex items-center gap-1 text-xs font-medium text-[#93c5fd] hover:text-white"
                    >
                      <UIcon name="i-lucide-file-text" class="size-3.5" />
                      View report
                    </a>
                    <a
                      :href="message.previewUrl"
                      target="_blank"
                      rel="noopener noreferrer"
                      class="text-xs font-medium text-[#93c5fd] hover:text-white"
                    >
                      Open separately
                    </a>
                  </div>
                </div>
                <iframe
                  :src="message.previewUrl"
                  :title="`Generated indicator preview ${message.id}`"
                  sandbox="allow-scripts"
                  loading="lazy"
                  referrerpolicy="no-referrer"
                  class="block h-[420px] w-full border-0 bg-[#0b0f14]"
                />
              </div>
            </div>
          </div>
        </section>

        <footer class="shrink-0 px-4 pb-5 pt-3 sm:px-8 sm:pb-7">
          <div class="mx-auto w-full max-w-[760px]">
            <UChatPrompt
              v-model="prompt"
              placeholder="Message your AI assistant..."
              :autofocus="false"
              :rows="1"
              :maxrows="5"
              class="rounded-2xl! border-[#252d40]! bg-[#0e131e]! px-3! py-2.5! shadow-[0_6px_24px_rgba(0,0,0,0.34)]"
              @submit.prevent="onPromptSubmit"
            >
              <template #footer>
                <div class="flex w-full items-center justify-between pt-1">
                  <span class="flex items-center gap-1.5 pl-1 text-[11px] text-[#858ea3]">
                    <UIcon name="i-lucide-shield-check" class="size-3.5" />
                    <template v-if="isSending">Generating and testing your indicator…</template>
                    <template v-else>Indicator requests are validated before preview</template>
                  </span>
                  <UChatPromptSubmit
                    aria-label="Send message"
                    :disabled="!prompt.trim() || isSending"
                    class="rounded-xl!"
                  />
                </div>
              </template>
            </UChatPrompt>
            <p class="mt-3 text-center text-[11px] text-[#78839a]">
              AI can make mistakes. Check important information before acting.
            </p>
          </div>
        </footer>
      </main>
    </div>
  </UApp>
</template>
