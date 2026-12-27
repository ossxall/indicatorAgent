<script setup lang="ts">
import { useClipboard } from '@vueuse/core'
import { diffLines } from 'open-diff'
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'

const CHAT_STORAGE_KEY = 'indicator-agent.chat-sessions.v1'
const PROMPT_HISTORY_STORAGE_KEY = 'indicator-agent.prompt-history.v1'
const MAX_PROMPT_HISTORY = 50

interface AgentMessage {
  id: string
  role: 'user' | 'assistant'
  parts: Array<
    | { type: 'text'; text: string }
    | { type: 'indicator'; source: string }
    | { type: 'specification'; markdown: string; path: string }
    | { type: 'timeline'; sessionId: string }
    | { type: 'activity'; message: string; steps: WorkflowProgress[] }
    | {
        type: 'quick_edit'
        source: string
        originalSource: string
        applied: boolean
      }
  >
}

interface StoredChat {
  id: string
  title: string
  updatedAt: string
  messages: AgentMessage[]
}

type ProgressStage =
  | 'preparing'
  | 'request_review'
  | 'source_translation'
  | 'specification'
  | 'memory_lookup'
  | 'implementation'
  | 'contract_composition'
  | 'contract_validation'
  | 'memory_storage'
  | 'quick_edit'

type ProgressStatus = 'started' | 'updated' | 'completed' | 'failed'

interface WorkflowProgress {
  stage: ProgressStage
  status: ProgressStatus
  message: string
  attempt?: number
  max_attempts?: number
}

type AgentStreamEvent =
  | ({ type: 'progress' } & WorkflowProgress)
  | {
      type: 'completed'
      message: string
      session_id: string
      operation: 'prototype' | 'quick_edit'
      source: string | null
      contract_path: string
    }
  | {
      type: 'specification_created'
      message: string
      session_id: string
      path: string
      specification: string
    }
  | { type: 'blocked'; message: string; session_id: string }
  | { type: 'rejected'; message: string; session_id: string }
  | { type: 'cancelled'; message: string; session_id: string }
  | { type: 'error'; message: string; session_id: string | null }

interface ApiError {
  message?: string
}

type AgentHealthStatus = 'checking' | 'healthy' | 'unavailable'

const input = ref('')
const mode = ref<'prototype' | 'quick_edit'>('prototype')
const promptHistory = ref<string[]>([])
const promptHistoryIndex = ref(-1)
const messages = ref<AgentMessage[]>([])
const chats = ref<StoredChat[]>([])
const activeChatId = ref('')
const isHistoryOpen = ref(false)
const isHealthModalOpen = ref(false)
const isStreaming = ref(false)
const isStopping = ref(false)
const isStopAvailable = ref(false)
const streamStatus = ref('')
const progressSteps = ref<WorkflowProgress[]>([])
const streamingMessageId = ref('')
const agentHealthStatus = ref<AgentHealthStatus>('checking')
const agentHealthLastCheckedAt = ref<number | null>(null)
const agentHealthError = ref('')
const { copy, copied } = useClipboard()
const props = defineProps<{
  contractSource: string
}>()
let activeRequest: AbortController | undefined
let activeRequestId = ''
let healthPollInterval: number | undefined
let healthRequest: AbortController | undefined
let promptHistorySaveTimer: number | undefined
let promptHistoryDraft = ''

const HEALTH_CHECK_INTERVAL_MS = 30_000
const HEALTH_CHECK_TIMEOUT_MS = 5_000

const progressStageLabels: Record<ProgressStage, string> = {
  preparing: 'Preparation',
  request_review: 'Request review',
  source_translation: 'Source translation',
  specification: 'Technical specification',
  memory_lookup: 'Prior implementation lookup',
  implementation: 'Indicator implementation',
  contract_composition: 'Contract composition',
  contract_validation: 'Contract validation',
  memory_storage: 'Implementation memory',
  quick_edit: 'Quick Edit',
}

const workflowModeItems = computed(() => [
  { label: 'Prototype', value: 'prototype' },
  {
    label: 'Quick Edit',
    value: 'quick_edit',
    disabled: props.contractSource.trim().length === 0,
  },
])

const agentHealthLabel = computed(() => {
  switch (agentHealthStatus.value) {
    case 'healthy':
      return 'Healthy'
    case 'unavailable':
      return 'Unavailable'
    default:
      return 'Checking'
  }
})

const agentHealthLastCheckedLabel = computed(() => {
  if (agentHealthLastCheckedAt.value === null) return 'Not checked yet'

  return new Intl.DateTimeFormat(undefined, {
    dateStyle: 'medium',
    timeStyle: 'short',
  }).format(agentHealthLastCheckedAt.value)
})

const sortedChats = computed(() =>
  [...chats.value].sort(
    (first, second) => Date.parse(second.updatedAt) - Date.parse(first.updatedAt),
  ),
)

const displayMessages = computed<AgentMessage[]>(() => {
  if (!isStreaming.value) return messages.value

  return [
    ...messages.value,
    {
      id: streamingMessageId.value,
      role: 'assistant',
      parts: [
        {
          type: 'activity',
          message: streamStatus.value,
          steps: progressSteps.value,
        },
      ],
    },
  ]
})

const messageActions = computed(() => [
  {
    label: copied.value ? 'Copied to clipboard' : 'Copy to clipboard',
    icon: copied.value ? 'i-lucide-copy-check' : 'i-lucide-copy',
    size: 'xs',
    onClick: (_event: MouseEvent, message: AgentMessage) => {
      void copy(getMessageContent(message))
    },
  },
])

const emit = defineEmits<{
  'generated-source': [source: string]
  'apply-edit': [source: string]
}>()

onMounted(() => {
  restoreChats()
  restorePromptHistory()
  void checkAgentHealth()
  window.addEventListener('pagehide', flushPromptHistorySave)
  healthPollInterval = window.setInterval(() => {
    void checkAgentHealth()
  }, HEALTH_CHECK_INTERVAL_MS)
})

onBeforeUnmount(() => {
  if (!isStopping.value) activeRequest?.abort()
  if (healthPollInterval !== undefined) window.clearInterval(healthPollInterval)
  healthRequest?.abort()
  healthRequest = undefined
  window.removeEventListener('pagehide', flushPromptHistorySave)
  flushPromptHistorySave()
})

async function checkAgentHealth(): Promise<void> {
  healthRequest?.abort()
  const controller = new AbortController()
  healthRequest = controller
  agentHealthStatus.value = 'checking'
  agentHealthError.value = ''

  const timeoutId = window.setTimeout(() => controller.abort(), HEALTH_CHECK_TIMEOUT_MS)
  try {
    const response = await fetch('/api/health', {
      method: 'GET',
      cache: 'no-store',
      signal: controller.signal,
    })
    if (!response.ok) {
      throw new Error(`Health check returned HTTP ${response.status}.`)
    }
    if (healthRequest !== controller) return

    agentHealthStatus.value = 'healthy'
  } catch (error) {
    if (healthRequest !== controller) return

    agentHealthStatus.value = 'unavailable'
    agentHealthError.value = controller.signal.aborted
      ? 'The health check timed out.'
      : errorMessage(error)
  } finally {
    window.clearTimeout(timeoutId)
    if (healthRequest === controller) {
      agentHealthLastCheckedAt.value = Date.now()
      healthRequest = undefined
    }
  }
}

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
            typeof part.path === 'string') ||
          (part.type === 'timeline' && typeof part.sessionId === 'string') ||
          (part.type === 'quick_edit' &&
            typeof part.source === 'string' &&
            typeof part.originalSource === 'string' &&
            typeof part.applied === 'boolean')),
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

function restorePromptHistory(): void {
  try {
    const stored = localStorage.getItem(PROMPT_HISTORY_STORAGE_KEY)
    if (!stored) return

    const history: unknown = JSON.parse(stored)
    if (Array.isArray(history) && history.every((message) => typeof message === 'string')) {
      promptHistory.value = history.slice(-MAX_PROMPT_HISTORY)
    }
  } catch (error) {
    console.warn('Could not restore prompt history from local storage.', error)
  }
}

function recordPromptHistory(message: string): void {
  promptHistory.value = [...promptHistory.value, message].slice(-MAX_PROMPT_HISTORY)
  promptHistoryIndex.value = -1
  promptHistoryDraft = ''
  schedulePromptHistorySave()
}

function schedulePromptHistorySave(): void {
  if (promptHistorySaveTimer !== undefined) return

  promptHistorySaveTimer = window.setTimeout(() => {
    promptHistorySaveTimer = undefined
    persistPromptHistory()
  }, 0)
}

function flushPromptHistorySave(): void {
  if (promptHistorySaveTimer === undefined) return

  window.clearTimeout(promptHistorySaveTimer)
  promptHistorySaveTimer = undefined
  persistPromptHistory()
}

function persistPromptHistory(): void {
  try {
    localStorage.setItem(PROMPT_HISTORY_STORAGE_KEY, JSON.stringify(promptHistory.value))
  } catch (error) {
    console.warn('Could not save prompt history to local storage.', error)
  }
}

function handlePromptKeydown(event: KeyboardEvent): void {
  if (
    event.isComposing ||
    event.altKey ||
    event.ctrlKey ||
    event.metaKey ||
    event.shiftKey ||
    (event.key !== 'ArrowUp' && event.key !== 'ArrowDown')
  ) {
    return
  }

  const textarea = event.target
  if (!(textarea instanceof HTMLTextAreaElement)) return

  if (event.key === 'ArrowUp') {
    if (promptHistory.value.length === 0) return
    if (
      promptHistoryIndex.value === -1 &&
      (textarea.selectionStart !== 0 || textarea.selectionEnd !== 0)
    ) {
      return
    }

    event.preventDefault()
    if (promptHistoryIndex.value === -1) {
      promptHistoryDraft = input.value
      promptHistoryIndex.value = promptHistory.value.length - 1
    } else {
      promptHistoryIndex.value = Math.max(0, promptHistoryIndex.value - 1)
    }
  } else {
    if (promptHistoryIndex.value === -1) return

    event.preventDefault()
    if (promptHistoryIndex.value === promptHistory.value.length - 1) {
      promptHistoryIndex.value = -1
      input.value = promptHistoryDraft
      promptHistoryDraft = ''
      setPromptCaret(textarea, input.value.length)
      return
    }

    promptHistoryIndex.value += 1
  }

  input.value = promptHistory.value[promptHistoryIndex.value] ?? ''
  setPromptCaret(textarea, input.value.length)
}

function resetPromptHistoryNavigation(): void {
  if (promptHistoryIndex.value === -1) return

  promptHistoryIndex.value = -1
  promptHistoryDraft = ''
}

function setPromptCaret(textarea: HTMLTextAreaElement, position: number): void {
  requestAnimationFrame(() => {
    textarea.setSelectionRange(position, position)
  })
}

function getAgentConversation(): Array<{ role: AgentMessage['role']; content: string }> {
  return messages.value.map((message) => ({
    role: message.role,
    content: message.parts
      .map((part) => {
        if (part.type === 'text') return part.text
        if (part.type === 'indicator') return `Generated indicator source:\n${part.source}`
        if (part.type === 'specification') return `Indicator specification saved to ${part.path}.`
        if (part.type === 'quick_edit') return 'Compiler-validated Quick Edit result.'
        if (part.type === 'activity') return ''
        return ''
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
            : part.type === 'specification'
              ? `Specification saved to ${part.path}\n\n${part.markdown}`
              : part.type === 'quick_edit'
                ? `Quick Edit result\n\n${part.source}`
              : part.type === 'timeline'
              ? `Session timeline: ${timelineUrl(part.sessionId)}`
              : [
                  part.message,
                  ...part.steps.map(
                    (step) => `${progressStageLabels[step.stage]}: ${step.message}`,
                  ),
                ].join('\n'),
    )
    .join('\n\n')
}

async function submitMessage(): Promise<void> {
  const text = input.value.trim()
  if (
    !text ||
    isStreaming.value ||
    (mode.value === 'quick_edit' && !props.contractSource.trim())
  ) {
    return
  }

  const submittedMode = mode.value
  const submittedContractSource =
    submittedMode === 'quick_edit' ? props.contractSource : undefined
  messages.value.push({
    id: crypto.randomUUID(),
    role: 'user',
    parts: [{ type: 'text', text }],
  })
  recordPromptHistory(text)
  saveActiveChat()
  input.value = ''
  isStreaming.value = true
  isStopping.value = false
  isStopAvailable.value = false
  streamStatus.value = 'Starting the agent…'
  progressSteps.value = []
  streamingMessageId.value = crypto.randomUUID()
  const request = new AbortController()
  const requestId = crypto.randomUUID()
  activeRequest = request
  activeRequestId = requestId
  let terminalEventReceived = false

  try {
    const response = await fetch('/api/chat', {
      method: 'POST',
      headers: {
        accept: 'text/event-stream',
        'content-type': 'application/json',
      },
      body: JSON.stringify({
        request_id: requestId,
        messages: getAgentConversation(),
        mode: submittedMode,
        ...(submittedContractSource !== undefined
          ? { contract_source: submittedContractSource }
          : {}),
      }),
      signal: request.signal,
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
    isStopAvailable.value = true

    await readServerSentEvents(response.body, (event) => {
      if (terminalEventReceived) return

      switch (event.type) {
        case 'progress':
          applyProgressEvent(event)
          break
        case 'completed':
          terminalEventReceived = true
          if (
            event.operation === 'quick_edit' &&
            submittedContractSource !== undefined &&
            event.source !== null
          ) {
            appendAssistantQuickEdit(
              event.message,
              event.source,
              submittedContractSource,
              event.session_id,
              event.contract_path,
            )
          } else {
            appendAssistantMessage(
              `${event.message}\n${event.operation === 'quick_edit' ? 'Edited contract' : 'Contract'}: ${event.contract_path}`,
              event.source ?? undefined,
              event.session_id,
            )
          }
          finishAgentTurn()
          break
        case 'specification_created':
          appendAssistantSpecification(
            event.message,
            event.path,
            event.specification,
          )
          break
        case 'blocked':
          terminalEventReceived = true
          appendAssistantMessage(`BLOCKED: ${event.message}`, undefined, event.session_id)
          finishAgentTurn()
          break
        case 'rejected':
          terminalEventReceived = true
          appendAssistantMessage(event.message, undefined, event.session_id)
          finishAgentTurn()
          break
        case 'cancelled':
          terminalEventReceived = true
          appendAssistantMessage(event.message, undefined, event.session_id)
          finishAgentTurn()
          break
        case 'error':
          terminalEventReceived = true
          appendAssistantMessage(event.message, undefined, event.session_id ?? undefined)
          finishAgentTurn()
          break
      }
    })
    if (!terminalEventReceived) {
      appendAssistantMessage(
        'The connection closed before the agent sent a final result. Check the session timeline if one is available.',
      )
    }
  } catch (error) {
    if (
      !terminalEventReceived &&
      !(error instanceof DOMException && error.name === 'AbortError')
    ) {
      appendAssistantMessage(`Could not complete the request: ${errorMessage(error)}`)
    }
  } finally {
    if (activeRequest === request) {
      finishAgentTurn()
      activeRequest = undefined
    }
  }
}

async function stopAgent(): Promise<void> {
  const requestId = activeRequestId
  if (!isStreaming.value || !isStopAvailable.value || !requestId || isStopping.value) return

  isStopping.value = true
  streamStatus.value = 'Sending stop command to the agent…'
  try {
    const response = await fetch(`/api/chat/${encodeURIComponent(requestId)}/stop`, {
      method: 'POST',
    })
    if (!response.ok) {
      throw new Error(`Stop command returned HTTP ${response.status}.`)
    }
  } catch (error) {
    if (activeRequestId !== requestId) return

    isStopping.value = false
    streamStatus.value = 'The stop command could not be sent.'
    appendAssistantMessage(`Could not stop the agent: ${errorMessage(error)}`)
  }
}

function finishAgentTurn(): void {
  isStreaming.value = false
  isStopping.value = false
  isStopAvailable.value = false
  activeRequestId = ''
  streamStatus.value = ''
  streamingMessageId.value = ''
}

function applyProgressEvent(event: Extract<AgentStreamEvent, { type: 'progress' }>): void {
  const attemptText =
    event.attempt && event.max_attempts
      ? ` (Attempt ${event.attempt} of ${event.max_attempts})`
      : ''
  const message = `${event.message}${attemptText}`
  if (!isStopping.value) streamStatus.value = message

  const progress: WorkflowProgress = { ...event, message }
  const existingIndex = progressSteps.value.findIndex((step) => step.stage === event.stage)
  if (existingIndex === -1) {
    progressSteps.value.push(progress)
  } else {
    progressSteps.value[existingIndex] = progress
  }
}

function appendAssistantMessage(
  text: string,
  indicatorSource?: string,
  sessionId?: string,
): void {
  const parts: AgentMessage['parts'] = [{ type: 'text', text }]
  if (indicatorSource) parts.push({ type: 'indicator', source: indicatorSource })
  if (sessionId) parts.push({ type: 'timeline', sessionId })

  messages.value.push({
    id: crypto.randomUUID(),
    role: 'assistant',
    parts,
  })
  saveActiveChat()
}

function appendAssistantQuickEdit(
  message: string,
  source: string,
  originalSource: string,
  sessionId: string,
  contractPath: string,
): void {
  const parts: AgentMessage['parts'] = [
    { type: 'text', text: `${message}\nEdited contract: ${contractPath}` },
    {
      type: 'quick_edit',
      source,
      originalSource,
      applied: false,
    },
    { type: 'timeline', sessionId },
  ]
  messages.value.push({
    id: crypto.randomUUID(),
    role: 'assistant',
    parts,
  })
  saveActiveChat()
}

function isQuickEditStale(part: Extract<AgentMessage['parts'][number], { type: 'quick_edit' }>): boolean {
  return !part.applied && props.contractSource !== part.originalSource
}

interface QuickEditDiffRow {
  type: 'unchanged' | 'removed' | 'added'
  text: string
}

interface QuickEditDiff {
  rows: QuickEditDiffRow[]
  added: number
  removed: number
}

const quickEditDiffType = {
  equal: 'unchanged',
  delete: 'removed',
  insert: 'added',
} as const

const quickEditDiffCache = new WeakMap<object, QuickEditDiff>()

function getQuickEditDiff(
  part: Extract<AgentMessage['parts'][number], { type: 'quick_edit' }>,
): QuickEditDiff {
  const cachedDiff = quickEditDiffCache.get(part)
  if (cachedDiff) return cachedDiff

  let added = 0
  let removed = 0
  const rows = diffLines(part.originalSource, part.source).map(({ type, value }) => {
    if (type === 'insert') added += 1
    if (type === 'delete') removed += 1
    return {
      type: quickEditDiffType[type],
      text: value,
    }
  })
  const diff = { rows, added, removed }
  quickEditDiffCache.set(part, diff)
  return diff
}

function applyQuickEdit(
  part: Extract<AgentMessage['parts'][number], { type: 'quick_edit' }>,
): void {
  if (isQuickEditStale(part)) return
  emit('apply-edit', part.source)
  part.applied = true
  saveActiveChat()
}

function downloadQuickEdit(
  part: Extract<AgentMessage['parts'][number], { type: 'quick_edit' }>,
): void {
  const url = URL.createObjectURL(
    new Blob([part.source], { type: 'text/typescript;charset=utf-8' }),
  )
  const link = window.document.createElement('a')
  link.href = url
  link.download = 'contract-quick-edit.ts'
  link.click()
  window.setTimeout(() => URL.revokeObjectURL(url), 1000)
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

  const event: unknown = JSON.parse(data)
  if (!isAgentStreamEvent(event)) throw new Error('Agent sent an invalid stream event.')
  return event
}

function isAgentStreamEvent(value: unknown): value is AgentStreamEvent {
  if (!value || typeof value !== 'object') return false
  const event = value as Record<string, unknown>
  switch (event.type) {
    case 'progress':
      return (
        isProgressStage(event.stage) &&
        isProgressStatus(event.status) &&
        typeof event.message === 'string' &&
        (event.attempt === undefined ||
          (typeof event.attempt === 'number' && Number.isInteger(event.attempt))) &&
        (event.max_attempts === undefined ||
          (typeof event.max_attempts === 'number' && Number.isInteger(event.max_attempts)))
      )
    case 'completed':
      return (
        typeof event.message === 'string' &&
        typeof event.session_id === 'string' &&
        (event.operation === 'prototype' || event.operation === 'quick_edit') &&
        (typeof event.source === 'string' || event.source === null) &&
        typeof event.contract_path === 'string'
      )
    case 'specification_created':
      return (
        typeof event.message === 'string' &&
        typeof event.session_id === 'string' &&
        typeof event.path === 'string' &&
        typeof event.specification === 'string'
      )
    case 'blocked':
    case 'rejected':
    case 'cancelled':
      return typeof event.message === 'string' && typeof event.session_id === 'string'
    case 'error':
      return (
        typeof event.message === 'string' &&
        (typeof event.session_id === 'string' || event.session_id === null)
      )
    default:
      return false
  }
}

function isProgressStage(value: unknown): value is ProgressStage {
  return (
    value === 'preparing' ||
    value === 'request_review' ||
    value === 'source_translation' ||
    value === 'specification' ||
    value === 'memory_lookup' ||
    value === 'implementation' ||
    value === 'contract_composition' ||
    value === 'contract_validation' ||
    value === 'memory_storage' ||
    value === 'quick_edit'
  )
}

function isProgressStatus(value: unknown): value is ProgressStatus {
  return (
    value === 'started' ||
    value === 'updated' ||
    value === 'completed' ||
    value === 'failed'
  )
}

function timelineUrl(sessionId: string): string {
  return `/sessions/${encodeURIComponent(sessionId)}/timeline.html`
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

function getProgressStageLabel(stage: ProgressStage): string {
  return progressStageLabels[stage]
}
</script>

<template>
  <section class="agent-chat" aria-label="AI agent chat">
    <header class="agent-chat-header">
      <div class="agent-chat-header-title">
        <h3>AI agent</h3>
        <UModal
          v-model:open="isHealthModalOpen"
          title="Agent health"
          description="Live status of the agent API."
        >
          <UButton
            class="agent-health-trigger"
            size="xs"
            color="neutral"
            variant="ghost"
            :aria-label="`Agent health: ${agentHealthLabel}. Open health details.`"
            @click="isHealthModalOpen = true"
          >
            <span
              class="agent-health-dot"
              :class="`agent-health-dot--${agentHealthStatus}`"
              aria-hidden="true"
            />
            <span>{{ agentHealthLabel }}</span>
          </UButton>

          <template #body>
            <div class="agent-health-details">
              <div class="agent-health-result" role="status" aria-live="polite">
                <span
                  class="agent-health-dot agent-health-result-dot"
                  :class="`agent-health-dot--${agentHealthStatus}`"
                  aria-hidden="true"
                />
                <div>
                  <p class="agent-health-result-title">{{ agentHealthLabel }}</p>
                  <p v-if="agentHealthStatus === 'healthy'" class="agent-health-result-copy">
                    The agent API is responding.
                  </p>
                  <p
                    v-else-if="agentHealthStatus === 'unavailable'"
                    class="agent-health-result-copy"
                  >
                    The agent API could not be reached.
                  </p>
                  <p v-else class="agent-health-result-copy">
                    Checking whether the agent API is reachable…
                  </p>
                </div>
              </div>
              <p v-if="agentHealthError" class="agent-health-error">
                {{ agentHealthError }}
              </p>
              <dl class="agent-health-metadata">
                <div>
                  <dt>Health endpoint</dt>
                  <dd><code>GET /api/health</code></dd>
                </div>
                <div>
                  <dt>Last checked</dt>
                  <dd>{{ agentHealthLastCheckedLabel }}</dd>
                </div>
              </dl>
              <p class="agent-health-note">
                This check confirms the agent API is reachable. It does not verify external
                model providers or other dependencies.
              </p>
            </div>
          </template>

          <template #footer>
            <div class="agent-health-modal-actions">
              <UButton
                color="neutral"
                variant="outline"
                :disabled="agentHealthStatus === 'checking'"
                @click="void checkAgentHealth()"
              >
                Refresh
              </UButton>
              <UButton color="neutral" @click="isHealthModalOpen = false">
                Close
              </UButton>
            </div>
          </template>
        </UModal>
      </div>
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
                size="xs"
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
      </div>
    </header>

    <div class="agent-chat-content">
      <div v-if="displayMessages.length === 0" class="agent-chat-empty">
        <p v-if="mode === 'prototype'">Describe an indicator to specify.</p>
        <p v-else>Describe the focused change to make to the editor contract.</p>
        <span v-if="mode === 'prototype'">The technical specification will be saved with the session.</span>
        <span v-else>The current editor source is the authoritative input.</span>
      </div>
      <UChatMessages
        v-else
        class="agent-chat-messages"
        :messages="displayMessages"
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
          <div
            v-if="part.type === 'activity'"
            class="agent-chat-activity"
            role="status"
            aria-live="polite"
          >
            <div class="agent-chat-streaming">
              <UChatShimmer :text="part.message" />
            </div>
            <div v-if="part.steps.length > 0" class="agent-chat-progress">
              <ol class="agent-chat-progress-list" aria-label="Workflow progress">
                <li
                  v-for="step in part.steps"
                  :key="step.stage"
                  class="agent-chat-progress-step"
                  :class="`agent-chat-progress-step--${step.status}`"
                  :aria-current="
                    step.status === 'started' || step.status === 'updated' ? 'step' : undefined
                  "
                >
                  <UIcon
                    class="agent-chat-progress-icon"
                    :name="
                      step.status === 'completed'
                        ? 'i-lucide-circle-check'
                        : step.status === 'failed'
                          ? 'i-lucide-circle-x'
                          : 'i-lucide-loader-circle'
                    "
                    aria-hidden="true"
                  />
                  <span class="agent-chat-progress-copy">
                    <span class="agent-chat-progress-title">
                      {{ getProgressStageLabel(step.stage) }}
                    </span>
                    <span class="agent-chat-progress-message">{{ step.message }}</span>
                  </span>
                </li>
              </ol>
            </div>
          </div>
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
          <section
            v-if="part.type === 'quick_edit'"
            class="quick-edit-card"
            aria-label="Quick Edit result"
          >
            <p v-if="part.applied" class="quick-edit-state" role="status">
              This edit has been applied to the editor.
            </p>
            <p v-else-if="isQuickEditStale(part)" class="quick-edit-state quick-edit-state--stale" role="alert">
              The editor changed after this request. This result is stale and cannot be applied.
            </p>
            <p v-else class="quick-edit-state">
              Compiler-validated edit. Review the diff before applying it.
            </p>
            <div class="quick-edit-diff-summary" aria-live="polite">
              <span v-if="getQuickEditDiff(part).added === 0 && getQuickEditDiff(part).removed === 0">
                No line changes detected.
              </span>
              <template v-else>
                <span class="quick-edit-diff-summary--added">
                  +{{ getQuickEditDiff(part).added }} lines added
                </span>
                <span class="quick-edit-diff-summary--removed">
                  −{{ getQuickEditDiff(part).removed }} lines removed
                </span>
              </template>
            </div>
            <ol class="quick-edit-diff" aria-label="Before and after diff">
              <li
                v-for="(row, index) in getQuickEditDiff(part).rows"
                :key="`${index}-${row.type}`"
                :class="`quick-edit-diff-row--${row.type}`"
              >
                <span class="quick-edit-diff-sign" aria-hidden="true">
                  {{ row.type === 'added' ? '+' : row.type === 'removed' ? '−' : ' ' }}
                </span>
                <code>{{ row.text || ' ' }}</code>
              </li>
            </ol>
            <details class="quick-edit-source" open>
              <summary>Edited contract source</summary>
              <pre>{{ part.source }}</pre>
            </details>
            <div class="quick-edit-actions">
              <UButton
                v-if="!part.applied"
                size="xs"
                color="neutral"
                variant="solid"
                :disabled="isQuickEditStale(part)"
                @click="applyQuickEdit(part)"
              >
                Apply edit
              </UButton>
              <UButton
                size="xs"
                color="neutral"
                variant="outline"
                @click="downloadQuickEdit(part)"
              >
                Download .ts
              </UButton>
            </div>
          </section>
          <a
            v-if="part.type === 'timeline'"
            class="agent-chat-timeline-link"
            :href="timelineUrl(part.sessionId)"
            target="_blank"
            rel="noopener noreferrer"
          >
            Open session timeline
          </a>
        </template>
      </UChatMessages>

      <UChatPrompt
        v-model="input"
        class="agent-chat-prompt"
        :status="isStreaming ? 'streaming' : 'ready'"
        :disabled="isStreaming"
        color="neutral"
        variant="naked"
        placeholder="Message the AI agent..."
        :autofocus="false"
        :rows="1"
        :maxrows="4"
        @keydown="handlePromptKeydown"
        @input="resetPromptHistoryNavigation"
        @submit="submitMessage"
      >
        <template #header>
          <div class="agent-chat-mode">
            <label class="agent-chat-mode-label" for="agent-workflow-mode">Mode</label>
            <USelect
              id="agent-workflow-mode"
              v-model="mode"
              class="agent-chat-mode-select"
              size="xs"
              color="neutral"
              variant="outline"
              value-key="value"
              aria-label="Workflow mode"
              :items="workflowModeItems"
              :disabled="isStreaming"
            />
          </div>
          <p v-if="mode === 'quick_edit'" class="quick-edit-disclosure">
            Quick Edit sends the current editor source to the configured OpenCode model.
            The original file is not changed.
          </p>
        </template>
        <template #footer>
          <UChatPromptSubmit
            class="agent-chat-submit"
            color="neutral"
            size="xs"
            :status="isStreaming ? 'streaming' : 'ready'"
            :disabled="
              isStreaming
                ? isStopping || !isStopAvailable
                : !input.trim() || (mode === 'quick_edit' && !contractSource.trim())
            "
            :aria-label="
              isStreaming
                ? isStopping
                  ? 'Stopping the agent'
                  : 'Stop the agent'
                : 'Send message'
            "
            @stop="void stopAgent()"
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

.agent-chat-header-title {
  display: flex;
  min-width: 0;
  align-items: center;
  gap: 8px;
}

.agent-health-trigger {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding-inline: 6px;
  color: var(--text-muted);
  font-size: 10px;
}

.agent-health-trigger:hover {
  color: var(--text-primary);
}

.agent-health-dot {
  display: inline-block;
  width: 7px;
  height: 7px;
  flex: 0 0 auto;
  border-radius: 50%;
}

.agent-health-dot--checking {
  background: #e6a23c;
}

.agent-health-dot--healthy {
  background: #48c78e;
}

.agent-health-dot--unavailable {
  background: #e98686;
}

.agent-health-details {
  display: grid;
  gap: 16px;
}

.agent-health-result {
  display: flex;
  align-items: flex-start;
  gap: 10px;
}

.agent-health-result-dot {
  margin-top: 5px;
}

.agent-health-result-title,
.agent-health-result-copy,
.agent-health-note,
.agent-health-error {
  margin: 0;
}

.agent-health-result-title {
  color: var(--text-primary);
  font-size: 13px;
  font-weight: 600;
}

.agent-health-result-copy,
.agent-health-note,
.agent-health-error {
  color: var(--text-muted);
  font-size: 12px;
  line-height: 1.5;
}

.agent-health-error {
  color: #e98686;
  overflow-wrap: anywhere;
}

.agent-health-metadata {
  display: grid;
  gap: 10px;
  margin: 0;
  padding: 12px 0;
  border-top: 1px solid var(--border-subtle);
  border-bottom: 1px solid var(--border-subtle);
}

.agent-health-metadata > div {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 12px;
  font-size: 12px;
}

.agent-health-metadata dt {
  color: var(--text-muted);
}

.agent-health-metadata dd {
  margin: 0;
  color: var(--text-primary);
  text-align: right;
}

.agent-health-metadata code {
  font: inherit;
}

.agent-health-modal-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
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

.agent-chat-timeline-link {
  width: fit-content;
  margin-top: 6px;
  color: var(--text-primary);
  font-size: 11px;
  text-decoration: underline;
  text-underline-offset: 3px;
}

.agent-chat-timeline-link:focus-visible {
  border-radius: 2px;
  outline: 2px solid var(--accent);
  outline-offset: 3px;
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
  padding: 2px 0 4px;
  color: var(--text-muted);
  font-size: 12px;
}

.agent-chat-activity {
  display: flex;
  flex-direction: column;
}

.agent-chat-progress {
  max-height: min(38vh, 240px);
  flex: 0 0 auto;
  overflow: auto;
  border-top: 1px solid var(--border-subtle);
}

.agent-chat-progress-list {
  display: grid;
  gap: 7px;
  margin: 0;
  padding: 8px 0 4px;
  list-style: none;
}

.agent-chat-progress-step {
  display: flex;
  min-width: 0;
  align-items: flex-start;
  gap: 8px;
  color: var(--text-muted);
  font-size: 10px;
  line-height: 1.4;
}

.agent-chat-progress-icon {
  width: 13px;
  height: 13px;
  flex: 0 0 auto;
  margin-top: 1px;
}

.agent-chat-progress-step--completed .agent-chat-progress-icon {
  color: #91d4bd;
}

.agent-chat-progress-step--started .agent-chat-progress-icon,
.agent-chat-progress-step--updated .agent-chat-progress-icon {
  color: #e6a23c;
  animation: agent-progress-spin 1.4s linear infinite;
}

.agent-chat-progress-step--failed .agent-chat-progress-icon {
  color: #e98686;
}

.agent-chat-progress-copy {
  display: grid;
  min-width: 0;
  gap: 1px;
}

.agent-chat-progress-title {
  color: var(--text-primary);
  font-weight: 600;
}

.agent-chat-progress-message {
  overflow-wrap: anywhere;
}

.agent-chat-mode {
  display: flex;
  align-items: center;
  gap: 8px;
}

.agent-chat-mode-label {
  color: var(--text-muted);
  font-size: 11px;
}

.agent-chat-mode-select {
  width: 150px;
}

.quick-edit-disclosure {
  margin: 0;
  color: var(--text-muted);
  font-size: 10px;
  line-height: 1.4;
}

.agent-chat-prompt :deep([data-slot='header']) {
  align-items: flex-start;
  flex-direction: column;
}

.quick-edit-card {
  display: grid;
  min-width: 0;
  gap: 8px;
  margin-top: 8px;
}

.quick-edit-state {
  margin: 0;
  color: var(--text-muted);
  font-size: 11px;
}

.quick-edit-state--stale {
  color: #e6bf77;
}

.quick-edit-diff {
  max-height: 280px;
  overflow: auto;
  margin: 0;
  padding: 8px 0;
  border: 1px solid var(--border-subtle);
  border-radius: 4px;
  background: #0c0d0f;
  color: var(--text-primary);
  font: 11px/1.5 ui-monospace, SFMono-Regular, Menlo, monospace;
  list-style: none;
}

.quick-edit-diff-summary {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  color: var(--text-muted);
  font-size: 11px;
}

.quick-edit-diff-summary--removed {
  color: #ff9ca2;
}

.quick-edit-diff-summary--added {
  color: #8fe0b4;
}

.quick-edit-diff li {
  display: flex;
  min-width: max-content;
  padding: 0 8px;
}

.quick-edit-diff-row--removed {
  border-inline-start: 3px solid #ef6670;
  background: rgb(190 68 75 / 28%);
  color: #ffd1d4;
}

.quick-edit-diff-row--added {
  border-inline-start: 3px solid #52c98a;
  background: rgb(63 145 104 / 28%);
  color: #c3f5d9;
}

.quick-edit-diff-sign {
  width: 18px;
  flex: 0 0 auto;
  user-select: none;
}

.quick-edit-diff code {
  color: inherit;
  white-space: pre;
}

.quick-edit-source {
  min-width: 0;
}

.quick-edit-source summary {
  color: var(--text-primary);
  cursor: pointer;
  font-size: 11px;
}

.quick-edit-source pre {
  max-height: 320px;
  overflow: auto;
  padding: 8px;
  border: 1px solid var(--border-subtle);
  border-radius: 4px;
  background: #0c0d0f;
  color: var(--text-primary);
  font: 11px/1.5 ui-monospace, SFMono-Regular, Menlo, monospace;
  white-space: pre;
}

.quick-edit-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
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

@keyframes agent-progress-spin {
  to {
    transform: rotate(360deg);
  }
}

@media (prefers-reduced-motion: reduce) {
  .agent-chat-progress-step--started .agent-chat-progress-icon,
  .agent-chat-progress-step--updated .agent-chat-progress-icon {
    animation: none;
  }
}

</style>
