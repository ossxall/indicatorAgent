<script setup lang="ts">
import EditorWorkspace from './components/EditorWorkspace.vue'
</script>

<template>
  <UApp>
    <main class="app-shell dark">
      <EditorWorkspace />
    </main>
  </UApp>
</template>

<style>
:root {
  color-scheme: dark;
  --app-background: #090a0b;
  --workspace-background: #111214;
  --surface-raised: #17191d;
  --border-subtle: #2b2e33;
  --text-primary: #e7e8ea;
  --text-muted: #9b9ea3;
  --accent: #c4c7cc;
}

* {
  box-sizing: border-box;
}

html,
body,
#app {
  width: 100%;
  min-width: 320px;
  min-height: 100%;
  margin: 0;
}

body {
  min-height: 100vh;
  background: var(--app-background);
  color: var(--text-primary);
  font-family:
    Inter, ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
}

.app-shell {
  display: grid;
  min-height: 100dvh;
  place-items: stretch;
  padding: 0;
  background: var(--app-background);
}
</style>
