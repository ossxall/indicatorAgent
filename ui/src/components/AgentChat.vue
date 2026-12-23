<script setup lang="ts">
import { ref } from 'vue'

interface AgentMessage {
  id: string
  role: 'user' | 'assistant'
  parts: Array<{ type: 'text'; text: string }>
}

const input = ref('')
const messages = ref<AgentMessage[]>([])

function submitMessage(): void {
  const text = input.value.trim()
  if (!text) return

  messages.value.push({
    id: crypto.randomUUID(),
    role: 'user',
    parts: [{ type: 'text', text }],
  })
  input.value = ''
}
</script>

<template>
  <section class="agent-chat" aria-label="AI agent chat">
    <header class="agent-chat-header">
      <h3>AI agent</h3>
      <span class="agent-chat-status">
        <span class="agent-chat-status-dot" aria-hidden="true"></span>
        Not connected
      </span>
    </header>

    <div class="agent-chat-content">
      <div v-if="messages.length === 0" class="agent-chat-empty">
        <p>Ask an agent about your chart or contract.</p>
        <span>Agent responses are unavailable until a service is connected.</span>
      </div>
      <UChatMessages
        v-else
        class="agent-chat-messages"
        :messages="messages"
        :auto-scroll="false"
        :should-auto-scroll="true"
        :user="{ color: 'neutral', variant: 'soft' }"
        :assistant="{ color: 'neutral', variant: 'naked' }"
      />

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
            :disabled="!input.trim()"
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
  background: #e6a23c;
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

</style>
