<script setup lang="ts">
import { nextTick, ref } from 'vue'

type MessageRole = 'user' | 'assistant'

interface ChatMessage {
  id: number
  role: MessageRole
  parts: Array<{ type: 'text'; id: string; text: string }>
}

const prompt = ref('')
const messages = ref<ChatMessage[]>([])
const messageList = ref<HTMLElement | null>(null)

function addMessage(role: MessageRole, text: string) {
  messages.value.push({
    id: Date.now() + messages.value.length,
    role,
    parts: [{ type: 'text', id: String(messages.value.length), text }],
  })
}

function scrollToLatest() {
  nextTick(() => {
    messageList.value?.scrollTo({
      top: messageList.value.scrollHeight,
      behavior: 'smooth',
    })
  })
}

function submitPrompt() {
  const text = prompt.value.trim()
  if (!text) return

  addMessage('user', text)
  prompt.value = ''
  addMessage(
    'assistant',
    `I’m a demo agent, so I can’t access live data yet. You asked: “${text}”. Connect this chat to your agent API to get real answers.`,
  )
  scrollToLatest()
}

function onPromptSubmit(_event: Event) {
  submitPrompt()
}

function startNewChat() {
  messages.value = []
  prompt.value = ''
}
</script>

<template>
  <UApp>
    <div class="flex min-h-screen bg-[#080b12] text-[#e7eaf2]">
      <aside class="hidden w-[260px] shrink-0 flex-col border-r border-[#20283a] bg-[#0c1019] px-4 py-5 md:flex">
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
          <p class="text-[11px] font-semibold uppercase tracking-[0.14em] text-[#858ea3]">Workspace</p>
          <div class="mt-3 flex items-center gap-3 rounded-xl bg-[#141f33] px-3 py-2.5 text-sm font-medium text-[#a7c7ff]">
            <UIcon name="i-lucide-message-square" class="size-4" />
            <span>New conversation</span>
          </div>
        </div>

        <div class="mt-auto rounded-2xl border border-[#252d40] bg-[#111722] p-4">
          <div class="flex items-center gap-2 text-sm font-medium">
            <span class="size-2 rounded-full bg-[#60a5fa]"></span>
            Demo mode
          </div>
          <p class="mt-2 text-xs leading-5 text-[#929db2]">
            Replies are sample responses. Connect an agent API to enable live answers.
          </p>
        </div>
      </aside>

      <main class="flex min-h-screen min-w-0 flex-1 flex-col">
        <header class="flex h-[72px] shrink-0 items-center justify-between border-b border-[#20283a] bg-[#0c1019]/80 px-5 sm:px-8">
          <div class="flex items-center gap-3">
            <div class="flex size-9 items-center justify-center rounded-xl bg-[#14223b] text-[#a7c7ff] md:hidden">
              <UIcon name="i-lucide-chart-no-axes-combined" class="size-[18px]" />
            </div>
            <div>
              <h1 class="text-sm font-semibold tracking-tight">AI Assistant</h1>
              <p class="mt-0.5 text-xs text-[#858ea3]">Ask questions about your indicators</p>
            </div>
          </div>
          <UBadge color="info" variant="subtle" class="gap-1.5 rounded-full px-2.5 py-1">
            <span class="size-1.5 rounded-full bg-[#60a5fa]"></span>
            Ready
          </UBadge>
          <UButton
            class="md:hidden"
            color="neutral"
            variant="ghost"
            icon="i-lucide-plus"
            aria-label="Start a new chat"
            @click="startNewChat"
          />
        </header>

        <section
          ref="messageList"
          class="flex flex-1 flex-col overflow-y-auto px-4 sm:px-8"
          aria-live="polite"
          aria-label="Chat conversation"
        >
          <div v-if="messages.length" class="mx-auto w-full max-w-[760px] flex-1 py-8 sm:py-12">
            <div class="mb-8 flex items-center gap-3">
              <div class="h-px flex-1 bg-[#252d40]"></div>
              <span class="text-[11px] font-medium uppercase tracking-[0.12em] text-[#858ea3]">Conversation</span>
              <div class="h-px flex-1 bg-[#252d40]"></div>
            </div>
            <UChatMessage
              v-for="message in messages"
              :key="message.id"
              :id="String(message.id)"
              :role="message.role"
              :parts="message.parts"
              :side="message.role === 'user' ? 'right' : 'left'"
              :variant="message.role === 'user' ? 'soft' : 'naked'"
              :avatar="message.role === 'assistant' ? { icon: 'i-lucide-sparkles' } : undefined"
              :ui="{
                container: 'gap-3',
                content: message.role === 'user' ? 'rounded-2xl! bg-[#1a2a46]! px-4! py-3! text-[#c4d9ff]!' : 'px-0! py-1! text-[#ccd4e4]!',
                leadingAvatar: 'rounded-xl bg-[#17243a] text-[#9ec5ff]',
              }"
            />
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
                    Demo chat · No live data
                  </span>
                  <UChatPromptSubmit
                    aria-label="Send message"
                    :disabled="!prompt.trim()"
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
