<script setup lang="ts">
import { nextTick, ref } from 'vue'

type Message = {
  id: number
  role: 'user' | 'assistant'
  text: string
  demo?: boolean
}

type ChatResponse = {
  reply?: unknown
  choices?: Array<{ message?: { content?: unknown } }>
}

const endpoint = import.meta.env.VITE_CHAT_API_URL?.trim()
const messages = ref<Message[]>([])
const draft = ref('')
const isLoading = ref(false)
const sidebarOpen = ref(false)
const conversation = ref<HTMLElement | null>(null)
const promptInput = ref<HTMLTextAreaElement | null>(null)

const suggestions = [
  {
    icon: 'chart',
    title: 'Build an RSI indicator',
    description: 'Start with a classic momentum oscillator.',
    prompt: 'Create an RSI indicator with a configurable period of 14 using closing prices.',
  },
  {
    icon: 'sliders',
    title: 'Explore a new idea',
    description: 'Turn a trading concept into a clear spec.',
    prompt: 'Help me design an indicator that measures trend strength.',
  },
  {
    icon: 'code',
    title: 'Understand the workflow',
    description: 'See how indicators are generated and tested.',
    prompt: 'How does Indicator Agent validate a generated indicator?',
  },
]

const isDemoMode = !endpoint

function resizeInput() {
  const input = promptInput.value
  if (!input) return
  input.style.height = 'auto'
  input.style.height = `${Math.min(input.scrollHeight, 160)}px`
}

function scrollToLatest() {
  const panel = conversation.value
  if (panel) panel.scrollTop = panel.scrollHeight
}

function demoReply(prompt: string) {
  if (/\b(rsi|relative strength)\b/i.test(prompt)) {
    return 'This is a demo response. An RSI specification typically uses closing prices and a 14-bar lookback period. The live agent is not connected yet, so I can’t generate or validate the indicator from this chat.'
  }

  if (/\b(workflow|validat|test|generat)\b/i.test(prompt)) {
    return 'This is a demo response. The Indicator Agent turns a natural-language request into a specification, generates TypeScript, and runs validation tests before saving an indicator. Connect a chat backend to get live, request-specific answers.'
  }

  return 'This is a demo response—the chat interface is ready, but it is not connected to an AI provider yet. Describe your indicator with its input data, parameters, and expected output; then connect a server endpoint using VITE_CHAT_API_URL for live replies.'
}

async function requestReply(history: Message[]) {
  if (!endpoint) {
    await new Promise((resolve) => window.setTimeout(resolve, 650))
    return { text: demoReply(history.at(-1)?.text ?? ''), demo: true }
  }

  const response = await fetch(endpoint, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({
      messages: history.map(({ role, text }) => ({ role, content: text })),
    }),
  })

  if (!response.ok) {
    throw new Error(`The chat service returned ${response.status}.`)
  }

  const result = (await response.json()) as ChatResponse
  const reply =
    typeof result.reply === 'string'
      ? result.reply
      : typeof result.choices?.[0]?.message?.content === 'string'
        ? result.choices[0].message.content
        : null

  if (!reply?.trim()) {
    throw new Error('The chat service returned an empty response.')
  }

  return { text: reply, demo: false }
}

async function sendMessage(text = draft.value) {
  const content = text.trim()
  if (!content || isLoading.value) return

  const userMessage: Message = {
    id: Date.now(),
    role: 'user',
    text: content,
  }

  messages.value.push(userMessage)
  draft.value = ''
  sidebarOpen.value = false
  isLoading.value = true
  if (promptInput.value) promptInput.value.style.height = 'auto'

  await nextTick()
  scrollToLatest()

  try {
    const result = await requestReply(messages.value)
    messages.value.push({
      id: Date.now() + 1,
      role: 'assistant',
      text: result.text,
      demo: result.demo,
    })
  } catch (error) {
    const detail = error instanceof Error ? ` ${error.message}` : ''
    messages.value.push({
      id: Date.now() + 1,
      role: 'assistant',
      text: `I couldn’t reach the chat service.${detail} Check that your backend is running and VITE_CHAT_API_URL points to its chat route.`,
    })
  } finally {
    isLoading.value = false
    await nextTick()
    scrollToLatest()
  }
}

function startNewChat() {
  messages.value = []
  draft.value = ''
  sidebarOpen.value = false
  nextTick(() => promptInput.value?.focus())
}
</script>

<template>
  <div class="app-shell">
    <button
      v-if="sidebarOpen"
      class="sidebar-scrim"
      aria-label="Close navigation"
      @click="sidebarOpen = false"
    />

    <aside class="sidebar" :class="{ 'sidebar--open': sidebarOpen }">
      <a class="brand" href="#" aria-label="Indicator Agent home" @click.prevent="startNewChat">
        <span class="brand-mark" aria-hidden="true">
          <svg viewBox="0 0 32 32" fill="none">
            <path d="M5 22.5 12 15l5 4 10-11" />
            <path d="M20 8h7v7" />
            <circle cx="7" cy="23" r="2" />
          </svg>
        </span>
        <span class="brand-copy">
          <span class="brand-name">indicator<span>agent</span></span>
          <span class="brand-caption">BUILD BETTER INDICATORS</span>
        </span>
      </a>

      <button class="new-chat-button" @click="startNewChat">
        <svg viewBox="0 0 20 20" fill="none" aria-hidden="true">
          <path d="M10 4v12M4 10h12" />
        </svg>
        <span>New chat</span>
        <kbd>⌘ K</kbd>
      </button>

      <div class="sidebar-section">
        <p class="sidebar-label">WORKSPACE</p>
        <button class="nav-item nav-item--active">
          <svg viewBox="0 0 20 20" fill="none" aria-hidden="true">
            <path d="M4 5.5h12M4 10h12M4 14.5h8" />
          </svg>
          <span>Indicator chat</span>
          <span class="nav-dot" />
        </button>
      </div>

      <div class="sidebar-section recent-section">
        <p class="sidebar-label">RECENT</p>
        <button
          v-if="messages.length"
          class="recent-chat"
          :title="messages.find((message) => message.role === 'user')?.text"
        >
          <svg viewBox="0 0 20 20" fill="none" aria-hidden="true">
            <path d="M4.5 5.5h11M4.5 10h11M4.5 14.5h6" />
          </svg>
          <span>{{ messages.find((message) => message.role === 'user')?.text }}</span>
        </button>
        <p v-else class="empty-recents">Your conversations will show up here.</p>
      </div>

      <div class="sidebar-bottom">
        <div class="sidebar-help">
          <span class="help-icon" aria-hidden="true">?</span>
          <span>
            <strong>Getting started</strong>
            <small>Learn how to write a great spec</small>
          </span>
          <svg viewBox="0 0 16 16" fill="none" aria-hidden="true">
            <path d="m6 3 5 5-5 5" />
          </svg>
        </div>
        <div class="account-row">
          <span class="account-avatar">IA</span>
          <span class="account-name">Indicator Agent</span>
          <button class="icon-button account-menu" aria-label="Account options">
            <svg viewBox="0 0 20 20" fill="currentColor" aria-hidden="true">
              <circle cx="4" cy="10" r="1" />
              <circle cx="10" cy="10" r="1" />
              <circle cx="16" cy="10" r="1" />
            </svg>
          </button>
        </div>
      </div>
    </aside>

    <div class="workspace">
      <header class="topbar">
        <div class="topbar-left">
          <button
            class="icon-button mobile-menu"
            aria-label="Open navigation"
            @click="sidebarOpen = !sidebarOpen"
          >
            <svg viewBox="0 0 20 20" fill="none" aria-hidden="true">
              <path d="M3.5 5.5h13M3.5 10h13M3.5 14.5h13" />
            </svg>
          </button>
          <span class="breadcrumb-muted">Workspace</span>
          <svg class="breadcrumb-chevron" viewBox="0 0 16 16" fill="none" aria-hidden="true">
            <path d="m6 3 5 5-5 5" />
          </svg>
          <span class="breadcrumb-current">Indicator chat</span>
        </div>
        <div class="topbar-right">
          <span class="connection-pill" :class="{ 'connection-pill--demo': isDemoMode }">
          <span class="connection-dot" />
            {{ isDemoMode ? 'Demo mode' : 'Backend set' }}
          </span>
          <button class="icon-button topbar-help" aria-label="Help">
            <svg viewBox="0 0 20 20" fill="none" aria-hidden="true">
              <circle cx="10" cy="10" r="7.25" />
              <path d="M8.2 7.6a1.9 1.9 0 1 1 3.05 1.52c-.73.56-1.25.95-1.25 2.13M10 13.95v.1" />
            </svg>
          </button>
        </div>
      </header>

      <main class="chat-layout">
        <section
          ref="conversation"
          class="conversation"
          aria-label="Chat conversation"
          aria-live="polite"
        >
          <div v-if="messages.length === 0" class="welcome">
            <div class="welcome-orb" aria-hidden="true">
              <div class="orb-core">
                <svg viewBox="0 0 40 40" fill="none">
                  <path d="m8 27 8-9 6 5 10-13" />
                  <path d="M24 10h8v8" />
                  <circle cx="9" cy="28" r="2" />
                </svg>
              </div>
            </div>
            <div class="welcome-eyebrow">
              <span class="eyebrow-line" />
              YOUR INDICATOR WORKSPACE
              <span class="eyebrow-line" />
            </div>
            <h1>What are we<br /><span>building today?</span></h1>
            <p class="welcome-description">
              Describe the signal you have in mind. I’ll help you turn it into a clear indicator
              specification.
            </p>

            <div class="suggestion-grid">
              <button
                v-for="suggestion in suggestions"
                :key="suggestion.title"
                class="suggestion-card"
                :disabled="isLoading"
                @click="sendMessage(suggestion.prompt)"
              >
                <span class="suggestion-icon">
                  <svg
                    v-if="suggestion.icon === 'chart'"
                    viewBox="0 0 20 20"
                    fill="none"
                    aria-hidden="true"
                  >
                    <path d="M3.5 15.5 8 11l3 2.5 5.5-7" />
                    <path d="M12.5 6.5h4v4" />
                  </svg>
                  <svg
                    v-else-if="suggestion.icon === 'sliders'"
                    viewBox="0 0 20 20"
                    fill="none"
                    aria-hidden="true"
                  >
                    <path d="M4 5.5h12M4 10h12M4 14.5h12" />
                    <circle cx="8" cy="5.5" r="1.5" />
                    <circle cx="13" cy="10" r="1.5" />
                    <circle cx="7" cy="14.5" r="1.5" />
                  </svg>
                  <svg v-else viewBox="0 0 20 20" fill="none" aria-hidden="true">
                    <path d="m7 6-4 4 4 4m6-8 4 4-4 4m-2-9-2 10" />
                  </svg>
                </span>
                <span class="suggestion-copy">
                  <strong>{{ suggestion.title }}</strong>
                  <small>{{ suggestion.description }}</small>
                </span>
                <svg class="suggestion-arrow" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                  <path d="M3.5 8h9m-4-4 4 4-4 4" />
                </svg>
              </button>
            </div>
          </div>

          <div v-else class="message-list">
            <article
              v-for="message in messages"
              :key="message.id"
              class="message-row"
              :class="`message-row--${message.role}`"
            >
              <div v-if="message.role === 'assistant'" class="message-avatar" aria-hidden="true">
                <svg viewBox="0 0 24 24" fill="none">
                  <path d="m5 17 5.5-6 4 3.5L21 6" />
                  <path d="M16 6h5v5" />
                </svg>
              </div>
              <div class="message-content">
                <div class="message-meta">
                  <strong>{{ message.role === 'assistant' ? 'Indicator Agent' : 'You' }}</strong>
                  <span v-if="message.demo" class="message-demo-tag">DEMO REPLY</span>
                </div>
                <p class="message-text">{{ message.text }}</p>
              </div>
              <div v-if="message.role === 'user'" class="user-avatar" aria-hidden="true">Y</div>
            </article>
            <div v-if="isLoading" class="message-row message-row--assistant">
              <div class="message-avatar" aria-hidden="true">
                <svg viewBox="0 0 24 24" fill="none">
                  <path d="m5 17 5.5-6 4 3.5L21 6" />
                  <path d="M16 6h5v5" />
                </svg>
              </div>
              <div class="typing-indicator" aria-label="Indicator Agent is replying">
                <span />
                <span />
                <span />
              </div>
            </div>
          </div>
        </section>

        <footer class="composer-area">
          <div v-if="isDemoMode" class="demo-notice">
            <svg viewBox="0 0 16 16" fill="none" aria-hidden="true">
              <circle cx="8" cy="8" r="6" />
              <path d="M8 7v3.5M8 5.25v.1" />
            </svg>
            Demo mode — connect a backend to get live AI responses.
          </div>
          <form class="composer" @submit.prevent="sendMessage()">
            <label class="sr-only" for="chat-prompt">Message Indicator Agent</label>
            <textarea
              id="chat-prompt"
              ref="promptInput"
              v-model="draft"
              rows="1"
              placeholder="Describe an indicator or ask a question..."
              :disabled="isLoading"
              @input="resizeInput"
              @keydown.enter.exact.prevent="sendMessage()"
            />
            <div class="composer-footer">
              <div class="composer-hint">
                <span class="sparkle" aria-hidden="true">✳</span>
                <span>Be specific about inputs and parameters</span>
              </div>
              <div class="composer-actions">
                <span class="keyboard-hint"><kbd>↵</kbd> to send</span>
                <button
                  class="send-button"
                  type="submit"
                  :disabled="!draft.trim() || isLoading"
                  :aria-label="isLoading ? 'Waiting for a response' : 'Send message'"
                >
                  <svg v-if="!isLoading" viewBox="0 0 20 20" fill="none" aria-hidden="true">
                    <path d="M10 15.5v-11m-4 4 4-4 4 4" />
                  </svg>
                  <span v-else class="send-spinner" aria-hidden="true" />
                </button>
              </div>
            </div>
          </form>
          <p class="composer-disclaimer">
            {{ isDemoMode ? 'Demo replies are not generated by an AI model.' : 'Review generated specifications before using them.' }}
          </p>
        </footer>
      </main>
    </div>
  </div>
</template>
